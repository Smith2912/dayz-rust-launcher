//! Launch & CPU performance profiles (`launch-profiles-v1.json`).
//! Never saves passwords (field index 12 or `-password=` tokens in raw args).
use serde::{Deserialize, Serialize};

const FILE_NAME: &str = "launch-profiles-v1.json";
const MAX_NAME_CHARS: usize = 48;
const MAX_PROFILES: usize = 32;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchProfile {
    pub name: String,
    pub parameters: Vec<(usize, String)>,
    pub raw_args: String,
    pub command_enabled: bool,
    pub use_be: bool,
    pub preset_name: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileStore {
    pub active: Option<String>,
    pub profiles: Vec<LaunchProfile>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickTweak {
    HighFps,
    FastBorderless,
    CreatorDebug,
    ClearTweaks,
}

pub fn recommended_cpu_count() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, 16)
}

/// Exact `pages::FIELDS` indices:
/// 1 = window, 5 = filePatching, 6 = doLogs, 7 = world, 14 = noPause,
/// 15 = cpuCount, 16 = noSplash, 17 = skipIntro, 18 = noborder, 19 = malloc.
pub fn quick_tweak_entries(tweak: QuickTweak, cpu_count: usize) -> Vec<(usize, String)> {
    match tweak {
        QuickTweak::HighFps => vec![
            (7, "empty".into()),
            (14, String::new()),
            (15, cpu_count.clamp(1, 32).to_string()),
            (16, String::new()),
            (17, String::new()),
        ],
        QuickTweak::FastBorderless => vec![
            (1, String::new()),
            (7, "empty".into()),
            (14, String::new()),
            (16, String::new()),
            (17, String::new()),
            (18, String::new()),
        ],
        QuickTweak::CreatorDebug => vec![
            (1, String::new()),
            (5, String::new()),
            (6, String::new()),
            (14, String::new()),
            (16, String::new()),
        ],
        QuickTweak::ClearTweaks => Vec::new(),
    }
}

fn strip_password_args(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let args = crate::params::split(trimmed);
    let kept: Vec<String> = args
        .into_iter()
        .filter(|a| {
            let key = a.split('=').next().unwrap_or(a);
            !key.eq_ignore_ascii_case("-password")
        })
        .collect();
    if kept.is_empty() {
        String::new()
    } else {
        crate::params::join(&kept)
    }
}

pub fn sanitize_profile(mut p: LaunchProfile) -> Option<LaunchProfile> {
    let name: String = p
        .name
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_NAME_CHARS)
        .collect();
    if name.is_empty() {
        return None;
    }
    p.name = name;
    p.parameters
        .retain(|(idx, _)| *idx < 20 && !matches!(*idx, 3 | 12));
    p.raw_args = strip_password_args(&p.raw_args);
    p.preset_name = p
        .preset_name
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    Some(p)
}

impl ProfileStore {
    pub fn load() -> Self {
        let Some(path) = crate::gui::session::path(FILE_NAME) else {
            return Self::default();
        };
        let mut store: Self = std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        store.profiles = store
            .profiles
            .into_iter()
            .filter_map(sanitize_profile)
            .take(MAX_PROFILES)
            .collect();
        if let Some(active) = &store.active {
            if !store
                .profiles
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(active))
            {
                store.active = None;
            }
        }
        store
    }

    pub fn save(&self) {
        let Some(path) = crate::gui::session::path(FILE_NAME) else {
            return;
        };
        if let Err(e) = crate::gui::session::store(&path, self) {
            tracing::warn!("Could not save launch profiles: {e}");
        }
    }

    pub fn get(&self, name: &str) -> Option<&LaunchProfile> {
        self.profiles
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
    }

    pub fn upsert(&mut self, profile: LaunchProfile) -> Result<(), &'static str> {
        let clean = sanitize_profile(profile).ok_or("Enter a valid profile name.")?;
        if let Some(existing) = self
            .profiles
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(&clean.name))
        {
            *existing = clean.clone();
        } else {
            if self.profiles.len() >= MAX_PROFILES {
                return Err("Maximum of 32 saved launch profiles reached.");
            }
            self.profiles.push(clean.clone());
        }
        self.active = Some(clean.name);
        Ok(())
    }

    pub fn delete(&mut self, name: &str) -> bool {
        let before = self.profiles.len();
        self.profiles.retain(|p| !p.name.eq_ignore_ascii_case(name));
        let removed = self.profiles.len() != before;
        if removed
            && self
                .active
                .as_deref()
                .is_some_and(|a| a.eq_ignore_ascii_case(name))
        {
            self.active = None;
        }
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_passwords_and_control_chars() {
        let p = LaunchProfile {
            name: "  Raid\r\nNight  ".into(),
            parameters: vec![
                (3, "raw".into()),
                (7, "empty".into()),
                (12, "supersecret".into()),
                (15, "8".into()),
                (99, "bad".into()),
            ],
            raw_args: r#"-window "-password=top secret" -malloc=system -PASSWORD=abc"#.into(),
            command_enabled: true,
            use_be: true,
            preset_name: Some("  Squad  ".into()),
        };
        let clean = sanitize_profile(p).unwrap();
        assert_eq!(clean.name, "RaidNight");
        assert_eq!(clean.parameters, vec![(7, "empty".into()), (15, "8".into())]);
        assert!(!clean.raw_args.to_ascii_lowercase().contains("password"));
        assert!(clean.raw_args.contains("-window"));
        assert!(clean.raw_args.contains("-malloc=system"));
        assert_eq!(clean.preset_name.as_deref(), Some("Squad"));
    }

    #[test]
    fn quick_tweaks_emit_expected_indices() {
        assert_eq!(
            quick_tweak_entries(QuickTweak::HighFps, 8),
            vec![
                (7, "empty".into()),
                (14, String::new()),
                (15, "8".into()),
                (16, String::new()),
                (17, String::new()),
            ]
        );
        assert!(quick_tweak_entries(QuickTweak::FastBorderless, 8)
            .iter()
            .any(|(i, _)| *i == 18));
        assert!(quick_tweak_entries(QuickTweak::CreatorDebug, 8)
            .iter()
            .any(|(i, _)| *i == 5));
        assert!(quick_tweak_entries(QuickTweak::ClearTweaks, 8).is_empty());
    }

    #[test]
    fn store_upsert_delete_and_round_trip() {
        let mut store = ProfileStore::default();
        store
            .upsert(LaunchProfile {
                name: "PvP High FPS".into(),
                parameters: vec![(15, "6".into())],
                use_be: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(store.active.as_deref(), Some("PvP High FPS"));
        assert!(store.get("pvp high fps").is_some());

        let json = serde_json::to_vec(&store).unwrap();
        let decoded: ProfileStore = serde_json::from_slice(&json).unwrap();
        assert_eq!(decoded, store);

        assert!(store.delete("pvp high fps"));
        assert!(store.active.is_none());
        assert!(store.profiles.is_empty());
    }
}
