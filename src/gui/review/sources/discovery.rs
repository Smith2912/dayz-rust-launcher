//! Peer lookup is opt-in. Local evidence never leaves this machine without a
//! separate confirmation to serve one specific order during this session.
use super::*;
use ring::{
    digest, hmac,
    rand::{SecureRandom, SystemRandom},
};
use std::{net::Ipv4Addr, sync::mpsc};
mod network;
mod wire;
pub(in crate::gui) use network::Peers;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(in crate::gui) enum Mode {
    #[default]
    Off,
    Lan,
    Internet,
}
fn setting() -> Result<PathBuf> {
    session::path("peer-mode-v1.json").context("Missing local app data")
}
fn configured() -> Mode {
    setting()
        .ok()
        .and_then(|p| fs::File::open(p).ok())
        .and_then(|f| read_json(f).ok())
        .unwrap_or_default()
}
type Key = [u8; 32];
fn public(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        || a == 0
        || a >= 224
        || (a == 100 && (64..128).contains(&b))
        || (a == 198 && (b == 18 || b == 19))
        || (a == 192 && b == 0 && c == 0))
}
fn key(row: &ServerRow) -> Option<Key> {
    let addr = game(row).ok()?;
    let version = norm_version(&row.version);
    if row.locked
        || addr.port() == 0
        || !public(*addr.ip())
        || row.map.is_empty()
        || version.is_empty()
    {
        return None;
    }
    let payload = serde_json::to_vec(&(
        "dayz-launcher-rs/peer/v1",
        addr,
        endpoint(row).ok()?.port(),
        row.display_name()?,
        &row.map,
        &version,
    ))
    .ok()?;
    digest::digest(&digest::SHA256, &payload)
        .as_ref()
        .try_into()
        .ok()
}

fn signing_seed(server: &Key) -> Result<Key> {
    let file = session::path("peer-secret-v1.json").context("No local app data")?;
    let seed: [u8; 32] = match fs::File::open(&file) {
        Ok(f) => read_json(f)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut seed = [0; 32];
            SystemRandom::new()
                .fill(&mut seed)
                .map_err(|_| anyhow!("Could not create local ID"))?;
            session::store(&file, &seed)?;
            seed
        }
        Err(e) => return Err(e.into()),
    };
    let k = hmac::Key::new(hmac::HMAC_SHA256, &seed);

    Ok(hmac::sign(&k, server)
        .as_ref()
        .try_into()
        .expect("SHA256 output"))
}

pub(in crate::gui) struct Editor {
    pub last: Option<(u64, Vec<u64>)>,
    pub message: String,
    pending: Option<mpsc::Receiver<Result<()>>>,
    server: Option<Key>,
}
impl Editor {
    pub(in crate::gui) fn open(row: &ServerRow) -> Self {
        Self {
            last: local::last(row),
            message: String::new(),
            pending: None,
            server: key(row),
        }
    }
    pub(in crate::gui) fn public_server(&self) -> bool {
        self.server.is_some()
    }
    pub(in crate::gui) fn shareable(&self, peers: &Peers) -> bool {
        peers.mode() != Mode::Off
            && self.server.is_some()
            && self.pending.is_none()
            && self
                .last
                .as_ref()
                .is_some_and(|(at, _)| wire::fresh(*at, now()))
    }
    pub(in crate::gui) fn confirm(
        &mut self,
        row: &ServerRow,
        share: bool,
        peers: &Peers,
    ) -> Result<()> {
        let (at, mods) = self.last.as_ref().context("No previous setup")?;
        ensure!(!share || self.shareable(peers), "Choose a peer mode first");
        local::confirm(row, *at, mods)?;
        self.message = "Successful join saved locally.".into();
        if share {
            let server = self.server.context("Private server")?;
            ensure!(key(row) == Some(server), "Server changed");
            self.pending = Some(peers.publish(server, *at, mods.clone())?);
            self.message = "Saved locally. Starting peer sharing…".into();
        }
        Ok(())
    }
    pub(in crate::gui) fn poll(&mut self) -> bool {
        let Some(rx) = &self.pending else {
            return false;
        };
        self.message = match rx.try_recv() {
            Ok(Ok(())) => {
                "Sharing until you disable peers, close the launcher or the 24-hour limit expires."
                    .into()
            }
            Err(mpsc::TryRecvError::Empty) => return true,
            Ok(Err(e)) => format!("Saved locally. Cannot share: {e}"),
            Err(_) => "Saved locally. Peer sharing stopped.".into(),
        };
        self.pending = None;
        false
    }
}
#[cfg(test)]
mod tests {
    use super::super::tests::{req, row};
    use super::*;
    #[test]
    #[ignore = "Requires a dedicated empty test profile"]
    fn isolated_peer_profile() -> Result<()> {
        let profile = PathBuf::from(std::env::var("LOCALAPPDATA")?);
        ensure!(
            profile.file_name() == Some(std::ffi::OsStr::new("peer-test-profile"))
                && !profile.exists(),
            "Use an unused isolated profile"
        );
        fs::create_dir(&profile)?;
        let mut s = row();
        s.ip = "8.8.8.8".into();
        let full = req(&[1, 2, 3, 4], 4);
        let cut = || Ok(req(&[1, 2], 4));
        session::store(
            &session::path("community-discovery.json").unwrap(),
            &"https://old.invalid",
        )?;
        let mut peers = Peers::restore();
        assert_eq!(configured(), Mode::Off);
        assert!(!resolve(&s, cut).unwrap().ready());
        local::record_launch(&s, &full)?;
        assert!(!resolve(&s, cut).unwrap().ready());
        let mut editor = Editor::open(&s);
        assert!(!editor.shareable(&peers));
        assert!(editor.confirm(&s, true, &peers).is_err());
        assert!(!resolve(&s, cut).unwrap().ready());
        editor.confirm(&s, false, &peers)?;
        remember(&s, &req(&[1, 2, 3, 5], 4))?;
        let restored = resolve(&s, cut).unwrap();
        assert_eq!(restored.items[3].id, Some(4));
        assert!(matches!(restored.status, ListStatus::Suggested { .. }));
        assert!(!resolve(&s, || Err("timeout".to_string())).unwrap().ready());
        peers.configure(Mode::Lan)?;
        assert_eq!(configured(), Mode::Lan);
        assert!(Editor::open(&s).shareable(&peers));
        let seed = signing_seed(&key(&s).unwrap())?;
        assert_eq!(signing_seed(&key(&s).unwrap())?, seed);
        assert_ne!(signing_seed(&[0; 32])?, seed);
        peers.configure(Mode::Off)?;
        assert_eq!(configured(), Mode::Off);
        assert!(!Editor::open(&s).shareable(&peers));
        println!("Legacy URL never opted in. Launch alone rejected. Local confirmation worked, mode persisted and disabled.");
        Ok(())
    }

    #[test]
    fn private_locked_or_incomplete_identity_is_excluded() {
        let mut s = row();
        for ip in [
            "0.0.0.0",
            "127.0.0.1",
            "172.16.0.2",
            "192.168.0.2",
            "169.254.1.2",
            "100.64.0.1",
            "192.0.2.1",
            "224.0.0.1",
        ] {
            s.ip = ip.into();
            assert!(key(&s).is_none());
        }
        s.ip = "8.8.8.8".into();
        let first = key(&s).unwrap();
        s.locked = true;
        assert!(key(&s).is_none());
        s.locked = false;
        s.query = "8.8.8.8:27016".into();
        assert_ne!(key(&s).unwrap(), first);
        s.name = None;
        assert!(key(&s).is_none());
    }

    #[test]
    fn peer_key_matches_dotted_and_undotted_versions() {
        let mut s = row();
        s.ip = "8.8.8.8".into();
        s.version = "1.30.164484".into();
        let k_dotted = key(&s).expect("dotted key");
        s.version = "130164484".into();
        let k_undotted = key(&s).expect("undotted key");
        assert_eq!(k_dotted, k_undotted);
        s.version = "1.29.164484".into();
        assert_ne!(key(&s).expect("other key"), k_dotted);
        s.version = "".into();
        assert!(key(&s).is_none());
        s.version = "...".into();
        assert!(key(&s).is_none());
    }
}
