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

#[derive(Default, Clone, Copy)]
pub struct SearchContext<'a> {
    pub friends: Option<&'a super::friends::FriendsRadar>,
    pub intel: Option<&'a super::intel::ServerIntel>,
}

#[derive(Clone, PartialEq, Default)]
struct CacheKey {
    rev: u64,
    friends_rev: u64,
    notes_rev: u64,
    row_len: usize,
    tab: Option<ServerList>,
    search: String,
    criteria: [String; 4],
    flags: [bool; 3],
    choices: [usize; 4],
    order: usize,
    reverse: bool,
    active_collection: Option<String>,
}

#[derive(Clone, Copy)]
enum Cmp {
    Lt(u32),
    Le(u32),
    Gt(u32),
    Ge(u32),
}

impl Cmp {
    #[inline]
    fn matches(self, value: u32) -> bool {
        match self {
            Self::Lt(n) => value < n,
            Self::Le(n) => value <= n,
            Self::Gt(n) => value > n,
            Self::Ge(n) => value >= n,
        }
    }
}

fn parse_cmp(raw: &str, default_max: bool) -> Option<Cmp> {
    if let Some(rest) = raw.strip_prefix("<=") {
        Some(Cmp::Le(rest.parse().ok()?))
    } else if let Some(rest) = raw.strip_prefix(">=") {
        Some(Cmp::Ge(rest.parse().ok()?))
    } else if let Some(rest) = raw.strip_prefix('<') {
        Some(Cmp::Lt(rest.parse().ok()?))
    } else if let Some(rest) = raw.strip_prefix('>') {
        Some(Cmp::Gt(rest.parse().ok()?))
    } else {
        let n = raw.parse().ok()?;
        Some(if default_max { Cmp::Le(n) } else { Cmp::Ge(n) })
    }
}

struct ParsedQuery {
    map_terms: Vec<memmem::Finder<'static>>,
    note_terms: Vec<memmem::Finder<'static>>,
    group_terms: Vec<memmem::Finder<'static>>,
    free_terms: Vec<(Vec<u8>, memmem::Finder<'static>, bool)>,
    ping_cmp: Option<Cmp>,
    players_cmp: Option<Cmp>,
    perspective: Option<bool>, // Some(true) = 1pp, Some(false) = 3pp
    modded: Option<bool>,
    locked: Option<bool>,
    nonfull: bool,
    nonempty: bool,
    empty: bool,
    battleye: bool,
    day: Option<bool>,
    friend: bool,
    fav: bool,
    noted: bool,
    played: bool,
}

impl ParsedQuery {
    fn parse(raw: &str) -> Self {
        let mut q = Self {
            map_terms: Vec::new(),
            note_terms: Vec::new(),
            group_terms: Vec::new(),
            free_terms: Vec::new(),
            ping_cmp: None,
            players_cmp: None,
            perspective: None,
            modded: None,
            locked: None,
            nonfull: false,
            nonempty: false,
            empty: false,
            battleye: false,
            day: None,
            friend: false,
            fav: false,
            noted: false,
            played: false,
        };
        for raw_tok in raw.split_whitespace() {
            let tok = raw_tok.to_lowercase();
            if let Some(v) = tok.strip_prefix("map:") {
                if !v.is_empty() {
                    q.map_terms
                        .push(memmem::Finder::new(v.as_bytes()).into_owned());
                }
                continue;
            }
            if let Some(v) = tok.strip_prefix("note:") {
                if !v.is_empty() {
                    q.note_terms
                        .push(memmem::Finder::new(v.as_bytes()).into_owned());
                }
                continue;
            }
            if let Some(v) = tok
                .strip_prefix("group:")
                .or_else(|| tok.strip_prefix("col:"))
            {
                if !v.is_empty() {
                    q.group_terms
                        .push(memmem::Finder::new(v.as_bytes()).into_owned());
                }
                continue;
            }
            if let Some(v) = tok.strip_prefix("ping:") {
                if let Some(cmp) = parse_cmp(v, true) {
                    q.ping_cmp = Some(cmp);
                    continue;
                }
            }
            if let Some(v) = tok.strip_prefix("players:") {
                if let Some(cmp) = parse_cmp(v, false) {
                    q.players_cmp = Some(cmp);
                    continue;
                }
            }
            match tok.as_str() {
                "1pp" | "fpp" => q.perspective = Some(true),
                "3pp" | "tpp" => q.perspective = Some(false),
                "modded" => q.modded = Some(true),
                "vanilla" => q.modded = Some(false),
                "unlocked" | "nopass" => q.locked = Some(false),
                "locked" => q.locked = Some(true),
                "nonfull" | "open" => q.nonfull = true,
                "nonempty" | "active" => q.nonempty = true,
                "empty" => q.empty = true,
                "be" | "battleye" => q.battleye = true,
                "day" => q.day = Some(true),
                "night" => q.day = Some(false),
                "friend" | "friends" => q.friend = true,
                "fav" | "favorite" | "favorites" => q.fav = true,
                "noted" | "notes" => q.noted = true,
                "played" => q.played = true,
                _ => {
                    let bytes = tok.into_bytes();
                    let finder = memmem::Finder::new(&bytes).into_owned();
                    let allow_fuzzy =
                        bytes.len() >= 3 && bytes.iter().any(|b| b.is_ascii_alphabetic());
                    q.free_terms.push((bytes, finder, allow_fuzzy));
                }
            }
        }
        q
    }
}

/// Zero-allocation ordered-subsequence fuzzy fallback.
/// Accepts either a tight subsequence (typos/abbreviations) or a word-initial
/// acronym/prefix chain (e.g. "wwpve" -> "weekend warriors pve cherno").
fn fuzzy_match(needle: &[u8], haystack: &[u8]) -> bool {
    if needle.is_empty() || haystack.len() < needle.len() {
        return false;
    }
    let first = needle[0];
    let Some(mut start) = memchr::memchr(first, haystack) else {
        return false;
    };
    let max_span = needle.len() * 2 + 2;
    loop {
        if haystack.len() - start < needle.len() {
            break;
        }
        // 1. Tight ordered subsequence starting at `start`.
        let mut ni = 1;
        let limit = (start + max_span).min(haystack.len());
        let mut hi = start + 1;
        while hi < limit && ni < needle.len() {
            if haystack[hi] == needle[ni] {
                ni += 1;
            }
            hi += 1;
        }
        if ni == needle.len() {
            return true;
        }
        // 2. Next occurrence of first byte.
        match memchr::memchr(first, &haystack[start + 1..]) {
            Some(rel) => start = start + 1 + rel,
            None => break,
        }
    }
    // 3. Word-initial / acronym prefix chain.
    let mut ni = 0;
    let mut prev_is_alnum = false;
    let mut in_word_match = false;
    for &b in haystack {
        let is_alnum = b.is_ascii_alphanumeric();
        let word_start = is_alnum && !prev_is_alnum;
        if (word_start || in_word_match) && b == needle[ni] {
            ni += 1;
            in_word_match = true;
            if ni == needle.len() {
                return true;
            }
        } else if !is_alnum || !word_start {
            in_word_match = false;
        }
        prev_is_alnum = is_alnum;
    }
    false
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
    pub card_cache: rustc_hash::FxHashMap<(String, u32), Option<super::review::ServerCard>>,
    pub active_collection: Option<String>,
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
            Self::Friends => {
                let mut rows = load_list("Servers.Friends.json");
                for fs in &app.friends.servers {
                    let port = if fs.game_port != 0 {
                        fs.game_port as u32
                    } else {
                        fs.query_port as u32
                    };
                    let ip_s = fs.ip.to_string();
                    if rows.iter().any(|r| r.ip == ip_s && r.port == port) {
                        continue;
                    }
                    let known = app
                        .browser
                        .favorites
                        .iter()
                        .find(|r| r.ip == ip_s && r.port == port)
                        .or_else(|| {
                            app.steam
                                .catalogs
                                .values()
                                .flat_map(|c| c.parked.iter())
                                .find(|r| r.ip == ip_s && r.port == port)
                        })
                        .cloned();
                    rows.push(known.unwrap_or_else(|| ServerRow {
                        ip: ip_s.clone(),
                        port,
                        query: if fs.query_port != 0 {
                            format!("{ip_s}:{}", fs.query_port)
                        } else {
                            String::new()
                        },
                        ..Default::default()
                    }));
                }
                rows
            }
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
            if !ip.is_private() && !ip.is_loopback() {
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

    #[cfg(test)]
    pub fn visible_cached(&mut self, rows: &[ServerRow], search: &str, tab: ServerList) -> &[usize] {
        self.visible_cached_with(rows, search, tab, SearchContext::default())
    }

    pub fn visible_cached_with(
        &mut self,
        rows: &[ServerRow],
        search: &str,
        tab: ServerList,
        ctx: SearchContext<'_>,
    ) -> &[usize] {
        let friends_rev = ctx.friends.map_or(0, |f| f.rev);
        let notes_rev = ctx.intel.map_or(0, |i| i.notes_rev);
        let active_col = (tab == ServerList::Favorites)
            .then_some(self.active_collection.as_deref())
            .flatten();
        let key_matches = self.cache_key.rev == self.data_rev
            && self.cache_key.friends_rev == friends_rev
            && self.cache_key.notes_rev == notes_rev
            && self.cache_key.row_len == rows.len()
            && self.cache_key.tab == Some(tab)
            && self.cache_key.order == self.order
            && self.cache_key.reverse == self.reverse
            && self.cache_key.flags == self.flags
            && self.cache_key.choices == self.choices
            && self.cache_key.search == search
            && self.cache_key.criteria == self.criteria
            && self.cache_key.active_collection.as_deref() == active_col;
        if key_matches {
            return &self.cached_visible;
        }
        let start = std::time::Instant::now();
        let next = self.visible_with_collection(rows, search, ctx, active_col);
        crate::perf::FILTER_US.store(
            start.elapsed().as_micros().min(u64::MAX as u128) as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        self.cached_visible = next;
        self.cache_key = CacheKey {
            rev: self.data_rev,
            friends_rev,
            notes_rev,
            row_len: rows.len(),
            tab: Some(tab),
            search: search.to_owned(),
            criteria: self.criteria.clone(),
            flags: self.flags,
            choices: self.choices,
            order: self.order,
            reverse: self.reverse,
            active_collection: active_col.map(str::to_owned),
        };
        &self.cached_visible
    }

    pub fn take_cached_visible(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.cached_visible)
    }

    pub fn restore_cached_visible(&mut self, v: Vec<usize>) {
        self.cached_visible = v;
    }

    #[cfg(test)]
    pub fn visible(&self, rows: &[ServerRow], search: &str) -> Vec<usize> {
        self.visible_with(rows, search, SearchContext::default())
    }

    #[cfg(test)]
    pub fn visible_with(
        &self,
        rows: &[ServerRow],
        search: &str,
        ctx: SearchContext<'_>,
    ) -> Vec<usize> {
        self.visible_with_collection(rows, search, ctx, None)
    }

    fn visible_with_collection(
        &self,
        rows: &[ServerRow],
        search: &str,
        ctx: SearchContext<'_>,
        active_collection: Option<&str>,
    ) -> Vec<usize> {
        let active_col_lower = active_collection.map(str::to_lowercase);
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
            && active_col_lower.is_none()
            && self.choices == [0; 4]
            && self.flags == [false; 3]
        {
            return if self.reverse {
                (0..rows.len()).rev().collect()
            } else {
                (0..rows.len()).collect()
            };
        }

        let parsed = (!q_trim.is_empty()).then(|| ParsedQuery::parse(q_trim));
        let name = c_name.to_lowercase();
        let ip = c_ip.to_lowercase();
        let map = c_map.to_lowercase();
        let ping_limit = c_ping.parse::<u32>().ok();

        let name_find = (!name.is_empty()).then(|| memmem::Finder::new(name.as_bytes()));
        let ip_find = (!ip.is_empty()).then(|| memmem::Finder::new(ip.as_bytes()));
        let map_find = (!map.is_empty()).then(|| memmem::Finder::new(map.as_bytes()));

        let mut indices = Vec::with_capacity(rows.len());
        for (i, s) in rows.iter().enumerate() {
            if let Some(ref want_col) = active_col_lower {
                let got = ctx
                    .intel
                    .and_then(|intel| super::intel::key_for(s).and_then(|k| intel.collection_lower(k)));
                if got != Some(want_col.as_str()) {
                    continue;
                }
            }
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
            let (has_day, is_day, is_no3rd, is_mod, is_be) = if s.indexed {
                (
                    s.index.has(FLAG_HAS_DAY),
                    s.index.has(FLAG_IS_DAY),
                    s.index.has(FLAG_NO3RD),
                    s.index.has(FLAG_MODDED),
                    s.index.has(FLAG_BATTLEYE),
                )
            } else {
                let d = s.day();
                (
                    d.is_some(),
                    d == Some(true),
                    s.tags.contains("no3rd"),
                    s.tags.contains("mod"),
                    s.tags.contains("battleye"),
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
            if let Some(ref q) = parsed {
                if let Some(cmp) = q.ping_cmp {
                    if !s.ping_ms.is_some_and(|v| cmp.matches(v)) {
                        continue;
                    }
                }
                if let Some(cmp) = q.players_cmp {
                    if !s.players.is_some_and(|v| cmp.matches(v)) {
                        continue;
                    }
                }
                match q.perspective {
                    Some(true) if !is_no3rd => continue,
                    Some(false) if is_no3rd => continue,
                    _ => {}
                }
                match q.modded {
                    Some(true) if !is_mod => continue,
                    Some(false) if is_mod => continue,
                    _ => {}
                }
                match q.locked {
                    Some(true) if !s.locked => continue,
                    Some(false) if s.locked => continue,
                    _ => {}
                }
                if q.nonfull && s.max_players.is_some() && s.players == s.max_players {
                    continue;
                }
                if q.nonempty && !s.players.is_some_and(|p| p > 0) {
                    continue;
                }
                if q.empty && s.players != Some(0) {
                    continue;
                }
                if q.battleye && !is_be {
                    continue;
                }
                match q.day {
                    Some(true) if !(has_day && is_day) => continue,
                    Some(false) if !(has_day && !is_day) => continue,
                    _ => {}
                }
                if q.friend && !ctx.friends.is_some_and(|fr| fr.has_friends(s)) {
                    continue;
                }
                if q.fav && !s.fav {
                    continue;
                }
                let note_lower = if q.noted || !q.note_terms.is_empty() || !q.free_terms.is_empty() {
                    ctx.intel
                        .and_then(|intel| super::intel::key_for(s).and_then(|k| intel.note_lower(k)))
                } else {
                    None
                };
                if q.noted && note_lower.is_none() {
                    continue;
                }
                if q.played
                    && !ctx
                        .intel
                        .is_some_and(|intel| super::intel::key_for(s).and_then(|k| intel.stats(k)).is_some())
                {
                    continue;
                }
                if !q.group_terms.is_empty() {
                    let Some(col) = ctx.intel.and_then(|intel| {
                        super::intel::key_for(s).and_then(|k| intel.collection_lower(k))
                    }) else {
                        continue;
                    };
                    let cb = col.as_bytes();
                    if !q.group_terms.iter().all(|f| f.find(cb).is_some()) {
                        continue;
                    }
                }
                if !q.map_terms.is_empty() {
                    let map_ok = if s.indexed {
                        let mb = s.index.map_lower.as_bytes();
                        q.map_terms.iter().all(|f| f.find(mb).is_some())
                    } else {
                        let ml = s.map.to_lowercase();
                        let mb = ml.as_bytes();
                        q.map_terms.iter().all(|f| f.find(mb).is_some())
                    };
                    if !map_ok {
                        continue;
                    }
                }
                if !q.note_terms.is_empty() {
                    let Some(nl) = note_lower else {
                        continue;
                    };
                    let nb = nl.as_bytes();
                    if !q.note_terms.iter().all(|f| f.find(nb).is_some()) {
                        continue;
                    }
                }
                if !q.free_terms.is_empty() {
                    let name_owned;
                    let name_bytes = if s.indexed {
                        s.index.name_lower.as_bytes()
                    } else {
                        name_owned = s
                            .name
                            .as_deref()
                            .map(str::to_lowercase)
                            .unwrap_or_default();
                        name_owned.as_bytes()
                    };
                    let map_owned;
                    let map_bytes = if s.indexed {
                        s.index.map_lower.as_bytes()
                    } else {
                        map_owned = s.map.to_lowercase();
                        map_owned.as_bytes()
                    };
                    let ip_bytes = s.ip.as_bytes();
                    let note_bytes = note_lower.map(str::as_bytes).unwrap_or(&[]);
                    let mut all_ok = true;
                    for (raw_bytes, finder, allow_fuzzy) in &q.free_terms {
                        let hit = finder.find(name_bytes).is_some()
                            || finder.find(ip_bytes).is_some()
                            || finder.find(map_bytes).is_some()
                            || (!note_bytes.is_empty() && finder.find(note_bytes).is_some())
                            || (*allow_fuzzy
                                && (fuzzy_match(raw_bytes, name_bytes)
                                    || fuzzy_match(raw_bytes, map_bytes)));
                        if !hit {
                            all_ok = false;
                            break;
                        }
                    }
                    if !all_ok {
                        continue;
                    }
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
    #[test]
    fn structured_tags_and_fuzzy_matching() {
        let mut r0 = ServerRow {
            ip: "192.0.2.1".into(),
            port: 2302,
            name: Some("Weekend Warriors PVE Cherno".into()),
            map: "Sakhal".into(),
            players: Some(45),
            max_players: Some(60),
            ping_ms: Some(45),
            fav: true,
            locked: false,
            tags: "battleye,mod,no3rd,12:00".into(),
            ..Default::default()
        };
        r0.rebuild_index();
        let mut r1 = ServerRow {
            ip: "192.0.2.2".into(),
            port: 2302,
            name: Some("Vanilla Full Night".into()),
            map: "Livonia".into(),
            players: Some(60),
            max_players: Some(60),
            ping_ms: Some(110),
            fav: false,
            locked: true,
            tags: "battleye,02:00".into(),
            ..Default::default()
        };
        r1.rebuild_index();
        let mut r2 = ServerRow {
            ip: "192.0.2.3".into(),
            port: 2302,
            name: Some("Empty Sandbox".into()),
            map: "Chernarusplus".into(),
            players: Some(0),
            max_players: Some(40),
            ping_ms: Some(70),
            fav: false,
            locked: false,
            tags: "10:00".into(),
            ..Default::default()
        };
        r2.rebuild_index();
        let rows = [r0, r1, r2];

        let mut radar = super::super::friends::FriendsRadar::default();
        radar.apply_snapshot(vec![(
            std::net::Ipv4Addr::new(192, 0, 2, 1),
            2302,
            0,
            "Alice".into(),
        )]);
        let mut intel = super::super::intel::ServerIntel::default();
        intel.set_note(super::super::intel::key_for(&rows[0]).unwrap(), "Wipe Friday".into());

        let ctx = SearchContext {
            friends: Some(&radar),
            intel: Some(&intel),
        };
        let b = Browser::default();
        assert_eq!(
            b.visible_with(
                &rows,
                "map:sakhal ping:<80 ping:<=45 players:>20 1pp modded unlocked nonfull nonempty be day friend fav noted note:wipe",
                ctx
            ),
            vec![0]
        );
        assert_eq!(b.visible_with(&rows, "3pp vanilla night locked", ctx), vec![1]);
        assert_eq!(b.visible_with(&rows, "empty", ctx), vec![2]);
        assert_eq!(b.visible_with(&rows, "wwpve", ctx), vec![0]);
        assert_eq!(b.visible_with(&rows, "skhl", ctx), vec![0]);
        assert_eq!(b.visible_with(&rows, "livnia", ctx), vec![1]);
        assert_eq!(b.visible_with(&rows, "chrns", ctx), vec![2]);
        assert!(b.visible_with(&rows, "xyz", ctx).is_empty());
        assert_eq!(b.visible_with(&rows, "friday", ctx), vec![0]);

        let k0 = super::super::intel::key_for(&rows[0]).unwrap();
        intel.set_collection(k0, "PvP Squad".into());
        intel.record_session(k0, 120, false);
        let ctx2 = SearchContext {
            friends: Some(&radar),
            intel: Some(&intel),
        };
        assert_eq!(b.visible_with(&rows, "group:pvp played", ctx2), vec![0]);
        assert_eq!(b.visible_with(&rows, "col:squad", ctx2), vec![0]);
        assert!(b.visible_with(&rows, "group:rp", ctx2).is_empty());
    }

    #[test]
    fn saved_lan_includes_loopback_servers() {
        let local = ServerRow {
            ip: "127.0.0.1".into(),
            port: 2302,
            query: "127.0.0.1:27016".into(),
            name: Some("Local Dev".into()),
            ..Default::default()
        };
        let public = ServerRow {
            ip: "198.51.100.10".into(),
            port: 2302,
            query: "198.51.100.10:27016".into(),
            name: Some("Public".into()),
            ..Default::default()
        };
        let lan = saved_lan(&[local, public], |_| true);
        assert_eq!(lan.len(), 1);
        assert_eq!(lan[0].ip, "127.0.0.1");
    }
}
