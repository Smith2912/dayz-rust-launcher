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
const NOTES_FILE: &str = "server-intel-v1.json";
const POP_FILE: &str = "pop-history-v1.bin";

pub type ServerKey = (u32, u16);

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
}

#[derive(Default)]
pub struct ServerIntel {
    notes: FxHashMap<ServerKey, String>,
    notes_lower: FxHashMap<ServerKey, String>,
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

fn sanitize_note(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NOTE_CHARS)
        .collect()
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
                let prio = priority_keys.contains(&k) || self.notes_lower.contains_key(&k);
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
        if let Some(path) = session::path(NOTES_FILE) {
            if let Err(e) = session::store(&path, &NotesFile { notes }) {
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
}
