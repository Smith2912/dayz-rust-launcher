//! Offline PBO header, prefix, and `CfgPatches` dependency/conflict analyzer.
//! Reads only small headers and uncompressed `config.bin`/`config.cpp` slices.
use rustc_hash::{FxHashMap, FxHashSet};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::SystemTime,
};

const INITIAL_HEADER_BYTES: usize = 64 * 1024;
const MAX_HEADER_BYTES: usize = 2 * 1024 * 1024;
const MAX_HEADER_ENTRIES: usize = 65_536;
const MAX_CONFIG_BYTES: usize = 4 * 1024 * 1024;
const MAX_TOTAL_CONFIG_BYTES: usize = 16 * 1024 * 1024;
const MAX_PREFIX_BYTES: usize = 512;
const MAX_CONFIGS_PER_DIR: usize = 4;
const PBO_EXT_METHOD: u32 = 0x5665_7273; // "sreV" LE
const PBO_CPRS_METHOD: u32 = 0x4370_7273; // "Cprs" LE

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PboMeta {
    pub file_name: String,
    pub prefix: Option<String>,
    pub patches: Vec<String>,
    pub required_addons: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ModScanInput {
    pub path: String,
    pub display: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ModScanInfo {
    pub addons_mtime: Option<SystemTime>,
    pub pbo_count: usize,
    pub pbos: Vec<PboMeta>,
}

#[derive(Default, Clone)]
pub struct ModGraphCache {
    entries: FxHashMap<String, ModScanInfo>,
}

impl ModGraphCache {
    pub fn contains_path(&self, path: &str) -> bool {
        self.entries.contains_key(&path.to_ascii_lowercase())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModIssue {
    MissingDependency {
        mod_idx: usize,
        mod_name: String,
        addon: String,
        provider: Option<(usize, String)>,
    },
    LoadOrder {
        mod_idx: usize,
        mod_name: String,
        addon: String,
        dep_idx: usize,
        dep_name: String,
    },
    PrefixCollision {
        prefixes: Vec<String>,
        mods: Vec<(usize, String)>,
    },
    PatchCollision {
        patches: Vec<String>,
        mods: Vec<(usize, String)>,
    },
}

#[derive(Clone, Debug, Default)]
pub struct ModGraphReport {
    pub issues: Vec<ModIssue>,
    pub mod_warnings: FxHashMap<usize, Vec<String>>,
    /// All enabled `(dependency_idx, dependent_idx)` edges, including already-satisfied ones.
    pub dep_edges: Vec<(usize, usize)>,
    /// All enabled `(candidate_provider_indices, dependent_idx)` disjunctive requirements.
    pub dep_reqs: Vec<(Vec<usize>, usize)>,
    pub scanned_mods: usize,
    pub scanned_pbos: usize,
}

impl ModGraphReport {
    pub fn missing_count(&self) -> usize {
        self.issues
            .iter()
            .filter(|i| matches!(i, ModIssue::MissingDependency { .. }))
            .count()
    }

    pub fn load_order_count(&self) -> usize {
        self.issues
            .iter()
            .filter(|i| matches!(i, ModIssue::LoadOrder { .. }))
            .count()
    }

    pub fn collision_count(&self) -> usize {
        self.issues
            .iter()
            .filter(|i| matches!(i, ModIssue::PrefixCollision { .. } | ModIssue::PatchCollision { .. }))
            .count()
    }
}

fn normalize_prefix(raw: &str) -> Option<String> {
    let norm = raw
        .trim()
        .replace('/', "\\")
        .trim_matches('\\')
        .to_ascii_lowercase();
    (!norm.is_empty()).then_some(norm)
}

fn read_cstr_from(data: &[u8], pos: &mut usize) -> Option<String> {
    let start = *pos;
    let rel = data.get(start..)?.iter().position(|&b| b == 0)?;
    let s = String::from_utf8_lossy(&data[start..start + rel]).into_owned();
    *pos = start + rel + 1;
    Some(s)
}

fn read_u32_le(data: &[u8], pos: &mut usize) -> Option<u32> {
    let slice = data.get(*pos..pos.checked_add(4)?)?;
    *pos += 4;
    Some(u32::from_le_bytes(slice.try_into().ok()?))
}

fn read_compressed_int(data: &[u8], pos: &mut usize) -> Option<u32> {
    let mut val = 0u32;
    let mut shift = 0u32;
    loop {
        let &b = data.get(*pos)?;
        *pos += 1;
        val |= ((b & 0x7F) as u32) << shift;
        if b & 0x80 == 0 {
            return Some(val);
        }
        shift += 7;
        if shift >= 28 {
            return None;
        }
    }
}

fn skip_rap_value(data: &[u8], pos: &mut usize, subtype: u8) -> Option<()> {
    match subtype {
        0 => {
            let _ = read_cstr_from(data, pos)?;
            Some(())
        }
        1 | 2 => {
            *pos = pos.checked_add(4)?;
            (*pos <= data.len()).then_some(())
        }
        4 => {
            *pos = pos.checked_add(8)?;
            (*pos <= data.len()).then_some(())
        }
        _ => None,
    }
}

fn parse_rap_array(data: &[u8], pos: &mut usize, collect_strings: bool, depth: usize) -> Option<Vec<String>> {
    if depth > 4 {
        return None;
    }
    let count = read_compressed_int(data, pos)?.min(4096) as usize;
    let mut strings = Vec::new();
    for _ in 0..count {
        let &etype = data.get(*pos)?;
        *pos += 1;
        match etype {
            0 => {
                let s = read_cstr_from(data, pos)?;
                if collect_strings {
                    strings.push(s);
                }
            }
            1 | 2 => {
                *pos = pos.checked_add(4)?;
                if *pos > data.len() {
                    return None;
                }
            }
            3 => {
                let _ = parse_rap_array(data, pos, false, depth + 1)?;
            }
            4 => {
                *pos = pos.checked_add(8)?;
                if *pos > data.len() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some(strings)
}

fn parse_rap_cfg_patches(data: &[u8]) -> (Vec<String>, Vec<String>) {
    let mut patches = Vec::new();
    let mut required = Vec::new();
    if data.len() < 20 || &data[0..4] != b"\x00raP" {
        return (patches, required);
    }
    let mut pos = 16usize;
    let Some(_) = read_cstr_from(data, &mut pos) else {
        return (patches, required);
    };
    let Some(root_count) = read_compressed_int(data, &mut pos) else {
        return (patches, required);
    };
    let mut cfg_patches_offset = None;
    for _ in 0..root_count.min(4096) {
        let Some(&kind) = data.get(pos) else { break };
        pos += 1;
        match kind {
            0 => {
                let Some(name) = read_cstr_from(data, &mut pos) else { break };
                let Some(body_off) = read_u32_le(data, &mut pos) else { break };
                if name.eq_ignore_ascii_case("CfgPatches") {
                    cfg_patches_offset = Some(body_off as usize);
                    break;
                }
            }
            1 => {
                let Some(&sub) = data.get(pos) else { break };
                pos += 1;
                if read_cstr_from(data, &mut pos).is_none()
                    || skip_rap_value(data, &mut pos, sub).is_none()
                {
                    break;
                }
            }
            2 => {
                if read_cstr_from(data, &mut pos).is_none()
                    || parse_rap_array(data, &mut pos, false, 0).is_none()
                {
                    break;
                }
            }
            3 | 4 => {
                if read_cstr_from(data, &mut pos).is_none() {
                    break;
                }
            }
            5 => {
                if read_u32_le(data, &mut pos).is_none()
                    || read_cstr_from(data, &mut pos).is_none()
                    || parse_rap_array(data, &mut pos, false, 0).is_none()
                {
                    break;
                }
            }
            _ => break,
        }
    }

    let Some(mut cp_pos) = cfg_patches_offset else {
        return (patches, required);
    };
    if cp_pos >= data.len() || read_cstr_from(data, &mut cp_pos).is_none() {
        return (patches, required);
    }
    let Some(cp_count) = read_compressed_int(data, &mut cp_pos) else {
        return (patches, required);
    };
    let mut patch_bodies = Vec::new();
    for _ in 0..cp_count.min(2048) {
        let Some(&kind) = data.get(cp_pos) else { break };
        cp_pos += 1;
        match kind {
            0 => {
                let Some(name) = read_cstr_from(data, &mut cp_pos) else { break };
                let Some(body_off) = read_u32_le(data, &mut cp_pos) else { break };
                if !name.is_empty() {
                    patches.push(name);
                    patch_bodies.push(body_off as usize);
                }
            }
            1 => {
                let Some(&sub) = data.get(cp_pos) else { break };
                cp_pos += 1;
                if read_cstr_from(data, &mut cp_pos).is_none()
                    || skip_rap_value(data, &mut cp_pos, sub).is_none()
                {
                    break;
                }
            }
            2 => {
                if read_cstr_from(data, &mut cp_pos).is_none()
                    || parse_rap_array(data, &mut cp_pos, false, 0).is_none()
                {
                    break;
                }
            }
            3 | 4 => {
                if read_cstr_from(data, &mut cp_pos).is_none() {
                    break;
                }
            }
            5 => {
                if read_u32_le(data, &mut cp_pos).is_none()
                    || read_cstr_from(data, &mut cp_pos).is_none()
                    || parse_rap_array(data, &mut cp_pos, false, 0).is_none()
                {
                    break;
                }
            }
            _ => break,
        }
    }

    for mut bpos in patch_bodies {
        if bpos >= data.len() || read_cstr_from(data, &mut bpos).is_none() {
            continue;
        }
        let Some(entry_count) = read_compressed_int(data, &mut bpos) else {
            continue;
        };
        for _ in 0..entry_count.min(512) {
            let Some(&kind) = data.get(bpos) else { break };
            bpos += 1;
            match kind {
                0 => {
                    if read_cstr_from(data, &mut bpos).is_none()
                        || read_u32_le(data, &mut bpos).is_none()
                    {
                        break;
                    }
                }
                1 => {
                    let Some(&sub) = data.get(bpos) else { break };
                    bpos += 1;
                    if read_cstr_from(data, &mut bpos).is_none()
                        || skip_rap_value(data, &mut bpos, sub).is_none()
                    {
                        break;
                    }
                }
                2 => {
                    let Some(name) = read_cstr_from(data, &mut bpos) else { break };
                    let want = name.eq_ignore_ascii_case("requiredAddons");
                    match parse_rap_array(data, &mut bpos, want, 0) {
                        Some(items) if want => required.extend(items),
                        Some(_) => {}
                        None => break,
                    }
                }
                3 | 4 => {
                    if read_cstr_from(data, &mut bpos).is_none() {
                        break;
                    }
                }
                5 => {
                    if read_u32_le(data, &mut bpos).is_none() {
                        break;
                    }
                    let Some(name) = read_cstr_from(data, &mut bpos) else { break };
                    let want = name.eq_ignore_ascii_case("requiredAddons");
                    match parse_rap_array(data, &mut bpos, want, 0) {
                        Some(items) if want => required.extend(items),
                        Some(_) => {}
                        None => break,
                    }
                }
                _ => break,
            }
        }
    }

    (patches, required)
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Strips `//` and `/* ... */` comments outside quoted strings while preserving newlines.
fn strip_cpp_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_str = false;
    while let Some(ch) = chars.next() {
        if in_str {
            out.push(ch);
            if ch == '\\' {
                if let Some(&next) = chars.peek() {
                    if next == '"' || next == '\\' {
                        out.push(chars.next().unwrap());
                    }
                }
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_str = true;
                out.push(ch);
            }
            '/' => match chars.peek() {
                Some('/') => {
                    chars.next();
                    while let Some(&next) = chars.peek() {
                        if next == '\n' {
                            break;
                        }
                        chars.next();
                    }
                }
                Some('*') => {
                    chars.next();
                    out.push(' ');
                    while let Some(c) = chars.next() {
                        if c == '\n' {
                            out.push('\n');
                        } else if c == '*' && chars.peek() == Some(&'/') {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => out.push(ch),
            },
            _ => out.push(ch),
        }
    }
    out
}

/// Drops optional `#ifdef` / `#if` blocks and preprocessor directives while keeping `#ifndef` guards active.
fn strip_cpp_optional_ifdefs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cond_stack: Vec<bool> = Vec::new();
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start_matches([' ', '\t']);
        if let Some(after_hash) = trimmed.strip_prefix('#') {
            let dir_start = after_hash.trim_start_matches([' ', '\t']);
            let dir_len = dir_start
                .find(|c: char| !c.is_ascii_alphabetic())
                .unwrap_or(dir_start.len());
            let dir = dir_start[..dir_len].to_ascii_lowercase();
            match dir.as_str() {
                "ifdef" | "if" => cond_stack.push(false),
                "ifndef" => cond_stack.push(true),
                "elif" => {
                    if let Some(top) = cond_stack.last_mut() {
                        *top = false;
                    }
                }
                "else" => {
                    if let Some(top) = cond_stack.last_mut() {
                        *top = !*top;
                    }
                }
                "endif" => {
                    cond_stack.pop();
                }
                _ => {}
            }
            out.push('\n');
            continue;
        }
        if cond_stack.iter().all(|&active| active) {
            out.push_str(line);
        }
    }
    out
}

fn parse_cpp_cfg_patches(text: &str) -> (Vec<String>, Vec<String>) {
    let mut patches = Vec::new();
    let mut required = Vec::new();
    let cleaned = strip_cpp_optional_ifdefs(&strip_cpp_comments(text));
    let lower = cleaned.to_ascii_lowercase();
    let bytes = cleaned.as_bytes();
    let mut search_from = 0usize;
    let mut open_rel = None;
    while let Some(rel) = lower[search_from..].find("class") {
        let pos = search_from + rel;
        search_from = pos + 5;
        if pos > 0 && is_ident_byte(bytes[pos - 1]) {
            continue;
        }
        let after_class = &lower[pos + 5..];
        let trimmed = after_class.trim_start_matches([' ', '\t', '\r', '\n']);
        if trimmed.len() == after_class.len() {
            continue;
        }
        if let Some(after_name) = trimmed.strip_prefix("cfgpatches") {
            let next_ok = after_name
                .as_bytes()
                .first()
                .is_some_and(|&b| !is_ident_byte(b));
            if next_ok {
                let ws_trimmed = after_name.trim_start_matches([' ', '\t', '\r', '\n']);
                if ws_trimmed.starts_with('{') {
                    let body_start = cleaned.len() - ws_trimmed.len() + 1;
                    open_rel = Some(body_start);
                    break;
                }
            }
        }
    }
    let Some(body_start) = open_rel else {
        return (patches, required);
    };
    let body = &cleaned[body_start..];
    let body_bytes = body.as_bytes();
    let mut depth = 1i32;
    let mut end_idx = body_bytes.len();
    let mut bi = 0usize;
    let mut in_str = false;
    while bi < body_bytes.len() {
        let b = body_bytes[bi];
        if in_str {
            if b == b'\\' && bi + 1 < body_bytes.len() && (body_bytes[bi + 1] == b'"' || body_bytes[bi + 1] == b'\\') {
                bi += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
            bi += 1;
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    end_idx = bi;
                    break;
                }
            }
            _ => {}
        }
        bi += 1;
    }

    let section = &body[..end_idx];
    let sec_bytes = section.as_bytes();
    let sec_lower = section.to_ascii_lowercase();
    let mut i = 0usize;
    let mut cur_depth = 0i32;
    while i < sec_bytes.len() {
        match sec_bytes[i] {
            b'"' => {
                i += 1;
                while i < sec_bytes.len() {
                    if sec_bytes[i] == b'\\' && i + 1 < sec_bytes.len() && (sec_bytes[i + 1] == b'"' || sec_bytes[i + 1] == b'\\') {
                        i += 2;
                        continue;
                    }
                    if sec_bytes[i] == b'"' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
            b'{' => {
                cur_depth += 1;
                i += 1;
                continue;
            }
            b'}' => {
                cur_depth -= 1;
                i += 1;
                continue;
            }
            _ => {}
        }
        let at_word_start = i == 0 || !is_ident_byte(sec_bytes[i - 1]);
        if at_word_start && cur_depth == 0 && sec_lower[i..].starts_with("class") {
            let after = &section[i + 5..];
            let trimmed = after.trim_start_matches([' ', '\t', '\r', '\n']);
            if trimmed.len() < after.len() {
                let name_len = trimmed
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(trimmed.len());
                let name = &trimmed[..name_len];
                if !name.is_empty() {
                    patches.push(name.to_owned());
                }
                i += 5 + (after.len() - trimmed.len()) + name_len;
                continue;
            }
        }
        if at_word_start && cur_depth >= 1 && sec_lower[i..].starts_with("requiredaddons") {
            let after = &section[i + 14..];
            if let Some(lb) = after.find('{') {
                let between = &after[..lb];
                let valid_between = between
                    .bytes()
                    .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'[' | b']' | b'+' | b'='));
                if valid_between {
                    if let Some(rb_rel) = after[lb + 1..].find('}') {
                        let list = &after[lb + 1..lb + 1 + rb_rel];
                        // Decode quoted strings cleanly preserving UTF-8 chars.
                        let mut lchars = list.chars().peekable();
                        while let Some(c) = lchars.next() {
                            if c == '"' {
                                let mut cur = String::new();
                                while let Some(sc) = lchars.next() {
                                    if sc == '"' {
                                        if lchars.peek() == Some(&'"') {
                                            lchars.next();
                                            cur.push('"');
                                            continue;
                                        }
                                        break;
                                    }
                                    cur.push(sc);
                                }
                                if !cur.is_empty() {
                                    required.push(cur);
                                }
                            }
                        }
                        i += 14 + lb + 1 + rb_rel + 1;
                        continue;
                    }
                }
            }
        }
        i += 1;
    }
    (patches, required)
}

/// Decompresses an Arma/DayZ PBO LZSS (`Cprs`) entry and verifies its trailing 32-bit byte sum.
fn decompress_pbo_lzss(src: &[u8], expected_size: usize) -> Option<Vec<u8>> {
    if expected_size == 0 || expected_size > MAX_CONFIG_BYTES || src.len() < 5 {
        return None;
    }
    let limit = src.len() - 4;
    let stored_chk = u32::from_le_bytes(src[limit..].try_into().ok()?);
    let mut out = Vec::with_capacity(expected_size);
    let mut pos = 0usize;
    let mut flags = 0u32;
    while out.len() < expected_size && pos < limit {
        flags >>= 1;
        if (flags & 0x100) == 0 {
            flags = (src[pos] as u32) | 0xFF00;
            pos += 1;
            if pos >= limit {
                break;
            }
        }
        if flags & 1 != 0 {
            out.push(src[pos]);
            pos += 1;
        } else {
            if pos + 2 > limit {
                break;
            }
            let b1 = src[pos] as usize;
            let b2 = src[pos + 1] as usize;
            pos += 2;
            let rpos = b1 | ((b2 & 0xF0) << 4);
            let rlen = (b2 & 0x0F) + 3;
            if rpos == 0 {
                return None;
            }
            let start = out.len() as isize - rpos as isize;
            for k in 0..rlen {
                if out.len() >= expected_size {
                    break;
                }
                let idx = start + k as isize;
                out.push(if idx < 0 { 0x20 } else { out[idx as usize] });
            }
        }
    }
    if out.len() != expected_size {
        return None;
    }
    let mut sum_u = 0u32;
    let mut sum_s = 0u32;
    for &b in &out {
        sum_u = sum_u.wrapping_add(b as u32);
        sum_s = sum_s.wrapping_add((b as i8) as i32 as u32);
    }
    (sum_u == stored_chk || sum_s == stored_chk).then_some(out)
}

fn classify_config_entry(name: &str) -> Option<(String, bool)> {
    let norm = name.replace('/', "\\");
    let trimmed = norm.trim_start_matches('\\').to_ascii_lowercase();
    let (dir, file_name) = trimmed.rsplit_once('\\').unwrap_or(("", trimmed.as_str()));
    match file_name {
        "config.bin" => Some((dir.to_owned(), true)),
        "config.cpp" => Some((dir.to_owned(), false)),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct ConfigEntryLoc {
    rel: u64,
    disk_size: usize,
    orig_size: usize,
    compressed: bool,
}

struct ParsedPboHeader {
    prefix: Option<String>,
    prefix_file: Option<(u64, usize)>,
    data_base: u64,
    configs_by_dir: FxHashMap<String, (Vec<ConfigEntryLoc>, Vec<ConfigEntryLoc>)>,
}

enum HeaderParseResult {
    Complete(ParsedPboHeader),
    NeedMore,
    Invalid,
}

fn record_pbo_entry(
    name: &str,
    method: u32,
    orig: u32,
    size: u32,
    rel: u64,
    prefix_file: &mut Option<(u64, usize)>,
    configs_by_dir: &mut FxHashMap<String, (Vec<ConfigEntryLoc>, Vec<ConfigEntryLoc>)>,
) {
    let trimmed_norm = name.trim_start_matches(['\\', '/']).to_ascii_lowercase();
    if method == 0
        && (trimmed_norm == "$pboprefix$" || trimmed_norm == "$prefix$")
        && (size as usize) <= MAX_PREFIX_BYTES
    {
        *prefix_file = Some((rel, size as usize));
        return;
    }
    let Some((dir, is_bin)) = classify_config_entry(name) else {
        return;
    };
    let loc = if method == 0 && size > 0 && (size as usize) <= MAX_CONFIG_BYTES {
        ConfigEntryLoc {
            rel,
            disk_size: size as usize,
            orig_size: size as usize,
            compressed: false,
        }
    } else if method == PBO_CPRS_METHOD
        && size > 4
        && (size as usize) <= MAX_CONFIG_BYTES
        && orig > 0
        && (orig as usize) <= MAX_CONFIG_BYTES
    {
        ConfigEntryLoc {
            rel,
            disk_size: size as usize,
            orig_size: orig as usize,
            compressed: true,
        }
    } else {
        return;
    };
    let pair = configs_by_dir.entry(dir).or_default();
    let list = if is_bin { &mut pair.0 } else { &mut pair.1 };
    if list.len() < MAX_CONFIGS_PER_DIR {
        list.push(loc);
    }
}

fn parse_pbo_header(buf: &[u8]) -> HeaderParseResult {
    if buf.len() < 21 {
        return HeaderParseResult::Invalid;
    }
    let mut pos = 0usize;
    let mut prefix = None;
    let mut data_cursor = 0u64;
    let mut prefix_file = None;
    let mut configs_by_dir: FxHashMap<String, (Vec<ConfigEntryLoc>, Vec<ConfigEntryLoc>)> =
        FxHashMap::default();

    let (Some(first_name), Some(first_method), Some(first_orig), Some(_), Some(_), Some(first_size)) = (
        read_cstr_from(buf, &mut pos),
        read_u32_le(buf, &mut pos),
        read_u32_le(buf, &mut pos),
        read_u32_le(buf, &mut pos),
        read_u32_le(buf, &mut pos),
        read_u32_le(buf, &mut pos),
    ) else {
        return HeaderParseResult::NeedMore;
    };

    if first_name.is_empty() && first_method == PBO_EXT_METHOD {
        loop {
            let Some(key) = read_cstr_from(buf, &mut pos) else {
                return HeaderParseResult::NeedMore;
            };
            if key.is_empty() {
                break;
            }
            let Some(val) = read_cstr_from(buf, &mut pos) else {
                return HeaderParseResult::NeedMore;
            };
            if key.eq_ignore_ascii_case("prefix") {
                prefix = normalize_prefix(&val);
            }
        }
    } else if first_name.is_empty() {
        return HeaderParseResult::Invalid;
    } else {
        record_pbo_entry(
            &first_name,
            first_method,
            first_orig,
            first_size,
            0,
            &mut prefix_file,
            &mut configs_by_dir,
        );
        data_cursor += first_size as u64;
    }

    let mut count = 0usize;
    loop {
        if count > MAX_HEADER_ENTRIES {
            return HeaderParseResult::Invalid;
        }
        count += 1;
        let (Some(name), Some(method), Some(orig), Some(_), Some(_), Some(size)) = (
            read_cstr_from(buf, &mut pos),
            read_u32_le(buf, &mut pos),
            read_u32_le(buf, &mut pos),
            read_u32_le(buf, &mut pos),
            read_u32_le(buf, &mut pos),
            read_u32_le(buf, &mut pos),
        ) else {
            return HeaderParseResult::NeedMore;
        };
        if name.is_empty() {
            break;
        }
        record_pbo_entry(
            &name,
            method,
            orig,
            size,
            data_cursor,
            &mut prefix_file,
            &mut configs_by_dir,
        );
        data_cursor = data_cursor.saturating_add(size as u64);
    }

    HeaderParseResult::Complete(ParsedPboHeader {
        prefix,
        prefix_file,
        data_base: pos as u64,
        configs_by_dir,
    })
}

pub fn inspect_pbo(path: &Path) -> Option<PboMeta> {
    let mut file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    let max_hdr = file_len.min(MAX_HEADER_BYTES as u64) as usize;
    let init_read = max_hdr.min(INITIAL_HEADER_BYTES);
    let mut buf = vec![0u8; init_read];
    let n = file.read(&mut buf).ok()?;
    buf.truncate(n);

    let parsed = match parse_pbo_header(&buf) {
        HeaderParseResult::Complete(p) => p,
        HeaderParseResult::NeedMore if buf.len() < max_hdr => {
            let old_len = buf.len();
            buf.resize(max_hdr, 0);
            let mut filled = old_len;
            while filled < max_hdr {
                let got = file.read(&mut buf[filled..]).ok()?;
                if got == 0 {
                    break;
                }
                filled += got;
            }
            buf.truncate(filled);
            match parse_pbo_header(&buf) {
                HeaderParseResult::Complete(p) => p,
                _ => return None,
            }
        }
        _ => return None,
    };

    let data_base = parsed.data_base;
    let read_entry = |f: &mut File, rel: u64, len: usize| -> Option<Vec<u8>> {
        let abs = data_base.checked_add(rel)?;
        if abs.checked_add(len as u64)? > file_len {
            return None;
        }
        f.seek(SeekFrom::Start(abs)).ok()?;
        let mut out = vec![0u8; len];
        f.read_exact(&mut out).ok()?;
        Some(out)
    };

    let mut prefix = parsed.prefix;
    if prefix.is_none() {
        if let Some((rel, len)) = parsed.prefix_file {
            if let Some(bytes) = read_entry(&mut file, rel, len) {
                prefix = normalize_prefix(&String::from_utf8_lossy(&bytes));
            }
        }
    }

    let dirs: Vec<(Vec<ConfigEntryLoc>, Vec<ConfigEntryLoc>)> =
        parsed.configs_by_dir.into_values().collect();
    let mut has_valid_bin = vec![false; dirs.len()];
    let mut bin_reads: Vec<(usize, ConfigEntryLoc)> = Vec::new();
    for (dir_idx, (bins, _)) in dirs.iter().enumerate() {
        for &loc in bins {
            bin_reads.push((dir_idx, loc));
        }
    }
    bin_reads.sort_unstable_by_key(|&(_, loc)| loc.rel);

    let mut patches = Vec::new();
    let mut required_addons = Vec::new();
    let mut bytes_used = 0usize;

    let read_config_bytes = |f: &mut File, loc: ConfigEntryLoc, budget: &mut usize| -> Option<Vec<u8>> {
        let est = loc.disk_size.max(loc.orig_size);
        if budget.saturating_add(est) > MAX_TOTAL_CONFIG_BYTES {
            return None;
        }
        let raw = read_entry(f, loc.rel, loc.disk_size)?;
        let decoded = if loc.compressed {
            decompress_pbo_lzss(&raw, loc.orig_size)?
        } else {
            raw
        };
        *budget = budget.saturating_add(decoded.len());
        Some(decoded)
    };

    for (dir_idx, loc) in bin_reads {
        let Some(bytes) = read_config_bytes(&mut file, loc, &mut bytes_used) else {
            continue;
        };
        if bytes.len() >= 4 && &bytes[0..4] == b"\x00raP" {
            let (p, r) = parse_rap_cfg_patches(&bytes);
            patches.extend(p);
            required_addons.extend(r);
            has_valid_bin[dir_idx] = true;
        }
    }

    let mut cpp_reads: Vec<ConfigEntryLoc> = Vec::new();
    for (dir_idx, (_, cpps)) in dirs.into_iter().enumerate() {
        if has_valid_bin[dir_idx] {
            continue;
        }
        cpp_reads.extend(cpps);
    }
    cpp_reads.sort_unstable_by_key(|loc| loc.rel);

    for loc in cpp_reads {
        let Some(bytes) = read_config_bytes(&mut file, loc, &mut bytes_used) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let (p, r) = parse_cpp_cfg_patches(&text);
        patches.extend(p);
        required_addons.extend(r);
    }

    for p in &mut patches {
        *p = p.to_ascii_lowercase();
    }
    for r in &mut required_addons {
        *r = r.to_ascii_lowercase();
    }
    patches.sort_unstable();
    patches.dedup();
    required_addons.sort_unstable();
    required_addons.dedup();

    Some(PboMeta {
        file_name: path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_owned(),
        prefix,
        patches,
        required_addons,
    })
}

fn scan_mod_dir(dir: &Path) -> ModScanInfo {
    let addons = dir.join("addons");
    let addons_mtime = fs::metadata(&addons).and_then(|m| m.modified()).ok();
    let Ok(entries) = fs::read_dir(&addons) else {
        return ModScanInfo {
            addons_mtime,
            pbo_count: 0,
            pbos: Vec::new(),
        };
    };
    let mut pbos = Vec::new();
    let mut pbo_count = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pbo"))
        {
            pbo_count += 1;
            if let Some(meta) = inspect_pbo(&path) {
                pbos.push(meta);
            }
        }
    }
    ModScanInfo {
        addons_mtime,
        pbo_count,
        pbos,
    }
}

pub fn scan_mods_parallel(
    mods: &[ModScanInput],
    game_dir: &Path,
    prev: &ModGraphCache,
) -> ModGraphCache {
    let mut next_entries = FxHashMap::with_capacity_and_hasher(mods.len(), Default::default());
    let mut todo: Vec<(String, PathBuf)> = Vec::new();
    let mut seen_keys = FxHashSet::default();
    for m in mods {
        if m.path.starts_with("steam:") {
            continue;
        }
        let key = m.path.to_ascii_lowercase();
        if !seen_keys.insert(key.clone()) {
            continue;
        }
        let dir = if Path::new(&m.path).is_absolute() {
            PathBuf::from(&m.path)
        } else {
            game_dir.join(&m.path)
        };
        let cur_mtime = fs::metadata(dir.join("addons"))
            .and_then(|md| md.modified())
            .ok();
        if let Some(old) = prev.entries.get(&key) {
            if cur_mtime.is_some() && old.addons_mtime == cur_mtime {
                next_entries.insert(key, old.clone());
                continue;
            }
        }
        todo.push((key, dir));
    }

    if !todo.is_empty() {
        let n_workers = todo.len().min(
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4)
                .clamp(1, 8),
        );
        let results: std::sync::Mutex<Vec<(String, ModScanInfo)>> =
            std::sync::Mutex::new(Vec::with_capacity(todo.len()));
        let cursor = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..n_workers {
                let todo = &todo;
                let results = &results;
                let cursor = &cursor;
                scope.spawn(move || {
                    crate::winproc::set_below_normal_priority();
                    loop {
                        let idx = cursor.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((key, dir)) = todo.get(idx) else {
                            break;
                        };
                        let info = scan_mod_dir(dir);
                        results.lock().unwrap().push((key.clone(), info));
                    }
                });
            }
        });
        for (k, v) in results.into_inner().unwrap() {
            next_entries.insert(k, v);
        }
    }

    ModGraphCache {
        entries: next_entries,
    }
}

fn is_vanilla_addon(addon: &str) -> bool {
    addon.starts_with("dz_")
        || addon.starts_with("dayz_")
        || matches!(
            addon,
            "core"
                | "bin"
                | "scripts"
                | "gui"
                | "graphics"
                | "system"
                | "languagecore"
                | "worlds"
                | "bliss"
                | "enoch"
                | "sakhal"
                | "nasdara"
        )
}

pub fn analyze(mods: &[ModScanInput], cache: &ModGraphCache) -> ModGraphReport {
    let mut all_providers: FxHashMap<String, (usize, String)> = FxHashMap::default();
    let mut loaded_providers: FxHashMap<String, Vec<(usize, String)>> = FxHashMap::default();
    let mut prefix_order: Vec<String> = Vec::new();
    let mut prefix_claimants: FxHashMap<String, Vec<(usize, String)>> = FxHashMap::default();
    let mut patch_order: Vec<String> = Vec::new();
    let mut patch_claimants: FxHashMap<String, Vec<(usize, String)>> = FxHashMap::default();
    let mut prefix_collided_pairs: FxHashSet<(usize, usize)> = FxHashSet::default();
    let mut issues = Vec::new();
    let mut mod_warnings: FxHashMap<usize, Vec<String>> = FxHashMap::default();
    let mut scanned_mods = 0usize;
    let mut scanned_pbos = 0usize;

    // Pass 1: collect providers across all installed mods (enabled win priority).
    for (idx, m) in mods.iter().enumerate() {
        let Some(info) = cache.entries.get(&m.path.to_ascii_lowercase()) else {
            continue;
        };
        scanned_mods += 1;
        scanned_pbos += info.pbo_count;
        for pbo in &info.pbos {
            for patch in &pbo.patches {
                if m.enabled {
                    let list = loaded_providers.entry(patch.clone()).or_default();
                    if !matches!(list.last(), Some((last_idx, _)) if *last_idx == idx) {
                        list.push((idx, m.display.clone()));
                    }
                    all_providers
                        .entry(patch.clone())
                        .or_insert_with(|| (idx, m.display.clone()));
                } else {
                    all_providers
                        .entry(patch.clone())
                        .or_insert_with(|| (idx, m.display.clone()));
                }
            }
        }
    }

    // Pass 2: group prefix and patch collisions across enabled mods (deduped per mod).
    for (idx, m) in mods.iter().enumerate() {
        if !m.enabled {
            continue;
        }
        let Some(info) = cache.entries.get(&m.path.to_ascii_lowercase()) else {
            continue;
        };
        for pbo in &info.pbos {
            if let Some(prefix) = &pbo.prefix {
                let entry = prefix_claimants.entry(prefix.clone()).or_insert_with(|| {
                    prefix_order.push(prefix.clone());
                    Vec::new()
                });
                if !entry.iter().any(|(other_idx, _)| *other_idx == idx) {
                    entry.push((idx, m.display.clone()));
                }
            }
            for patch in &pbo.patches {
                let entry = patch_claimants.entry(patch.clone()).or_insert_with(|| {
                    patch_order.push(patch.clone());
                    Vec::new()
                });
                if !entry.iter().any(|(other_idx, _)| *other_idx == idx) {
                    entry.push((idx, m.display.clone()));
                }
            }
        }
    }

    type CollisionGroups = FxHashMap<Vec<usize>, (Vec<String>, Vec<(usize, String)>)>;
    let mut prefix_group_order: Vec<Vec<usize>> = Vec::new();
    let mut prefix_groups: CollisionGroups = FxHashMap::default();
    for prefix in prefix_order {
        let Some(claimants) = prefix_claimants.remove(&prefix) else {
            continue;
        };
        if claimants.len() < 2 {
            continue;
        }
        for i in 0..claimants.len() {
            for j in (i + 1)..claimants.len() {
                let a = claimants[i].0;
                let b = claimants[j].0;
                prefix_collided_pairs.insert((a.min(b), a.max(b)));
            }
        }
        let key: Vec<usize> = claimants.iter().map(|(i, _)| *i).collect();
        let entry = prefix_groups.entry(key.clone()).or_insert_with(|| {
            prefix_group_order.push(key);
            (Vec::new(), claimants)
        });
        entry.0.push(prefix);
    }

    for key in prefix_group_order {
        let Some((mut prefixes, claimants)) = prefix_groups.remove(&key) else {
            continue;
        };
        prefixes.sort_unstable();
        for &(midx, _) in &claimants {
            let others: Vec<String> = claimants
                .iter()
                .filter(|(i, _)| *i != midx)
                .map(|(_, n)| format!("\"{n}\""))
                .collect();
            let msg = if prefixes.len() == 1 {
                format!(
                    "PBO prefix conflict \"{}\" with {}",
                    prefixes[0],
                    others.join(", ")
                )
            } else {
                format!(
                    "{} PBO prefix conflicts (\"{}\", ...) with {}",
                    prefixes.len(),
                    prefixes[0],
                    others.join(", ")
                )
            };
            mod_warnings.entry(midx).or_default().push(msg);
        }
        issues.push(ModIssue::PrefixCollision {
            prefixes,
            mods: claimants,
        });
    }

    let mut patch_group_order: Vec<Vec<usize>> = Vec::new();
    let mut patch_groups: CollisionGroups = FxHashMap::default();
    for patch in patch_order {
        let Some(claimants) = patch_claimants.remove(&patch) else {
            continue;
        };
        if claimants.len() < 2 {
            continue;
        }
        let mut has_new_pair = false;
        for i in 0..claimants.len() {
            for j in (i + 1)..claimants.len() {
                let a = claimants[i].0;
                let b = claimants[j].0;
                if !prefix_collided_pairs.contains(&(a.min(b), a.max(b))) {
                    has_new_pair = true;
                    break;
                }
            }
            if has_new_pair {
                break;
            }
        }
        if !has_new_pair {
            continue;
        }
        let key: Vec<usize> = claimants.iter().map(|(i, _)| *i).collect();
        let entry = patch_groups.entry(key.clone()).or_insert_with(|| {
            patch_group_order.push(key);
            (Vec::new(), claimants)
        });
        entry.0.push(patch);
    }

    for key in patch_group_order {
        let Some((mut patches, claimants)) = patch_groups.remove(&key) else {
            continue;
        };
        patches.sort_unstable();
        for &(midx, _) in &claimants {
            let others: Vec<String> = claimants
                .iter()
                .filter(|(i, _)| *i != midx)
                .map(|(_, n)| format!("\"{n}\""))
                .collect();
            let msg = if patches.len() == 1 {
                format!(
                    "Duplicate CfgPatches \"{}\" with {}",
                    patches[0],
                    others.join(", ")
                )
            } else {
                format!(
                    "{} duplicate CfgPatches classes (\"{}\", ...) with {}",
                    patches.len(),
                    patches[0],
                    others.join(", ")
                )
            };
            mod_warnings.entry(midx).or_default().push(msg);
        }
        issues.push(ModIssue::PatchCollision {
            patches,
            mods: claimants,
        });
    }

    // Pass 3: missing dependencies and load-order issues for enabled mods.
    let mut reported_missing: FxHashSet<(usize, String)> = FxHashSet::default();
    let mut reported_order: FxHashSet<(usize, usize)> = FxHashSet::default();
    let mut seen_dep_edges: FxHashSet<(usize, usize)> = FxHashSet::default();
    let mut dep_edges: Vec<(usize, usize)> = Vec::new();
    let mut seen_dep_reqs: FxHashSet<(Vec<usize>, usize)> = FxHashSet::default();
    let mut dep_reqs: Vec<(Vec<usize>, usize)> = Vec::new();
    for (idx, m) in mods.iter().enumerate() {
        if !m.enabled {
            continue;
        }
        let Some(info) = cache.entries.get(&m.path.to_ascii_lowercase()) else {
            continue;
        };
        let mut self_patches = FxHashSet::default();
        for pbo in &info.pbos {
            for p in &pbo.patches {
                self_patches.insert(p.as_str());
            }
        }
        for pbo in &info.pbos {
            for addon in &pbo.required_addons {
                if is_vanilla_addon(addon) || self_patches.contains(addon.as_str()) {
                    continue;
                }
                match loaded_providers.get(addon) {
                    Some(providers) => {
                        let prov_indices: Vec<usize> = providers
                            .iter()
                            .map(|(i, _)| *i)
                            .filter(|&i| i != idx)
                            .collect();
                        if !prov_indices.is_empty()
                            && seen_dep_reqs.insert((prov_indices.clone(), idx))
                        {
                            dep_reqs.push((prov_indices, idx));
                        }
                        let (dep_idx, dep_name) = &providers[0];
                        if *dep_idx != idx && seen_dep_edges.insert((*dep_idx, idx)) {
                            dep_edges.push((*dep_idx, idx));
                        }
                        if *dep_idx > idx && reported_order.insert((idx, *dep_idx)) {
                            mod_warnings.entry(idx).or_default().push(format!(
                                "Loads before dependency \"{dep_name}\" ({addon})"
                            ));
                            issues.push(ModIssue::LoadOrder {
                                mod_idx: idx,
                                mod_name: m.display.clone(),
                                addon: addon.clone(),
                                dep_idx: *dep_idx,
                                dep_name: dep_name.clone(),
                            });
                        }
                    }
                    None => {
                        if reported_missing.insert((idx, addon.clone())) {
                            let provider = all_providers.get(addon).cloned();
                            let note = match &provider {
                                Some((_, pname)) => {
                                    format!("Requires \"{addon}\" (enable \"{pname}\")")
                                }
                                None => format!("Requires missing addon \"{addon}\""),
                            };
                            mod_warnings.entry(idx).or_default().push(note);
                            issues.push(ModIssue::MissingDependency {
                                mod_idx: idx,
                                mod_name: m.display.clone(),
                                addon: addon.clone(),
                                provider,
                            });
                        }
                    }
                }
            }
        }
    }

    ModGraphReport {
        issues,
        mod_warnings,
        dep_edges,
        dep_reqs,
        scanned_mods,
        scanned_pbos,
    }
}

fn reach_unvisited(start: usize, graph: &[Vec<usize>], visited: &[bool]) -> FxHashSet<usize> {
    let mut seen = FxHashSet::default();
    let mut stack = vec![start];
    seen.insert(start);
    while let Some(u) = stack.pop() {
        for &v in &graph[u] {
            if !visited[v] && seen.insert(v) {
                stack.push(v);
            }
        }
    }
    seen
}

fn effective_dep_reqs(total_len: usize, report: &ModGraphReport) -> Vec<(Vec<usize>, usize)> {
    let mut seen: FxHashSet<(Vec<usize>, usize)> = FxHashSet::default();
    let mut reqs = Vec::new();
    if !report.dep_reqs.is_empty() {
        for (providers, user) in &report.dep_reqs {
            if *user >= total_len {
                continue;
            }
            let mut clean: Vec<usize> = providers
                .iter()
                .copied()
                .filter(|&p| p < total_len && p != *user)
                .collect();
            clean.sort_unstable();
            clean.dedup();
            if !clean.is_empty() && seen.insert((clean.clone(), *user)) {
                reqs.push((clean, *user));
            }
        }
    } else {
        for (dep, user) in report.dep_edges.iter().copied().chain(
            report.issues.iter().filter_map(|i| match i {
                ModIssue::LoadOrder {
                    mod_idx, dep_idx, ..
                } => Some((*dep_idx, *mod_idx)),
                _ => None,
            }),
        ) {
            if dep < total_len && user < total_len && dep != user {
                let single = vec![dep];
                if seen.insert((single.clone(), user)) {
                    reqs.push((single, user));
                }
            }
        }
    }
    reqs
}

fn or_kahn_order(
    total_len: usize,
    nodes: &[usize],
    all_reqs: &[(Vec<usize>, usize)],
    pre_satisfied_before: Option<usize>,
) -> Vec<usize> {
    use std::{cmp::Reverse, collections::BinaryHeap};

    let mut in_scope = vec![false; total_len];
    for &u in nodes {
        in_scope[u] = true;
    }

    let mut scoped_reqs: Vec<(Vec<usize>, usize)> = Vec::new();
    let mut remaining_reqs = vec![0usize; total_len];
    let mut provider_to_reqs: Vec<Vec<usize>> = vec![Vec::new(); total_len];
    for (providers, user) in all_reqs {
        if !in_scope[*user] {
            continue;
        }
        if let Some(cutoff) = pre_satisfied_before {
            if providers.iter().any(|&p| p < cutoff) {
                continue;
            }
        }
        let scoped_providers: Vec<usize> = providers
            .iter()
            .copied()
            .filter(|&p| in_scope[p] && p != *user)
            .collect();
        if scoped_providers.is_empty() {
            continue;
        }
        let rid = scoped_reqs.len();
        for &p in &scoped_providers {
            provider_to_reqs[p].push(rid);
        }
        remaining_reqs[*user] += 1;
        scoped_reqs.push((scoped_providers, *user));
    }

    let mut satisfied = vec![false; scoped_reqs.len()];
    let mut ready: BinaryHeap<Reverse<usize>> = nodes
        .iter()
        .copied()
        .filter(|&u| remaining_reqs[u] == 0)
        .map(Reverse)
        .collect();
    let mut visited = vec![false; total_len];
    let mut out = Vec::with_capacity(nodes.len());

    let unlock = |u: usize,
                  satisfied: &mut [bool],
                  remaining_reqs: &mut [usize],
                  visited: &[bool],
                  ready: &mut BinaryHeap<Reverse<usize>>| {
        for &rid in &provider_to_reqs[u] {
            if !satisfied[rid] {
                satisfied[rid] = true;
                let user = scoped_reqs[rid].1;
                remaining_reqs[user] = remaining_reqs[user].saturating_sub(1);
                if remaining_reqs[user] == 0 && !visited[user] {
                    ready.push(Reverse(user));
                }
            }
        }
    };

    while out.len() < nodes.len() {
        if let Some(Reverse(u)) = ready.pop() {
            if visited[u] {
                continue;
            }
            visited[u] = true;
            out.push(u);
            unlock(u, &mut satisfied, &mut remaining_reqs, &visited, &mut ready);
        } else {
            // Genuine cycle: build residual edges from the earliest unvisited provider
            // of each unsatisfied requirement and emit a source SCC in index order.
            let mut adj: Vec<Vec<usize>> = vec![Vec::new(); total_len];
            let mut radj: Vec<Vec<usize>> = vec![Vec::new(); total_len];
            for (rid, (providers, user)) in scoped_reqs.iter().enumerate() {
                if satisfied[rid] || visited[*user] {
                    continue;
                }
                if let Some(&p) = providers.iter().filter(|&&p| !visited[p]).min() {
                    adj[p].push(*user);
                    radj[*user].push(p);
                }
            }
            let Some(mut cand) = nodes.iter().copied().find(|&u| !visited[u]) else {
                break;
            };
            let scc: Vec<usize> = loop {
                let fwd = reach_unvisited(cand, &adj, &visited);
                let bwd = reach_unvisited(cand, &radj, &visited);
                if let Some(&pred) = bwd.iter().filter(|&&u| !fwd.contains(&u)).min() {
                    cand = pred;
                    continue;
                }
                let mut comp: Vec<usize> = bwd.into_iter().collect();
                comp.sort_unstable();
                break comp;
            };
            for &u in &scc {
                visited[u] = true;
                out.push(u);
            }
            for &u in &scc {
                unlock(u, &mut satisfied, &mut remaining_reqs, &visited, &mut ready);
            }
        }
    }
    out
}

/// Computes a new order for mod indices using stable disjunctive OR-Kahn topological sorting
/// over all enabled requirements, breaking false multi-provider cycles, preserving existing
/// order for unrelated mods, and emitting source SCCs cleanly on genuine cycles.
pub fn compute_reordered_indices(total_len: usize, report: &ModGraphReport) -> Vec<usize> {
    let identity: Vec<usize> = (0..total_len).collect();
    if report.load_order_count() == 0 {
        return identity;
    }
    let reqs = effective_dep_reqs(total_len, report);
    if reqs.is_empty() {
        return identity;
    }
    or_kahn_order(total_len, &identity, &reqs, None)
}

/// Computes a single load-order fix moving `dep_idx` together with any transitive unsatisfied
/// dependencies ahead of `user_idx`, ordered internally with OR-Kahn. Returns the identity
/// order when `user_idx` is a hard ancestor of `dep_idx` (circular dependency).
pub fn compute_single_order_fix(
    total_len: usize,
    report: &ModGraphReport,
    dep_idx: usize,
    user_idx: usize,
) -> Vec<usize> {
    let identity: Vec<usize> = (0..total_len).collect();
    if dep_idx >= total_len || user_idx >= total_len || dep_idx <= user_idx {
        return identity;
    }
    let reqs = effective_dep_reqs(total_len, report);
    if reqs.is_empty() {
        return identity;
    }
    let mut reqs_by_user: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
    for (rid, (_, user)) in reqs.iter().enumerate() {
        reqs_by_user.entry(*user).or_default().push(rid);
    }

    let mut in_s = vec![false; total_len];
    in_s[dep_idx] = true;
    let mut stack = vec![dep_idx];
    while let Some(v) = stack.pop() {
        let Some(rids) = reqs_by_user.get(&v) else {
            continue;
        };
        for &rid in rids {
            let providers = &reqs[rid].0;
            if providers.iter().any(|&p| p < user_idx || in_s[p]) {
                continue;
            }
            let Some(&next_dep) = providers.iter().find(|&&p| p != user_idx) else {
                // `user_idx` is the only provider for a required ancestor -> genuine cycle.
                return identity;
            };
            in_s[next_dep] = true;
            stack.push(next_dep);
        }
    }

    let s_nodes: Vec<usize> = (0..total_len).filter(|&i| in_s[i]).collect();
    let ordered_s = or_kahn_order(total_len, &s_nodes, &reqs, Some(user_idx));
    let mut out = Vec::with_capacity(total_len);
    out.extend(0..user_idx);
    out.extend(ordered_s);
    out.extend((user_idx..total_len).filter(|&i| !in_s[i]));
    out
}

/// Verifies that `new_order` is a valid permutation that strictly lowers the number of
/// `LoadOrder` conflicts without introducing any brand-new `(mod_path, dep_path)` conflict.
pub fn is_safe_order_improvement(
    mods: &[ModScanInput],
    new_order: &[usize],
    cache: &ModGraphCache,
) -> Option<(usize, usize)> {
    if new_order.len() != mods.len() {
        return None;
    }
    let mut seen = vec![false; mods.len()];
    for &idx in new_order {
        if idx >= mods.len() || seen[idx] {
            return None;
        }
        seen[idx] = true;
    }
    let before = analyze(mods, cache);
    let before_count = before.load_order_count();
    let before_pairs: FxHashSet<(String, String)> = before
        .issues
        .iter()
        .filter_map(|i| match i {
            ModIssue::LoadOrder {
                mod_idx, dep_idx, ..
            } => Some((
                mods[*mod_idx].path.to_ascii_lowercase(),
                mods[*dep_idx].path.to_ascii_lowercase(),
            )),
            _ => None,
        })
        .collect();
    let reordered: Vec<ModScanInput> = new_order.iter().map(|&i| mods[i].clone()).collect();
    let after = analyze(&reordered, cache);
    let after_count = after.load_order_count();
    if after_count >= before_count {
        return None;
    }
    for issue in &after.issues {
        if let ModIssue::LoadOrder {
            mod_idx, dep_idx, ..
        } = issue
        {
            let pair = (
                reordered[*mod_idx].path.to_ascii_lowercase(),
                reordered[*dep_idx].path.to_ascii_lowercase(),
            );
            if !before_pairs.contains(&pair) {
                return None;
            }
        }
    }
    Some((before_count, after_count))
}

#[allow(clippy::enum_variant_names)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictStrategy {
    KeepWorkshop,
    KeepLocal,
    KeepEarlier,
}

/// Returns sorted enabled mod indices to disable so every `PrefixCollision`
/// and `PatchCollision` in `report` is resolved.
pub fn compute_conflict_disables(
    mods: &[ModScanInput],
    is_workshop: &[bool],
    report: &ModGraphReport,
    strategy: ConflictStrategy,
) -> Vec<usize> {
    let n = mods.len();
    let mut dependents: Vec<FxHashSet<usize>> = vec![FxHashSet::default(); n];
    if !report.dep_reqs.is_empty() {
        for (providers, user) in &report.dep_reqs {
            if *user >= n {
                continue;
            }
            for &dep in providers {
                if dep < n && dep != *user {
                    dependents[dep].insert(*user);
                }
            }
        }
    } else {
        for &(dep, user) in &report.dep_edges {
            if dep < n && user < n && dep != user {
                dependents[dep].insert(user);
            }
        }
    }
    let dependents_count: Vec<usize> = dependents.into_iter().map(|s| s.len()).collect();
    let keep_rank = |i: usize| -> (u8, usize, usize) {
        let ws = is_workshop.get(i).copied().unwrap_or(false);
        match strategy {
            ConflictStrategy::KeepEarlier => (0, 0, i),
            ConflictStrategy::KeepWorkshop => (u8::from(!ws), usize::MAX - dependents_count[i], i),
            ConflictStrategy::KeepLocal => (u8::from(ws), usize::MAX - dependents_count[i], i),
        }
    };

    let mut disabled = vec![false; n];
    for issue in &report.issues {
        let group = match issue {
            ModIssue::PrefixCollision { mods: group, .. }
            | ModIssue::PatchCollision { mods: group, .. } => group,
            _ => continue,
        };
        let active: Vec<usize> = group
            .iter()
            .map(|(i, _)| *i)
            .filter(|&i| i < n && mods[i].enabled && !disabled[i])
            .collect();
        if active.len() <= 1 {
            continue;
        }
        let keep = *active.iter().min_by_key(|&&i| keep_rank(i)).unwrap();
        for i in active {
            if i != keep {
                disabled[i] = true;
            }
        }
    }
    (0..n).filter(|&i| disabled[i]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_cstr(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(s.as_bytes());
        out.push(0);
    }

    fn build_rap_config(patch: &str, required: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"\x00raP");
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&8u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // enum offset

        // Root class
        push_cstr(&mut out, "");
        out.push(1); // 1 entry: CfgPatches
        out.push(0); // Class
        push_cstr(&mut out, "CfgPatches");
        let cp_off_pos = out.len();
        out.extend_from_slice(&0u32.to_le_bytes());

        // CfgPatches body
        let cp_off = out.len() as u32;
        out[cp_off_pos..cp_off_pos + 4].copy_from_slice(&cp_off.to_le_bytes());
        push_cstr(&mut out, "");
        out.push(1); // 1 patch class
        out.push(0); // Class
        push_cstr(&mut out, patch);
        let p_off_pos = out.len();
        out.extend_from_slice(&0u32.to_le_bytes());

        // Patch body
        let p_off = out.len() as u32;
        out[p_off_pos..p_off_pos + 4].copy_from_slice(&p_off.to_le_bytes());
        push_cstr(&mut out, "");
        out.push(1); // 1 entry: requiredAddons
        out.push(2); // Array
        push_cstr(&mut out, "requiredAddons");
        out.push(required.len() as u8);
        for req in required {
            out.push(0); // string element
            push_cstr(&mut out, req);
        }
        out
    }

    fn write_pbo_entries(path: &Path, prefix: &str, entries: &[(&str, u32, u32, &[u8])]) {
        let mut pbo = Vec::new();
        pbo.push(0);
        pbo.extend_from_slice(&PBO_EXT_METHOD.to_le_bytes());
        pbo.extend_from_slice(&[0u8; 16]);
        push_cstr(&mut pbo, "prefix");
        push_cstr(&mut pbo, prefix);
        pbo.push(0);
        for &(entry_name, method, orig_size, body) in entries {
            push_cstr(&mut pbo, entry_name);
            pbo.extend_from_slice(&method.to_le_bytes());
            pbo.extend_from_slice(&orig_size.to_le_bytes());
            pbo.extend_from_slice(&0u32.to_le_bytes());
            pbo.extend_from_slice(&0u32.to_le_bytes());
            pbo.extend_from_slice(&(body.len() as u32).to_le_bytes());
        }
        pbo.extend_from_slice(&[0u8; 21]);
        for &(_, _, _, body) in entries {
            pbo.extend_from_slice(body);
        }
        fs::write(path, pbo).unwrap();
    }

    fn write_pbo(path: &Path, prefix: &str, entry_name: &str, body: &[u8]) {
        write_pbo_entries(path, prefix, &[(entry_name, 0, body.len() as u32, body)]);
    }

    fn encode_pbo_lzss_test(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut i = 0usize;
        while i < data.len() {
            let flag_pos = out.len();
            out.push(0);
            let mut flags = 0u8;
            for bit in 0..8 {
                if i >= data.len() {
                    break;
                }
                // Use a back-reference when a 4+ byte match exists in the recent window.
                let mut best_off = 0usize;
                let mut best_len = 0usize;
                let win_start = i.saturating_sub(255);
                for j in win_start..i {
                    let mut mlen = 0usize;
                    while mlen < 18 && i + mlen < data.len() && data[j + mlen] == data[i + mlen] {
                        mlen += 1;
                    }
                    if mlen >= 4 && mlen > best_len {
                        best_off = i - j;
                        best_len = mlen;
                    }
                }
                if best_len >= 3 {
                    let b1 = (best_off & 0xFF) as u8;
                    let b2 = (((best_off >> 8) & 0x0F) << 4 | (best_len - 3)) as u8;
                    out.push(b1);
                    out.push(b2);
                    i += best_len;
                } else {
                    flags |= 1 << bit;
                    out.push(data[i]);
                    i += 1;
                }
            }
            out[flag_pos] = flags;
        }
        let chk = data.iter().fold(0u32, |a, &b| a.wrapping_add(b as u32));
        out.extend_from_slice(&chk.to_le_bytes());
        out
    }

    #[test]
    fn detects_missing_order_collision_and_ignores_vanilla() {
        let root = std::env::temp_dir().join(format!("dayz-graph-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let a = root.join("@ModA/addons");
        let b = root.join("@ModB/addons");
        let c = root.join("@ModC/addons");
        let d = root.join("@ModDup/addons");
        for dir in [&a, &b, &c, &d] {
            fs::create_dir_all(dir).unwrap();
        }
        // ModA depends on ModB (wrong order!) and vanilla DZ_Data (ignored!) and disabled ModC
        write_pbo(
            &a.join("a.pbo"),
            r"MyTeam\ModA",
            "config.bin",
            &build_rap_config("ModA_Patch", &["DZ_Data", "ModB_Patch", "ModC_Patch"]),
        );
        // ModB provides ModB_Patch
        write_pbo(
            &b.join("b.pbo"),
            r"MyTeam\ModB",
            "config.bin",
            &build_rap_config("ModB_Patch", &["DZ_Scripts"]),
        );
        // ModC uses config.cpp and is disabled
        let cpp = r#"class CfgPatches { class ModC_Patch { units[]={}; requiredAddons[]={"DZ_Data"}; }; };"#;
        write_pbo(&c.join("c.pbo"), r"MyTeam\ModC", "config.cpp", cpp.as_bytes());
        // ModDup collides on ModB's prefix
        write_pbo(
            &d.join("d.pbo"),
            r"myteam/modb/",
            "config.bin",
            &build_rap_config("ModDup_Patch", &[]),
        );

        let inputs = vec![
            ModScanInput {
                path: root.join("@ModA").display().to_string(),
                display: "ModA".into(),
                enabled: true,
            },
            ModScanInput {
                path: root.join("@ModB").display().to_string(),
                display: "ModB".into(),
                enabled: true,
            },
            ModScanInput {
                path: root.join("@ModDup").display().to_string(),
                display: "ModDup".into(),
                enabled: true,
            },
            ModScanInput {
                path: root.join("@ModC").display().to_string(),
                display: "ModC".into(),
                enabled: false,
            },
        ];

        let cache = scan_mods_parallel(&inputs, &root, &ModGraphCache::default());
        let report = analyze(&inputs, &cache);
        assert!(report.issues.iter().any(|i| matches!(
            i,
            ModIssue::LoadOrder { mod_idx: 0, dep_idx: 1, .. }
        )));
        assert!(report.issues.iter().any(|i| matches!(
            i,
            ModIssue::MissingDependency { mod_idx: 0, addon, provider: Some((3, _)), .. }
            if addon == "modc_patch"
        )));
        assert!(report.issues.iter().any(|i| matches!(
            i,
            ModIssue::PrefixCollision { prefixes, mods }
            if prefixes.len() == 1 && prefixes[0] == r"myteam\modb" && mods.len() == 2
        )));
        assert!(!report.issues.iter().any(|i| matches!(
            i,
            ModIssue::MissingDependency { addon, .. } if addon.starts_with("dz_")
        )));

        let fixed = compute_reordered_indices(inputs.len(), &report);
        assert_eq!(fixed[0], 1); // ModB moved before ModA
        assert_eq!(fixed[1], 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn subfolder_config_bin_self_provides_stub_dependency() {
        let root = std::env::temp_dir().join(format!("dayz-graph-subcfg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let addons = root.join("@MMG/addons");
        fs::create_dir_all(&addons).unwrap();
        let main_cfg = build_rap_config("MMG_Storage", &["DZ_Data", "CodeLock"]);
        let stub_cfg = build_rap_config("CodeLock", &[]);
        write_pbo_entries(
            &addons.join("mmg_storage.pbo"),
            r"MMG\Storage",
            &[
                ("config.bin", 0, main_cfg.len() as u32, &main_cfg),
                (
                    r"scripts\dependency\config.bin",
                    0,
                    stub_cfg.len() as u32,
                    &stub_cfg,
                ),
            ],
        );
        let inputs = vec![ModScanInput {
            path: root.join("@MMG").display().to_string(),
            display: "MMG Base Storage".into(),
            enabled: true,
        }];
        let cache = scan_mods_parallel(&inputs, &root, &ModGraphCache::default());
        let report = analyze(&inputs, &cache);
        assert!(
            !report
                .issues
                .iter()
                .any(|i| matches!(i, ModIssue::MissingDependency { .. })),
            "unexpected missing deps: {:?}",
            report.issues
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cpp_parser_ignores_comments_and_ifdef_optional_deps() {
        let cpp = r#"
class CfgPatches {
    class MyMod_Patch {
        units[] = {};
        requiredAddons[] = {
            // "Backpack_1"
            /* "FakeDep" */
            "RealDep",
#ifdef MuchCarKey
            "MuchCarKey",
#endif
#if 1
            "IfBlockDep",
#endif
#ifndef MY_GUARD
            "GuardDep",
#endif
            "Another//NotComment"
        };
        note = "class NotAPatch { requiredAddons[] = {\"No\"}; }";
    };
};
"#;
        let (patches, required) = parse_cpp_cfg_patches(cpp);
        assert_eq!(patches, vec!["MyMod_Patch"]);
        let lower: Vec<String> = required.into_iter().map(|s| s.to_ascii_lowercase()).collect();
        assert_eq!(lower, vec!["realdep", "guarddep", "another//notcomment"]);
    }

    #[test]
    fn prefers_config_bin_over_sibling_config_cpp() {
        let root = std::env::temp_dir().join(format!("dayz-graph-prefbin-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let addons = root.join("@Fish/addons");
        fs::create_dir_all(&addons).unwrap();
        let bin_cfg = build_rap_config("gebsTools", &["DZ_Gear_Tools"]);
        let cpp_cfg = br#"class CfgPatches { class gebsTools { requiredAddons[] = { "Backpack_1" }; }; };"#;
        write_pbo_entries(
            &addons.join("gebsfish.pbo"),
            r"gebsfish",
            &[
                (r"data\tools\config.bin", 0, bin_cfg.len() as u32, &bin_cfg),
                (r"data\tools\config.cpp", 0, cpp_cfg.len() as u32, cpp_cfg),
            ],
        );
        let meta = inspect_pbo(&addons.join("gebsfish.pbo")).unwrap();
        assert_eq!(meta.patches, vec!["gebstools"]);
        assert_eq!(meta.required_addons, vec!["dz_gear_tools"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn decompresses_lzss_compressed_config_bin() {
        let root = std::env::temp_dir().join(format!("dayz-graph-lzss-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let addons = root.join("@Comp/addons");
        fs::create_dir_all(&addons).unwrap();
        let raw_cfg = build_rap_config("Compressed_Patch", &["DZ_Data", "DZ_Data", "SomeDep"]);
        let cprs = encode_pbo_lzss_test(&raw_cfg);
        write_pbo_entries(
            &addons.join("comp.pbo"),
            r"comp\mod",
            &[("config.bin", PBO_CPRS_METHOD, raw_cfg.len() as u32, &cprs)],
        );
        let meta = inspect_pbo(&addons.join("comp.pbo")).unwrap();
        assert_eq!(meta.patches, vec!["compressed_patch"]);
        assert_eq!(meta.required_addons, vec!["dz_data", "somedep"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn groups_multi_mod_prefix_collision_and_dedups_patch_collision() {
        let root = std::env::temp_dir().join(format!("dayz-graph-group-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let names = ["Mod1", "Mod2", "Mod3", "Mod4"];
        let mut inputs = Vec::new();
        for (i, nm) in names.iter().enumerate() {
            let ad = root.join(format!("@{nm}/addons"));
            fs::create_dir_all(&ad).unwrap();
            let shared = build_rap_config("Shared_Patch", &[]);
            write_pbo(&ad.join("shared.pbo"), "shared_assets", "config.bin", &shared);
            if i == 0 || i == 2 {
                let weather = build_rap_config("Weather_Patch", &[]);
                write_pbo(&ad.join("weather.pbo"), "shared_weather", "config.bin", &weather);
                let sky = build_rap_config("WeatherSky_Patch", &[]);
                write_pbo(&ad.join("sky.pbo"), "shared_weather_sky", "config.bin", &sky);
            }
            inputs.push(ModScanInput {
                path: root.join(format!("@{nm}")).display().to_string(),
                display: (*nm).to_owned(),
                enabled: true,
            });
        }
        let cache = scan_mods_parallel(&inputs, &root, &ModGraphCache::default());
        let report = analyze(&inputs, &cache);
        let prefix_cols: Vec<_> = report
            .issues
            .iter()
            .filter_map(|i| match i {
                ModIssue::PrefixCollision { prefixes, mods } => {
                    Some((prefixes.clone(), mods.len()))
                }
                _ => None,
            })
            .collect();
        let patch_cols = report
            .issues
            .iter()
            .filter(|i| matches!(i, ModIssue::PatchCollision { .. }))
            .count();
        assert_eq!(
            prefix_cols,
            vec![
                (vec!["shared_assets".to_owned()], 4),
                (
                    vec!["shared_weather".to_owned(), "shared_weather_sky".to_owned()],
                    2
                ),
            ]
        );
        assert_eq!(patch_cols, 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reorders_transitive_chain_in_single_click() {
        let root = std::env::temp_dir().join(format!("dayz-graph-chain-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let specs = [
            ("Unrelated", "Unrelated_Patch", &[][..]),
            ("ModC", "ModC_Patch", &["ModB_Patch"][..]),
            ("ModA", "ModA_Patch", &[][..]),
            ("ModB", "ModB_Patch", &["ModA_Patch"][..]),
        ];
        let mut inputs = Vec::new();
        for (name, patch, reqs) in specs {
            let ad = root.join(format!("@{name}/addons"));
            fs::create_dir_all(&ad).unwrap();
            let cfg = build_rap_config(patch, reqs);
            write_pbo(&ad.join("mod.pbo"), name, "config.bin", &cfg);
            inputs.push(ModScanInput {
                path: root.join(format!("@{name}")).display().to_string(),
                display: name.to_owned(),
                enabled: true,
            });
        }
        let cache = scan_mods_parallel(&inputs, &root, &ModGraphCache::default());
        let report = analyze(&inputs, &cache);
        assert_eq!(report.load_order_count(), 1); // Only ModB -> ModC violated initially.
        let new_order = compute_reordered_indices(inputs.len(), &report);
        let reordered: Vec<ModScanInput> = new_order.into_iter().map(|i| inputs[i].clone()).collect();
        let after = analyze(&reordered, &cache);
        assert_eq!(after.load_order_count(), 0, "remaining: {:?}", after.issues);
        let pos = |n: &str| reordered.iter().position(|m| m.display == n).unwrap();
        assert_eq!(pos("Unrelated"), 0);
        assert!(pos("ModA") < pos("ModB"));
        assert!(pos("ModB") < pos("ModC"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reorder_handles_circular_dependency_without_dropping_mods() {
        let root = std::env::temp_dir().join(format!("dayz-graph-cycle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let specs = [
            ("ModZ", "ModZ_Patch", &["ModX_Patch"][..]),
            ("ModX", "ModX_Patch", &["ModY_Patch"][..]),
            ("ModY", "ModY_Patch", &["ModX_Patch"][..]),
        ];
        let mut inputs = Vec::new();
        for (name, patch, reqs) in specs {
            let ad = root.join(format!("@{name}/addons"));
            fs::create_dir_all(&ad).unwrap();
            let cfg = build_rap_config(patch, reqs);
            write_pbo(&ad.join("mod.pbo"), name, "config.bin", &cfg);
            inputs.push(ModScanInput {
                path: root.join(format!("@{name}")).display().to_string(),
                display: name.to_owned(),
                enabled: true,
            });
        }
        let cache = scan_mods_parallel(&inputs, &root, &ModGraphCache::default());
        let report = analyze(&inputs, &cache);
        let new_order = compute_reordered_indices(inputs.len(), &report);
        let mut sorted = new_order.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, vec![0, 1, 2]);
        let reordered: Vec<ModScanInput> = new_order.into_iter().map(|i| inputs[i].clone()).collect();
        let pos = |n: &str| reordered.iter().position(|m| m.display == n).unwrap();
        assert!(pos("ModX") < pos("ModZ"));
        assert!(pos("ModY") < pos("ModZ"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn single_order_fix_pulls_transitive_dependencies_without_creating_new_conflicts() {
        let mut cache = ModGraphCache::default();
        let inputs = vec![
            ModScanInput {
                path: "c".into(),
                display: "ModC".into(),
                enabled: true,
            },
            ModScanInput {
                path: "a".into(),
                display: "ModA".into(),
                enabled: true,
            },
            ModScanInput {
                path: "b".into(),
                display: "ModB".into(),
                enabled: true,
            },
        ];
        cache.entries.insert(
            "a".into(),
            ModScanInfo {
                pbos: vec![PboMeta {
                    patches: vec!["pa".into()],
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        cache.entries.insert(
            "b".into(),
            ModScanInfo {
                pbos: vec![PboMeta {
                    patches: vec!["pb".into()],
                    required_addons: vec!["pa".into()],
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        cache.entries.insert(
            "c".into(),
            ModScanInfo {
                pbos: vec![PboMeta {
                    patches: vec!["pc".into()],
                    required_addons: vec!["pb".into()],
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        let report = analyze(&inputs, &cache);
        assert_eq!(report.load_order_count(), 1);
        let new_order = compute_single_order_fix(inputs.len(), &report, 2, 0);
        assert_eq!(
            is_safe_order_improvement(&inputs, &new_order, &cache),
            Some((1, 0))
        );
        let reordered: Vec<ModScanInput> = new_order.into_iter().map(|i| inputs[i].clone()).collect();
        let after = analyze(&reordered, &cache);
        assert_eq!(after.load_order_count(), 0);
        let pos = |n: &str| reordered.iter().position(|m| m.display == n).unwrap();
        assert!(pos("ModA") < pos("ModB"));
        assert!(pos("ModB") < pos("ModC"));
    }

    #[test]
    fn single_order_fix_refuses_cycle_without_new_conflicts() {
        let mut cache = ModGraphCache::default();
        let inputs = vec![
            ModScanInput {
                path: "a".into(),
                display: "ModA".into(),
                enabled: true,
            },
            ModScanInput {
                path: "b".into(),
                display: "ModB".into(),
                enabled: true,
            },
        ];
        cache.entries.insert(
            "a".into(),
            ModScanInfo {
                pbos: vec![PboMeta {
                    patches: vec!["pa".into()],
                    required_addons: vec!["pb".into()],
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        cache.entries.insert(
            "b".into(),
            ModScanInfo {
                pbos: vec![PboMeta {
                    patches: vec!["pb".into()],
                    required_addons: vec!["pa".into()],
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        let report = analyze(&inputs, &cache);
        assert_eq!(report.load_order_count(), 1);
        let new_order = compute_single_order_fix(inputs.len(), &report, 1, 0);
        assert_eq!(new_order, vec![0, 1]);
        assert_eq!(is_safe_order_improvement(&inputs, &new_order, &cache), None);
    }

    #[test]
    fn multi_provider_or_kahn_breaks_false_cycle_to_zero() {
        let mut cache = ModGraphCache::default();
        let inputs = vec![
            ModScanInput {
                path: "p1".into(),
                display: "P1".into(),
                enabled: true,
            },
            ModScanInput {
                path: "u".into(),
                display: "User".into(),
                enabled: true,
            },
            ModScanInput {
                path: "p2".into(),
                display: "P2".into(),
                enabled: true,
            },
        ];
        cache.entries.insert(
            "p1".into(),
            ModScanInfo {
                pbos: vec![PboMeta {
                    patches: vec!["pa".into()],
                    required_addons: vec!["pz".into()],
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        cache.entries.insert(
            "u".into(),
            ModScanInfo {
                pbos: vec![PboMeta {
                    patches: vec!["pz".into()],
                    required_addons: vec!["pa".into()],
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        cache.entries.insert(
            "p2".into(),
            ModScanInfo {
                pbos: vec![PboMeta {
                    patches: vec!["pa".into()],
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        let report = analyze(&inputs, &cache);
        assert_eq!(report.load_order_count(), 1);
        let new_order = compute_reordered_indices(inputs.len(), &report);
        assert_eq!(new_order, vec![2, 1, 0]);
        assert_eq!(
            is_safe_order_improvement(&inputs, &new_order, &cache),
            Some((1, 0))
        );
    }

    #[test]
    fn fix_all_and_single_fix_never_introduce_new_order_conflicts_fuzz() {
        let mut seed = 0x5EED_CAFE_1234_5678u64;
        let mut next_u64 = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };

        let check_no_new_conflicts =
            |inputs: &[ModScanInput], new_order: &[usize], cache: &ModGraphCache| {
                let Some((before_n, after_n)) =
                    is_safe_order_improvement(inputs, new_order, cache)
                else {
                    return;
                };
                assert!(after_n < before_n);
                let before = analyze(inputs, cache);
                let before_pairs: FxHashSet<(String, String)> = before
                    .issues
                    .iter()
                    .filter_map(|i| match i {
                        ModIssue::LoadOrder {
                            mod_idx, dep_idx, ..
                        } => Some((inputs[*mod_idx].path.clone(), inputs[*dep_idx].path.clone())),
                        _ => None,
                    })
                    .collect();
                let reordered: Vec<ModScanInput> =
                    new_order.iter().map(|&i| inputs[i].clone()).collect();
                let after = analyze(&reordered, cache);
                assert_eq!(after.load_order_count(), after_n);
                for issue in &after.issues {
                    if let ModIssue::LoadOrder {
                        mod_idx, dep_idx, ..
                    } = issue
                    {
                        let pair = (
                            reordered[*mod_idx].path.clone(),
                            reordered[*dep_idx].path.clone(),
                        );
                        assert!(
                            before_pairs.contains(&pair),
                            "introduced new conflict {pair:?} (before={before_pairs:?})"
                        );
                    }
                }
            };

        for trial in 0..250usize {
            let n = 4 + (next_u64() as usize % 9);
            let pool = 3 + (next_u64() as usize % 7);
            let mut cache = ModGraphCache::default();
            let mut inputs = Vec::with_capacity(n);
            for i in 0..n {
                let path = format!("m_{trial}_{i}");
                let mut patches = Vec::new();
                let mut reqs = Vec::new();
                let pc = next_u64() as usize % 3;
                for _ in 0..pc {
                    patches.push(format!("p{}", next_u64() as usize % pool));
                }
                let rc = next_u64() as usize % 4;
                for _ in 0..rc {
                    reqs.push(format!("p{}", next_u64() as usize % pool));
                }
                patches.sort_unstable();
                patches.dedup();
                reqs.sort_unstable();
                reqs.dedup();
                cache.entries.insert(
                    path.clone(),
                    ModScanInfo {
                        pbos: vec![PboMeta {
                            patches,
                            required_addons: reqs,
                            ..Default::default()
                        }],
                        ..Default::default()
                    },
                );
                inputs.push(ModScanInput {
                    path,
                    display: format!("Mod{i}"),
                    enabled: (next_u64() % 10) < 8,
                });
            }
            let report = analyze(&inputs, &cache);
            if report.load_order_count() == 0 {
                continue;
            }
            let all_order = compute_reordered_indices(inputs.len(), &report);
            check_no_new_conflicts(&inputs, &all_order, &cache);
            for issue in &report.issues {
                if let ModIssue::LoadOrder {
                    mod_idx, dep_idx, ..
                } = issue
                {
                    let one_order =
                        compute_single_order_fix(inputs.len(), &report, *dep_idx, *mod_idx);
                    check_no_new_conflicts(&inputs, &one_order, &cache);
                }
            }
        }
    }

    #[test]
    #[ignore = "Read-only scan of locally installed DayZ Workshop mods"]
    fn real_installed_mods_graph_check() {
        let game = crate::locator::GamePaths::locate().unwrap().game_dir;
        let ws = crate::cleaner::workshop_root(&game).unwrap();
        let mut inputs = Vec::new();
        for entry in fs::read_dir(&ws).unwrap().flatten().take(40) {
            let path = entry.path();
            if path.join("addons").is_dir() {
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                inputs.push(ModScanInput {
                    path: path.display().to_string(),
                    display: name,
                    enabled: true,
                });
            }
        }
        let t = std::time::Instant::now();
        let cache = scan_mods_parallel(&inputs, &game, &ModGraphCache::default());
        let scan_ms = t.elapsed();
        let t2 = std::time::Instant::now();
        let report = analyze(&inputs, &cache);
        let analyze_us = t2.elapsed();
        println!(
            "Scanned {} real mods ({} PBOs) in {scan_ms:?}; analyzed in {analyze_us:?}; {} issues",
            report.scanned_mods,
            report.scanned_pbos,
            report.issues.len()
        );
        for issue in report.issues.iter().take(15) {
            println!("  {issue:?}");
        }
    }

    #[test]
    #[ignore = "Read-only audit across all local and Workshop DayZ mods"]
    fn real_all_installed_mods_graph_audit() {
        let game = crate::locator::GamePaths::locate().unwrap().game_dir;
        let mut inputs = Vec::new();
        if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
            let lj = PathBuf::from(local_app)
                .join("DayZ Launcher")
                .join("Local.json");
            if let Ok(raw) = fs::read_to_string(lj) {
                let trimmed = raw.trim_start_matches('\u{feff}');
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
                    if let Some(arr) = val.get("knownLocalMods").and_then(|v| v.as_array()) {
                        for item in arr {
                            if let Some(p) = item.as_str() {
                                let pb = PathBuf::from(p);
                                if pb.is_dir() {
                                    let name = pb
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or(p)
                                        .to_owned();
                                    inputs.push(ModScanInput {
                                        path: p.to_owned(),
                                        display: name,
                                        enabled: true,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
        let ws = game
            .parent()
            .and_then(Path::parent)
            .map(|steamapps| steamapps.join("workshop").join("content").join("221100"))
            .unwrap_or_else(|| crate::cleaner::workshop_root(&game).unwrap());
        if let Ok(entries) = fs::read_dir(&ws) {
            let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            dirs.sort();
            for path in dirs {
                if !path.is_dir() {
                    continue;
                }
                let mut name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_owned();
                if let Ok(meta) = fs::read_to_string(path.join("meta.cpp")) {
                    for line in meta.lines() {
                        let t = line.trim();
                        if let Some(rest) = t.strip_prefix("name") {
                            let rest = rest.trim_start().strip_prefix('=').unwrap_or("").trim();
                            if let Some(q) = rest.strip_prefix('"') {
                                if let Some(end) = q.find('"') {
                                    name = q[..end].to_owned();
                                    break;
                                }
                            }
                        }
                    }
                }
                inputs.push(ModScanInput {
                    path: path.display().to_string(),
                    display: name,
                    enabled: true,
                });
            }
        }
        let t = std::time::Instant::now();
        let cache = scan_mods_parallel(&inputs, &game, &ModGraphCache::default());
        let scan_ms = t.elapsed();
        let t2 = std::time::Instant::now();
        let report = analyze(&inputs, &cache);
        let analyze_us = t2.elapsed();
        let (mut missing, mut order, mut prefix_c, mut patch_c) = (0usize, 0usize, 0usize, 0usize);
        for i in &report.issues {
            match i {
                ModIssue::MissingDependency { .. } => missing += 1,
                ModIssue::LoadOrder { .. } => order += 1,
                ModIssue::PrefixCollision { .. } => prefix_c += 1,
                ModIssue::PatchCollision { .. } => patch_c += 1,
            }
        }
        println!(
            "ALL MODS AUDIT: scanned {} mods ({} PBOs) in {scan_ms:?}; analyzed in {analyze_us:?}; total={} (missing={missing}, order={order}, prefix={prefix_c}, patch={patch_c})",
            report.scanned_mods,
            report.scanned_pbos,
            report.issues.len()
        );
        for i in &report.issues {
            match i {
                ModIssue::PrefixCollision { prefixes, mods } => {
                    let names: Vec<&str> = mods.iter().map(|(_, n)| n.as_str()).collect();
                    let sample: Vec<&str> = prefixes.iter().take(3).map(String::as_str).collect();
                    let extra = prefixes.len().saturating_sub(sample.len());
                    if extra > 0 {
                        println!(
                            "  PrefixCollision {{ count={}, sample={sample:?} (+{extra} more), mods={names:?} }}",
                            prefixes.len()
                        );
                    } else {
                        println!("  PrefixCollision {{ prefixes={prefixes:?}, mods={names:?} }}");
                    }
                }
                ModIssue::PatchCollision { patches, mods } => {
                    let names: Vec<&str> = mods.iter().map(|(_, n)| n.as_str()).collect();
                    let sample: Vec<&str> = patches.iter().take(3).map(String::as_str).collect();
                    let extra = patches.len().saturating_sub(sample.len());
                    if extra > 0 {
                        println!(
                            "  PatchCollision {{ count={}, sample={sample:?} (+{extra} more), mods={names:?} }}",
                            patches.len()
                        );
                    } else {
                        println!("  PatchCollision {{ patches={patches:?}, mods={names:?} }}");
                    }
                }
                other => println!("  {other:?}"),
            }
        }
        let new_order = compute_reordered_indices(inputs.len(), &report);
        let reordered: Vec<ModScanInput> = new_order.into_iter().map(|i| inputs[i].clone()).collect();
        let after = analyze(&reordered, &cache);
        println!(
            "POST-REORDER (1 click): order={} (was {order})",
            after.load_order_count()
        );
        for i in &after.issues {
            if matches!(i, ModIssue::LoadOrder { .. }) {
                println!("  REMAINING: {i:?}");
            }
        }
        assert_eq!(after.load_order_count(), 0);

        let verify_order = |label: &str, list: &[ModScanInput]| {
            let rep = analyze(list, &cache);
            let before_pairs: FxHashSet<(String, String)> = rep
                .issues
                .iter()
                .filter_map(|i| match i {
                    ModIssue::LoadOrder {
                        mod_idx, dep_idx, ..
                    } => Some((list[*mod_idx].path.clone(), list[*dep_idx].path.clone())),
                    _ => None,
                })
                .collect();
            if rep.load_order_count() > 0 {
                let all_fix = compute_reordered_indices(list.len(), &rep);
                let res = is_safe_order_improvement(list, &all_fix, &cache)
                    .expect("Fix All must strictly improve real mods");
                assert_eq!(res.1, 0, "{label} Fix All left conflicts: {res:?}");
                for issue in &rep.issues {
                    if let ModIssue::LoadOrder {
                        mod_idx, dep_idx, ..
                    } = issue
                    {
                        let one = compute_single_order_fix(list.len(), &rep, *dep_idx, *mod_idx);
                        let (b, a) = is_safe_order_improvement(list, &one, &cache)
                            .expect("Single Fix must safely improve real mods");
                        assert!(a < b, "{label} single fix failed to improve");
                        let one_list: Vec<ModScanInput> =
                            one.into_iter().map(|i| list[i].clone()).collect();
                        let one_after = analyze(&one_list, &cache);
                        for ai in &one_after.issues {
                            if let ModIssue::LoadOrder {
                                mod_idx: am,
                                dep_idx: ad,
                                ..
                            } = ai
                            {
                                let pair = (one_list[*am].path.clone(), one_list[*ad].path.clone());
                                assert!(
                                    before_pairs.contains(&pair),
                                    "{label} single fix introduced new conflict: {pair:?}"
                                );
                            }
                        }
                    }
                }
            }
            println!("{label}: before={}, Fix All -> 0, all single fixes -> 0 new conflicts", rep.load_order_count());
        };
        verify_order("AUDIT_ORDER", &inputs);
        let mut alpha = inputs.clone();
        alpha.sort_by_key(|m| m.display.to_ascii_lowercase());
        verify_order("ALPHABETICAL", &alpha);
        let mut rev = alpha.clone();
        rev.reverse();
        verify_order("REVERSE", &rev);

        let is_ws: Vec<bool> = inputs
            .iter()
            .map(|m| {
                let lower = m.path.to_ascii_lowercase();
                lower.contains(r"\workshop\content\221100\")
                    || lower.starts_with(r"!dzbl\")
                    || lower.starts_with("!workshop")
            })
            .collect();
        for strategy in [
            ConflictStrategy::KeepWorkshop,
            ConflictStrategy::KeepLocal,
            ConflictStrategy::KeepEarlier,
        ] {
            let disable = compute_conflict_disables(&inputs, &is_ws, &report, strategy);
            let mut next = inputs.clone();
            for &i in &disable {
                next[i].enabled = false;
            }
            let after_col = analyze(&next, &cache);
            let order_fix = compute_reordered_indices(next.len(), &after_col);
            let reordered_next: Vec<ModScanInput> =
                order_fix.into_iter().map(|i| next[i].clone()).collect();
            let final_rep = analyze(&reordered_next, &cache);
            println!(
                "CONFLICT STRATEGY {strategy:?}: disabled={} -> missing={} order={} collisions={}",
                disable.len(),
                final_rep.missing_count(),
                final_rep.load_order_count(),
                final_rep.collision_count()
            );
            assert_eq!(
                final_rep.collision_count(),
                0,
                "{strategy:?} left collisions: {:?}",
                final_rep.issues
            );
            if strategy == ConflictStrategy::KeepWorkshop {
                assert_eq!(final_rep.missing_count(), 0, "KeepWorkshop left missing deps");
                assert_eq!(final_rep.load_order_count(), 0, "KeepWorkshop left order issues");
            }
        }
    }

    #[test]
    fn conflict_disables_respects_all_three_strategies_and_clears_collisions() {
        let mut entries = FxHashMap::default();
        let mut add = |path: &str, prefix: Option<&str>, patches: &[&str], reqs: &[&str]| {
            entries.insert(
                path.to_ascii_lowercase(),
                ModScanInfo {
                    addons_mtime: None,
                    pbo_count: 1,
                    pbos: vec![PboMeta {
                        file_name: "a.pbo".into(),
                        prefix: prefix.map(str::to_owned),
                        patches: patches.iter().map(|s| (*s).to_owned()).collect(),
                        required_addons: reqs.iter().map(|s| (*s).to_owned()).collect(),
                    }],
                },
            );
        };
        // 0: localA (collides on "shared3" with 1 and 2)
        add(r"P:\@localA", Some("shared3"), &["shared3_cfg"], &[]);
        // 1: localB (collides on "shared3" with 0 and 2, depended on by 5)
        add(r"P:\@localB", Some("shared3"), &["shared3_cfg"], &[]);
        // 2: wsShared (Workshop copy of "shared3")
        add(r"!dzbl\@wsShared_1", Some("shared3"), &["shared3_cfg"], &[]);
        // 3: localDup (collides on "dup2" with 4)
        add(r"P:\@localDup", Some("dup2"), &["dup2_cfg"], &[]);
        // 4: wsDup (Workshop copy of "dup2")
        add(r"!dzbl\@wsDup_2", Some("dup2"), &["dup2_cfg"], &[]);
        // 5: consumer (depends on "shared3_cfg", no conflicts)
        add(r"P:\@localClean", Some("clean"), &["clean_cfg"], &["shared3_cfg"]);

        let cache = ModGraphCache { entries };
        let mods = vec![
            ModScanInput { path: r"P:\@localA".into(), display: "localA".into(), enabled: true },
            ModScanInput { path: r"P:\@localB".into(), display: "localB".into(), enabled: true },
            ModScanInput { path: r"!dzbl\@wsShared_1".into(), display: "wsShared".into(), enabled: true },
            ModScanInput { path: r"P:\@localDup".into(), display: "localDup".into(), enabled: true },
            ModScanInput { path: r"!dzbl\@wsDup_2".into(), display: "wsDup".into(), enabled: true },
            ModScanInput { path: r"P:\@localClean".into(), display: "localClean".into(), enabled: true },
        ];
        let is_ws = vec![false, false, true, false, true, false];
        let rep = analyze(&mods, &cache);
        assert_eq!(rep.collision_count(), 2);

        // KeepWorkshop keeps 2 & 4, disables 0, 1, 3, and preserves non-conflicting local 5.
        let d_ws = compute_conflict_disables(&mods, &is_ws, &rep, ConflictStrategy::KeepWorkshop);
        assert_eq!(d_ws, vec![0, 1, 3]);
        let mut m_ws = mods.clone();
        for &i in &d_ws { m_ws[i].enabled = false; }
        assert_eq!(analyze(&m_ws, &cache).collision_count(), 0);
        assert!(m_ws[5].enabled);

        // KeepLocal keeps 0 (earlier local tie with 1) & 3, disables 1, 2, 4.
        let d_loc = compute_conflict_disables(&mods, &is_ws, &rep, ConflictStrategy::KeepLocal);
        assert_eq!(d_loc, vec![1, 2, 4]);
        let mut m_loc = mods.clone();
        for &i in &d_loc { m_loc[i].enabled = false; }
        assert_eq!(analyze(&m_loc, &cache).collision_count(), 0);

        // KeepEarlier strictly keeps 0 & 3, disables 1, 2, 4.
        let d_early = compute_conflict_disables(&mods, &is_ws, &rep, ConflictStrategy::KeepEarlier);
        assert_eq!(d_early, vec![1, 2, 4]);
        let mut m_early = mods;
        for &i in &d_early { m_early[i].enabled = false; }
        assert_eq!(analyze(&m_early, &cache).collision_count(), 0);
    }
}
