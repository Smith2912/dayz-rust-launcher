//! Opt-in single-server slot watcher using the lightweight multi-socket A2S engine.
//! Polls only one server every ~3s when explicitly enabled by the user.
use super::{a2s_engine, GuiEvent, ServerRow};
use std::{
    net::Ipv4Addr,
    sync::mpsc,
    time::{Duration, Instant},
};

const WATCHER_GEN_BASE: u64 = 0x5741_5443_0000_0000;
const PROBE_INTERVAL: Duration = Duration::from_secs(3);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WatchState {
    Watching,
    SlotOpened { players: u32, max_players: u32 },
}

#[derive(Clone, Debug)]
pub struct WatchedServer {
    pub row: ServerRow,
    pub ip_u32: u32,
    pub query_port: u16,
    pub auto_join: bool,
    pub last_probe: Option<Instant>,
    pub last_reply: Option<Instant>,
    pub last_players: Option<(u32, u32)>,
    pub state: WatchState,
}

#[derive(Default)]
pub struct SlotWatcher {
    pub target: Option<WatchedServer>,
    seq: u64,
}

impl SlotWatcher {
    pub fn start(&mut self, row: ServerRow, auto_join: bool) -> Result<(), &'static str> {
        let ip: Ipv4Addr = row.ip.parse().map_err(|_| "Invalid server IPv4 address.")?;
        if ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast() {
            return Err("Invalid server IPv4 address.");
        }
        let game_port = u16::try_from(row.port).map_err(|_| "Invalid server port.")?;
        if game_port == 0 {
            return Err("Invalid server port.");
        }
        let query_port = row
            .query
            .rsplit_once(':')
            .and_then(|(_, p)| p.parse::<u16>().ok())
            .filter(|&p| p != 0)
            .or_else(|| game_port.checked_add(1))
            .unwrap_or(game_port);
        let last_players = row.players.zip(row.max_players);
        self.target = Some(WatchedServer {
            row,
            ip_u32: u32::from(ip),
            query_port,
            auto_join,
            last_probe: None,
            last_reply: None,
            last_players,
            state: WatchState::Watching,
        });
        Ok(())
    }

    pub fn stop(&mut self) {
        self.target = None;
    }

    pub fn is_watching(&self, row: &ServerRow) -> bool {
        self.target
            .as_ref()
            .is_some_and(|t| t.row.ip == row.ip && t.row.port == row.port)
    }

    pub fn set_auto_join(&mut self, on: bool) {
        if let Some(t) = self.target.as_mut() {
            t.auto_join = on;
        }
    }

    pub(super) fn tick(
        &mut self,
        engine: &a2s_engine::Engine,
        tx: &mpsc::Sender<GuiEvent>,
        ctx: &egui::Context,
    ) {
        let Some(t) = self.target.as_mut() else {
            return;
        };
        if t.state != WatchState::Watching {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(500));
        if t.last_probe.is_none_or(|p| p.elapsed() >= PROBE_INTERVAL) {
            self.seq = self.seq.wrapping_add(1);
            t.last_probe = Some(Instant::now());
            engine.enqueue_details(
                WATCHER_GEN_BASE.wrapping_add(self.seq),
                vec![(t.ip_u32, t.query_port, t.row.port)],
                tx.clone(),
                Some(ctx.clone()),
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_detail(
        &mut self,
        ip: &str,
        port: u32,
        name: &str,
        map: &str,
        players: u32,
        max_players: u32,
        ping: u32,
    ) -> Option<(ServerRow, bool)> {
        let t = self.target.as_mut()?;
        if t.state != WatchState::Watching || t.row.ip != ip || t.row.port != port {
            return None;
        }
        t.last_reply = Some(Instant::now());
        t.last_players = Some((players, max_players));
        if !name.is_empty() {
            t.row.name = Some(name.to_owned());
        }
        if !map.is_empty() {
            t.row.map = map.to_owned();
        }
        t.row.players = Some(players);
        t.row.max_players = Some(max_players);
        t.row.ping_ms = Some(ping);
        t.row.rebuild_index();

        if max_players > 0 && players < max_players {
            t.state = WatchState::SlotOpened {
                players,
                max_players,
            };
            return Some((t.row.clone(), t.auto_join));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full_row() -> ServerRow {
        ServerRow {
            ip: "192.0.2.44".into(),
            port: 2302,
            query: "192.0.2.44:27016".into(),
            name: Some("Full Server".into()),
            map: "Chernarusplus".into(),
            players: Some(60),
            max_players: Some(60),
            ..Default::default()
        }
    }

    #[test]
    fn watcher_transitions_once_on_open_slot_and_ignores_others() {
        let mut w = SlotWatcher::default();
        w.start(full_row(), false).unwrap();
        assert!(w.is_watching(&full_row()));

        // Unrelated server ignored.
        assert!(w
            .on_detail("192.0.2.99", 2302, "Other", "Livonia", 1, 60, 20)
            .is_none());

        // Still full -> keep watching.
        assert!(w
            .on_detail("192.0.2.44", 2302, "Full Server", "Chernarusplus", 60, 60, 35)
            .is_none());
        assert_eq!(
            w.target.as_ref().unwrap().state,
            WatchState::Watching
        );

        // Toggle auto_join and open a slot.
        w.set_auto_join(true);
        let opened = w
            .on_detail("192.0.2.44", 2302, "Full Server", "Chernarusplus", 59, 60, 32)
            .unwrap();
        assert!(opened.1);
        assert_eq!(opened.0.players, Some(59));
        assert_eq!(
            w.target.as_ref().unwrap().state,
            WatchState::SlotOpened {
                players: 59,
                max_players: 60
            }
        );

        // Does not fire a second time after SlotOpened.
        assert!(w
            .on_detail("192.0.2.44", 2302, "Full Server", "Chernarusplus", 58, 60, 32)
            .is_none());

        w.stop();
        assert!(w.target.is_none());
    }
}
