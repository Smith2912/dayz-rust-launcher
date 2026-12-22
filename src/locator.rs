//! Port of GameLocator: find the DayZ install.
//! Order (from decompiled GameLocator.cs):
//!   1. HKLM\SOFTWARE\bohemia interactive\DayZ  -> "main"
//!   2. HKLM\SOFTWARE\Valve\Steam -> InstallPath -> steamapps\common\DayZ

use std::path::{Path, PathBuf};

pub const GAME_EXE_64: &str = "DayZ_x64.exe";
pub const BATTLEYE_EXE: &str = "DayZ_BE.exe";

#[derive(Debug, thiserror::Error)]
pub enum LocateError {
    #[error("DayZ not found in registry or standard Steam paths")]
    NotFound,
    #[error("game executable missing: {0}")]
    ExeMissing(PathBuf),
}

fn try_bohemia_registry() -> Option<PathBuf> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ};
    {
        let key = winreg::RegKey::predef(HKEY_LOCAL_MACHINE);
        if let Ok(dayz) = key.open_subkey_with_flags("SOFTWARE\\bohemia interactive\\DayZ", KEY_READ) {
            if let Ok(main) = dayz.get_value::<String, _>("main") {
                let p = PathBuf::from(&main);
                if p.join(GAME_EXE_64).exists() {
                    return Some(p);
                }
            }
        }
        // WOW6432Node fallback (32-bit view on 64-bit OS)
        if let Ok(dayz) = key.open_subkey_with_flags("SOFTWARE\\WOW6432Node\\bohemia interactive\\DayZ", KEY_READ) {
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

fn try_steam_registry() -> Option<PathBuf> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ};
    let key = winreg::RegKey::predef(HKEY_LOCAL_MACHINE);
    let steam = key.open_subkey_with_flags("SOFTWARE\\Valve\\Steam", KEY_READ).ok()?;
    let install_path: String = steam.get_value("InstallPath").ok()?;
    let candidate = Path::new(&install_path).join("steamapps").join("common").join("DayZ");
    if candidate.join(GAME_EXE_64).exists() {
        return Some(candidate);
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
    ];
    candidates
        .iter()
        .map(|p| PathBuf::from(p))
        .find(|p| p.join(GAME_EXE_64).exists())
}

pub fn locate_game_dir() -> Result<PathBuf, LocateError> {
    try_bohemia_registry()
        .or_else(try_steam_registry)
        .or_else(try_standard_steam_paths)
        .ok_or(LocateError::NotFound)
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
        Ok(Self { game_dir, game_exe, battl_eye_exe })
    }
}
