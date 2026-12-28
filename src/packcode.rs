//! Shareable compact modpack codes (`DZPACK1:<base64url-no-pad>`).
//! Uses zig-zag delta LEB128 varints + trailing CRC32 so a 70-mod load order
//! fits neatly inside a Discord message while preserving exact order.
use crate::bincache::crc32;
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use std::collections::HashSet;

const PREFIX: &str = "DZPACK1:";
const VERSION: u8 = 1;
const FLAG_HAS_NAME: u8 = 0x01;
const MAX_NAME_BYTES: usize = 64;
const MAX_ITEMS: usize = 10_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModPack {
    pub name: Option<String>,
    pub ids: Vec<u64>,
}

#[inline]
pub fn looks_like_pack_code(input: &str) -> bool {
    let trimmed = input.trim();
    trimmed.len() >= PREFIX.len()
        && trimmed.as_bytes()[..PREFIX.len()].eq_ignore_ascii_case(PREFIX.as_bytes())
}

fn push_varint(out: &mut Vec<u8>, mut v: u128) {
    loop {
        let mut byte = (v & 0x7F) as u8;
        v >>= 7;
        if v != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if v == 0 {
            break;
        }
    }
}

fn read_varint(data: &[u8], pos: &mut usize) -> Result<u128> {
    let mut out = 0u128;
    let mut shift = 0u32;
    loop {
        let &byte = data.get(*pos).context("Truncated pack code")?;
        *pos += 1;
        out |= ((byte & 0x7F) as u128) << shift;
        if byte & 0x80 == 0 {
            return Ok(out);
        }
        shift += 7;
        ensure!(shift < 128, "Corrupt varint in pack code");
    }
}

fn sanitize_name(raw: &str) -> Option<String> {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut out = String::new();
    for ch in trimmed.chars() {
        if out.len() + ch.len_utf8() > MAX_NAME_BYTES {
            break;
        }
        out.push(ch);
    }
    (!out.is_empty()).then_some(out)
}

pub fn encode(name: Option<&str>, ids: &[u64]) -> Result<String> {
    let mut unique = Vec::with_capacity(ids.len());
    let mut seen = HashSet::with_capacity(ids.len());
    for &id in ids {
        ensure!(id != 0, "Workshop ID 0 cannot be encoded");
        if seen.insert(id) {
            unique.push(id);
        }
    }
    ensure!(!unique.is_empty(), "Select at least one Workshop mod first");
    ensure!(
        unique.len() <= MAX_ITEMS,
        "Pack code supports at most {MAX_ITEMS} Workshop mods"
    );

    let clean_name = name.and_then(sanitize_name);
    let mut payload = Vec::with_capacity(8 + unique.len() * 6);
    payload.push(VERSION);
    payload.push(if clean_name.is_some() {
        FLAG_HAS_NAME
    } else {
        0
    });
    if let Some(n) = clean_name {
        push_varint(&mut payload, n.len() as u128);
        payload.extend_from_slice(n.as_bytes());
    }
    push_varint(&mut payload, unique.len() as u128);

    let mut prev = 0i128;
    for id in unique {
        let delta = id as i128 - prev;
        let zz = ((delta << 1) ^ (delta >> 127)) as u128;
        push_varint(&mut payload, zz);
        prev = id as i128;
    }
    let sum = crc32(&payload);
    payload.extend_from_slice(&sum.to_le_bytes());

    Ok(format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(payload)))
}

pub fn decode(input: &str) -> Result<ModPack> {
    let compact: String = input
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    if compact.len() < PREFIX.len()
        || !compact.as_bytes()[..PREFIX.len()].eq_ignore_ascii_case(PREFIX.as_bytes())
    {
        bail!("Pack code must start with {PREFIX}");
    }
    let b64 = &compact[PREFIX.len()..];
    ensure!(!b64.is_empty(), "Empty pack code");
    let raw = URL_SAFE_NO_PAD
        .decode(b64)
        .context("Pack code contains invalid characters")?;
    ensure!(raw.len() >= 7, "Pack code is too short");
    let split = raw.len() - 4;
    let payload = &raw[..split];
    let expected = u32::from_le_bytes(raw[split..].try_into()?);
    ensure!(
        crc32(payload) == expected,
        "Pack code checksum failed (code may be truncated or edited)"
    );

    let mut pos = 0usize;
    let version = payload[pos];
    pos += 1;
    ensure!(version == VERSION, "Unsupported pack code version {version}");
    let flags = payload[pos];
    pos += 1;
    ensure!(flags & !FLAG_HAS_NAME == 0, "Unsupported pack code flags");

    let name = if flags & FLAG_HAS_NAME != 0 {
        let nlen = read_varint(payload, &mut pos)? as usize;
        ensure!(
            nlen > 0 && nlen <= MAX_NAME_BYTES && pos + nlen <= payload.len(),
            "Invalid pack name in code"
        );
        let s = std::str::from_utf8(&payload[pos..pos + nlen])
            .context("Invalid UTF-8 pack name")?
            .to_owned();
        pos += nlen;
        Some(s)
    } else {
        None
    };

    let count = read_varint(payload, &mut pos)? as usize;
    ensure!(
        count > 0 && count <= MAX_ITEMS,
        "Invalid mod count in pack code"
    );

    let mut ids = Vec::with_capacity(count);
    let mut seen = HashSet::with_capacity(count);
    let mut prev = 0i128;
    for _ in 0..count {
        let zz = read_varint(payload, &mut pos)?;
        let delta = ((zz >> 1) as i128) ^ -((zz & 1) as i128);
        let next = prev.checked_add(delta).context("Workshop ID overflow")?;
        ensure!(
            next > 0 && next <= u64::MAX as i128,
            "Invalid Workshop ID in pack code"
        );
        let id = next as u64;
        if seen.insert(id) {
            ids.push(id);
        }
        prev = next;
    }
    ensure!(pos == payload.len(), "Trailing data in pack code");
    ensure!(!ids.is_empty(), "Pack code contains no mods");

    Ok(ModPack { name, ids })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_with_and_without_name_and_line_wrap() {
        let ids = vec![1559212036, 1565871491, 2116151222, 1828439124, 1559212036];
        let code = encode(Some("Friday Squad\nNight"), &ids).unwrap();
        assert!(looks_like_pack_code(&code));
        let wrapped = format!(
            "  {}\r\n{}  ",
            &code[..code.len() / 2],
            &code[code.len() / 2..]
        );
        let decoded = decode(&wrapped).unwrap();
        assert_eq!(decoded.name.as_deref(), Some("Friday SquadNight"));
        assert_eq!(decoded.ids, vec![1559212036, 1565871491, 2116151222, 1828439124]);

        let anon = encode(None, &[2999000111, 1559212036]).unwrap();
        let lower_prefix = format!("dzpack1:{}", &anon[PREFIX.len()..]);
        let dec_anon = decode(&lower_prefix).unwrap();
        assert_eq!(dec_anon.name, None);
        assert_eq!(dec_anon.ids, vec![2999000111, 1559212036]);
    }

    #[test]
    fn seventy_mod_order_stays_compact() {
        let ids: Vec<u64> = (0..70u64)
            .map(|i| {
                if i % 2 == 0 {
                    1_559_000_000 + i * 7_331_111
                } else {
                    2_900_000_000 - i * 5_112_223
                }
            })
            .collect();
        let code = encode(Some("Heavy Modded"), &ids).unwrap();
        assert!(code.len() < 600, "unexpectedly long: {} chars", code.len());
        let decoded = decode(&code).unwrap();
        assert_eq!(decoded.ids, ids);
    }

    #[test]
    fn rejects_corruption_and_invalid_inputs() {
        assert!(encode(None, &[]).is_err());
        assert!(encode(None, &[0]).is_err());
        assert!(decode("not-a-code").is_err());
        assert!(!looks_like_pack_code("1559212036"));

        let mut code = encode(Some("Test"), &[1559212036, 1565871491]).unwrap();
        let last = code.pop().unwrap();
        code.push(if last == 'A' { 'B' } else { 'A' });
        assert!(decode(&code).is_err());
    }
}
