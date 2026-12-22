//! Presentation state and read-only projections of installed launcher caches.
use super::{servers_page::load_list, *};
#[derive(Default)]
pub(super) struct Browser {
    pub loaded: bool,
    pub focus_filter: bool,
    pub focus_ip: bool,
    pub filter: bool,
    pub sort: bool,
    pub criteria: [String; 4],
    pub flags: [bool; 3],
    pub choices: [usize; 4],
    pub order: usize,
    pub reverse: bool,
    pub mods: bool,
    pub more: bool,
    pub invalid_address: bool,
    pub add_fav: bool,
    pub favorites: Vec<ServerRow>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ServerList {
    Favorites,
    Recent,
    Friends,
    Official,
    Community,
    Lan,
}
impl ServerList {
    pub const ALL: [(Self, &'static str, f32); 6] = [
        (Self::Favorites, "FAVORITES", 129.),
        (Self::Recent, "RECENT", 119.),
        (Self::Friends, "FRIENDS", 119.),
        (Self::Official, "OFFICIAL", 119.),
        (Self::Community, "COMMUNITY", 138.),
        (Self::Lan, "LAN", 119.),
    ];
    pub fn refresh(self, app: &mut LauncherApp) {
        let start = std::time::Instant::now();
        app.park_servers();
        app.tab = self;
        app.selected = None;
        app.browser.filter = false;
        app.browser.sort = false;
        app.browser.mods = false;
        if !app.browser.loaded {
            app.browser.favorites = favorites();
            app.browser.loaded = true;
        }
        let fav = &app.browser.favorites;
        app.servers = match self {
            Self::Official | Self::Community => {
                std::mem::take(&mut app.steam.catalogs.entry(self).or_default().parked)
            }
            Self::Favorites => fav.clone(),
            Self::Friends => load_list("Servers.Friends.json"),
            Self::Recent => {
                let mut rows = app.session.recent.clone();
                for row in recent(fav) {
                    if !rows.iter().any(|s| s.ip == row.ip && s.port == row.port) {
                        rows.push(row);
                    }
                }
                rows
            }
            Self::Lan => saved_lan(fav, |ip| std::net::UdpSocket::bind((ip, 0)).is_ok()),
        };
        for s in &mut app.servers {
            s.fav = fav.iter().any(|f| f.ip == s.ip && f.port == s.port);
        }
        app.start_list();
        if self.public() {
            tracing::info!(
                "{self:?} tab opened with {} rows in {:?}",
                app.servers.len(),
                start.elapsed()
            );
        }
    }
}
/// A local server can appear once per network adapter in Favorites. A local
/// bind checks address ownership without sending a packet. Never collapse
/// identically named remote machines or separate ports on the same host.
fn saved_lan(
    favorites: &[ServerRow],
    local: impl Fn(std::net::Ipv4Addr) -> bool,
) -> Vec<ServerRow> {
    let mut aliases = std::collections::HashSet::new();
    favorites
        .iter()
        .filter(|s| {
            let Ok(ip) = s.ip.parse::<std::net::Ipv4Addr>() else {
                return false;
            };
            if !ip.is_private() {
                return false;
            }
            let query_port = s
                .query
                .rsplit_once(':')
                .and_then(|(_, p)| p.parse::<u16>().ok());
            !local(ip)
                || query_port.is_none()
                || s.name.as_deref().is_none_or(str::is_empty)
                || aliases.insert((s.port, query_port, s.name.clone()))
        })
        .cloned()
        .collect()
}
impl ServerList {
    pub fn public(self) -> bool {
        matches!(self, Self::Official | Self::Community)
    }
    fn snapshot(self) -> Option<std::path::PathBuf> {
        session::path(match self {
            Self::Official => "official-verified.json",
            Self::Community => "community-named.json",
            _ => return None,
        })
    }
    // The stock files contain addresses only. Only keep rows learned from
    // Steam. Official rows reach this cache after signature verification.
    pub fn save_servers(self, rows: &[ServerRow]) {
        if rows.is_empty() {
            return;
        }
        let Some(path) = self.snapshot() else { return };
        if let Err(e) = session::store(&path, &rows) {
            tracing::warn!("Could not save server cache: {e}");
        }
    }
    pub fn cached_servers(self) -> Vec<ServerRow> {
        self.snapshot()
            .and_then(|file| {
                let meta = file.metadata().ok()?;
                if meta.len() > 32 * 1024 * 1024
                    || meta.modified().ok()?.elapsed().ok()?.as_secs() > 7 * 86400
                {
                    return None;
                }
                let mut rows: Vec<ServerRow> =
                    serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
                rows.retain(|r| r.display_name().is_some());
                Some(rows)
            })
            .unwrap_or_default()
    }
}
fn attr<'a>(line: &'a str, k: &str) -> &'a str {
    line.split_once(&format!(" {k}=\""))
        .and_then(|(_, v)| v.split_once('"'))
        .map(|(s, _)| s)
        .unwrap_or("")
}
fn favorites() -> Vec<ServerRow> {
    let xml = std::fs::read_to_string(Settings::appdata_dir().join("FavouriteServers.xml"))
        .unwrap_or_default();
    xml.lines()
        .filter_map(|l| {
            let (ip, port) = attr(l, "ConnectionEndPoint").rsplit_once(':')?;
            let tags = attr(l, "Tags");
            let map = attr(l, "Map");
            Some(ServerRow {
                ip: ip.into(),
                port: port.parse().ok()?,
                name: Some(attr(l, "Name").replace("&amp;", "&")),
                map: match map {
                    "chernarusplus" => "Chernarusplus",
                    "enoch" => "Livonia",
                    "sakhal" => "Sakhal",
                    "nasdara" => "Nasdara",
                    other => other,
                }
                .into(),
                max_players: attr(l, "MaxPlayers").parse().ok(),
                fav: true,
                locked: attr(l, "RequirePassword") == "true",
                tags: tags.into(),
                query: attr(l, "QueryEndPoint").into(),
                version: attr(l, "RequiredVersion").into(),
                ..Default::default()
            })
        })
        .collect()
}
/// Only parse connection endpoints from actual launcher execution records.
/// Never retain or log the rest of the arguments (which can include passwords).
fn launched_endpoint(line: &str) -> Option<(String, u32)> {
    let args = line
        .split_once("GameExecutor:")?
        .1
        .trim_start()
        .strip_prefix("parameters:")?;
    let value = |key: &str| {
        args.split_whitespace().find_map(|s| {
            s.trim_matches('"')
                .strip_prefix(key)
                .map(|v| v.trim_matches('"'))
        })
    };
    let endpoint = value("-connect=")?;
    // Launcher also records IP:gamePort:queryPort. Joining uses gamePort.
    let mut fields = endpoint.split(':');
    let host = fields.next()?;
    let port = fields.next().or_else(|| value("-port="))?;
    if let Some(query) = fields.next() {
        query.parse::<std::num::NonZeroU16>().ok()?;
    }
    if fields.next().is_some() {
        return None;
    }
    let host = host.parse::<std::net::Ipv4Addr>().ok()?;
    let port = port.parse::<std::num::NonZeroU16>().ok()?;
    Some((host.to_string(), port.get() as u32))
}
fn recent(favorites: &[ServerRow]) -> Vec<ServerRow> {
    use std::io::{BufRead, BufReader, Read};
    let steam = steam_history(favorites);
    let path = Settings::appdata_dir().join("Logs/Launcher.log");
    let Ok(file) = std::fs::File::open(path) else {
        return steam;
    };
    let mut endpoints = Vec::new();
    for line in BufReader::new(file.take(12 * 1024 * 1024))
        .lines()
        .map_while(Result::ok)
    {
        if let Some(endpoint) = launched_endpoint(&line) {
            endpoints.push(endpoint);
        }
    }
    let mut seen = std::collections::HashSet::new();
    endpoints
        .into_iter()
        .rev()
        .chain(steam.into_iter().map(|s| (s.ip, s.port)))
        .filter(|pair| seen.insert(pair.clone()))
        .map(|(ip, port)| {
            favorites
                .iter()
                .find(|f| f.ip == ip && f.port == port)
                .cloned()
                .unwrap_or_else(|| ServerRow {
                    ip,
                    port,
                    ..Default::default()
                })
        })
        .collect()
}
fn steam_history(favorites: &[ServerRow]) -> Vec<ServerRow> {
    let user = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let Ok(steam) = user.open_subkey(r"Software\Valve\Steam") else {
        return vec![];
    };
    let Ok(path) = steam.get_value::<String, _>("SteamPath") else {
        return vec![];
    };
    let Ok(id) = steam
        .open_subkey("ActiveProcess")
        .and_then(|p| p.get_value::<u32, _>("ActiveUser"))
    else {
        return vec![];
    };
    let path = std::path::Path::new(&path)
        .join("userdata")
        .join(id.to_string())
        .join("7/remote/serverbrowser_hist.vdf");
    let file = std::fs::read_to_string(path).unwrap_or_default();
    let mut list = Vec::new();
    let history = file.split_once("\"history\"").map(|(_, s)| s).unwrap_or("");
    for item in history.split('}') {
        let field = |key: &str| {
            item.lines()
                .find(|l| l.trim_start().starts_with(&format!("\"{key}\"")))
                .and_then(|l| l.split('"').nth(3))
        };
        if field("appid") != Some("221100") {
            continue;
        }
        if let Some(addr) = field("address") {
            if let Some(row) = favorites.iter().find(|s| s.query == addr) {
                list.push(row.clone());
            }
        }
    }
    list
}
impl Browser {
    pub fn visible(&self, rows: &[ServerRow], search: &str) -> Vec<usize> {
        if self.order == 0
            && search.trim().is_empty()
            && self.criteria.iter().all(String::is_empty)
            && self.choices == [0; 4]
            && self.flags == [false; 3]
        {
            return if self.reverse {
                (0..rows.len()).rev().collect()
            } else {
                (0..rows.len()).collect()
            };
        }
        let q = search.trim().to_lowercase();
        let [name, ip, map, ping] = self.criteria.each_ref().map(|v| v.trim().to_lowercase());
        let ping_limit = ping.parse::<u32>().ok();
        let mut indices: Vec<_> = rows
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                let label = if q.is_empty() && name.is_empty() {
                    String::new()
                } else {
                    s.name.as_deref().unwrap_or_default().to_lowercase()
                };
                (q.is_empty() || label.contains(&q) || s.ip.contains(&q))
                    && label.contains(&name)
                    && s.ip.contains(&ip)
                    && (map.is_empty() || s.map.to_lowercase().contains(&map))
                    && ping_limit.map_or(true, |max| s.ping_ms.is_some_and(|v| v <= max))
                    && !(self.flags[0] && s.locked
                        || self.flags[1] && s.max_players.is_some() && s.players == s.max_players
                        || self.flags[2] && s.players == Some(0))
                    && match self.choices[0] {
                        1 => s.players == Some(0),
                        2 => s.players.is_some_and(|p| p > 0),
                        _ => true,
                    }
                    && match self.choices[1] {
                        1 => s.day() == Some(true),
                        2 => s.day() == Some(false),
                        _ => true,
                    }
                    && match self.choices[2] {
                        1 => !s.tags.contains("no3rd"),
                        2 => s.tags.contains("no3rd"),
                        _ => true,
                    }
                    && match self.choices[3] {
                        1 => s.tags.contains("mod"),
                        2 => !s.tags.contains("mod"),
                        _ => true,
                    }
            })
            .map(|(i, _)| i)
            .collect();
        if self.order != 0 {
            indices.sort_by(|&a, &b| {
                let (a, b) = (&rows[a], &rows[b]);
                match self.order {
                    1 => a.ping_ms.cmp(&b.ping_ms),
                    2 => a.name.cmp(&b.name),
                    3 => a.map.cmp(&b.map),
                    4 => a
                        .tags
                        .split(',')
                        .next_back()
                        .cmp(&b.tags.split(',').next_back()),
                    5 => a.players.cmp(&b.players),
                    6 => (a.players.unwrap_or(0) * b.max_players.unwrap_or(1))
                        .cmp(&(b.players.unwrap_or(0) * a.max_players.unwrap_or(1))),
                    _ => a.max_players.cmp(&b.max_players),
                }
            });
        }
        if self.reverse {
            indices.reverse();
        }
        indices
    }
}
impl ServerRow {
    pub fn day(&self) -> Option<bool> {
        let h = self
            .tags
            .rsplit(',')
            .next()?
            .split_once(':')?
            .0
            .parse::<u8>()
            .ok()?;
        Some((6..19).contains(&h))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn name_column_never_uses_an_address() {
        let mut row = ServerRow {
            ip: "203.0.113.25".into(),
            port: 2302,
            ..Default::default()
        };
        assert!(row.display_name().is_none());
        for value in ["", "   ", "203.0.113.25", "203.0.113.25:2302", "[::1]:2302"] {
            row.name = Some(value.into());
            assert!(row.display_name().is_none());
        }
        row.name = Some("  0300 | NORTH AMERICA - MI  ".into());
        assert_eq!(row.display_name(), Some("0300 | NORTH AMERICA - MI"));
        assert!(ServerList::Community.public() && ServerList::Official.public());
        assert_ne!(
            ServerList::Official.snapshot(),
            ServerList::Community.snapshot()
        );
    }
    #[test]
    fn only_collapse_local_adapter_aliases_in_lan() {
        let row = |ip: &str, port| ServerRow {
            ip: ip.into(),
            query: format!("{ip}:27016"),
            name: Some("Test".into()),
            port,
            ..Default::default()
        };
        let rows = [
            row("192.168.0.1", 2302),
            row("192.168.1.1", 2302),
            row("192.168.1.2", 2302),
            row("192.168.1.1", 2402),
            row("203.0.113.1", 2302),
        ];
        let lan = saved_lan(&rows, |ip| ip.octets()[3] == 1);
        assert_eq!(lan.len(), 3);
        assert_eq!(lan[1].ip, "192.168.1.2");
        assert_eq!(lan[2].port, 2402);
    }
    #[test]
    fn history_uses_only_valid_game_arguments() {
        assert_eq!(
            launched_endpoint(
                "GameExecutor: parameters: -connect=192.0.2.1 -port=2302 -name=Example"
            ),
            Some(("192.0.2.1".into(), 2302))
        );
        assert_eq!(
            launched_endpoint("GameExecutor: parameters: -connect=192.0.2.1:2302"),
            Some(("192.0.2.1".into(), 2302))
        );
        assert_eq!(
            launched_endpoint("GameExecutor: parameters: -connect=192.0.2.1:2302:27016"),
            Some(("192.0.2.1".into(), 2302))
        );
        assert!(launched_endpoint("GameExecutor: parameters: -connect=192.0.2.1:0").is_none());
        assert!(launched_endpoint("Log: parameters: -connect=192.0.2.1:2302").is_none());
    }
    #[test]
    fn filters_sort_and_keep_row_identity() {
        let mut browser = Browser::default();
        let rows = [
            ServerRow {
                name: Some("Town".into()),
                ping_ms: Some(51),
                ..Default::default()
            },
            ServerRow {
                name: Some("Other".into()),
                ping_ms: Some(12),
                ..Default::default()
            },
        ];
        browser.order = 1;
        assert_eq!(browser.visible(&rows, ""), vec![1, 0]);
        browser.criteria[3] = "20".into();
        assert_eq!(browser.visible(&rows, "OTHER"), vec![1]);
    }
}
