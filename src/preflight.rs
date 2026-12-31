//! Shared gate for GUI, server joins and headless launches. The UI pumps Steam
//! callbacks. All Workshop waits and file reads happen off the render thread.
use crate::{
    integrity::{self, Item},
    presets::AddonId,
};
use anyhow::{bail, ensure, Context, Result};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};
use steamworks::{Client, ItemState, PublishedFileId};

pub type Event = (u64, Result<(), String>);
#[derive(Default)]
struct Progress {
    ready: AtomicUsize,
    verified: AtomicUsize,
    cancel: AtomicBool,
    repairing: AtomicUsize,
    retrying: AtomicUsize,
}
pub struct Prepared {
    pub args: Vec<String>,
    pub folders: HashMap<u64, String>,
    pub workshop_order: Option<Vec<u64>>,
}
pub struct Job {
    pub events: mpsc::Sender<Event>,
    pub result: mpsc::Receiver<Result<Prepared, String>>,
    progress: Arc<Progress>,
    total: usize,
    started: Instant,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Relaxed);
    }
}
impl Job {
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }
    pub fn status(&self) -> String {
        let retrying = self.progress.retrying.load(Relaxed);
        if retrying > 0 {
            return format!(
                "Retrying {retrying} Workshop download(s) · {}/{} ready",
                self.progress.ready.load(Relaxed),
                self.total
            );
        }
        let repairing = self.progress.repairing.load(Relaxed);
        if repairing > 0 {
            return format!(
                "Repairing {repairing} Workshop items · {} of {} verified",
                self.progress.verified.load(Relaxed),
                self.total
            );
        }
        let ready = self.progress.ready.load(Relaxed);
        if ready < self.total {
            format!(
                "Preparing mods · {ready}/{} ready · {} verified",
                self.total,
                self.progress.verified.load(Relaxed)
            )
        } else {
            format!(
                "Verifying mods · {}/{} checked",
                self.progress.verified.load(Relaxed),
                self.total
            )
        }
    }
    pub fn start(
        client: Option<Client>,
        game: PathBuf,
        args: Vec<String>,
        selection: Vec<AddonId>,
        subscriptions: Vec<u64>,
        wake: Option<eframe::egui::Context>,
    ) -> Result<Self> {
        let (events, rx) = mpsc::channel();
        let (tx, result) = mpsc::channel();
        let progress = Arc::new(Progress::default());
        let state = progress.clone();
        let total = selection.len();
        std::thread::Builder::new()
            .name("DayZ mod preflight".into())
            .spawn(move || {
                let r = prepare(client, &game, args, selection, &subscriptions, rx, &state);
                let _ = tx.send(r.map_err(|e| format!("{e:#}")));
                if let Some(ctx) = wake {
                    ctx.request_repaint();
                }
            })?;
        Ok(Self {
            events,
            result,
            progress,
            total,
            started: Instant::now(),
        })
    }
}
fn workshop_id(path: &Path) -> Option<u64> {
    let root = path.parent()?;
    if root.file_name()? != "221100" || !root.parent()?.file_name()?.eq_ignore_ascii_case("content")
    {
        return None;
    }
    path.file_name()?.to_str()?.parse().ok()
}
// A raw -mod selection goes through the same gate as one from the Mods page.
pub fn selection(
    args: &mut Vec<String>,
    mut selected: Vec<AddonId>,
    game: &Path,
) -> Result<Vec<AddonId>> {
    let mut raw = vec![];
    let mut expanded = Vec::new();
    for arg in args.drain(..) {
        let (k, p) = arg.split_once('=').unwrap_or((&arg, ""));
        if k.eq_ignore_ascii_case("-par") {
            let text = std::fs::read_to_string(game.join(p))
                .context("Cannot read launch parameter file")?;
            for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
                if line.is_empty() || line.starts_with("//") {
                    continue;
                }
                let line = line
                    .strip_prefix('"')
                    .and_then(|l| l.strip_suffix('"'))
                    .unwrap_or(line);
                ensure!(line.starts_with('-') && !line.split('=').next().unwrap().eq_ignore_ascii_case("-par") && !line.contains('"'),"Use one option per line in a plain text parameter file. Nested files and directives are unsupported.");
                expanded.push(line.to_owned());
            }
        } else {
            expanded.push(arg)
        }
    }
    *args = expanded;
    for arg in args.iter() {
        let (k, data) = arg.split_once('=').unwrap_or((arg, ""));
        if k.eq_ignore_ascii_case("-mod") {
            for path in data.split(';').map(str::trim).filter(|p| !p.is_empty()) {
                raw.push(AddonId::Local(path.into()));
            }
        }
    }
    args.retain(|a| !a.split('=').next().unwrap().eq_ignore_ascii_case("-mod"));
    if selected.is_empty() {
        selected = raw;
    }
    let mut seen = HashSet::new();
    let mut out = vec![];
    for mut id in selected {
        if let AddonId::Local(p) = &id {
            ensure!(
                !p.trim().is_empty() && !p.contains(['\0', '\n', '\r', ';', '"']),
                "Invalid local mod path"
            );
            let folder = game.join(p);
            if let Some(i) =
                workshop_id(&folder).or_else(|| workshop_id(&folder.canonicalize().ok()?))
            {
                id = AddonId::Steam(i);
            }
        }
        ensure!(id != AddonId::Steam(0), "Invalid Workshop ID 0");
        if seen.insert(id.to_token().to_ascii_lowercase()) {
            out.push(id)
        }
    }
    Ok(out)
}
fn full_check() -> bool {
    std::env::var_os("DAYZ_LAUNCHER_FULL_VERIFY").as_deref() == Some(std::ffi::OsStr::new("1"))
}
fn current(state: ItemState) -> bool {
    state.contains(ItemState::INSTALLED)
        && !state.intersects(
            ItemState::DOWNLOADING | ItemState::NEEDS_UPDATE | ItemState::DOWNLOAD_PENDING,
        )
}

fn transient_retry_delay(err: &str, attempt: u8) -> Option<Duration> {
    if attempt >= 3 {
        return None;
    }
    let lower = err.to_ascii_lowercase();
    for permanent in [
        "accessdenied",
        "banned",
        "insufficientprivilege",
        "notloggedon",
        "diskfull",
        "nodiskspace",
        "invalidparam",
        "contentversion",
        "accountdisabled",
    ] {
        if lower.contains(permanent) {
            return None;
        }
    }
    let secs = match attempt {
        0 => 3,
        1 => 6,
        _ => 12,
    };
    Some(Duration::from_secs(secs))
}

fn is_ready_installed(
    ugc: &steamworks::UGC,
    id: u64,
    live_ts: Option<u32>,
) -> Option<(u32, u64, String)> {
    let file = PublishedFileId(id);
    if !current(ugc.item_state(file)) {
        return None;
    }
    let info = ugc.item_install_info(file)?;
    if info.timestamp == 0
        || workshop_id(Path::new(&info.folder)) != Some(id)
        || !Path::new(&info.folder).join("addons").is_dir()
    {
        return None;
    }
    if live_ts.is_some_and(|live| info.timestamp < live) {
        return None;
    }
    Some((info.timestamp, info.size_on_disk, info.folder))
}

fn wait_for_install_settle(
    ugc: &steamworks::UGC,
    id: u64,
    live_ts: Option<u32>,
    cancel: &AtomicBool,
) -> Option<(u32, u64, String)> {
    let start = Instant::now();
    loop {
        if cancel.load(Relaxed) {
            return None;
        }
        if let Some(ready) = is_ready_installed(ugc, id, live_ts) {
            return Some(ready);
        }
        if start.elapsed() >= Duration::from_secs(20) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
// Only an approved server setup can request new subscriptions.
fn subscribe(client: Option<&Client>, ids: &[u64], progress: &Progress) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let ugc = client.context("Steam unavailable")?.ugc();
    let (tx, rx) = mpsc::channel();
    for chunk in ids.chunks(8) {
        let mut waiting = 0;
        for &id in chunk {
            ensure!(!progress.cancel.load(Relaxed), "Cancelled");
            if ugc
                .item_state(PublishedFileId(id))
                .contains(ItemState::SUBSCRIBED)
            {
                continue;
            }
            let tx = tx.clone();
            ugc.subscribe_item(PublishedFileId(id), move |result| {
                let _ = tx.send((id, result));
            });
            waiting += 1;
        }
        let start = Instant::now();
        while waiting > 0 {
            ensure!(!progress.cancel.load(Relaxed), "Cancelled");
            ensure!(
                start.elapsed() < Duration::from_secs(90),
                "Steam subscription timed out"
            );
            if let Ok((id, result)) = rx.recv_timeout(Duration::from_millis(100)) {
                result.with_context(|| format!("Could not subscribe to {id}"))?;
                waiting -= 1;
            }
        }
    }
    Ok(())
}
// A fresh details query lets current subscriptions share a Steam round trip.
// Launches all 50-item batches concurrently and polls at 2ms cadence.
// Missing, private, cached, stale or incomplete responses take DownloadItem.
fn live_versions(client: &Client, ids: &[u64], cancel: &AtomicBool) -> Result<HashMap<u64, u32>> {
    let mut versions = HashMap::with_capacity(ids.len());
    if ids.is_empty() {
        return Ok(versions);
    }
    let ugc = client.ugc();
    let (tx, rx) = mpsc::channel();
    let mut remaining = 0;
    for group in ids.chunks(50) {
        ensure!(!cancel.load(Relaxed), "Cancelled");
        let Ok(query) = ugc.query_items(group.iter().copied().map(PublishedFileId).collect())
        else {
            continue;
        };
        let tx = tx.clone();
        query.set_allow_cached_response(0).fetch(move |reply| {
            let mut rows = vec![];
            if let Ok(page) = reply {
                if !page.was_cached() {
                    for i in 0..page.returned_results() {
                        if let Some(row) = page.get(i) {
                            if row.consumer_app_id == Some(steamworks::AppId(221100))
                                && !row.banned
                                && row.file_type == steamworks::FileType::Community
                                && !row.title.trim().is_empty()
                                && row.time_updated != 0
                            {
                                rows.push((row.published_file_id.0, row.time_updated));
                            }
                        }
                    }
                }
            }
            let _ = tx.send(rows);
        });
        remaining += 1;
    }
    drop(tx);
    let start = Instant::now();
    while remaining > 0 && start.elapsed() < Duration::from_secs(6) {
        ensure!(!cancel.load(Relaxed), "Cancelled");
        match rx.recv_timeout(Duration::from_millis(2)) {
            Ok(rows) => {
                versions.extend(rows);
                remaining -= 1;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(_) => {}
        }
    }
    Ok(versions)
}

/// Short-lived (60s) cache of live Steam `time_updated` values from speculative
/// review pre-warms. Never bypasses live `item_state`, `item_install_info`, USN,
/// or manifest checks on Join.
const SPECULATIVE_TTL: Duration = Duration::from_secs(60);

fn speculative_cache() -> &'static std::sync::Mutex<HashMap<u64, (Instant, u32)>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<HashMap<u64, (Instant, u32)>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

pub fn prewarm_versions(client: &Client, ids: Vec<u64>) {
    if ids.is_empty() || full_check() {
        return;
    }
    let client = client.clone();
    std::thread::Builder::new()
        .name("speculative-versions".into())
        .spawn(move || {
            crate::winproc::set_below_normal_priority();
            let cancel = AtomicBool::new(false);
            if let Ok(rows) = live_versions(&client, &ids, &cancel) {
                let now = Instant::now();
                let mut cache = speculative_cache().lock().unwrap();
                cache.retain(|_, (t, _)| now.duration_since(*t) < SPECULATIVE_TTL);
                for (id, ts) in rows {
                    cache.insert(id, (now, ts));
                }
            }
        })
        .ok();
}

fn take_fresh_versions(ids: &[u64]) -> (HashMap<u64, u32>, Vec<u64>) {
    let now = Instant::now();
    let mut cache = speculative_cache().lock().unwrap();
    cache.retain(|_, (t, _)| now.duration_since(*t) < SPECULATIVE_TTL);
    let mut known = HashMap::with_capacity(ids.len());
    let mut missing = Vec::new();
    for &id in ids {
        if let Some(&(_, ts)) = cache.get(&id) {
            known.insert(id, ts);
        } else {
            missing.push(id);
        }
    }
    (known, missing)
}

// Do not partially subscribe to a server list when Steam cannot identify
// another required item. Reuse the version query already needed for preflight.
fn check_subscriptions(
    ids: &[u64],
    subscriptions: &[u64],
    versions: &HashMap<u64, u32>,
) -> Result<()> {
    let selected: HashSet<_> = ids.iter().copied().collect();
    ensure!(
        subscriptions.iter().all(|id| selected.contains(id)),
        "Server selection changed. Review the mod list again."
    );
    for id in ids {
        ensure!(
            versions.contains_key(id),
            "Steam could not verify Workshop item {id}. Setup stopped. Retry the server list."
        );
    }
    Ok(())
}

fn confirmed(state: ItemState, live: Option<u32>, timestamp: u32) -> bool {
    current(state)
        && state.contains(ItemState::SUBSCRIBED)
        && timestamp != 0
        && live == Some(timestamp)
}

fn repair_batch(
    error: &anyhow::Error,
    attempted: &HashSet<u64>,
    cancelled: bool,
) -> Option<HashSet<u64>> {
    if cancelled || !attempted.is_empty() {
        return None;
    }
    let damaged = error.downcast_ref::<integrity::FailedWorkshop>()?;
    (!damaged.0.is_empty()).then(|| damaged.0.iter().copied().collect())
}

fn prepare(
    client: Option<Client>,
    game: &Path,
    args: Vec<String>,
    selection: Vec<AddonId>,
    subscriptions: &[u64],
    events: mpsc::Receiver<Event>,
    progress: &Progress,
) -> Result<Prepared> {
    let start = Instant::now();
    let mut folders = HashMap::new();
    let mut stamps = HashMap::new();
    let force = full_check();
    let joining = args.iter().any(|arg| {
        arg.split('=')
            .next()
            .is_some_and(|key| key.eq_ignore_ascii_case("-connect"))
    });
    let mut repair = HashSet::new();
    let mut deferred_verify: Vec<(u64, String)> = Vec::new();
    loop {
        deferred_verify.clear();
        let checked = integrity::verify(
            selection.len(),
            &progress.cancel,
            &progress.verified,
            force,
            |push| {
                for m in &selection {
                    if let AddonId::Local(path) = m {
                        push(Item {
                            folder: game.join(path),
                            workshop: None,
                        })?;
                    }
                }
                let mut queue = selection
                    .iter()
                    .filter_map(|m| {
                        if let AddonId::Steam(id) = m {
                            Some(*id)
                        } else {
                            None
                        }
                    })
                    .peekable();
                progress.ready.store(
                    selection
                        .iter()
                        .filter(|m| matches!(m, AddonId::Local(_)))
                        .count(),
                    Relaxed,
                );
                if queue.peek().is_some() {
                    let client = client
                        .as_ref()
                        .context("Steam is required to prepare Workshop mods")?;
                    let ugc = client.ugc();
                    let ids: Vec<_> = queue.collect();
                    let (mut versions, missing_versions) =
                        if force && subscriptions.is_empty() && !joining {
                            (HashMap::new(), Vec::new())
                        } else if !force && repair.is_empty() {
                            take_fresh_versions(&ids)
                        } else {
                            (HashMap::new(), ids.clone())
                        };
                    // Fire Steam's live version query FIRST so the network round trip
                    // overlaps local item_install_info, manifest decode, and USN checks.
                    let mut pre_verified = HashMap::<u64, (u32, u64, String)>::new();
                    let net_res = std::thread::scope(|scope| -> Result<HashMap<u64, u32>> {
                        let query_handle = (!missing_versions.is_empty()).then(|| {
                            scope.spawn(|| {
                                live_versions(client, &missing_versions, &progress.cancel)
                            })
                        });
                        let local_res = (|| -> Result<()> {
                            if !force && repair.is_empty() {
                                for &id in &ids {
                                    let file = PublishedFileId(id);
                                    let state = ugc.item_state(file);
                                    if current(state) && state.contains(ItemState::SUBSCRIBED) {
                                        if let Some(info) = ugc.item_install_info(file) {
                                            if info.timestamp != 0
                                                && workshop_id(Path::new(&info.folder)) == Some(id)
                                                && Path::new(&info.folder).join("addons").is_dir()
                                            {
                                                push(Item {
                                                    folder: PathBuf::from(&info.folder),
                                                    workshop: Some(id),
                                                })?;
                                                pre_verified.insert(
                                                    id,
                                                    (
                                                        info.timestamp,
                                                        info.size_on_disk,
                                                        info.folder,
                                                    ),
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                            Ok(())
                        })();
                        if let Err(e) = local_res {
                            progress.cancel.store(true, Relaxed);
                            if let Some(h) = query_handle {
                                let _ = h.join();
                            }
                            return Err(e);
                        }
                        match query_handle {
                            Some(h) => h
                                .join()
                                .map_err(|_| anyhow::anyhow!("Steam version query failed"))?,
                            None => Ok(HashMap::new()),
                        }
                    })?;
                    versions.extend(net_res);
                    if joining || !subscriptions.is_empty() {
                        check_subscriptions(&ids, subscriptions, &versions)?;
                        if repair.is_empty() {
                            subscribe(Some(client), subscriptions, progress)?;
                        }
                    }
                    let mut downloads = Vec::new();
                    let mut ready = Vec::new();
                    let mut stale_pre = HashSet::new();
                    #[cfg(test)]
                    let mut pre_matched = 0usize;
                    for id in ids {
                        let file = PublishedFileId(id);
                        let state = ugc.item_state(file);
                        if let Some((ts, size, folder)) = pre_verified.remove(&id) {
                            if confirmed(state, versions.get(&id).copied(), ts) {
                                stamps.insert(id, (ts, size));
                                folders.insert(id, folder);
                                progress.ready.fetch_add(1, Relaxed);
                                #[cfg(test)]
                                {
                                    pre_matched += 1;
                                }
                                continue;
                            }
                            stale_pre.insert(id);
                        }
                        if !force
                            && !repair.contains(&id)
                            && current(state)
                            && versions.contains_key(&id)
                        {
                            if let Some(info) = ugc.item_install_info(file) {
                                if confirmed(state, versions.get(&id).copied(), info.timestamp)
                                    && workshop_id(Path::new(&info.folder)) == Some(id)
                                    && Path::new(&info.folder).join("addons").is_dir()
                                {
                                    ready.push((
                                        id,
                                        info.size_on_disk,
                                        info.timestamp,
                                        info.folder,
                                    ));
                                    continue;
                                }
                            }
                        }
                        downloads.push(id);
                    }
                    #[cfg(test)]
                    println!(
                    "Steam version check {:?}, {} live records, {} matched, {} download requests",
                    start.elapsed(),
                    versions.len(),
                    pre_matched + ready.len(),
                    downloads.len()
                );
                    let mut queue = downloads.into_iter().peekable();
                    let mut pending: HashMap<u64, Instant> = HashMap::new();
                    let mut retry_counts: HashMap<u64, u8> = HashMap::new();
                    let mut delayed_retries: Vec<(Instant, u64)> = Vec::new();
                    let mut queue_tail: std::collections::VecDeque<u64> =
                        std::collections::VecDeque::new();
                    // Start the largest packages first, then reconstruct load order below.
                    ready.sort_unstable_by_key(|(_, size, _, _)| std::cmp::Reverse(*size));
                    let mut ready = ready.into_iter().peekable();
                    let mut last = Instant::now();
                    let mut last_progress = (0u64, 0u64);
                    let mut check = Instant::now();
                    let mut kicked_idle = false;
                    while ready.peek().is_some()
                        || queue.peek().is_some()
                        || !queue_tail.is_empty()
                        || !pending.is_empty()
                        || !delayed_retries.is_empty()
                    {
                        ensure!(!progress.cancel.load(Relaxed), "Cancelled");
                        ensure!(
                            client.user().logged_on(),
                            "Steam went offline. Reconnect and retry."
                        );
                        let now = Instant::now();
                        let mut i = 0;
                        while i < delayed_retries.len() {
                            if delayed_retries[i].0 <= now {
                                let (_, rid) = delayed_retries.swap_remove(i);
                                if !repair.contains(&rid) {
                                    if let Some((ts, size, folder)) =
                                        is_ready_installed(&ugc, rid, versions.get(&rid).copied())
                                    {
                                        stamps.insert(rid, (ts, size));
                                        push(Item {
                                            folder: PathBuf::from(&folder),
                                            workshop: Some(rid),
                                        })?;
                                        folders.insert(rid, folder);
                                        progress.ready.fetch_add(1, Relaxed);
                                        last = Instant::now();
                                        continue;
                                    }
                                }
                                queue_tail.push_back(rid);
                            } else {
                                i += 1;
                            }
                        }
                        progress.retrying.store(delayed_retries.len(), Relaxed);
                        // Smaller concurrency window reduces Steam queue churn on multi-GB mods.
                        while pending.len() < 4 {
                            let Some(id) = queue_tail.pop_front().or_else(|| queue.next()) else {
                                break;
                            };
                            if !repair.contains(&id) {
                                if let Some((ts, size, folder)) =
                                    is_ready_installed(&ugc, id, versions.get(&id).copied())
                                {
                                    stamps.insert(id, (ts, size));
                                    push(Item {
                                        folder: PathBuf::from(&folder),
                                        workshop: Some(id),
                                    })?;
                                    folders.insert(id, folder);
                                    progress.ready.fetch_add(1, Relaxed);
                                    last = Instant::now();
                                    continue;
                                }
                            }
                            ensure!(
                                ugc.download_item(PublishedFileId(id), false),
                                "Steam declined Workshop item {id}. Check the item and retry."
                            );
                            pending.insert(id, Instant::now());
                        }
                        if let Some((id, size, time, folder)) = ready.next() {
                            stamps.insert(id, (time, size));
                            push(Item {
                                folder: PathBuf::from(&folder),
                                workshop: Some(id),
                            })?;
                            folders.insert(id, folder);
                            progress.ready.fetch_add(1, Relaxed);
                            last = Instant::now();
                            continue;
                        }
                        match events.recv_timeout(Duration::from_millis(100)) {
                            Ok((id, result)) if pending.remove(&id).is_some() => {
                                if let Err(e) = result {
                                    let attempt = retry_counts.get(&id).copied().unwrap_or(0);
                                    if let Some(delay) = transient_retry_delay(&e, attempt) {
                                        retry_counts.insert(id, attempt + 1);
                                        tracing::warn!(
                                            "Transient Steam download error for {id} ({e}); retrying in {delay:?} (attempt {}/3)",
                                            attempt + 1
                                        );
                                        delayed_retries.push((Instant::now() + delay, id));
                                        progress.retrying.store(delayed_retries.len(), Relaxed);
                                        last = Instant::now();
                                        kicked_idle = false;
                                        continue;
                                    }
                                    bail!("Steam failed to download {id} ({e})");
                                }
                                let settled = wait_for_install_settle(
                                    &ugc,
                                    id,
                                    versions.get(&id).copied(),
                                    &progress.cancel,
                                );
                                let Some((ts, size, folder)) = settled else {
                                    let attempt = retry_counts.get(&id).copied().unwrap_or(0);
                                    if attempt < 3 {
                                        retry_counts.insert(id, attempt + 1);
                                        let delay = Duration::from_secs(match attempt {
                                            0 => 3,
                                            1 => 6,
                                            _ => 12,
                                        });
                                        tracing::warn!(
                                            "Workshop item {id} reported done before Steam finished committing; retrying in {delay:?} (attempt {}/3)",
                                            attempt + 1
                                        );
                                        delayed_retries.push((Instant::now() + delay, id));
                                        progress.retrying.store(delayed_retries.len(), Relaxed);
                                        last = Instant::now();
                                        continue;
                                    }
                                    bail!(
                                        "Steam still has not finished committing Workshop item {id}. Wait for Steam to finish and retry."
                                    );
                                };
                                stamps.insert(id, (ts, size));
                                if stale_pre.contains(&id) {
                                    deferred_verify.push((id, folder.clone()));
                                } else {
                                    push(Item {
                                        folder: PathBuf::from(&folder),
                                        workshop: Some(id),
                                    })?;
                                }
                                folders.insert(id, folder);
                                progress.ready.fetch_add(1, Relaxed);
                                last = Instant::now();
                                kicked_idle = false;
                            }
                            Err(mpsc::RecvTimeoutError::Disconnected) => {
                                bail!("Steam callback channel closed")
                            }
                            _ => {}
                        }
                        if check.elapsed() > Duration::from_secs(2) {
                            check = Instant::now();
                            // Recover missed/early callbacks if Steam already finished committing.
                            let completed_ids: Vec<(u64, u32, u64, String)> = pending
                                .iter()
                                .filter(|(id, queued_at)| {
                                    !repair.contains(*id)
                                        && queued_at.elapsed() >= Duration::from_secs(3)
                                })
                                .filter_map(|(&id, _)| {
                                    is_ready_installed(&ugc, id, versions.get(&id).copied())
                                        .map(|(ts, size, folder)| (id, ts, size, folder))
                                })
                                .collect();
                            for (id, ts, size, folder) in completed_ids {
                                pending.remove(&id);
                                stamps.insert(id, (ts, size));
                                if stale_pre.contains(&id) {
                                    deferred_verify.push((id, folder.clone()));
                                } else {
                                    push(Item {
                                        folder: PathBuf::from(&folder),
                                        workshop: Some(id),
                                    })?;
                                }
                                folders.insert(id, folder);
                                progress.ready.fetch_add(1, Relaxed);
                                last = check;
                                kicked_idle = false;
                            }
                            let mut sum_dl = 0u64;
                            let mut sum_tot = 0u64;
                            let mut any_active = false;
                            for &id in pending.keys() {
                                let file = PublishedFileId(id);
                                if ugc
                                    .item_state(file)
                                    .intersects(ItemState::DOWNLOADING | ItemState::DOWNLOAD_PENDING)
                                {
                                    any_active = true;
                                }
                                if let Some((d, t)) = ugc.item_download_info(file) {
                                    sum_dl = sum_dl.saturating_add(d);
                                    sum_tot = sum_tot.saturating_add(t);
                                }
                            }
                            if (sum_dl, sum_tot) != last_progress {
                                last_progress = (sum_dl, sum_tot);
                                last = check;
                                kicked_idle = false;
                            }
                            if !any_active
                                && delayed_retries.is_empty()
                                && !pending.is_empty()
                                && !kicked_idle
                                && last.elapsed() >= Duration::from_secs(60)
                            {
                                kicked_idle = true;
                                for &id in pending.keys() {
                                    let _ = ugc.download_item(PublishedFileId(id), false);
                                }
                            }
                            let stall_limit = if any_active {
                                Duration::from_secs(900)
                            } else {
                                Duration::from_secs(300)
                            };
                            ensure!(
                                last.elapsed() < stall_limit,
                                "Workshop downloads stalled. Check the Steam download queue and retry."
                            );
                        }
                    }
                    progress.retrying.store(0, Relaxed);
                }
                Ok(())
            },
        );
        match checked {
            Ok(()) => {
                if !deferred_verify.is_empty() {
                    let extra_done = AtomicUsize::new(0);
                    let extra_count = deferred_verify.len();
                    let extra_res = integrity::verify(
                        extra_count,
                        &progress.cancel,
                        &extra_done,
                        true,
                        |push| {
                            for (id, folder) in &deferred_verify {
                                push(Item {
                                    folder: PathBuf::from(folder),
                                    workshop: Some(*id),
                                })?;
                            }
                            Ok(())
                        },
                    );
                    if let Err(error) = extra_res {
                        let Some(affected) =
                            repair_batch(&error, &repair, progress.cancel.load(Relaxed))
                        else {
                            return Err(error);
                        };
                        repair = affected;
                        progress.repairing.store(repair.len(), Relaxed);
                        progress.verified.store(0, Relaxed);
                        folders.clear();
                        stamps.clear();
                        continue;
                    }
                }
                break;
            }
            Err(error) => {
                let Some(affected) = repair_batch(&error, &repair, progress.cancel.load(Relaxed))
                else {
                    return Err(error);
                };
                tracing::warn!(
                    "Requesting a Steam repair for {} Workshop items: {error:#}",
                    affected.len()
                );
                repair = affected;
                progress.repairing.store(repair.len(), Relaxed);
                progress.verified.store(0, Relaxed);
                folders.clear();
                stamps.clear();
            }
        }
    }
    let workshop_order = selection
        .iter()
        .map(|m| match m {
            AddonId::Steam(id) => Some(*id),
            AddonId::Local(_) => None,
        })
        .collect();
    let paths = selection
        .into_iter()
        .map(|m| match m {
            AddonId::Steam(id) => folders.get(&id).cloned().context("Missing download result"),
            AddonId::Local(path) => Ok(path),
        })
        .collect::<Result<Vec<_>>>()?;
    if let Some(client) = client {
        let ugc = client.ugc();
        for (id, stamp) in stamps {
            let file = PublishedFileId(id);
            let wait_start = Instant::now();
            while !current(ugc.item_state(file)) && wait_start.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(100));
            }
            ensure!(
                current(ugc.item_state(file))
                    && ugc.item_install_info(file).is_some_and(
                        |i| i.folder == folders[&id] && (i.timestamp, i.size_on_disk) == stamp
                    ),
                "Steam changed {id} during verification. Retry."
            );
        }
    }
    let args = arguments(
        args,
        &paths,
        &crate::gui::session::path("launch").context("Missing LocalAppData")?,
    )?;
    tracing::info!("Mod checks complete in {:?}", start.elapsed());
    Ok(Prepared {
        args,
        folders,
        workshop_order,
    })
}

pub fn arguments(mut args: Vec<String>, paths: &[String], dir: &Path) -> Result<Vec<String>> {
    ensure!(
        !args.iter().any(|a| a.contains('\0')),
        "Invalid launch argument"
    );
    if !paths.is_empty() {
        ensure!(
            !paths
                .iter()
                .any(|p| p.contains([';', '\0', '\n', '\r', '"'])),
            "Invalid mod path"
        );
        args.insert(0, format!("-mod={}", paths.join(";")));
        if crate::params::join(&args).encode_utf16().count() > 30_000 {
            // Keep passwords and connection details off disk.
            std::fs::create_dir_all(dir)?;
            let file = dir.join(format!("mods-{}.txt", std::process::id()));
            let tmp = file.with_extension("tmp");
            std::fs::write(&tmp, format!("{}\r\n", args[0]))?;
            std::fs::rename(tmp, &file)?;
            args[0] = format!("-par={}", file.display());
        }
    }
    ensure!(
        crate::params::join(&args).encode_utf16().count() <= 32500,
        "Non-mod launch arguments exceed the Windows command line limit."
    );
    Ok(args)
}

pub fn headless(game: &Path, mut args: Vec<String>) -> Result<Vec<String>> {
    let ids = selection(&mut args, vec![], game)?;
    if ids.is_empty() {
        return arguments(args, &[], game);
    }
    let client = if ids.iter().any(|m| matches!(m, AddonId::Steam(_))) {
        Some(Client::init_app(221100)?)
    } else {
        None
    };
    let (tx, rx) = mpsc::channel();
    let _handle = client.as_ref().map(|c| {
        c.register_callback(move |event: steamworks::DownloadItemResult| {
            if event.app_id.0 == 221100 {
                let _ = tx.send((
                    event.published_file_id.0,
                    event.error.map_or(Ok(()), |e| Err(format!("{e:?}"))),
                ));
            }
        })
    });
    let job = Job::start(client.clone(), game.into(), args, ids, vec![], None)?;
    loop {
        if let Some(c) = &client {
            c.run_callbacks();
        }
        for event in rx.try_iter() {
            let _ = job.events.send(event);
        }
        match job.result.recv_timeout(Duration::from_millis(2)) {
            Ok(Ok(prepared)) => return Ok(prepared.args),
            Ok(Err(e)) => bail!(e),
            Err(mpsc::RecvTimeoutError::Disconnected) => bail!("Verification worker closed"),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_failed_workshop_files_are_retried_once() {
        let failed =
            anyhow::anyhow!("Content mismatch").context(integrity::FailedWorkshop(vec![42, 51]));
        let batch = repair_batch(&failed, &HashSet::new(), false).unwrap();
        assert_eq!(batch, HashSet::from([42, 51]));
        assert!(repair_batch(&failed, &batch, false).is_none());
        assert!(repair_batch(&failed, &HashSet::new(), true).is_none());
        assert!(repair_batch(
            &anyhow::anyhow!("Missing local PBO"),
            &HashSet::new(),
            false
        )
        .is_none());
    }

    #[test]
    fn subscription_batch_requires_every_selected_workshop_item() {
        let versions = HashMap::from([(1, 42), (2, 43)]);
        assert!(check_subscriptions(&[1, 2], &[2], &versions).is_ok());
        assert!(check_subscriptions(&[1, 2, 3], &[2], &versions).is_err());
        assert!(check_subscriptions(&[1], &[2], &versions).is_err());
    }

    #[test]
    fn transient_download_errors_retry_with_backoff_and_permanent_fail_immediately() {
        assert_eq!(transient_retry_delay("Failure", 0), Some(Duration::from_secs(3)));
        assert_eq!(transient_retry_delay("Busy", 1), Some(Duration::from_secs(6)));
        assert_eq!(transient_retry_delay("Timeout", 2), Some(Duration::from_secs(12)));
        assert_eq!(transient_retry_delay("Failure", 3), None);
        for perm in [
            "AccessDenied",
            "Banned",
            "InsufficientPrivilege",
            "NotLoggedOn",
            "DiskFull",
            "NoDiskSpace",
            "InvalidParam",
            "ContentVersion",
            "AccountDisabled",
        ] {
            assert_eq!(transient_retry_delay(perm, 0), None, "expected no retry for {perm}");
        }
    }
    #[test]
    fn only_live_installed_subscriptions_can_skip_download() {
        let good = ItemState::INSTALLED | ItemState::SUBSCRIBED;
        assert!(confirmed(good, Some(123), 123));
        assert!(!confirmed(good, None, 123));
        assert!(!confirmed(good, Some(122), 123));
        assert!(!confirmed(good, Some(0), 0));
        for state in [
            ItemState::INSTALLED,
            ItemState::SUBSCRIBED,
            good | ItemState::DOWNLOADING,
            good | ItemState::NEEDS_UPDATE,
            good | ItemState::DOWNLOAD_PENDING,
        ] {
            assert!(!confirmed(state, Some(123), 123));
        }
    }
    #[test]
    fn updates_block_launch() {
        assert!(current(ItemState::INSTALLED | ItemState::SUBSCRIBED));
        for bad in [
            ItemState::DOWNLOADING,
            ItemState::DOWNLOAD_PENDING,
            ItemState::NEEDS_UPDATE,
        ] {
            assert!(!current(ItemState::INSTALLED | bad));
        }
        assert!(!current(ItemState::SUBSCRIBED));
    }
    #[test]
    fn huge_mod_list_is_passed_in_order_without_secrets() -> Result<()> {
        let root = std::env::temp_dir().join(format!("dayz-long-{}", std::process::id()));
        let paths: Vec<_> = (1..=10000)
            .map(|i| format!(r"C:\My Steam Library\steamapps\workshop\content\221100\{i}"))
            .collect();
        let args = arguments(vec!["-password=secret".into()], &paths, &root)?;
        assert_eq!(args.len(), 2);
        let file = args[0].strip_prefix("-par=").unwrap();
        let body = std::fs::read_to_string(file)?;
        assert_eq!(body, format!("-mod={}\r\n", paths.join(";")));
        assert!(!body.contains("secret"));
        println!(
            "{} paths, {} bytes of mod parameters, {} UTF-16 command units",
            paths.len(),
            body.len(),
            crate::params::join(&args).encode_utf16().count()
        );
        std::fs::remove_file(file)?;
        std::fs::remove_dir(root)?;
        Ok(())
    }
    #[test]
    fn parameter_file_cannot_skip_mod_checks() {
        let dir = std::env::temp_dir();
        let file = dir.join(format!("dayz-parameters-{}.txt", std::process::id()));
        std::fs::write(&file, "-mod=@nonexistent-dayz-folder\r\n-name=One Two\r\n").unwrap();
        assert!(headless(&dir, vec![format!("-par={}", file.display())]).is_err());
        std::fs::remove_file(file).unwrap();
    }
    #[test]
    fn missing_local_never_returns_launch_args() {
        let folder = std::env::temp_dir();
        assert!(headless(&folder, vec!["-mod=@nonexistent-check-dayz".into()]).is_err());
    }
    #[test]
    #[ignore = "Ask Steam to refresh already subscribed installed DayZ mods. No game launch."]
    fn installed_workshop_preflight() -> Result<()> {
        let game = crate::locator::GamePaths::locate()?.game_dir;
        let client = Client::init_app(221100)?;
        let ugc = client.ugc();
        let mut list: Vec<_> = ugc
            .subscribed_items(false)
            .into_iter()
            .filter(|id| current(ugc.item_state(*id)))
            .filter_map(|id| ugc.item_install_info(id))
            .collect();
        list.sort_by_key(|i| i.size_on_disk);
        ensure!(!list.is_empty(), "No subscribed DayZ mods installed");
        let paths: Vec<_> = list.iter().take(4).map(|i| i.folder.clone()).collect();
        let start = Instant::now();
        let args = headless(&game, vec![format!("-mod={}", paths.join(";"))])?;
        assert_eq!(args, [format!("-mod={}", paths.join(";"))]);
        println!("{} subscribed mods passed Steam callbacks, disk verification and ordered argument handoff in {:?}",paths.len(),start.elapsed());
        Ok(())
    }
}
