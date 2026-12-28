//! Presentation state, pre-indexed server filtering/sorting with dirty-key
//! caching, compact binary catalog storage, and read-only vanilla cache import.
use super::{servers_page::load_list, *};
use crate::bincache;
use memchr::memmem;
use rustc_hash::FxHashSet;

pub const FLAG_VALID_NAME: u8 = 1 << 0;
pub const FLAG_MODDED: u8 = 1 << 1;
pub const FLAG_BATTLEYE: u8 = 1 << 2;
pub const FLAG_NO3RD: u8 = 1 << 3;
pub const FLAG_PRIV_HIVE: u8 = 1 << 4;
pub const FLAG_HAS_DAY: u8 = 1 << 5;
pub const FLAG_IS_DAY: u8 = 1 << 6;
pub const FLAG_OFFICIAL_CAND: u8 = 1 << 7;

const CATALOG_MAGIC: &[u8; 8] = b"DZCAT002";
const CATALOG_VERSION: u32 = 2;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowIndex {
    pub ip_u32: u32,
    pub query_port: u16,
    pub flags: u8,
    pub time_mins: u16,
    pub name_lower: String,
    pub map_lower: String,
}

impl RowIndex {
    #[inline]
    pub fn has(&self, flag: u8) -> bool {
        self.flags & flag != 0
    }
    pub fn day(&self) -> Option<bool> {
        self.has(FLAG_HAS_DAY).then(|| self.has(FLAG_IS_DAY))
    }
}

pub(super) fn compute_index(row: &ServerRow) -> RowIndex {
    let ip_u32 = row
        .ip
        .parse::<std::net::Ipv4Addr>()
        .map(u32::from)
        .unwrap_or(0);
    let query_port = row
        .query
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok())
        .unwrap_or(0);
    let mut flags = 0u8;
    if row.display_name().is_some() {
        flags |= FLAG_VALID_NAME;
    }
    let mut has_battleye = false;
    let mut has_external = false;
    let mut has_priv = false;
    let mut has_patch = false;
    let mut has_mod = false;
    let mut last_tag = "";
    for t in row.tags.split(',') {
        last_tag = t;
        if t.eq_ignore_ascii_case("battleye") {
            has_battleye = true;
        } else if t.eq_ignore_ascii_case("external") {
            has_external = true;
        } else if t.eq_ignore_ascii_case("privHive") {
            has_priv = true;
        } else if t.eq_ignore_ascii_case("allowedFilePatching") {
            has_patch = true;
        } else if t.eq_ignore_ascii_case("mod") {
            has_mod = true;
        } else if t.eq_ignore_ascii_case("no3rd") {
            flags |= FLAG_NO3RD;
        }
    }
    if has_mod {
        flags |= FLAG_MODDED;
    }
    if has_battleye {
        flags |= FLAG_BATTLEYE;
    }
    if has_priv {
        flags |= FLAG_PRIV_HIVE;
    }
    if has_battleye && !has_external && !has_priv && !has_patch && !has_mod {
        flags |= FLAG_OFFICIAL_CAND;
    }
    let time_mins = if let Some((hs, ms)) = last_tag.split_once(':') {
        if let (Ok(h), Ok(m)) = (hs.parse::<u8>(), ms.parse::<u8>()) {
            if h < 24 && m < 60 {
                flags |= FLAG_HAS_DAY;
                if (6..19).contains(&h) {
                    flags |= FLAG_IS_DAY;
                }
                u16::from(h) * 60 + u16::from(m)
            } else {
                u16::MAX
            }
        } else {
            u16::MAX
        }
    } else {
        u16::MAX
    };
    let name_lower = row
        .name
        .as_deref()
        .map(str::to_lowercase)
        .unwrap_or_default();
    let map_lower = row.map.to_lowercase();
    RowIndex {
        ip_u32,
        query_port,
        flags,
        time_mins,
        name_lower,
        map_lower,
    }
}

#[derive(Clone, PartialEq, Default)]
struct CacheKey {
    rev: u64,
    row_len: usize,
    tab: Option<ServerList>,
    search: String,
    criteria: [String; 4],
    flags: [bool; 3],
    choices: [usize; 4],
    order: usize,
    reverse: bool,
}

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
    pub fav_set: FxHashSet<(u32, u16)>,
    pub data_rev: u64,
    cache_key: CacheKey,
    cached_visible: Vec<usize>,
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
            app.browser.rebuild_fav_set();
            app.browser.loaded = true;
        }
        app.servers = match self {
            Self::Official | Self::Community => {
                std::mem::take(&mut app.steam.catalogs.entry(self).or_default().parked)
            }
            Self::Favorites => app.browser.favorites.clone(),
            Self::Friends => load_list("Servers.Friends.json"),
            Self::Recent => {
                let mut rows = app.session.recent.clone();
                for row in recent(&app.browser.favorites) {
                    if !rows.iter().any(|s| s.ip == row.ip && s.port == row.port) {
                        rows.push(row);
                    }
                }
                rows
            }
            Self::Lan => saved_lan(&app.browser.favorites, |ip| {
                std::net::UdpSocket::bind((ip, 0)).is_ok()
            }),
        };
        for s in &mut app.servers {
            s.ensure_index();
            s.fav = app.browser.is_fav(s);
        }
        app.browser.bump_rev();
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
    let mut aliases = FxHashSet::default();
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
    fn snapshot_bin(self) -> Option<std::path::PathBuf> {
        session::path(match self {
            Self::Official => "official-v2.bin",
            Self::Community => "community-v2.bin",
            _ => return None,
        })
    }
    fn snapshot_legacy_json(self) -> Option<std::path::PathBuf> {
        session::path(match self {
            Self::Official => "official-verified.json",
            Self::Community => "community-named.json",
            _ => return None,
        })
    }
    // The stock files contain addresses only. Only keep rows learned from
    // Steam / live A2S. Official rows reach this cache after signature verification.
    pub fn save_servers(self, rows: &[ServerRow]) {
        if rows.is_empty() {
            return;
        }
        let Some(path) = self.snapshot_bin() else {
            return;
        };
        let mut w = bincache::Writer::with_capacity(rows.len() * 140 + 16);
        w.u32(rows.len() as u32);
        for row in rows {
            let ip_u32 = row
                .ip
                .parse::<std::net::Ipv4Addr>()
                .map(u32::from)
                .unwrap_or(0);
            let qport = row
                .query
                .rsplit_once(':')
                .and_then(|(_, p)| p.parse::<u16>().ok())
                .unwrap_or(0);
            w.u32(ip_u32);
            w.u16(row.port.min(u16::MAX as u32) as u16);
            w.u16(qport);
            w.u8(u8::from(row.locked));
            w.opt_u32(row.players);
            w.opt_u32(row.max_players);
            w.opt_u32(row.ping_ms);
            w.opt_str(row.name.as_deref());
            w.str(&row.map);
            w.str(&row.tags);
            w.str(&row.version);
        }
        let payload = w.into_bytes();
        if let Err(e) = bincache::save(&path, CATALOG_MAGIC, CATALOG_VERSION, &payload) {
            tracing::warn!("Could not save binary server cache: {e}");
        }
    }
    pub fn cached_servers(self) -> Vec<ServerRow> {
        // Fast path: versioned binary cache with CRC32 verification.
        if let Some(file) = self.snapshot_bin() {
            let fresh = file
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok()?.elapsed().ok())
                .is_some_and(|e| e.as_secs() <= 7 * 86400);
            if fresh {
                if let Some(bytes) =
                    bincache::load(&file, CATALOG_MAGIC, CATALOG_VERSION, 32 << 20)
                {
                    if let Some(rows) = decode_catalog_bin(&bytes) {
                        return rows;
                    }
                }
            }
        }
        // One-time migration fallback from v0.1.0 JSON snapshots.
        let rows = self
            .snapshot_legacy_json()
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
                for r in &mut rows {
                    r.rebuild_index();
                }
                Some(rows)
            })
            .unwrap_or_default();
        if !rows.is_empty() {
            self.save_servers(&rows);
        }
        rows
    }
}

fn decode_catalog_bin(bytes: &[u8]) -> Option<Vec<ServerRow>> {
    let mut r = bincache::Reader::new(bytes);
    let count = r.u32()? as usize;
    if count > 200_000 {
        return None;
    }
    let mut rows = Vec::with_capacity(count);
    for _ in 0..count {
        let ip_u32 = r.u32()?;
        let port = r.u16()? as u32;
        let qport = r.u16()?;
        let locked = r.u8()? != 0;
        let players = r.opt_u32()?;
        let max_players = r.opt_u32()?;
        let ping_ms = r.opt_u32()?;
        let name = r.opt_str()?;
        let map = r.str()?;
        let tags = r.str()?;
        let version = r.str()?;
        let ip = std::net::Ipv4Addr::from(ip_u32).to_string();
        let query = if qport != 0 {
            format!("{ip}:{qport}")
        } else {
            String::new()
        };
        let mut row = ServerRow {
            ip,
            port,
            name,
            map,
            players,
            max_players,
            ping_ms,
            fav: false,
            locked,
            query,
            tags,
            version,
            index: RowIndex::default(),
            indexed: false,
        };
        row.rebuild_index();
        if row.index.has(FLAG_VALID_NAME) {
            rows.push(row);
        }
    }
    Some(rows)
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
            let mut row = ServerRow {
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
            };
            row.rebuild_index();
            Some(row)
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
    let mut seen = FxHashSet::default();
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
                .unwrap_or_else(|| {
                    let mut row = ServerRow {
                        ip,
                        port,
                        ..Default::default()
                    };
                    row.rebuild_index();
                    row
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
    #[inline]
    pub fn bump_rev(&mut self) {
        self.data_rev = self.data_rev.wrapping_add(1);
    }

    pub fn rebuild_fav_set(&mut self) {
        self.fav_set.clear();
        self.fav_set.reserve(self.favorites.len());
        for f in &mut self.favorites {
            f.ensure_index();
            self.fav_set
                .insert((f.index.ip_u32, f.port.min(u16::MAX as u32) as u16));
        }
    }

    #[inline]
    pub fn is_fav(&self, row: &ServerRow) -> bool {
        if row.indexed {
            self.fav_set
                .contains(&(row.index.ip_u32, row.port.min(u16::MAX as u32) as u16))
        } else {
            let ip = row
                .ip
                .parse::<std::net::Ipv4Addr>()
                .map(u32::from)
                .unwrap_or(0);
            self.fav_set
                .contains(&(ip, row.port.min(u16::MAX as u32) as u16))
        }
    }

    pub fn visible_cached(&mut self, rows: &[ServerRow], search: &str, tab: ServerList) -> &[usize] {
        let key_matches = self.cache_key.rev == self.data_rev
            && self.cache_key.row_len == rows.len()
            && self.cache_key.tab == Some(tab)
            && self.cache_key.order == self.order
            && self.cache_key.reverse == self.reverse
            && self.cache_key.flags == self.flags
            && self.cache_key.choices == self.choices
            && self.cache_key.search == search
            && self.cache_key.criteria == self.criteria;
        if key_matches {
            return &self.cached_visible;
        }
        let start = std::time::Instant::now();
        let next = self.visible(rows, search);
        crate::perf::FILTER_US.store(
            start.elapsed().as_micros().min(u64::MAX as u128) as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        self.cached_visible = next;
        self.cache_key = CacheKey {
            rev: self.data_rev,
            row_len: rows.len(),
            tab: Some(tab),
            search: search.to_owned(),
            criteria: self.criteria.clone(),
            flags: self.flags,
            choices: self.choices,
            order: self.order,
            reverse: self.reverse,
        };
        &self.cached_visible
    }

    pub fn take_cached_visible(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.cached_visible)
    }

    pub fn restore_cached_visible(&mut self, v: Vec<usize>) {
        self.cached_visible = v;
    }

    pub fn visible(&self, rows: &[ServerRow], search: &str) -> Vec<usize> {
        let q_trim = search.trim();
        let c_name = self.criteria[0].trim();
        let c_ip = self.criteria[1].trim();
        let c_map = self.criteria[2].trim();
        let c_ping = self.criteria[3].trim();
        if self.order == 0
            && q_trim.is_empty()
            && c_name.is_empty()
            && c_ip.is_empty()
            && c_map.is_empty()
            && c_ping.is_empty()
            && self.choices == [0; 4]
            && self.flags == [false; 3]
        {
            return if self.reverse {
                (0..rows.len()).rev().collect()
            } else {
                (0..rows.len()).collect()
            };
        }

        let q = q_trim.to_lowercase();
        let name = c_name.to_lowercase();
        let ip = c_ip.to_lowercase();
        let map = c_map.to_lowercase();
        let ping_limit = c_ping.parse::<u32>().ok();

        let q_find = (!q.is_empty()).then(|| memmem::Finder::new(q.as_bytes()));
        let name_find = (!name.is_empty()).then(|| memmem::Finder::new(name.as_bytes()));
        let ip_find = (!ip.is_empty()).then(|| memmem::Finder::new(ip.as_bytes()));
        let map_find = (!map.is_empty()).then(|| memmem::Finder::new(map.as_bytes()));

        let mut indices = Vec::with_capacity(rows.len());
        for (i, s) in rows.iter().enumerate() {
            if let Some(max) = ping_limit {
                if !s.ping_ms.is_some_and(|v| v <= max) {
                    continue;
                }
            }
            if (self.flags[0] && s.locked)
                || (self.flags[1] && s.max_players.is_some() && s.players == s.max_players)
                || (self.flags[2] && s.players == Some(0))
            {
                continue;
            }
            match self.choices[0] {
                1 if s.players != Some(0) => continue,
                2 if !s.players.is_some_and(|p| p > 0) => continue,
                _ => {}
            }
            let (has_day, is_day, is_no3rd, is_mod) = if s.indexed {
                (
                    s.index.has(FLAG_HAS_DAY),
                    s.index.has(FLAG_IS_DAY),
                    s.index.has(FLAG_NO3RD),
                    s.index.has(FLAG_MODDED),
                )
            } else {
                let d = s.day();
                (
                    d.is_some(),
                    d == Some(true),
                    s.tags.contains("no3rd"),
                    s.tags.contains("mod"),
                )
            };
            match self.choices[1] {
                1 if !(has_day && is_day) => continue,
                2 if !(has_day && !is_day) => continue,
                _ => {}
            }
            match self.choices[2] {
                1 if is_no3rd => continue,
                2 if !is_no3rd => continue,
                _ => {}
            }
            match self.choices[3] {
                1 if !is_mod => continue,
                2 if is_mod => continue,
                _ => {}
            }
            if let Some(ref f) = ip_find {
                if f.find(s.ip.as_bytes()).is_none() {
                    continue;
                }
            }
            if let Some(ref f) = q_find {
                let hit_name = if s.indexed {
                    f.find(s.index.name_lower.as_bytes()).is_some()
                } else {
                    s.name
                        .as_deref()
                        .is_some_and(|n| f.find(n.to_lowercase().as_bytes()).is_some())
                };
                if !hit_name && f.find(s.ip.as_bytes()).is_none() {
                    continue;
                }
            }
            if let Some(ref f) = name_find {
                let hit_name = if s.indexed {
                    f.find(s.index.name_lower.as_bytes()).is_some()
                } else {
                    s.name
                        .as_deref()
                        .is_some_and(|n| f.find(n.to_lowercase().as_bytes()).is_some())
                };
                if !hit_name {
                    continue;
                }
            }
            if let Some(ref f) = map_find {
                let hit_map = if s.indexed {
                    f.find(s.index.map_lower.as_bytes()).is_some()
                } else {
                    f.find(s.map.to_lowercase().as_bytes()).is_some()
                };
                if !hit_map {
                    continue;
                }
            }
            indices.push(i);
        }

        if self.order != 0 {
            let order = self.order;
            indices.sort_unstable_by(|&a, &b| {
                let (a, b) = (&rows[a], &rows[b]);
                match order {
                    1 => a.ping_ms.cmp(&b.ping_ms),
                    2 => {
                        if a.indexed && b.indexed {
                            a.index.name_lower.cmp(&b.index.name_lower)
                        } else {
                            a.name.cmp(&b.name)
                        }
                    }
                    3 => {
                        if a.indexed && b.indexed {
                            a.index.map_lower.cmp(&b.index.map_lower)
                        } else {
                            a.map.cmp(&b.map)
                        }
                    }
                    4 => {
                        if a.indexed && b.indexed {
                            a.index.time_mins.cmp(&b.index.time_mins)
                        } else {
                            a.tags
                                .split(',')
                                .next_back()
                                .cmp(&b.tags.split(',').next_back())
                        }
                    }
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
    #[inline]
    pub fn ensure_index(&mut self) {
        if !self.indexed {
            self.rebuild_index();
        }
    }
    pub fn rebuild_index(&mut self) {
        self.index = compute_index(self);
        self.indexed = true;
    }
    pub fn day(&self) -> Option<bool> {
        if self.indexed {
            return self.index.day();
        }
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
            ServerList::Official.snapshot_bin(),
            ServerList::Community.snapshot_bin()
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
        let mut rows = [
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
        for r in &mut rows {
            r.rebuild_index();
        }
        browser.order = 1;
        assert_eq!(browser.visible(&rows, ""), vec![1, 0]);
        browser.criteria[3] = "20".into();
        assert_eq!(browser.visible(&rows, "OTHER"), vec![1]);
    }
}
