//! Keep Steam handles on the UI thread. Requests own their callback state until
//! Steam finishes, including requests superseded by a tab change.
use super::{browser::ServerList, *};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};
use steamworks::{Client, PublishedFileId, ServerListCallbacks, ServerListRequest};
pub(super) const DAYZ: u32 = 221100;
pub(super) fn filters(list: ServerList) -> HashMap<&'static str, &'static str> {
    match list {
        ServerList::Official => HashMap::from([
            ("gamedir", "dayz"),
            ("secure", "1"),
            ("white", "1"),
            ("gametagsand", "battleye"),
            ("gametagsnor", "external,privHive,allowedFilePatching,mod"),
        ]),
        ServerList::Community => HashMap::from([
            ("gamedir", "dayz"),
            ("secure", "1"),
            ("white", "1"),
            ("gametagsand", "external"),
        ]),
        _ => HashMap::new(),
    }
}
pub(super) fn map_label(map: String) -> String {
    match map.to_ascii_lowercase().as_str() {
        "chernarusplus" => "Chernarusplus".into(),
        "enoch" => "Livonia".into(),
        "sakhal" => "Sakhal".into(),
        "nasdara" => "Nasdara".into(),
        _ => map,
    }
}
#[derive(Default)]
pub(super) struct Steam {
    pub client: Option<Client>,
    pub engine: Arc<a2s_engine::Engine>,
    fast: Vec<live::Refresh>,
    requests: Vec<(ServerList, Arc<Mutex<ServerListRequest>>)>,
    pub generation: u64,
    sequence: u64,
    pub(super) catalogs: HashMap<ServerList, catalog::Catalog>,
    pub(super) writes: Vec<std::thread::JoinHandle<()>>,
    streams: HashMap<ServerList, u64>,
    responses: HashMap<u64, Vec<ServerRow>>,
    pub fetching: bool,
    pub live: bool,
    pub notice: String,

    indices: HashMap<(String, u32), usize>,
    pending: HashSet<u64>,
    downloads: HashSet<u64>,
    download_callback: Option<steamworks::CallbackHandle>,
    outcomes: Option<mpsc::Receiver<crate::preflight::Event>>,
    last_check: Option<std::time::Instant>,
}
impl Steam {
    pub fn subscriptions(&self) -> Option<HashSet<u64>> {
        Some(
            self.client
                .as_ref()?
                .ugc()
                .subscribed_items(false)
                .into_iter()
                .map(|id| id.0)
                .collect(),
        )
    }
    pub fn save_partial_lists(&mut self) {
        for job in self.writes.drain(..) {
            let _ = job.join();
        }
        for &list in self.streams.keys() {
            if let Some(rows) = self.catalogs.get(&list).and_then(|b| b.partial_snapshot()) {
                list.save_servers(rows);
            }
        }
    }
    pub fn busy(&self, id: u64) -> bool {
        self.pending.contains(&id) || self.downloads.contains(&id)
    }
    pub fn active_download_ids(&self) -> Vec<u64> {
        self.downloads.iter().copied().collect()
    }
    pub fn connect(&mut self) -> Result<Client, String> {
        if let Some(client) = &self.client {
            return Ok(client.clone());
        }
        let client = Client::init_app(DAYZ).map_err(|e| format!("Steam unavailable: {e:?}"))?;
        let (tx, rx) = mpsc::channel();
        self.download_callback = Some(client.register_callback(
            move |event: steamworks::DownloadItemResult| {
                if event.app_id.0 == DAYZ {
                    let _ = tx.send((
                        event.published_file_id.0,
                        event.error.map_or(Ok(()), |e| Err(format!("{e:?}"))),
                    ));
                }
            },
        ));
        self.outcomes = Some(rx);
        self.client = Some(client.clone());
        Ok(client)
    }
    fn request(
        &mut self,
        list: ServerList,
        tx: mpsc::Sender<GuiEvent>,
        ctx: Option<egui::Context>,
        speed: NetworkSpeed,
        seed_endpoints: Vec<(u32, u16)>,
    ) -> Result<(), String> {
        let client = self.connect()?;
        if list.public() {
            if let Some(job) = live::Refresh::new(
                client.clone(),
                list,
                self.generation,
                self.engine.clone(),
                tx.clone(),
                ctx,
                speed,
                seed_endpoints,
            ) {
                self.fast.push(job);
                self.streams.insert(list, self.generation);
                return Ok(());
            }
        }
        let api = client.matchmaking_servers();
        let generation = self.generation;
        let finished = tx.clone();
        let queue =
            (list == ServerList::Official).then(|| review::verified_list(tx.clone(), generation));
        let completion = queue.clone();
        let callbacks = ServerListCallbacks::new(
            Box::new(move |handle, index| {
                let Some(item) = handle
                    .lock()
                    .ok()
                    .and_then(|req| req.get_server_details(index).ok())
                else {
                    return;
                };
                if item.appid != DAYZ || !item.successful_response || item.connection_port == 0 {
                    return;
                }
                let ip = item.addr.to_string();
                let map = map_label(item.map);
                let row = ServerRow {
                    query: format!("{ip}:{}", item.query_port),
                    ip,
                    port: item.connection_port.into(),
                    name: Some(item.server_name),
                    map,
                    players: item.players.try_into().ok(),
                    max_players: item.max_players.try_into().ok(),
                    ping_ms: item.ping.as_millis().try_into().ok(),
                    fav: false,
                    locked: item.have_password,
                    tags: item.tags,
                    version: item.server_version.to_string(),
                    ..Default::default()
                };
                if list.public() && row.display_name().is_none() {
                    return;
                }
                if let Some(queue) = &queue {
                    if row.official_candidate() {
                        let _ = queue.send(Ok(row));
                    }
                } else {
                    let _ = tx.send(GuiEvent::ListRow(generation, row));
                }
            }),
            Box::new(|_, _| {}),
            Box::new(move |_, response| {
                let status = format!("{response:?}");
                if let Some(queue) = &completion {
                    let _ = queue.send(Err(status));
                } else {
                    let _ = finished.send(GuiEvent::ListFinished(generation, status));
                }
            }),
        );
        let filters = filters(list);
        let request = match list {
            ServerList::Lan => Ok(api.lan_server_list(DAYZ, callbacks)),
            ServerList::Friends => api.friends_server_list(DAYZ, &filters, callbacks),
            ServerList::Recent => api.history_server_list(DAYZ, &filters, callbacks),
            ServerList::Favorites => api.favorites_server_list(DAYZ, &filters, callbacks),
            _ => api.internet_server_list(DAYZ, &filters, callbacks),
        }
        .map_err(|_| "Steam rejected the server list request.")?;
        self.requests.push((list, request));
        self.streams.insert(list, generation);
        if !list.public() {
            self.responses.insert(generation, Vec::new());
        }
        Ok(())
    }
    pub fn poll(&mut self, ctx: &egui::Context, fast_pump: bool) -> Vec<(u64, String)> {
        let Some(client) = self.client.as_ref() else {
            return vec![];
        };
        client.run_callbacks();
        self.fast.retain_mut(|r| !r.tick());
        self.requests.retain(|(_, handle)| {
            let Ok(mut req) = handle.lock() else {
                return false;
            };
            if req.is_refreshing() == Ok(false) {
                let _ = req.release();
                false
            } else {
                true
            }
        });
        let engine_busy = self.engine.is_active();
        let busy = !self.streams.is_empty()
            || !self.requests.is_empty()
            || !self.pending.is_empty()
            || !self.downloads.is_empty()
            || engine_busy;
        if busy || fast_pump {
            ctx.request_repaint_after(Duration::from_millis(if fast_pump || !self.fast.is_empty() {
                1
            } else if engine_busy || self.fetching {
                8
            } else {
                25
            }));
        }
        let mut ready = vec![];
        if !self.downloads.is_empty()
            && self
                .last_check
                .is_none_or(|t| t.elapsed() > Duration::from_secs(1))
        {
            self.last_check = Some(std::time::Instant::now());
            let ugc = client.ugc();
            self.downloads.retain(|&id| {
                let file = PublishedFileId(id);
                let state = ugc.item_state(file);
                if state.intersects(
                    steamworks::ItemState::DOWNLOADING
                        | steamworks::ItemState::DOWNLOAD_PENDING
                        | steamworks::ItemState::NEEDS_UPDATE,
                ) {
                    return true;
                }
                if let Some(info) = ugc.item_install_info(file) {
                    ready.push((id, info.folder));
                    false
                } else {
                    true
                }
            });
        }
        ready
    }
    pub fn download_errors(&mut self, job: Option<&crate::preflight::Job>) -> Vec<String> {
        let Some(rx) = &self.outcomes else {
            return vec![];
        };
        rx.try_iter()
            .filter_map(|(id, result)| {
                if let Some(job) = job {
                    let _ = job.events.send((id, result.clone()));
                }
                let e = result.err()?;
                self.downloads
                    .remove(&id)
                    .then(|| format!("Workshop download {id} failed: {e}. Retry from Mods."))
            })
            .collect()
    }
    pub fn activities(&self) -> usize {
        self.downloads.len() + self.pending.len()
    }
    pub fn subscribe(
        &mut self,
        ids: Vec<u64>,
        tx: mpsc::Sender<GuiEvent>,
        remove: bool,
    ) -> Result<(), String> {
        let client = self.connect()?;
        for id in ids {
            if !self.pending.insert(id) {
                continue;
            }
            let tx = tx.clone();
            let cb = move |result: Result<(), steamworks::SteamError>| {
                let _ = tx.send(GuiEvent::Workshop(
                    id,
                    remove,
                    result.map_err(|e| format!("{e:?}")),
                ));
            };
            if remove {
                client.ugc().unsubscribe_item(PublishedFileId(id), cb)
            } else {
                client.ugc().subscribe_item(PublishedFileId(id), cb)
            }
        }
        Ok(())
    }
    pub fn download(&mut self, id: u64) -> Result<(), String> {
        if self
            .connect()?
            .ugc()
            .download_item(PublishedFileId(id), true)
        {
            self.downloads.insert(id);
            Ok(())
        } else {
            Err(format!(
                "Steam declined the download for Workshop item {id}."
            ))
        }
    }
}
impl LauncherApp {
    fn seed_endpoints(&self, list: ServerList) -> Vec<(u32, u16)> {
        let mut out = Vec::new();
        for f in &self.browser.favorites {
            if f.indexed && f.index.ip_u32 != 0 && f.index.query_port != 0 {
                out.push((f.index.ip_u32, f.index.query_port));
            }
        }
        let rows = if self.tab == list {
            self.servers.as_slice()
        } else {
            self.steam
                .catalogs
                .get(&list)
                .map(|c| c.parked.as_slice())
                .unwrap_or(&[])
        };
        for r in rows.iter().take(250) {
            if r.indexed && r.index.ip_u32 != 0 && r.index.query_port != 0 {
                out.push((r.index.ip_u32, r.index.query_port));
            }
        }
        out
    }

    pub(super) fn warm_lists_background(&mut self) {
        if self.offline() || self.safe_mode {
            return;
        }
        self.warm_lists_inner(false, true);
    }

    pub(super) fn warm_lists(&mut self, manual: bool) {
        if self.offline() || self.page != Page::Servers {
            return;
        }
        self.warm_lists_inner(manual, false);
    }

    fn warm_lists_inner(&mut self, manual: bool, background: bool) {
        self.steam.engine.set_speed(self.views.refresh_speed);
        for list in catalog::PUBLIC {
            if self.steam.streams.contains_key(&list) {
                continue;
            }
            let Some(book) = self.steam.catalogs.get(&list) else {
                continue;
            };
            let force = manual && list == self.tab;
            if !book.ready
                || !force
                    && (book.fresh()
                        || book
                            .started
                            .is_some_and(|t| t.elapsed() < Duration::from_secs(10)))
            {
                continue;
            }
            let speed = if background {
                NetworkSpeed::Safe
            } else {
                self.views.refresh_speed
            };
            let seed = self.seed_endpoints(list);
            self.steam.sequence = self.steam.sequence.wrapping_add(1);
            let active = self.steam.generation;
            self.steam.generation = self.steam.sequence;
            let result = self.steam.request(
                list,
                self.tx.clone(),
                Some(self.ui_context.clone()),
                speed,
                seed,
            );
            self.steam.generation = active;
            self.steam.catalogs.get_mut(&list).unwrap().begin();
            if let Err(e) = result {
                if self.tab == list {
                    self.steam.notice = if self.servers.is_empty() {
                        e.clone()
                    } else {
                        "Steam unavailable · showing cached servers".into()
                    };
                }
                self.push_log(e);
            }
        }
        if self.tab.public() {
            self.steam.fetching = self.steam.streams.contains_key(&self.tab)
                || !self.steam.catalogs.get(&self.tab).is_some_and(|b| b.ready);
            self.steam.live = self
                .steam
                .catalogs
                .get(&self.tab)
                .is_some_and(|b| b.received > 0 || b.fresh());
            if self.steam.fetching {
                self.steam.notice.clear();
            }
        }
    }
    pub(super) fn start_list(&mut self) {
        self.steam.sequence = self.steam.sequence.wrapping_add(1);
        self.steam.generation = self.steam.sequence;
        self.steam.fetching = false;
        self.steam.live = false;
        self.steam.notice.clear();
        self.steam.indices.clear();
        if self.offline() || self.page != Page::Servers {
            return;
        }
        self.warm_lists(false);
        if self.tab.public() {
            return;
        }
        if matches!(self.tab, ServerList::Favorites | ServerList::Recent) {
            servers_page::kick_detail_fetch(self);
        }
        if self.tab == ServerList::Favorites {
            return;
        }
        if self.tab == ServerList::Lan {
            let generation = self.steam.generation;
            let tx_l = self.tx.clone();
            let ctx_l = self.ui_context.clone();
            let _ = std::thread::Builder::new()
                .name("lan-loopback-probe".into())
                .spawn(move || {
                    let found = super::a2s_engine::probe_loopback_servers(
                        std::time::Duration::from_millis(350),
                    );
                    if !found.is_empty() {
                        let _ = tx_l.send(super::GuiEvent::LanProbed(generation, found));
                        ctx_l.request_repaint();
                    }
                });
        }
        let source = self.tab;
        if let Some(&generation) = self.steam.streams.get(&source) {
            self.steam.generation = generation;
            self.steam.fetching = true;
            let rows = self
                .steam
                .responses
                .get(&generation)
                .cloned()
                .unwrap_or_default();
            for row in rows {
                self.accept_row(generation, row)
            }
            return;
        }
        self.steam.fetching = true;
        if let Err(e) = self.steam.request(
            source,
            self.tx.clone(),
            Some(self.ui_context.clone()),
            self.views.refresh_speed,
            Vec::new(),
        ) {
            self.steam.fetching = false;
            self.steam.notice = if source.public() && !self.servers.is_empty() {
                "Steam unavailable · showing cached server names".into()
            } else {
                e.clone()
            };
            self.push_log(e);
            if self.tab == ServerList::Lan {
                servers_page::kick_detail_fetch(self)
            }
        }
    }
    pub(super) fn list_row(&mut self, generation: u64, row: ServerRow) {
        if let Some((&list, _)) = self
            .steam
            .streams
            .iter()
            .find(|(l, g)| l.public() && **g == generation)
        {
            self.update_public_row(list, row);
            return;
        }
        if let Some(rows) = self.steam.responses.get_mut(&generation) {
            rows.push(row.clone())
        }
        self.accept_row(generation, row)
    }
    pub(super) fn finish_list(&mut self, generation: u64, status: String) {
        if let Some((&list, _)) = self
            .steam
            .streams
            .iter()
            .find(|(l, g)| l.public() && **g == generation)
        {
            self.steam.streams.remove(&list);
            self.finish_public(list);
            return;
        }
        self.steam.responses.remove(&generation);
        self.steam.streams.retain(|_, g| *g != generation);
        if self.steam.generation == generation {
            if self.tab == ServerList::Friends {
                self.merge_friend_servers();
            }
            self.steam.fetching = false;
            if !self.steam.live {
                self.steam.notice = match self.tab {
                    list if list.public() && !self.servers.is_empty() => {
                        "No live response · showing cached server names".into()
                    }
                    ServerList::Official => {
                        "No verified official servers. Check Steam or retry.".into()
                    }
                    ServerList::Friends if self.servers.is_empty() => {
                        "No friends currently playing on a DayZ server.".into()
                    }
                    _ => format!("Steam: {status}. Showing available local entries."),
                };
            }
            self.push_log(format!(
                "Steam server list: {status}, {} entries",
                self.servers.len()
            ));
        }
    }
    pub(super) fn accept_row(&mut self, generation: u64, mut row: ServerRow) {
        if generation != self.steam.generation {
            return;
        }
        let key = (row.ip.clone(), row.port);
        row.fav = self
            .browser
            .favorites
            .iter()
            .any(|s| s.ip == row.ip && s.port == row.port);
        if !self.steam.live {
            self.steam.live = true;
            if self.tab != ServerList::Recent {
                self.servers.clear();
                self.selected = None;
            }
            self.steam.indices = self
                .servers
                .iter()
                .enumerate()
                .map(|(i, s)| ((s.ip.clone(), s.port), i))
                .collect();
        }
        if let Some(&i) = self.steam.indices.get(&key) {
            self.servers[i] = row;
        } else {
            self.steam.indices.insert(key, self.servers.len());
            self.servers.push(row);
        }
    }
    pub(super) fn workshop_result(&mut self, id: u64, remove: bool, result: Result<(), String>) {
        self.steam.pending.remove(&id);
        if let Err(e) = result {
            self.fail(format!("Workshop item {id}: {e}"));
            return;
        }
        if remove {
            self.mod_list.retain(|m| m.steam_id != Some(id));
            self.recompute_mod_graph();
            self.push_log(format!("Unsubscribed from {id}."));
        } else if let Err(e) = self.steam.download(id) {
            self.fail(e);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Live Steam directory and reply timings, without cached rows"]
    fn live_public_refresh() {
        let mut steam = Steam::default();
        let (tx, rx) = mpsc::channel();
        let ctx = egui::Context::default();
        steam.connect().unwrap();
        let start = std::time::Instant::now();
        let mut counts = [HashSet::new(), HashSet::new()];
        for list in catalog::PUBLIC {
            steam.generation += 1;
            steam
                .request(list, tx.clone(), None, NetworkSpeed::Fast, Vec::new())
                .unwrap();
        }
        let mut finished = 0;
        while finished < 2 {
            steam.poll(&ctx, true);
            for ev in rx.try_iter() {
                match ev {
                    GuiEvent::ListRow(g, row) => {
                        let list = catalog::PUBLIC[g as usize - 1];
                        assert!(row.display_name().is_some());
                        if list == ServerList::Official {
                            assert!(row.official_candidate());
                        }
                        let set = &mut counts[g as usize - 1];
                        set.insert((row.ip, row.port));
                        if matches!(set.len(), 1 | 100 | 250 | 1000 | 5000 | 9000) {
                            println!(
                                "{list:?} {} unique live rows in {:?}",
                                set.len(),
                                start.elapsed()
                            );
                        }
                    }
                    GuiEvent::ListFinished(g, status) => {
                        let list = catalog::PUBLIC[g as usize - 1];
                        let count = counts[g as usize - 1].len();
                        println!(
                            "{list:?} completed in {:?}, {count} unique live servers. {status}",
                            start.elapsed()
                        );
                        finished += 1;
                    }
                    _ => {}
                }
            }
            assert!(start.elapsed() < Duration::from_secs(240));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(counts[0].len() > 200 && counts[1].len() > 9000);
    }
    #[test]
    #[ignore = "Refresh and verify installed DayZ subscriptions through Steam. No launch or subscription change."]
    fn subscribed_mod_gate() -> anyhow::Result<()> {
        let mut steam = Steam::default();
        let client = steam.connect().map_err(anyhow::Error::msg)?;
        let ctx = egui::Context::default();
        let game = crate::locator::GamePaths::locate()?.game_dir;
        let ugc = client.ugc();
        let mut mods: Vec<_> = ugc
            .subscribed_items(false)
            .into_iter()
            .filter(|id| {
                ugc.item_state(*id)
                    == steamworks::ItemState::INSTALLED | steamworks::ItemState::SUBSCRIBED
            })
            .filter_map(|id| ugc.item_install_info(id).map(|info| (id.0, info.folder)))
            .collect();
        mods.sort_by_key(|m| m.0);
        let mut snapshot = None;
        if let Ok(name) = std::env::var("DAYZ_TEST_SERVER") {
            let row = super::super::browser::ServerList::Community
                .cached_servers()
                .into_iter()
                .find(|r| r.name.as_deref() == Some(&name))
                .ok_or_else(|| anyhow::anyhow!("Server not in catalog"))?;
            let req =
                super::super::review::fetch(&row, Some(&client)).map_err(anyhow::Error::msg)?;
            anyhow::ensure!(req.ready(), "Incomplete server reply");
            let installed = mods
                .into_iter()
                .collect::<std::collections::HashMap<_, _>>();
            mods = req
                .items
                .iter()
                .map(|m| {
                    let id = m.id.unwrap();
                    let path = installed.get(&id).ok_or_else(|| {
                        anyhow::anyhow!("Workshop item {id} is not installed and subscribed")
                    })?;
                    Ok((id, path.clone()))
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            println!(
                "Checking {} published Workshop IDs in server order, status {:?}",
                mods.len(),
                req.status
            );
            snapshot = Some((row, req));
        }
        anyhow::ensure!(!mods.is_empty(), "No installed subscriptions");
        let ids = mods.iter().map(|m| presets::AddonId::Steam(m.0)).collect();
        let start = std::time::Instant::now();
        let job = crate::preflight::Job::start(Some(client.clone()), game, vec![], ids, vec![], None)?;
        let mut last = std::time::Instant::now();
        loop {
            steam.poll(&ctx, true);
            assert!(steam.download_errors(Some(&job)).is_empty());
            if last.elapsed() > Duration::from_secs(5) {
                println!("{} after {:?}", job.status(), start.elapsed());
                last = std::time::Instant::now();
            }
            match job.result.try_recv() {
                Ok(r) => {
                    let ready = r.map_err(anyhow::Error::msg)?;
                    assert_eq!(ready.folders.len(), mods.len());
                    let expected = format!(
                        "-mod={}",
                        mods.iter()
                            .map(|m| m.1.as_str())
                            .collect::<Vec<_>>()
                            .join(";")
                    );
                    let actual = if let Some(file) = ready.args[0].strip_prefix("-par=") {
                        std::fs::read_to_string(file)?.trim_end().to_owned()
                    } else {
                        ready.args[0].clone()
                    };
                    assert_eq!(actual, expected);
                    if std::env::var_os("DAYZ_TEST_SAVE_VERIFIED").is_some() {
                        if let Some((row, req)) = &snapshot {
                            super::super::review::remember(row, req)?;
                            println!("Saved verified server load order after Steam checks");
                        }
                    }
                    println!("{} installed subscriptions, Steam checks, manifest verification and exact argument order passed in {:?}",mods.len(),start.elapsed());
                    return Ok(());
                }
                Err(mpsc::TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(1)),
                Err(_) => anyhow::bail!("Worker failed"),
            }
            anyhow::ensure!(start.elapsed() < Duration::from_secs(240), "Timed out");
        }
    }
    #[test]
    #[ignore = "Measure warm Join after speculative prewarm_versions (simulates Review -> Join)."]
    fn prewarmed_mod_gate() -> anyhow::Result<()> {
        let mut steam = Steam::default();
        let client = steam.connect().map_err(anyhow::Error::msg)?;
        let ctx = egui::Context::default();
        let game = crate::locator::GamePaths::locate()?.game_dir;
        let ugc = client.ugc();
        let mut mods: Vec<_> = ugc
            .subscribed_items(false)
            .into_iter()
            .filter(|id| {
                ugc.item_state(*id)
                    == steamworks::ItemState::INSTALLED | steamworks::ItemState::SUBSCRIBED
            })
            .filter_map(|id| ugc.item_install_info(id).map(|info| (id.0, info.folder)))
            .collect();
        mods.sort_by_key(|m| m.0);
        anyhow::ensure!(!mods.is_empty(), "No installed subscriptions");
        let raw_ids: Vec<u64> = mods.iter().map(|m| m.0).collect();
        crate::preflight::prewarm_versions(&client, raw_ids);
        // Pump callbacks for ~600ms as if the user glanced at the Review dialog.
        let warm_start = std::time::Instant::now();
        while warm_start.elapsed() < Duration::from_millis(600) {
            steam.poll(&ctx, true);
            std::thread::sleep(Duration::from_millis(2));
        }
        let ids = mods.iter().map(|m| presets::AddonId::Steam(m.0)).collect();
        let start = std::time::Instant::now();
        let job = crate::preflight::Job::start(Some(client), game, vec![], ids, vec![], None)?;
        loop {
            steam.poll(&ctx, true);
            if let Ok(r) = job.result.try_recv() {
                let ready = r.map_err(anyhow::Error::msg)?;
                assert_eq!(ready.folders.len(), mods.len());
                println!(
                    "Pre-warmed {} installed subscriptions passed Join check in {:?}",
                    mods.len(),
                    start.elapsed()
                );
                return Ok(());
            }
            anyhow::ensure!(start.elapsed() < Duration::from_secs(30), "Timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    #[test]
    #[ignore = "Requires a signed-in Steam client with DayZ. Read-only list request."]
    fn live_steam_lists() {
        let mut steam = Steam::default();
        let client = steam.connect().expect("Steam client");
        let (tx, rx) = mpsc::channel();
        let ctx = egui::Context::default();
        println!(
            "Installed client subscriptions: {}",
            client.ugc().subscribed_items(false).len()
        );
        for list in [
            ServerList::Recent,
            ServerList::Friends,
            ServerList::Lan,
            ServerList::Official,
            ServerList::Community,
        ] {
            steam.generation += 1;
            steam
                .request(list, tx.clone(), None, NetworkSpeed::Fast, Vec::new())
                .expect("start Steam server list");
            let deadline = std::time::Instant::now() + Duration::from_secs(360);
            let mut count = 0;
            'events: loop {
                steam.poll(&ctx, true);
                for ev in rx.try_iter() {
                    match ev {
                        GuiEvent::ListRow(g, row) if g == steam.generation => {
                            if list == ServerList::Official {
                                assert!(row.official_candidate())
                            }
                            if list.public() {
                                assert!(row.display_name().is_some());
                            }
                            assert!(!row.ip.is_empty() && row.port > 0);
                            count += 1;
                            if count % 2000 == 0 {
                                println!("received {count}");
                            }
                        }
                        GuiEvent::ListFinished(g, status) if g == steam.generation => {
                            if matches!(list, ServerList::Official | ServerList::Community) {
                                assert!(count > 0, "no live results");
                            }
                            println!("{list:?} {status}: {count} responses");
                            break 'events;
                        }
                        _ => {}
                    }
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "{list:?} timed out, {count} results"
                );
                std::thread::sleep(Duration::from_millis(32));
            }
        }
    }
}
