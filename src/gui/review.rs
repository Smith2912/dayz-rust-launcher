//! Read the selected server's advertised DayZ requirements. Never infer a
//! complete list from a timeout, an overflow flag, or just the "mod" tag.
use super::*;
use ssq::rules::{arma3::Arma3Rules, Rule};
use std::net::SocketAddrV4;
pub(super) mod join;
mod metadata;
mod overflow;
mod sources;
pub(super) use sources::{
    cached_card, discovery, local, previous_snapshot, remember, set_source, source, ServerCard,
};
#[derive(Clone, Debug)]
pub(super) struct Required {
    pub name: String,
    pub id: Option<u64>,
    pub local_path: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ModDiff {
    pub previous_checked: u64,
    pub added: Vec<u64>,
    pub removed: Vec<u64>,
    pub updated: Vec<u64>,
    pub reordered: bool,
}

impl ModDiff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.removed.is_empty()
            && self.updated.is_empty()
            && !self.reordered
    }
    pub fn summary(&self, now_secs: u64) -> String {
        let age_secs = now_secs.saturating_sub(self.previous_checked);
        let age = if age_secs < 3600 {
            format!("{}m ago", (age_secs / 60).max(1))
        } else if age_secs < 86_400 {
            format!("{}h ago", age_secs / 3600)
        } else {
            format!("{}d ago", age_secs / 86_400)
        };
        if self.is_empty() {
            return format!("Unchanged since last join ({age})");
        }
        let mut parts = Vec::new();
        if !self.added.is_empty() {
            parts.push(format!("+{} added", self.added.len()));
        }
        if !self.removed.is_empty() {
            parts.push(format!("-{} removed", self.removed.len()));
        }
        if !self.updated.is_empty() {
            parts.push(format!("{} updated", self.updated.len()));
        }
        if self.reordered {
            parts.push("reordered".to_owned());
        }
        format!("{} since {age}", parts.join(" · "))
    }
}

pub(super) fn compute_mod_diff(
    prev_ids: &[u64],
    prev_at: u64,
    current: &[Required],
    updated_set: &rustc_hash::FxHashSet<u64>,
) -> ModDiff {
    use rustc_hash::FxHashSet;
    let prev_set: FxHashSet<u64> = prev_ids.iter().copied().collect();
    let cur_ids: Vec<u64> = current.iter().filter_map(|m| m.id).collect();
    let cur_set: FxHashSet<u64> = cur_ids.iter().copied().collect();

    let added: Vec<u64> = cur_ids
        .iter()
        .copied()
        .filter(|id| !prev_set.contains(id))
        .collect();
    let removed: Vec<u64> = prev_ids
        .iter()
        .copied()
        .filter(|id| !cur_set.contains(id))
        .collect();
    let updated: Vec<u64> = cur_ids
        .iter()
        .copied()
        .filter(|id| prev_set.contains(id) && updated_set.contains(id))
        .collect();
    let prev_common: Vec<u64> = prev_ids
        .iter()
        .copied()
        .filter(|id| cur_set.contains(id))
        .collect();
    let cur_common: Vec<u64> = cur_ids
        .iter()
        .copied()
        .filter(|id| prev_set.contains(id))
        .collect();
    let reordered = prev_common != cur_common;

    ModDiff {
        previous_checked: prev_at,
        added,
        removed,
        updated,
        reordered,
    }
}

#[derive(Clone, Debug)]
pub(super) struct Requirements {
    pub items: std::sync::Arc<[Required]>,
    pub status: ListStatus,
    pub verified: bool,
    pub overflow: bool,
    pub minimum: Option<usize>,
    pub card: Option<sources::ServerCard>,
    pub diff: Option<ModDiff>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ListStatus {
    Complete,
    Confirmed,
    TailCut,
    Manifest {
        advertised: usize,
    },
    Recovered {
        advertised: usize,
    },
    Suggested {
        source: &'static str,
        advertised: usize,
    },
    HistoryOnly,
    ManifestUnavailable,
    ManifestConflict,
    SteamUnavailable {
        first: usize,
        count: usize,
    },
    // Every advertised Workshop ID is present. The server still warns
    // that it could have omitted entries before encoding the list.
    Advertised,
    Incomplete,
}

impl Requirements {
    pub fn ready(&self) -> bool {
        matches!(
            self.status,
            ListStatus::Complete
                | ListStatus::Confirmed
                | ListStatus::TailCut
                | ListStatus::Advertised
                | ListStatus::Suggested { .. }
                | ListStatus::Recovered { .. }
                | ListStatus::Manifest { .. }
        ) && (self.status != ListStatus::Advertised || !self.items.is_empty())
            && self
                .items
                .iter()
                .all(|m| m.id.is_some() || m.local_path.is_some())
    }
}

fn norm_mod_name(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('@')
        .trim()
        .to_ascii_lowercase()
}

/// Auto-match unpublished / local server mods (`id == None`) against discovered local mods.
pub(super) fn resolve_local_mods(req: &mut Requirements, mod_list: &[mods_page::ModEntry]) {
    let mut items: Vec<Required> = req.items.iter().cloned().collect();
    let mut changed = false;
    for item in &mut items {
        if item.id.is_some() || item.local_path.is_some() {
            continue;
        }
        let wanted = norm_mod_name(&item.name);
        if wanted.is_empty() {
            continue;
        }
        let local_hit = mod_list
            .iter()
            .filter(|m| m.steam_id.is_none() && !m.path.starts_with("steam:"))
            .find(|m| m.match_names().iter().any(|n| n == &wanted));
        let fallback_hit = local_hit.or_else(|| {
            mod_list
                .iter()
                .filter(|m| !m.path.starts_with("steam:"))
                .find(|m| m.match_names().iter().any(|n| n == &wanted))
        });
        if let Some(m) = fallback_hit {
            item.local_path = Some(m.path.clone());
            changed = true;
        }
    }
    if changed {
        req.items = items.into();
    }
    if req.status == ListStatus::Incomplete
        && !req.overflow
        && !req.items.is_empty()
        && req
            .items
            .iter()
            .all(|m| m.id.is_some() || m.local_path.is_some())
        && req.minimum.is_none_or(|min| req.items.len() >= min)
    {
        req.status = ListStatus::Complete;
    }
}
#[derive(Default)]
pub(super) struct Review {
    pub row: Option<ServerRow>,
    pub automatic: bool,
    pub target: Option<(String, u32, String)>,
    pub result: Option<Result<Requirements, String>>,
    pub confirm: bool,
    pub pending_subscriptions: Vec<u64>,
    pub imported: bool,
    pub editing_source: Option<String>,
    pub discovery: Option<discovery::Editor>,
    pub source_error: Option<String>,
    pub password: String,
    pub generation: u64,
    pub estimate: Option<super::telemetry::DownloadEstimate>,
    pub estimate_loading: bool,
}
fn endpoint(row: &ServerRow) -> Result<SocketAddrV4, String> {
    let ip = row
        .ip
        .parse::<std::net::Ipv4Addr>()
        .map_err(|_| "Invalid server IP")?;
    let port = row
        .query
        .parse::<std::net::SocketAddrV4>()
        .ok()
        .filter(|a| *a.ip() == ip && a.port() != 0)
        .map(|a| a.port())
        .or_else(|| u16::try_from(row.port).ok()?.checked_add(1))
        .ok_or("No query port")?;
    Ok(SocketAddrV4::new(ip, port))
}
fn query(endpoint: SocketAddrV4) -> Result<Vec<Rule>, String> {
    let client = ssq::Client::new(Duration::from_secs(4)).map_err(|e| e.to_string())?;
    client.rules(endpoint).map_err(|e| e.to_string())
}
// Background signature checks never fetch operator manifests.
fn official(row: &ServerRow) -> bool {
    endpoint(row)
        .and_then(query)
        .ok()
        .and_then(|rules| Arma3Rules::from_rules(&rules).ok())
        .and_then(|parsed| verify(row, &parsed))
        .unwrap_or(false)
}
// Keep the direct reply as the authority for positions, even after a
// manifest, saved list or peer report has supplied candidate IDs.
fn resolve_setup(
    row: &ServerRow,
    live: impl FnOnce() -> Result<Requirements, String>,
    client: Option<&steamworks::Client>,
    peers: impl FnOnce(&mut Requirements),
) -> Result<Requirements, String> {
    let mut direct = None;
    let mut result = sources::resolve(row, || {
        let reply = live()?;
        direct = Some(reply.clone());
        Ok(reply)
    })?;
    let Some(raw) = direct.filter(|r| r.items.iter().any(|m| m.id.is_none())) else {
        peers(&mut result);
        attach_diff_and_card(row, &mut result, client);
        return Ok(result);
    };
    if raw.verified
        || raw.minimum.is_none()
        || matches!(
            result.status,
            ListStatus::ManifestConflict | ListStatus::ManifestUnavailable
        )
    {
        attach_diff_and_card(row, &mut result, client);
        return Ok(result);
    }
    let Some(client) = client else { return Ok(raw) };
    // Prefer direct Steam evidence. Do not start a network lookup for a
    // resolved list or send anything when discovery is disabled.
    let pinned = matches!(result.status, ListStatus::Manifest { .. });
    let mut checked = metadata::finish(client, &raw, result);
    if checked.status == ListStatus::Incomplete && !pinned {
        let mut candidate = raw.clone();
        peers(&mut candidate);
        if candidate.ready() {
            checked = metadata::finish(client, &raw, candidate);
        }
    }
    attach_diff_and_card(row, &mut checked, Some(client));
    Ok(checked)
}

fn attach_diff_and_card(
    row: &ServerRow,
    req: &mut Requirements,
    client: Option<&steamworks::Client>,
) {
    if req.card.is_none() {
        req.card = sources::cached_card(row);
    }
    if req.ready() {
        if let Some((prev_ids, prev_at)) = sources::previous_snapshot(row) {
            let mut updated_set = rustc_hash::FxHashSet::default();
            if let Some(c) = client {
                let ugc = c.ugc();
                for item in req.items.iter() {
                    let Some(id) = item.id else { continue };
                    let file = steamworks::PublishedFileId(id);
                    if ugc
                        .item_state(file)
                        .contains(steamworks::ItemState::NEEDS_UPDATE)
                        || ugc
                            .item_install_info(file)
                            .is_some_and(|info| (info.timestamp as u64) > prev_at)
                    {
                        updated_set.insert(id);
                    }
                }
            }
            req.diff = Some(compute_mod_diff(
                &prev_ids,
                prev_at,
                &req.items,
                &updated_set,
            ));
        }
    }
}

#[cfg(any(test, debug_assertions))]
fn with_callbacks<T: Send>(
    existing: Option<&steamworks::Client>,
    work: impl FnOnce(Option<&steamworks::Client>) -> T + Send,
) -> T {
    let client = existing
        .cloned()
        .or_else(|| steamworks::Client::init_app(221100).ok());
    std::thread::scope(|scope| {
        let job = scope.spawn(|| work(client.as_ref()));
        while !job.is_finished() {
            if let Some(c) = &client {
                c.run_callbacks();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        job.join().expect("Server requirements worker")
    })
}

#[cfg(any(test, debug_assertions))]
pub(super) fn fetch(
    row: &ServerRow,
    existing: Option<&steamworks::Client>,
) -> Result<Requirements, String> {
    let addr = endpoint(row)?;
    with_callbacks(existing, |client| {
        resolve_setup(
            row,
            || query(addr).and_then(|rules| from_rules(row, &rules)),
            client,
            |_| {},
        )
    })
}
fn from_rules(row: &ServerRow, rules: &[Rule]) -> Result<Requirements, String> {
    let parsed = match Arma3Rules::from_rules(rules) {
        Ok(value) => value,
        Err(ssq::errors::Error::Io(e))
            if !row.official_candidate() && e.kind() == std::io::ErrorKind::UnexpectedEof =>
        {
            return overflow::complete_records(rules)
                .ok_or_else(|| "Incomplete server response. Retry the mod list.".into());
        }
        Err(e) => return Err(e.to_string()),
    };
    let verified = row.official_candidate() && verify(row, &parsed).unwrap_or(false);
    let overflowed = parsed.general_flags.mod_list_overflow();
    let decoded = parsed.mods.len();
    let workshop_count = parsed.mods.iter().filter(|m| !m.is_dlc).count();
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for m in parsed.mods {
        if m.is_dlc {
            continue;
        }
        let id = m
            .steam_id
            .map(|id| id.0)
            .filter(|id| *id != 0 && *id != u64::MAX);
        if id.is_some_and(|i| !seen.insert(i)) {
            continue;
        }
        items.push(Required {
            name: m.name.to_string(),
            id,
            local_path: None,
        });
    }
    // ssq also reports truncation when only the signature or description
    // tail is cut. Count the records in the DayZ header before deciding
    // whether any Workshop records are actually missing.
    let declared = (parsed.version == 2)
        .then(|| overflow::declared_count(rules))
        .flatten();
    let missing = declared.and_then(|n| n.checked_sub(decoded));
    let modded = row.tags.split(',').any(|t| t.eq_ignore_ascii_case("mod"));
    let reliable = items.len() == workshop_count && items.iter().all(|m| m.id.is_some());
    let status = if !reliable
        || (items.is_empty() && (modded || overflowed))
        || ((overflowed || parsed.truncated) && missing != Some(0))
    {
        ListStatus::Incomplete
    } else if overflowed {
        ListStatus::Advertised
    } else {
        ListStatus::Complete
    };
    // Missing IDs preserve record positions. Duplicate records do not.
    let minimum = if items.len() == workshop_count {
        missing.map(|n| items.len() + n)
    } else {
        None
    };
    Ok(Requirements {
        items: items.into(),
        verified,
        overflow: overflowed,
        status,
        minimum,
        card: None,
        diff: None,
    })
}
fn complete_list(
    ids: Vec<String>,
    previous: Option<&Requirements>,
) -> anyhow::Result<Requirements> {
    use anyhow::{bail, ensure};
    let mut seen = std::collections::HashSet::new();
    let mut items = Vec::with_capacity(ids.len());
    for token in ids {
        let Some(presets::AddonId::Steam(id)) = presets::AddonId::parse(&token) else {
            bail!("Server lists must contain Workshop IDs only");
        };
        ensure!(id != 0 && id != u64::MAX, "Invalid Workshop item");
        if seen.insert(id) {
            items.push(Required {
                name: format!("Workshop {id}"),
                id: Some(id),
                local_path: None,
            })
        }
    }
    ensure!(!items.is_empty(), "The mod list is empty");
    if let Some(req) = previous {
        if let Some(minimum) = req.minimum {
            ensure!(
                items.len() >= minimum,
                "Expected at least {minimum} Workshop IDs"
            );
        }
        if req.status != ListStatus::HistoryOnly {
            let advertised = match req.status {
                ListStatus::Suggested { advertised, .. } | ListStatus::Recovered { advertised } => {
                    advertised
                }
                _ => req.items.len(),
            };
            if req.items.iter().any(|m| m.id.is_none()) {
                for (i, item) in req.items.iter().enumerate() {
                    if let Some(id) = item.id.or_else(|| metadata::numeric(&item.name)) {
                        ensure!(
                            items.get(i).and_then(|m| m.id) == Some(id),
                            "Expected item {id} at position {}",
                            i + 1
                        );
                    }
                }
            }
            for item in req.items.iter().take(advertised) {
                if let Some(id) = item.id {
                    ensure!(
                        seen.contains(&id),
                        "The imported list is missing advertised item {id}"
                    );
                }
            }
        }
    }
    Ok(Requirements {
        items: items.into(),
        status: ListStatus::Complete,
        verified: false,
        overflow: false,
        minimum: None,
        card: None,
        diff: None,
    })
}
impl LauncherApp {
    pub(super) fn import_server_list_from_path(&mut self, path: &std::path::Path) {
        let previous = self.review.result.as_ref().and_then(|x| x.as_ref().ok());
        match presets::import_ids(path).and_then(|ids| complete_list(ids, previous)) {
            Ok(req) => {
                self.review.pending_subscriptions = self.subscription_ids(&req);
                self.review.automatic = false;
                self.review.result = Some(Ok(req));
                self.review.confirm = false;
                self.review.imported = true;
                self.review.editing_source = None;
            }
            Err(e) => {
                self.browser.mods = false;
                self.fail(format!("Server list import failed: {e}"));
            }
        }
    }
    pub(super) fn import_server_list(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter(
                "Complete Workshop list",
                &["html", "htm", "txt", "preset2", "defaultpreset2"],
            )
            .pick_file()
        else {
            return;
        };
        self.import_server_list_from_path(&path);
    }
    pub(super) fn query_requirements(&mut self, row: &ServerRow) {
        if self.offline() {
            return;
        }
        let key = (row.ip.clone(), row.port, row.query.clone());
        if self.review.target.as_ref() == Some(&key) {
            return;
        }
        self.warmup.cancel();
        let generation = self.review.generation.wrapping_add(1);
        self.review = Review {
            row: Some(row.clone()),
            target: Some(key),
            generation,
            ..Default::default()
        };
        let tx = self.tx.clone();
        let ctx = self.ui_context.clone();
        let mut row = row.clone();
        let peers = self.peers.client();
        let client = self.steam.connect().ok();
        std::thread::spawn(move || {
            let result = join::resolve(&mut row, client.as_ref(), |row, req| {
                peers.recover(row, req)
            });
            let _ = tx.send(GuiEvent::Requirements(generation, Box::new(row), result));
            ctx.request_repaint();
        });
    }
    pub(super) fn missing(&self, req: &Requirements) -> std::collections::HashSet<u64> {
        let installed: std::collections::HashSet<_> = self
            .mod_list
            .iter()
            .filter(|m| !m.path.starts_with("steam:"))
            .filter_map(|m| m.steam_id)
            .collect();
        let ugc = self.steam.client.as_ref().map(|c| c.ugc());
        req.items
            .iter()
            .filter_map(|item| item.id)
            .filter(|id| {
                if installed.contains(id) {
                    return false;
                }
                if let Some(u) = &ugc {
                    let st = u.item_state(steamworks::PublishedFileId(*id));
                    if st.contains(steamworks::ItemState::INSTALLED)
                        && !st.intersects(
                            steamworks::ItemState::DOWNLOADING
                                | steamworks::ItemState::DOWNLOAD_PENDING,
                        )
                    {
                        return false;
                    }
                }
                true
            })
            .collect()
    }
    pub(super) fn review_action(&mut self, row: &ServerRow, automatic: bool) {
        let Some(Ok(req)) = self.review.result.clone() else {
            self.review.target = None;
            self.query_requirements(row);
            return;
        };
        if self.offline() || (row.locked && self.review.password.is_empty()) {
            return;
        }
        if !req.ready() {
            self.fail("The server did not provide a complete Workshop list. Review the required mods manually before joining.");
            self.browser.mods = false;
            return;
        }
        let subscriptions = self.subscription_ids(&req);
        let approved = automatic && self.views.auto_subscribe && !self.safe_mode;
        if (!approved
            && !subscriptions.is_empty()
            && (!self.review.confirm || subscriptions != self.review.pending_subscriptions))
            || (matches!(req.status, ListStatus::Suggested { .. }) && !self.review.confirm)
        {
            self.review.pending_subscriptions = subscriptions;
            self.review.confirm = true;
            return;
        }
        self.review.confirm = false;
        servers_page::connect_with_setup(self, row.clone(), Some(subscriptions));
    }
}

impl ServerRow {
    pub(super) fn official_candidate(&self) -> bool {
        if self.indexed {
            return self.index.has(browser::FLAG_OFFICIAL_CAND);
        }
        let has = |tag: &str| self.tags.split(',').any(|v| v.eq_ignore_ascii_case(tag));
        has("battleye")
            && !["external", "privHive", "allowedFilePatching", "mod"]
                .iter()
                .any(|tag| has(tag))
    }
}

/// Verify an Official server's raw A2S_RULES payload (starting at `b'E'`) against
/// Bohemia Interactive's RSA-SHA256 public key (cached on disk, auto-refreshed).
pub(super) fn verify_rules_payload(row: &ServerRow, rules_payload: &[u8]) -> bool {
    let Ok(rules) = Rule::from_reader(rules_payload) else {
        return false;
    };
    let Ok(parsed) = Arma3Rules::from_rules(&rules) else {
        return false;
    };
    if verify(row, &parsed).unwrap_or(false) {
        return true;
    }
    // Possible BI key rotation: attempt one rate-limited live refetch and re-verify.
    if refresh_public_key_if_stale(Duration::from_secs(60)) {
        return verify(row, &parsed).unwrap_or(false);
    }
    false
}

fn verify(row: &ServerRow, parsed: &ssq::rules::arma3::Arma3Rules) -> Option<bool> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use ring::signature::{RsaPublicKeyComponents, RSA_PKCS1_2048_8192_SHA256};
    let part = |prefix: &str| {
        parsed
            .signatures
            .iter()
            .find_map(|s| s.to_string().strip_prefix(prefix).map(str::to_owned))
    };
    let signature = STANDARD.decode(part("sign1:")? + &part("sign2:")?).ok()?;
    let (n, e) = public_key()?;
    let payload = format!("{}{}:{}", row.name.as_deref()?, row.ip, row.port);
    Some(
        RsaPublicKeyComponents {
            n: n.as_slice(),
            e: e.as_slice(),
        }
        .verify(&RSA_PKCS1_2048_8192_SHA256, payload.as_bytes(), &signature)
        .is_ok(),
    )
}

#[derive(serde::Serialize, serde::Deserialize)]
struct CachedKey {
    modulus: String,
    public_exp: String,
    fetched_at: u64,
}

type PublicKey = (Vec<u8>, Vec<u8>);

struct KeyStore {
    key: Option<PublicKey>,
    last_attempt: Option<std::time::Instant>,
    refreshing: bool,
}

fn key_store() -> &'static std::sync::RwLock<KeyStore> {
    use std::sync::{OnceLock, RwLock};
    static STORE: OnceLock<RwLock<KeyStore>> = OnceLock::new();
    STORE.get_or_init(|| {
        RwLock::new(KeyStore {
            key: None,
            last_attempt: None,
            refreshing: false,
        })
    })
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn decode_key_pair(modulus_b64: &str, exp_b64: &str) -> Option<PublicKey> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let n = STANDARD.decode(modulus_b64).ok()?;
    let e = STANDARD.decode(exp_b64).ok()?;
    (!n.is_empty() && !e.is_empty()).then_some((n, e))
}

fn fetch_key_live() -> Option<(PublicKey, CachedKey)> {
    let value: serde_json::Value = ureq::get("https://key-dayz.bistudio.com/public")
        .timeout(Duration::from_secs(5))
        .call()
        .ok()?
        .into_json()
        .ok()?;
    let key = &value["keys"]["public"];
    let modulus = key["modulus"].as_str()?.to_owned();
    let public_exp = key["publicExp"].as_str()?.to_owned();
    let pair = decode_key_pair(&modulus, &public_exp)?;
    let cached = CachedKey {
        modulus,
        public_exp,
        fetched_at: now_unix(),
    };
    if let Some(path) = session::path("official-key-v1.json") {
        let _ = session::store(&path, &cached);
    }
    Some((pair, cached))
}

fn refresh_public_key_if_stale(min_interval: Duration) -> bool {
    {
        let mut guard = key_store().write().unwrap();
        if guard
            .last_attempt
            .is_some_and(|t| t.elapsed() < min_interval)
        {
            return false;
        }
        guard.last_attempt = Some(std::time::Instant::now());
    }
    if let Some((pair, _)) = fetch_key_live() {
        let mut guard = key_store().write().unwrap();
        guard.key = Some(pair);
        return true;
    }
    false
}

fn public_key() -> Option<PublicKey> {
    if let Some(k) = key_store().read().unwrap().key.clone() {
        return Some(k);
    }
    // Check on-disk cache first for 0ms Official verification startup.
    if let Some(cached) = session::path("official-key-v1.json")
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<CachedKey>(&b).ok())
    {
        if let Some(pair) = decode_key_pair(&cached.modulus, &cached.public_exp) {
            let stale = now_unix().saturating_sub(cached.fetched_at) > 86_400;
            let spawn_refresh = {
                let mut guard = key_store().write().unwrap();
                guard.key = Some(pair.clone());
                if stale && !guard.refreshing {
                    guard.refreshing = true;
                    true
                } else {
                    false
                }
            };
            if spawn_refresh {
                std::thread::Builder::new()
                    .name("official-key-refresh".into())
                    .spawn(|| {
                        crate::winproc::set_below_normal_priority();
                        let _ = refresh_public_key_if_stale(Duration::from_secs(60));
                        key_store().write().unwrap().refreshing = false;
                    })
                    .ok();
            }
            return Some(pair);
        }
    }
    refresh_public_key_if_stale(Duration::from_secs(60));
    key_store().read().unwrap().key.clone()
}

// Fan out the advertised rules queries without blocking Steam callbacks.
// Finish the list only after every worker has posted its verified rows.
pub(super) fn verified_list(
    tx: mpsc::Sender<GuiEvent>,
    generation: u64,
) -> mpsc::Sender<Result<ServerRow, String>> {
    use std::sync::{Arc, Mutex};
    let (events, rx) = mpsc::channel::<Result<ServerRow, String>>();
    std::thread::spawn(move || {
        let (jobs, work) = mpsc::channel::<ServerRow>();
        let work = Arc::new(Mutex::new(work));
        let mut workers = Vec::new();
        // Signature checks wait on a challenge and a second server response.
        // Bound concurrent verification independently of Steam's ping slots.
        for _ in 0..32 {
            let work = work.clone();
            let tx = tx.clone();
            let worker = std::thread::Builder::new()
                .name("official verification".into())
                .spawn(move || loop {
                    let next = { work.lock().unwrap().recv() };
                    let Ok(row) = next else { break };
                    if row.official_candidate()
                        && official(&row)
                        && tx.send(GuiEvent::ListRow(generation, row)).is_err()
                    {
                        break;
                    }
                });
            match worker {
                Ok(handle) => workers.push(handle),
                Err(_) => break,
            }
        }
        drop(work);
        let mut status = "Request interrupted".to_owned();
        for event in rx {
            match event {
                Ok(row) => {
                    if jobs.send(row).is_err() {
                        break;
                    }
                }
                Err(message) => {
                    status = message;
                    break;
                }
            }
        }
        drop(jobs);
        for worker in workers {
            let _ = worker.join();
        }
        let _ = tx.send(GuiEvent::ListFinished(generation, status));
    });
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Read the advertised requirements of one DayZ server from the current public catalog"]
    fn live_requirements() -> anyhow::Result<()> {
        let name = std::env::var("DAYZ_TEST_SERVER")?;
        let row = browser::ServerList::Community
            .cached_servers()
            .into_iter()
            .find(|r| r.name.as_deref() == Some(&name))
            .ok_or_else(|| anyhow::anyhow!("No such server in catalog"))?;
        let result = fetch(&row, None).map_err(anyhow::Error::msg)?;
        println!(
            "Server setup: {} Workshop records, status {:?}, ready={}",
            result.items.len(),
            result.status,
            result.ready()
        );
        anyhow::ensure!(result.ready(), "Incomplete server reply");
        if let Ok(count) = std::env::var("DAYZ_EXPECTED_MODS") {
            assert_eq!(result.items.len(), count.parse::<usize>()?);
        }
        println!(
            "Workshop IDs: {}",
            result
                .items
                .iter()
                .map(|m| m.id.unwrap().to_string())
                .collect::<Vec<_>>()
                .join(",")
        );
        Ok(())
    }
    #[test]
    fn direct_overflow_requires_all_declared_ids() {
        let decode = |count: u8, second: u8| {
            let rules = Rule::from_reader(
                &[
                    b'E', 1, 0, 1, 1, 0, 2, 3, 1, 2, 1, 2, count, 7, 7, 7, 7, 1, 1, 10, 1, 1, b'A',
                    7, 7, 7, 7, 1, 1, second, 1, 1, b'B', 7, 0,
                ][..],
            )
            .unwrap();
            from_rules(&ServerRow::default(), &rules).unwrap()
        };
        let direct = decode(2, 30);
        assert_eq!(direct.status, ListStatus::Advertised);
        assert!(direct.ready());
        assert_eq!(direct.minimum, Some(2));
        assert!(!decode(2, 10).ready());
        let cut = decode(3, 30);
        assert!(!cut.ready());
        assert!(complete_list(vec!["steam:10".into(), "steam:30".into()], Some(&cut)).is_err());
    }
    #[test]
    fn complete_import_covers_all_advertised_ids_and_exceeds_wire_count() {
        let mut partial = complete_list(vec!["steam:1".into(), "steam:1000".into()], None).unwrap();
        partial.status = ListStatus::Incomplete;
        assert!(complete_list(vec!["steam:1".into()], Some(&partial)).is_err());
        assert!(complete_list(vec!["local:x".into()], None).is_err());
        let ids = (1..=10000).map(|i| format!("steam:{i}")).collect();
        let list = complete_list(ids, Some(&partial)).unwrap();
        assert_eq!(list.items.len(), 10000);
        assert!(list.ready());
        assert_eq!(list.items[9999].id, Some(10000));
        partial.status = ListStatus::Suggested {
            source: "a local preset",
            advertised: 1,
        };
        partial.minimum = Some(2);
        assert!(complete_list(vec!["steam:1".into(), "steam:2".into()], Some(&partial)).is_ok());
        assert!(
            complete_list(vec!["steam:2".into(), "steam:1000".into()], Some(&partial)).is_err()
        );
    }
    #[test]
    fn mod_diff_detects_added_removed_updated_and_reorder() {
        let items: Vec<Required> = [(10, "A"), (30, "C"), (20, "B"), (40, "D")]
            .into_iter()
            .map(|(id, name)| Required {
                id: Some(id),
                name: name.into(),
                local_path: None,
            })
            .collect();
        let mut updated = rustc_hash::FxHashSet::default();
        updated.insert(20);
        let diff = compute_mod_diff(&[10, 20, 30, 50], 1000, &items, &updated);
        assert_eq!(diff.added, vec![40]);
        assert_eq!(diff.removed, vec![50]);
        assert_eq!(diff.updated, vec![20]);
        assert!(diff.reordered);
        let summary = diff.summary(1000 + 7200);
        assert!(summary.contains("+1 added"));
        assert!(summary.contains("-1 removed"));
        assert!(summary.contains("1 updated"));
        assert!(summary.contains("reordered"));
        assert!(summary.contains("2h ago"));

        let same_items: Vec<Required> = [10, 20, 30]
            .into_iter()
            .map(|id| Required {
                id: Some(id),
                name: id.to_string(),
                local_path: None,
            })
            .collect();
        let empty = compute_mod_diff(
            &[10, 20, 30],
            1000,
            &same_items,
            &rustc_hash::FxHashSet::default(),
        );
        assert!(empty.is_empty());
        assert!(empty.summary(1000 + 172_800).contains("Unchanged"));
    }

    #[test]
    fn resolve_local_mods_matches_unpublished_server_mods_and_marks_ready() {
        let mut req = Requirements {
            items: vec![
                Required {
                    name: "CF".into(),
                    id: Some(1559212036),
                    local_path: None,
                },
                Required {
                    name: "@MyDevMod".into(),
                    id: None,
                    local_path: None,
                },
                Required {
                    name: "Custom Meta Title".into(),
                    id: None,
                    local_path: None,
                },
            ]
            .into(),
            status: ListStatus::Incomplete,
            verified: false,
            overflow: false,
            minimum: Some(3),
            card: None,
            diff: None,
        };
        let mods = vec![
            mods_page::entry_for_test(r"P:\!Mods\@MyDevMod", "MyDevMod", None),
            mods_page::entry_for_test(
                r"P:\!Mods\@LocalFolder",
                "LocalFolder",
                Some("Custom Meta Title"),
            ),
        ];
        resolve_local_mods(&mut req, &mods);
        assert_eq!(req.status, ListStatus::Complete);
        assert!(req.ready());
        assert_eq!(req.items[1].local_path.as_deref(), Some(r"P:\!Mods\@MyDevMod"));
        assert_eq!(
            req.items[2].local_path.as_deref(),
            Some(r"P:\!Mods\@LocalFolder")
        );
        let selected = [
            presets::AddonId::Steam(1559212036),
            presets::AddonId::Local(r"p:\!mods\@mydevmod".into()),
            presets::AddonId::Local(r"P:\!Mods\@LocalFolder".into()),
        ];
        assert!(join::matches_setup(
            &req,
            &selected,
            &["-connect=127.0.0.1:2302".into()],
            "127.0.0.1",
            2302
        ));
    }
}
