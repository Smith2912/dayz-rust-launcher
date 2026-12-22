//! Launcher-owned state. Never write the game's caches or persist passwords.
use super::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
#[derive(Default, Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub(super) struct Session {
    pub be: Option<bool>,
    pub preset: Option<String>,
    pub enabled_mods: Vec<String>,
    pub local: Vec<String>,
    pub parameters: Vec<(usize, String)>,
    pub favorites: Option<Vec<ServerRow>>,
    pub recent: Vec<ServerRow>,
    pub read_through: Option<i64>,
    pub last_host: String,
    pub last_port: String,
}
pub fn path(name: &str) -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("dayz-launcher-rs")
            .join(name),
    )
}
pub fn store(p: &Path, data: &impl Serialize) -> std::io::Result<()> {
    let dir = p.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let tmp = p.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(data)?)?;
    std::fs::rename(tmp, p)
}
impl Session {
    pub fn load() -> Self {
        path("session.json")
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }
    pub fn remember(&mut self, row: ServerRow) {
        self.recent.retain(|s| s.ip != row.ip || s.port != row.port);
        self.recent.insert(0, row);
        self.recent.truncate(100);
    }
}
impl LauncherApp {
    pub(super) fn save_session(&mut self) {
        if self.offline() || self.safe_mode {
            return;
        }
        let mut session = self.session.clone();
        session.be = Some(self.use_be);
        session.preset = self.active_preset.clone();
        session.enabled_mods = mods_page::current_ids(self);
        session.parameters = self.views.params.snapshot();
        session.favorites = Some(self.browser.favorites.clone());
        if let Some(p) = path("session.json") {
            if let Err(e) = store(&p, &session) {
                self.fail(format!("Could not save launcher state: {e}"));
                return;
            }
        }
        self.session = session;
    }
    pub(super) fn offline(&self) -> bool {
        self.capture_mode
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn session_round_trip_and_replace() {
        let p = std::env::temp_dir().join(format!("dayz-rs-test-{}.json", std::process::id()));
        let mut state = Session::default();
        store(&p, &state).unwrap();
        state.be = Some(false);
        state.remember(ServerRow {
            ip: "127.0.0.1".into(),
            port: 2302,
            ..Default::default()
        });
        state.remember(state.recent[0].clone());
        store(&p, &state).unwrap();
        let saved: Session = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(saved.recent.len(), 1);
        assert_eq!(saved.be, Some(false));
        std::fs::remove_file(p).unwrap();
    }
}
