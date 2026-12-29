use super::wire::{self, Votes};
use super::*;
use futures_lite::StreamExt;
use mainline::async_dht::AsyncDht;
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, OnceLock},
    time::Instant,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::mpsc::{self as channel, WeakSender},
    task::JoinSet,
    time::{sleep, timeout},
};

const PORT: u16 = 39687;
const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 78, 91);
const QUERY: &[u8; 8] = b"DZQUERY1";
const MAX_PEERS: usize = 8;
type Dht = Arc<OnceLock<AsyncDht>>;
type Reply<T> = mpsc::Sender<T>;
enum Command {
    Lookup(Key, Reply<Option<Vec<u64>>>),
    Share(Key, u64, Vec<u64>, Reply<Result<()>>),
}
#[derive(Default)]
pub(in crate::gui) struct Peers {
    mode: Mode,
    tx: Option<channel::Sender<Command>>,
}
pub(in crate::gui) struct Client(Option<WeakSender<Command>>);

impl Peers {
    pub(in crate::gui) fn restore() -> Self {
        Self::start(configured()).unwrap_or_default()
    }
    pub(in crate::gui) fn mode(&self) -> Mode {
        self.mode
    }
    pub(in crate::gui) fn client(&self) -> Client {
        Client(self.tx.as_ref().map(|s| s.downgrade()))
    }
    pub(in crate::gui) fn configure(&mut self, mode: Mode) -> Result<()> {
        if mode == self.mode {
            return Ok(());
        }
        let path = setting()?;
        session::store(&path, &mode)?;
        *self = Self::default();
        *self = Self::start(mode)?;
        Ok(())
    }
    fn start(mode: Mode) -> Result<Self> {
        Self::start_at(mode, SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PORT))
    }
    fn start_at(mode: Mode, bind: SocketAddrV4) -> Result<Self> {
        if mode == Mode::Off {
            return Ok(Self::default());
        }
        let (tx, rx) = channel::channel(8);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        std::thread::Builder::new()
            .name("DayZ peer exchange".into())
            .spawn(move || {
                runtime.block_on(run(mode, rx, bind));
            })?;
        Ok(Self { mode, tx: Some(tx) })
    }
    pub(super) fn publish(
        &self,
        server: Key,
        at: u64,
        mods: Vec<u64>,
    ) -> Result<mpsc::Receiver<Result<()>>> {
        let (done, rx) = mpsc::channel();
        self.tx
            .as_ref()
            .context("Peers disabled")?
            .try_send(Command::Share(server, at, mods, done))
            .map_err(|_| anyhow!("Peer worker busy"))?;
        Ok(rx)
    }
}

impl Client {
    pub(in crate::gui) fn recover(self, row: &ServerRow, r: &mut Requirements) {
        if !local::eligible(r) {
            return;
        }
        let (Some(server), Some(tx)) = (key(row), self.0.and_then(|w| w.upgrade())) else {
            return;
        };
        let (done, rx) = mpsc::channel();
        if tx.try_send(Command::Lookup(server, done)).is_err() {
            return;
        }
        drop(tx);
        if let Ok(Some(ids)) = rx.recv_timeout(Duration::from_secs(4)) {
            local::apply(r, &ids, "peer reports");
        }
    }
}

fn topic(server: &Key) -> mainline::Id {
    mainline::Id::from_bytes(&server[..20]).expect("20-byte peer topic")
}
fn lan(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local() || ip.is_loopback()
}
fn query(server: &Key) -> [u8; 40] {
    let mut msg = [0; 40];
    msg[..8].copy_from_slice(QUERY);
    msg[8..].copy_from_slice(server);
    msg
}
async fn request(addr: SocketAddrV4, server: Key) -> Option<wire::Report> {
    let mut socket = TcpStream::connect(addr).await.ok()?;
    socket.write_all(&query(&server)).await.ok()?;
    let size = socket.read_u32().await.ok()? as usize;
    if size > wire::MAX_FRAME {
        return None;
    }
    let mut raw = vec![0; size];
    socket.read_exact(&mut raw).await.ok()?;
    wire::verify(&server, raw, now())
}

async fn lan_peers(server: Key, tx: channel::Sender<SocketAddrV4>) -> std::io::Result<()> {
    let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    sock.set_multicast_ttl_v4(1)?;
    let mut pkt = [0; 48];
    pkt[..40].copy_from_slice(&query(&server));
    SystemRandom::new()
        .fill(&mut pkt[40..])
        .map_err(|_| std::io::Error::other("no random source"))?;
    sock.send_to(&pkt, (GROUP, PORT)).await?;
    let mut buf = [0; 49];
    while let Ok((len, SocketAddr::V4(addr))) = sock.recv_from(&mut buf).await {
        if len != 48 {
            continue;
        }
        if lan(*addr.ip())
            && addr.port() == PORT
            && buf[..48] == pkt
            && tx.send(addr).await.is_err()
        {
            break;
        }
    }
    Ok(())
}
fn internet_address(addr: SocketAddrV4) -> bool {
    public(*addr.ip()) && addr.port() == PORT
}
async fn internet_peers(
    server: Key,
    dht: Dht,
    tx: channel::Sender<SocketAddrV4>,
    allowed: impl Fn(SocketAddrV4) -> bool,
) {
    while dht.get().is_none() {
        sleep(Duration::from_millis(50)).await;
    }
    let mut stream = dht.get().unwrap().get_peers(topic(&server));
    while let Some(addrs) = stream.next().await {
        for addr in addrs {
            // Never let a public announcement direct traffic to private hosts or arbitrary ports.
            if allowed(addr) && tx.send(addr).await.is_err() {
                return;
            }
        }
    }
}

async fn collect(server: Key, mut rx: channel::Receiver<SocketAddrV4>, budget: Duration) -> Votes {
    let mut votes = Votes::default();
    let mut contacted = HashSet::new();
    let mut pending = JoinSet::new();
    let deadline = sleep(budget);
    tokio::pin!(deadline);
    let mut done = false;
    loop {
        if done && pending.is_empty() {
            break;
        }
        tokio::select! {
            _=&mut deadline=>break,
            next=rx.recv(),if !done=>{
                let Some(addr)=next else{done=true;continue;};
                if contacted.insert(addr) {
                    pending.spawn(async move {timeout(Duration::from_millis(1200),request(addr,server)).await.ok().flatten()});
                    done=contacted.len()>=MAX_PEERS;
                }
            }
            Some(reply)=pending.join_next(),if !pending.is_empty()=>{
                if let Ok(Some(report))=reply {votes.add(report);}
                if votes.conflict{break;}
            }
        }
    }
    #[cfg(test)]
    if std::env::var_os("DAYZ_AUDIT_QUERY").is_some() {
        println!(
            "Direct peer endpoints tried={}, conflicting={}, agreed_pair={}",
            contacted.len(),
            votes.conflict,
            votes.agreed().is_some()
        );
    }
    votes
}

fn cache_path(server: &Key, mode: Mode) -> Option<PathBuf> {
    let name: String = server.iter().map(|b| format!("{b:02x}")).collect();
    session::path(&format!("peer-cache-v1/{mode:?}-{name}.json"))
}
fn cached(path: &PathBuf, server: &Key) -> Option<Votes> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let encoded: String = read_json(fs::File::open(path).ok()?).ok()?;
    if encoded.len() > wire::MAX_FRAME * 3 {
        return None;
    }
    Votes::decode(server, &STANDARD.decode(encoded).ok()?, now())
}
async fn lookup(mode: Mode, server: Key, dht: Dht) -> Option<Vec<u64>> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let (tx, rx) = channel::channel(32);
    let mut discovery = JoinSet::new();
    if mode == Mode::Internet {
        discovery.spawn(internet_peers(server, dht, tx.clone(), internet_address));
    }
    discovery.spawn(async move {
        let _ = timeout(Duration::from_millis(400), lan_peers(server, tx)).await;
    });
    let budget = if mode == Mode::Internet {
        Duration::from_millis(2600)
    } else {
        Duration::from_millis(1500)
    };
    let mut votes = collect(server, rx, budget).await;
    let new_pair = votes.agreed().is_some();
    if let Some(path) = cache_path(&server, mode) {
        if !votes.conflict && votes.agreed().is_none() {
            if let Some(old) = cached(&path, &server) {
                votes.merge(old);
            }
        }
        if votes.conflict {
            // Invalidate only our cached pair. Never replay a vetoed order.
            let _ = session::store(&path, &"");
        } else if new_pair {
            if let Some(pair) = votes.encode() {
                let _ = session::store(&path, &STANDARD.encode(pair));
            }
        }
    }
    votes.agreed().map(<[u64]>::to_vec)
}

struct Shared {
    at: u64,
    raw: Arc<Vec<u8>>,
    announce_after: Instant,
}
type Shares = HashMap<Key, Shared>;
struct Host {
    tcp: TcpListener,
    udp: UdpSocket,
    shares: Shares,
}
impl Host {
    async fn bind(bind: SocketAddrV4) -> Result<Self> {
        let tcp = TcpListener::bind(bind)
            .await
            .context("TCP port 39687 unavailable")?;
        let udp = UdpSocket::bind(bind)
            .await
            .context("UDP port 39687 unavailable")?;
        if !bind.ip().is_loopback() {
            udp.join_multicast_v4(GROUP, Ipv4Addr::UNSPECIFIED)?;
        }
        Ok(Self {
            tcp,
            udp,
            shares: HashMap::new(),
        })
    }
}
type ShareMap = Arc<HashMap<Key, (u64, Arc<Vec<u8>>)>>;

async fn answer(mut stream: TcpStream, shares: ShareMap) -> std::io::Result<()> {
    let mut buf = [0; 40];
    stream.read_exact(&mut buf).await?;
    if &buf[..8] == QUERY {
        let topic: Key = buf[8..].try_into().unwrap();
        if let Some((_, raw)) = shares.get(&topic).filter(|(at, _)| wire::fresh(*at, now())) {
            stream.write_u32(raw.len() as u32).await?;
            stream.write_all(raw).await?;
        }
    }
    Ok(())
}
async fn serve(host: &Host, mode: Mode, connections: &mut JoinSet<()>) {
    let mut packet = [0; 49];
    tokio::select! {
        Ok((48,SocketAddr::V4(addr)))=host.udp.recv_from(&mut packet)=>{
            if lan(*addr.ip()) && &packet[..8]==QUERY {
                let topic:Key=packet[8..40].try_into().unwrap();
                if host.shares.get(&topic).is_some_and(|s|wire::fresh(s.at,now())) {
                    let _=host.udp.send_to(&packet[..48],addr).await;
                }
            }
        }
        Ok((socket,SocketAddr::V4(addr)))=host.tcp.accept(),if connections.len()<4=>{
            if lan(*addr.ip()) || (mode==Mode::Internet && public(*addr.ip())) {
                let snapshot=Arc::new(host.shares.iter().map(|(k,v)|(*k,(v.at,v.raw.clone()))).collect());
                connections.spawn(async move {let _=timeout(Duration::from_secs(2),answer(socket,snapshot)).await;});
            }
        }
        else=>sleep(Duration::from_millis(20)).await,
    }
}
async fn run(mode: Mode, mut rx: channel::Receiver<Command>, bind: SocketAddrV4) {
    let dht = Dht::default();
    if mode == Mode::Internet {
        // DNS and routing table initialization must not delay the GUI or LAN.
        let slot = dht.clone();
        std::thread::spawn(move || {
            if let Ok(node) = mainline::Dht::client() {
                let _ = slot.set(node.as_async());
            }
        });
    }
    let mut host: Option<Host> = None;
    let mut lookups = JoinSet::new();
    let mut connections = JoinSet::new();
    let mut announcements = JoinSet::new();
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        while connections.try_join_next().is_some() {}
        tokio::select! {
            command=rx.recv()=>match command {
                None=>break,
                Some(Command::Lookup(server,done))=>{
                    if lookups.len()<2 {
                        let slot=dht.clone();
                        lookups.spawn(async move {let _=done.send(lookup(mode,server,slot).await);});
                    }
                }
                Some(Command::Share(server,at,mods,done))=>{
                    let result=async {
                        ensure!(wire::fresh(at,now()),"Expired launch");
                        let raw=Arc::new(wire::sign(&signing_seed(&server)?,&server,at,&mods)?);
                        if host.is_none(){host=Some(Host::bind(bind).await?);}
                        host.as_mut().unwrap().shares.insert(server,Shared{at,raw,announce_after:Instant::now()});
                        Ok(())
                    }.await;
                    let _=done.send(result);
                }
            },
            _=async{serve(host.as_ref().unwrap(),mode,&mut connections).await},if host.is_some()=>{},
            _=tick.tick()=>{
                if let Some(h)=&mut host {
                    h.shares.retain(|_,s|wire::fresh(s.at,now()));
                    if let Some(node)=dht.get(){
                        for (server,share) in &mut h.shares {
                            if announcements.len()>=2{break;}
                            if Instant::now() >= share.announce_after {
                                let id=topic(server);
                                let node=node.clone();
                                let key=*server;
                                announcements.spawn(async move{
                                    let success = node.announce_peer(id,Some(PORT)).await.is_ok();
                                    (key,success)
                                });
                                share.announce_after=Instant::now()+Duration::from_secs(600);
                            }
                        }
                    }
                    if h.shares.is_empty(){host=None;}
                }
            },

            _=lookups.join_next(),if !lookups.is_empty()=>{},
            Some(Ok((key,false)))=announcements.join_next(),if !announcements.is_empty()=>{
                if let Some(share)=host.as_mut().and_then(|h|h.shares.get_mut(&key)) {
                    share.announce_after=Instant::now()+Duration::from_secs(30);
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::req;
    use super::*;

    #[test]
    fn public_dht_cannot_select_a_private_address_or_another_port() {
        for addr in [
            "192.168.0.1:39687",
            "127.0.0.1:39687",
            "8.8.8.8:80",
            "0.0.0.0:39687",
            "224.0.0.1:39687",
        ] {
            assert!(!internet_address(addr.parse().unwrap()));
        }
        assert!(internet_address("8.8.8.8:39687".parse().unwrap()));
    }

    async fn publisher(server: Key, seed: u8, mods: &[u64]) -> SocketAddrV4 {
        let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let SocketAddr::V4(addr) = tcp.local_addr().unwrap() else {
            unreachable!()
        };
        let at = now();
        let raw = wire::sign(&[seed; 32], &server, at, mods).unwrap();
        let shares = Arc::new(HashMap::from([(server, (at, Arc::new(raw)))]));
        tokio::spawn(async move {
            while let Ok((socket, _)) = tcp.accept().await {
                let _ = answer(socket, shares.clone()).await;
            }
        });
        addr
    }
    async fn from_addrs(server: Key, addrs: &[SocketAddrV4]) -> Votes {
        let (tx, rx) = channel::channel(8);
        for addr in addrs {
            tx.try_send(*addr).unwrap();
        }
        drop(tx);
        collect(server, rx, Duration::from_secs(2)).await
    }
    #[tokio::test]
    async fn direct_peers_need_two_keys_and_no_disagreement() {
        let server = [2; 32];
        let a = publisher(server, 1, &[1, 2, 3]).await;
        let dup = publisher(server, 1, &[1, 2, 3]).await;
        let b = publisher(server, 2, &[1, 2, 3]).await;
        let c = publisher(server, 3, &[1, 3, 2]).await;
        assert!(from_addrs(server, &[]).await.agreed().is_none());
        assert!(from_addrs(server, &[a, dup, a]).await.agreed().is_none());
        assert!(from_addrs(server, &[a, b, c]).await.conflict);
        assert!(from_addrs([5; 32], &[a, b]).await.agreed().is_none());
        let votes = from_addrs(server, &[a, b]).await;
        let mut cut = req(&[1], 3);
        local::apply(&mut cut, votes.agreed().unwrap(), "peer reports");
        assert!(cut.ready());
        assert!(matches!(
            cut.status,
            ListStatus::Suggested { advertised: 1, .. }
        ));
        for mut invalid in [req(&[2], 3), req(&[1], 4)] {
            local::apply(&mut invalid, votes.agreed().unwrap(), "peer reports");
            assert!(!invalid.ready());
        }
    }
    #[tokio::test]
    async fn stalled_peer_cannot_hold_up_recovery() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let SocketAddr::V4(addr) = listener.local_addr().unwrap() else {
            unreachable!()
        };
        let (tx, rx) = channel::channel(1);
        tx.try_send(addr).unwrap();
        let start = Instant::now();
        assert!(collect([0; 32], rx, Duration::from_millis(80))
            .await
            .agreed()
            .is_none());
        assert!(start.elapsed() < Duration::from_secs(1));
    }
    #[tokio::test]
    #[ignore = "Isolated loopback DHT with two actual TCP publishers"]
    async fn local_dht_order_exchange() {
        let testnet = mainline::Testnet::builder(10)
            .bind_address(Ipv4Addr::LOCALHOST)
            .build()
            .unwrap();
        let node = || {
            mainline::Dht::builder()
                .bootstrap(&testnet.bootstrap)
                .bind_address(Ipv4Addr::LOCALHOST)
                .build()
                .unwrap()
                .as_async()
        };
        let server = [5; 32];
        let ids: Vec<_> = (1..=10_000).rev().collect();
        let a = publisher(server, 1, &ids).await;
        let b = publisher(server, 2, &ids).await;
        let first = node();
        let second = node();
        let client = Dht::default();
        client.set(node()).unwrap();
        for (source, addr) in [(first, a), (second, b)] {
            timeout(
                Duration::from_secs(10),
                source.announce_peer(topic(&server), Some(addr.port())),
            )
            .await
            .unwrap()
            .unwrap();
        }
        let (tx, rx) = channel::channel(32);
        let search = tokio::spawn(internet_peers(server, client, tx, move |addr| {
            addr == a || addr == b
        }));
        let votes = collect(server, rx, Duration::from_millis(2600)).await;
        search.abort();
        assert_eq!(votes.agreed(), Some(ids.as_slice()));
        println!("10 isolated DHT nodes, two independent loopback publishers, 10000 signed Workshop IDs recovered in order.");
    }

    #[test]
    #[ignore = "Bind synthetic report to loopback in a dedicated profile"]
    fn publisher_opt_in_and_shutdown() -> Result<()> {
        let profile = PathBuf::from(std::env::var("LOCALAPPDATA")?);
        ensure!(
            profile.file_name() == Some(std::ffi::OsStr::new("peer-host-profile"))
                && !profile.exists(),
            "Use an empty isolated test profile"
        );
        fs::create_dir(&profile)?;
        let addr = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?.local_addr()?;
        let SocketAddr::V4(addr) = addr else {
            unreachable!()
        };
        let mut peers = Peers::start_at(Mode::Lan, addr)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        assert!(std::net::TcpStream::connect(addr).is_err());
        let server = [8; 32];
        let done = peers.publish(server, now(), vec![17, 42, 21])?;
        done.recv_timeout(Duration::from_secs(3))??;
        runtime.block_on(async {
            let sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
            let mut msg = [15; 48];
            msg[..40].copy_from_slice(&query(&server));
            sock.send_to(&msg, addr).await.unwrap();
            let mut response = [0; 48];
            assert_eq!(
                timeout(Duration::from_secs(1), sock.recv(&mut response))
                    .await
                    .unwrap()
                    .unwrap(),
                48
            );
            assert_eq!(response, msg);
            assert_eq!(request(addr, server).await.unwrap().mods, [17, 42, 21]);
            assert!(request(addr, [1; 32]).await.is_none());
        });
        peers.configure(Mode::Off)?;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            if let Ok(udp) = std::net::UdpSocket::bind(addr) {
                drop(udp);
                assert!(std::net::TcpStream::connect(addr).is_err());
                println!("No listener before share. UDP challenge, signed TCP transfer and unknown-topic rejection passed. Off released both sockets.");
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        anyhow::bail!("Listener remained open")
    }

    /// Read one catalog endpoint. Internet lookups require explicit test selection,
    /// a public server and unresolved mod records. No publication.
    #[test]
    #[ignore = "Query one named catalog endpoint and optionally try read-only peer recovery"]
    fn audit_live_overflow() -> Result<()> {
        use crate::gui::{browser::ServerList, review};
        use ssq::rules::arma3::Arma3Rules;
        let addr: SocketAddrV4 = std::env::var("DAYZ_AUDIT_QUERY")?.parse()?;
        ensure!(public(*addr.ip()), "Expected a public catalog server");
        let mut row = ServerList::Community
            .cached_servers()
            .into_iter()
            .find(|r| review::endpoint(r).ok() == Some(addr))
            .context("No matching catalog server")?;
        let info = ssq::Client::new(Duration::from_secs(4))?.info(addr)?;
        ensure!(
            info.name.to_string().trim() == row.display_name().unwrap_or(""),
            "Catalog name changed"
        );
        ensure!(
            info.map.to_string().eq_ignore_ascii_case(&row.map),
            "Catalog map changed"
        );
        if let Some(port) = info.extended_server_info.port {
            ensure!(port as u32 == row.port, "Game port changed");
        }
        row.locked |= info.visibility;
        let start = Instant::now();
        let rules = review::query(addr).map_err(anyhow::Error::msg)?;
        let elapsed = start.elapsed().as_millis();
        let parsed = Arma3Rules::from_rules(&rules)?;
        let declared = review::overflow::declared_count(&rules);
        let direct = review::from_rules(&row, &rules).map_err(anyhow::Error::msg)?;
        let eligible = key(&row).is_some() && local::eligible(&direct);
        let mut lookup = false;
        let setup_start = Instant::now();
        let (result, setup_ms, steam_items) = review::with_callbacks(None, |client| {
            let result = review::resolve_setup(
                &row,
                || Ok(direct.clone()),
                client,
                |r| {
                    if eligible
                        && local::eligible(r)
                        && std::env::var("DAYZ_AUDIT_PEERS").as_deref() == Ok("1")
                    {
                        let network = Peers::start(Mode::Internet).expect("Peer startup");
                        std::thread::sleep(Duration::from_secs(4));
                        network.client().recover(&row, r);
                        lookup = true;
                    }
                },
            )?;
            let setup_ms = setup_start.elapsed().as_millis();
            let steam_items = client
                .map(|client| review::metadata::audit_items(client, &result))
                .unwrap_or_default();
            Ok::<_, String>((result, setup_ms, steam_items))
        })
        .map_err(anyhow::Error::msg)?;
        let ids: Vec<_> = result.items.iter().filter_map(|m| m.id).collect();
        let snapshot = serde_json::json!({
            "unix":now(),"server":row.display_name(),"query":addr,"game_port":row.port,"map":row.map,
            "password_required":info.visibility,"rules_ms":elapsed,"flags":parsed.general_flags.0,
            "mod_overflow":parsed.general_flags.mod_list_overflow(),"signature_overflow":parsed.general_flags.signature_list_overflow(),
            "parser_truncated":parsed.truncated,"declared_records":declared,"decoded_records":parsed.mods.len(),
            "dlc_records":parsed.mods.iter().filter(|m|m.is_dlc).count(),
            "direct_workshop_count":direct.items.len(),"direct_status":format!("{:?}",direct.status),
            "peer_eligible":eligible,"peer_lookup":lookup,"result_status":format!("{:?}",result.status),
            "ready":result.ready(),"final_unique":ids.iter().collect::<HashSet<_>>().len(),
            "direct":direct.items.iter().map(|i|serde_json::json!({"id":i.id,"name":i.name})).collect::<Vec<_>>(),
            "setup_ms":setup_ms,"steam_items":steam_items,
            "final":result.items.iter().map(|i|serde_json::json!({"id":i.id,"name":i.name})).collect::<Vec<_>>(),
            "final_ids":ids
        });
        println!("AUDIT_JSON {snapshot}");
        println!(
            "Steam recheck: {} of {} IDs in {} ms after {} ms setup",
            steam_items.len(),
            ids.len(),
            setup_start.elapsed().as_millis() - setup_ms,
            setup_ms
        );
        if std::env::var("DAYZ_AUDIT_REQUIRE_RECOVERY").as_deref() == Ok("1") {
            ensure!(
                direct.items.iter().any(|m| m.id.is_none()),
                "No missing IDs in this reply"
            );
            ensure!(
                result.ready() && valid_ids(&ids) && direct.minimum == Some(ids.len()),
                "Unresolved count or duplicate ID"
            );
            ensure!(
                matches!(result.status, ListStatus::Suggested { .. }),
                "Expected confirmation before setup"
            );
            ensure!(
                direct
                    .items
                    .iter()
                    .zip(&ids)
                    .all(|(m, id)| m.id.is_none_or(|i| i == *id)),
                "Known IDs moved"
            );
            ensure!(
                steam_items
                    .iter()
                    .map(|(id, _)| *id)
                    .eq(ids.iter().copied()),
                "Steam could not validate every item"
            );
        }
        println!("{} · overflow={} · declared={declared:?} decoded={} · direct_ids={} final_ids={} · eligible={eligible} lookup={lookup} status={:?}",row.display_name().unwrap(),parsed.general_flags.mod_list_overflow(),parsed.mods.len(),direct.items.iter().filter(|m|m.id.is_some()).count(),ids.len(),result.status);
        if std::env::var("DAYZ_AUDIT_REQUIRE_OVERFLOW").as_deref() == Ok("1") {
            ensure!(
                parsed.general_flags.mod_list_overflow(),
                "Server did not flag mod overflow"
            );
            ensure!(
                result.ready() && ids.len() == result.items.len() && valid_ids(&ids),
                "Incomplete or invalid list"
            );
            ensure!(
                declared == Some(parsed.mods.len()) || result.items.len() > direct.items.len(),
                "Missing declared entries"
            );
        }
        Ok(())
    }
}
