use super::Rule;

// ssq retains only successfully decoded mods after EOF. Read the declared
// count in the small DayZ v2 preamble so a second partial list cannot pass.
pub(super) fn declared_count(rules: &[Rule]) -> Option<usize> {
    let first = rules.iter().find(|r| r.name.len() == 2 && r.name[0] == 1)?;
    let mut raw = first.value.iter().copied();
    let mut byte = || {
        Some(match raw.next()? {
            1 => match raw.next()? {
                1 => 1,
                2 => 0,
                3 => 255,
                _ => return None,
            },
            b => b,
        })
    };
    if byte()? != 2 {
        return None;
    }
    let _flags = byte()?;
    let dlcs = u16::from_le_bytes([byte()?, byte()?]);
    for _ in 0..4 * dlcs.count_ones() {
        byte()?;
    }
    Some(byte()? as usize)
}

// Some community servers cut the *tail* without setting an overflow bit.
// Decode only whole v2 mod records, after ssq validated the chunk set and
// reported EOF. Never use this path to establish official status.
pub(super) fn complete_records(rules: &[Rule]) -> Option<super::Requirements> {
    use super::{ListStatus, Required, Requirements};
    let total = rules
        .iter()
        .find(|r| r.name.len() == 2 && r.name[0] == 1)?
        .name[1];
    let mut data = Vec::new();
    for index in 1..=total {
        let mut chunk = rules.iter().filter(|r| r.name.as_slice() == [index, total]);
        data.extend_from_slice(&chunk.next()?.value);
        if chunk.next().is_some() {
            return None;
        }
    }
    let mut bytes = data.into_iter();
    let mut decoded = Vec::new();
    while let Some(b) = bytes.next() {
        decoded.push(if b == 1 {
            match bytes.next()? {
                1 => 1,
                2 => 0,
                3 => 255,
                _ => return None,
            }
        } else {
            b
        });
    }
    let mut rest = decoded.as_slice();
    if rest.first() != Some(&2) {
        return None;
    }
    let dlc = u16::from_le_bytes(rest.get(2..4)?.try_into().ok()?);
    rest = rest.get(4 + 4 * dlc.count_ones() as usize..)?;
    let (&count, mut rest) = rest.split_first()?;
    let mut items = Vec::new();
    let mut ids = std::collections::HashSet::new();
    for _ in 0..count {
        let flags = *rest.get(4)?;
        let len = (flags & 15) as usize;
        let mut id = [0u8; 8];
        id.get_mut(..len)?.copy_from_slice(rest.get(5..5 + len)?);
        let id = u64::from_le_bytes(id);
        let (&size, tail) = rest.get(5 + len..)?.split_first()?;
        let (name, next) = tail.split_at_checked(size as usize)?;
        rest = next;
        if flags & 16 != 0 {
            continue;
        }
        if matches!(id, 0 | u64::MAX) || !ids.insert(id) {
            return None;
        }
        items.push(Required {
            id: Some(id),
            name: String::from_utf8_lossy(name).into_owned(),
            local_path: None,
        });
    }
    if items.is_empty() {
        return None;
    }
    Some(Requirements {
        minimum: Some(items.len()),
        items: items.into(),
        status: ListStatus::TailCut,
        verified: false,
        overflow: false,
        card: None,
        diff: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unflagged_eof_keeps_only_complete_community_records_for_review() {
        let parse = |count: u8| {
            let rules = Rule::from_reader(
                &[
                    b'E', 1, 0, 1, 1, 0, 2, 8, 1, 2, 1, 2, count, 7, 7, 7, 7, 1, 1, 10, 1, 1, b'A',
                    7, 7, 7, 7, 1, 1, 30, 1, 1, b'B', 7, 0,
                ][..],
            )
            .unwrap();
            super::super::from_rules(
                &super::super::ServerRow {
                    tags: "external,mod".into(),
                    ..Default::default()
                },
                &rules,
            )
        };
        let req = parse(2).unwrap();
        assert_eq!(req.status, super::super::ListStatus::TailCut);
        assert!(req.items.iter().filter_map(|m| m.id).eq([10, 30]));
        assert!(!req.verified);
        assert!(parse(3).is_err());
    }
}
