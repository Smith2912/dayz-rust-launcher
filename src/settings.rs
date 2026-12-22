//! Settings — port of Launcher.Properties.Settings + Launcher/Config.json handling.
//! Original keeps user settings in %LOCALAPPDATA%\<launcher>\user.config (.NET user
//! settings) and hard config in Launcher\Config.json. We read Config.json when present
//! and otherwise use the shipped defaults.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub game_executable_name_64: String,
    pub battl_eye_executable_name: String,
    pub show_be_eula: bool,
    pub last_parameters: String,
    pub server_ip: String,
    pub server_port: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            game_executable_name_64: "DayZ_x64.exe".into(),
            battl_eye_executable_name: "DayZ_BE.exe".into(),
            show_be_eula: true,
            last_parameters: String::new(),
            server_ip: String::new(),
            server_port: "2302".into(),
        }
    }
}

impl Settings {
    /// Config.json lives next to DayZLauncher.exe (in Launcher\).
    pub fn load(game_dir: &Path) -> Self {
        let candidate = game_dir.join("Launcher").join("Config.json");
        Self::load_from(&candidate)
    }

    pub fn load_from(path: &Path) -> Self {
        let mut s = Self::default();
        if let Ok(text) = std::fs::read_to_string(path) {
            // Config.json is .NET-style; tolerate comments/trailing commas loosely by
            // stripping // line comments, then parse.
            let cleaned: String = text
                .lines()
                .filter(|l| !l.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&cleaned) {
                if let Some(obj) = v.as_object() {
                    for (k, val) in obj {
                        let kl = k.to_ascii_lowercase();
                        let sval = val.as_str().map(|s| s.to_string());
                        match kl.as_str() {
                            "gameexecutablename64" => s.game_executable_name_64 = sval.unwrap_or_else(|| val.to_string()),
                            "battl-eye executablename" | "battl_eye_executable_name" | "battleyexecutable" => {}
                            _ => {
                                if kl.contains("be") && kl.contains("eula") {
                                    s.show_be_eula = val.as_bool().unwrap_or(true);
                                }
                            }
                        }
                    }
                }
            }
        }
        s
    }

    pub fn appdata_dir() -> PathBuf {
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        local.join("DayZ Launcher")
    }
}
