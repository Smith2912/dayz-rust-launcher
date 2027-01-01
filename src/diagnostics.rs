//! Post-crash / kick RPT, crash log, script log, and BattlEye diagnostic analyzer.
//! Runs purely locally and redacts user profile directory names before display.
use crate::executor::BattlEyeStatusCode;
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::Duration,
};

const MAX_TAIL_BYTES: u64 = 128 * 1024;
const RECENT_WINDOW: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CulpritMod {
    pub name: String,
    pub steam_id: Option<u64>,
    pub matched_file: Option<String>,
}

#[derive(Clone, Debug)]
pub struct ModHint {
    pub name: String,
    pub steam_id: Option<u64>,
    pub path: String,
}

#[derive(Clone, Debug)]
pub struct Diagnosis {
    pub severity: Severity,
    pub title: String,
    pub summary: String,
    pub details: Vec<String>,
    pub culprit_mod: Option<CulpritMod>,
    pub source_file: Option<PathBuf>,
    pub logs_dir: Option<PathBuf>,
    pub exit_code: Option<i32>,
}

impl Diagnosis {
    pub fn plain_summary(&self) -> String {
        let mut out = format!("{}\n{}", self.title, self.summary);
        if let Some(m) = &self.culprit_mod {
            out.push_str(&format!("\nLikely mod: {}", m.name));
            if let Some(id) = m.steam_id {
                out.push_str(&format!(" (Workshop {id})"));
            }
        }
        if let Some(src) = &self.source_file {
            if let Some(name) = src.file_name().and_then(|n| n.to_str()) {
                out.push_str(&format!("\nSource log: {name}"));
            }
        }
        if let Some(code) = self.exit_code {
            out.push_str(&format!("\nExit code: {code} (0x{:08X})", code as u32));
        }
        if !self.details.is_empty() {
            out.push_str("\n\nRelevant log lines:\n");
            for d in &self.details {
                out.push_str(d);
                out.push('\n');
            }
        }
        out
    }
}

pub fn sanitize_line(line: &str) -> String {
    let trimmed = line.trim();
    let mut out = trimmed.to_owned();
    let lower = out.to_ascii_lowercase();
    for needle in [r"\users\", "/users/"] {
        let mut search_from = 0;
        while let Some(rel) = lower[search_from..].find(needle) {
            let idx = search_from + rel;
            let user_start = idx + needle.len();
            let sep = if needle.starts_with('\\') { '\\' } else { '/' };
            let drive_start = idx.saturating_sub(2);
            let has_drive = idx >= 2
                && out.as_bytes()[drive_start].is_ascii_alphabetic()
                && out.as_bytes()[drive_start + 1] == b':';
            if !has_drive {
                search_from = user_start;
                continue;
            }
            let rest = &out[user_start..];
            let user_len = rest.find(['\\', '/']).unwrap_or(rest.len());
            if user_len == 0 {
                search_from = user_start;
                continue;
            }
            let end = user_start + user_len;
            let _ = sep;
            let replacement = "%USERPROFILE%";
            out.replace_range(drive_start..end, replacement);
            return sanitize_remaining_users(out);
        }
    }
    out
}

fn sanitize_remaining_users(mut out: String) -> String {
    loop {
        let lower = out.to_ascii_lowercase();
        let mut replaced = false;
        for needle in [r"\users\", "/users/"] {
            let mut from = 0;
            while let Some(rel) = lower[from..].find(needle) {
                let idx = from + rel;
                let user_start = idx + needle.len();
                let drive_start = idx.saturating_sub(2);
                let has_drive = idx >= 2
                    && out.as_bytes()[drive_start].is_ascii_alphabetic()
                    && out.as_bytes()[drive_start + 1] == b':';
                if !has_drive {
                    from = user_start;
                    continue;
                }
                let rest = &out[user_start..];
                let user_len = rest.find(['\\', '/']).unwrap_or(rest.len());
                if user_len == 0 {
                    from = user_start;
                    continue;
                }
                out.replace_range(drive_start..user_start + user_len, "%USERPROFILE%");
                replaced = true;
                break;
            }
            if replaced {
                break;
            }
        }
        if !replaced {
            return out;
        }
    }
}

fn extract_workshop_id(text: &str) -> Option<u64> {
    let norm = text.replace('/', "\\").to_ascii_lowercase();
    if let Some((_, after)) = norm.split_once(r"workshop\content\221100\") {
        let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(id) = digits.parse::<u64>() {
            if id != 0 {
                return Some(id);
            }
        }
    }
    if let Some((_, after)) = norm.split_once(r"!dzbl\@") {
        let seg = after.split('\\').next().unwrap_or("");
        if let Some((_, id_str)) = seg.rsplit_once('_') {
            if let Ok(id) = id_str.parse::<u64>() {
                if id != 0 {
                    return Some(id);
                }
            }
        }
    }
    None
}

fn extract_pbo_stem(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    let end = lower.find(".pbo")?;
    let before = &line[..end];
    let start = before
        .rfind(['\\', '/', '"', '\'', ' ', ':', ';', '(', '['])
        .map(|i| i + 1)
        .unwrap_or(0);
    let stem = before[start..].trim();
    if stem.is_empty() || stem.len() > 96 {
        None
    } else {
        Some(stem.to_owned())
    }
}

fn match_mod_by_path(path_text: &str, mods: &[ModHint]) -> Option<CulpritMod> {
    if let Some(id) = extract_workshop_id(path_text) {
        if let Some(m) = mods.iter().find(|m| m.steam_id == Some(id)) {
            return Some(CulpritMod {
                name: m.name.clone(),
                steam_id: Some(id),
                matched_file: Some(sanitize_line(path_text)),
            });
        }
        return Some(CulpritMod {
            name: format!("Workshop {id}"),
            steam_id: Some(id),
            matched_file: Some(sanitize_line(path_text)),
        });
    }
    let norm = path_text.replace('/', "\\").to_ascii_lowercase();
    for m in mods {
        let mp = m.path.replace('/', "\\").to_ascii_lowercase();
        if !mp.is_empty() && norm.contains(&mp) {
            return Some(CulpritMod {
                name: m.name.clone(),
                steam_id: m.steam_id,
                matched_file: Some(sanitize_line(path_text)),
            });
        }
    }
    None
}

fn match_mod_by_pbo(stem: &str, mods: &[ModHint], game_dir: Option<&Path>) -> Option<CulpritMod> {
    let stem_lower = stem.to_ascii_lowercase();
    if let Some(root) = game_dir {
        let pbo_name = format!("{stem_lower}.pbo");
        for m in mods {
            let dir = if Path::new(&m.path).is_absolute() {
                PathBuf::from(&m.path)
            } else {
                root.join(&m.path)
            };
            let addons = dir.join("addons");
            if let Ok(entries) = fs::read_dir(addons) {
                for entry in entries.flatten() {
                    if entry.file_name().to_string_lossy().to_ascii_lowercase() == pbo_name {
                        return Some(CulpritMod {
                            name: m.name.clone(),
                            steam_id: m.steam_id,
                            matched_file: Some(format!("{stem}.pbo")),
                        });
                    }
                }
            }
        }
    }
    let compact: String = stem_lower
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    if compact.len() >= 4 {
        for m in mods {
            let mname: String = m
                .name
                .to_ascii_lowercase()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect();
            if !mname.is_empty() && (compact.contains(&mname) || mname.contains(&compact)) {
                return Some(CulpritMod {
                    name: m.name.clone(),
                    steam_id: m.steam_id,
                    matched_file: Some(format!("{stem}.pbo")),
                });
            }
        }
    }
    None
}

fn match_mod_by_script(line: &str, mods: &[ModHint]) -> Option<CulpritMod> {
    if let Some(c) = match_mod_by_path(line, mods) {
        return Some(c);
    }
    let lower = line.to_ascii_lowercase();
    let best = mods.iter().find(|m| {
        let clean: String = m
            .name
            .to_ascii_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        clean.len() >= 5 && lower.contains(&clean)
    })?;
    Some(CulpritMod {
        name: best.name.clone(),
        steam_id: best.steam_id,
        matched_file: Some(sanitize_line(line)),
    })
}

fn collect_lines_with_context(
    text: Option<&str>,
    after: usize,
    pred: impl Fn(&str) -> bool,
) -> Vec<String> {
    let Some(text) = text else {
        return Vec::new();
    };
    let lines: Vec<&str> = text.lines().collect();
    let mut hits: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| pred(&l.to_ascii_lowercase()))
        .map(|(i, _)| i)
        .collect();
    if hits.is_empty() {
        return Vec::new();
    }
    let start_hits = if hits.len() > 3 {
        hits.split_off(hits.len() - 3)
    } else {
        hits
    };
    let mut out = Vec::new();
    let mut included = std::collections::BTreeSet::new();
    for idx in start_hits {
        let end = (idx + 1 + after).min(lines.len());
        for (j, line) in lines.iter().enumerate().take(end).skip(idx) {
            if included.insert(j) {
                let s = sanitize_line(line);
                if !s.is_empty() {
                    out.push(s);
                }
            }
        }
    }
    out
}

fn collect_lines(text: Option<&str>, pred: impl Fn(&str) -> bool) -> Vec<String> {
    collect_lines_with_context(text, 0, pred)
}

#[allow(clippy::too_many_arguments)]
pub fn analyze_logs(
    exit_code: Option<i32>,
    be_events: &[(BattlEyeStatusCode, Option<String>)],
    rpt_tail: Option<&str>,
    crash_tail: Option<&str>,
    script_tail: Option<&str>,
    mods: &[ModHint],
    game_dir: Option<&Path>,
    source_file: Option<PathBuf>,
    logs_dir: Option<PathBuf>,
) -> Diagnosis {
    // 1. BattlEye FileLoadingBlocked.
    for (code, msg) in be_events.iter().rev() {
        if *code == BattlEyeStatusCode::FileLoadingBlocked {
            let blocked = msg.as_deref().unwrap_or("Unknown file");
            let culprit = match_mod_by_path(blocked, mods);
            let (title, summary) = if let Some(ref c) = culprit {
                (
                    "BattlEye blocked a mod file".to_owned(),
                    format!(
                        "BattlEye stopped loading a file belonging to \"{}\". Repairing that Workshop mod usually fixes this.",
                        c.name
                    ),
                )
            } else {
                (
                    "BattlEye blocked a file from loading".to_owned(),
                    "BattlEye blocked an overlay, DLL, or modified game file. Close extra overlays/reshade tools or verify DayZ files in Steam."
                        .to_owned(),
                )
            };
            return Diagnosis {
                severity: Severity::Error,
                title,
                summary,
                details: vec![sanitize_line(blocked)],
                culprit_mod: culprit,
                source_file,
                logs_dir,
                exit_code,
            };
        }
    }

    // 2. BattlEye service / init errors.
    for (code, msg) in be_events.iter().rev() {
        if code.is_error() {
            let (title, summary) = match code {
                BattlEyeStatusCode::InitializationFailed => (
                    "BattlEye failed to initialize",
                    "BattlEye could not start cleanly. Restart Steam, check antivirus exclusions, or verify DayZ files.",
                ),
                BattlEyeStatusCode::InstallFailed => (
                    "BattlEye installation failed",
                    "Windows did not allow the BattlEye service to install. Accept the admin prompt or verify DayZ files in Steam.",
                ),
                BattlEyeStatusCode::UpdateFailed => (
                    "BattlEye update failed",
                    "BattlEye could not download its update. Check your firewall or internet connection and try again.",
                ),
                BattlEyeStatusCode::CommunicationFailed => (
                    "BattlEye connection failed",
                    "The launcher lost communication with BattlEye. Make sure antivirus software is not blocking BEService.",
                ),
                BattlEyeStatusCode::StartFailed => (
                    "BattlEye failed to start",
                    "The BattlEye anti-cheat service did not start. Restart Steam or reinstall BattlEye from DayZ's folder.",
                ),
                _ => (
                    "BattlEye reported a launch error",
                    "BattlEye could not launch DayZ. Review the log lines below and verify DayZ files in Steam.",
                ),
            };
            let mut details = vec![format!("BattlEye status: {code:?}")];
            if let Some(m) = msg {
                details.push(sanitize_line(m));
            }
            return Diagnosis {
                severity: Severity::Error,
                title: title.to_owned(),
                summary: summary.to_owned(),
                details,
                culprit_mod: None,
                source_file,
                logs_dir,
                exit_code,
            };
        }
    }

    // 3. PBO / signature / missing addon kicks in RPT.
    let pbo_lines = collect_lines(rpt_tail, |l| {
        l.contains("are not signed by a key accepted by this server")
            || l.contains("missing addon")
            || l.contains("requires addon")
            || l.contains("data verification failed")
            || l.contains("invalid signature")
            || l.contains("corrupted data")
            || (l.contains(".pbo")
                && (l.contains("error")
                    || l.contains("corrupt")
                    || l.contains("missing")
                    || l.contains("signature")
                    || l.contains("bisign")))
    });
    if !pbo_lines.is_empty() {
        let mut culprit = None;
        for line in pbo_lines.iter().rev() {
            if let Some(c) = match_mod_by_path(line, mods) {
                culprit = Some(c);
                break;
            }
            if let Some(stem) = extract_pbo_stem(line) {
                if let Some(c) = match_mod_by_pbo(&stem, mods, game_dir) {
                    culprit = Some(c);
                    break;
                }
            }
        }
        let lower_joined = pbo_lines.join("\n").to_ascii_lowercase();
        let (title, summary) = if lower_joined.contains("not signed")
            || lower_joined.contains("signature")
        {
            if let Some(ref c) = culprit {
                (
                    "Server rejected a mod signature".to_owned(),
                    format!(
                        "The server refused \"{}\". Its Workshop files may be outdated or corrupted—try verifying and repairing it.",
                        c.name
                    ),
                )
            } else {
                (
                    "Server rejected a mod signature".to_owned(),
                    "A loaded mod file or signature did not match what the server expects. Verify your mods or reconnect through Join."
                        .to_owned(),
                )
            }
        } else if lower_joined.contains("missing addon") || lower_joined.contains("requires addon")
        {
            (
                "Missing required mod content".to_owned(),
                "DayZ stopped because a required addon or dependency mod is missing. Rejoin from the server browser so every mod is checked."
                    .to_owned(),
            )
        } else {
            (
                "Corrupted or unreadable mod file".to_owned(),
                "DayZ could not read or verify a mod .pbo file. Repairing the affected Workshop mod should fix it."
                    .to_owned(),
            )
        };
        return Diagnosis {
            severity: Severity::Error,
            title,
            summary,
            details: pbo_lines,
            culprit_mod: culprit,
            source_file,
            logs_dir,
            exit_code,
        };
    }

    // 4. Server kicks / version mismatch / full / password / timeout.
    let kick_lines = collect_lines(rpt_tail, |l| {
        l.contains("you were kicked off the game")
            || l.contains("battleye:")
            || l.contains("script restriction")
            || l.contains("client not responding")
            || l.contains("bad version")
            || l.contains("server is full")
            || l.contains("wrong password")
            || l.contains("not whitelisted")
            || l.contains("connection failed")
    });
    if !kick_lines.is_empty() {
        let joined = kick_lines.join("\n").to_ascii_lowercase();
        let (title, summary) = if joined.contains("bad version") {
            (
                "Game version mismatch",
                "Your DayZ version does not match this server. Update DayZ in Steam and try again.",
            )
        } else if joined.contains("server is full") {
            (
                "Server is full",
                "Every player slot was taken. Try \"Watch for open slot\" on the server row to get alerted when a spot opens.",
            )
        } else if joined.contains("wrong password") {
            (
                "Incorrect server password",
                "The server rejected the password. Double-check it and reconnect.",
            )
        } else if joined.contains("client not responding") {
            (
                "BattlEye timed out",
                "BattlEye stopped hearing from your game (common during long loads or network spikes). Try rejoining.",
            )
        } else if joined.contains("script restriction") {
            (
                "Kicked by BattlEye filter",
                "The server's BattlEye script filter kicked you. Verify your loaded mods match the server exactly.",
            )
        } else {
            (
                "Disconnected or kicked by server",
                "The server ended your session. Check the log lines below for the exact reason.",
            )
        };
        return Diagnosis {
            severity: Severity::Warning,
            title: title.to_owned(),
            summary: summary.to_owned(),
            details: kick_lines,
            culprit_mod: None,
            source_file,
            logs_dir,
            exit_code,
        };
    }

    // 5. Mod script crashes.
    let script_lines = collect_lines_with_context(script_tail.or(rpt_tail), 2, |l| {
        l.contains("null pointer to instance")
            || l.contains("script error")
            || l.contains("cannot compile script")
            || l.contains("fatal error")
    });
    if !script_lines.is_empty() {
        let mut culprit = None;
        for line in script_lines.iter().rev() {
            if let Some(c) = match_mod_by_script(line, mods) {
                culprit = Some(c);
                break;
            }
        }
        let summary = if let Some(ref c) = culprit {
            format!(
                "A DayZ script crashed, likely involving \"{}\". Repairing that mod or reporting the crash lines to the server helps.",
                c.name
            )
        } else {
            "A game or mod script hit an unhandled error and closed DayZ. Check the lines below to see which script failed."
                .to_owned()
        };
        return Diagnosis {
            severity: Severity::Error,
            title: "Game script crash".to_owned(),
            summary,
            details: script_lines,
            culprit_mod: culprit,
            source_file,
            logs_dir,
            exit_code,
        };
    }

    // 6. Native C++ / GPU / memory crashes.
    let crash_lines = collect_lines(crash_tail.or(rpt_tail), |l| {
        l.contains("exception_access_violation")
            || l.contains("dxgi_error_device_removed")
            || l.contains("dxgi_error_device_hung")
            || l.contains("out_of_memory")
            || l.contains("out of memory")
            || l.contains("d3d11")
    });
    if !crash_lines.is_empty() {
        let joined = crash_lines.join("\n").to_ascii_lowercase();
        let (title, summary) = if joined.contains("dxgi_error_device") {
            (
                "Graphics driver reset (GPU crash)",
                "Windows reset your graphics driver while DayZ was running. Update GPU drivers or dial back any overclock.",
            )
        } else if joined.contains("out_of_memory") || joined.contains("out of memory") {
            (
                "DayZ ran out of memory",
                "Your PC ran short on RAM or VRAM. Close heavy background apps or reduce texture/view distance settings.",
            )
        } else {
            (
                "DayZ crashed (access violation)",
                "DayZ hit a native memory crash. If it happens only on one server, verify its mods; otherwise verify DayZ files in Steam.",
            )
        };
        return Diagnosis {
            severity: Severity::Error,
            title: title.to_owned(),
            summary: summary.to_owned(),
            details: crash_lines,
            culprit_mod: None,
            source_file,
            logs_dir,
            exit_code,
        };
    }

    // 7. Windows exit code fallback.
    if let Some(code) = exit_code.filter(|&c| c != 0) {
        let unsigned = code as u32;
        let (title, summary) = match unsigned {
            0xC000_0005 => (
                "DayZ crashed (0xC0000005 access violation)",
                "Windows closed DayZ after an illegal memory read/write. Verify mods and game files in Steam.",
            ),
            0xC000_0135 => (
                "Missing Windows library (0xC0000135)",
                "A required DLL could not be found. Reinstall Visual C++ Redistributable or verify DayZ files in Steam.",
            ),
            0xC000_0409 => (
                "DayZ stopped due to stack corruption (0xC0000409)",
                "Windows terminated DayZ for safety after a memory corruption error. Update GPU drivers and verify mods.",
            ),
            0xC000_001D => (
                "Illegal CPU instruction (0xC000001D)",
                "DayZ hit an unsupported instruction. Verify DayZ game files in Steam.",
            ),
            _ => (
                "Game exited unexpectedly",
                "DayZ stopped with a non-zero exit code, but no matching crash line was found in the latest logs.",
            ),
        };
        return Diagnosis {
            severity: Severity::Warning,
            title: title.to_owned(),
            summary: summary.to_owned(),
            details: vec![format!("Exit code: {code} (0x{unsigned:08X})")],
            culprit_mod: None,
            source_file,
            logs_dir,
            exit_code,
        };
    }

    Diagnosis {
        severity: Severity::Info,
        title: "No recent crash or kick detected".to_owned(),
        summary: "Your latest DayZ logs do not show a BattlEye block, mod signature error, or crash signature."
            .to_owned(),
        details: Vec::new(),
        culprit_mod: None,
        source_file,
        logs_dir,
        exit_code,
    }
}

fn read_tail(path: &Path, limit: u64) -> Option<String> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    if len > limit {
        let _ = f.seek(SeekFrom::End(-(limit as i64)));
    }
    let mut buf = Vec::with_capacity(len.min(limit) as usize);
    f.take(limit).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn newest_file(dir: &Path, prefix: &str, suffix: &str, recent_only: bool) -> Option<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !name.starts_with(prefix) || !name.ends_with(suffix) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if recent_only && modified.elapsed().is_ok_and(|age| age > RECENT_WINDOW) {
            continue;
        }
        if best.as_ref().is_none_or(|(t, _)| modified > *t) {
            best = Some((modified, path));
        }
    }
    best.map(|(_, p)| p)
}

pub fn default_logs_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("DayZ"))
}

fn newest_rpt(dir: &Path, recent_only: bool) -> Option<PathBuf> {
    let client = newest_file(dir, "DayZ_x64_", ".RPT", recent_only);
    let server = newest_file(dir, "DayZServer_x64_", ".RPT", recent_only);
    match (client, server) {
        (Some(c), Some(s)) => {
            let ct = c.metadata().and_then(|m| m.modified()).ok();
            let st = s.metadata().and_then(|m| m.modified()).ok();
            if st >= ct {
                Some(s)
            } else {
                Some(c)
            }
        }
        (c, s) => c.or(s),
    }
}

fn analyze_in_dir(
    logs_dir: Option<PathBuf>,
    exit_code: Option<i32>,
    be_events: Vec<(BattlEyeStatusCode, Option<String>)>,
    mods: Vec<ModHint>,
    game_dir: Option<PathBuf>,
    recent_only: bool,
) -> Diagnosis {
    let rpt = logs_dir
        .as_deref()
        .and_then(|d| newest_rpt(d, recent_only));
    let crash = logs_dir
        .as_deref()
        .and_then(|d| newest_file(d, "crash_", ".log", recent_only));
    let script = rpt.as_deref().and_then(|p| {
        let stem = p.file_stem()?.to_str()?;
        let stamp = stem
            .strip_prefix("DayZServer_x64_")
            .or_else(|| stem.strip_prefix("DayZ_x64_"))?;
        let candidate = p.parent()?.join(format!("script_{stamp}.log"));
        candidate.is_file().then_some(candidate)
    });
    let rpt_tail = rpt.as_deref().and_then(|p| read_tail(p, MAX_TAIL_BYTES));
    let crash_tail = crash.as_deref().and_then(|p| read_tail(p, MAX_TAIL_BYTES));
    let script_tail = script.as_deref().and_then(|p| read_tail(p, MAX_TAIL_BYTES));
    let source = crash.clone().or(rpt);
    analyze_logs(
        exit_code,
        &be_events,
        rpt_tail.as_deref(),
        crash_tail.as_deref(),
        script_tail.as_deref(),
        &mods,
        game_dir.as_deref(),
        source,
        logs_dir,
    )
}

pub fn analyze_latest(
    exit_code: Option<i32>,
    be_events: Vec<(BattlEyeStatusCode, Option<String>)>,
    mods: Vec<ModHint>,
    game_dir: Option<PathBuf>,
    recent_only: bool,
) -> Diagnosis {
    let logs_dir = default_logs_dir().filter(|p| p.is_dir());
    analyze_in_dir(logs_dir, exit_code, be_events, mods, game_dir, recent_only)
}

pub fn analyze_server_logs(
    logs_dir: PathBuf,
    exit_code: Option<i32>,
    mods: Vec<ModHint>,
    game_dir: Option<PathBuf>,
) -> Diagnosis {
    let dir = logs_dir.is_dir().then_some(logs_dir);
    analyze_in_dir(dir, exit_code, Vec::new(), mods, game_dir, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_mods() -> Vec<ModHint> {
        vec![
            ModHint {
                name: "CF".into(),
                steam_id: Some(1559212036),
                path: r"!dzbl\@CF_1559212036".into(),
            },
            ModHint {
                name: "CoolWeapons".into(),
                steam_id: Some(2999000111),
                path: r"!dzbl\@CoolWeapons_2999000111".into(),
            },
        ]
    }

    #[test]
    fn battleye_blocked_workshop_mod_and_sanitizes_path() {
        let msg = r"Blocked loading of file: C:\Users\Alice\AppData\Local\Steam\workshop\content\221100\2999000111\addons\coolweapons.pbo";
        let d = analyze_logs(
            Some(1),
            &[(BattlEyeStatusCode::FileLoadingBlocked, Some(msg.into()))],
            None,
            None,
            None,
            &sample_mods(),
            None,
            None,
            None,
        );
        assert_eq!(d.severity, Severity::Error);
        assert_eq!(
            d.culprit_mod.as_ref().and_then(|m| m.steam_id),
            Some(2999000111)
        );
        assert!(!d.details[0].contains("Alice"));
        assert!(d.details[0].contains("%USERPROFILE%"));
    }

    #[test]
    fn battleye_blocked_third_party_dll_has_no_mod() {
        let d = analyze_logs(
            Some(1),
            &[(
                BattlEyeStatusCode::FileLoadingBlocked,
                Some(r"C:\Program Files\Overlay\dxgi.dll".into()),
            )],
            None,
            None,
            None,
            &sample_mods(),
            None,
            None,
            None,
        );
        assert_eq!(d.severity, Severity::Error);
        assert!(d.culprit_mod.is_none());
    }

    #[test]
    fn pbo_signature_kick_identifies_mod() {
        let rpt = r#"22:10:00 Files "C:\Games\DayZ\!dzbl\@CoolWeapons_2999000111\addons\coolweapons.pbo" are not signed by a key accepted by this server."#;
        let d = analyze_logs(
            Some(1),
            &[],
            Some(rpt),
            None,
            None,
            &sample_mods(),
            None,
            None,
            None,
        );
        assert!(d.title.to_lowercase().contains("signature"));
        assert_eq!(
            d.culprit_mod.as_ref().and_then(|m| m.steam_id),
            Some(2999000111)
        );
    }

    #[test]
    fn script_null_pointer_attributes_mod() {
        let script = "SCRIPT    (E): NULL pointer to instance\nClass: 'CoolWeapons_Rifle'\n";
        let d = analyze_logs(
            Some(1),
            &[],
            None,
            None,
            Some(script),
            &sample_mods(),
            None,
            None,
            None,
        );
        assert_eq!(d.title, "Game script crash");
        assert_eq!(
            d.culprit_mod.as_ref().and_then(|m| m.steam_id),
            Some(2999000111)
        );
    }

    #[test]
    fn gpu_driver_reset_detected() {
        let crash = "Reason: DXGI_ERROR_DEVICE_REMOVED at 0x00007FF7";
        let d = analyze_logs(
            Some(-1073741819),
            &[],
            None,
            Some(crash),
            None,
            &[],
            None,
            None,
            None,
        );
        assert!(d.title.to_lowercase().contains("graphics driver"));
    }

    #[test]
    fn windows_access_violation_exit_code_and_clean_info() {
        let err = analyze_logs(
            Some(0xC000_0005u32 as i32),
            &[],
            None,
            None,
            None,
            &[],
            None,
            None,
            None,
        );
        assert_eq!(err.severity, Severity::Warning);
        assert!(err.title.contains("0xC0000005"));

        let clean = analyze_logs(Some(0), &[], None, None, None, &[], None, None, None);
        assert_eq!(clean.severity, Severity::Info);
    }

    #[test]
    fn server_rpt_mod_error_identifies_culprit_and_redacts_path() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "dayz-rs-srv-diag-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let rpt = dir.join("DayZServer_x64_2026-12-28_22-00-00.RPT");
        fs::write(
            &rpt,
            "ERROR: Missing addon in C:\\Users\\Bob\\Steam\\steamapps\\common\\DayZ\\!dzbl\\@CoolWeapons_2999000111\\addons\\coolweapons.pbo\n",
        )
        .unwrap();
        let d = analyze_server_logs(dir.clone(), Some(1), sample_mods(), None);
        assert_eq!(d.severity, Severity::Error);
        assert_eq!(
            d.culprit_mod.as_ref().and_then(|m| m.steam_id),
            Some(2999000111)
        );
        assert!(!d.details.join(" ").contains("Bob"));
        assert!(d.details.join(" ").contains("%USERPROFILE%"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "reads real DayZ logs in LOCALAPPDATA (read-only)"]
    fn real_dayz_logs_read_only() {
        let game_dir = crate::locator::GamePaths::locate().ok().map(|p| p.game_dir);
        let d = analyze_latest(Some(0), Vec::new(), Vec::new(), game_dir, false);
        println!(
            "severity={:?} title={:?} source={:?} details={} culprit={:?}",
            d.severity,
            d.title,
            d.source_file.as_ref().and_then(|p| p.file_name()),
            d.details.len(),
            d.culprit_mod.as_ref().map(|m| (&m.name, m.steam_id))
        );
    }
}
