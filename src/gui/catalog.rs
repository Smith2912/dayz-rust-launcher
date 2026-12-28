//! Indexed server lists. A tab switch only transfers ownership of the row buffer.
//! Incoming results update their previous slot so selection and scrolling stay stable.
use super::{browser::ServerList, *};
use rustc_hash::FxHashMap;
use std::time::Instant;

pub const PUBLIC: [ServerList; 2] = [ServerList::Official, ServerList::Community];
type Key = (u32, u16);

#[inline]
fn key(s: &ServerRow) -> Option<Key> {
    let ip = if s.indexed {
        s.index.ip_u32
    } else {
        u32::from(s.ip.parse::<std::net::Ipv4Addr>().ok()?)
    };
    if ip == 0 {
        return None;
    }
    Some((ip, s.port.min(u16::MAX as u32) as u16))
}

#[derive(Default)]
pub(super) struct Catalog {
    pub parked: Vec<ServerRow>,
    slots: FxHashMap<Key, usize>,
    updated: Vec<bool>,
    pub received: usize,
    pub started: Option<Instant>,
    pub completed: Option<Instant>,
    pub ready: bool,
}

impl Catalog {
    pub fn begin(&mut self) {
        self.started = Some(Instant::now());
        self.received = 0;
        self.updated.fill(false);
    }
    // During refresh, unmatched cached rows stay visible for browsing. Never
    // persist that union on exit or extend the expiry of stale entries.
    pub fn partial_snapshot(&self) -> Option<&[ServerRow]> {
        (self.received > 0 && self.received == self.parked.len()).then_some(&self.parked)
    }
    pub fn fresh(&self) -> bool {
        self.completed
            .is_some_and(|t| t.elapsed() < Duration::from_secs(120))
    }
    pub fn insert(&mut self, rows: &mut Vec<ServerRow>, mut row: ServerRow, live: bool) {
        row.ensure_index();
        let Some(key) = key(&row) else { return };
        let idx = if let Some(&i) = self.slots.get(&key) {
            if !live {
                return;
            }
            rows[i] = row;
            i
        } else {
            let i = rows.len();
            self.slots.insert(key, i);
            rows.push(row);
            self.updated.push(false);
            i
        };
        if live && !self.updated[idx] {
            self.updated[idx] = true;
            self.received += 1;
        }
    }
    pub fn finish(&mut self, rows: &mut Vec<ServerRow>, selection: &mut Option<usize>) {
        if self.received == 0 {
            return;
        }
        self.completed = Some(Instant::now());
        if self.received == rows.len() {
            return;
        }
        let selected = selection.and_then(|i| rows.get(i)).and_then(key);
        let mut index = 0;
        rows.retain(|_| {
            index += 1;
            self.updated[index - 1]
        });
        self.slots.clear();
        for (i, row) in rows.iter().enumerate() {
            if let Some(k) = key(row) {
                self.slots.insert(k, i);
            }
        }
        self.updated.truncate(rows.len());
        self.updated.fill(true);
        *selection = selected.and_then(|k| self.slots.get(&k).copied());
    }
    pub fn load(list: ServerList) -> Self {
        let mut book = Self::default();
        let rows = list.cached_servers();
        book.slots.reserve(rows.len());
        book.updated.reserve(rows.len());
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            book.insert(&mut out, row, false);
        }
        book.parked = out;
        book.ready = true;
        book
    }
}

impl LauncherApp {
    pub(super) fn preload_servers(&mut self) {
        for list in PUBLIC {
            if self.offline() {
                self.steam.catalogs.insert(list, Catalog::load(list));
            } else {
                let tx = self.tx.clone();
                std::thread::Builder::new()
                    .name(format!("catalog-{list:?}"))
                    .spawn(move || {
                        let now = Instant::now();
                        let book = Catalog::load(list);
                        tracing::info!(
                            "{list:?} cache: {} names indexed in {:?}",
                            book.parked.len(),
                            now.elapsed()
                        );
                        let _ = tx.send(GuiEvent::Cached(list, book));
                    })
                    .ok();
            }
        }
    }
    pub(super) fn install_catalog(&mut self, list: ServerList, mut book: Catalog) {
        if self.tab == list {
            for row in &mut book.parked {
                row.fav = self.browser.is_fav(row);
            }
            std::mem::swap(&mut book.parked, &mut self.servers);
            self.browser.bump_rev();
        }
        self.steam.catalogs.insert(list, book);
        if self.steam.catalogs.len() >= PUBLIC.len() {
            crate::perf::mark(&crate::perf::CATALOGS_READY_MS);
        }
        if self.page == Page::Servers && self.steam.client.is_some() {
            self.warm_lists(false);
        }
    }
    pub(super) fn park_servers(&mut self) {
        if self.tab.public() {
            self.steam.catalogs.entry(self.tab).or_default().parked =
                std::mem::take(&mut self.servers);
        }
    }
    pub(super) fn update_public_row(&mut self, list: ServerList, mut row: ServerRow) {
        let book = self.steam.catalogs.entry(list).or_default();
        if self.tab == list {
            self.steam.live = true;
            row.ensure_index();
            row.fav = self.browser.is_fav(&row);
            book.insert(&mut self.servers, row, true);
            self.browser.bump_rev();
        } else {
            let mut rows = std::mem::take(&mut book.parked);
            book.insert(&mut rows, row, true);
            book.parked = rows;
        }
        if book.received == 1 || book.received == 100 {
            tracing::info!(
                "{list:?} {} live rows in {:?}",
                book.received,
                book.started.map(|t| t.elapsed())
            );
        }
    }
    pub(super) fn finish_public(&mut self, list: ServerList) {
        let writable = !self.safe_mode && !self.offline();
        let book = self.steam.catalogs.entry(list).or_default();
        let active = self.tab == list;
        let mut rows = if active {
            std::mem::take(&mut self.servers)
        } else {
            std::mem::take(&mut book.parked)
        };
        let mut selected = if active { self.selected } else { None };
        book.finish(&mut rows, &mut selected);
        tracing::info!(
            "{list:?} refresh: {} live names in {:?}",
            book.received,
            book.started.map(|t| t.elapsed())
        );
        if book.received > 0 {
            self.intel.record_rows(&rows, &self.browser.fav_set);
            let pop_bytes = writable
                .then(|| self.intel.snapshot_pop_bytes())
                .flatten();
            let snapshot = rows.clone();
            self.steam.writes.push(std::thread::spawn(move || {
                list.save_servers(&snapshot);
                if let Some(bytes) = pop_bytes {
                    let _ = super::intel::save_pop_bytes(&bytes);
                }
            }));
        }
        if active {
            self.servers = rows;
            self.selected = selected;
            self.browser.bump_rev();
            self.steam.fetching = false;
            self.steam.live = book.received != 0;
            if !self.steam.live {
                self.steam.notice = if self.servers.is_empty() {
                    "No live results. Check Steam or retry."
                } else {
                    "Steam did not respond · showing cached results"
                }
                .into();
            }
        } else {
            book.parked = rows
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(n: u32) -> ServerRow {
        ServerRow {
            ip: "127.0.0.1".into(),
            port: n,
            name: Some(format!("Server {n}")),
            ..Default::default()
        }
    }
    #[test]
    fn interrupted_refresh_never_saves_a_mix_of_old_and_new_rows() {
        let mut book = Catalog::default();
        book.begin();
        assert!(book.partial_snapshot().is_none());
        let mut rows = vec![];
        book.insert(&mut rows, row(1), true);
        book.parked = rows;
        assert_eq!(book.partial_snapshot().unwrap().len(), 1);

        book.begin();
        let mut rows = std::mem::take(&mut book.parked);
        book.insert(&mut rows, row(2), true);
        book.insert(&mut rows, row(2), true);
        book.parked = rows;
        assert!(book.partial_snapshot().is_none());
    }
    #[test]
    fn live_updates_preserve_cache_until_complete_and_keep_selected_endpoint() {
        let mut book = Catalog::default();
        let mut rows = vec![];
        for n in 1..=3 {
            book.insert(&mut rows, row(n), false)
        }
        book.begin();
        for n in [3, 4, 3, 2] {
            book.insert(&mut rows, row(n), true)
        }
        assert_eq!(rows.len(), 4);
        assert_eq!(book.received, 3);
        let mut selected = Some(2);
        book.finish(&mut rows, &mut selected);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[selected.unwrap()].port, 3);
        book.begin();
        book.finish(&mut rows, &mut selected);
        assert_eq!(rows.len(), 3);
    }
    #[test]
    #[ignore = "Timing check against the local named Steam snapshots"]
    fn benchmark_local_browser() {
        for list in PUBLIC {
            let started = Instant::now();
            let mut book = Catalog::load(list);
            let load = started.elapsed();
            let n = book.parked.len();
            assert!(n > 100);
            let mut browser = browser::Browser::default();
            let mut rows = std::mem::take(&mut book.parked);
            // Measure cold filter+sort pass
            browser.order = 1; // ping sort
            browser.criteria[2] = "ch".into(); // map substring
            let t_filter = Instant::now();
            let mut count = 0;
            for _ in 0..100 {
                count = std::hint::black_box(browser.visible(&rows, "a")).len();
            }
            let filter_sort_avg = t_filter.elapsed() / 100;
            // Measure cached frame lookup
            let _ = browser.visible_cached(&rows, "a", list);
            let t_cached = Instant::now();
            for _ in 0..10_000 {
                std::hint::black_box(browser.visible_cached(&rows, "a", list));
            }
            let cached_avg = t_cached.elapsed() / 10_000;
            // Measure structured + fuzzy query on the same catalog
            browser.order = 1;
            browser.criteria[2].clear();
            let t_smart = Instant::now();
            let mut smart_count = 0;
            for _ in 0..100 {
                smart_count = std::hint::black_box(
                    browser.visible(&rows, "map:ch ping:<120 nonfull be"),
                )
                .len();
            }
            let smart_avg = t_smart.elapsed() / 100;
            // Restore unfiltered swap check
            browser.order = 0;
            browser.criteria[2].clear();
            let timer = Instant::now();
            for _ in 0..1000 {
                std::mem::swap(&mut rows, &mut book.parked);
                std::hint::black_box(browser.visible(&book.parked, ""));
                std::mem::swap(&mut rows, &mut book.parked);
            }
            println!(
                "{list:?}: {n} indexed rows. Cold disk+index {load:?}. Filter+sort ({count} hits) {filter_sort_avg:?}/pass. Smart+tag ({smart_count} hits) {smart_avg:?}/pass. Cached hit {cached_avg:?}/pass. Unfiltered {:?}",
                timer.elapsed() / 1000
            );
        }
    }
}
