//! Port of GameLocator: find the DayZ install.
//! Order:
//!   1. DAYZ_GAME_DIR environment override (if set and contains DayZ_x64.exe)
//!   2. HKLM\SOFTWARE[\WOW6432Node]\bohemia interactive\DayZ -> "main"
//!   3. Steam registry roots (HKLM/WOW6432Node/HKCU) + steamapps\libraryfolders.vdf
//!   4. Standard Steam library paths across common drive letters

use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub const GAME_EXE_64: &str = "DayZ_x64.exe";
pub const SERVER_EXE_64: &str = "DayZServer_x64.exe";
pub const BATTLEYE_EXE: &str = "DayZ_BE.exe";

#[derive(Debug, thiserror::Error)]
pub enum LocateError {
    #[error("DayZ not found in registry or standard Steam paths")]
    NotFound,
    #[error("game executable missing: {0}")]
    ExeMissing(PathBuf),
}

fn try_env_override() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("DAYZ_GAME_DIR")?);
    p.join(GAME_EXE_64).exists().then_some(p)
}

fn try_bohemia_registry() -> Option<PathBuf> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ};
    let key = winreg::RegKey::predef(HKEY_LOCAL_MACHINE);
    for subkey in [
        r"SOFTWARE\bohemia interactive\DayZ",
        r"SOFTWARE\WOW6432Node\bohemia interactive\DayZ",
    ] {
        if let Ok(dayz) = key.open_subkey_with_flags(subkey, KEY_READ) {
            if let Ok(main) = dayz.get_value::<String, _>("main") {
                let p = PathBuf::from(&main);
                if p.join(GAME_EXE_64).exists() {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn push_unique_path(out: &mut Vec<PathBuf>, seen: &mut HashSet<String>, raw: PathBuf) {
    let key = raw.to_string_lossy().to_ascii_lowercase();
    if !key.is_empty() && seen.insert(key) {
        out.push(raw);
    }
}

fn unescape_vdf_path(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else if c == '/' {
            out.push('\\');
        } else {
            out.push(c);
        }
    }
    out
}

fn tokenize_vdf_quoted(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '"' {
            if c == '/' && chars.peek() == Some(&'/') {
                break;
            }
            continue;
        }
        let mut buf = String::new();
        let mut closed = false;
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                if let Some(next) = chars.next() {
                    buf.push('\\');
                    buf.push(next);
                } else {
                    break;
                }
            } else if ch == '"' {
                closed = true;
                break;
            } else {
                buf.push(ch);
            }
        }
        if closed {
            tokens.push(buf);
        }
    }
    tokens
}

pub(crate) fn parse_library_folders_vdf(text: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut depth: usize = 0;
    let mut in_library_folders = false;
    let mut pending_root = false;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        if line == "{" {
            depth += 1;
            if depth == 1 && pending_root {
                in_library_folders = true;
                pending_root = false;
            }
            continue;
        }
        if line == "}" {
            if depth == 1 && in_library_folders {
                in_library_folders = false;
            }
            depth = depth.saturating_sub(1);
            pending_root = false;
            continue;
        }
        let tokens = tokenize_vdf_quoted(line);
        if depth == 0 {
            if let Some(first) = tokens.first() {
                pending_root = first.eq_ignore_ascii_case("libraryfolders");
            }
            continue;
        }
        if !in_library_folders || tokens.len() < 2 {
            continue;
        }
        let key = &tokens[0];
        let val = &tokens[1];
        let is_modern = depth >= 2 && key.eq_ignore_ascii_case("path");
        let is_legacy =
            depth == 1 && !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit());
        if is_modern || is_legacy {
            let unescaped = unescape_vdf_path(val).trim().to_owned();
            if !unescaped.is_empty() {
                push_unique_path(&mut out, &mut seen, PathBuf::from(unescaped));
            }
        }
    }
    out
}

fn steam_roots() -> Vec<PathBuf> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ};
    let mut roots = Vec::new();
    let mut seen = HashSet::new();
    let hklm = winreg::RegKey::predef(HKEY_LOCAL_MACHINE);
    for subkey in [r"SOFTWARE\Valve\Steam", r"SOFTWARE\WOW6432Node\Valve\Steam"] {
        if let Ok(steam) = hklm.open_subkey_with_flags(subkey, KEY_READ) {
            if let Ok(p) = steam.get_value::<String, _>("InstallPath") {
                push_unique_path(&mut roots, &mut seen, PathBuf::from(p));
            }
        }
    }
    let hkcu = winreg::RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(steam) = hkcu.open_subkey_with_flags(r"SOFTWARE\Valve\Steam", KEY_READ) {
        for value_name in ["SteamPath", "InstallPath"] {
            if let Ok(p) = steam.get_value::<String, _>(value_name) {
                let normalized = p.replace('/', "\\");
                push_unique_path(&mut roots, &mut seen, PathBuf::from(normalized));
            }
        }
    }
    roots
}

fn try_steam_libraries() -> Option<PathBuf> {
    let mut checked = HashSet::new();
    for root in steam_roots() {
        let mut candidates = vec![root.clone()];
        let vdf = root.join("steamapps").join("libraryfolders.vdf");
        if let Ok(text) = std::fs::read_to_string(&vdf) {
            candidates.extend(parse_library_folders_vdf(&text));
        }
        for lib in candidates {
            let key = lib.to_string_lossy().to_ascii_lowercase();
            if !checked.insert(key) {
                continue;
            }
            let dayz = Path::new(&lib)
                .join("steamapps")
                .join("common")
                .join("DayZ");
            if dayz.join(GAME_EXE_64).exists() {
                return Some(dayz);
            }
        }
    }
    None
}

fn try_standard_steam_paths() -> Option<PathBuf> {
    let candidates = [
        r"C:\Program Files (x86)\Steam\steamapps\common\DayZ",
        r"C:\Program Files\Steam\steamapps\common\DayZ",
        r"D:\Steam\steamapps\common\DayZ",
        r"D:\SteamLibrary\steamapps\common\DayZ",
        r"E:\SteamLibrary\steamapps\common\DayZ",
        r"F:\SteamLibrary\steamapps\common\DayZ",
        r"G:\SteamLibrary\steamapps\common\DayZ",
    ];
    candidates
        .iter()
        .map(PathBuf::from)
        .find(|p| p.join(GAME_EXE_64).exists())
}

pub fn locate_game_dir() -> Result<PathBuf, LocateError> {
    try_env_override()
        .or_else(try_bohemia_registry)
        .or_else(try_steam_libraries)
        .or_else(try_standard_steam_paths)
        .ok_or(LocateError::NotFound)
}

pub fn locate_server_dir(game_dir: &Path) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("DAYZ_SERVER_DIR").map(PathBuf::from) {
        if p.join(SERVER_EXE_64).is_file() {
            return Some(p);
        }
    }
    if let Some(sibling) = game_dir.parent().map(|p| p.join("DayZServer")) {
        if sibling.join(SERVER_EXE_64).is_file() {
            return Some(sibling);
        }
    }
    let mut checked = HashSet::new();
    for root in steam_roots() {
        let mut candidates = vec![root.clone()];
        let vdf = root.join("steamapps").join("libraryfolders.vdf");
        if let Ok(text) = std::fs::read_to_string(&vdf) {
            candidates.extend(parse_library_folders_vdf(&text));
        }
        for lib in candidates {
            let key = lib.to_string_lossy().to_ascii_lowercase();
            if !checked.insert(key) {
                continue;
            }
            let srv = Path::new(&lib)
                .join("steamapps")
                .join("common")
                .join("DayZServer");
            if srv.join(SERVER_EXE_64).is_file() {
                return Some(srv);
            }
        }
    }
    [
        r"C:\Program Files (x86)\Steam\steamapps\common\DayZServer",
        r"C:\Program Files\Steam\steamapps\common\DayZServer",
        r"D:\Steam\steamapps\common\DayZServer",
        r"D:\SteamLibrary\steamapps\common\DayZServer",
        r"E:\SteamLibrary\steamapps\common\DayZServer",
        r"F:\SteamLibrary\steamapps\common\DayZServer",
        r"G:\SteamLibrary\steamapps\common\DayZServer",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|p| p.join(SERVER_EXE_64).is_file())
}

#[derive(Clone)]
pub struct GamePaths {
    pub game_dir: PathBuf,
    pub game_exe: PathBuf,
    pub battl_eye_exe: PathBuf,
}

impl GamePaths {
    pub fn locate() -> Result<Self, LocateError> {
        let game_dir = locate_game_dir()?;
        let game_exe = game_dir.join(GAME_EXE_64);
        let battl_eye_exe = game_dir.join(BATTLEYE_EXE);
        if !game_exe.exists() {
            return Err(LocateError::ExeMissing(game_exe));
        }
        Ok(Self {
            game_dir,
            game_exe,
            battl_eye_exe,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modern_libraryfolders_vdf() {
        let vdf = r#"
"libraryfolders"
{
    "0"
    {
        "path"      "C:\\Program Files (x86)\\Steam"
        "label"     ""
        "apps"
        {
            "221100"    "33335088108"
        }
    }
    "1"
    {
        "path"      "D:/Games/SteamLibrary"
    }
    "2"
    {
        "path"      "d:\\Games\\SteamLibrary"
    }
}
"#;
        assert_eq!(
            parse_library_folders_vdf(vdf),
            vec![
                PathBuf::from(r"C:\Program Files (x86)\Steam"),
                PathBuf::from(r"D:\Games\SteamLibrary"),
            ]
        );
    }

    #[test]
    fn parses_legacy_libraryfolders_vdf() {
        let vdf = r#"
"LibraryFolders"
{
    "TimeNextStatsReport"   "1600000000"
    "ContentStatsID"        "123456"
    "1"     "E:\\SteamLibrary"
    "2"     "F:\\Games\\Steam"
}
"#;
        assert_eq!(
            parse_library_folders_vdf(vdf),
            vec![
                PathBuf::from(r"E:\SteamLibrary"),
                PathBuf::from(r"F:\Games\Steam"),
            ]
        );
    }

    #[test]
    fn ignores_malformed_vdf() {
        let vdf = r#"
"other"
{
    "0"
    {
        "path" "C:\\ShouldIgnore"
    }
}
"libraryfolders"
{
    "0"
    {
        "path" "unterminated
    }
"#;
        assert!(parse_library_folders_vdf(vdf).is_empty());
    }

    #[test]
    fn locate_server_dir_finds_sibling_install() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "dayz-rs-loc-{}-{nanos}",
            std::process::id()
        ));
        let game = root.join("DayZ");
        let srv = root.join("DayZServer");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(&srv).unwrap();
        std::fs::write(srv.join(SERVER_EXE_64), b"stub").unwrap();
        assert_eq!(locate_server_dir(&game), Some(srv));
        std::fs::remove_dir_all(root).unwrap();
    }
}
