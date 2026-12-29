//! Local-only per-server personal notes and passive population history.
//! Notes live in `server-intel-v1.json`; population samples live in compact
//! CRC32-checked `pop-history-v1.bin`. Nothing ever leaves this PC.
use super::{session, ServerRow};
use crate::bincache;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    net::Ipv4Addr,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const POP_MAGIC: &[u8; 8] = b"DZPOP001";
const POP_VERSION: u32 = 1;
const POP_MAX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_SAMPLES_PER_SERVER: usize = 48;
const MIN_SAMPLE_GAP_MINS: u32 = 15;
const MAX_TRACKED_SERVERS: usize = 2500;
const MAX_NOTE_CHARS: usize = 512;
const MAX_COLLECTION_CHARS: usize = 24;
const MAX_WIPE_CHARS: usize = 32;
const NOTES_FILE: &str = "server-intel-v1.json";
const POP_FILE: &str = "pop-history-v1.bin";

pub type ServerKey = (u32, u16);

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PlayStats {
    pub total_secs: u64,
    pub sessions: u32,
    pub last_played_unix: u64,
    pub crashes: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PopSample {
    pub unix_mins: u32,
    pub players: u16,
    pub max_players: u16,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct NotesFile {
    notes: BTreeMap<String, String>,
    collections: BTreeMap<String, String>,
    wipes: BTreeMap<String, String>,
    stats: BTreeMap<String, PlayStats>,
}

#[derive(Default)]
pub struct ServerIntel {
    notes: FxHashMap<ServerKey, String>,
    notes_lower: FxHashMap<ServerKey, String>,
    collections: FxHashMap<ServerKey, String>,
    collections_lower: FxHashMap<ServerKey, String>,
    wipes: FxHashMap<ServerKey, String>,
    stats: FxHashMap<ServerKey, PlayStats>,
    pop: FxHashMap<ServerKey, Vec<PopSample>>,
    pub notes_rev: u64,
    notes_dirty: bool,
    pop_dirty: bool,
    last_note_edit: Option<Instant>,
}

#[inline]
pub fn now_unix_mins() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .saturating_div(60)
        .min(u32::MAX as u64) as u32
}

#[inline]
pub fn key_for(row: &ServerRow) -> Option<ServerKey> {
    let ip_u32 = if row.indexed {
        row.index.ip_u32
    } else {
        row.ip.parse::<Ipv4Addr>().map(u32::from).ok()?
    };
    let port = u16::try_from(row.port).ok()?;
    if ip_u32 == 0 || port == 0 {
        return None;
    }
    Some((ip_u32, port))
}

fn parse_key_str(s: &str) -> Option<ServerKey> {
    let (ip, port) = s.rsplit_once(':')?;
    let ip = ip.parse::<Ipv4Addr>().ok()?;
    let port = port.parse::<u16>().ok()?;
    if ip.is_unspecified() || port == 0 {
        return None;
    }
    Some((u32::from(ip), port))
}

fn format_key(key: ServerKey) -> String {
    format!("{}:{}", Ipv4Addr::from(key.0), key.1)
}

fn sanitize_text(value: &str, max_chars: usize) -> String {
    value
        .chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect()
}

fn sanitize_note(value: &str) -> String {
    sanitize_text(value, MAX_NOTE_CHARS)
}

pub fn format_playtime(secs: u64) -> String {
    if secs < 60 {
        "<1m".to_owned()
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 36_000 {
        format!("{:.1}h", secs as f64 / 3600.0)
    } else {
        format!("{}h", secs / 3600)
    }
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let d = i64::from(d);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn parse_ymd_days(raw: &str) -> Option<i64> {
    let mut parts = raw.trim().split('-');
    let y_str = parts.next()?;
    let m_str = parts.next()?;
    let d_str = parts.next()?;
    if parts.next().is_some() || y_str.len() != 4 || m_str.len() != 2 || d_str.len() != 2 {
        return None;
    }
    let y = y_str.parse::<i64>().ok()?;
    let m = m_str.parse::<u32>().ok()?;
    let d = d_str.parse::<u32>().ok()?;
    if !(1970..=2200).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let max_d = match m {
        2 => {
            if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
                29
            } else {
                28
            }
        }
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if d > max_d {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

pub fn format_wipe_badge(raw: &str, now_unix: u64) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some(target_day) = parse_ymd_days(trimmed) {
        let today = (now_unix / 86_400) as i64;
        let diff = target_day - today;
        return match diff.cmp(&0) {
            std::cmp::Ordering::Greater => format!("Wipe in {diff}d"),
            std::cmp::Ordering::Equal => "Wipe today".to_owned(),
            std::cmp::Ordering::Less => format!("Wiped {}d ago", diff.abs()),
        };
    }
    sanitize_text(trimmed, MAX_WIPE_CHARS)
}

pub fn encode_pop(pop: &FxHashMap<ServerKey, Vec<PopSample>>) -> Vec<u8> {
    let mut keys: Vec<(&ServerKey, &Vec<PopSample>)> =
        pop.iter().filter(|(_, v)| !v.is_empty()).collect();
    keys.sort_unstable_by_key(|(k, _)| **k);
    let sample_total: usize = keys.iter().map(|(_, v)| v.len()).sum();
    let mut w = bincache::Writer::with_capacity(4 + keys.len() * 8 + sample_total * 8);
    w.u32(keys.len() as u32);
    for (key, samples) in keys {
        let count = samples.len().min(u16::MAX as usize);
        w.u32(key.0);
        w.u16(key.1);
        w.u16(count as u16);
        for s in samples.iter().rev().take(count).rev() {
            w.u32(s.unix_mins);
            w.u16(s.players);
            w.u16(s.max_players);
        }
    }
    w.into_bytes()
}

pub fn decode_pop(bytes: &[u8]) -> Option<FxHashMap<ServerKey, Vec<PopSample>>> {
    let mut r = bincache::Reader::new(bytes);
    let count = r.u32()? as usize;
    if count > MAX_TRACKED_SERVERS * 4 {
        return None;
    }
    let mut out = FxHashMap::with_capacity_and_hasher(count.min(MAX_TRACKED_SERVERS), Default::default());
    for _ in 0..count {
        let ip = r.u32()?;
        let port = r.u16()?;
        let sample_count = r.u16()? as usize;
        if sample_count > MAX_SAMPLES_PER_SERVER * 4 {
            return None;
        }
        let mut samples = Vec::with_capacity(sample_count.min(MAX_SAMPLES_PER_SERVER));
        for _ in 0..sample_count {
            let unix_mins = r.u32()?;
            let players = r.u16()?;
            let max_players = r.u16()?;
            if max_players > 0 {
                samples.push(PopSample {
                    unix_mins,
                    players,
                    max_players,
                });
            }
        }
        if samples.len() > MAX_SAMPLES_PER_SERVER {
            let drop = samples.len() - MAX_SAMPLES_PER_SERVER;
            samples.drain(..drop);
        }
        if ip != 0 && port != 0 && !samples.is_empty() {
            out.insert((ip, port), samples);
        }
    }
    Some(out)
}

pub fn save_pop_bytes(bytes: &[u8]) -> std::io::Result<()> {
    let Some(path) = session::path(POP_FILE) else {
        return Ok(());
    };
    bincache::save(&path, POP_MAGIC, POP_VERSION, bytes)
}

impl ServerIntel {
    pub fn load_from_disk() -> Self {
        let mut intel = Self::default();
        if let Some(parsed) = session::path(NOTES_FILE)
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|b| serde_json::from_slice::<NotesFile>(&b).ok())
        {
            for (k, v) in parsed.notes {
                let Some(key) = parse_key_str(&k) else {
                    continue;
                };
                let clean = sanitize_note(v.trim());
                if !clean.is_empty() {
                    intel.notes_lower.insert(key, clean.to_lowercase());
                    intel.notes.insert(key, clean);
                }
            }
            for (k, v) in parsed.collections {
                if let Some(key) = parse_key_str(&k) {
                    let clean = sanitize_text(v.trim(), MAX_COLLECTION_CHARS);
                    if !clean.is_empty() {
                        intel.collections_lower.insert(key, clean.to_lowercase());
                        intel.collections.insert(key, clean);
                    }
                }
            }
            for (k, v) in parsed.wipes {
                if let Some(key) = parse_key_str(&k) {
                    let clean = sanitize_text(v.trim(), MAX_WIPE_CHARS);
                    if !clean.is_empty() {
                        intel.wipes.insert(key, clean);
                    }
                }
            }
            for (k, v) in parsed.stats {
                if let Some(key) = parse_key_str(&k) {
                    if v.sessions > 0 || v.total_secs > 0 || v.crashes > 0 {
                        intel.stats.insert(key, v);
                    }
                }
            }
        }
        if let Some(pop) = session::path(POP_FILE)
            .and_then(|p| bincache::load(&p, POP_MAGIC, POP_VERSION, POP_MAX_BYTES))
            .and_then(|bytes| decode_pop(&bytes))
        {
            intel.pop = pop;
        }
        intel
    }

    #[inline]
    pub fn note(&self, key: ServerKey) -> &str {
        self.notes.get(&key).map(String::as_str).unwrap_or("")
    }

    #[inline]
    pub fn note_lower(&self, key: ServerKey) -> Option<&str> {
        self.notes_lower.get(&key).map(String::as_str)
    }

    #[cfg(test)]
    #[inline]
    pub fn has_note(&self, key: ServerKey) -> bool {
        self.notes_lower.contains_key(&key)
    }

    pub fn set_note(&mut self, key: ServerKey, raw: String) {
        let clean = sanitize_note(&raw);
        let unchanged = match self.notes.get(&key) {
            Some(prev) => prev == &clean,
            None => clean.is_empty(),
        };
        if unchanged {
            return;
        }
        if clean.is_empty() {
            self.notes.remove(&key);
            self.notes_lower.remove(&key);
        } else {
            if clean.trim().is_empty() {
                self.notes_lower.remove(&key);
            } else {
                self.notes_lower.insert(key, clean.to_lowercase());
            }
            self.notes.insert(key, clean);
        }
        self.notes_rev = self.notes_rev.wrapping_add(1);
        self.notes_dirty = true;
        self.last_note_edit = Some(Instant::now());
    }

    #[inline]
    pub fn collection(&self, key: ServerKey) -> &str {
        self.collections.get(&key).map(String::as_str).unwrap_or("")
    }

    #[inline]
    pub fn collection_lower(&self, key: ServerKey) -> Option<&str> {
        self.collections_lower.get(&key).map(String::as_str)
    }

    pub fn set_collection(&mut self, key: ServerKey, raw: String) {
        let clean = sanitize_text(&raw, MAX_COLLECTION_CHARS);
        let unchanged = match self.collections.get(&key) {
            Some(prev) => prev == &clean,
            None => clean.is_empty(),
        };
        if unchanged {
            return;
        }
        if clean.trim().is_empty() {
            self.collections.remove(&key);
            self.collections_lower.remove(&key);
        } else {
            self.collections_lower.insert(key, clean.trim().to_lowercase());
            self.collections.insert(key, clean);
        }
        self.notes_rev = self.notes_rev.wrapping_add(1);
        self.notes_dirty = true;
        self.last_note_edit = Some(Instant::now());
    }

    pub fn all_collections(&self) -> Vec<String> {
        let mut by_lower: BTreeMap<String, String> = BTreeMap::new();
        for val in self.collections.values() {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                by_lower
                    .entry(trimmed.to_lowercase())
                    .or_insert_with(|| trimmed.to_owned());
            }
        }
        by_lower.into_values().collect()
    }

    #[inline]
    pub fn wipe(&self, key: ServerKey) -> &str {
        self.wipes.get(&key).map(String::as_str).unwrap_or("")
    }

    pub fn set_wipe(&mut self, key: ServerKey, raw: String) {
        let clean = sanitize_text(&raw, MAX_WIPE_CHARS);
        let unchanged = match self.wipes.get(&key) {
            Some(prev) => prev == &clean,
            None => clean.is_empty(),
        };
        if unchanged {
            return;
        }
        if clean.trim().is_empty() {
            self.wipes.remove(&key);
        } else {
            self.wipes.insert(key, clean);
        }
        self.notes_rev = self.notes_rev.wrapping_add(1);
        self.notes_dirty = true;
        self.last_note_edit = Some(Instant::now());
    }

    #[inline]
    pub fn stats(&self, key: ServerKey) -> Option<&PlayStats> {
        self.stats.get(&key)
    }

    pub fn record_session(&mut self, key: ServerKey, elapsed_secs: u64, crashed: bool) {
        if key.0 == 0 || key.1 == 0 {
            return;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let entry = self.stats.entry(key).or_default();
        entry.total_secs = entry.total_secs.saturating_add(elapsed_secs);
        entry.sessions = entry.sessions.saturating_add(1);
        entry.last_played_unix = now;
        if crashed {
            entry.crashes = entry.crashes.saturating_add(1);
        }
        self.notes_rev = self.notes_rev.wrapping_add(1);
        self.notes_dirty = true;
        self.last_note_edit = Some(Instant::now());
    }

    pub fn record_sample(
        &mut self,
        key: ServerKey,
        unix_mins: u32,
        players: u16,
        max_players: u16,
    ) {
        if key.0 == 0 || key.1 == 0 || max_players == 0 {
            return;
        }
        let samples = self.pop.entry(key).or_default();
        if let Some(last) = samples.last_mut() {
            if unix_mins.saturating_sub(last.unix_mins) < MIN_SAMPLE_GAP_MINS {
                if last.players != players || last.max_players != max_players {
                    last.players = players;
                    last.max_players = max_players;
                    self.pop_dirty = true;
                }
                return;
            }
        }
        samples.push(PopSample {
            unix_mins,
            players,
            max_players,
        });
        if samples.len() > MAX_SAMPLES_PER_SERVER {
            let drop = samples.len() - MAX_SAMPLES_PER_SERVER;
            samples.drain(..drop);
        }
        self.pop_dirty = true;
    }

    pub fn record_rows(&mut self, rows: &[ServerRow], priority_keys: &FxHashSet<ServerKey>) {
        let now = now_unix_mins();
        for row in rows {
            let Some(key) = key_for(row) else {
                continue;
            };
            let (Some(players), Some(max_players)) = (row.players, row.max_players) else {
                continue;
            };
            if max_players == 0 {
                continue;
            }
            self.record_sample(
                key,
                now,
                players.min(u16::MAX as u32) as u16,
                max_players.min(u16::MAX as u32) as u16,
            );
        }
        self.prune(priority_keys);
    }

    fn prune(&mut self, priority_keys: &FxHashSet<ServerKey>) {
        if self.pop.len() <= MAX_TRACKED_SERVERS {
            return;
        }
        let mut ranked: Vec<(ServerKey, bool, u32, u16)> = self
            .pop
            .iter()
            .map(|(&k, v)| {
                let prio = priority_keys.contains(&k)
                    || self.notes_lower.contains_key(&k)
                    || self.collections_lower.contains_key(&k)
                    || self.wipes.contains_key(&k)
                    || self.stats.contains_key(&k);
                let last = v.last().copied().unwrap_or(PopSample {
                    unix_mins: 0,
                    players: 0,
                    max_players: 0,
                });
                (k, prio, last.unix_mins, last.players)
            })
            .collect();
        ranked.sort_unstable_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| b.3.cmp(&a.3))
        });
        let keep: FxHashSet<ServerKey> = ranked
            .into_iter()
            .take(MAX_TRACKED_SERVERS)
            .map(|(k, _, _, _)| k)
            .collect();
        self.pop.retain(|k, _| keep.contains(k));
        self.pop_dirty = true;
    }

    #[inline]
    pub fn history(&self, key: ServerKey) -> &[PopSample] {
        self.pop.get(&key).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn flush_notes_if_due(&mut self, force: bool, writable: bool) {
        if !writable || !self.notes_dirty {
            return;
        }
        if !force
            && !self
                .last_note_edit
                .is_some_and(|t| t.elapsed() >= Duration::from_millis(400))
        {
            return;
        }
        let mut notes = BTreeMap::new();
        for (&key, val) in &self.notes {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                notes.insert(format_key(key), trimmed.to_owned());
            }
        }
        let mut collections = BTreeMap::new();
        for (&key, val) in &self.collections {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                collections.insert(format_key(key), trimmed.to_owned());
            }
        }
        let mut wipes = BTreeMap::new();
        for (&key, val) in &self.wipes {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                wipes.insert(format_key(key), trimmed.to_owned());
            }
        }
        let mut stats = BTreeMap::new();
        for (&key, val) in &self.stats {
            if val.sessions > 0 || val.total_secs > 0 || val.crashes > 0 {
                stats.insert(format_key(key), val.clone());
            }
        }
        if let Some(path) = session::path(NOTES_FILE) {
            if let Err(e) = session::store(
                &path,
                &NotesFile {
                    notes,
                    collections,
                    wipes,
                    stats,
                },
            ) {
                tracing::warn!("Could not save server notes: {e}");
                return;
            }
        }
        self.notes_dirty = false;
    }

    pub fn snapshot_pop_bytes(&mut self) -> Option<Vec<u8>> {
        if !self.pop_dirty {
            return None;
        }
        self.pop_dirty = false;
        Some(encode_pop(&self.pop))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pop_binary_round_trip_and_corruption_rejected() {
        let mut map = FxHashMap::default();
        let key = (u32::from(Ipv4Addr::new(203, 0, 113, 5)), 2302);
        map.insert(
            key,
            vec![
                PopSample {
                    unix_mins: 1000,
                    players: 12,
                    max_players: 60,
                },
                PopSample {
                    unix_mins: 1020,
                    players: 48,
                    max_players: 60,
                },
            ],
        );
        let bytes = encode_pop(&map);
        let decoded = decode_pop(&bytes).unwrap();
        assert_eq!(decoded, map);
        assert!(decode_pop(&bytes[..bytes.len() - 1]).is_none());

        let tmp = std::env::temp_dir().join(format!("dayz-pop-test-{}.bin", std::process::id()));
        bincache::save(&tmp, POP_MAGIC, POP_VERSION, &bytes).unwrap();
        let loaded = bincache::load(&tmp, POP_MAGIC, POP_VERSION, POP_MAX_BYTES).unwrap();
        assert_eq!(decode_pop(&loaded).unwrap(), map);

        let mut corrupt = std::fs::read(&tmp).unwrap();
        let last = corrupt.len() - 1;
        corrupt[last] ^= 0xFF;
        std::fs::write(&tmp, corrupt).unwrap();
        assert!(bincache::load(&tmp, POP_MAGIC, POP_VERSION, POP_MAX_BYTES).is_none());
        let _ = std::fs::remove_file(tmp);
    }

    #[test]
    fn sample_gap_dedupe_and_ring_cap() {
        let mut intel = ServerIntel::default();
        let key = (u32::from(Ipv4Addr::new(192, 0, 2, 1)), 2302);
        intel.record_sample(key, 1000, 10, 60);
        intel.record_sample(key, 1005, 15, 60); // within 15 min -> update in-place
        assert_eq!(intel.history(key).len(), 1);
        assert_eq!(intel.history(key)[0].players, 15);
        assert_eq!(intel.history(key)[0].unix_mins, 1000);

        intel.record_sample(key, 1015, 22, 60); // exactly 15 min -> append
        assert_eq!(intel.history(key).len(), 2);

        for i in 1..=60u32 {
            intel.record_sample(key, 1015 + i * 20, (i % 60) as u16, 60);
        }
        assert_eq!(intel.history(key).len(), MAX_SAMPLES_PER_SERVER);
        assert_eq!(intel.history(key).last().unwrap().unix_mins, 1015 + 60 * 20);
    }

    #[test]
    fn prune_preserves_priority_and_noted_servers() {
        let mut intel = ServerIntel::default();
        let fav = (u32::from(Ipv4Addr::new(10, 0, 0, 1)), 2302);
        let noted = (u32::from(Ipv4Addr::new(10, 0, 0, 2)), 2302);
        intel.record_sample(fav, 100, 0, 60);
        intel.record_sample(noted, 100, 0, 60);
        intel.set_note(noted, "base at Berezino".into());
        for i in 3..=(MAX_TRACKED_SERVERS as u32 + 50) {
            let k = (u32::from(Ipv4Addr::new(198, 51, (i / 256) as u8, (i % 256) as u8)), 2302);
            intel.record_sample(k, 5000 + i, 50, 60);
        }
        let mut prio = FxHashSet::default();
        prio.insert(fav);
        intel.prune(&prio);
        assert_eq!(intel.pop.len(), MAX_TRACKED_SERVERS);
        assert!(!intel.history(fav).is_empty());
        assert!(!intel.history(noted).is_empty());
    }

    #[test]
    fn notes_sanitize_truncate_and_remove() {
        let mut intel = ServerIntel::default();
        let key = (u32::from(Ipv4Addr::new(192, 0, 2, 7)), 2302);
        intel.set_note(key, "Wipe\r\nFriday\tBerezino".into());
        assert_eq!(intel.note(key), "WipeFridayBerezino");
        assert_eq!(intel.note_lower(key), Some("wipefridayberezino"));
        assert!(intel.has_note(key));
        assert_eq!(intel.notes_rev, 1);

        let long = "a".repeat(MAX_NOTE_CHARS + 50);
        intel.set_note(key, long);
        assert_eq!(intel.note(key).chars().count(), MAX_NOTE_CHARS);

        intel.set_note(key, "   ".into());
        assert!(!intel.has_note(key));

        intel.set_note(key, String::new());
        assert_eq!(intel.note(key), "");
    }

    #[test]
    fn collections_wipes_and_playtime_round_trip() {
        let mut intel = ServerIntel::default();
        let k1 = (u32::from(Ipv4Addr::new(192, 0, 2, 10)), 2302);
        let k2 = (u32::from(Ipv4Addr::new(192, 0, 2, 11)), 2302);
        intel.set_collection(k1, "PvP Squad".into());
        intel.set_collection(k2, "pvp squad".into());
        intel.set_wipe(k1, "2027-01-05".into());
        intel.record_session(k1, 3600, false);
        intel.record_session(k1, 1800, true);
        assert_eq!(intel.all_collections(), vec!["PvP Squad"]);
        assert_eq!(intel.collection_lower(k1), Some("pvp squad"));
        assert_eq!(intel.wipe(k1), "2027-01-05");
        let st = intel.stats(k1).unwrap();
        assert_eq!(st.total_secs, 5400);
        assert_eq!(st.sessions, 2);
        assert_eq!(st.crashes, 1);
        assert_eq!(format_playtime(45), "<1m");
        assert_eq!(format_playtime(2520), "42m");
        assert_eq!(format_playtime(12240), "3.4h");
        assert_eq!(format_playtime(43200), "12h");

        // Backward compat: old JSON without new fields still parses.
        let legacy: NotesFile =
            serde_json::from_str(r#"{"notes":{"192.0.2.1:2302":"hello"}}"#).unwrap();
        assert_eq!(legacy.notes.len(), 1);
        assert!(legacy.collections.is_empty());
        assert!(legacy.wipes.is_empty());
        assert!(legacy.stats.is_empty());
    }

    #[test]
    fn wipe_date_countdown_parsing() {
        let base_day = days_from_civil(2026, 12, 28) as u64 * 86_400 + 3600;
        assert_eq!(format_wipe_badge("2026-12-31", base_day), "Wipe in 3d");
        assert_eq!(format_wipe_badge("2026-12-28", base_day), "Wipe today");
        assert_eq!(format_wipe_badge("2026-12-26", base_day), "Wiped 2d ago");
        assert_eq!(format_wipe_badge("Fridays 18:00", base_day), "Fridays 18:00");
        assert_eq!(format_wipe_badge("2026-02-30", base_day), "2026-02-30");
    }
}
