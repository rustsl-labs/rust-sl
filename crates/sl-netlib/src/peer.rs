//! Per-connection state machine. Ports the server-relevant parts of `LiteNetPeer.cs` + `NetPeer.cs`:
//! ping/pong & RTT, MTU discovery, packet merging, fragmentation/reassembly, channel dispatch,
//! graceful shutdown. Owned exclusively by the manager (no interior locking).

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use crate::channel::{Channel, ChannelIo, Received};
use crate::consts::{MAX_FRAGMENTS_IN_WINDOW, POSSIBLE_MTU};
use crate::packet::{self as pk, DeliveryMethod, PacketProperty};
use crate::{relative_sequence, time};

/// Mirror connection id is `peer.Id + 1`; this is the raw LiteNetLib peer id.
pub type PeerId = i32;

const MTU_CHECK_DELAY: f32 = 1000.0;
const MAX_MTU_CHECK_ATTEMPTS: u32 = 4;
const SHUTDOWN_DELAY: f32 = 300.0;
const RESEND_FIXED_DELAY: f32 = 25.0;
const RESEND_RTT_MULTIPLIER: f32 = 2.1;
/// How long an acknowledgement waits for a frame to go along with. The other side sends again after `RESEND_FIXED_DELAY`
/// at the earliest.
const ACK_DELAY: Duration = Duration::from_millis(17);
/// How much of messages that are not complete yet a peer may leave here. The largest a client has to send is far smaller.
const MOST_INCOMPLETE: usize = 4 * 1024 * 1024;
/// What a part of one takes besides its bytes.
const PART: usize = 64;
/// A peer that was heard of within this many milliseconds is there, whatever a packet that anybody can forge says.
const THERE: f32 = 1000.;
/// The timers of a peer without anything to do run at least this often.
const REST: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    Connected,
    ShutdownRequested,
    Disconnected,
}

/// Result of `Shutdown` (`ShutdownResult.cs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShutdownResult {
    None,
    Success,
    WasConnected,
}

/// Result of a duplicate/new connect request against an existing peer (`ConnectRequestResult.cs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectRequestResult {
    None,
    Reconnection,
    NewConnection,
}

#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error("peer not connected")]
    NotConnected,
    #[error("invalid channel number")]
    InvalidChannel,
    #[error("packet of {0} bytes exceeds max single packet size {1} for this delivery method")]
    TooBig(usize, usize),
    #[error("data split into {0} fragments, exceeds maximum")]
    TooManyFragments(usize),
}

/// Sparse reassembly buffer: memory scales with fragments actually received, not the claimed
/// total (the C# eagerly allocates `FragmentsTotal` slots, an amplification vector).
struct IncomingFragments {
    parts: HashMap<u16, Vec<u8>>,
    total: u16,
    total_size: usize,
    channel_id: u8,
}

/// Payload delivered to the application.
pub struct Delivery {
    pub channel: u8,
    pub method: DeliveryMethod,
    pub data: Vec<u8>,
}

/// What the manager must do after `update`.
pub enum UpdateAction {
    None,
    Timeout,
}

pub struct Peer {
    pub id: PeerId,
    pub addr: SocketAddr,
    pub connect_time: i64,
    pub connect_num: u8,
    pub remote_id: i32,
    pub state: ConnectionState,
    channels_count: u8,

    mtu: usize,
    mtu_idx: usize,
    finish_mtu: bool,
    mtu_check_timer: f32,
    mtu_check_attempts: u32,

    rtt: i32,
    avg_rtt: i32,
    rtt_count: i32,
    resend_delay: f32,
    ping_send_timer: f32,
    rtt_reset_timer: f32,
    ping_seq: u16,
    pong_seq: u16,
    ping_started: Option<Instant>,
    remote_time_delta: i64,
    pub time_since_last_packet: f32,
    /// When it was last updated, and when it has to be again even if no frame ends until then.
    updated: Instant,
    pub due: Instant,
    /// When packets last had to wait on this machine, `ChannelIo::jammed`.
    pub jammed: Option<Instant>,

    channels: Vec<Option<Channel>>,
    channel_queue: VecDeque<u8>,
    in_queue: Vec<bool>,
    unreliable: Vec<Vec<u8>>,

    merge: Vec<u8>,
    merge_count: usize,

    holded: HashMap<u16, IncomingFragments>,
    /// The bytes that `holded` takes.
    incomplete: usize,
    fragment_id: u16,
    max_fragments: u16,

    shutdown_packet: Option<Vec<u8>>,
    shutdown_timer: f32,
    accept_packet: Vec<u8>,

    /// Why this peer has to go, if it does what no client would.
    pub misuse: Option<&'static str>,
    /// The answer to the last ping. One is enough for however many came at once.
    pong: Option<Vec<u8>>,
    /// Raw datagrams to send to `addr`, drained by the manager.
    pub outbox: Vec<Vec<u8>>,
    /// Payloads for the application, drained by the manager.
    pub inbox: Vec<Delivery>,
}

pub struct PeerConfig {
    pub channels_count: u8,
    pub mtu_discovery: bool,
    pub mtu_override: usize,
    pub max_fragments: u16,
}

impl Peer {
    fn base(id: PeerId, addr: SocketAddr, cfg: &PeerConfig) -> Self {
        let n = cfg.channels_count as usize * 4;
        let mut merge = Vec::with_capacity(POSSIBLE_MTU[5] + 1);
        merge.push(PacketProperty::Merged as u8);
        let mut p = Self {
            id,
            addr,
            connect_time: 0,
            connect_num: 0,
            remote_id: 0,
            state: ConnectionState::Connected,
            channels_count: cfg.channels_count,
            mtu: POSSIBLE_MTU[0],
            mtu_idx: 0,
            finish_mtu: true,
            mtu_check_timer: 0.0,
            mtu_check_attempts: 0,
            rtt: 0,
            avg_rtt: 0,
            rtt_count: 0,
            resend_delay: 27.0,
            ping_send_timer: 0.0,
            rtt_reset_timer: 0.0,
            ping_seq: 1,
            pong_seq: 0,
            ping_started: None,
            remote_time_delta: 0,
            time_since_last_packet: 0.0,
            updated: Instant::now(),
            due: Instant::now(),
            jammed: None,
            channels: (0..n).map(|_| None).collect(),
            channel_queue: VecDeque::new(),
            in_queue: vec![false; n],
            unreliable: Vec::with_capacity(8),
            merge,
            merge_count: 0,
            holded: HashMap::new(),
            incomplete: 0,
            fragment_id: 0,
            max_fragments: cfg.max_fragments,
            shutdown_packet: None,
            shutdown_timer: 0.0,
            accept_packet: Vec::new(),
            misuse: None,
            pong: None,
            outbox: Vec::new(),
            inbox: Vec::new(),
        };
        p.reset_mtu(cfg);
        p
    }

    /// Incoming accepted connection: sends ConnectAccept immediately.
    pub fn accepted(id: PeerId, addr: SocketAddr, req: &pk::ConnectRequestPacket, cfg: &PeerConfig) -> Self {
        let mut p = Self::base(id, addr, cfg);
        p.connect_time = req.connection_time;
        p.set_connect_num(req.connection_number);
        p.remote_id = req.peer_id;
        p.accept_packet = pk::make_connect_accept(p.connect_time, p.connect_num, id);
        p.outbox.push(p.accept_packet.clone());
        p
    }

    /// Rejected connection: a peer that only exists to resend the Disconnect until ShutdownOk.
    pub fn rejected(id: PeerId, addr: SocketAddr, req: &pk::ConnectRequestPacket, data: &[u8], cfg: &PeerConfig) -> Self {
        let mut p = Self::base(id, addr, cfg);
        p.connect_time = req.connection_time;
        p.connect_num = req.connection_number;
        p.shutdown(data, false);
        p
    }

    /// Starts the timers.
    pub fn begin(&mut self, now: Instant) {
        (self.updated, self.due) = (now, now);
    }

    fn set_connect_num(&mut self, n: u8) {
        self.connect_num = n;
        pk::set_connection_number(&mut self.merge, n);
    }

    fn reset_mtu(&mut self, cfg: &PeerConfig) {
        self.finish_mtu = !cfg.mtu_discovery;
        if cfg.mtu_override > 0 {
            self.mtu = cfg.mtu_override;
            self.finish_mtu = true;
        } else {
            self.mtu_idx = 0;
            self.mtu = POSSIBLE_MTU[0];
        }
    }

    pub fn reset_mtu_external(&mut self, cfg: &PeerConfig) {
        self.reset_mtu(cfg);
    }

    #[inline]
    pub fn mtu(&self) -> usize {
        self.mtu
    }
    #[inline]
    pub fn ping(&self) -> i32 {
        self.avg_rtt / 2
    }
    #[inline]
    pub fn round_trip_time(&self) -> i32 {
        self.avg_rtt
    }
    #[inline]
    pub fn remote_time_delta(&self) -> i64 {
        self.remote_time_delta
    }

    /// `GetMaxSinglePacketSize`.
    pub fn max_single_packet_size(&self, m: DeliveryMethod) -> usize {
        let hs = if m == DeliveryMethod::Unreliable { 1 } else { 4 };
        self.mtu - hs
    }

    fn queue_channel(&mut self, idx: u8) {
        let i = idx as usize;
        if !self.in_queue[i] {
            self.in_queue[i] = true;
            self.channel_queue.push_back(idx);
        }
    }

    fn channel(&mut self, idx: u8) -> &mut Channel {
        self.channels[idx as usize].get_or_insert_with(|| Channel::new(idx))
    }

    /// The bytes that `send` needs in front of the data.
    pub fn header_size(method: DeliveryMethod) -> usize {
        let property = if method == DeliveryMethod::Unreliable { PacketProperty::Unreliable } else { PacketProperty::Channeled };
        property.header_size()
    }

    /// `SendInternal` of a packet whose header is still empty.
    pub fn send(&mut self, mut packet: Vec<u8>, channel_number: u8, method: DeliveryMethod) -> Result<(), SendError> {
        if self.state != ConnectionState::Connected {
            return Err(SendError::NotConnected);
        }
        if channel_number >= self.channels_count {
            return Err(SendError::InvalidChannel);
        }
        let (prop, chan) = if method == DeliveryMethod::Unreliable {
            (PacketProperty::Unreliable, None)
        } else {
            (PacketProperty::Channeled, Some(channel_number * 4 + method as u8))
        };
        let hs = prop.header_size();
        let mtu = self.mtu;
        if packet.len() > mtu {
            let data = &packet[hs..];
            if method != DeliveryMethod::ReliableOrdered && method != DeliveryMethod::ReliableUnordered {
                return Err(SendError::TooBig(data.len(), mtu - hs));
            }
            let per = mtu - hs - 6;
            let total = data.len().div_ceil(per);
            if total > self.max_fragments as usize {
                return Err(SendError::TooManyFragments(total));
            }
            self.fragment_id = self.fragment_id.wrapping_add(1);
            let fid = self.fragment_id;
            let ci = chan.expect("fragmented send is always channeled");
            for (part, chunk) in data.chunks(per).enumerate() {
                let mut p = Vec::with_capacity(hs + 6 + chunk.len());
                p.extend_from_slice(&[prop as u8, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
                pk::set_fragment_header(&mut p, fid, part as u16, total as u16);
                pk::mark_fragmented(&mut p);
                p.extend_from_slice(chunk);
                self.channel(ci).enqueue(p);
            }
            self.queue_channel(ci);
            return Ok(());
        }
        packet[0] = prop as u8;
        match chan {
            None => self.unreliable.push(packet),
            Some(ci) => {
                self.channel(ci).enqueue(packet);
                self.queue_channel(ci);
            }
        }
        Ok(())
    }

    /// `Shutdown`. Builds and sends the Disconnect packet unless `force`.
    pub fn shutdown(&mut self, data: &[u8], force: bool) -> ShutdownResult {
        if matches!(self.state, ConnectionState::Disconnected | ConnectionState::ShutdownRequested) {
            return ShutdownResult::None;
        }
        let result = if self.state != ConnectionState::Connected {
            ShutdownResult::Success
        } else {
            ShutdownResult::WasConnected
        };
        if force {
            self.state = ConnectionState::Disconnected;
            return result;
        }
        self.time_since_last_packet = 0.0;
        let payload = if 9 + data.len() >= self.mtu {
            tracing::error!("[Peer] Disconnect additional data size more than MTU - 8!");
            &[][..]
        } else {
            data
        };
        let p = pk::make_disconnect(self.connect_num, self.connect_time, payload);
        self.state = ConnectionState::ShutdownRequested;
        self.outbox.push(p.clone());
        self.shutdown_packet = Some(p);
        result
    }

    /// `ProcessDisconnect`: true when the packet is a valid disconnect for this connection.
    pub fn is_valid_disconnect(&self, p: &[u8]) -> bool {
        self.state == ConnectionState::Connected
            && p.len() >= 9
            && pk::read_i64(p, 1) == self.connect_time
            && pk::connection_number(p) == self.connect_num
    }

    /// Whether something came from it just now.
    pub fn is_there(&self) -> bool {
        self.time_since_last_packet < THERE
    }

    /// `ProcessConnectRequest` (server-side states only).
    pub fn process_connect_request(&mut self, req: &pk::ConnectRequestPacket) -> ConnectRequestResult {
        match self.state {
            ConnectionState::Connected => {
                if req.connection_time == self.connect_time {
                    self.outbox.push(self.accept_packet.clone());
                } else if req.connection_time > self.connect_time && !self.is_there() {
                    // One that is really new asks again.
                    return ConnectRequestResult::Reconnection;
                }
            }
            ConnectionState::ShutdownRequested | ConnectionState::Disconnected => {
                if req.connection_time >= self.connect_time {
                    return ConnectRequestResult::NewConnection;
                }
            }
        }
        ConnectRequestResult::None
    }

    fn update_rtt(&mut self, rtt: i32) {
        self.rtt += rtt;
        self.rtt_count += 1;
        self.avg_rtt = self.rtt / self.rtt_count;
        self.resend_delay = RESEND_FIXED_DELAY + self.avg_rtt as f32 * RESEND_RTT_MULTIPLIER;
    }

    /// `AddReliablePacket`: reassembles fragments, then delivers.
    fn add_reliable(&mut self, method: DeliveryMethod, p: &[u8]) {
        if !pk::is_fragmented(p) {
            self.inbox.push(Delivery { channel: pk::channel_id(p) / 4, method, data: p[4..].to_vec() });
            return;
        }
        let total = pk::fragments_total(p);
        if total == 0 || total > self.max_fragments {
            return;
        }
        let fid = pk::fragment_id(p);
        let ch = pk::channel_id(p);
        let limit = MAX_FRAGMENTS_IN_WINDOW * self.channels_count as usize * 2;
        if !self.holded.contains_key(&fid) {
            if self.holded.len() >= limit {
                return;
            }
            self.holded
                .insert(fid, IncomingFragments { parts: HashMap::new(), total, total_size: 0, channel_id: ch });
        }
        let Some(inc) = self.holded.get_mut(&fid) else { return };
        let part = pk::fragment_part(p);
        if part >= inc.total || total != inc.total || inc.parts.contains_key(&part) || ch != inc.channel_id {
            tracing::debug!("Invalid fragment packet");
            return;
        }
        inc.total_size += p.len() - 10;
        inc.parts.insert(part, p.to_vec());
        self.incomplete += p.len() + PART;
        if inc.parts.len() != inc.total as usize {
            if self.incomplete > MOST_INCOMPLETE {
                self.holded.clear();
                self.incomplete = 0;
                self.misuse = Some("it sends large messages and never ends them");
            }
            return;
        }
        let Some(mut inc) = self.holded.remove(&fid) else { return };
        self.incomplete -= inc.total_size + (10 + PART) * inc.parts.len();
        let mut data = Vec::with_capacity(inc.total_size);
        for i in 0..inc.total {
            if let Some(f) = inc.parts.remove(&i) {
                data.extend_from_slice(&f[10..]);
            }
        }
        self.inbox.push(Delivery { channel: ch / 4, method, data });
    }

    fn io_call<R>(&mut self, now: Instant, f: impl FnOnce(&mut Self, &mut ChannelIo) -> R) -> R {
        let mut send = Vec::new();
        let mut recv = Vec::new();
        let r = {
            let mut io = ChannelIo {
                now,
                mtu: self.mtu,
                resend_delay: Duration::from_secs_f32(self.resend_delay / 1000.0),
                jammed: self.jammed,
                due: self.due,
                stuck: false,
                send: &mut send,
                recv: &mut recv,
            };
            let r = f(self, &mut io);
            self.due = io.due;
            if io.stuck {
                self.misuse = Some("it does not confirm what it gets");
            }
            r
        };
        for p in send {
            self.send_user_data(p);
        }
        for r in recv {
            match r {
                Received::Reliable(m, p) => self.add_reliable(m, &p),
                Received::Sequenced(ch, m, d) => self.inbox.push(Delivery { channel: ch, method: m, data: d }),
            }
        }
        r
    }

    /// `NetPeer.ProcessChanneled`.
    fn process_channeled(&mut self, p: &[u8], now: Instant) {
        let idx = pk::channel_id(p);
        if idx as usize >= self.channels.len() {
            return;
        }
        if self.channels[idx as usize].is_none() && pk::property(p) == PacketProperty::Ack as u8 {
            return;
        }
        let requeue = self.io_call(now, |s, io| s.channel(idx).process_packet(p, io));
        if requeue {
            // There is something to acknowledge.
            self.due = self.due.min(now + ACK_DELAY);
            self.queue_channel(idx);
        }
    }

    fn process_mtu(&mut self, p: &[u8], cfg: &PeerConfig) {
        if p.len() < POSSIBLE_MTU[0] {
            return;
        }
        let rmtu = pk::read_i32(p, 1);
        let emtu = pk::read_i32(p, p.len() - 4);
        if rmtu as usize != p.len() || rmtu != emtu || rmtu as usize > POSSIBLE_MTU[5] {
            tracing::debug!("[MTU] Broken packet. RMTU {rmtu}, EMTU {emtu}, PSIZE {}", p.len());
            return;
        }
        if pk::property(p) == PacketProperty::MtuCheck as u8 {
            self.mtu_check_attempts = 0;
            let mut answer = p.to_vec();
            pk::set_property(&mut answer, PacketProperty::MtuOk);
            self.outbox.push(answer);
        } else if rmtu as usize > self.mtu
            && !self.finish_mtu
            && self.mtu_idx + 1 < POSSIBLE_MTU.len()
            && rmtu as usize == POSSIBLE_MTU[self.mtu_idx + 1]
        {
            self.mtu_idx += 1;
            self.mtu = POSSIBLE_MTU[self.mtu_idx];
            if self.mtu_idx == POSSIBLE_MTU.len() - 1 {
                self.finish_mtu = true;
            }
        }
        let _ = cfg;
    }

    fn update_mtu(&mut self, dt: f32) {
        if self.finish_mtu {
            return;
        }
        self.mtu_check_timer += dt;
        if self.mtu_check_timer < MTU_CHECK_DELAY {
            return;
        }
        self.mtu_check_timer = 0.0;
        self.mtu_check_attempts += 1;
        if self.mtu_check_attempts >= MAX_MTU_CHECK_ATTEMPTS {
            self.finish_mtu = true;
            return;
        }
        if self.mtu_idx < POSSIBLE_MTU.len() - 1 {
            let n = POSSIBLE_MTU[self.mtu_idx + 1];
            let mut p = vec![0u8; n];
            p[0] = PacketProperty::MtuCheck as u8;
            p[1..5].copy_from_slice(&(n as i32).to_le_bytes());
            p[n - 4..].copy_from_slice(&(n as i32).to_le_bytes());
            pk::set_connection_number(&mut p, self.connect_num);
            self.outbox.push(p);
        }
    }

    /// `LiteNetPeer.ProcessPacket` (for packets of a known peer that aren't handled by the manager).
    pub fn process_packet(&mut self, p: &[u8], now: Instant, cfg: &PeerConfig) {
        self.process_packet_inner(p, now, cfg, false);
        self.outbox.extend(self.pong.take());
    }

    fn process_packet_inner(&mut self, p: &[u8], now: Instant, cfg: &PeerConfig, in_merged: bool) {
        if self.state == ConnectionState::Disconnected {
            return;
        }
        if pk::property(p) == PacketProperty::ShutdownOk as u8 {
            if self.state == ConnectionState::ShutdownRequested {
                self.state = ConnectionState::Disconnected;
            }
            return;
        }
        // Nobody listens to one that has to leave.
        if self.state != ConnectionState::Connected {
            return;
        }
        if pk::connection_number(p) != self.connect_num {
            return;
        }
        self.time_since_last_packet = 0.0;
        let Some(prop) = PacketProperty::from_u8(pk::property(p)) else { return };
        match prop {
            // LiteNetLib never nests Merged; refusing it bounds recursion to one level.
            PacketProperty::Merged if in_merged => {}
            PacketProperty::Merged => {
                let mut pos = 1;
                while pos < p.len() {
                    if pos + 2 > p.len() {
                        break;
                    }
                    let n = u16::from_le_bytes([p[pos], p[pos + 1]]) as usize;
                    if n == 0 {
                        break;
                    }
                    pos += 2;
                    if p.len() - pos < n {
                        break;
                    }
                    let sub = &p[pos..pos + n];
                    if !pk::verify(sub) {
                        break;
                    }
                    pos += n;
                    self.process_packet_inner(sub, now, cfg, true);
                }
            }
            PacketProperty::Ping => {
                if relative_sequence(pk::sequence(p) as i32, self.pong_seq as i32) > 0 {
                    self.pong_seq = pk::sequence(p);
                    let mut pong = pk::new_packet(PacketProperty::Pong, 0);
                    pk::set_connection_number(&mut pong, self.connect_num);
                    pk::set_sequence(&mut pong, self.pong_seq);
                    pong[3..11].copy_from_slice(&time::utc_ticks().to_le_bytes());
                    self.pong = Some(pong);
                }
            }
            PacketProperty::Pong => {
                if pk::sequence(p) == self.ping_seq {
                    if let Some(t) = self.ping_started.take() {
                        let ms = now.duration_since(t).as_millis() as i32;
                        self.remote_time_delta = pk::read_i64(p, 3)
                            .wrapping_add((ms as i64).wrapping_mul(5_000))
                            .wrapping_sub(time::utc_ticks());
                        self.update_rtt(ms);
                    }
                }
            }
            PacketProperty::Channeled | PacketProperty::Ack | PacketProperty::ReliableMerged => {
                self.process_channeled(p, now)
            }
            PacketProperty::Unreliable => {
                self.inbox.push(Delivery { channel: 0, method: DeliveryMethod::Unreliable, data: p[1..].to_vec() })
            }
            PacketProperty::MtuCheck | PacketProperty::MtuOk => self.process_mtu(p, cfg),
            other => tracing::debug!("Error! Unexpected packet type: {other:?}"),
        }
    }

    /// `SendUserData`: coalesces small packets into a `Merged` datagram.
    fn send_user_data(&mut self, mut p: Vec<u8>) {
        pk::set_connection_number(&mut p, self.connect_num);
        let need = 1 + p.len() + 2;
        if need + 20 >= self.mtu {
            self.outbox.push(p);
            return;
        }
        // merge buffer holds 1 header byte + entries; `merge_pos` = len - 1
        if self.merge.len() - 1 + need > self.mtu {
            self.send_merged();
        }
        self.merge.extend_from_slice(&(p.len() as u16).to_le_bytes());
        self.merge.extend_from_slice(&p);
        self.merge_count += 1;
    }

    fn send_merged(&mut self) {
        if self.merge_count == 0 {
            return;
        }
        if self.merge_count > 1 {
            self.outbox.push(self.merge.clone());
        } else {
            self.outbox.push(self.merge[3..].to_vec());
        }
        self.merge.truncate(1);
        self.merge_count = 0;
    }

    /// `LiteNetPeer.Update` (intervals in milliseconds).
    pub fn update(&mut self, now: Instant, disconnect_timeout: f32, ping_interval: f32) -> UpdateAction {
        let dt = now.duration_since(std::mem::replace(&mut self.updated, now)).as_secs_f32() * 1000.;
        self.due = now + REST;
        self.time_since_last_packet += dt;
        match self.state {
            ConnectionState::Connected => {
                if self.time_since_last_packet > disconnect_timeout {
                    return UpdateAction::Timeout;
                }
            }
            ConnectionState::ShutdownRequested => {
                if self.time_since_last_packet > disconnect_timeout {
                    self.state = ConnectionState::Disconnected;
                    return UpdateAction::None;
                }
                self.shutdown_timer += dt;
                if self.shutdown_timer >= SHUTDOWN_DELAY {
                    self.shutdown_timer = 0.0;
                    if let Some(p) = &self.shutdown_packet {
                        self.outbox.push(p.clone());
                    }
                }
                return UpdateAction::None;
            }
            ConnectionState::Disconnected => return UpdateAction::None,
        }

        self.ping_send_timer += dt;
        if self.ping_send_timer >= ping_interval {
            self.ping_send_timer = 0.0;
            self.ping_seq = self.ping_seq.wrapping_add(1);
            if let Some(t) = self.ping_started {
                self.update_rtt(now.duration_since(t).as_millis() as i32);
            }
            self.ping_started = Some(now);
            let mut ping = pk::new_packet(PacketProperty::Ping, 0);
            pk::set_connection_number(&mut ping, self.connect_num);
            pk::set_sequence(&mut ping, self.ping_seq);
            self.outbox.push(ping);
        }
        self.rtt_reset_timer += dt;
        if self.rtt_reset_timer >= ping_interval * 3.0 {
            self.rtt_reset_timer = 0.0;
            self.rtt = self.avg_rtt;
            self.rtt_count = 1;
        }
        self.update_mtu(dt);

        // NetPeer.UpdateChannels: one pass over the queue snapshot
        let mut count = self.channel_queue.len();
        while count > 0 {
            count -= 1;
            let Some(idx) = self.channel_queue.pop_front() else { break };
            let keep = self.io_call(now, |s, io| {
                s.channels[idx as usize].as_mut().map(|c| c.send_next_packets(io)).unwrap_or(false)
            });
            if keep {
                self.channel_queue.push_back(idx);
            } else {
                self.in_queue[idx as usize] = false;
            }
        }

        if !self.unreliable.is_empty() {
            let pending = std::mem::take(&mut self.unreliable);
            for p in pending {
                self.send_user_data(p);
            }
        }
        self.send_merged();
        UpdateAction::None
    }

    /// Packets still waiting in the reliable ordered queue of `channel_number`.
    pub fn packets_in_reliable_queue(&self, channel_number: u8, ordered: bool) -> usize {
        let idx = channel_number as usize * 4 + if ordered { 2 } else { 0 };
        self.channels.get(idx).and_then(|c| c.as_ref()).map(|c| c.queued()).unwrap_or(0)
    }
}
