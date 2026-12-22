//! Public DayZ browser. Steam supplies the directory and performs every ping.
//! Keep the SDK and its callbacks on the same thread as Client::run_callbacks.
//! steamworks 0.13's high-level wrappers don't expose CancelQuery or the
//! PingServer handle, so isolate those Windows x64 SDK calls in this module.
use super::{browser::ServerList, review, GuiEvent, ServerRow};
use std::{
    cell::Cell,
    collections::{HashSet, VecDeque},
    net::Ipv4Addr,
    sync::mpsc,
    time::{Duration, Instant},
};
use steamworks::{sys as sdk, Client};
type Api = *mut sdk::ISteamMatchmakingServers;
type Request = sdk::HServerListRequest;
type Endpoint = (u32, u16);

// These two callback objects match isteammatchmaking.h, in virtual method order.
// The Windows x64 C and C++ member calling conventions use the same ABI.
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
    // A populated name alone may be old. Only count successful callbacks
    // on this specific request, and perform SDK reads outside the callback.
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

#[repr(C)]
struct ReplyTable {
    ok: extern "C" fn(*mut Reply, *const sdk::gameserveritem_t),
    failed: extern "C" fn(*mut Reply),
}
#[repr(C)]
struct Reply {
    table: &'static ReplyTable,
    outcome: Cell<Option<Option<sdk::gameserveritem_t>>>,
}
extern "C" fn responded(this: *mut Reply, data: *const sdk::gameserveritem_t) {
    // Steam lends the server item only for this callback. Copy before return.
    unsafe {
        (*this).outcome.set(Some(data.as_ref().copied()));
    }
}
extern "C" fn failed(this: *mut Reply) {
    unsafe {
        (*this).outcome.set(Some(None));
    }
}
static REPLY: ReplyTable = ReplyTable {
    ok: responded,
    failed,
};
struct Ping {
    endpoint: Endpoint,
    handle: sdk::HServerQuery,
    reply: Box<Reply>,
    started: Instant,
    retry: bool,
}

fn field<const N: usize>(raw: [i8; N]) -> String {
    let bytes = raw.map(|b| b as u8);
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(N);
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}
fn as_row(raw: sdk::gameserveritem_t, endpoint: Endpoint) -> Option<ServerRow> {
    if raw.m_nAppID != super::steam::DAYZ
        || !raw.m_bHadSuccessfulResponse
        || raw.m_NetAdr.m_usConnectionPort == 0
        || raw.m_NetAdr.m_unIP != endpoint.0
    {
        return None;
    }
    let ip = Ipv4Addr::from(endpoint.0).to_string();
    let row = ServerRow {
        query: format!("{ip}:{}", endpoint.1),
        ip,
        port: raw.m_NetAdr.m_usConnectionPort.into(),
        name: Some(field(raw.m_szServerName)),
        map: super::steam::map_label(field(raw.m_szMap)),
        players: raw.m_nPlayers.try_into().ok(),
        max_players: raw.m_nMaxPlayers.try_into().ok(),
        ping_ms: raw.m_nPing.try_into().ok(),
        fav: false,
        locked: raw.m_bPassword,
        tags: field(raw.m_szGameTags),
        version: raw.m_nServerVersion.to_string(),
    };
    row.display_name().is_some().then_some(row)
}

pub(super) struct Refresh {
    // Keeps Steam initialized until Drop has cancelled all outstanding callbacks.
    _client: Client,
    api: Api,
    listener: Box<DirectoryListener>,
    request: Request,
    list: ServerList,
    generation: u64,
    tx: mpsc::Sender<GuiEvent>,
    verify: Option<mpsc::Sender<Result<ServerRow, String>>>,
    count: i32,
    cursor: i32,
    stable: Instant,
    frozen: bool,
    queued: VecDeque<(Endpoint, bool)>,
    unique: HashSet<Endpoint>,
    pending: Vec<Ping>,
    started: Instant,
    last: Instant,
    credit: f64,
    good: usize,
    retries: usize,
}

impl Refresh {
    pub fn new(
        client: Client,
        list: ServerList,
        generation: u64,
        tx: mpsc::Sender<GuiEvent>,
    ) -> Option<Self> {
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
        let mut listener = Box::new(DirectoryListener {
            table: &DIRECTORY,
            responded: Cell::default(),
        });
        let api = unsafe { sdk::SteamAPI_SteamMatchmakingServers_v002() };
        if api.is_null() {
            return None;
        }
        // Steam copies the filters on this call. Keep the boxed listener alive
        // until ReleaseRequest, even if the user closes the launcher early.
        let request = unsafe {
            sdk::SteamAPI_ISteamMatchmakingServers_RequestInternetServerList(
                api,
                super::steam::DAYZ,
                &mut filters.as_mut_ptr(),
                filters.len() as u32,
                (&mut *listener as *mut DirectoryListener).cast(),
            )
        };
        if request.is_null() {
            return None;
        }
        let now = Instant::now();
        let verify =
            (list == ServerList::Official).then(|| review::verified_list(tx.clone(), generation));
        Some(Self {
            _client: client,
            api,
            listener,
            request,
            list,
            generation,
            tx,
            verify,
            count: 0,
            cursor: 0,
            stable: now,
            frozen: false,
            queued: VecDeque::new(),
            unique: HashSet::new(),
            pending: vec![],
            started: now,
            last: now,
            credit: 0.,
            good: 0,
            retries: 0,
        })
    }
    fn release(&mut self) {
        if !self.request.is_null() {
            unsafe {
                if !self.frozen {
                    sdk::SteamAPI_ISteamMatchmakingServers_CancelQuery(self.api, self.request);
                }
                sdk::SteamAPI_ISteamMatchmakingServers_ReleaseRequest(self.api, self.request);
            }
            self.request = std::ptr::null_mut();
        }
    }
    fn entry(&self, index: i32) -> Option<(Endpoint, sdk::gameserveritem_t)> {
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
        .then_some((e, item))
    }
    fn directory(&mut self) {
        if self.request.is_null() {
            return;
        }
        // Let the master list settle before scheduling individual pings.
        // CancelQuery stops that queue without releasing the directory handle.
        if !self.frozen {
            let count = unsafe {
                sdk::SteamAPI_ISteamMatchmakingServers_GetServerCount(self.api, self.request)
            };
            if count != self.count {
                self.count = count;
                self.stable = Instant::now();
            }
            // Stream any fresh replies that arrived while the directory was
            // growing. Mark them handled so they won't be pinged a second time.
            for index in self.listener.responded.take() {
                if let Some((e, item)) = self.entry(index) {
                    if let Some(row) = as_row(item, e) {
                        if self.unique.insert(e) {
                            self.deliver(row);
                        }
                    }
                }
            }
            let active = unsafe {
                sdk::SteamAPI_ISteamMatchmakingServers_IsRefreshing(self.api, self.request)
            };
            if active
                && self.started.elapsed() < Duration::from_secs(12)
                && (count <= 0
                    || count < 10_000
                        && self.stable.elapsed()
                            < Duration::from_millis(if self.is_official() { 180 } else { 600 }))
            {
                return;
            }
            unsafe {
                sdk::SteamAPI_ISteamMatchmakingServers_CancelQuery(self.api, self.request);
            }
            self.frozen = true;
            tracing::info!(
                "{:?} Steam directory: {} entries in {:?}",
                self.list,
                count,
                self.started.elapsed()
            );
        }
        // Read only Steam's currently advertised endpoints. Bound SDK work per frame.
        let start = Instant::now();
        while self.cursor < self.count {
            if let Some((e, _)) = self.entry(self.cursor) {
                if self.unique.insert(e) {
                    self.queued.push_back((e, false));
                }
            }
            self.cursor += 1;
            if self.cursor % 64 == 0 && start.elapsed() >= Duration::from_millis(2) {
                break;
            }
        }
        if self.cursor >= self.count {
            self.release();
        }
    }
    fn send(&mut self, endpoint: Endpoint, retry: bool) {
        let mut reply = Box::new(Reply {
            table: &REPLY,
            outcome: Cell::new(None),
        });
        // The boxed reply has a stable address until a terminal callback or
        // CancelServerQuery. Steam's handle is not the server list handle.
        let handle = unsafe {
            sdk::SteamAPI_ISteamMatchmakingServers_PingServer(
                self.api,
                endpoint.0,
                endpoint.1,
                (&mut *reply as *mut Reply).cast(),
            )
        };
        if handle == -1 {
            if !retry {
                self.queued.push_back((endpoint, true));
            }
            return;
        }
        if retry {
            self.retries += 1;
        }
        self.pending.push(Ping {
            endpoint,
            handle,
            reply,
            started: Instant::now(),
            retry,
        });
    }
    fn deliver(&mut self, row: ServerRow) {
        self.good += 1;
        if let Some(queue) = &self.verify {
            if row.official_candidate() {
                let _ = queue.send(Ok(row));
            }
        } else {
            let _ = self.tx.send(GuiEvent::ListRow(self.generation, row));
        }
    }
    fn collect(&mut self) {
        for i in (0..self.pending.len()).rev() {
            let p = &self.pending[i];
            let result = match p.reply.outcome.take() {
                Some(item) => item.and_then(|v| as_row(v, p.endpoint)),
                None if p.started.elapsed()
                    < Duration::from_millis(if p.retry { 950 } else { 550 }) =>
                {
                    continue
                }
                None => {
                    unsafe {
                        sdk::SteamAPI_ISteamMatchmakingServers_CancelServerQuery(
                            self.api, p.handle,
                        );
                    }
                    None
                }
            };
            let ping = self.pending.swap_remove(i);
            if let Some(row) = result {
                self.deliver(row);
            } else if !ping.retry {
                self.queued.push_back((ping.endpoint, true));
            }
        }
    }
    pub fn outstanding(&self) -> usize {
        self.pending.len()
    }
    pub fn prioritise(&self) -> bool {
        self.list == ServerList::Official && (!self.queued.is_empty() || !self.request.is_null())
    }
    pub fn is_official(&self) -> bool {
        self.list == ServerList::Official
    }
    pub fn tick(&mut self, available: usize) -> bool {
        self.directory();
        self.collect();
        let now = Instant::now();
        let (rate, cap) = if self.list == ServerList::Official {
            (260., available.min(30))
        } else {
            (720., available)
        };
        self.credit = (self.credit + rate * now.duration_since(self.last).as_secs_f64()).min(40.);
        self.last = now;
        while self.credit >= 1. && self.pending.len() < cap {
            let Some((e, retry)) = self.queued.pop_front() else {
                break;
            };
            self.send(e, retry);
            self.credit -= 1.;
        }
        if !self.request.is_null() || !self.queued.is_empty() || !self.pending.is_empty() {
            return false;
        }
        let summary = format!(
            "{} live replies from {} Steam endpoints, {} retries in {:.2}s",
            self.good,
            self.unique.len(),
            self.retries,
            self.started.elapsed().as_secs_f32()
        );
        tracing::info!("{:?}: {summary}", self.list);
        if let Some(queue) = self.verify.take() {
            let _ = queue.send(Err(summary));
        } else {
            let _ = self
                .tx
                .send(GuiEvent::ListFinished(self.generation, summary));
        }
        true
    }
}
impl Drop for Refresh {
    fn drop(&mut self) {
        self.release();
        for p in &self.pending {
            if p.reply.outcome.take().is_none() {
                unsafe {
                    sdk::SteamAPI_ISteamMatchmakingServers_CancelServerQuery(self.api, p.handle);
                }
            }
        }
    }
}

// Leave room in the Windows Steam socket set for normal client activity.
// While the Official directory has work, guarantee a share even if Community
// was started earlier. The cap covers all our public lists, including retries.
pub(super) fn capacity(others: usize, official: bool, priority: bool) -> usize {
    let free = 60usize.saturating_sub(others);
    if !official && priority {
        free.min(30)
    } else {
        free
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_shared_capacity() {
        assert_eq!(capacity(0, false, true), 30);
        assert_eq!(capacity(30, true, true), 30);
        assert_eq!(capacity(60, true, true), 0);
        assert_eq!(capacity(2, false, false), 58);
        assert_eq!(capacity(65, false, true), 0);
    }
    #[test]
    fn fixed_steam_fields_stop_at_nul_and_accept_full_arrays() {
        assert_eq!(field([65, 66, 0, 67]), "AB");
        assert_eq!(field([65, 66, 67]), "ABC");
        assert_eq!(field([-1]), "�");
    }
}
