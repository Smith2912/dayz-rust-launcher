//! Per-server, user-pinned manifests and last verified load orders.
//! Never derive a download URL from text supplied by a game server.
pub(in crate::gui) mod discovery;
pub(in crate::gui) mod local;
use super::{endpoint, ListStatus, Required, Requirements, ServerRow};
use crate::gui::session;
use anyhow::{anyhow, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::Read,
    net::SocketAddrV4,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use url::Url;

const WEEK: u64 = 7 * 86400;
const MAX_BYTES: u64 = 16 * 1024 * 1024;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn path(row: &ServerRow, kind: &str) -> Result<PathBuf> {
    let query = endpoint(row).map_err(anyhow::Error::msg)?;
    let key = format!(
        "server-mods-v1/{}_{}_{}.{}.json",
        query.ip(),
        row.port,
        query.port(),
        kind
    );
    session::path(&key).context("Missing local app data directory")
}
fn parse_url(raw: &str) -> Result<Url> {
    ensure!(
        raw.len() <= 2048 && !raw.chars().any(char::is_control),
        "Invalid manifest URL"
    );
    let url = Url::parse(raw).context("Enter an HTTPS manifest URL")?;
    ensure!(
        url.scheme() == "https"
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.query().is_none(),
        "Use a public HTTPS URL without credentials, query or fragment"
    );
    Ok(url)
}
pub(in crate::gui) fn source(row: &ServerRow) -> Result<String> {
    let file = path(row, "source")?;
    match fs::read(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        other => Ok(serde_json::from_slice(&other?)?),
    }
}
pub(in crate::gui) fn set_source(row: &ServerRow, raw: &str) -> Result<()> {
    let url = raw.trim();
    if !url.is_empty() {
        parse_url(url)?;
    }
    session::store(&path(row, "source")?, &url)?;
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct History {
    server: SocketAddrV4,
    query_port: u16,
    name: String,
    map: String,
    version: String,
    checked: u64,
    mods: Vec<u64>,
}
fn game(row: &ServerRow) -> Result<SocketAddrV4> {
    Ok(SocketAddrV4::new(row.ip.parse()?, row.port.try_into()?))
}
pub(super) fn norm_version(v: &str) -> String {
    v.trim().replace('.', "")
}
impl History {
    fn new(row: &ServerRow, req: &Requirements, checked: u64) -> Result<Self> {
        ensure!(req.ready() && !req.items.is_empty(), "No verified list");
        let mods = req
            .items
            .iter()
            .map(|item| item.id.context("Missing Workshop ID"))
            .collect::<Result<Vec<_>>>()?;
        ensure!(valid_ids(&mods), "Invalid mod list");
        Ok(Self {
            server: game(row)?,
            query_port: endpoint(row).map_err(anyhow::Error::msg)?.port(),
            name: row.display_name().context("Unnamed server")?.to_owned(),
            map: row.map.clone(),
            version: norm_version(&row.version),
            checked,
            mods,
        })
    }
    fn current(&self, row: &ServerRow, at: u64) -> bool {
        game(row).ok() == Some(self.server)
            && endpoint(row).is_ok_and(|ep| ep.port() == self.query_port)
            && row.display_name() == Some(&self.name)
            && row.map == self.map
            && {
                let rv = norm_version(&row.version);
                !rv.is_empty() && rv == norm_version(&self.version)
            }
            && at.checked_sub(self.checked).is_some_and(|age| age < WEEK)
            && valid_ids(&self.mods)
    }
}
// Only called after the selected server's complete ordered setup has passed
// Steam and disk checks. Replaying history must not extend its expiry.
pub(in crate::gui) fn remember(row: &ServerRow, req: &Requirements) -> Result<()> {
    if !matches!(
        req.status,
        ListStatus::Complete | ListStatus::Advertised | ListStatus::Manifest { .. }
    ) || row.display_name().is_none()
    {
        return Ok(());
    }
    let snapshot = History::new(row, req, now())?;
    session::store(&path(row, "verified")?, &snapshot)?;
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(in crate::gui) struct ServerCard {
    pub tagline: Option<String>,
    pub discord: Option<String>,
    pub website: Option<String>,
    pub wipe_schedule: Option<String>,
    pub last_wipe: Option<String>,
    pub next_wipe: Option<String>,
    pub rules: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CachedCard {
    expires_at: u64,
    card: ServerCard,
}

fn clean_text(raw: Option<String>, max_chars: usize) -> Option<String> {
    let s: String = raw?
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(max_chars)
        .collect();
    (!s.is_empty()).then_some(s)
}

fn clean_https_url(raw: Option<String>, discord_only: bool) -> Option<String> {
    let s = raw?;
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.chars().any(char::is_control) {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    if discord_only {
        let valid_discord = host == "discord.gg" && parsed.path().len() > 1
            || matches!(host.as_str(), "discord.com" | "discordapp.com")
                && parsed.path().starts_with("/invite/")
                && parsed.path().len() > "/invite/".len();
        if !valid_discord {
            return None;
        }
    }
    Some(parsed.to_string())
}

impl ServerCard {
    pub(super) fn sanitize(self) -> Option<Self> {
        let rules: Vec<String> = self
            .rules
            .into_iter()
            .filter_map(|r| clean_text(Some(r), 120))
            .take(8)
            .collect();
        let clean = Self {
            tagline: clean_text(self.tagline, 140),
            discord: clean_https_url(self.discord, true),
            website: clean_https_url(self.website, false),
            wipe_schedule: clean_text(self.wipe_schedule, 64),
            last_wipe: clean_text(self.last_wipe, 64),
            next_wipe: clean_text(self.next_wipe, 64),
            rules,
        };
        let empty = clean.tagline.is_none()
            && clean.discord.is_none()
            && clean.website.is_none()
            && clean.wipe_schedule.is_none()
            && clean.last_wipe.is_none()
            && clean.next_wipe.is_none()
            && clean.rules.is_empty();
        (!empty).then_some(clean)
    }
}

pub(in crate::gui) fn cached_card(row: &ServerRow) -> Option<ServerCard> {
    if source(row).ok()?.is_empty() {
        return None;
    }
    let bytes = fs::read(path(row, "card").ok()?).ok()?;
    let cached: CachedCard = serde_json::from_slice(&bytes).ok()?;
    if cached.expires_at <= now() {
        return None;
    }
    cached.card.sanitize()
}

pub(in crate::gui) fn previous_snapshot(row: &ServerRow) -> Option<(Vec<u64>, u64)> {
    local::saved(row, "joined")
        .or_else(|| local::saved(row, "verified"))
        .map(|h| (h.mods, h.checked))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    schema: u32,
    server: SocketAddrV4,
    query_port: u16,
    generated_at: u64,
    expires_at: u64,
    mods: Vec<u64>,
    #[serde(default)]
    card: Option<ServerCard>,
}
pub(super) fn valid_ids(ids: &[u64]) -> bool {
    let mut seen = HashSet::with_capacity(ids.len());
    !ids.is_empty()
        && ids
            .iter()
            .all(|&id| id != 0 && id != u64::MAX && seen.insert(id))
}
fn read_json<T: serde::de::DeserializeOwned>(reader: impl Read) -> Result<T> {
    let mut data = Vec::new();
    reader.take(MAX_BYTES + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 <= MAX_BYTES,
        "Mod list exceeds the 16 MiB safety limit"
    );
    Ok(serde_json::from_slice(&data)?)
}
fn download(url: &Url) -> Result<Manifest> {
    let response = ureq::AgentBuilder::new()
        .redirects(0)
        .build()
        .get(url.as_str())
        .timeout(Duration::from_secs(5))
        .set("Accept", "application/json")
        .set("Cache-Control", "no-cache")
        .call()
        .map_err(|_| anyhow!("Could not retrieve server manifest"))?;
    ensure!(response.status() == 200, "HTTP {}", response.status());
    read_json(response.into_reader())
}
fn listed(ids: &[u64], live: &[Required]) -> std::sync::Arc<[Required]> {
    let names: std::collections::HashMap<_, _> = live
        .iter()
        .filter_map(|m| Some((m.id?, m.name.as_str())))
        .collect();
    ids.iter()
        .map(|&id| Required {
            id: Some(id),
            name: names
                .get(&id)
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("Workshop {id}")),
            local_path: None,
        })
        .collect()
}
impl Manifest {
    fn validate(&self, row: &ServerRow, at: u64) -> Result<()> {
        ensure!(
            self.schema == 1
                && self.server == game(row)?
                && self.query_port == endpoint(row).map_err(anyhow::Error::msg)?.port(),
            "Wrong server or manifest schema"
        );
        ensure!(
            self.generated_at <= at + 300
                && self.expires_at > at
                && self.expires_at > self.generated_at
                && self.expires_at - self.generated_at <= WEEK,
            "Expired or invalid manifest time"
        );
        ensure!(valid_ids(&self.mods), "Invalid Workshop IDs");
        Ok(())
    }
    fn merge(&self, live: &mut Requirements) -> Result<()> {
        let advertised = live.items.len();
        let minimum = live.minimum.context("Invalid live records")?;
        ensure!(
            !live.verified && self.mods.len() >= minimum,
            "Manifest cannot cover server requirements"
        );
        // A complete ordinary response overrides stale manifest extras.
        if live.status == ListStatus::Complete {
            ensure!(advertised == self.mods.len(), "Server mod count changed")
        }
        if live.items.iter().any(|m| m.id.is_none()) {
            ensure!(
                local::matches_live(live, &self.mods),
                "Manifest moved a server record"
            );
        } else {
            let mut order = self.mods.iter();
            for item in live.items.iter() {
                ensure!(
                    order.any(|id| Some(*id) == item.id),
                    "Server load order changed"
                );
            }
        }
        live.items = listed(&self.mods, &live.items);
        live.status = ListStatus::Manifest { advertised };
        if let Some(card) = self.card.clone().and_then(ServerCard::sanitize) {
            live.card = Some(card);
        }
        Ok(())
    }
}
fn reconcile(
    live: Result<Requirements, String>,
    history: Option<History>,
    manifest: Option<Result<Manifest>>,
) -> Result<Requirements, String> {
    let mut req = match live {
        Ok(req) => req,
        Err(e) => {
            // No live anchor. Keep the last load order visible for inspection
            // but do not silently prepare the game from a timeout.
            let Some(h) = history else { return Err(e) };
            return Ok(Requirements {
                items: listed(&h.mods, &[]),
                status: ListStatus::HistoryOnly,
                overflow: false,
                verified: false,
                minimum: None,
                card: None,
                diff: None,
            });
        }
    };
    if req.verified {
        return Ok(req);
    }
    if let Some(result) = manifest {
        match result {
            Ok(m) => {
                if let Err(e) = m.merge(&mut req) {
                    tracing::warn!("Mod manifest conflict: {e}");
                    req.status = ListStatus::ManifestConflict;
                }
            }
            Err(e) => {
                tracing::warn!("Mod manifest unavailable: {e}");
                req.status = ListStatus::ManifestUnavailable;
            }
        }
    } else if let Some(h) = history {
        let n = req.items.len();
        if req.status == ListStatus::Incomplete && local::matches_live(&req, &h.mods) {
            req.items = listed(&h.mods, &req.items);
            req.status = ListStatus::Recovered { advertised: n };
        }
    }
    Ok(req)
}

pub(super) fn resolve(
    row: &ServerRow,
    query: impl FnOnce() -> Result<Requirements, String>,
) -> Result<Requirements, String> {
    let configured = source(row).map_err(|_| "Could not read the manifest setting".to_owned())?;
    let (live, manifest) = std::thread::scope(|scope| {
        let fetch = (!configured.is_empty()).then(|| {
            scope.spawn(|| {
                let m = download(&parse_url(&configured)?)?;
                m.validate(row, now())?;
                Ok(m)
            })
        });
        let live = query();
        (
            live,
            fetch.map(|f| {
                f.join()
                    .unwrap_or_else(|_| Err(anyhow!("Manifest worker failed")))
            }),
        )
    });
    // A player-confirmed join takes precedence over an unconfirmed preflight.
    // Never replace an explicitly pinned manifest or a complete live result.
    if manifest.is_none() {
        if let Ok(req) = &live {
            if local::eligible(req) {
                if let Some(h) =
                    local::saved(row, "joined").filter(|h| local::matches_live(req, &h.mods))
                {
                    let mut result = req.clone();
                    local::apply(&mut result, &h.mods, "your confirmed join");
                    return Ok(result);
                }
            }
        }
    }
    let history = if live
        .as_ref()
        .map_or(true, |r| r.status == ListStatus::Incomplete)
    {
        local::saved(row, "verified")
    } else {
        None
    };
    let mut req = reconcile(live, history, manifest)?;
    if let (Some(card), Ok(p)) = (&req.card, path(row, "card")) {
        let _ = session::store(
            &p,
            &CachedCard {
                expires_at: now() + 86_400,
                card: card.clone(),
            },
        );
    }
    if local::eligible(&req) {
        if let Some((ids, kind)) = local::candidate(row, &req) {
            local::apply(&mut req, &ids, kind);
        }
    }
    Ok(req)
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn row() -> ServerRow {
        ServerRow {
            ip: "192.0.2.1".into(),
            port: 2302,
            query: "192.0.2.1:27016".into(),
            name: Some("Test".into()),
            map: "Livonia".into(),
            version: "130".into(),
            ..Default::default()
        }
    }
    pub(super) fn req(ids: &[u64], count: usize) -> Requirements {
        Requirements {
            items: listed(ids, &[]),
            minimum: Some(count),
            overflow: true,
            verified: false,
            status: if ids.len() < count {
                ListStatus::Incomplete
            } else {
                ListStatus::Advertised
            },
            card: None,
            diff: None,
        }
    }
    fn hist() -> History {
        History::new(&row(), &req(&[10, 20, 30, 40], 4), 1000).unwrap()
    }
    fn owner(ids: &[u64]) -> Manifest {
        Manifest {
            schema: 1,
            server: game(&row()).unwrap(),
            query_port: 27016,
            generated_at: 1000,
            expires_at: 2000,
            mods: ids.to_vec(),
            card: None,
        }
    }
    #[test]
    fn verified_prefix_recovers_only_the_exact_missing_suffix() {
        let bytes = serde_json::to_vec(&hist()).unwrap();
        let saved: History = read_json(&bytes[..]).unwrap();
        let recovered = reconcile(Ok(req(&[10, 20], 4)), Some(saved), None).unwrap();
        assert!(recovered.ready());
        assert_eq!(recovered.status, ListStatus::Recovered { advertised: 2 });
        assert!(recovered
            .items
            .iter()
            .map(|m| m.id.unwrap())
            .eq([10, 20, 30, 40]));
        for partial in [
            req(&[10, 30], 4),
            req(&[10, 20], 3),
            req(&[], 4),
            req(&[20, 10], 4),
        ] {
            assert!(!reconcile(Ok(partial), Some(hist()), None).unwrap().ready());
        }
        let live = reconcile(Ok(req(&[10, 20], 2)), Some(hist()), None).unwrap();
        assert_eq!(live.items.len(), 2);
        let timeout = reconcile(Err("timeout".into()), Some(hist()), None).unwrap();
        assert_eq!(timeout.status, ListStatus::HistoryOnly);
        assert!(!timeout.ready());
        assert!(History::new(&row(), &timeout, 1001).is_err());
        assert!(reconcile(Err("timeout".into()), None, None).is_err());
    }
    #[test]
    fn history_rejects_another_server_or_stale_snapshot() {
        assert!(hist().current(&row(), 1100));
        for at in [999, 1000 + WEEK] {
            assert!(!hist().current(&row(), at));
        }
        for other in [
            ServerRow {
                ip: "192.0.2.2".into(),
                ..row()
            },
            ServerRow {
                port: 2304,
                ..row()
            },
            ServerRow {
                query: "192.0.2.1:27017".into(),
                ..row()
            },
            ServerRow {
                name: Some("Renamed".into()),
                ..row()
            },
            ServerRow {
                map: "Other".into(),
                ..row()
            },
            ServerRow {
                version: "131".into(),
                ..row()
            },
        ] {
            assert!(!hist().current(&other, 1100));
        }
        let mut bad = hist();
        bad.mods.push(10);
        assert!(!bad.current(&row(), 1100));
        assert!(read_json::<History>(&b"broken"[..]).is_err());
    }
    #[test]
    fn manifest_validates_identity_expiry_and_unique_ids() {
        let valid = || owner(&[10, 20, 30, 40]);
        assert!(valid().validate(&row(), 1001).is_ok());
        for bad in [
            Manifest {
                schema: 2,
                ..valid()
            },
            Manifest {
                query_port: 2303,
                ..valid()
            },
            Manifest {
                server: "192.0.2.1:2304".parse().unwrap(),
                ..valid()
            },
            Manifest {
                expires_at: 1000,
                ..valid()
            },
            Manifest {
                generated_at: 1400,
                ..valid()
            },
            Manifest {
                expires_at: WEEK + 2000,
                ..valid()
            },
            owner(&[]),
            owner(&[10, 0]),
            owner(&[10, 10]),
            owner(&[u64::MAX]),
        ] {
            assert!(bad.validate(&row(), 1001).is_err());
        }
        for s in [
            "file:///test",
            "http://example.org/mods.json",
            "https://me:pw@example.org/",
            "https://example.org/?token=x",
            "https://example.org/#test",
        ] {
            assert!(parse_url(s).is_err());
        }
        assert!(parse_url("https://example.org/mods.json").is_ok());
    }
    #[test]
    fn manifest_reconciles_in_order_and_conflicts_block_join() {
        let m = owner(&(1..=10_000).collect::<Vec<_>>());
        let r = reconcile(Ok(req(&[10, 20], 4)), Some(hist()), Some(Ok(m))).unwrap();
        assert_eq!(r.status, ListStatus::Manifest { advertised: 2 });
        assert!(r.ready() && r.items.iter().map(|m| m.id.unwrap()).eq(1..=10_000));
        for ids in [vec![20, 10, 30, 40], vec![10, 20, 30], vec![10, 30, 40, 50]] {
            let r = reconcile(Ok(req(&[10, 20], 4)), Some(hist()), Some(Ok(owner(&ids)))).unwrap();
            assert_eq!(r.status, ListStatus::ManifestConflict);
            assert!(!r.ready());
            assert_eq!(r.items.len(), 2);
        }
        let r = reconcile(
            Ok(req(&[10, 20], 4)),
            Some(hist()),
            Some(Err(anyhow!("expired"))),
        )
        .unwrap();
        assert_eq!(r.status, ListStatus::ManifestUnavailable);
        assert!(!r.ready());
        let mut complete = req(&[10, 20], 2);
        complete.status = ListStatus::Complete;
        assert!(owner(&[10, 20, 30]).merge(&mut complete).is_err());
    }
    #[test]
    fn manifest_card_sanitizes_and_is_backward_compatible() {
        let minimal = r#"{"schema":1,"server":"192.0.2.1:2302","queryPort":27016,"generatedAt":1000,"expiresAt":2000,"mods":[10,20]}"#;
        let m_min: Manifest = read_json(minimal.as_bytes()).unwrap();
        assert!(m_min.card.is_none());

        let with_card = r#"{"schema":1,"server":"192.0.2.1:2302","queryPort":27016,"generatedAt":1000,"expiresAt":2000,"mods":[10,20],"card":{"tagline":"  1PP\r\nVanilla+  ","discord":"https://discord.gg/abc123","website":"javascript:alert(1)","wipeSchedule":"Monthly","rules":["Be fair","","No hacks"]}}"#;
        let m_card: Manifest = read_json(with_card.as_bytes()).unwrap();
        let mut live = req(&[10, 20], 2);
        m_card.merge(&mut live).unwrap();
        let card = live.card.unwrap();
        assert_eq!(card.tagline.as_deref(), Some("1PPVanilla+"));
        assert_eq!(card.discord.as_deref(), Some("https://discord.gg/abc123"));
        assert!(card.website.is_none());
        assert_eq!(card.wipe_schedule.as_deref(), Some("Monthly"));
        assert_eq!(card.rules, vec!["Be fair", "No hacks"]);

        // Non-discord URLs dropped from discord field without breaking manifest
        let bad_discord = ServerCard {
            discord: Some("https://evil.example/invite/foo".into()),
            website: Some("https://server.example".into()),
            ..Default::default()
        }
        .sanitize()
        .unwrap();
        assert!(bad_discord.discord.is_none());
        assert_eq!(bad_discord.website.as_deref(), Some("https://server.example/"));
    }
    #[test]
    fn history_current_matches_dotted_and_undotted_versions() {
        let mut r_undotted = row();
        r_undotted.version = "130164484".into();
        let mut r_dotted = row();
        r_dotted.version = "1.30.164484".into();
        let mut r_other = row();
        r_other.version = "1.29.164484".into();
        let mut r_empty = row();
        r_empty.version = "".into();
        let mut r_dots = row();
        r_dots.version = "...".into();

        let mut verified = req(&[10, 20], 2);
        verified.status = ListStatus::Complete;
        let t = now();
        let h_from_undotted = History::new(&r_undotted, &verified, t).unwrap();
        assert_eq!(h_from_undotted.version, "130164484");
        assert!(h_from_undotted.current(&r_undotted, t));
        assert!(h_from_undotted.current(&r_dotted, t));
        assert!(!h_from_undotted.current(&r_other, t));
        assert!(!h_from_undotted.current(&r_empty, t));
        assert!(!h_from_undotted.current(&r_dots, t));

        // Simulate an older on-disk History record saved with a dotted version string.
        let mut h_legacy_dotted = History::new(&r_undotted, &verified, t).unwrap();
        h_legacy_dotted.version = "1.30.164484".into();
        assert!(h_legacy_dotted.current(&r_undotted, t));
        assert!(h_legacy_dotted.current(&r_dotted, t));
        assert!(!h_legacy_dotted.current(&r_other, t));

        let mut h_empty = h_from_undotted;
        h_empty.version = "...".into();
        assert!(!h_empty.current(&r_empty, t));
        assert!(!h_empty.current(&r_dots, t));
    }
    #[test]
    #[ignore = "Read a locally published 10,000-ID test manifest and the verified live server history"]
    fn installed_history_and_publisher() -> Result<()> {
        let file = std::env::var("DAYZ_TEST_MANIFEST")?;
        let data = fs::read(file)?;
        // The production settings only accept HTTPS. Exercise the HTTP
        // response reader on a test-only loopback socket without a public host.
        use std::{io::Write, net::TcpListener};
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let worker = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
            let mut buf = [0; 2048];
            let n = conn.read(&mut buf).unwrap();
            assert!(buf[..n].starts_with(b"GET /mods.json"));
            write!(conn,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",data.len()).unwrap();
            conn.write_all(&data).unwrap();
        });
        let m = download(&Url::parse(&format!("http://{addr}/mods.json"))?)?;
        worker.join().unwrap();
        m.validate(&row(), now())?;
        let mut cut = req(&[1, 2], 4);
        m.merge(&mut cut)?;
        assert!(cut.ready() && cut.items.iter().map(|m| m.id.unwrap()).eq(1..=10_000));
        println!("Published list validated and recovered 10,000 ordered Workshop IDs");
        let name = std::env::var("DAYZ_TEST_SERVER")?;
        let server = crate::gui::browser::ServerList::Community
            .cached_servers()
            .into_iter()
            .find(|r| r.name.as_deref() == Some(&name))
            .context("Missing server")?;
        let saved: History = read_json(fs::File::open(path(&server, "verified")?)?)?;
        assert!(saved.current(&server, now()));
        assert!(source(&server)?.is_empty());
        let n = saved.mods.len();
        let restored =
            resolve(&server, || Ok(req(&saved.mods[..n / 2], n))).map_err(anyhow::Error::msg)?;
        assert!(restored.ready() && restored.items.iter().map(|m| m.id.unwrap()).eq(saved.mods));
        println!(
            "Simulated cut at {} of {n} recovered the exact verified order from disk",
            n / 2
        );
        Ok(())
    }
}
