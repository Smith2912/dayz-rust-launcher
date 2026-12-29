//! Zero-wait streaming Steamworks directory feeder for the custom UDP A2S engine.
//! Immediately drains `GetServerDetails(i)` into `a2s_engine` with zero 600ms
//! freeze stall, releases Steam sockets as soon as stable (120ms), and auto-retries
//! once on Steam CM 0-count responses.
use super::{a2s_engine::Engine, browser::ServerList, GuiEvent};
use rustc_hash::FxHashSet;
use std::{
    cell::Cell,
    net::Ipv4Addr,
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};
use steamworks::{sys as sdk, Client};

type Api = *mut sdk::ISteamMatchmakingServers;
type Request = sdk::HServerListRequest;
type Endpoint = (u32, u16);

#[repr(C)]
struct DirectoryTable {
    ok: extern "C" fn(*mut DirectoryListener, Request, i32),
    failed: extern "C" fn(*mut DirectoryListener, Request, i32),
    done: extern "C" fn(*mut DirectoryListener, Request, i32),
}
#[repr(C)]
struct DirectoryListener {
    table: &'static DirectoryTable,
    responded: Cell<Vec<i32>>,
}
extern "C" fn directory_response(this: *mut DirectoryListener, _: Request, index: i32) {
    let responses = unsafe { &(*this).responded };
    let mut indices = responses.take();
    indices.push(index);
    responses.set(indices);
}
extern "C" fn ignore(_: *mut DirectoryListener, _: Request, _: i32) {}
static DIRECTORY: DirectoryTable = DirectoryTable {
    ok: directory_response,
    failed: ignore,
    done: ignore,
};

pub(super) struct Refresh {
    _client: Client,
    api: Api,
    listener: Box<DirectoryListener>,
    request: Request,
    list: ServerList,
    generation: u64,
    engine: Arc<Engine>,
    count: i32,
    cursor: i32,
    stable: Instant,
    started: Instant,
    unique: FxHashSet<Endpoint>,
    attempts: u8,
    retry_at: Option<Instant>,
    finished: bool,
}

impl Refresh {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        client: Client,
        list: ServerList,
        generation: u64,
        engine: Arc<Engine>,
        tx: mpsc::Sender<GuiEvent>,
        ctx: Option<egui::Context>,
        speed: super::NetworkSpeed,
        seed_endpoints: Vec<Endpoint>,
    ) -> Option<Self> {
        let api = unsafe { sdk::SteamAPI_SteamMatchmakingServers_v002() };
        if api.is_null() {
            return None;
        }
        let mut listener = Box::new(DirectoryListener {
            table: &DIRECTORY,
            responded: Cell::default(),
        });
        let request = start_steam_request(api, list, &mut listener)?;
        engine.begin(generation, tx, ctx, speed, false);
        let mut unique = FxHashSet::default();
        if !seed_endpoints.is_empty() {
            let mut burst = Vec::with_capacity(seed_endpoints.len());
            for ep in seed_endpoints {
                if unique.insert(ep) {
                    burst.push(ep);
                }
            }
            // Tier 0 burst for Favorites / cached rows at t=0ms (GUI mode only).
            engine.enqueue(generation, burst, 0, list == ServerList::Official);
        }
        let now = Instant::now();
        Some(Self {
            _client: client,
            api,
            listener,
            request,
            list,
            generation,
            engine,
            count: 0,
            cursor: 0,
            stable: now,
            started: now,
            unique,
            attempts: 1,
            retry_at: None,
            finished: false,
        })
    }

    fn release(&mut self) {
        if !self.request.is_null() {
            unsafe {
                sdk::SteamAPI_ISteamMatchmakingServers_CancelQuery(self.api, self.request);
                sdk::SteamAPI_ISteamMatchmakingServers_ReleaseRequest(self.api, self.request);
            }
            self.request = std::ptr::null_mut();
        }
    }

    fn endpoint(&self, index: i32) -> Option<Endpoint> {
        if !(0..self.count).contains(&index) {
            return None;
        }
        let item = unsafe {
            sdk::SteamAPI_ISteamMatchmakingServers_GetServerDetails(self.api, self.request, index)
                .as_ref()
                .copied()?
        };
        let e = (item.m_NetAdr.m_unIP, item.m_NetAdr.m_usQueryPort);
        let ip = Ipv4Addr::from(e.0);
        (e.1 != 0
            && !ip.is_unspecified()
            && !ip.is_broadcast()
            && !ip.is_multicast()
            && !ip.is_loopback()
            && !ip.is_private()
            && !ip.is_link_local())
        .then_some(e)
    }

    pub fn is_official(&self) -> bool {
        self.list == ServerList::Official
    }

    /// Returns `true` when the directory feed is complete (the UDP engine may
    /// still be draining queued/inflight queries and will send `ListFinished`).
    pub fn tick(&mut self) -> bool {
        if self.finished {
            return true;
        }
        // Waiting to retry once after a Steam CM 0-count response.
        if let Some(at) = self.retry_at {
            if Instant::now() < at {
                return false;
            }
            self.retry_at = None;
            if let Some(req) = start_steam_request(self.api, self.list, &mut self.listener) {
                self.request = req;
                self.count = 0;
                self.cursor = 0;
                self.started = Instant::now();
                self.stable = self.started;
                self.attempts += 1;
            } else {
                self.engine.mark_directory_done(self.generation);
                self.finished = true;
                return true;
            }
        }
        if self.request.is_null() {
            self.engine.mark_directory_done(self.generation);
            self.finished = true;
            return true;
        }

        let count = unsafe {
            sdk::SteamAPI_ISteamMatchmakingServers_GetServerCount(self.api, self.request)
        };
        if count != self.count {
            self.count = count;
            self.stable = Instant::now();
        }
        // Drain any newly discovered directory endpoints straight into a2s_engine immediately.
        let mut batch = Vec::new();
        let priority = u8::from(!self.is_official());
        let verify_official = self.is_official();
        let start = Instant::now();
        while self.cursor < self.count {
            if let Some(ep) = self.endpoint(self.cursor) {
                if self.unique.insert(ep) {
                    batch.push(ep);
                }
            }
            self.cursor += 1;
            if self.cursor % 128 == 0 && start.elapsed() >= Duration::from_millis(2) {
                break;
            }
        }
        // Clear listener indices so the Cell<Vec<i32>> doesn't grow unbounded.
        let _ = self.listener.responded.take();
        if !batch.is_empty() {
            self.engine
                .enqueue(self.generation, batch, priority, verify_official);
        }

        let active = unsafe {
            sdk::SteamAPI_ISteamMatchmakingServers_IsRefreshing(self.api, self.request)
        };
        // Never abort on `!active` during the first 4s when count is still 0:
        // Steamworks can briefly report !IsRefreshing before the CM replies.
        let elapsed = self.started.elapsed();
        let done_streaming = self.cursor >= self.count
            && ((count > 0 && (!active || self.stable.elapsed() >= Duration::from_millis(120)))
                || elapsed >= Duration::from_secs(12)
                || (count == 0 && !active && elapsed >= Duration::from_secs(4)));
        if !done_streaming {
            return false;
        }

        self.release();
        if count == 0 && self.attempts < 3 {
            tracing::warn!(
                "{:?} Steam directory returned 0 entries after {:?}; scheduling auto-retry",
                self.list,
                elapsed
            );
            self.retry_at = Some(Instant::now() + Duration::from_millis(800));
            return false;
        }
        tracing::info!(
            "{:?} Steam directory: {} entries streamed in {:?}",
            self.list,
            self.unique.len(),
            self.started.elapsed()
        );
        self.engine.mark_directory_done(self.generation);
        self.finished = true;
        true
    }
}

fn start_steam_request(
    api: Api,
    list: ServerList,
    listener: &mut Box<DirectoryListener>,
) -> Option<Request> {
    let mut filters = super::steam::filters(list)
        .into_iter()
        .map(|(key, value)| {
            let mut f = sdk::MatchMakingKeyValuePair_t {
                m_szKey: [0; 256],
                m_szValue: [0; 256],
            };
            for (dst, b) in f.m_szKey.iter_mut().zip(key.bytes()) {
                *dst = b as i8
            }
            for (dst, b) in f.m_szValue.iter_mut().zip(value.bytes()) {
                *dst = b as i8
            }
            f
        })
        .collect::<Vec<_>>();
    let request = unsafe {
        sdk::SteamAPI_ISteamMatchmakingServers_RequestInternetServerList(
            api,
            super::steam::DAYZ,
            &mut filters.as_mut_ptr(),
            filters.len() as u32,
            (&mut **listener as *mut DirectoryListener).cast(),
        )
    };
    (!request.is_null()).then_some(request)
}

impl Drop for Refresh {
    fn drop(&mut self) {
        self.release();
        if !self.finished {
            self.engine.cancel(self.generation);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unique_dedup_hash_works() {
        let mut set = FxHashSet::default();
        assert!(set.insert((0x7f000001, 27016)));
        assert!(!set.insert((0x7f000001, 27016)));
        assert!(set.insert((0x7f000001, 27017)));
    }
}
