//! Isolated local DayZServer_x64.exe sandbox & offline practice mode.
//! Writes generated config, mod parameter files, and logs strictly under
//! `%LOCALAPPDATA%\dayz-launcher-rs\local-server-v1\`.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::Duration;

const INFO_REQUEST: &[u8] = b"\xff\xff\xff\xffTSource Engine Query\0";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimePreset {
    #[default]
    Daytime = 0,
    Dawn = 1,
    Night = 2,
    SystemTime = 3,
}

impl TimePreset {
    pub fn from_index(i: usize) -> Self {
        match i {
            1 => Self::Dawn,
            2 => Self::Night,
            3 => Self::SystemTime,
            _ => Self::Daytime,
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn as_cfg_value(self) -> &'static str {
        match self {
            Self::Daytime => "2026/06/15/10/00",
            Self::Dawn => "2026/06/15/06/00",
            Self::Night => "2026/06/15/23/00",
            Self::SystemTime => "SystemTime",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalServerConfig {
    pub hostname: String,
    pub mission: String,
    pub port: u16,
    pub max_players: u8,
    pub first_person_only: bool,
    pub time_preset: TimePreset,
    pub time_accel: u8,
    pub use_active_mods: bool,
    pub disable_battleye: bool,
    pub auto_join: bool,
    pub custom_server_dir: Option<PathBuf>,
}

impl Default for LocalServerConfig {
    fn default() -> Self {
        Self {
            hostname: "DayZ Local Practice".to_owned(),
            mission: "dayzOffline.chernarusplus".to_owned(),
            port: 2302,
            max_players: 2,
            first_person_only: false,
            time_preset: TimePreset::Daytime,
            time_accel: 4,
            use_active_mods: true,
            disable_battleye: true,
            auto_join: true,
            custom_server_dir: None,
        }
    }
}

impl LocalServerConfig {
    pub fn clamped(mut self) -> Self {
        self.hostname = sanitize_hostname(&self.hostname);
        if self.hostname.is_empty() {
            self.hostname = "DayZ Local Practice".to_owned();
        }
        self.port = self.port.clamp(1024, 65530);
        self.max_players = self.max_players.clamp(1, 10);
        self.time_accel = self.time_accel.clamp(1, 24);
        self
    }

    pub fn query_port(&self) -> u16 {
        if self.port == 2302 {
            27016
        } else {
            self.port.saturating_add(1)
        }
    }

    pub fn load(sandbox: &Path) -> Self {
        let p = sandbox.join("local-server.json");
        fs::read(p)
            .ok()
            .and_then(|b| serde_json::from_slice::<Self>(&b).ok())
            .map(Self::clamped)
            .unwrap_or_default()
    }

    pub fn save(&self, sandbox: &Path) -> Result<()> {
        let clean = self.clone().clamped();
        let bytes = serde_json::to_vec_pretty(&clean)?;
        atomic_write(&sandbox.join("local-server.json"), &bytes)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissionOption {
    pub folder: String,
    pub label: String,
}

#[derive(Clone, Debug)]
pub struct PreparedServerLaunch {
    pub exe: PathBuf,
    pub args: Vec<String>,
    #[allow(dead_code)]
    pub cfg_path: PathBuf,
    #[allow(dead_code)]
    pub profiles_dir: PathBuf,
    #[allow(dead_code)]
    pub mod_par_path: Option<PathBuf>,
}

pub fn sandbox_root() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("dayz-launcher-rs")
            .join("local-server-v1"),
    )
}

fn sanitize_hostname(raw: &str) -> String {
    raw.chars()
        .filter(|&c| c != '"' && !c.is_control())
        .take(64)
        .collect::<String>()
        .trim()
        .to_owned()
}

pub fn validate_mission_name(mission: &str) -> Result<()> {
    if mission.trim().is_empty()
        || mission.contains(['"', '\\', '/', ':', ';'])
        || mission.contains("..")
        || mission.chars().any(char::is_control)
    {
        bail!("Invalid mission folder name: {mission}");
    }
    Ok(())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("Missing parent directory")?;
    fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("Invalid target filename")?;
    let tmp = parent.join(format!(".{name}.{}.tmp", std::process::id()));
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path).with_context(|| {
        let _ = fs::remove_file(&tmp);
        format!("Failed replacing {}", path.display())
    })
}

fn mission_label(folder: &str) -> (u8, String) {
    match folder.to_ascii_lowercase().as_str() {
        "dayzoffline.chernarusplus" => (0, "Chernarusplus (Official)".to_owned()),
        "dayzoffline.enoch" => (1, "Livonia (Official)".to_owned()),
        "dayzoffline.sakhal" => (2, "Sakhal (Official)".to_owned()),
        "dayzoffline.nasdara" => (3, "Badlands / Nasdara (Official)".to_owned()),
        _ => (10, folder.to_owned()),
    }
}

pub fn discover_missions(server_dir: &Path) -> Vec<MissionOption> {
    let mp = server_dir.join("mpmissions");
    let Ok(entries) = fs::read_dir(mp) else {
        return Vec::new();
    };
    let mut ranked: Vec<(u8, String, MissionOption)> = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let folder = entry.file_name().to_string_lossy().into_owned();
        if validate_mission_name(&folder).is_err() {
            continue;
        }
        let (rank, label) = mission_label(&folder);
        ranked.push((
            rank,
            folder.to_ascii_lowercase(),
            MissionOption { folder, label },
        ));
    }
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    ranked.into_iter().map(|(_, _, opt)| opt).collect()
}

pub fn render_server_cfg(cfg: &LocalServerConfig) -> Result<String> {
    let c = cfg.clone().clamped();
    validate_mission_name(&c.mission)?;
    let query_port = c.query_port();
    let be_line = if c.disable_battleye {
        "BattlEye = 0;\r\n"
    } else {
        "BattlEye = 1;\r\n"
    };
    let third_person = if c.first_person_only { 1 } else { 0 };
    Ok(format!(
        "hostname = \"{}\";\r\n\
         password = \"\";\r\n\
         passwordAdmin = \"\";\r\n\
         description = \"Isolated local practice server managed by DayZ Rust Launcher\";\r\n\
         enableWhitelist = 0;\r\n\
         maxPlayers = {};\r\n\
         verifySignatures = 0;\r\n\
         forceSameBuild = 0;\r\n\
         {}\
         disableVoN = 0;\r\n\
         vonCodecQuality = 20;\r\n\
         disable3rdPerson = {third_person};\r\n\
         disableCrosshair = 0;\r\n\
         disablePersonalLight = 0;\r\n\
         lightingConfig = 0;\r\n\
         steamQueryPort = {query_port};\r\n\
         serverTime = \"{}\";\r\n\
         serverTimeAcceleration = {};\r\n\
         serverNightTimeAcceleration = 1;\r\n\
         serverTimePersistent = 0;\r\n\
         guaranteedUpdates = 1;\r\n\
         loginQueueConcurrentPlayers = 5;\r\n\
         loginQueueMaxPlayers = 10;\r\n\
         instanceId = 1;\r\n\
         storageAutoFix = 1;\r\n\
         class Missions\r\n\
         {{\r\n\
             class DayZ\r\n\
             {{\r\n\
                 template = \"{}\";\r\n\
             }};\r\n\
         }};\r\n",
        c.hostname,
        c.max_players,
        be_line,
        c.time_preset.as_cfg_value(),
        c.time_accel,
        c.mission
    ))
}

pub fn resolve_mod_paths(game_dir: &Path, enabled_paths: &[String]) -> Vec<PathBuf> {
    enabled_paths
        .iter()
        .filter(|p| !p.starts_with("steam:"))
        .filter_map(|p| {
            let trimmed = p.trim();
            if trimmed.is_empty() || trimmed.contains([';', '"']) {
                return None;
            }
            let path = Path::new(trimmed);
            let full = if path.is_absolute() {
                path.to_path_buf()
            } else {
                game_dir.join(path)
            };
            full.is_dir().then_some(full)
        })
        .collect()
}

pub fn prepare_launch(
    server_dir: &Path,
    sandbox: &Path,
    cfg: &LocalServerConfig,
    abs_mods: &[PathBuf],
) -> Result<PreparedServerLaunch> {
    let c = cfg.clone().clamped();
    let exe = server_dir.join(crate::locator::SERVER_EXE_64);
    if !exe.is_file() {
        bail!("{} not found in {}", crate::locator::SERVER_EXE_64, server_dir.display());
    }
    validate_mission_name(&c.mission)?;
    let mission_dir = server_dir.join("mpmissions").join(&c.mission);
    if !mission_dir.is_dir() {
        bail!("Mission folder not found: {}", mission_dir.display());
    }

    let profiles_dir = sandbox.join("profiles");
    fs::create_dir_all(&profiles_dir)?;
    let cfg_path = sandbox.join("serverDZ.cfg");
    let cfg_text = render_server_cfg(&c)?;
    atomic_write(&cfg_path, cfg_text.as_bytes())?;

    let cpu = crate::profiles::recommended_cpu_count();
    let mut args = vec![
        format!("-config={}", cfg_path.display()),
        format!("-port={}", c.port),
        format!("-profiles={}", profiles_dir.display()),
        "-dologs".to_owned(),
        "-adminlog".to_owned(),
        "-netlog".to_owned(),
        "-freezecheck".to_owned(),
        format!("-cpuCount={cpu}"),
    ];

    let mod_par_path = if c.use_active_mods && !abs_mods.is_empty() {
        let joined = abs_mods
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(";");
        let par_line = if joined.contains(' ') {
            format!("-mod=\"{joined}\"\r\n")
        } else {
            format!("-mod={joined}\r\n")
        };
        let par_path = sandbox.join("server-mods.par");
        atomic_write(&par_path, par_line.as_bytes())?;
        args.push(format!("-par={}", par_path.display()));
        Some(par_path)
    } else {
        None
    };

    Ok(PreparedServerLaunch {
        exe,
        args,
        cfg_path,
        profiles_dir,
        mod_par_path,
    })
}

pub fn probe_loopback_a2s(query_port: u16) -> bool {
    let Ok(sock) = UdpSocket::bind("127.0.0.1:0") else {
        return false;
    };
    let _ = sock.set_read_timeout(Some(Duration::from_millis(250)));
    if sock
        .connect(SocketAddrV4::new(Ipv4Addr::LOCALHOST, query_port))
        .is_err()
    {
        return false;
    }
    let mut buf = [0u8; 1400];
    if sock.send(INFO_REQUEST).is_err() {
        return false;
    }
    let Ok(n) = sock.recv(&mut buf) else {
        return false;
    };
    if n == 9 && buf.starts_with(b"\xff\xff\xff\xffA") {
        let mut req = Vec::with_capacity(INFO_REQUEST.len() + 4);
        req.extend_from_slice(INFO_REQUEST);
        req.extend_from_slice(&buf[5..9]);
        if sock.send(&req).is_err() {
            return false;
        }
        let Ok(n2) = sock.recv(&mut buf) else {
            return false;
        };
        return n2 >= 6 && buf.starts_with(b"\xff\xff\xff\xffI");
    }
    n >= 6 && buf.starts_with(b"\xff\xff\xff\xffI")
}

/// Clears generated world/profile data while preserving `local-server.json`.
pub fn reset_sandbox(sandbox: &Path) -> Result<()> {
    let profiles = sandbox.join("profiles");
    if profiles.is_dir() {
        fs::remove_dir_all(&profiles)?;
    }
    for name in ["serverDZ.cfg", "server-mods.par"] {
        let p = sandbox.join(name);
        if p.is_file() {
            fs::remove_file(&p)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "dayz-rs-local-srv-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn discovers_and_orders_official_and_custom_missions() {
        let dir = temp_dir("missions");
        let mp = dir.join("mpmissions");
        for m in [
            "zebra.custom",
            "dayzOffline.nasdara",
            "dayzOffline.sakhal",
            "alpha.custom",
            "dayzOffline.enoch",
            "dayzOffline.chernarusplus",
        ] {
            fs::create_dir_all(mp.join(m)).unwrap();
        }
        fs::write(mp.join("notes.txt"), "ignore").unwrap();

        let got: Vec<String> = discover_missions(&dir)
            .into_iter()
            .map(|m| m.folder)
            .collect();
        assert_eq!(
            got,
            vec![
                "dayzOffline.chernarusplus",
                "dayzOffline.enoch",
                "dayzOffline.sakhal",
                "dayzOffline.nasdara",
                "alpha.custom",
                "zebra.custom",
            ]
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn renders_valid_server_cfg_and_sanitizes_inputs() {
        let cfg = LocalServerConfig {
            hostname: "My \"Test\"\nServer".into(),
            mission: "dayzOffline.sakhal".into(),
            port: 2402,
            max_players: 99,
            first_person_only: true,
            time_preset: TimePreset::Dawn,
            time_accel: 6,
            disable_battleye: true,
            ..Default::default()
        };
        let rendered = render_server_cfg(&cfg).unwrap();
        assert!(rendered.contains("hostname = \"My TestServer\";"));
        assert!(rendered.contains("maxPlayers = 10;"));
        assert!(rendered.contains("BattlEye = 0;"));
        assert!(rendered.contains("verifySignatures = 0;"));
        assert!(rendered.contains("disable3rdPerson = 1;"));
        assert!(rendered.contains("steamQueryPort = 2403;"));
        assert!(rendered.contains("serverTime = \"2026/06/15/06/00\";"));
        assert!(rendered.contains("template = \"dayzOffline.sakhal\";"));

        let bad = LocalServerConfig {
            mission: "../evil".into(),
            ..Default::default()
        };
        assert!(render_server_cfg(&bad).is_err());
    }

    #[test]
    fn prepare_launch_writes_isolated_sandbox_and_mod_par() {
        let root = temp_dir("launch");
        let srv = root.join("DayZServer");
        let sandbox = root.join("sandbox");
        let mod_dir = root.join("Mods With Space").join("@CF");
        fs::create_dir_all(srv.join("mpmissions").join("dayzOffline.chernarusplus")).unwrap();
        fs::write(srv.join(crate::locator::SERVER_EXE_64), b"stub").unwrap();
        fs::create_dir_all(&mod_dir).unwrap();

        let cfg = LocalServerConfig::default();
        let prep = prepare_launch(&srv, &sandbox, &cfg, std::slice::from_ref(&mod_dir)).unwrap();
        assert_eq!(prep.exe, srv.join(crate::locator::SERVER_EXE_64));
        assert!(prep.cfg_path.is_file());
        assert!(prep.profiles_dir.is_dir());
        let par = prep.mod_par_path.unwrap();
        let par_text = fs::read_to_string(&par).unwrap();
        assert!(par_text.starts_with("-mod=\""));
        assert!(par_text.contains("@CF"));
        assert!(prep.args.iter().any(|a| a.starts_with("-par=")));
        assert!(prep.args.iter().any(|a| a == "-port=2302"));
        assert!(prep.args.iter().any(|a| a.starts_with("-profiles=")));

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn config_round_trip_and_reset_sandbox_keeps_settings() {
        let sandbox = temp_dir("reset");
        let cfg = LocalServerConfig {
            hostname: "Saved Practice".into(),
            mission: "dayzOffline.enoch".into(),
            port: 2502,
            ..Default::default()
        };
        cfg.save(&sandbox).unwrap();
        fs::create_dir_all(sandbox.join("profiles")).unwrap();
        fs::write(sandbox.join("profiles").join("test.rpt"), "log").unwrap();
        fs::write(sandbox.join("serverDZ.cfg"), "cfg").unwrap();
        fs::write(sandbox.join("server-mods.par"), "par").unwrap();

        reset_sandbox(&sandbox).unwrap();
        assert!(!sandbox.join("profiles").exists());
        assert!(!sandbox.join("serverDZ.cfg").exists());
        assert!(!sandbox.join("server-mods.par").exists());

        let loaded = LocalServerConfig::load(&sandbox);
        assert_eq!(loaded.hostname, "Saved Practice");
        assert_eq!(loaded.mission, "dayzOffline.enoch");
        assert_eq!(loaded.port, 2502);

        fs::remove_dir_all(sandbox).unwrap();
    }
}
