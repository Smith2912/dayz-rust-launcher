//! Offline PBO header, prefix, and `CfgPatches` dependency/conflict analyzer.
//! Reads only small headers and uncompressed `config.bin`/`config.cpp` slices.
use rustc_hash::{FxHashMap, FxHashSet};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::SystemTime,
};

const MAX_HEADER_BYTES: usize = 1024 * 1024;
const MAX_CONFIG_BYTES: usize = 512 * 1024;
const MAX_PREFIX_BYTES: usize = 512;
const PBO_EXT_METHOD: u32 = 0x5665_7273; // "sreV" LE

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
        prefix: String,
        mod_a: (usize, String),
        mod_b: (usize, String),
    },
    PatchCollision {
        patch: String,
        mod_a: (usize, String),
        mod_b: (usize, String),
    },
}

#[derive(Clone, Debug, Default)]
pub struct ModGraphReport {
    pub issues: Vec<ModIssue>,
    pub mod_warnings: FxHashMap<usize, Vec<String>>,
    pub scanned_mods: usize,
    pub scanned_pbos: usize,
}

impl ModGraphReport {
    pub fn load_order_count(&self) -> usize {
        self.issues
            .iter()
            .filter(|i| matches!(i, ModIssue::LoadOrder { .. }))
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

fn parse_cpp_cfg_patches(text: &str) -> (Vec<String>, Vec<String>) {
    let mut patches = Vec::new();
    let mut required = Vec::new();
    let lower = text.to_ascii_lowercase();
    let Some(idx) = lower.find("class cfgpatches") else {
        return (patches, required);
    };
    let rest = &text[idx..];
    let Some(open_rel) = rest.find('{') else {
        return (patches, required);
    };
    let body = &rest[open_rel + 1..];
    let mut depth = 1i32;
    let mut end_idx = body.len();
    for (i, ch) in body.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end_idx = i;
                    break;
                }
            }
            _ => {}
        }
    }
    let section = &body[..end_idx];
    let sec_bytes = section.as_bytes();
    let sec_lower = section.to_ascii_lowercase();
    let mut i = 0usize;
    let mut cur_depth = 0i32;
    while i < sec_bytes.len() {
        if sec_bytes[i] == b'{' {
            cur_depth += 1;
            i += 1;
            continue;
        }
        if sec_bytes[i] == b'}' {
            cur_depth -= 1;
            i += 1;
            continue;
        }
        if cur_depth == 0 && sec_lower[i..].starts_with("class ") {
            let after = &section[i + 6..];
            let trimmed = after.trim_start();
            let name_len = trimmed
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(trimmed.len());
            let name = &trimmed[..name_len];
            if !name.is_empty() {
                patches.push(name.to_owned());
            }
            i += 6 + (after.len() - trimmed.len()) + name_len;
            continue;
        }
        if cur_depth >= 1 && sec_lower[i..].starts_with("requiredaddons") {
            let after = &section[i..];
            if let (Some(lb), Some(rb)) = (after.find('{'), after.find('}')) {
                if rb > lb {
                    let list = &after[lb + 1..rb];
                    let mut in_q = false;
                    let mut cur = String::new();
                    for ch in list.chars() {
                        if ch == '"' {
                            if in_q {
                                if !cur.is_empty() {
                                    required.push(std::mem::take(&mut cur));
                                }
                                in_q = false;
                            } else {
                                in_q = true;
                            }
                        } else if in_q {
                            cur.push(ch);
                        }
                    }
                    i += rb + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    (patches, required)
}

pub fn inspect_pbo(path: &Path) -> Option<PboMeta> {
    let mut file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    let header_read = file_len.min(MAX_HEADER_BYTES as u64) as usize;
    let mut buf = vec![0u8; header_read];
    let n = file.read(&mut buf).ok()?;
    buf.truncate(n);
    if buf.len() < 21 {
        return None;
    }

    let mut pos = 0usize;
    let mut prefix = None;
    let mut data_cursor = 0u64;
    let mut config_bin = None;
    let mut config_cpp = None;
    let mut prefix_file = None;

    let first_name = read_cstr_from(&buf, &mut pos)?;
    let first_method = read_u32_le(&buf, &mut pos)?;
    let _orig = read_u32_le(&buf, &mut pos)?;
    let _res = read_u32_le(&buf, &mut pos)?;
    let _ts = read_u32_le(&buf, &mut pos)?;
    let first_size = read_u32_le(&buf, &mut pos)?;

    if first_name.is_empty() && first_method == PBO_EXT_METHOD {
        loop {
            let key = read_cstr_from(&buf, &mut pos)?;
            if key.is_empty() {
                break;
            }
            let val = read_cstr_from(&buf, &mut pos)?;
            if key.eq_ignore_ascii_case("prefix") {
                prefix = normalize_prefix(&val);
            }
        }
    } else if first_name.is_empty() {
        return None;
    } else {
        if first_method == 0 && (first_size as usize) <= MAX_CONFIG_BYTES {
            let lower = first_name.to_ascii_lowercase();
            if lower == "config.bin" {
                config_bin = Some((0u64, first_size as usize));
            } else if lower == "config.cpp" {
                config_cpp = Some((0u64, first_size as usize));
            } else if (lower == "$pboprefix$" || lower == "$prefix$")
                && (first_size as usize) <= MAX_PREFIX_BYTES
            {
                prefix_file = Some((0u64, first_size as usize));
            }
        }
        data_cursor += first_size as u64;
    }

    let mut count = 0usize;
    loop {
        if count > 20_000 {
            return None;
        }
        count += 1;
        let name = read_cstr_from(&buf, &mut pos)?;
        let method = read_u32_le(&buf, &mut pos)?;
        let _orig = read_u32_le(&buf, &mut pos)?;
        let _res = read_u32_le(&buf, &mut pos)?;
        let _ts = read_u32_le(&buf, &mut pos)?;
        let size = read_u32_le(&buf, &mut pos)?;
        if name.is_empty() {
            break;
        }
        if method == 0 {
            let lower = name.to_ascii_lowercase();
            if lower == "config.bin" && (size as usize) <= MAX_CONFIG_BYTES {
                config_bin = Some((data_cursor, size as usize));
            } else if lower == "config.cpp" && (size as usize) <= MAX_CONFIG_BYTES {
                config_cpp = Some((data_cursor, size as usize));
            } else if (lower == "$pboprefix$" || lower == "$prefix$")
                && (size as usize) <= MAX_PREFIX_BYTES
            {
                prefix_file = Some((data_cursor, size as usize));
            }
        }
        data_cursor = data_cursor.saturating_add(size as u64);
    }

    let data_base = pos as u64;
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

    if prefix.is_none() {
        if let Some((rel, len)) = prefix_file {
            if let Some(bytes) = read_entry(&mut file, rel, len) {
                prefix = normalize_prefix(&String::from_utf8_lossy(&bytes));
            }
        }
    }

    let (mut patches, mut required_addons) = (Vec::new(), Vec::new());
    if let Some((rel, len)) = config_bin {
        if let Some(bytes) = read_entry(&mut file, rel, len) {
            let (p, r) = parse_rap_cfg_patches(&bytes);
            patches = p;
            required_addons = r;
        }
    } else if let Some((rel, len)) = config_cpp {
        if let Some(bytes) = read_entry(&mut file, rel, len) {
            let text = String::from_utf8_lossy(&bytes);
            let (p, r) = parse_cpp_cfg_patches(&text);
            patches = p;
            required_addons = r;
        }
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
    let mut loaded_providers: FxHashMap<String, (usize, String)> = FxHashMap::default();
    let mut prefix_owners: FxHashMap<String, (usize, String)> = FxHashMap::default();
    let mut patch_owners: FxHashMap<String, (usize, String)> = FxHashMap::default();
    let mut collided_pairs: FxHashSet<(usize, usize)> = FxHashSet::default();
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
                    loaded_providers
                        .entry(patch.clone())
                        .or_insert_with(|| (idx, m.display.clone()));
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

    // Pass 2: collisions among enabled mods.
    for (idx, m) in mods.iter().enumerate() {
        if !m.enabled {
            continue;
        }
        let Some(info) = cache.entries.get(&m.path.to_ascii_lowercase()) else {
            continue;
        };
        for pbo in &info.pbos {
            if let Some(prefix) = &pbo.prefix {
                if let Some((other_idx, other_name)) = prefix_owners.get(prefix) {
                    if *other_idx != idx {
                        let pair = ((*other_idx).min(idx), (*other_idx).max(idx));
                        if collided_pairs.insert(pair) {
                            let msg = format!(
                                "PBO prefix conflict \"{prefix}\" with \"{other_name}\""
                            );
                            mod_warnings.entry(idx).or_default().push(msg.clone());
                            mod_warnings
                                .entry(*other_idx)
                                .or_default()
                                .push(format!("PBO prefix conflict \"{prefix}\" with \"{}\"", m.display));
                            issues.push(ModIssue::PrefixCollision {
                                prefix: prefix.clone(),
                                mod_a: (*other_idx, other_name.clone()),
                                mod_b: (idx, m.display.clone()),
                            });
                        }
                    }
                } else {
                    prefix_owners.insert(prefix.clone(), (idx, m.display.clone()));
                }
            }
            for patch in &pbo.patches {
                if let Some((other_idx, other_name)) = patch_owners.get(patch) {
                    if *other_idx != idx {
                        let pair = ((*other_idx).min(idx), (*other_idx).max(idx));
                        if collided_pairs.insert(pair) {
                            mod_warnings.entry(idx).or_default().push(format!(
                                "Duplicate CfgPatches \"{patch}\" with \"{other_name}\""
                            ));
                            mod_warnings.entry(*other_idx).or_default().push(format!(
                                "Duplicate CfgPatches \"{patch}\" with \"{}\"",
                                m.display
                            ));
                            issues.push(ModIssue::PatchCollision {
                                patch: patch.clone(),
                                mod_a: (*other_idx, other_name.clone()),
                                mod_b: (idx, m.display.clone()),
                            });
                        }
                    }
                } else {
                    patch_owners.insert(patch.clone(), (idx, m.display.clone()));
                }
            }
        }
    }

    // Pass 3: missing dependencies and load-order issues for enabled mods.
    let mut reported_missing: FxHashSet<(usize, String)> = FxHashSet::default();
    let mut reported_order: FxHashSet<(usize, usize)> = FxHashSet::default();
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
                    Some((dep_idx, dep_name)) => {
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
        scanned_mods,
        scanned_pbos,
    }
}

/// Computes a new order for enabled mod indices so dependencies precede dependents.
/// Bounded passes prevent infinite loops on circular dependencies.
pub fn compute_reordered_indices(total_len: usize, report: &ModGraphReport) -> Vec<usize> {
    let mut order: Vec<usize> = (0..total_len).collect();
    let edges: Vec<(usize, usize)> = report
        .issues
        .iter()
        .filter_map(|i| match i {
            ModIssue::LoadOrder {
                mod_idx, dep_idx, ..
            } => Some((*dep_idx, *mod_idx)),
            _ => None,
        })
        .collect();
    if edges.is_empty() {
        return order;
    }
    let max_passes = edges.len().min(64);
    for _ in 0..max_passes {
        let mut changed = false;
        for &(dep, user) in &edges {
            let Some(pos_dep) = order.iter().position(|&x| x == dep) else {
                continue;
            };
            let Some(pos_user) = order.iter().position(|&x| x == user) else {
                continue;
            };
            if pos_dep > pos_user {
                let item = order.remove(pos_dep);
                order.insert(pos_user, item);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    order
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

    fn write_pbo(path: &Path, prefix: &str, entry_name: &str, body: &[u8]) {
        let mut pbo = Vec::new();
        // srev header
        pbo.push(0);
        pbo.extend_from_slice(&PBO_EXT_METHOD.to_le_bytes());
        pbo.extend_from_slice(&[0u8; 16]);
        push_cstr(&mut pbo, "prefix");
        push_cstr(&mut pbo, prefix);
        pbo.push(0);
        // entry header
        push_cstr(&mut pbo, entry_name);
        pbo.extend_from_slice(&0u32.to_le_bytes()); // method=0
        pbo.extend_from_slice(&(body.len() as u32).to_le_bytes());
        pbo.extend_from_slice(&0u32.to_le_bytes());
        pbo.extend_from_slice(&0u32.to_le_bytes());
        pbo.extend_from_slice(&(body.len() as u32).to_le_bytes());
        // terminator
        pbo.extend_from_slice(&[0u8; 21]);
        pbo.extend_from_slice(body);
        fs::write(path, pbo).unwrap();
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
            ModIssue::PrefixCollision { prefix, .. } if prefix == r"myteam\modb"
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
}
