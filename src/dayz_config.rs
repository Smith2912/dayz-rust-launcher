//! DayZ Documents config/keybind snapshot manager and safe visual FPS tweaker.
//! Strictly local: backups live under `%LOCALAPPDATA%\dayz-launcher-rs\config-snapshots-v1`.
//! Automated tests always operate on isolated temporary directories.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const AUTO_ORIGINAL_ID: &str = "auto-backup-original";
const AUTO_LATEST_ID: &str = "auto-backup-latest";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotInfo {
    pub id: String,
    pub name: String,
    pub created_unix: u64,
    pub files: Vec<String>,
    #[serde(default)]
    pub auto_backup: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VisualConfig {
    pub view_distance: u32,
    pub object_view_distance: u32,
    pub scene_complexity: u32,
    pub shadow_z_distance: u32,
    pub fov_deg: f32,
    pub head_bob: f32,
    pub mouse_smoothing: u32,
    pub vsync: bool,
    pub post_fx: u32,
    pub fxaa: u32,
}

impl Default for VisualConfig {
    fn default() -> Self {
        Self {
            view_distance: 1800,
            object_view_distance: 1400,
            scene_complexity: 500_000,
            shadow_z_distance: 100,
            fov_deg: 55.0,
            head_bob: 0.0,
            mouse_smoothing: 0,
            vsync: false,
            post_fx: 0,
            fxaa: 2,
        }
    }
}

impl VisualConfig {
    pub fn clamped(mut self) -> Self {
        self.view_distance = self.view_distance.clamp(800, 4000);
        self.object_view_distance = self.object_view_distance.clamp(600, 3000);
        self.scene_complexity = self.scene_complexity.clamp(150_000, 1_500_000);
        self.shadow_z_distance = self.shadow_z_distance.clamp(50, 250);
        self.fov_deg = if self.fov_deg.is_finite() {
            self.fov_deg.clamp(45.0, 85.0)
        } else {
            55.0
        };
        self.head_bob = if self.head_bob.is_finite() {
            self.head_bob.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.mouse_smoothing = self.mouse_smoothing.clamp(0, 100);
        self.post_fx = self.post_fx.clamp(0, 3);
        self.fxaa = self.fxaa.clamp(0, 4);
        self
    }

    pub fn apply_preset(&mut self, preset: VisualPreset) {
        // Keep the player's FOV intact so aim muscle memory stays unchanged.
        let keep_fov = self.fov_deg;
        *self = match preset {
            VisualPreset::CompetitiveFps => Self {
                view_distance: 1600,
                object_view_distance: 1100,
                scene_complexity: 250_000,
                shadow_z_distance: 75,
                fov_deg: keep_fov,
                head_bob: 0.0,
                mouse_smoothing: 0,
                vsync: false,
                post_fx: 0,
                fxaa: 0,
            },
            VisualPreset::Balanced => Self {
                view_distance: 2200,
                object_view_distance: 1600,
                scene_complexity: 500_000,
                shadow_z_distance: 125,
                fov_deg: keep_fov,
                head_bob: 0.0,
                mouse_smoothing: 0,
                vsync: false,
                post_fx: 1,
                fxaa: 2,
            },
            VisualPreset::HighQuality => Self {
                view_distance: 3200,
                object_view_distance: 2200,
                scene_complexity: 1_000_000,
                shadow_z_distance: 250,
                fov_deg: keep_fov,
                head_bob: 0.5,
                mouse_smoothing: 0,
                vsync: false,
                post_fx: 2,
                fxaa: 4,
            },
        };
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisualPreset {
    CompetitiveFps,
    Balanced,
    HighQuality,
}

#[derive(Clone, Debug)]
pub struct LoadedVisualConfig {
    pub config: VisualConfig,
    pub profile_file: Option<String>,
    pub has_dayz_cfg: bool,
}

pub fn horiz_fov_16_9(vert_deg: f32) -> f32 {
    let v = vert_deg.clamp(45.0, 85.0).to_radians();
    (2.0 * ((v * 0.5).tan() * (16.0 / 9.0)).atan()).to_degrees()
}

pub fn snapshots_root() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("dayz-launcher-rs")
            .join("config-snapshots-v1"),
    )
}

fn expand_userprofile(raw: &str) -> PathBuf {
    let lower = raw.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("%userprofile%") {
        if let Some(home) = std::env::var_os("USERPROFILE") {
            let suffix = &raw[raw.len() - rest.len()..];
            let trimmed = suffix.trim_start_matches(['\\', '/']);
            return PathBuf::from(home).join(trimmed);
        }
    }
    PathBuf::from(raw)
}

pub fn dayz_docs_dir() -> Option<PathBuf> {
    let fallback = std::env::var_os("USERPROFILE")
        .map(|h| PathBuf::from(h).join("Documents").join("DayZ"));
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let from_reg = hkcu
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders")
        .and_then(|k| k.get_value::<String, _>("Personal"))
        .ok()
        .or_else(|| {
            hkcu.open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Shell Folders")
                .and_then(|k| k.get_value::<String, _>("Personal"))
                .ok()
        })
        .map(|raw| expand_userprofile(&raw).join("DayZ"));

    match (from_reg, fallback) {
        (Some(reg_dir), Some(fb_dir)) => {
            if reg_dir.is_dir() || !fb_dir.is_dir() {
                Some(reg_dir)
            } else {
                Some(fb_dir)
            }
        }
        (Some(reg_dir), None) => Some(reg_dir),
        (None, Some(fb_dir)) => Some(fb_dir),
        (None, None) => None,
    }
}

pub fn is_config_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower == "dayz.cfg" {
        return true;
    }
    if lower.ends_with(".dayzprofile") {
        return lower != "chars.dayzprofile";
    }
    if lower.ends_with(".xml") {
        return lower.ends_with(".core.xml")
            || lower.contains(".dayz_preset_")
            || lower.contains(".preset_");
    }
    false
}

pub fn list_config_files(docs_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(docs_dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|e| {
            let ft = e.file_type().ok()?;
            if !ft.is_file() {
                return None;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            is_config_file(&name).then(|| e.path())
        })
        .collect();
    files.sort_by_key(|p| {
        p.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase()
    });
    files
}

pub fn find_profile_file(docs_dir: &Path) -> Option<PathBuf> {
    let files = list_config_files(docs_dir);
    let newest = |pred: fn(&str) -> bool| {
        files
            .iter()
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(pred)
            })
            .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
            .cloned()
    };
    newest(|n| n.to_ascii_lowercase().ends_with("_settings.dayzprofile")).or_else(|| {
        newest(|n| {
            let lower = n.to_ascii_lowercase();
            lower.ends_with(".dayzprofile") && lower != "chars.dayzprofile"
        })
    })
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("Missing parent directory")?;
    fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("Invalid target filename")?;
    let tmp = parent.join(format!(".{file_name}.{}.tmp", std::process::id()));
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path).with_context(|| {
        let _ = fs::remove_file(&tmp);
        format!("Failed replacing {}", path.display())
    })
}

fn sanitize_id(name: &str) -> String {
    let mut out = String::with_capacity(name.len().min(48));
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 48 {
            break;
        }
    }
    let trimmed = out.trim_matches(['-', '_']);
    if trimmed.is_empty() {
        "snapshot".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn validate_snapshot_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.contains('/')
        || id.contains('\\')
        || id.contains("..")
        || id.contains(':')
    {
        bail!("Invalid snapshot ID");
    }
    Ok(())
}

pub fn list_snapshots(snapshots_dir: &Path) -> Vec<SnapshotInfo> {
    let Ok(entries) = fs::read_dir(snapshots_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let meta_path = path.join("meta.json");
        if let Ok(bytes) = fs::read(meta_path) {
            if let Ok(info) = serde_json::from_slice::<SnapshotInfo>(&bytes) {
                out.push(info);
            }
        }
    }
    out.sort_by(|a, b| {
        b.created_unix
            .cmp(&a.created_unix)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    out
}

fn write_snapshot_to_id(
    docs_dir: &Path,
    snapshots_dir: &Path,
    id: &str,
    name: &str,
    auto_backup: bool,
) -> Result<SnapshotInfo> {
    validate_snapshot_id(id)?;
    let files = list_config_files(docs_dir);
    if files.is_empty() {
        bail!("No DayZ config or keybind files found in {}", docs_dir.display());
    }
    let dest = snapshots_dir.join(id);
    fs::create_dir_all(&dest)?;
    let mut saved_names = Vec::with_capacity(files.len());
    for src in files {
        let Some(fname) = src.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let bytes = fs::read(&src)?;
        atomic_write(&dest.join(fname), &bytes)?;
        saved_names.push(fname.to_owned());
    }
    let info = SnapshotInfo {
        id: id.to_owned(),
        name: name.to_owned(),
        created_unix: now_unix_secs(),
        files: saved_names,
        auto_backup,
    };
    let meta_bytes = serde_json::to_vec_pretty(&info)?;
    atomic_write(&dest.join("meta.json"), &meta_bytes)?;
    Ok(info)
}

pub fn save_snapshot(
    docs_dir: &Path,
    snapshots_dir: &Path,
    name: &str,
    auto_backup: bool,
) -> Result<SnapshotInfo> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        bail!("Enter a snapshot name first");
    }
    let base = sanitize_id(trimmed);
    let mut id = base.clone();
    let mut n = 2usize;
    while snapshots_dir.join(&id).exists() {
        id = format!("{base}-{n}");
        n += 1;
    }
    write_snapshot_to_id(docs_dir, snapshots_dir, &id, trimmed, auto_backup)
}

pub fn ensure_safety_backup(docs_dir: &Path, snapshots_dir: &Path) -> Result<()> {
    if !snapshots_dir.join(AUTO_ORIGINAL_ID).join("meta.json").is_file() {
        write_snapshot_to_id(
            docs_dir,
            snapshots_dir,
            AUTO_ORIGINAL_ID,
            "Original backup (before first edit)",
            true,
        )?;
    }
    write_snapshot_to_id(
        docs_dir,
        snapshots_dir,
        AUTO_LATEST_ID,
        "Auto-backup (before last change)",
        true,
    )?;
    Ok(())
}

pub fn restore_snapshot(
    docs_dir: &Path,
    snapshots_dir: &Path,
    snapshot_id: &str,
) -> Result<usize> {
    validate_snapshot_id(snapshot_id)?;
    let src_dir = snapshots_dir.join(snapshot_id);
    let meta: SnapshotInfo = serde_json::from_slice(
        &fs::read(src_dir.join("meta.json")).context("Snapshot metadata missing")?,
    )
    .context("Corrupt snapshot metadata")?;

    // Read every snapshot file into memory first so restoring auto-backup-latest
    // cannot overwrite the bytes we are about to restore.
    let mut payloads: Vec<(String, Vec<u8>)> = Vec::with_capacity(meta.files.len());
    for fname in &meta.files {
        if !is_config_file(fname) || fname.contains(['/', '\\']) || fname.contains("..") {
            bail!("Unsafe filename inside snapshot: {fname}");
        }
        let bytes = fs::read(src_dir.join(fname))
            .with_context(|| format!("Missing snapshot file: {fname}"))?;
        payloads.push((fname.clone(), bytes));
    }
    if payloads.is_empty() {
        bail!("Snapshot contains no config files");
    }

    ensure_safety_backup(docs_dir, snapshots_dir)?;
    fs::create_dir_all(docs_dir)?;
    for (fname, bytes) in &payloads {
        atomic_write(&docs_dir.join(fname), bytes)?;
    }
    Ok(payloads.len())
}

pub fn delete_snapshot(snapshots_dir: &Path, snapshot_id: &str) -> Result<()> {
    validate_snapshot_id(snapshot_id)?;
    let dir = snapshots_dir.join(snapshot_id);
    if dir.is_dir() {
        fs::remove_dir_all(dir)?;
    }
    Ok(())
}

fn parse_config_number(text: &str, key: &str) -> Option<f64> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("//") || trimmed.is_empty() {
            continue;
        }
        let Some((lhs, rhs)) = trimmed.split_once('=') else {
            continue;
        };
        if !lhs.trim().eq_ignore_ascii_case(key) {
            continue;
        }
        let val = rhs.split(';').next()?.trim().trim_matches('"');
        if let Ok(num) = val.parse::<f64>() {
            return Some(num);
        }
    }
    None
}

/// Updates `key=value;` entries while preserving CRLF/LF endings, comments,
/// key order, and every untouched line verbatim. Missing keys are appended.
pub fn update_config_text(original: &str, updates: &[(&str, String)]) -> String {
    let eol = if original.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let ends_with_newline = original.ends_with('\n');
    let mut updated = vec![false; updates.len()];
    let mut out_lines: Vec<String> = Vec::new();

    for raw_line in original.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim_start();
        let mut replaced = None;
        if !trimmed.starts_with("//") {
            if let Some(eq_idx) = line.find('=') {
                let lhs = &line[..eq_idx];
                if let Some((ui, (_, new_val))) = updates
                    .iter()
                    .enumerate()
                    .find(|(_, (k, _))| lhs.trim().eq_ignore_ascii_case(k))
                {
                    let rhs = &line[eq_idx + 1..];
                    let semi_idx = rhs.find(';');
                    let trailing = semi_idx.map(|i| &rhs[i + 1..]).unwrap_or("");
                    updated[ui] = true;
                    replaced = Some(format!("{lhs}={new_val};{trailing}"));
                }
            }
        }
        out_lines.push(replaced.unwrap_or_else(|| line.to_owned()));
    }

    // If the original text ended with a trailing newline, split('\n') produced a final "".
    let had_trailing_empty = ends_with_newline && out_lines.last().is_some_and(String::is_empty);
    if had_trailing_empty {
        out_lines.pop();
    }
    for (ui, (key, val)) in updates.iter().enumerate() {
        if !updated[ui] {
            out_lines.push(format!("{key}={val};"));
        }
    }
    let mut result = out_lines.join(eol);
    if ends_with_newline || updates.iter().enumerate().any(|(i, _)| !updated[i]) {
        result.push_str(eol);
    }
    result
}

pub fn load_visual_config(docs_dir: &Path) -> Result<LoadedVisualConfig> {
    let profile_path = find_profile_file(docs_dir);
    let cfg_path = docs_dir.join("DayZ.cfg");
    let has_dayz_cfg = cfg_path.is_file();
    if profile_path.is_none() && !has_dayz_cfg {
        bail!(
            "No DayZ.cfg or *.DayZProfile found in {}. Launch DayZ once first.",
            docs_dir.display()
        );
    }

    let mut cfg = VisualConfig::default();
    let profile_file = if let Some(path) = &profile_path {
        let text = fs::read_to_string(path)
            .with_context(|| format!("Could not read {}", path.display()))?;
        if let Some(v) = parse_config_number(&text, "viewDistance") {
            cfg.view_distance = v.round() as u32;
        }
        if let Some(v) = parse_config_number(&text, "preferredObjectViewDistance") {
            cfg.object_view_distance = v.round() as u32;
        }
        if let Some(v) = parse_config_number(&text, "sceneComplexity") {
            cfg.scene_complexity = v.round() as u32;
        }
        if let Some(v) = parse_config_number(&text, "shadowZDistance") {
            cfg.shadow_z_distance = v.round() as u32;
        }
        if let Some(v) = parse_config_number(&text, "fov") {
            cfg.fov_deg = (v as f32).to_degrees();
        }
        if let Some(v) = parse_config_number(&text, "headBob") {
            cfg.head_bob = v as f32;
        }
        if let Some(v) = parse_config_number(&text, "mouseSmoothing") {
            cfg.mouse_smoothing = v.round() as u32;
        }
        path.file_name().map(|n| n.to_string_lossy().into_owned())
    } else {
        None
    };

    if has_dayz_cfg {
        let text = fs::read_to_string(&cfg_path)
            .with_context(|| format!("Could not read {}", cfg_path.display()))?;
        if let Some(v) = parse_config_number(&text, "VSync") {
            cfg.vsync = v >= 0.5;
        }
        if let Some(v) = parse_config_number(&text, "PostFX") {
            cfg.post_fx = v.round() as u32;
        }
        if let Some(v) = parse_config_number(&text, "FXAA") {
            cfg.fxaa = v.round() as u32;
        }
    }

    Ok(LoadedVisualConfig {
        config: cfg.clamped(),
        profile_file,
        has_dayz_cfg,
    })
}

fn fmt_float(v: f32) -> String {
    let s = format!("{v:.5}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" {
        "0".to_owned()
    } else {
        s.to_owned()
    }
}

pub fn apply_visual_config(
    docs_dir: &Path,
    snapshots_dir: &Path,
    cfg: &VisualConfig,
) -> Result<Vec<String>> {
    let c = cfg.clamped();
    let profile_path = find_profile_file(docs_dir);
    let cfg_path = docs_dir.join("DayZ.cfg");
    let has_cfg = cfg_path.is_file();
    if profile_path.is_none() && !has_cfg {
        bail!(
            "No DayZ.cfg or *.DayZProfile found in {}. Launch DayZ once first.",
            docs_dir.display()
        );
    }

    ensure_safety_backup(docs_dir, snapshots_dir)?;
    let mut updated_files = Vec::new();

    if let Some(path) = profile_path {
        let orig = fs::read_to_string(&path)?;
        let fov_rad = c.fov_deg.to_radians();
        let next = update_config_text(
            &orig,
            &[
                ("viewDistance", c.view_distance.to_string()),
                ("preferredObjectViewDistance", c.object_view_distance.to_string()),
                ("sceneComplexity", c.scene_complexity.to_string()),
                ("shadowZDistance", c.shadow_z_distance.to_string()),
                ("fov", fmt_float(fov_rad)),
                ("headBob", fmt_float(c.head_bob)),
                ("mouseSmoothing", c.mouse_smoothing.to_string()),
            ],
        );
        atomic_write(&path, next.as_bytes())?;
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            updated_files.push(name.to_owned());
        }
    }

    if has_cfg {
        let orig = fs::read_to_string(&cfg_path)?;
        let next = update_config_text(
            &orig,
            &[
                ("VSync", if c.vsync { "1" } else { "0" }.to_owned()),
                ("PostFX", c.post_fx.to_string()),
                ("FXAA", c.fxaa.to_string()),
            ],
        );
        atomic_write(&cfg_path, next.as_bytes())?;
        updated_files.push("DayZ.cfg".to_owned());
    }

    Ok(updated_files)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_pair(tag: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!(
            "dayz-rs-cfg-{tag}-{}-{}",
            std::process::id(),
            now_unix_secs()
        ));
        let docs = base.join("docs");
        let snaps = base.join("snaps");
        fs::create_dir_all(&docs).unwrap();
        fs::create_dir_all(&snaps).unwrap();
        (docs, snaps)
    }

    #[test]
    fn config_file_filter_excludes_logs_and_chars() {
        for ok in [
            "DayZ.cfg",
            "dayz.cfg",
            "player_settings.DayZProfile",
            "player.core.xml",
            "player.dayz_preset_User.xml",
            "player.preset_X1MouseKey.xml",
        ] {
            assert!(is_config_file(ok), "expected config file: {ok}");
        }
        for skip in [
            "chars.DayZProfile",
            "crash_2026-08-06_20-45-14.log",
            "script_2026-08-06.log",
            "warning_2026-08-06.log",
            "DayZ_x64.RPT",
            "settings.json",
        ] {
            assert!(!is_config_file(skip), "expected excluded: {skip}");
        }
    }

    #[test]
    fn lossless_config_update_preserves_untouched_keys_and_crlf() {
        let orig = "// header comment\r\nWindowWidth=2560;\r\nWindowHeight=1440;\r\nVSync=1; // keep note\r\nPostFX=2;\r\n";
        let out = update_config_text(
            orig,
            &[
                ("VSync", "0".into()),
                ("FXAA", "3".into()),
            ],
        );
        assert_eq!(
            out,
            "// header comment\r\nWindowWidth=2560;\r\nWindowHeight=1440;\r\nVSync=0; // keep note\r\nPostFX=2;\r\nFXAA=3;\r\n"
        );
    }

    #[test]
    fn visual_config_roundtrip_and_auto_backup_on_apply() {
        let (docs, snaps) = temp_pair("visual");
        let root = docs.parent().unwrap().to_path_buf();
        fs::write(
            docs.join("DayZ.cfg"),
            "WindowWidth=2560;\r\nVSync=1;\r\nPostFX=2;\r\nFXAA=4;\r\n",
        )
        .unwrap();
        fs::write(
            docs.join("tester_settings.DayZProfile"),
            "playerName=\"Tester\";\r\nfov=0.95993;\r\nviewDistance=4000;\r\npreferredObjectViewDistance=2400;\r\nsceneComplexity=1000000;\r\nshadowZDistance=250;\r\nheadBob=1;\r\nmouseSmoothing=30;\r\nIGUIScale=0.55;\r\n",
        )
        .unwrap();

        let loaded = load_visual_config(&docs).unwrap();
        assert_eq!(loaded.profile_file.as_deref(), Some("tester_settings.DayZProfile"));
        assert!(loaded.has_dayz_cfg);
        assert_eq!(loaded.config.view_distance, 4000);
        assert!(loaded.config.vsync);
        assert!((loaded.config.fov_deg - 55.0).abs() < 0.05);
        assert!((horiz_fov_16_9(55.0) - 85.4).abs() < 0.5);

        let mut next = loaded.config;
        next.apply_preset(VisualPreset::CompetitiveFps);
        assert!((next.fov_deg - loaded.config.fov_deg).abs() < 0.01);

        let files = apply_visual_config(&docs, &snaps, &next).unwrap();
        assert_eq!(files, vec!["tester_settings.DayZProfile", "DayZ.cfg"]);

        let updated_prof = fs::read_to_string(docs.join("tester_settings.DayZProfile")).unwrap();
        assert!(updated_prof.contains("playerName=\"Tester\";"));
        assert!(updated_prof.contains("IGUIScale=0.55;"));
        assert!(updated_prof.contains("viewDistance=1600;"));
        assert!(updated_prof.contains("mouseSmoothing=0;"));

        let after = load_visual_config(&docs).unwrap();
        assert_eq!(after.config.view_distance, 1600);
        assert_eq!(after.config.object_view_distance, 1100);
        assert!(!after.config.vsync);

        let list = list_snapshots(&snaps);
        assert!(list.iter().any(|s| s.id == AUTO_ORIGINAL_ID && s.auto_backup));
        assert!(list.iter().any(|s| s.id == AUTO_LATEST_ID && s.auto_backup));

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn snapshot_save_restore_and_self_restore_of_auto_backup() {
        let (docs, snaps) = temp_pair("snaps");
        let root = docs.parent().unwrap().to_path_buf();
        fs::write(docs.join("DayZ.cfg"), "VSync=1;\nPostFX=2;\n").unwrap();
        fs::write(
            docs.join("tester.dayz_preset_User.xml"),
            "<preset><input name=\"UAMoveForward\"><btn name=\"kW\" /></input></preset>\n",
        )
        .unwrap();
        fs::write(docs.join("chars.DayZProfile"), "do not back up\n").unwrap();
        fs::write(docs.join("crash_2026-01-01.log"), "noise\n").unwrap();

        let s1 = save_snapshot(&docs, &snaps, "My Keys!", false).unwrap();
        assert_eq!(s1.files, vec!["DayZ.cfg", "tester.dayz_preset_User.xml"]);
        let s2 = save_snapshot(&docs, &snaps, "My Keys!", false).unwrap();
        assert_ne!(s1.id, s2.id);

        // Apply edit, creating auto-backup-original & auto-backup-latest with VSync=1.
        let cfg = VisualConfig {
            vsync: false,
            ..VisualConfig::default()
        };
        apply_visual_config(&docs, &snaps, &cfg).unwrap();
        assert!(fs::read_to_string(docs.join("DayZ.cfg"))
            .unwrap()
            .contains("VSync=0;"));

        // Restoring auto-backup-latest itself must restore VSync=1 safely without self-clobbering.
        let count = restore_snapshot(&docs, &snaps, AUTO_LATEST_ID).unwrap();
        assert_eq!(count, 2);
        assert!(fs::read_to_string(docs.join("DayZ.cfg"))
            .unwrap()
            .contains("VSync=1;"));

        // User snapshot delete works and rejects traversal.
        assert!(delete_snapshot(&snaps, "../bad").is_err());
        delete_snapshot(&snaps, &s2.id).unwrap();
        assert!(!list_snapshots(&snaps).iter().any(|s| s.id == s2.id));

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    #[ignore = "reads real Documents/DayZ config files (read-only)"]
    fn real_documents_dayz_read_only() {
        let docs = dayz_docs_dir().expect("dayz_docs_dir");
        let files = list_config_files(&docs);
        let loaded = load_visual_config(&docs).expect("load_visual_config");
        assert!(loaded.config.fov_deg.is_finite());
        assert!(loaded.config.head_bob.is_finite());
        assert!(loaded.config.view_distance > 0);
        assert!(loaded.config.object_view_distance > 0);
        assert!(loaded.config.shadow_z_distance > 0);
        println!(
            "docs={} config_files={} profile={:?} has_dayz_cfg={} fov={:.2} vd={} ovd={} szd={}",
            docs.display(),
            files.len(),
            loaded.profile_file,
            loaded.has_dayz_cfg,
            loaded.config.fov_deg,
            loaded.config.view_distance,
            loaded.config.object_view_distance,
            loaded.config.shadow_z_distance
        );
    }
}
