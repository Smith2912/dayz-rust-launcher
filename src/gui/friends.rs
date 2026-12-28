//! Zero-cost Steam Friends-on-server radar using local ISteamFriends state.
//! Never persists friend Steam IDs or persona names to disk.
use super::{steam, ServerRow};
use rustc_hash::FxHashMap;
use std::{
    net::Ipv4Addr,
    time::{Duration, Instant},
};

const POLL_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FriendServer {
    pub ip: Ipv4Addr,
    pub game_port: u16,
    pub query_port: u16,
    pub friends: Vec<String>,
}

#[derive(Default)]
pub struct FriendsRadar {
    by_game_ep: FxHashMap<(u32, u16), Vec<String>>,
    by_query_ep: FxHashMap<(u32, u16), Vec<String>>,
    pub servers: Vec<FriendServer>,
    last_poll: Option<Instant>,
    pub rev: u64,
}

impl FriendsRadar {
    pub fn poll(&mut self, client: &steamworks::Client, force: bool) -> bool {
        if !force
            && self
                .last_poll
                .is_some_and(|t| t.elapsed() < POLL_INTERVAL)
        {
            return false;
        }
        self.last_poll = Some(Instant::now());
        let api = client.friends();
        let mut entries = Vec::new();
        for friend in api.get_friends(steamworks::FriendFlags::IMMEDIATE) {
            let Some(game) = friend.game_played() else {
                continue;
            };
            if game.game.app_id() != steamworks::AppId(steam::DAYZ) {
                continue;
            }
            if game.game_address.is_unspecified() || (game.game_port == 0 && game.query_port == 0) {
                continue;
            }
            let display = friend.nick_name().unwrap_or_else(|| friend.name());
            entries.push((game.game_address, game.game_port, game.query_port, display));
        }
        self.apply_snapshot(entries)
    }

    pub fn apply_snapshot(&mut self, entries: Vec<(Ipv4Addr, u16, u16, String)>) -> bool {
        let mut next: Vec<FriendServer> = Vec::new();
        for (ip, game_port, query_port, raw_name) in entries {
            if ip.is_unspecified() || (game_port == 0 && query_port == 0) {
                continue;
            }
            let name = raw_name.trim();
            let name = if name.is_empty() {
                "Friend".to_owned()
            } else {
                name.to_owned()
            };
            let existing = next.iter_mut().find(|s| {
                s.ip == ip
                    && ((game_port != 0 && s.game_port != 0 && s.game_port == game_port)
                        || (query_port != 0 && s.query_port != 0 && s.query_port == query_port)
                        || (s.game_port == game_port && s.query_port == query_port))
            });
            if let Some(s) = existing {
                if s.game_port == 0 && game_port != 0 {
                    s.game_port = game_port;
                }
                if s.query_port == 0 && query_port != 0 {
                    s.query_port = query_port;
                }
                s.friends.push(name);
            } else {
                next.push(FriendServer {
                    ip,
                    game_port,
                    query_port,
                    friends: vec![name],
                });
            }
        }
        for s in &mut next {
            s.friends.sort_unstable();
            s.friends.dedup();
        }
        next.sort_unstable_by_key(|s| (u32::from(s.ip), s.game_port, s.query_port));
        if next == self.servers {
            return false;
        }
        self.by_game_ep.clear();
        self.by_query_ep.clear();
        for s in &next {
            let ip_u32 = u32::from(s.ip);
            if s.game_port != 0 {
                self.by_game_ep.insert((ip_u32, s.game_port), s.friends.clone());
            }
            if s.query_port != 0 {
                self.by_query_ep
                    .insert((ip_u32, s.query_port), s.friends.clone());
            }
        }
        self.servers = next;
        self.rev = self.rev.wrapping_add(1);
        true
    }

    #[inline]
    pub fn friends_for(&self, row: &ServerRow) -> &[String] {
        if self.by_game_ep.is_empty() && self.by_query_ep.is_empty() {
            return &[];
        }
        let ip_u32 = if row.indexed {
            row.index.ip_u32
        } else {
            row.ip.parse::<Ipv4Addr>().map(u32::from).unwrap_or(0)
        };
        if ip_u32 == 0 {
            return &[];
        }
        if let Ok(port) = u16::try_from(row.port) {
            if port != 0 {
                if let Some(names) = self.by_game_ep.get(&(ip_u32, port)) {
                    return names;
                }
            }
        }
        let qport = if row.indexed {
            row.index.query_port
        } else {
            row.query
                .rsplit_once(':')
                .and_then(|(_, p)| p.parse::<u16>().ok())
                .unwrap_or(0)
        };
        if qport != 0 {
            if let Some(names) = self.by_query_ep.get(&(ip_u32, qport)) {
                return names;
            }
        }
        &[]
    }

    #[inline]
    pub fn has_friends(&self, row: &ServerRow) -> bool {
        !self.friends_for(row).is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedups_merges_ports_and_tracks_rev() {
        let mut radar = FriendsRadar::default();
        let ip = Ipv4Addr::new(192, 0, 2, 10);
        let changed = radar.apply_snapshot(vec![
            (ip, 2302, 27016, "Bob".into()),
            (ip, 2302, 0, "Alice".into()),
            (ip, 0, 27016, "Bob".into()),
            (ip, 2302, 27016, "   ".into()),
        ]);
        assert!(changed);
        assert_eq!(radar.rev, 1);
        assert_eq!(radar.servers.len(), 1);
        assert_eq!(radar.servers[0].friends, vec!["Alice", "Bob", "Friend"]);

        // Same snapshot does not bump rev.
        let changed_again = radar.apply_snapshot(vec![
            (ip, 2302, 27016, "Alice".into()),
            (ip, 2302, 27016, "Bob".into()),
            (ip, 2302, 27016, "Friend".into()),
        ]);
        assert!(!changed_again);
        assert_eq!(radar.rev, 1);

        // Lookup by game port.
        let mut row = ServerRow {
            ip: "192.0.2.10".into(),
            port: 2302,
            ..Default::default()
        };
        row.rebuild_index();
        assert!(radar.has_friends(&row));
        assert_eq!(radar.friends_for(&row), &["Alice", "Bob", "Friend"]);

        // Fallback lookup by query port when game port differs or is unknown.
        let mut qrow = ServerRow {
            ip: "192.0.2.10".into(),
            port: 2402,
            query: "192.0.2.10:27016".into(),
            ..Default::default()
        };
        qrow.rebuild_index();
        assert_eq!(radar.friends_for(&qrow), &["Alice", "Bob", "Friend"]);

        // Unrelated server returns empty slice.
        let mut other = ServerRow {
            ip: "192.0.2.99".into(),
            port: 2302,
            ..Default::default()
        };
        other.rebuild_index();
        assert!(!radar.has_friends(&other));
        assert!(radar.friends_for(&other).is_empty());
    }

    #[test]
    fn ignores_invalid_endpoints_and_bumps_on_leave() {
        let mut radar = FriendsRadar::default();
        assert!(!radar.apply_snapshot(vec![
            (Ipv4Addr::UNSPECIFIED, 2302, 27016, "Ghost".into()),
            (Ipv4Addr::new(198, 51, 100, 1), 0, 0, "Menu".into()),
        ]));
        assert_eq!(radar.rev, 0);

        let ip = Ipv4Addr::new(198, 51, 100, 2);
        assert!(radar.apply_snapshot(vec![(ip, 2302, 27016, "Alice".into())]));
        assert_eq!(radar.rev, 1);
        assert!(radar.apply_snapshot(vec![]));
        assert_eq!(radar.rev, 2);
        assert!(radar.servers.is_empty());
    }
}
