//! Opt-in orphaned Workshop & disk space cleaner.
//! Never deletes files automatically, never follows NTFS junctions/reparse points,
//! and refuses to delete any folder outside `workshop/content/221100` or still subscribed.
use crate::presets::{self, AddonId, PresetInfo};
use rustc_hash::{FxHashMap, FxHashSet};
use std::{
    collections::HashSet,
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering::Relaxed},
        Mutex,
    },
};

const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CleanupKind {
    LeftoverFolder,
    UnusedSubscription,
    InUse,
}

#[derive(Clone, Debug)]
pub struct WorkshopDiskItem {
    pub id: u64,
    pub name: String,
    pub size_bytes: u64,
    pub kind: CleanupKind,
    pub reason: String,
}

#[derive(Clone, Debug, Default)]
pub struct DiskScanReport {
    pub workshop_root: Option<PathBuf>,
    pub items: Vec<WorkshopDiskItem>,
    pub total_bytes: u64,
    pub leftover_bytes: u64,
    pub unused_bytes: u64,
    pub subscriptions_known: bool,
}

pub fn workshop_root(game_dir: &Path) -> Option<PathBuf> {
    Some(
        game_dir
            .parent()?
            .parent()?
            .join("workshop")
            .join("content")
            .join("221100"),
    )
}

pub fn collect_referenced_ids(
    enabled_ids: &[u64],
    presets: &[PresetInfo],
    default_preset: Option<&Path>,
    server_mods_dir: Option<&Path>,
) -> FxHashSet<u64> {
    let mut out = FxHashSet::default();
    for &id in enabled_ids {
        if id != 0 {
            out.insert(id);
        }
    }
    for p in presets {
        for tok in &p.ids {
            if let Some(AddonId::Steam(id)) = AddonId::parse(tok) {
                if id != 0 {
                    out.insert(id);
                }
            }
        }
    }
    if let Some(path) = default_preset {
        if let Some(pi) = presets::load_preset_file(path) {
            for tok in pi.ids {
                if let Some(AddonId::Steam(id)) = AddonId::parse(&tok) {
                    if id != 0 {
                        out.insert(id);
                    }
                }
            }
        }
    }
    if let Some(dir) = server_mods_dir {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|e| !e.eq_ignore_ascii_case("json")) {
                    continue;
                }
                if let Ok(bytes) = fs::read(&path) {
                    if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                        collect_json_workshop_ids(&val, &mut out);
                    }
                }
            }
        }
    }
    out
}

fn collect_json_workshop_ids(val: &serde_json::Value, out: &mut FxHashSet<u64>) {
    match val {
        serde_json::Value::Array(arr) => {
            for item in arr {
                if let Some(n) = item.as_u64() {
                    if n >= 100_000 {
                        out.insert(n);
                    }
                } else {
                    collect_json_workshop_ids(item, out);
                }
            }
        }
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                if matches!(k.as_str(), "ids" | "items" | "mods" | "workshop_ids") {
                    collect_json_workshop_ids(v, out);
                } else if k == "id" {
                    if let Some(n) = v.as_u64() {
                        if n >= 100_000 {
                            out.insert(n);
                        }
                    }
                } else if v.is_object() || v.is_array() {
                    collect_json_workshop_ids(v, out);
                }
            }
        }
        _ => {}
    }
}

fn dir_size_no_follow(root: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(md) = fs::symlink_metadata(&path) else {
                continue;
            };
            if md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                continue;
            }
            if md.is_dir() {
                stack.push(path);
            } else if md.is_file() {
                total = total.saturating_add(md.len());
            }
        }
    }
    total
}

fn read_meta_name(folder: &Path) -> Option<String> {
    let s = fs::read_to_string(folder.join("meta.cpp")).ok()?;
    s.lines().find_map(|line| {
        line.trim()
            .strip_prefix("name")
            .and_then(|line| line.split('"').nth(1))
            .map(str::to_owned)
            .filter(|n| !n.trim().is_empty())
    })
}

pub fn scan_workshop_disk(
    ws_root: Option<PathBuf>,
    subscribed_ids: Option<&HashSet<u64>>,
    referenced_ids: &FxHashSet<u64>,
    known_names: &FxHashMap<u64, String>,
) -> DiskScanReport {
    let Some(root) = ws_root.filter(|p| p.is_dir()) else {
        return DiskScanReport::default();
    };
    let mut dirs: Vec<(u64, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&root) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(id) = entry.file_name().to_string_lossy().parse::<u64>() else {
                continue;
            };
            if id == 0 {
                continue;
            }
            let Ok(md) = fs::symlink_metadata(&path) else {
                continue;
            };
            if md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !md.is_dir() {
                continue;
            }
            dirs.push((id, path));
        }
    }

    let n_workers = dirs.len().min(
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, 8),
    );
    let results = Mutex::new(Vec::with_capacity(dirs.len()));
    let cursor = AtomicUsize::new(0);
    if n_workers > 0 {
        std::thread::scope(|scope| {
            for _ in 0..n_workers {
                let dirs = &dirs;
                let results = &results;
                let cursor = &cursor;
                scope.spawn(move || {
                    crate::winproc::set_below_normal_priority();
                    loop {
                        let idx = cursor.fetch_add(1, Relaxed);
                        let Some((id, path)) = dirs.get(idx) else {
                            break;
                        };
                        let size_bytes = dir_size_no_follow(path);
                        let name = read_meta_name(path)
                            .or_else(|| known_names.get(id).cloned())
                            .unwrap_or_else(|| format!("Workshop {id}"));
                        let (kind, reason) = match subscribed_ids {
                            Some(subs) if !subs.contains(id) => (
                                CleanupKind::LeftoverFolder,
                                "Not subscribed in Steam (leftover files)".to_owned(),
                            ),
                            _ if !referenced_ids.contains(id) => (
                                CleanupKind::UnusedSubscription,
                                "Not used by any preset, enabled mod, or saved server".to_owned(),
                            ),
                            _ => (
                                CleanupKind::InUse,
                                "Used by active selection, preset, or saved server".to_owned(),
                            ),
                        };
                        results.lock().unwrap().push(WorkshopDiskItem {
                            id: *id,
                            name,
                            size_bytes,
                            kind,
                            reason,
                        });
                    }
                });
            }
        });
    }

    let mut items = results.into_inner().unwrap();
    let mut total_bytes = 0u64;
    let mut leftover_bytes = 0u64;
    let mut unused_bytes = 0u64;
    for item in &items {
        total_bytes = total_bytes.saturating_add(item.size_bytes);
        match item.kind {
            CleanupKind::LeftoverFolder => {
                leftover_bytes = leftover_bytes.saturating_add(item.size_bytes)
            }
            CleanupKind::UnusedSubscription => {
                unused_bytes = unused_bytes.saturating_add(item.size_bytes)
            }
            CleanupKind::InUse => {}
        }
    }
    items.sort_unstable_by(|a, b| {
        let rank = |k: CleanupKind| match k {
            CleanupKind::LeftoverFolder => 0u8,
            CleanupKind::UnusedSubscription => 1u8,
            CleanupKind::InUse => 2u8,
        };
        rank(a.kind)
            .cmp(&rank(b.kind))
            .then_with(|| b.size_bytes.cmp(&a.size_bytes))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    DiskScanReport {
        workshop_root: Some(root),
        items,
        total_bytes,
        leftover_bytes,
        unused_bytes,
        subscriptions_known: subscribed_ids.is_some(),
    }
}

/// Strictly deletes only unsubscribed numeric subdirectories directly under `workshop_root`.
/// Also cleans dangling `!dzbl/@*_<id>` junctions (removing only the link itself).
pub fn delete_leftover_folders(
    ws_root: &Path,
    game_dir: &Path,
    ids: &[u64],
    subscribed_ids: &HashSet<u64>,
) -> (usize, u64, Vec<String>) {
    let mut deleted = 0usize;
    let mut reclaimed = 0u64;
    let mut errors = Vec::new();
    let Ok(canon_root) = ws_root.canonicalize() else {
        return (0, 0, vec!["Workshop folder is unavailable.".to_owned()]);
    };

    for &id in ids {
        if id == 0 {
            continue;
        }
        if subscribed_ids.contains(&id) {
            errors.push(format!(
                "Refused to delete {id}: still subscribed in Steam."
            ));
            continue;
        }
        let target = ws_root.join(id.to_string());
        let Ok(md) = fs::symlink_metadata(&target) else {
            continue;
        };
        if md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !md.is_dir() {
            errors.push(format!("Refused to delete {id}: unexpected file or link."));
            continue;
        }
        let Ok(canon_target) = target.canonicalize() else {
            errors.push(format!("Refused to delete {id}: cannot resolve path."));
            continue;
        };
        if canon_target.parent() != Some(canon_root.as_path()) {
            errors.push(format!("Refused to delete {id}: path outside Workshop root."));
            continue;
        }
        let size = dir_size_no_follow(&target);
        match fs::remove_dir_all(&target) {
            Ok(()) => {
                deleted += 1;
                reclaimed = reclaimed.saturating_add(size);
                remove_dangling_dzbl_junctions(game_dir, id);
            }
            Err(e) => errors.push(format!("Could not delete {id}: {e}")),
        }
    }
    (deleted, reclaimed, errors)
}

fn remove_dangling_dzbl_junctions(game_dir: &Path, id: u64) {
    let dzbl = game_dir.join("!dzbl");
    let suffix = format!("_{id}");
    let Ok(entries) = fs::read_dir(&dzbl) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with('@') || !name.ends_with(&suffix) {
            continue;
        }
        let path = entry.path();
        let Ok(md) = fs::symlink_metadata(&path) else {
            continue;
        };
        if md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 && !path.join("addons").is_dir()
        {
            // Remove only the dangling junction entry itself.
            let _ = fs::remove_dir(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_sizes_and_safely_deletes_only_leftovers() {
        let root = std::env::temp_dir().join(format!("dayz-cleaner-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let ws = root.join("workshop/content/221100");
        let game = root.join("common/DayZ");
        fs::create_dir_all(&game).unwrap();

        let make_mod = |id: u64, name: &str, bytes: usize| {
            let dir = ws.join(id.to_string());
            fs::create_dir_all(dir.join("addons")).unwrap();
            fs::write(dir.join("meta.cpp"), format!("name = \"{name}\";")).unwrap();
            fs::write(dir.join("addons/data.pbo"), vec![7u8; bytes]).unwrap();
        };
        make_mod(100001, "ActiveMod", 1024);
        make_mod(100002, "UnusedMod", 2048);
        make_mod(100003, "LeftoverMod", 4096);

        let subs = HashSet::from([100001u64, 100002]);
        let refs = collect_referenced_ids(&[100001], &[], None, None);
        let report = scan_workshop_disk(Some(ws.clone()), Some(&subs), &refs, &FxHashMap::default());
        assert_eq!(report.items.len(), 3);
        assert_eq!(report.items[0].id, 100003);
        assert_eq!(report.items[0].kind, CleanupKind::LeftoverFolder);
        assert_eq!(report.items[1].id, 100002);
        assert_eq!(report.items[1].kind, CleanupKind::UnusedSubscription);
        assert_eq!(report.items[2].id, 100001);
        assert_eq!(report.items[2].kind, CleanupKind::InUse);
        assert!(report.leftover_bytes >= 4096);
        assert!(report.unused_bytes >= 2048);
        assert_eq!(
            report.total_bytes,
            report.leftover_bytes + report.unused_bytes + report.items[2].size_bytes
        );

        // Refuse to delete subscribed item; allow deleting leftover item.
        let (deleted, reclaimed, errors) =
            delete_leftover_folders(&ws, &game, &[100002, 100003], &subs);
        assert_eq!(deleted, 1);
        assert!(reclaimed >= 4096);
        assert_eq!(errors.len(), 1);
        assert!(ws.join("100002").is_dir());
        assert!(!ws.join("100003").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    #[ignore = "scans real Steam Workshop directory (read-only)"]
    fn real_workshop_disk_scan_read_only() {
        let paths = crate::locator::GamePaths::locate().expect("GamePaths::locate");
        let ws = workshop_root(&paths.game_dir).expect("workshop_root");
        let report = scan_workshop_disk(Some(ws), None, &FxHashSet::default(), &FxHashMap::default());
        assert!(!report.items.is_empty(), "expected non-empty workshop scan");
        assert!(report.total_bytes > 0, "expected positive total_bytes");
        let gb = report.total_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        println!(
            "items={} total_bytes={} ({:.2} GB) leftover_bytes={} unused_bytes={} subs_known={}",
            report.items.len(),
            report.total_bytes,
            gb,
            report.leftover_bytes,
            report.unused_bytes,
            report.subscriptions_known
        );
    }
}
