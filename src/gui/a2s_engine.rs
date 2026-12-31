//! High-concurrency multi-socket non-blocking IPv4 UDP A2S engine.
//!
//! Features:
//! - 16 non-blocking UDP sockets (`SO_RCVBUF = 2 MiB`, `SO_SNDBUF = 1 MiB`)
//! - Consistent endpoint -> socket affinity for warm NAT mappings
//! - Adaptive token-bucket + AIMD congestion controller (`Safe` / `Fast` / `Ludicrous`)
//! - 3-tier priority queue (Tier 0: Official / Favorites / cached burst, Tier 1: fresh, Tier 2: retry)
//! - Zero-alloc `A2S_INFO` state machine and pipelined `A2S_RULES` multi-packet split reassembly
//! - Background RSA-SHA256 verification pool for Official server signatures
use super::{browser::FLAG_VALID_NAME, review, steam, GuiEvent, NetworkSpeed, ServerRow};
use rustc_hash::FxHashMap;
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    collections::VecDeque,
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

const NUM_SOCKETS: usize = 16;
const INFO_REQUEST: &[u8] = b"\xff\xff\xff\xffTSource Engine Query\0";
const RULES_REQUEST: &[u8] = b"\xff\xff\xff\xffV\xff\xff\xff\xff";
const TIMEOUT_FIRST: Duration = Duration::from_millis(480);
const TIMEOUT_RETRY: Duration = Duration::from_millis(900);
const TIMEOUT_RULES: Duration = Duration::from_millis(1200);

type Endpoint = (u32, u16);

#[inline]
fn socket_for(ep: Endpoint) -> usize {
    let h = ((ep.0 as u64) << 16) ^ (ep.1 as u64);
    (h.wrapping_mul(0x9e37_79b9_7f4a_7c15) as usize) % NUM_SOCKETS
}

#[derive(Clone, Copy)]
struct Profile {
    max_inflight: usize,
    max_rate: f64,
    floor_inflight: usize,
    floor_rate: f64,
}

fn profile(speed: NetworkSpeed) -> Profile {
    match speed {
        NetworkSpeed::Safe => Profile {
            max_inflight: 160,
            max_rate: 700.0,
            floor_inflight: 80,
            floor_rate: 300.0,
        },
        NetworkSpeed::Fast => Profile {
            max_inflight: 420,
            max_rate: 2400.0,
            floor_inflight: 100,
            floor_rate: 400.0,
        },
        NetworkSpeed::Ludicrous => Profile {
            max_inflight: 1100,
            max_rate: 5500.0,
            floor_inflight: 160,
            floor_rate: 700.0,
        },
    }
}

struct Task {
    generation: u64,
    endpoint: Endpoint,
    verify_official: bool,
    retry: bool,
    /// When `true`, emit `GuiEvent::ServerDetail` instead of `ListRow`.
    detail_only: bool,
    game_port: u32,
}

struct GenState {
    tx: mpsc::Sender<GuiEvent>,
    ctx: Option<egui::Context>,
    dir_done: bool,
    pending_items: usize,
    pending_rsa: Arc<AtomicUsize>,
    good: usize,
    unique: usize,
    retries: usize,
    started: Instant,
    cancelled: bool,
    finished_sent: bool,
    silent_finish: bool,
}

impl GenState {
    fn maybe_finish(&mut self, generation: u64) {
        if self.finished_sent || self.cancelled {
            return;
        }
        if self.dir_done && self.pending_items == 0 && self.pending_rsa.load(Relaxed) == 0 {
            self.finished_sent = true;
            if self.silent_finish {
                return;
            }
            let summary = format!(
                "{} live replies from {} UDP endpoints, {} retries in {:.2}s",
                self.good,
                self.unique,
                self.retries,
                self.started.elapsed().as_secs_f32()
            );
            let _ = self.tx.send(GuiEvent::ListFinished(generation, summary));
            if let Some(ctx) = &self.ctx {
                ctx.request_repaint();
            }
        }
    }
}

struct SplitReassembly {
    id: i32,
    total: u8,
    received: u8,
    parts: Vec<Option<Vec<u8>>>,
}

enum Phase {
    InfoInit,
    InfoChallenged,
    RulesInit {
        row: ServerRow,
    },
    RulesChallenged {
        row: ServerRow,
        split: Option<SplitReassembly>,
    },
    RulesCollecting {
        row: ServerRow,
        split: SplitReassembly,
    },
}

struct Inflight {
    generation: u64,
    endpoint: Endpoint,
    sock_idx: usize,
    verify_official: bool,
    retry: bool,
    detail_only: bool,
    game_port: u32,
    sent_at: Instant,
    ping_ms: Option<u32>,
    deadline: Instant,
    phase: Phase,
}

enum Cmd {
    Begin {
        generation: u64,
        tx: mpsc::Sender<GuiEvent>,
        ctx: Option<egui::Context>,
        speed: NetworkSpeed,
        silent_finish: bool,
    },
    Enqueue {
        generation: u64,
        endpoints: Vec<Endpoint>,
        priority: u8,
        verify_official: bool,
    },
    EnqueueDetails {
        generation: u64,
        items: Vec<(u32, u16, u32)>,
        tx: mpsc::Sender<GuiEvent>,
        ctx: Option<egui::Context>,
    },
    DirectoryDone {
        generation: u64,
    },
    Cancel {
        generation: u64,
    },
    SetSpeed(NetworkSpeed),
    RsaDone {
        generation: u64,
    },
}

pub(super) struct Engine {
    cmd_tx: mpsc::Sender<Cmd>,
    active: Arc<AtomicUsize>,
    _shutdown: Arc<AtomicBool>,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let active = Arc::new(AtomicUsize::new(0));
        let shutdown = Arc::new(AtomicBool::new(false));
        let active_w = active.clone();
        let cmd_loopback = cmd_tx.clone();
        thread::Builder::new()
            .name("a2s-engine".into())
            .spawn(move || run_engine(cmd_rx, cmd_loopback, active_w))
            .expect("spawn a2s-engine");
        Self {
            cmd_tx,
            active,
            _shutdown: shutdown,
        }
    }

    pub fn begin(
        &self,
        generation: u64,
        tx: mpsc::Sender<GuiEvent>,
        ctx: Option<egui::Context>,
        speed: NetworkSpeed,
        silent_finish: bool,
    ) {
        let _ = self.cmd_tx.send(Cmd::Begin {
            generation,
            tx,
            ctx,
            speed,
            silent_finish,
        });
    }

    pub fn enqueue(
        &self,
        generation: u64,
        endpoints: Vec<Endpoint>,
        priority: u8,
        verify_official: bool,
    ) {
        if endpoints.is_empty() {
            return;
        }
        let _ = self.cmd_tx.send(Cmd::Enqueue {
            generation,
            endpoints,
            priority,
            verify_official,
        });
    }

    pub fn enqueue_details(
        &self,
        generation: u64,
        items: Vec<(u32, u16, u32)>,
        tx: mpsc::Sender<GuiEvent>,
        ctx: Option<egui::Context>,
    ) {
        if items.is_empty() {
            return;
        }
        let _ = self.cmd_tx.send(Cmd::EnqueueDetails {
            generation,
            items,
            tx,
            ctx,
        });
    }

    pub fn mark_directory_done(&self, generation: u64) {
        let _ = self.cmd_tx.send(Cmd::DirectoryDone { generation });
    }

    pub fn cancel(&self, generation: u64) {
        let _ = self.cmd_tx.send(Cmd::Cancel { generation });
    }

    pub fn set_speed(&self, speed: NetworkSpeed) {
        let _ = self.cmd_tx.send(Cmd::SetSpeed(speed));
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Relaxed) > 0
    }
}

struct RsaJob {
    generation: u64,
    row: ServerRow,
    payload: Vec<u8>,
    tx: mpsc::Sender<GuiEvent>,
    ctx: Option<egui::Context>,
    pending_rsa: Arc<AtomicUsize>,
}

fn spawn_rsa_pool(cmd_tx: mpsc::Sender<Cmd>) -> mpsc::Sender<RsaJob> {
    let (tx, rx) = mpsc::channel::<RsaJob>();
    let rx = Arc::new(std::sync::Mutex::new(rx));
    for i in 0..4 {
        let rx = rx.clone();
        let cmd_tx = cmd_tx.clone();
        thread::Builder::new()
            .name(format!("official-rsa-{i}"))
            .spawn(move || loop {
                let Ok(job) = rx.lock().unwrap().recv() else {
                    break;
                };
                if review::verify_rules_payload(&job.row, &job.payload) {
                    let _ = job.tx.send(GuiEvent::ListRow(job.generation, job.row));
                    if let Some(ctx) = &job.ctx {
                        ctx.request_repaint();
                    }
                }
                job.pending_rsa.fetch_sub(1, Relaxed);
                let _ = cmd_tx.send(Cmd::RsaDone {
                    generation: job.generation,
                });
            })
            .ok();
    }
    tx
}

fn create_sockets() -> Vec<Socket> {
    let mut sockets = Vec::with_capacity(NUM_SOCKETS);
    let bind_addr: SocketAddr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0));
    for _ in 0..NUM_SOCKETS {
        let Ok(sock) = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)) else {
            break;
        };
        let _ = sock.set_recv_buffer_size(2 * 1024 * 1024);
        let _ = sock.set_send_buffer_size(1024 * 1024);
        let _ = sock.set_nonblocking(true);
        if sock.bind(&bind_addr.into()).is_ok() {
            sockets.push(sock);
        }
    }
    sockets
}

fn send_raw(sock: &Socket, ep: Endpoint, payload: &[u8]) -> bool {
    let addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::from(ep.0), ep.1));
    match sock.send_to(payload, &addr.into()) {
        Ok(_) => {
            crate::perf::UDP_SENT.fetch_add(1, Relaxed);
            true
        }
        Err(_) => false,
    }
}

fn read_cstr<'a>(buf: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    let rest = buf.get(*pos..)?;
    let end = memchr::memchr(0, rest)?;
    let s = &rest[..end];
    *pos += end + 1;
    Some(s)
}

fn parse_a2s_info_parts(
    packet: &[u8],
    ip_u32: u32,
    query_port: u16,
    ping_ms: u32,
) -> Result<ServerRow, &'static str> {
    if packet.len() < 20 || !packet.starts_with(b"\xff\xff\xff\xffI") {
        return Err("Invalid server response.");
    }
    let mut pos = 6; // skip 4-byte header + 'I' + protocol byte
    let name_b = read_cstr(packet, &mut pos).ok_or("Invalid server response.")?;
    let map_b = read_cstr(packet, &mut pos).ok_or("Invalid server response.")?;
    let folder_b = read_cstr(packet, &mut pos).ok_or("Invalid server response.")?;
    let _game_b = read_cstr(packet, &mut pos).ok_or("Invalid server response.")?;
    if !folder_b.eq_ignore_ascii_case(b"dayz") {
        return Err("The selected endpoint did not identify itself as DayZ.");
    }
    if packet.len() < pos + 9 {
        return Err("Invalid server response.");
    }
    let appid = u16::from_le_bytes([packet[pos], packet[pos + 1]]);
    let players = packet[pos + 2] as u32;
    let max_players = packet[pos + 3] as u32;
    let _bots = packet[pos + 4];
    let _server_type = packet[pos + 5];
    let _env = packet[pos + 6];
    let visibility = packet[pos + 7];
    let _vac = packet[pos + 8];
    pos += 9;
    let version_b = read_cstr(packet, &mut pos).ok_or("Invalid server response.")?;
    let mut conn_port: u16 = 0;
    let mut tags = String::new();
    let mut game_id: Option<u64> = None;
    if let Some(&edf) = packet.get(pos) {
        pos += 1;
        if edf & 0x80 != 0 {
            if packet.len() < pos + 2 {
                return Err("Invalid server response.");
            }
            conn_port = u16::from_le_bytes([packet[pos], packet[pos + 1]]);
            pos += 2;
        }
        if edf & 0x10 != 0 {
            pos = pos.checked_add(8).ok_or("Invalid server response.")?;
        }
        if edf & 0x40 != 0 {
            pos = pos.checked_add(2).ok_or("Invalid server response.")?;
            let _ = read_cstr(packet, &mut pos).ok_or("Invalid server response.")?;
        }
        if edf & 0x20 != 0 {
            let t = read_cstr(packet, &mut pos).ok_or("Invalid server response.")?;
            tags = String::from_utf8_lossy(t).into_owned();
        }
        if edf & 0x01 != 0 {
            let raw = packet.get(pos..pos + 8).ok_or("Invalid server response.")?;
            game_id = Some(u64::from_le_bytes(raw.try_into().map_err(|_| "Invalid server response.")?));
        }
    }
    if let Some(gid) = game_id {
        if gid != steam::DAYZ as u64 {
            return Err("The selected endpoint did not identify itself as DayZ.");
        }
    } else if appid != 0 && u32::from(appid) != steam::DAYZ {
        return Err("The selected endpoint did not identify itself as DayZ.");
    }
    let ip = Ipv4Addr::from(ip_u32).to_string();
    let mut row = ServerRow {
        query: format!("{ip}:{query_port}"),
        ip,
        port: u32::from(conn_port),
        name: Some(String::from_utf8_lossy(name_b).into_owned()),
        map: steam::map_label(String::from_utf8_lossy(map_b).into_owned()),
        players: Some(players),
        max_players: Some(max_players),
        ping_ms: Some(ping_ms),
        fav: false,
        locked: visibility != 0,
        tags,
        version: String::from_utf8_lossy(version_b).into_owned(),
        ..Default::default()
    };
    row.rebuild_index();
    Ok(row)
}

pub(super) fn parse_a2s_info(packet: &[u8], ip_u32: u32, query_port: u16, ping_ms: u32) -> Option<ServerRow> {
    let row = parse_a2s_info_parts(packet, ip_u32, query_port, ping_ms).ok()?;
    (row.port != 0 && row.index.has(FLAG_VALID_NAME)).then_some(row)
}

pub(super) enum DirectQueryError {
    UnsupportedProtocol,
    Fatal(String),
}

/// Pipelined single-socket `A2S_INFO` + `A2S_RULES` query with shared/distinct
/// challenge handling, out-of-order multi-packet split reassembly, and 400 ms
/// fast packet-loss retransmission.
pub(super) fn query_direct(
    addr: SocketAddrV4,
    timeout: Duration,
) -> Result<(ServerRow, Vec<ssq::rules::Rule>), DirectQueryError> {
    query_direct_cancel(addr, timeout, None)
}

pub(super) fn query_direct_cancel(
    addr: SocketAddrV4,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<(ServerRow, Vec<ssq::rules::Rule>), DirectQueryError> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))
        .map_err(|e| DirectQueryError::Fatal(e.to_string()))?;
    let _ = sock.set_recv_buffer_size(256 * 1024);
    let _ = sock.set_nonblocking(true);
    let bind_addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0));
    sock.bind(&bind_addr.into())
        .map_err(|e| DirectQueryError::Fatal(e.to_string()))?;
    let target: SocketAddr = SocketAddr::V4(addr);
    let target_ip = u32::from(*addr.ip());
    let target_port = addr.port();
    let started = Instant::now();

    let send_info = |tok: Option<[u8; 4]>| -> bool {
        match tok {
            None => sock.send_to(INFO_REQUEST, &target.into()).is_ok(),
            Some(c) => {
                let mut req = [0u8; 29];
                req[..25].copy_from_slice(INFO_REQUEST);
                req[25..29].copy_from_slice(&c);
                sock.send_to(&req, &target.into()).is_ok()
            }
        }
    };
    let send_rules = |tok: Option<[u8; 4]>| -> bool {
        match tok {
            None => sock.send_to(RULES_REQUEST, &target.into()).is_ok(),
            Some(c) => {
                let mut req = [0u8; 9];
                req[..5].copy_from_slice(b"\xff\xff\xff\xffV");
                req[5..9].copy_from_slice(&c);
                sock.send_to(&req, &target.into()).is_ok()
            }
        }
    };

    let _ = send_info(None);
    let _ = send_rules(None);
    let mut info_sent_at = started;
    let mut rules_sent_at = started;
    let mut info_ping: Option<u32> = None;
    let mut info_row: Option<ServerRow> = None;
    let mut rules_payload: Option<Vec<u8>> = None;
    let mut rules_split: Option<SplitReassembly> = None;
    let mut info_retries = 0u8;
    let mut rules_retries = 0u8;
    let mut info_challs = 0u8;
    let mut rules_challs = 0u8;
    let mut last_info_tok: Option<[u8; 4]> = None;
    let mut last_rules_tok: Option<[u8; 4]> = None;
    let mut buf = [std::mem::MaybeUninit::<u8>::uninit(); 4096];

    while started.elapsed() < timeout {
        if cancel.is_some_and(|c| c.load(Relaxed)) {
            return Err(DirectQueryError::Fatal("Cancelled".into()));
        }
        let mut got_any = false;
        loop {
            match sock.recv_from(&mut buf) {
                Ok((n, peer)) => {
                    got_any = true;
                    let Some(v4) = peer.as_socket_ipv4() else {
                        continue;
                    };
                    if *v4.ip() != *addr.ip() || v4.port() != target_port {
                        continue;
                    }
                    let packet =
                        unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), n) };
                    if n == 9 && packet.starts_with(b"\xff\xff\xff\xffA") {
                        let tok = [packet[5], packet[6], packet[7], packet[8]];
                        let now = Instant::now();
                        if info_row.is_none() && info_challs < 4 && last_info_tok != Some(tok) {
                            let rtt = info_sent_at.elapsed().as_millis() as u32;
                            if info_ping.is_none() {
                                info_ping = Some(rtt);
                            }
                            if send_info(Some(tok)) {
                                info_sent_at = now;
                                last_info_tok = Some(tok);
                                info_challs += 1;
                            }
                        }
                        if rules_payload.is_none()
                            && rules_challs < 4
                            && last_rules_tok != Some(tok)
                            && send_rules(Some(tok))
                        {
                            rules_sent_at = now;
                            last_rules_tok = Some(tok);
                            rules_challs += 1;
                        }
                    } else if info_row.is_none() && packet.starts_with(b"\xff\xff\xff\xffI") {
                        let ping =
                            info_ping.unwrap_or_else(|| info_sent_at.elapsed().as_millis() as u32);
                        match parse_a2s_info_parts(packet, target_ip, target_port, ping) {
                            Ok(row) => info_row = Some(row),
                            Err(msg) => return Err(DirectQueryError::Fatal(msg.into())),
                        }
                    } else if rules_payload.is_none() {
                        if let Some(payload) = normalize_rules_payload(packet) {
                            rules_payload = Some(payload.to_vec());
                        } else if let Some(state) = push_split_packet(&mut rules_split, packet) {
                            match state {
                                Some(full) => {
                                    if let Some(payload) = normalize_rules_payload(&full) {
                                        rules_payload = Some(payload.to_vec());
                                    } else {
                                        return Err(DirectQueryError::UnsupportedProtocol);
                                    }
                                }
                                None if packet.len() >= 8
                                    && i32::from_le_bytes([
                                        packet[4], packet[5], packet[6], packet[7],
                                    ]) < 0 =>
                                {
                                    return Err(DirectQueryError::UnsupportedProtocol);
                                }
                                None => {}
                            }
                        }
                    }
                    if info_row.is_some() && rules_payload.is_some() {
                        let row = info_row.take().unwrap();
                        let payload = rules_payload.take().unwrap();
                        let rules = ssq::rules::Rule::from_reader(payload.as_slice())
                            .map_err(|e| DirectQueryError::Fatal(e.to_string()))?;
                        return Ok((row, rules));
                    }
                }
                Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }

        let now = Instant::now();
        if info_row.is_none()
            && info_retries < 3
            && now.duration_since(info_sent_at) >= Duration::from_millis(400)
        {
            let _ = send_info(None);
            info_sent_at = now;
            last_info_tok = None;
            info_retries += 1;
        }
        let rules_wait = if rules_split.is_some() {
            Duration::from_millis(850)
        } else {
            Duration::from_millis(400)
        };
        if rules_payload.is_none()
            && rules_retries < 3
            && now.duration_since(rules_sent_at) >= rules_wait
        {
            let _ = send_rules(None);
            rules_sent_at = now;
            last_rules_tok = None;
            rules_split = None;
            rules_retries += 1;
        }
        if !got_any {
            thread::sleep(Duration::from_millis(1));
        }
    }

    Err(DirectQueryError::Fatal(
        "Server did not respond. Check the game and query ports.".into(),
    ))
}

/// Probes multiple candidate query ports concurrently and returns the first valid
/// DayZ response whose game port matches `expected_game_port` (or any non-zero if 0).
pub(super) fn query_direct_any(
    targets: &[SocketAddrV4],
    expected_game_port: u32,
    timeout: Duration,
) -> Result<(SocketAddrV4, ServerRow, Vec<ssq::rules::Rule>), DirectQueryError> {
    if targets.is_empty() {
        return Err(DirectQueryError::Fatal("No query ports to check.".into()));
    }
    if targets.len() == 1 {
        let addr = targets[0];
        let (row, rules) = query_direct(addr, timeout)?;
        return Ok((addr, row, rules));
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    for &addr in targets {
        let cancel = cancel.clone();
        let tx = tx.clone();
        thread::spawn(move || {
            let res = query_direct_cancel(addr, timeout, Some(&cancel));
            let _ = tx.send((addr, res));
        });
    }
    drop(tx);
    let mut last_err = DirectQueryError::Fatal(
        "Server did not respond. Check the game and query ports.".into(),
    );
    for (addr, res) in rx {
        match res {
            Ok((row, rules)) => {
                if row.port != 0 && (expected_game_port == 0 || row.port == expected_game_port) {
                    cancel.store(true, Relaxed);
                    return Ok((addr, row, rules));
                }
            }
            Err(DirectQueryError::UnsupportedProtocol) => {
                cancel.store(true, Relaxed);
                return Err(DirectQueryError::UnsupportedProtocol);
            }
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// Discovers DayZ dedicated servers running locally on common loopback query ports.
pub(super) fn probe_loopback_servers(timeout: Duration) -> Vec<ServerRow> {
    const PORTS: [u16; 6] = [27016, 2303, 2304, 2305, 27017, 27018];
    let (tx, rx) = mpsc::channel();
    for qp in PORTS {
        let tx = tx.clone();
        thread::spawn(move || {
            let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, qp);
            if let Ok((mut row, _)) = query_direct(addr, timeout) {
                if row.port != 0 {
                    row.ip = "127.0.0.1".into();
                    row.query = format!("127.0.0.1:{qp}");
                    row.rebuild_index();
                    let _ = tx.send(row);
                }
            }
        });
    }
    drop(tx);
    let mut out = Vec::new();
    let mut seen = rustc_hash::FxHashSet::default();
    for row in rx {
        if seen.insert((row.ip.clone(), row.port)) {
            out.push(row);
        }
    }
    out.sort_by_key(|r| r.port);
    out
}

fn push_split_packet(split: &mut Option<SplitReassembly>, packet: &[u8]) -> Option<Option<Vec<u8>>> {
    if packet.len() < 12 || !packet.starts_with(b"\xfe\xff\xff\xff") {
        return None;
    }
    let id = i32::from_le_bytes(packet[4..8].try_into().ok()?);
    if id < 0 {
        // bzip2-compressed split packet: unsupported.
        return Some(None);
    }
    let total = packet[8];
    let number = packet[9];
    if total == 0 || total > 64 || number >= total {
        return Some(None);
    }
    let payload = &packet[12..];
    let state = match split {
        Some(s) if s.id == id && s.total == total => s,
        _ => {
            *split = Some(SplitReassembly {
                id,
                total,
                received: 0,
                parts: vec![None; total as usize],
            });
            split.as_mut().unwrap()
        }
    };
    let idx = number as usize;
    if state.parts[idx].is_none() {
        state.parts[idx] = Some(payload.to_vec());
        state.received += 1;
    }
    if state.received == state.total {
        let cap: usize = state.parts.iter().flatten().map(Vec::len).sum();
        let mut full = Vec::with_capacity(cap);
        for part in state.parts.iter().flatten() {
            full.extend_from_slice(part);
        }
        return Some(Some(full));
    }
    Some(None)
}

fn normalize_rules_payload(raw: &[u8]) -> Option<&[u8]> {
    let trimmed = raw.strip_prefix(b"\xff\xff\xff\xff").unwrap_or(raw);
    trimmed.starts_with(b"E").then_some(trimmed)
}

fn run_engine(cmd_rx: mpsc::Receiver<Cmd>, cmd_tx: mpsc::Sender<Cmd>, active: Arc<AtomicUsize>) {
    let sockets = create_sockets();
    if sockets.is_empty() {
        tracing::error!("a2s-engine failed to bind any UDP sockets");
        return;
    }
    let rsa_tx = spawn_rsa_pool(cmd_tx);
    let mut gens: FxHashMap<u64, GenState> = FxHashMap::default();
    let mut q_high: VecDeque<Task> = VecDeque::new();
    let mut q_norm: VecDeque<Task> = VecDeque::new();
    let mut q_retry: VecDeque<Task> = VecDeque::new();
    let mut inflight: FxHashMap<(u64, Endpoint), Inflight> = FxHashMap::default();
    let mut ep_to_gen: FxHashMap<(usize, Endpoint), u64> = FxHashMap::default();

    let mut prof = profile(NetworkSpeed::Fast);
    let mut cur_inflight_cap = prof.max_inflight;
    let mut cur_rate = prof.max_rate;
    let mut credit = 20.0f64;
    let mut last_tick = Instant::now();
    let mut win_start = Instant::now();
    let mut win_ok = 0usize;
    let mut win_timeout = 0usize;
    let mut recv_buf = [std::mem::MaybeUninit::<u8>::uninit(); 4096];

    loop {
        let idle = q_high.is_empty()
            && q_norm.is_empty()
            && q_retry.is_empty()
            && inflight.is_empty();
        if idle {
            active.store(0, Relaxed);
            let Ok(cmd) = cmd_rx.recv() else { break };
            handle_cmd(
                cmd,
                &mut gens,
                &mut q_high,
                &mut q_norm,
                &mut q_retry,
                &mut inflight,
                &mut ep_to_gen,
                &mut prof,
                &mut cur_inflight_cap,
                &mut cur_rate,
            );
            last_tick = Instant::now();
            win_start = Instant::now();
        }
        while let Ok(cmd) = cmd_rx.try_recv() {
            handle_cmd(
                cmd,
                &mut gens,
                &mut q_high,
                &mut q_norm,
                &mut q_retry,
                &mut inflight,
                &mut ep_to_gen,
                &mut prof,
                &mut cur_inflight_cap,
                &mut cur_rate,
            );
        }

        // Drain all ready UDP packets across all sockets.
        let mut received_any = false;
        for (sock_idx, sock) in sockets.iter().enumerate() {
            loop {
                match sock.recv_from(&mut recv_buf) {
                    Ok((n, addr)) => {
                        received_any = true;
                        crate::perf::UDP_RECV.fetch_add(1, Relaxed);
                        let Some(v4) = addr.as_socket_ipv4() else {
                            continue;
                        };
                        let ep = (u32::from(*v4.ip()), v4.port());
                        let packet = unsafe {
                            std::slice::from_raw_parts(recv_buf.as_ptr().cast::<u8>(), n)
                        };
                        let matched_gen = ep_to_gen.remove(&(sock_idx, ep));
                        let Some(gen_id) = matched_gen else {
                            continue;
                        };
                        let Some(mut entry) = inflight.remove(&(gen_id, ep)) else {
                            continue;
                        };
                        let rtt = entry.sent_at.elapsed().as_millis() as u32;
                        let now = Instant::now();
                        match entry.phase {
                            Phase::InfoInit => {
                                if n == 9 && packet.starts_with(b"\xff\xff\xff\xffA") {
                                    let mut req = [0u8; 29];
                                    req[..25].copy_from_slice(INFO_REQUEST);
                                    req[25..29].copy_from_slice(&packet[5..9]);
                                    if send_raw(sock, ep, &req) {
                                        entry.ping_ms = Some(rtt);
                                        entry.sent_at = now;
                                        entry.deadline = now + TIMEOUT_FIRST;
                                        entry.phase = Phase::InfoChallenged;
                                        ep_to_gen.insert((sock_idx, ep), gen_id);
                                        inflight.insert((gen_id, ep), entry);
                                    } else {
                                        finish_one(&mut gens, gen_id);
                                    }
                                } else if let Some(row) = parse_a2s_info(packet, ep.0, ep.1, rtt) {
                                    win_ok += 1;
                                    on_info_ok(
                                        sock,
                                        entry,
                                        row,
                                        &mut gens,
                                        &mut inflight,
                                        &mut ep_to_gen,
                                    );
                                } else {
                                    finish_one(&mut gens, gen_id);
                                }
                            }
                            Phase::InfoChallenged => {
                                let ping = entry.ping_ms.unwrap_or(rtt);
                                if let Some(row) = parse_a2s_info(packet, ep.0, ep.1, ping) {
                                    win_ok += 1;
                                    on_info_ok(
                                        sock,
                                        entry,
                                        row,
                                        &mut gens,
                                        &mut inflight,
                                        &mut ep_to_gen,
                                    );
                                } else {
                                    finish_one(&mut gens, gen_id);
                                }
                            }
                            Phase::RulesInit { row } => {
                                if n == 9 && packet.starts_with(b"\xff\xff\xff\xffA") {
                                    let mut req = [0u8; 9];
                                    req[..5].copy_from_slice(b"\xff\xff\xff\xffV");
                                    req[5..9].copy_from_slice(&packet[5..9]);
                                    if send_raw(sock, ep, &req) {
                                        entry.sent_at = now;
                                        entry.deadline = now + TIMEOUT_RULES;
                                        entry.phase = Phase::RulesChallenged { row, split: None };
                                        ep_to_gen.insert((sock_idx, ep), gen_id);
                                        inflight.insert((gen_id, ep), entry);
                                    } else {
                                        finish_one(&mut gens, gen_id);
                                    }
                                } else if let Some(payload) = normalize_rules_payload(packet) {
                                    submit_rsa(&rsa_tx, &mut gens, gen_id, row, payload.to_vec());
                                    finish_one(&mut gens, gen_id);
                                } else {
                                    let mut split = None;
                                    match push_split_packet(&mut split, packet) {
                                        Some(Some(full)) => {
                                            if let Some(payload) = normalize_rules_payload(&full) {
                                                submit_rsa(
                                                    &rsa_tx,
                                                    &mut gens,
                                                    gen_id,
                                                    row,
                                                    payload.to_vec(),
                                                );
                                            }
                                            finish_one(&mut gens, gen_id);
                                        }
                                        Some(None) => {
                                            if let Some(s) = split {
                                                entry.deadline = now + TIMEOUT_RULES;
                                                entry.phase =
                                                    Phase::RulesCollecting { row, split: s };
                                                ep_to_gen.insert((sock_idx, ep), gen_id);
                                                inflight.insert((gen_id, ep), entry);
                                            } else {
                                                finish_one(&mut gens, gen_id);
                                            }
                                        }
                                        None => finish_one(&mut gens, gen_id),
                                    }
                                }
                            }
                            Phase::RulesChallenged { row, mut split } => {
                                if let Some(payload) = normalize_rules_payload(packet) {
                                    submit_rsa(&rsa_tx, &mut gens, gen_id, row, payload.to_vec());
                                    finish_one(&mut gens, gen_id);
                                } else {
                                    match push_split_packet(&mut split, packet) {
                                        Some(Some(full)) => {
                                            if let Some(payload) = normalize_rules_payload(&full) {
                                                submit_rsa(
                                                    &rsa_tx,
                                                    &mut gens,
                                                    gen_id,
                                                    row,
                                                    payload.to_vec(),
                                                );
                                            }
                                            finish_one(&mut gens, gen_id);
                                        }
                                        Some(None) => {
                                            if let Some(s) = split {
                                                entry.deadline = now + TIMEOUT_RULES;
                                                entry.phase =
                                                    Phase::RulesCollecting { row, split: s };
                                                ep_to_gen.insert((sock_idx, ep), gen_id);
                                                inflight.insert((gen_id, ep), entry);
                                            } else {
                                                finish_one(&mut gens, gen_id);
                                            }
                                        }
                                        None => finish_one(&mut gens, gen_id),
                                    }
                                }
                            }
                            Phase::RulesCollecting { row, split } => {
                                let mut opt = Some(split);
                                match push_split_packet(&mut opt, packet) {
                                    Some(Some(full)) => {
                                        if let Some(payload) = normalize_rules_payload(&full) {
                                            submit_rsa(
                                                &rsa_tx,
                                                &mut gens,
                                                gen_id,
                                                row,
                                                payload.to_vec(),
                                            );
                                        }
                                        finish_one(&mut gens, gen_id);
                                    }
                                    Some(None) => {
                                        if let Some(s) = opt {
                                            entry.phase = Phase::RulesCollecting { row, split: s };
                                            ep_to_gen.insert((sock_idx, ep), gen_id);
                                            inflight.insert((gen_id, ep), entry);
                                        } else {
                                            finish_one(&mut gens, gen_id);
                                        }
                                    }
                                    None => finish_one(&mut gens, gen_id),
                                }
                            }
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    // Windows reports ICMP Port Unreachable as WSAECONNRESET (10054) on UDP.
                    Err(e) if e.raw_os_error() == Some(10054) => continue,
                    Err(_) => break,
                }
            }
        }

        // Sweep timeouts and requeue a single retry for unanswered A2S_INFO probes.
        let now = Instant::now();
        let mut timed_out = Vec::new();
        for (&k, inf) in &inflight {
            if now >= inf.deadline {
                timed_out.push(k);
            }
        }
        for k in timed_out {
            if let Some(entry) = inflight.remove(&k) {
                ep_to_gen.remove(&(entry.sock_idx, entry.endpoint));
                win_timeout += 1;
                crate::perf::UDP_TIMEOUTS.fetch_add(1, Relaxed);
                let can_retry = !entry.retry
                    && !entry.detail_only
                    && matches!(entry.phase, Phase::InfoInit | Phase::InfoChallenged)
                    && gens.get(&entry.generation).is_some_and(|g| !g.cancelled);
                if can_retry {
                    if let Some(gs) = gens.get_mut(&entry.generation) {
                        gs.retries += 1;
                    }
                    q_retry.push_back(Task {
                        generation: entry.generation,
                        endpoint: entry.endpoint,
                        verify_official: entry.verify_official,
                        retry: true,
                        detail_only: false,
                        game_port: entry.game_port,
                    });
                } else {
                    finish_one(&mut gens, entry.generation);
                }
            }
        }

        // AIMD congestion control window (every 250 ms).
        if now.duration_since(win_start) >= Duration::from_millis(250) {
            let total = win_ok + win_timeout;
            if total >= 20 {
                let loss = win_timeout as f64 / total as f64;
                if loss > 0.35 {
                    cur_rate = (cur_rate * 0.70).max(prof.floor_rate);
                    cur_inflight_cap = ((cur_inflight_cap as f64 * 0.70) as usize)
                        .max(prof.floor_inflight);
                } else if loss < 0.20 {
                    cur_rate = (cur_rate * 1.15).min(prof.max_rate);
                    cur_inflight_cap = ((cur_inflight_cap as f64 * 1.15) as usize)
                        .min(prof.max_inflight);
                }
            }
            win_ok = 0;
            win_timeout = 0;
            win_start = now;
        }

        // Refill token bucket and dispatch pending probes.
        // Give `q_high` (Official / Favorites) +64 priority headroom so it is never starved.
        let dt = now.duration_since(last_tick).as_secs_f64();
        last_tick = now;
        credit = (credit + cur_rate * dt).min(128.0);
        while credit >= 1.0 {
            let task = if !q_high.is_empty() && inflight.len() < cur_inflight_cap + 64 {
                q_high.pop_front()
            } else if inflight.len() < cur_inflight_cap {
                q_norm.pop_front().or_else(|| q_retry.pop_front())
            } else {
                None
            };
            let Some(task) = task else {
                break;
            };
            if gens.get(&task.generation).is_none_or(|g| g.cancelled) {
                finish_one(&mut gens, task.generation);
                continue;
            }
            let key = (task.generation, task.endpoint);
            if inflight.contains_key(&key) {
                finish_one(&mut gens, task.generation);
                continue;
            }
            let sock_idx = socket_for(task.endpoint) % sockets.len();
            if send_raw(&sockets[sock_idx], task.endpoint, INFO_REQUEST) {
                ep_to_gen.insert((sock_idx, task.endpoint), task.generation);
                inflight.insert(
                    key,
                    Inflight {
                        generation: task.generation,
                        endpoint: task.endpoint,
                        sock_idx,
                        verify_official: task.verify_official,
                        retry: task.retry,
                        detail_only: task.detail_only,
                        game_port: task.game_port,
                        sent_at: now,
                        ping_ms: None,
                        deadline: now + if task.retry { TIMEOUT_RETRY } else { TIMEOUT_FIRST },
                        phase: Phase::InfoInit,
                    },
                );
                credit -= 1.0;
            } else {
                finish_one(&mut gens, task.generation);
            }
        }

        let total_active = inflight.len() + q_high.len() + q_norm.len() + q_retry.len();
        crate::perf::UDP_INFLIGHT.store(inflight.len(), Relaxed);
        active.store(total_active, Relaxed);

        // Clean up finished/cancelled generations.
        gens.retain(|&g, st| {
            st.maybe_finish(g);
            !st.finished_sent && !st.cancelled
        });

        if !received_any && total_active > 0 {
            thread::sleep(Duration::from_millis(1));
        }
    }
}

fn on_info_ok(
    sock: &Socket,
    mut entry: Inflight,
    row: ServerRow,
    gens: &mut FxHashMap<u64, GenState>,
    inflight: &mut FxHashMap<(u64, Endpoint), Inflight>,
    ep_to_gen: &mut FxHashMap<(usize, Endpoint), u64>,
) {
    let gen_id = entry.generation;
    let Some(gs) = gens.get_mut(&gen_id) else {
        return;
    };
    if gs.cancelled {
        return;
    }
    if entry.detail_only {
        if let Some(name) = row.name {
            let _ = gs.tx.send(GuiEvent::ServerDetail(
                row.ip,
                entry.game_port,
                name,
                row.map,
                row.players.unwrap_or(0),
                row.max_players.unwrap_or(0),
                row.ping_ms.unwrap_or(0),
            ));
            if let Some(ctx) = &gs.ctx {
                ctx.request_repaint();
            }
        }
        gs.pending_items = gs.pending_items.saturating_sub(1);
        gs.maybe_finish(gen_id);
        return;
    }
    if entry.verify_official {
        if row.official_candidate() {
            let now = Instant::now();
            if send_raw(sock, entry.endpoint, RULES_REQUEST) {
                entry.sent_at = now;
                entry.deadline = now + TIMEOUT_RULES;
                entry.phase = Phase::RulesInit { row };
                ep_to_gen.insert((entry.sock_idx, entry.endpoint), gen_id);
                inflight.insert((gen_id, entry.endpoint), entry);
                return;
            }
        }
        gs.pending_items = gs.pending_items.saturating_sub(1);
        gs.maybe_finish(gen_id);
        return;
    }
    gs.good += 1;
    let _ = gs.tx.send(GuiEvent::ListRow(gen_id, row));
    if let Some(ctx) = &gs.ctx {
        if gs.good <= 32 || gs.good % 16 == 0 {
            ctx.request_repaint();
        }
    }
    gs.pending_items = gs.pending_items.saturating_sub(1);
    gs.maybe_finish(gen_id);
}

fn submit_rsa(
    rsa_tx: &mpsc::Sender<RsaJob>,
    gens: &mut FxHashMap<u64, GenState>,
    generation: u64,
    row: ServerRow,
    payload: Vec<u8>,
) {
    let Some(gs) = gens.get_mut(&generation) else {
        return;
    };
    if gs.cancelled {
        return;
    }
    gs.good += 1;
    gs.pending_rsa.fetch_add(1, Relaxed);
    if rsa_tx
        .send(RsaJob {
            generation,
            row,
            payload,
            tx: gs.tx.clone(),
            ctx: gs.ctx.clone(),
            pending_rsa: gs.pending_rsa.clone(),
        })
        .is_err()
    {
        gs.pending_rsa.fetch_sub(1, Relaxed);
    }
}

fn finish_one(gens: &mut FxHashMap<u64, GenState>, generation: u64) {
    if let Some(gs) = gens.get_mut(&generation) {
        gs.pending_items = gs.pending_items.saturating_sub(1);
        gs.maybe_finish(generation);
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_cmd(
    cmd: Cmd,
    gens: &mut FxHashMap<u64, GenState>,
    q_high: &mut VecDeque<Task>,
    q_norm: &mut VecDeque<Task>,
    q_retry: &mut VecDeque<Task>,
    inflight: &mut FxHashMap<(u64, Endpoint), Inflight>,
    ep_to_gen: &mut FxHashMap<(usize, Endpoint), u64>,
    prof: &mut Profile,
    cur_inflight_cap: &mut usize,
    cur_rate: &mut f64,
) {
    match cmd {
        Cmd::Begin {
            generation,
            tx,
            ctx,
            speed,
            silent_finish,
        } => {
            *prof = profile(speed);
            *cur_inflight_cap = prof.max_inflight;
            *cur_rate = prof.max_rate;
            gens.insert(
                generation,
                GenState {
                    tx,
                    ctx,
                    dir_done: false,
                    pending_items: 0,
                    pending_rsa: Arc::new(AtomicUsize::new(0)),
                    good: 0,
                    unique: 0,
                    retries: 0,
                    started: Instant::now(),
                    cancelled: false,
                    finished_sent: false,
                    silent_finish,
                },
            );
        }
        Cmd::Enqueue {
            generation,
            endpoints,
            priority,
            verify_official,
        } => {
            let Some(gs) = gens.get_mut(&generation) else {
                return;
            };
            if gs.cancelled {
                return;
            }
            let target_q = if priority == 0 { q_high } else { q_norm };
            gs.pending_items += endpoints.len();
            gs.unique += endpoints.len();
            for ep in endpoints {
                target_q.push_back(Task {
                    generation,
                    endpoint: ep,
                    verify_official,
                    retry: false,
                    detail_only: false,
                    game_port: 0,
                });
            }
        }
        Cmd::EnqueueDetails {
            generation,
            items,
            tx,
            ctx,
        } => {
            gens.entry(generation).or_insert_with(|| GenState {
                tx,
                ctx,
                dir_done: true,
                pending_items: 0,
                pending_rsa: Arc::new(AtomicUsize::new(0)),
                good: 0,
                unique: 0,
                retries: 0,
                started: Instant::now(),
                cancelled: false,
                finished_sent: false,
                silent_finish: true,
            });
            if let Some(gs) = gens.get_mut(&generation) {
                gs.pending_items += items.len();
                for (ip, qport, game_port) in items {
                    q_high.push_back(Task {
                        generation,
                        endpoint: (ip, qport),
                        verify_official: false,
                        retry: false,
                        detail_only: true,
                        game_port,
                    });
                }
            }
        }
        Cmd::DirectoryDone { generation } => {
            if let Some(gs) = gens.get_mut(&generation) {
                gs.dir_done = true;
                gs.maybe_finish(generation);
            }
        }
        Cmd::Cancel { generation } => {
            if let Some(gs) = gens.get_mut(&generation) {
                gs.cancelled = true;
            }
            q_high.retain(|t| t.generation != generation);
            q_norm.retain(|t| t.generation != generation);
            q_retry.retain(|t| t.generation != generation);
            inflight.retain(|&(g, _), _| g != generation);
            ep_to_gen.retain(|_, g| *g != generation);
        }
        Cmd::SetSpeed(speed) => {
            *prof = profile(speed);
            *cur_inflight_cap = (*cur_inflight_cap).min(prof.max_inflight).max(prof.floor_inflight);
            *cur_rate = (*cur_rate).min(prof.max_rate).max(prof.floor_rate);
        }
        Cmd::RsaDone { generation } => {
            if let Some(gs) = gens.get_mut(&generation) {
                gs.maybe_finish(generation);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::UdpSocket;

    #[test]
    fn parses_a2s_info_with_edf_fields() {
        let mut pkt = Vec::new();
        pkt.extend_from_slice(b"\xff\xff\xff\xffI\x11");
        pkt.extend_from_slice(b"Test Server\0chernarusplus\0dayz\0DayZ\0");
        pkt.extend_from_slice(&0x5fb4u16.to_le_bytes()); // random short appid
        pkt.extend_from_slice(&[42, 60, 0, b'd', b'l', 1, 1]);
        pkt.extend_from_slice(b"1.30.164484\0");
        pkt.push(0x80 | 0x20 | 0x01);
        pkt.extend_from_slice(&2302u16.to_le_bytes());
        pkt.extend_from_slice(b"battleye,external,12:30\0");
        pkt.extend_from_slice(&221100u64.to_le_bytes());
        let row = parse_a2s_info(&pkt, u32::from(Ipv4Addr::new(192, 0, 2, 1)), 27016, 25).unwrap();
        assert_eq!(row.name.as_deref(), Some("Test Server"));
        assert_eq!(row.map, "Chernarusplus");
        assert_eq!(row.port, 2302);
        assert_eq!(row.players, Some(42));
        assert_eq!(row.max_players, Some(60));
        assert!(row.locked);
        assert_eq!(row.ping_ms, Some(25));
        assert_eq!(row.day(), Some(true));
    }

    #[test]
    fn reassembles_multipacket_rules_out_of_order() {
        let mut p1 = vec![0xfe, 0xff, 0xff, 0xff, 1, 0, 0, 0, 2, 1, 0, 0x04];
        p1.extend_from_slice(b"bar\0");
        let mut p0 = vec![0xfe, 0xff, 0xff, 0xff, 1, 0, 0, 0, 2, 0, 0, 0x04];
        p0.extend_from_slice(b"\xff\xff\xff\xffEfoo");
        let mut split = None;
        assert!(push_split_packet(&mut split, &p1).unwrap().is_none());
        let done = push_split_packet(&mut split, &p0).unwrap().unwrap();
        assert_eq!(normalize_rules_payload(&done), Some(&b"Efoobar\0"[..]));
    }

    #[test]
    fn local_engine_challenge_round_trip() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let port = server.local_addr().unwrap().port();
        let srv = thread::spawn(move || {
            let mut buf = [0u8; 64];
            let (n, peer) = server.recv_from(&mut buf).unwrap();
            assert_eq!(&buf[..n], INFO_REQUEST);
            server.send_to(b"\xff\xff\xff\xffA1234", peer).unwrap();
            let (n, peer2) = server.recv_from(&mut buf).unwrap();
            assert_eq!(peer, peer2);
            assert_eq!(&buf[..n], b"\xff\xff\xff\xffTSource Engine Query\x001234");
            let mut pkt = Vec::new();
            pkt.extend_from_slice(b"\xff\xff\xff\xffI\x11Local Mock\0enoch\0dayz\0DayZ\0");
            pkt.extend_from_slice(&0u16.to_le_bytes());
            pkt.extend_from_slice(&[5, 60, 0, b'd', b'l', 0, 1]);
            pkt.extend_from_slice(b"1.30.164484\0");
            pkt.push(0x80 | 0x20 | 0x01);
            pkt.extend_from_slice(&2302u16.to_le_bytes());
            pkt.extend_from_slice(b"battleye,08:00\0");
            pkt.extend_from_slice(&221100u64.to_le_bytes());
            server.send_to(&pkt, peer).unwrap();
        });
        let engine = Engine::new();
        let (tx, rx) = mpsc::channel();
        engine.begin(7, tx, None, NetworkSpeed::Fast, false);
        engine.enqueue(7, vec![(u32::from(Ipv4Addr::new(127, 0, 0, 1)), port)], 0, false);
        engine.mark_directory_done(7);
        let mut got_row = false;
        let mut got_done = false;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(3) && (!got_row || !got_done) {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(GuiEvent::ListRow(7, row)) => {
                    assert_eq!(row.name.as_deref(), Some("Local Mock"));
                    assert_eq!(row.map, "Livonia");
                    got_row = true;
                }
                Ok(GuiEvent::ListFinished(7, _)) => got_done = true,
                _ => {}
            }
        }
        srv.join().unwrap();
        assert!(got_row && got_done);
    }

    #[test]
    fn direct_query_handles_challenges_multipacket_rules_and_packet_loss() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, server.local_addr().unwrap().port());
        let srv = thread::spawn(move || {
            let mut buf = [0u8; 256];
            let mut dropped_first_info = false;
            let mut sent_info = false;
            let mut sent_rules = false;
            while !sent_info || !sent_rules {
                let (n, peer) = server.recv_from(&mut buf).unwrap();
                let pkt = &buf[..n];
                if pkt == INFO_REQUEST {
                    if !dropped_first_info {
                        // Simulate packet loss on the very first A2S_INFO packet.
                        dropped_first_info = true;
                        continue;
                    }
                    server.send_to(b"\xff\xff\xff\xffA\x11\x22\x33\x44", peer).unwrap();
                } else if pkt == RULES_REQUEST {
                    server.send_to(b"\xff\xff\xff\xffA\x55\x66\x77\x88", peer).unwrap();
                } else if pkt == b"\xff\xff\xff\xffTSource Engine Query\x00\x11\x22\x33\x44" {
                    let mut resp = Vec::new();
                    resp.extend_from_slice(b"\xff\xff\xff\xffI\x11Direct Mock\0chernarusplus\0dayz\0DayZ\0");
                    resp.extend_from_slice(&0u16.to_le_bytes());
                    resp.extend_from_slice(&[12, 60, 0, b'd', b'l', 0, 1]);
                    resp.extend_from_slice(b"1.30.164484\0");
                    resp.push(0x80 | 0x20 | 0x01);
                    resp.extend_from_slice(&2302u16.to_le_bytes());
                    resp.extend_from_slice(b"battleye,external,10:00\0");
                    resp.extend_from_slice(&221100u64.to_le_bytes());
                    server.send_to(&resp, peer).unwrap();
                    sent_info = true;
                } else if pkt == b"\xff\xff\xff\xffV\x55\x66\x77\x88" {
                    // Send a 2-part out-of-order A2S_RULES response with 1 rule (k=v).
                    let body = b"\xff\xff\xff\xffE\x01\x00foo\0bar\0";
                    let mid = body.len() / 2;
                    let mut p1 = vec![0xfe, 0xff, 0xff, 0xff, 9, 0, 0, 0, 2, 1, 0, 0x04];
                    p1.extend_from_slice(&body[mid..]);
                    let mut p0 = vec![0xfe, 0xff, 0xff, 0xff, 9, 0, 0, 0, 2, 0, 0, 0x04];
                    p0.extend_from_slice(&body[..mid]);
                    server.send_to(&p1, peer).unwrap();
                    server.send_to(&p0, peer).unwrap();
                    sent_rules = true;
                }
            }
        });
        let (row, rules) = match query_direct(addr, Duration::from_secs(3)) {
            Ok(v) => v,
            Err(DirectQueryError::Fatal(e)) => panic!("unexpected fatal error: {e}"),
            Err(DirectQueryError::UnsupportedProtocol) => panic!("unexpected unsupported"),
        };
        srv.join().unwrap();
        assert_eq!(row.name.as_deref(), Some("Direct Mock"));
        assert_eq!(row.port, 2302);
        assert_eq!(row.players, Some(12));
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].name, "foo");
        assert_eq!(rules[0].value, "bar");
    }

    #[test]
    fn query_direct_any_finds_responding_alternate_query_port() {
        let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
        let active = UdpSocket::bind("127.0.0.1:0").unwrap();
        active.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let silent_addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, silent.local_addr().unwrap().port());
        let active_addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, active.local_addr().unwrap().port());
        let srv = thread::spawn(move || {
            let mut buf = [0u8; 256];
            let mut sent_info = false;
            let mut sent_rules = false;
            while !sent_info || !sent_rules {
                let (n, peer) = active.recv_from(&mut buf).unwrap();
                let pkt = &buf[..n];
                if pkt == INFO_REQUEST {
                    let mut resp = Vec::new();
                    resp.extend_from_slice(b"\xff\xff\xff\xffI\x11Alt Port\0chernarusplus\0dayz\0DayZ\0");
                    resp.extend_from_slice(&0u16.to_le_bytes());
                    resp.extend_from_slice(&[1, 10, 0, b'd', b'l', 0, 1]);
                    resp.extend_from_slice(b"1.30.164484\0");
                    resp.push(0x80 | 0x20 | 0x01);
                    resp.extend_from_slice(&2302u16.to_le_bytes());
                    resp.extend_from_slice(b"external,10:00\0");
                    resp.extend_from_slice(&221100u64.to_le_bytes());
                    active.send_to(&resp, peer).unwrap();
                    sent_info = true;
                } else if pkt == RULES_REQUEST {
                    active.send_to(b"\xff\xff\xff\xffE\x00\x00", peer).unwrap();
                    sent_rules = true;
                }
            }
        });
        let t = Instant::now();
        let (win, row, _rules) =
            match query_direct_any(&[silent_addr, active_addr], 2302, Duration::from_secs(2)) {
                Ok(v) => v,
                Err(DirectQueryError::Fatal(e)) => panic!("unexpected fatal error: {e}"),
                Err(DirectQueryError::UnsupportedProtocol) => panic!("unexpected unsupported"),
            };
        srv.join().unwrap();
        assert_eq!(win, active_addr);
        assert_eq!(row.name.as_deref(), Some("Alt Port"));
        assert!(t.elapsed() < Duration::from_millis(900));
    }
}
