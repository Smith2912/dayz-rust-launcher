//! Read-only status for the footer. Runs completely off the UI thread and
//! refreshes at most once every 15 seconds.
use std::{
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct SteamStatus {
    checked: Option<Instant>,
    inflight: Arc<AtomicBool>,
    message: Arc<Mutex<Option<&'static str>>>,
}
impl SteamStatus {
    pub fn message(&mut self) -> Option<&'static str> {
        if self
            .checked
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(15))
            && !self.inflight.swap(true, Relaxed)
        {
            self.checked = Some(Instant::now());
            let inflight = self.inflight.clone();
            let message = self.message.clone();
            std::thread::Builder::new()
                .name("steam-status".into())
                .spawn(move || {
                    crate::winproc::set_below_normal_priority();
                    let next = read_status();
                    if let Ok(mut guard) = message.lock() {
                        *guard = next;
                    }
                    inflight.store(false, Relaxed);
                })
                .ok();
        }
        self.message.lock().ok().and_then(|g| *g)
    }
}

fn logged_in(log: &str) -> Option<bool> {
    log.lines().rev().find_map(|s| {
        if s.contains("[Logged Off,") || s.contains("[Logging On,") {
            Some(false)
        } else if s.contains("[Logged On,") {
            Some(true)
        } else {
            None
        }
    })
}

fn read_status() -> Option<&'static str> {
    let user = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let steam = user.open_subkey(r"Software\Valve\Steam").ok()?;
    let active = steam.open_subkey("ActiveProcess").ok()?;
    if active.get_value::<u32, _>("ActiveUser").ok()? == 0 {
        return None;
    }
    let path = PathBuf::from(steam.get_value::<String, _>("SteamPath").ok()?);
    let mut file = std::fs::File::open(path.join("logs/connection_log.txt")).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(65536);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut tail = vec![];
    file.take(65536).read_to_end(&mut tail).ok()?;
    if !logged_in(&String::from_utf8_lossy(&tail))? {
        return None;
    }
    let workshop =
        std::fs::read_to_string(path.join("steamapps/workshop/appworkshop_221100.acf")).ok()?;
    for key in ["NeedsUpdate", "NeedsDownload"] {
        let mut entries = workshop
            .lines()
            .filter_map(|s| s.trim_start().strip_prefix(&format!("\"{key}\"")));
        if entries.next()?.trim() != "\"0\"" {
            return Some("Mod updates pending - Steam is online");
        }
    }
    let cache = super::widgets::json("Steam.json");
    let mods = cache["Extensions"].as_array()?;
    if mods.is_empty()
        || mods
            .iter()
            .any(|m| m["IsInstalled"] != true || m["IsUpdateAvailable"] != false)
    {
        return None;
    }
    Some("Mods are up-to-date - Steam is online")
}
pub fn game_version(path: &std::path::Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        core::{w, PCWSTR},
        Win32::Storage::FileSystem::{
            GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO,
        },
    };
    let path: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    // Windows returns a pointer into the version buffer. Read the fixed-size
    // header before releasing the backing storage.
    unsafe {
        let name = PCWSTR(path.as_ptr());
        let len = GetFileVersionInfoSizeW(name, None);
        if len == 0 {
            return None;
        }
        let mut data = vec![0u8; len as usize];
        GetFileVersionInfoW(name, 0, len, data.as_mut_ptr().cast()).ok()?;
        let mut value = std::ptr::null_mut();
        let mut bytes = 0;
        if !VerQueryValueW(data.as_ptr().cast(), w!("\\"), &mut value, &mut bytes).as_bool()
            || value.is_null()
            || (bytes as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let info = value.cast::<VS_FIXEDFILEINFO>().read_unaligned();
        let (a, b) = (info.dwFileVersionMS, info.dwFileVersionLS);
        Some(format!(
            "{}.{}.{}.{}",
            a >> 16,
            a & 65535,
            b >> 16,
            b & 65535
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn last_transition_wins() {
        assert_eq!(
            logged_in("[Logged On, 4]\n[Logged Off, 0]\nOther"),
            Some(false)
        );
        assert_eq!(logged_in("[Logged Off, 0]\n[Logged On, 4]"), Some(true));
        assert_eq!(logged_in(""), None);
    }
}
