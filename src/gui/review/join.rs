//! A user-initiated join owns its endpoint until cancelled. Catalog refreshes
//! and late replies must never redirect a launch to another row.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::gui) enum Decision {
    Launch,
    Review,
    Block(&'static str),
}

pub(in crate::gui) fn matches_setup(
    req: &Requirements,
    selected: &[presets::AddonId],
    params: &[String],
    host: &str,
    port: u16,
) -> bool {
    let target = format!("-connect={host}:{port}");
    let mut destinations = params.iter().filter(|arg| {
        let key = arg.split('=').next().unwrap_or_default();
        ["-server", "-connect", "-port"]
            .iter()
            .any(|k| key.eq_ignore_ascii_case(k))
    });
    req.ready()
        && destinations.next() == Some(&target)
        && destinations.next().is_none()
        && req.items.len() == selected.len()
        && req.items.iter().zip(selected.iter()).all(|(req_item, sel)| {
            match (req_item.id, req_item.local_path.as_deref(), sel) {
                (Some(id), _, presets::AddonId::Steam(sid)) => id == *sid,
                (None, Some(lp), presets::AddonId::Local(sp)) => lp.eq_ignore_ascii_case(sp),
                _ => false,
            }
        })
}

fn build(v: &str) -> Option<String> {
    let v = v.trim().replace('.', "");
    (v.len() >= 8 && v.bytes().all(|b| b.is_ascii_digit())).then_some(v)
}

pub(in crate::gui) fn decide(
    row: &ServerRow,
    req: &Requirements,
    game: &str,
    be: bool,
    owns_dlc: bool,
    subscribe: bool,
    consent: bool,
) -> Decision {
    if !req.ready() {
        return Decision::Review;
    }
    if let (Some(local), Some(remote)) = (build(game), build(&row.version)) {
        if local != remote {
            return Decision::Block("DayZ versions differ. Check for game and server updates.");
        }
    }
    if !owns_dlc {
        return Decision::Block("This server requires additional DLC.");
    }
    if !be
        && row
            .tags
            .split(',')
            .any(|s| s.eq_ignore_ascii_case("battleye"))
    {
        return Decision::Block("Enable BattlEye before joining this server.");
    }
    if build(game).is_none()
        || build(&row.version).is_none()
        || row.locked
        || (subscribe && !consent)
        || !matches!(
            req.status,
            ListStatus::Complete | ListStatus::Confirmed | ListStatus::Manifest { .. }
        )
    {
        return Decision::Review;
    }
    Decision::Launch
}

fn refresh(row: &mut ServerRow) -> Result<(), String> {
    let addr = endpoint(row)?;
    let info = ssq::Client::new(Duration::from_secs(3))
        .map_err(|e| e.to_string())?
        .info(addr)
        .map_err(|_| "Server did not respond. Check the game and query ports.".to_string())?;
    let ext = info.extended_server_info;
    if !info.folder.to_string().eq_ignore_ascii_case("dayz")
        || ext.game_id.is_some_and(|game| game.0 != 221100)
    {
        return Err("The selected endpoint did not identify itself as DayZ.".into());
    }
    if ext
        .port
        .is_none_or(|port| port == 0 || u32::from(port) != row.port)
    {
        return Err("Server could not confirm this game port. Check the server address.".into());
    }
    row.query = addr.to_string();
    row.name = Some(info.name.to_string());
    row.map = steam::map_label(info.map.to_string());
    row.version = build(&info.version.to_string()).unwrap_or_default();
    row.tags = ext
        .keywords
        .map(|s| s.to_string())
        .unwrap_or_else(|| row.tags.clone());
    row.locked = info.visibility;
    row.players = Some(info.players.into());
    row.max_players = Some(info.max_players.into());
    Ok(())
}

pub(in crate::gui) fn resolve(
    row: &mut ServerRow,
    client: Option<&steamworks::Client>,
    peers: impl FnOnce(&ServerRow, &mut Requirements),
) -> Result<Requirements, String> {
    // Favorites and typed addresses can lack Steam's separate query port.
    // Consult recent named snapshots off the UI thread, then fall back to game+1.
    if row.query.is_empty() && row.ip.parse::<std::net::Ipv4Addr>().is_ok() {
        for list in super::super::catalog::PUBLIC {
            if let Some(saved) = list
                .cached_servers()
                .into_iter()
                .find(|r| r.ip == row.ip && r.port == row.port && !r.query.is_empty())
            {
                row.query = saved.query;
                break;
            }
        }
    }
    let had_explicit_query = !row.query.is_empty();
    let addr = endpoint(row)?;
    let mut candidates = vec![addr];
    if !had_explicit_query && row.ip.parse::<std::net::Ipv4Addr>().is_ok() {
        let ip = addr.ip();
        for qp in [27016u16, 27017u16] {
            let cand = SocketAddrV4::new(*ip, qp);
            if !candidates.contains(&cand) {
                candidates.push(cand);
            }
        }
    }
    let live = match a2s_engine::query_direct_any(&candidates, row.port, Duration::from_secs(3)) {
        Ok((win_addr, parsed, rules)) => {
            if parsed.port == 0 || parsed.port != row.port {
                return Err(
                    "Server could not confirm this game port. Check the server address.".into(),
                );
            }
            row.query = win_addr.to_string();
            row.name = parsed.name;
            row.map = parsed.map;
            row.version = build(&parsed.version).unwrap_or_default();
            if !parsed.tags.is_empty() {
                row.tags = parsed.tags;
            }
            row.locked = parsed.locked;
            row.players = parsed.players;
            row.max_players = parsed.max_players;
            row.ping_ms = parsed.ping_ms;
            Ok(rules)
        }
        Err(a2s_engine::DirectQueryError::UnsupportedProtocol) => {
            std::thread::scope(|scope| {
                let rules = scope.spawn(|| query(addr));
                refresh(row)?;
                rules
                    .join()
                    .map_err(|_| "Server query worker stopped".to_string())
            })?
        }
        Err(a2s_engine::DirectQueryError::Fatal(msg)) => return Err(msg),
    };
    let mut result = resolve_setup(
        row,
        || live.and_then(|rules| from_rules(row, &rules)),
        client,
        |req| peers(row, req),
    )?;
    if result.ready()
        && matches!(
            result.status,
            ListStatus::Suggested { .. } | ListStatus::Advertised | ListStatus::Recovered { .. }
        )
        && local::confirmed_order(row, &result)
    {
        result.status = ListStatus::Confirmed;
    }
    Ok(result)
}

impl LauncherApp {
    pub(in crate::gui) fn begin_join(&mut self, row: ServerRow) {
        if self.running {
            self.fail("DayZ is already running or preparing to start.");
            return;
        }
        if self.offline() {
            return;
        }
        self.direct_open = false;
        self.browser.mods = true;
        self.browser.more = false;
        self.review.target = None;
        self.query_requirements(&row);
        self.review.automatic = true;
    }

    pub(in crate::gui) fn subscription_ids(&self, req: &Requirements) -> Vec<u64> {
        let subscribed = self.steam.subscriptions().unwrap_or_default();
        req.items
            .iter()
            .filter_map(|m| m.id)
            .filter(|id| !subscribed.contains(id))
            .collect()
    }

    pub(in crate::gui) fn direct_row(&self, ip: String, port: u16) -> ServerRow {
        let matches =
            |r: &&ServerRow| r.ip == ip && r.port == u32::from(port) && !r.query.is_empty();
        self.servers
            .iter()
            .chain(self.steam.catalogs.values().flat_map(|v| v.parked.iter()))
            .chain(self.browser.favorites.iter())
            .chain(self.session.recent.iter())
            .find(matches)
            .cloned()
            .unwrap_or_else(|| ServerRow {
                ip,
                port: port.into(),
                ..Default::default()
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Requirements {
        Requirements {
            items: vec![Required {
                name: "CF".into(),
                id: Some(42),
                local_path: None,
            }]
            .into(),
            status: ListStatus::Complete,
            verified: false,
            minimum: Some(1),
            overflow: false,
            card: None,
            diff: None,
        }
    }
    #[test]
    fn join_requires_compatible_endpoint_and_explicit_account_consent() {
        let mut r = ServerRow {
            version: "130164484".into(),
            tags: "battleye,mod".into(),
            ..Default::default()
        };
        let mut req = sample();
        let choose = |s: &ServerRow, q: &Requirements, new, consent| {
            decide(s, q, "1.30.164.484", true, true, new, consent)
        };
        assert_eq!(choose(&r, &req, false, false), Decision::Launch);
        assert_eq!(choose(&r, &req, true, false), Decision::Review);
        assert_eq!(choose(&r, &req, true, true), Decision::Launch);
        req.status = ListStatus::Confirmed;
        assert_eq!(choose(&r, &req, false, false), Decision::Launch);
        req.status = ListStatus::Complete;
        assert!(matches!(
            decide(&r, &req, "1.29.163.047", true, true, false, true),
            Decision::Block(_)
        ));
        assert!(matches!(
            decide(&r, &req, "unknown", false, true, false, true),
            Decision::Block(_)
        ));
        assert!(matches!(
            decide(&r, &req, "unknown", true, false, false, true),
            Decision::Block(_)
        ));
        r.locked = true;
        assert_eq!(choose(&r, &req, false, true), Decision::Review);
        r.locked = false;
        for status in [
            ListStatus::TailCut,
            ListStatus::Advertised,
            ListStatus::Incomplete,
            ListStatus::Recovered { advertised: 0 },
            ListStatus::Suggested {
                source: "Steam",
                advertised: 1,
            },
            ListStatus::HistoryOnly,
            ListStatus::ManifestConflict,
            ListStatus::SteamUnavailable { first: 0, count: 1 },
        ] {
            req.status = status;
            assert_eq!(choose(&r, &req, true, true), Decision::Review);
        }
    }
    #[test]
    fn setup_cannot_be_redirected_or_silently_reordered() {
        let mut req = sample();
        let args = vec!["-connect=192.0.2.1:2302".to_string()];
        let check = |req: &Requirements, ids: &[u64], args: &[String]| {
            matches_setup(
                req,
                &ids.iter()
                    .copied()
                    .map(presets::AddonId::Steam)
                    .collect::<Vec<_>>(),
                args,
                "192.0.2.1",
                2302,
            )
        };
        assert!(check(&req, &[42], &args));
        let mut fast_args = args.clone();
        crate::params::apply_fast_join_flags(&mut fast_args, 12);
        assert!(check(&req, &[42], &fast_args));
        assert!(!check(&req, &[43], &args));
        for flag in ["-PORT=9999", "-server", "-connect=other"] {
            assert!(!check(&req, &[42], &[args[0].clone(), flag.to_string()]));
        }
        req.items = vec![].into();
        assert!(check(&req, &[], &args));
        assert!(!check(&req, &[42], &args));
    }

    #[test]
    #[ignore = "Read live DayZ server and Steam metadata only. Never launches or subscribes."]
    fn live_join_decisions() {
        use browser::ServerList;
        let mut catalog = ServerList::Official.cached_servers();
        catalog.extend(ServerList::Community.cached_servers());
        let targets = std::env::var("DAYZ_JOIN_AUDIT").unwrap();
        with_callbacks(None, |client| {
            let steam = client.expect("Steam required");
            let game = crate::locator::GamePaths::locate().unwrap();
            let local_version = crate::gui::status::game_version(&game.game_exe).unwrap();
            println!("Installed DayZ build {local_version}");
            let subscribed = steam
                .ugc()
                .subscribed_items(false)
                .into_iter()
                .map(|id| id.0)
                .collect::<std::collections::HashSet<_>>();
            let mut failures = vec![];
            for endpoint in targets.split(',') {
                let mut row = catalog
                    .iter()
                    .find(|r| r.query == endpoint)
                    .unwrap()
                    .clone();
                let started = std::time::Instant::now();
                let result = resolve(&mut row, Some(steam), |_, _| {});
                let ms = started.elapsed().as_millis();
                let req = match result {
                    Ok(r) => r,
                    Err(e) => {
                        println!("{endpoint} {e}");
                        failures.push(endpoint);
                        continue;
                    }
                };
                let owns = row
                    .required_dlc()
                    .is_none_or(|(id, _)| steam.apps().is_subscribed_app(steamworks::AppId(id)));
                let ids = req.items.iter().filter_map(|m| m.id).collect::<Vec<_>>();
                let missing = ids.iter().filter(|id| !subscribed.contains(id)).count();
                let check =
                    |consent| decide(&row, &req, &local_version, true, owns, missing > 0, consent);
                let details = metadata::audit_items(steam, &req);
                println!("{endpoint} {:?} {ms}ms build={} locked={} official={} slots={} Steam={} unsubscribed={missing} status={:?} default={:?} opt-in={:?}",row.name,row.version,row.locked,req.verified,req.items.len(),details.len(),req.status,check(false),check(true));
                if req.ready() && !ids.is_empty() && missing == 0 && details.len() == ids.len() {
                    // Independent read-only pass. Never invoke the job that can
                    // subscribe, request a download or launch the game.
                    let cancel = std::sync::atomic::AtomicBool::new(false);
                    let checked = std::sync::atomic::AtomicUsize::new(0);
                    let start = std::time::Instant::now();
                    crate::integrity::verify(ids.len(), &cancel, &checked, false, |push| {
                        for &id in &ids {
                            let info = steam
                                .ugc()
                                .item_install_info(steamworks::PublishedFileId(id))
                                .expect("Steam installation missing");
                            push(crate::integrity::Item {
                                folder: info.folder.into(),
                                workshop: Some(id),
                            })?;
                        }
                        Ok(())
                    })
                    .unwrap();
                    println!(
                        "{endpoint} checked {} installed items in {:?} without launch",
                        ids.len(),
                        start.elapsed()
                    );
                }
                if check(true) == Decision::Launch {
                    assert!(req.ready() && !row.locked && owns);
                    assert_eq!(ids.len(), details.len());
                    let args = crate::params::compose(
                        "-connect=old -port=42",
                        Vec::new(),
                        None,
                        Some((&row.ip, row.port as u16)),
                    );
                    let order = ids
                        .iter()
                        .copied()
                        .map(presets::AddonId::Steam)
                        .collect::<Vec<_>>();
                    assert!(matches_setup(&req, &order, &args, &row.ip, row.port as u16));
                }
                if missing > 0 || row.locked || !req.ready() {
                    assert_ne!(check(false), Decision::Launch);
                }
            }
            assert!(failures.is_empty(), "unavailable: {failures:?}");
        });
    }
}
