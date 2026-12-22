//! Indexed server lists. A tab switch only transfers ownership of the row buffer.
//! Incoming results update their previous slot so selection and scrolling stay stable.
use super::{browser::ServerList, *};
use std::{collections::HashMap, net::Ipv4Addr, time::Instant};

pub const PUBLIC: [ServerList; 2] = [ServerList::Official, ServerList::Community];
type Key = (Ipv4Addr, u32);
fn key(s: &ServerRow) -> Option<Key> {
    Some((s.ip.parse().ok()?, s.port))
}

#[derive(Default)]
pub(super) struct Catalog {
    pub parked: Vec<ServerRow>,
    slots: HashMap<Key, usize>,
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
    pub fn insert(&mut self, rows: &mut Vec<ServerRow>, row: ServerRow, live: bool) {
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
        let mut rows = vec![];
        for row in list.cached_servers() {
            book.insert(&mut rows, row, false);
        }
        book.parked = rows;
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
                let ctx = self.ui_context.clone();
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    let now = Instant::now();
                    let book = Catalog::load(list);
                    tracing::info!(
                        "{list:?} cache: {} names indexed in {:?}",
                        book.parked.len(),
                        now.elapsed()
                    );
                    let _ = tx.send(GuiEvent::Cached(list, book));
                    ctx.request_repaint();
                });
            }
        }
    }
    pub(super) fn install_catalog(&mut self, list: ServerList, mut book: Catalog) {
        if self.tab == list {
            for row in &mut book.parked {
                row.fav = self
                    .browser
                    .favorites
                    .iter()
                    .any(|f| f.ip == row.ip && f.port == row.port)
            }
            std::mem::swap(&mut book.parked, &mut self.servers);
        }
        self.steam.catalogs.insert(list, book);
        if self.page == Page::Servers {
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
            row.fav = self
                .browser
                .favorites
                .iter()
                .any(|f| f.ip == row.ip && f.port == row.port);
            book.insert(&mut self.servers, row, true);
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
            let snapshot = rows.clone();
            self.steam
                .writes
                .push(std::thread::spawn(move || list.save_servers(&snapshot)));
        }
        if active {
            self.servers = rows;
            self.selected = selected;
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
            let browser = browser::Browser::default();
            let mut rows = Vec::new();
            let timer = Instant::now();
            for _ in 0..1000 {
                std::mem::swap(&mut rows, &mut book.parked);
                std::hint::black_box(browser.visible(&rows, ""));
                std::mem::swap(&mut rows, &mut book.parked);
            }
            println!("{list:?}: {n} indexed rows. Cold disk and index {load:?}. Warm buffer swap and unfiltered indices {:?} per pass",timer.elapsed()/1000);
        }
    }
}
