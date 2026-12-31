//! Server socket loop. Ports `LiteNetManager.cs` receive path (`HandleMessageReceived`),
//! connection request lifecycle (`ConnectionRequest.cs`, `OnConnectionSolved`), the logic
//! thread (`UpdateLogic`) and the SCP:SL A2S query hook.
//!
//! The game says when a frame begins and ends. At its beginning the datagrams that have arrived are read, at its end the
//! messages of the frame leave together, in as few datagrams as they fit in. While it waits for the next one, it looks after
//! the sockets every `POLL`, for pings, acknowledgements and lost packets. All of that happens on the thread of the game: to
//! wake another one costs more than what there is to do. Only when the game is late or sleeps, a thread of its own takes over.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

use crate::a2s;
use crate::channel::MOST_WAIT;
use crate::consts::{POSSIBLE_MTU, PROTOCOL_ID};
use crate::socket::Socket;

/// How often somebody looks after the sockets while there are peers.
const POLL: Duration = Duration::from_millis(4);
/// How late the game may be before the other thread takes over.
const LATE: Duration = Duration::from_millis(15);
/// How long that thread sleeps at a time while the game does everything.
const WATCH: Duration = Duration::from_millis(100);
/// Without peers it waits for a datagram, and this long at most.
const QUIET: Duration = Duration::from_millis(500);

/// Hard caps against spoofed-source floods (the C# has none).
const MAX_PENDING_REQUESTS: usize = 4096;
/// How many peers may stay around only to be told until they confirm it that they are rejected.
const MAX_REJECTED: usize = 256;
/// How many datagrams of strangers get an answer in one look at the sockets.
const MAX_ANSWERS: usize = 256;
/// How long the challenge of an A2S query is valid, once or twice.
const A2S_CHALLENGE_TTL: u64 = 4;
use crate::packet::{self as pk, ConnectRequestPacket, DeliveryMethod, DisconnectReason, PacketProperty};
use crate::peer::{ConnectRequestResult, ConnectionState, Peer, PeerConfig, PeerId, ShutdownResult, UpdateAction};

pub type RequestId = u64;

/// Transport options (`LiteNetLib4MirrorTransport` defaults).
#[derive(Clone)]
pub struct NetConfig {
    pub bind_v4: Ipv4Addr,
    pub bind_v6: Option<Ipv6Addr>,
    pub port: u16,
    pub ping_interval_ms: u32,
    pub disconnect_timeout_ms: u32,
    pub channels_count: u8,
    pub mtu_discovery: bool,
    pub mtu_override: usize,
    pub max_fragments: u16,
    /// Builds the A2S_INFO response (`SteamServerInfo.Serialize`). `None` disables A2S.
    pub a2s_info: Option<Arc<dyn Fn() -> Vec<u8> + Send + Sync>>,
}

impl Default for NetConfig {
    fn default() -> Self {
        Self {
            bind_v4: Ipv4Addr::UNSPECIFIED,
            bind_v6: Some(Ipv6Addr::UNSPECIFIED),
            port: 7777,
            ping_interval_ms: 1000,
            disconnect_timeout_ms: 5000,
            channels_count: 6,
            mtu_discovery: false,
            mtu_override: 0,
            max_fragments: u16::MAX,
            a2s_info: None,
        }
    }
}

/// Pending connection request handed to the application (auth layer).
#[derive(Clone, Debug)]
pub struct ConnectionRequest {
    pub id: RequestId,
    pub addr: SocketAddr,
    /// User data after the LiteNetLib connect header (SCP:SL preauth payload).
    pub data: Vec<u8>,
}

#[derive(Debug)]
pub enum NetEvent {
    ConnectionRequest(ConnectionRequest),
    Connected { peer: PeerId, addr: SocketAddr },
    Receive { peer: PeerId, channel: u8, method: DeliveryMethod, data: Vec<u8> },
    Disconnected { peer: PeerId, reason: DisconnectReason, data: Vec<u8> },
}

#[derive(Clone, Copy, Debug)]
pub struct PeerInfo {
    pub addr: SocketAddr,
    pub ping: i32,
    pub rtt: i32,
    pub mtu: usize,
}

struct Shared {
    manager: Mutex<NetManager>,
    started: Instant,
    /// When the game looks after the sockets next, in microseconds after `started`.
    next_look: AtomicU64,
    /// The sockets are gone and nobody will answer.
    over: AtomicBool,
}
impl Shared {
    /// A panic elsewhere does not make the data any worse.
    fn manager(&self) -> MutexGuard<'_, NetManager> {
        self.manager.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// The next look of the game is at `time`.
    fn covers_until(&self, time: Instant) {
        self.next_look.store(time.saturating_duration_since(self.started).as_micros() as u64, Ordering::Relaxed);
    }
    /// How long the game has been late with that.
    fn late(&self, now: Instant) -> Duration {
        let next = Duration::from_micros(self.next_look.load(Ordering::Relaxed));
        now.saturating_duration_since(self.started).saturating_sub(next)
    }
    fn stop(&self) {
        if self.over.swap(true, Ordering::Relaxed) {
            return;
        }
        // graceful: tell every connected peer we are leaving
        let mut manager = self.manager();
        for p in manager.peers.iter_mut().flatten() {
            if p.state == ConnectionState::Connected {
                p.shutdown(&[], false);
            }
        }
        manager.collect_outboxes();
        manager.transmit();
    }
}

/// Ends the thread with the last handle.
struct Owner(Arc<Shared>);
impl Drop for Owner {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Cloneable handle to the transport.
#[derive(Clone)]
pub struct NetHandle(Arc<Owner>);

impl NetHandle {
    /// Does something with the manager, unless it is over.
    fn with<R: Default>(&self, what: impl FnOnce(&mut NetManager) -> R) -> R {
        let shared = &self.0 .0;
        if shared.over.load(Ordering::Relaxed) {
            return R::default();
        }
        what(&mut shared.manager())
    }
    /// The same for something whose answer leaves at once.
    fn at_once<R: Default>(&self, what: impl FnOnce(&mut NetManager) -> R) -> R {
        self.with(|manager| {
            manager.now = Instant::now();
            let result = what(manager);
            manager.collect_outboxes();
            manager.transmit();
            result
        })
    }
    /// The start of a frame: what has arrived by now becomes events.
    pub fn begin_frame(&self) {
        let now = Instant::now();
        self.0 .0.covers_until(now);
        self.with(|manager| {
            manager.receive(now);
            manager.transmit();
        });
    }
    /// The end of a frame: what was sent during it leaves.
    pub fn end_frame(&self) {
        let now = Instant::now();
        self.0 .0.covers_until(now);
        self.with(|manager| manager.look(now, true));
    }
    /// Waits for the next frame and looks after the sockets in the meantime.
    pub fn wait_until(&self, time: Instant) {
        loop {
            let left = time.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            // Without peers, whatever arrives can wait for the next frame.
            let step = if left > POLL * 3 / 2 && self.with(|manager| manager.has_peers()) { POLL } else { left };
            self.0 .0.covers_until(Instant::now() + step);
            std::thread::sleep(step);
            if step == left {
                return;
            }
            self.with(|manager| manager.look(Instant::now(), false));
        }
    }
    /// Queue `data` on `peer` until the end of the frame. Errors (not connected / too big) are logged, matching
    /// `LiteNetLib4MirrorServer.Send` swallowing exceptions.
    pub fn send(&self, peer: PeerId, channel: u8, method: DeliveryMethod, data: impl AsRef<[u8]>) {
        let (data, header) = (data.as_ref(), Peer::header_size(method));
        let mut packet = Vec::with_capacity(header + data.len());
        packet.resize(header, 0);
        packet.extend_from_slice(data);
        self.with(|manager| manager.send_to(peer, channel, method, packet));
    }
    pub fn disconnect(&self, peer: PeerId, data: Vec<u8>) {
        self.at_once(|manager| {
            manager.disconnect_peer(peer, DisconnectReason::DisconnectPeerCalled, false, &data, Vec::new());
        });
    }
    /// Accept and get the new peer id (`ConnectionRequest.Accept()` return value).
    pub fn accept(&self, id: RequestId) -> Option<PeerId> {
        self.at_once(|manager| manager.solve(id, Solve::Accept))
    }
    /// `Reject` (peer kept to resend Disconnect until acked).
    pub fn reject(&self, id: RequestId, data: Vec<u8>) {
        self.at_once(|manager| manager.solve(id, Solve::Reject(data)));
    }
    /// `RejectForce` (single Disconnect datagram, no state kept).
    pub fn reject_force(&self, id: RequestId, data: Vec<u8>) {
        self.at_once(|manager| manager.solve(id, Solve::RejectForce(data)));
    }
    /// `LiteNetLib4MirrorServer.Peers[peer].Ping` in milliseconds.
    pub fn peer_ping(&self, peer: PeerId) -> Option<i32> {
        self.with(|manager| manager.peer(peer).map(Peer::ping))
    }
    pub fn peer_info(&self, peer: PeerId) -> Option<PeerInfo> {
        self.with(|manager| {
            let info = |p: &Peer| PeerInfo { addr: p.addr, ping: p.ping(), rtt: p.round_trip_time(), mtu: p.mtu() };
            manager.peer(peer).map(info)
        })
    }
    pub fn connected_count(&self) -> usize {
        self.with(|manager| manager.connected)
    }
    pub fn pending_requests(&self) -> usize {
        self.with(|manager| manager.requests.len())
    }
    pub fn stop(&self) {
        self.0 .0.stop();
    }
}

struct PendingRequest {
    packet: ConnectRequestPacket,
}

pub struct NetManager {
    cfg: NetConfig,
    peer_cfg: PeerConfig,
    sock4: Socket,
    sock6: Option<Socket>,
    peers: Vec<Option<Peer>>,
    by_addr: HashMap<SocketAddr, PeerId>,
    free_ids: VecDeque<PeerId>,
    last_peer_id: PeerId,
    connected: usize,
    requests: HashMap<SocketAddr, PendingRequest>,
    request_ids: HashMap<RequestId, SocketAddr>,
    next_request: RequestId,
    /// What the challenges of A2S queries are made of. To remember them would take room for every address somebody makes up.
    a2s_secret: std::hash::RandomState,
    started: Instant,
    /// How many strangers have had an answer in this look at the sockets.
    answered: usize,
    events: mpsc::UnboundedSender<NetEvent>,
    /// What has to leave, and since when.
    out: Vec<(SocketAddr, Vec<u8>, Instant)>,
    /// Whether some of it waits for the system to have room, and when that was last so. Nothing counts as lost for having waited
    /// here: to send it again would only make the queue longer.
    waits: bool,
    jammed: Option<Instant>,
    /// What just arrived, one after the other, and who sent how much of it. Only in use within `receive`.
    arrived: (Vec<u8>, Vec<(SocketAddr, usize)>),
    /// Of the last look at the sockets.
    now: Instant,
}

impl NetManager {
    /// Binds sockets and starts the thread. Returns the command handle and event stream.
    pub async fn start(cfg: NetConfig) -> std::io::Result<(NetHandle, mpsc::UnboundedReceiver<NetEvent>)> {
        let (manager, events) = Self::bind(cfg)?;
        let shared = Arc::new(Shared {
            manager: Mutex::new(manager),
            started: Instant::now(),
            next_look: AtomicU64::new(0),
            over: AtomicBool::new(false),
        });
        let of_thread = Arc::downgrade(&shared);
        std::thread::Builder::new().name("network".into()).spawn(move || Self::stand_in(&of_thread))?;
        Ok((NetHandle(Arc::new(Owner(shared))), events))
    }

    fn bind(cfg: NetConfig) -> std::io::Result<(Self, mpsc::UnboundedReceiver<NetEvent>)> {
        let sock4 = Socket::bind(SocketAddr::new(IpAddr::V4(cfg.bind_v4), cfg.port))?;
        let sock6 = match cfg.bind_v6 {
            Some(a) => match Socket::bind(SocketAddr::new(IpAddr::V6(a), cfg.port)) {
                Ok(s) => Some(s),
                Err(e) => {
                    tracing::warn!("IPv6 bind failed, continuing IPv4-only: {e}");
                    None
                }
            },
            None => None,
        };
        let (events, receiver) = mpsc::unbounded_channel();
        let peer_cfg = PeerConfig {
            channels_count: cfg.channels_count,
            mtu_discovery: cfg.mtu_discovery,
            mtu_override: cfg.mtu_override,
            max_fragments: cfg.max_fragments,
        };
        let manager = NetManager {
            cfg,
            peer_cfg,
            sock4,
            sock6,
            peers: Vec::new(),
            by_addr: HashMap::new(),
            free_ids: VecDeque::new(),
            last_peer_id: 0,
            connected: 0,
            requests: HashMap::new(),
            request_ids: HashMap::new(),
            next_request: 1,
            a2s_secret: Default::default(),
            started: Instant::now(),
            answered: 0,
            events,
            out: Vec::new(),
            waits: false,
            jammed: None,
            arrived: Default::default(),
            now: Instant::now(),
        };
        Ok((manager, receiver))
    }

    /// Looks after the sockets whenever the game does not, until the last handle is gone.
    fn stand_in(shared: &std::sync::Weak<Shared>) {
        crate::precise_timers();
        while let Some(shared) = shared.upgrade() {
            if shared.over.load(Ordering::Relaxed) {
                return;
            }
            let now = Instant::now();
            if shared.late(now) < LATE {
                drop(shared);
                std::thread::sleep(WATCH);
                continue;
            }
            let mut manager = shared.manager();
            manager.look(now, false);
            if manager.has_peers() || !manager.requests.is_empty() {
                drop(manager);
                drop(shared);
                std::thread::sleep(POLL);
            } else {
                let sockets = manager.sockets();
                drop(manager);
                crate::socket::wait(&sockets, QUIET);
            }
        }
    }

    fn sockets(&self) -> Vec<crate::socket::Watched> {
        std::iter::once(&self.sock4).chain(&self.sock6).map(Socket::watched).collect()
    }
    fn has_peers(&self) -> bool {
        !self.by_addr.is_empty()
    }
    fn peer(&self, id: PeerId) -> Option<&Peer> {
        self.peers.get(usize::try_from(id).ok()?)?.as_ref()
    }

    /// Reads what has arrived, does what is due, and at the end of a frame sends everything.
    fn look(&mut self, now: Instant, frame: bool) {
        self.receive(now);
        self.update(now, frame);
        self.transmit();
    }

    /// Reads and handles whatever has arrived.
    fn receive(&mut self, now: Instant) {
        self.now = now;
        self.answered = 0;
        let (mut bytes, mut senders) = std::mem::take(&mut self.arrived);
        for socket in std::iter::once(&mut self.sock4).chain(&mut self.sock6) {
            socket.receive(|data, from| {
                bytes.extend_from_slice(data);
                senders.push((from, data.len()));
            });
        }
        let mut start = 0;
        for (from, length) in senders.drain(..) {
            self.on_datagram(&bytes[start..start + length], from, now);
            start += length;
        }
        bytes.clear();
        self.arrived = (bytes, senders);
    }

    /// The peers that something is due for, or at the end of a frame all of them.
    fn update(&mut self, now: Instant, all: bool) {
        let timeout = self.cfg.disconnect_timeout_ms as f32;
        let ping = self.cfg.ping_interval_ms as f32;
        let mut remove = Vec::new();
        let (mut timed_out, mut misused) = (Vec::new(), Vec::new());
        for p in self.peers.iter_mut().flatten() {
            if !all && now < p.due {
                continue;
            }
            if p.state == ConnectionState::Disconnected && p.time_since_last_packet > timeout {
                remove.push(p.id);
                continue;
            }
            p.jammed = self.jammed;
            if let UpdateAction::Timeout = p.update(now, timeout, ping) {
                timed_out.push(p.id);
            } else if p.misuse.is_some() {
                misused.push(p.id);
            }
        }
        for id in timed_out {
            self.disconnect_peer(id, DisconnectReason::Timeout, true, &[], Vec::new());
        }
        for id in misused {
            self.end_misuse(id);
        }
        for id in remove {
            self.remove_peer(id);
        }
        self.collect_outboxes();
    }

    fn collect_outboxes(&mut self) {
        for p in self.peers.iter_mut().flatten() {
            for d in p.outbox.drain(..) {
                self.out.push((p.addr, d, self.now));
            }
            for d in p.inbox.drain(..) {
                let _ = self.events.send(NetEvent::Receive { peer: p.id, channel: d.channel, method: d.method, data: d.data });
            }
        }
    }

    fn drain_peer(&mut self, id: PeerId) {
        if let Some(Some(p)) = self.peers.get_mut(id as usize) {
            for d in p.outbox.drain(..) {
                self.out.push((p.addr, d, self.now));
            }
            for d in p.inbox.drain(..) {
                let _ = self.events.send(NetEvent::Receive { peer: p.id, channel: d.channel, method: d.method, data: d.data });
            }
        }
    }

    /// Sends everything queued. The network may be slower than the server: what the system has no room for waits for the next
    /// look at the sockets.
    fn transmit(&mut self) {
        let out = &mut self.out;
        for (socket, v6) in std::iter::once((&mut self.sock4, false)).chain(self.sock6.as_mut().map(|s| (s, true))) {
            if out.is_empty() {
                break;
            }
            let mine = |to: &SocketAddr| to.is_ipv6() == v6;
            let mut sent = socket.send(out.iter().filter(|(to, ..)| mine(to)).map(|(to, data, _)| (&data[..], *to)));
            if sent == out.len() {
                out.clear();
            } else {
                out.retain(|(to, ..)| {
                    let gone = sent > 0 && mine(to);
                    sent -= usize::from(gone);
                    !gone
                });
            }
        }
        // What has waited for too long is lost, and the reliable channels send theirs again.
        let old = out.partition_point(|(_, _, since)| self.now.saturating_duration_since(*since) >= MOST_WAIT);
        out.drain(..old);
        let waits = !out.is_empty();
        if std::mem::replace(&mut self.waits, waits) || waits {
            self.jammed = Some(self.now);
        }
    }

    #[inline]
    fn raw(&mut self, addr: SocketAddr, data: Vec<u8>) {
        self.out.push((addr, data, self.now));
    }
    /// An answer to somebody without a connection. Whoever sends rubbish by the thousand does not get as much back, for the
    /// address may be that of somebody else.
    fn answer(&mut self, addr: SocketAddr, data: Vec<u8>) {
        self.answered += 1;
        if self.answered <= MAX_ANSWERS {
            self.raw(addr, data);
        }
    }
    fn end_misuse(&mut self, id: PeerId) {
        let Some(Some(p)) = self.peers.get_mut(id as usize) else { return };
        if let Some(why) = p.misuse.take() {
            tracing::warn!("Disconnecting peer {id}: {why}.");
            self.disconnect_peer(id, DisconnectReason::DisconnectPeerCalled, false, &[], Vec::new());
        }
    }

    fn next_peer_id(&mut self) -> PeerId {
        if let Some(id) = self.free_ids.pop_front() {
            return id;
        }
        let id = self.last_peer_id;
        self.last_peer_id += 1;
        id
    }

    fn add_peer(&mut self, mut p: Peer) {
        p.begin(self.now);
        let id = p.id as usize;
        if id >= self.peers.len() {
            self.peers.resize_with((id + 1).next_power_of_two().max(32), || None);
        }
        self.by_addr.insert(p.addr, p.id);
        self.peers[id] = Some(p);
    }

    fn remove_peer(&mut self, id: PeerId) {
        if let Some(slot) = self.peers.get_mut(id as usize) {
            if let Some(p) = slot.take() {
                if self.by_addr.get(&p.addr) == Some(&id) {
                    self.by_addr.remove(&p.addr);
                }
                self.free_ids.push_back(id);
            }
        }
    }

    /// `LiteNetManager.DisconnectPeer`.
    fn disconnect_peer(&mut self, id: PeerId, reason: DisconnectReason, force: bool, data: &[u8], event_data: Vec<u8>) {
        let Some(Some(p)) = self.peers.get_mut(id as usize) else { return };
        match p.shutdown(data, force) {
            ShutdownResult::None => return,
            ShutdownResult::WasConnected => self.connected = self.connected.saturating_sub(1),
            ShutdownResult::Success => {}
        }
        self.drain_peer(id);
        let _ = self.events.send(NetEvent::Disconnected { peer: id, reason, data: event_data });
    }

    fn send_to(&mut self, peer: PeerId, channel: u8, method: DeliveryMethod, packet: Vec<u8>) {
        if let Some(Some(p)) = self.peers.get_mut(peer as usize) {
            if let Err(e) = p.send(packet, channel, method) {
                tracing::debug!("send to peer {peer} failed: {e}");
            }
        }
    }

    /// `OnConnectionSolved`.
    fn solve(&mut self, id: RequestId, how: Solve) -> Option<PeerId> {
        let addr = self.request_ids.remove(&id)?;
        let req = self.requests.remove(&addr)?;
        let pkt = req.packet;
        match how {
            Solve::RejectForce(data) => {
                if !data.is_empty() {
                    let mut d = pk::make_disconnect(pkt.connection_number, pkt.connection_time, &[]);
                    if d.len() + data.len() >= POSSIBLE_MTU[0] {
                        tracing::error!("[Peer] Disconnect additional data size more than MTU!");
                    } else {
                        d.extend_from_slice(&data);
                    }
                    self.raw(addr, d);
                }
                None
            }
            Solve::Reject(data) => {
                if let Some(&existing) = self.by_addr.get(&addr) {
                    return Some(existing);
                }
                if self.by_addr.len().saturating_sub(self.connected) >= MAX_REJECTED {
                    let mut once = pk::make_disconnect(pkt.connection_number, pkt.connection_time, &[]);
                    once.extend_from_slice(&data);
                    self.raw(addr, once);
                    return None;
                }
                let pid = self.next_peer_id();
                let p = Peer::rejected(pid, addr, &pkt, &data, &self.peer_cfg);
                self.add_peer(p);
                self.drain_peer(pid);
                Some(pid)
            }
            Solve::Accept => {
                if let Some(&existing) = self.by_addr.get(&addr) {
                    return Some(existing);
                }
                let pid = self.next_peer_id();
                let p = Peer::accepted(pid, addr, &pkt, &self.peer_cfg);
                self.add_peer(p);
                self.drain_peer(pid);
                self.connected += 1;
                let _ = self.events.send(NetEvent::Connected { peer: pid, addr });
                Some(pid)
            }
        }
    }

    /// `ProcessConnectRequest` (manager side).
    fn process_connect_request(&mut self, addr: SocketAddr, existing: Option<PeerId>, mut req: ConnectRequestPacket) {
        if let Some(pid) = existing {
            let (res, old_num) = {
                let p = self.peers[pid as usize].as_mut().unwrap();
                (p.process_connect_request(&req), p.connect_num)
            };
            match res {
                ConnectRequestResult::None => {
                    self.drain_peer(pid);
                    return;
                }
                ConnectRequestResult::Reconnection => {
                    self.disconnect_peer(pid, DisconnectReason::Reconnect, true, &[], Vec::new());
                    self.remove_peer(pid);
                }
                ConnectRequestResult::NewConnection => self.remove_peer(pid),
            }
            req.connection_number = (old_num + 1) % 4;
        }
        if let Some(pending) = self.requests.get_mut(&addr) {
            // ConnectionRequest.UpdateRequest
            let cur = &pending.packet;
            if req.connection_time >= cur.connection_time
                && (req.connection_time != cur.connection_time || req.connection_number != cur.connection_number)
            {
                pending.packet = req;
            }
            return;
        }
        if self.requests.len() >= MAX_PENDING_REQUESTS {
            return;
        }
        let id = self.next_request;
        self.next_request += 1;
        let data = req.data.clone();
        self.requests.insert(addr, PendingRequest { packet: req });
        self.request_ids.insert(id, addr);
        let _ = self.events.send(NetEvent::ConnectionRequest(ConnectionRequest { id, addr, data }));
    }

    /// `HandleMessageReceived`.
    fn on_datagram(&mut self, p: &[u8], from: SocketAddr, now: Instant) {
        self.now = now;
        if p.is_empty() {
            return;
        }
        if !pk::verify(p) {
            self.on_unverified(p, from);
            return;
        }
        let prop = PacketProperty::from_u8(pk::property(p)).unwrap();
        match prop {
            PacketProperty::ConnectRequest => {
                if ConnectRequestPacket::protocol_id(p) != PROTOCOL_ID {
                    self.answer(from, pk::new_packet(PacketProperty::InvalidProtocol, 0));
                    return;
                }
            }
            // Broadcast / unconnected / NAT are disabled on the SCP:SL server.
            PacketProperty::Broadcast | PacketProperty::UnconnectedMessage | PacketProperty::NatMessage => return,
            _ => {}
        }
        let existing = self.by_addr.get(&from).copied();
        match prop {
            PacketProperty::ConnectRequest => {
                if let Some(req) = ConnectRequestPacket::parse(p) {
                    self.process_connect_request(from, existing, req);
                }
            }
            PacketProperty::PeerNotFound => match existing {
                Some(pid) => {
                    let p_ref = self.peers[pid as usize].as_mut().unwrap();
                    if p_ref.state == ConnectionState::Connected && !p_ref.is_there() {
                        if p.len() == 1 {
                            p_ref.reset_mtu_external(&self.peer_cfg);
                            let pkt = pk::make_network_changed(p_ref.connect_time, p_ref.connect_num, p_ref.remote_id);
                            self.raw(from, pkt);
                        } else if p.len() == 2 && p[1] == 1 {
                            self.disconnect_peer(pid, DisconnectReason::PeerNotFound, true, &[], Vec::new());
                        }
                    }
                }
                None => {
                    if p.len() > 1 {
                        // AllowPeerAddressChange is false on the server.
                        let mut r = pk::new_packet(PacketProperty::PeerNotFound, 1);
                        r[1] = 1;
                        self.answer(from, r);
                    }
                }
            },
            PacketProperty::InvalidProtocol | PacketProperty::ConnectAccept => {}
            PacketProperty::Disconnect => {
                if let Some(pid) = existing {
                    let valid = self.peers[pid as usize].as_ref().unwrap().is_valid_disconnect(p);
                    if !valid {
                        return;
                    }
                    self.disconnect_peer(pid, DisconnectReason::RemoteConnectionClose, true, &[], p[9..].to_vec());
                }
                self.answer(from, pk::new_packet(PacketProperty::ShutdownOk, 0));
            }
            _ => match existing {
                Some(pid) => {
                    if let Some(Some(peer)) = self.peers.get_mut(pid as usize) {
                        peer.process_packet(p, now, &self.peer_cfg);
                    }
                    self.drain_peer(pid);
                    self.end_misuse(pid);
                }
                None => self.answer(from, pk::new_packet(PacketProperty::PeerNotFound, 0)),
            },
        }
    }

    /// Steam A2S_INFO with challenge (SCP:SL addition inside `HandleMessageReceived`).
    fn on_unverified(&mut self, p: &[u8], from: SocketAddr) {
        let Some(info) = self.cfg.a2s_info.clone() else { return };
        if !p.starts_with(&[0xFF, 0xFF, 0xFF, 0xFF, a2s::A2S_INFO_HEADER]) {
            return;
        }
        let now = self.started.elapsed().as_secs() / A2S_CHALLENGE_TTL;
        let given = a2s::extract_challenge(p);
        if given.is_some() && (given == Some(self.a2s_challenge(from, now)) || given == now.checked_sub(1).map(|before| self.a2s_challenge(from, before))) {
            self.answer(from, info());
        } else {
            self.answer(from, a2s::challenge_packet(self.a2s_challenge(from, now)));
        }
    }
    /// Like Random.Next(), never negative.
    fn a2s_challenge(&self, from: SocketAddr, time: u64) -> u32 {
        use std::hash::BuildHasher;
        self.a2s_secret.hash_one((from, time)) as u32 & 0x7FFF_FFFF
    }
}

enum Solve {
    Accept,
    Reject(Vec<u8>),
    RejectForce(Vec<u8>),
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, seq::SliceRandom, Rng, SeedableRng};

    /// A packet of some kind with plausible fields, damaged now and then.
    fn hostile_packet(rng: &mut StdRng, time: i64, sequence: u16) -> Vec<u8> {
        let mut p = match rng.gen_range(0..12) {
            0 => {
                let mut p = pk::new_packet(PacketProperty::ConnectRequest, 16 + rng.gen_range(0..20));
                p[1..5].copy_from_slice(&PROTOCOL_ID.to_le_bytes());
                p[5..13].copy_from_slice(&(time + rng.gen_range(-1..2)).to_le_bytes());
                p[17] = *[16, 28, 0, 255].choose(rng).unwrap();
                p
            }
            1 => pk::make_disconnect(rng.gen_range(0..4), time, &[7; 3]),
            2 => {
                let size = *[576, 1024, 1200, 1432, 1460, 1500].choose(rng).unwrap();
                let mut p = vec![0; size];
                p[0] = *[PacketProperty::MtuCheck as u8, PacketProperty::MtuOk as u8].choose(rng).unwrap();
                p[1..5].copy_from_slice(&(size as i32).to_le_bytes());
                p[size - 4..].copy_from_slice(&(size as i32).to_le_bytes());
                p
            }
            3 | 4 => {
                // Several packets in one, by the lengths they claim.
                let kind = *[PacketProperty::Merged, PacketProperty::ReliableMerged].choose(rng).unwrap();
                let mut p = pk::new_packet(kind, 0);
                for _ in 0..rng.gen_range(0..4) {
                    let inner = hostile_packet(rng, time, sequence);
                    let claimed = if rng.gen_bool(0.9) { inner.len() as u16 } else { rng.gen() };
                    p.extend(claimed.to_le_bytes());
                    p.extend(inner);
                }
                p
            }
            _ => {
                let mut p: Vec<u8> = (0..rng.gen_range(1..80)).map(|_| rng.gen()).collect();
                p[0] = rng.gen_range(0..20) | if rng.gen_bool(0.2) { 0x80 } else { 0 };
                if p.len() >= 10 {
                    pk::set_fragment_header(&mut p, rng.gen_range(0..3), rng.gen_range(0..4), rng.gen_range(0..4));
                }
                p
            }
        };
        if p.len() >= 4 && p[0] & 0x1f < 4 {
            pk::set_sequence(&mut p, sequence.wrapping_add_signed(rng.gen_range(-70..200)));
            pk::set_channel_id(&mut p, rng.gen_range(0..30));
        }
        if rng.gen_bool(0.1) {
            p.truncate(rng.gen_range(0..=p.len()));
        }
        if rng.gen_bool(0.1) && !p.is_empty() {
            let at = rng.gen_range(0..p.len());
            p[at] = rng.gen();
        }
        p
    }

    /// A panic here ends the process in a release build, before anyone has authenticated.
    #[tokio::test]
    async fn no_datagram_ends_the_process() {
        let config = NetConfig { bind_v4: Ipv4Addr::LOCALHOST, bind_v6: None, port: 0, a2s_info: Some(Arc::new(Vec::new)), ..Default::default() };
        let (mut manager, mut events) = NetManager::bind(config).unwrap();
        let mut rng = StdRng::seed_from_u64(1);
        let (mut connected, mut received) = (0, 0);
        let mut now = Instant::now();
        for step in 0..200_000_u32 {
            let from = SocketAddr::from(([192, 0, 2, rng.gen_range(1..9)], 1000));
            let packet = hostile_packet(&mut rng, 1 + i64::from(step / 5000), (step / 40) as u16);
            manager.on_datagram(&packet, from, now);
            if step % 20 == 0 {
                now += Duration::from_millis(15);
                manager.update(now, step % 40 == 0);
            }
            while let Ok(event) = events.try_recv() {
                match event {
                    NetEvent::ConnectionRequest(request) => {
                        let how = if rng.gen_bool(0.9) { Solve::Accept } else { Solve::Reject(vec![1; 9]) };
                        manager.solve(request.id, how);
                    }
                    NetEvent::Connected { peer, .. } => {
                        connected += 1;
                        for method in [DeliveryMethod::ReliableOrdered, DeliveryMethod::Sequenced, DeliveryMethod::ReliableSequenced] {
                            manager.send_to(peer, rng.gen_range(0..6), method, vec![3; 904]);
                        }
                    }
                    NetEvent::Receive { .. } => received += 1,
                    NetEvent::Disconnected { .. } => {}
                }
            }
            manager.out.clear();
        }
        assert!(connected > 50 && received > 1000, "{connected} {received}");
    }

    /// A manager and a client it has accepted, which sends from `CLIENT`.
    fn connected() -> (NetManager, mpsc::UnboundedReceiver<NetEvent>, PeerId, Instant) {
        let info = || vec![7; 100];
        let config = NetConfig { bind_v4: Ipv4Addr::LOCALHOST, bind_v6: None, port: 0, a2s_info: Some(Arc::new(info)), ..Default::default() };
        let (mut manager, mut events) = NetManager::bind(config).unwrap();
        let now = Instant::now();
        manager.on_datagram(&request(5), CLIENT, now);
        let Ok(NetEvent::ConnectionRequest(request)) = events.try_recv() else { panic!() };
        let peer = manager.solve(request.id, Solve::Accept).unwrap();
        assert!(matches!(events.try_recv(), Ok(NetEvent::Connected { .. })));
        manager.out.clear();
        (manager, events, peer, now)
    }
    const CLIENT: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 1000);
    fn request(time: i64) -> Vec<u8> {
        let mut p = pk::new_packet(PacketProperty::ConnectRequest, 16);
        p[1..5].copy_from_slice(&PROTOCOL_ID.to_le_bytes());
        p[5..13].copy_from_slice(&time.to_le_bytes());
        p[17] = 16;
        p
    }

    #[test]
    fn forged_packets_end_no_connection() {
        let (mut manager, mut events, peer, start) = connected();
        let gone = [PacketProperty::PeerNotFound as u8, 1];
        let mut ping = pk::new_packet(PacketProperty::Ping, 0);
        for i in 1..5 {
            let now = start + Duration::from_millis(500 * u64::from(i));
            pk::set_sequence(&mut ping, i);
            manager.on_datagram(&ping, CLIENT, now);
            manager.on_datagram(&gone, CLIENT, now);
            manager.on_datagram(&request(99), CLIENT, now);
            manager.update(now, true);
            assert!(events.try_recv().is_err() && manager.connected == 1);
        }
        // The client is silent since a while: now it may have started anew.
        let now = start + Duration::from_millis(3500);
        manager.update(now, true);
        manager.on_datagram(&request(99), CLIENT, now);
        assert!(matches!(events.try_recv(), Ok(NetEvent::Disconnected { peer: p, reason: DisconnectReason::Reconnect, .. }) if p == peer));
        assert!(matches!(events.try_recv(), Ok(NetEvent::ConnectionRequest(_))));
    }

    #[test]
    fn answers_are_no_larger_than_questions() {
        let (mut manager, _events, _, now) = connected();
        let mut many = vec![PacketProperty::Merged as u8];
        for i in 1..200_u16 {
            many.extend([3, 0, PacketProperty::Ping as u8, i as u8, 0]);
        }
        manager.on_datagram(&many, CLIENT, now);
        manager.update(now, true);
        let pongs: Vec<_> = manager.out.iter().filter(|(to, p, _)| *to == CLIENT && pk::property(p) == PacketProperty::Pong as u8).collect();
        assert_eq!((pongs.len(), pk::sequence(&pongs[0].1)), (1, 199));
        manager.out.clear();
        for i in 0..5000_u32 {
            manager.on_datagram(&[PacketProperty::Ack as u8, 0, 0, 0], SocketAddr::from((Ipv4Addr::from(0xC633_6400 + i % 256), i as u16)), now);
        }
        assert_eq!(manager.out.len(), MAX_ANSWERS);
        manager.receive(now);
        manager.out.clear();
        // An A2S query gets a small challenge, and the information only with that.
        let stranger = SocketAddr::from(([198, 51, 100, 7], 27015));
        let mut query = vec![0xFF, 0xFF, 0xFF, 0xFF, a2s::A2S_INFO_HEADER];
        query.extend(b"Source Engine Query\0");
        manager.on_datagram(&query, stranger, now);
        let challenge = manager.out.pop().unwrap().1;
        assert!(challenge.len() < query.len());
        let asked = query.len();
        query.extend(&challenge[5..9]);
        manager.on_datagram(&query, stranger, now);
        assert_eq!(manager.out.pop().unwrap().1, [7; 100]);
        manager.on_datagram(&query, SocketAddr::from(([198, 51, 100, 8], 27015)), now);
        query[asked] ^= 1;
        manager.on_datagram(&query, stranger, now);
        assert!(manager.out.iter().all(|(_, p, _)| p.len() == challenge.len()) && manager.out.len() == 2);
    }

    #[test]
    fn large_messages_that_never_end_are_not_kept() {
        let (mut manager, mut events, peer, now) = connected();
        let mut sent = 0_usize;
        for i in 0..60_000_u16 {
            let mut p = pk::new_packet(PacketProperty::Channeled, 6 + 1000);
            pk::set_sequence(&mut p, i % 32768);
            pk::set_channel_id(&mut p, 2);
            pk::set_fragment_header(&mut p, 1, i, u16::MAX);
            pk::mark_fragmented(&mut p);
            manager.on_datagram(&p, CLIENT, now);
            sent += p.len();
            if let Ok(event) = events.try_recv() {
                assert!(matches!(event, NetEvent::Disconnected { peer: p, .. } if p == peer));
                break;
            }
        }
        assert!((3_000_000..5_000_000).contains(&sent), "{sent}");
        // What still comes from it is not even looked at.
        let mut p = pk::new_packet(PacketProperty::Unreliable, 5);
        p[1] = 9;
        manager.on_datagram(&p, CLIENT, now);
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn only_so_many_rejected_peers_stay() {
        let (mut manager, mut events, _, now) = connected();
        for i in 0..2000_u16 {
            manager.on_datagram(&request(5), SocketAddr::from(([198, 51, 100, (i % 250) as u8], 1000 + i)), now);
            let Ok(NetEvent::ConnectionRequest(request)) = events.try_recv() else { panic!() };
            manager.out.clear();
            manager.solve(request.id, Solve::Reject(vec![3; 20]));
            assert!(pk::property(&manager.out[0].1) == PacketProperty::Disconnect as u8 && manager.out[0].1.ends_with(&[3; 20]));
        }
        assert_eq!(manager.by_addr.len(), 1 + MAX_REJECTED);
    }
}
