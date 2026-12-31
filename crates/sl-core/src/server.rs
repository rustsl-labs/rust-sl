//! `NetworkServer` with the server half of `NetworkManager` / `CustomNetworkManager`.
//!
//! Frame order matches Unity: `begin_frame` (time), transport events (`NetworkEarlyUpdate`),
//! game update, then `late_update` (`NetworkLateUpdate`: broadcast + flush at `sendInterval`).
use crate::connection::{Connection, PING_INTERVAL};
use crate::identity::{Identity, Visibility};
use crate::{ConnId, IdMap, CHANNELS, RELIABLE, UNRELIABLE};
use sl_mirror::batching::max_message_overhead;
use sl_mirror::compression::{compress_var_uint, decompress_var_uint};
use sl_mirror::messages::*;
use sl_mirror::{NetworkMessage, NetworkReader, NetworkWriter};
use sl_netlib::{DeliveryMethod, NetHandle, PeerId};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::time::Instant;
use tracing::{debug, error, warn};

/// Component state owned by the game (`NetworkBehaviour` serialization hooks).
pub trait EntityStore {
    /// Install component state before the first observer receives its spawn.
    fn on_spawned(&mut self, _identity: &Identity) {}
    /// Fills in the ids of all objects that may have changes, in any order, or returns false if the store does not know.
    fn changed(&mut self, _ids: &mut Vec<u32>) -> bool {
        false
    }
    /// `syncVarDirtyBits | syncObjectDirtyBits != 0`.
    fn has_changes(&self, net_id: u32, component: usize) -> bool;
    /// `OnSerialize(writer, initialState)` body, without the safety byte.
    fn serialize(&mut self, net_id: u32, component: usize, w: &mut NetworkWriter, initial: bool) -> sl_mirror::Result<()>;
    /// `ClearAllDirtyBits` (the core tracks `lastSyncTime`).
    fn clear_changes(&mut self, net_id: u32, component: usize);
    /// `OnDeserialize(reader, false)` for a `ClientToServer` component.
    fn deserialize_client(&mut self, net_id: u32, component: usize, r: &mut NetworkReader<'_>) -> sl_mirror::Result<()>;
    /// `SetDirty()` after accepting client state, so it is rebroadcast to observers.
    fn mark_dirty(&mut self, net_id: u32, component: usize);
    /// `OnStopServer` (object destroyed or unspawned).
    fn on_destroyed(&mut self, _net_id: u32) {}
}

/// Game-side callbacks (`NetworkManager` overrides and registered message handlers).
pub trait App: EntityStore {
    /// `OnServerConnect` (after `SceneMessage`).
    fn on_connected(&mut self, _srv: &mut Server, _conn: ConnId) {}
    /// `OnServerDisconnect`. Like C#, the connection was already removed from the server.
    fn on_disconnected(&mut self, srv: &mut Server, conn: &mut Connection) {
        srv.destroy_player_for(conn, self);
    }
    /// `OnServerReady` (`CustomNetworkManager`: only when not ready yet).
    fn on_ready(&mut self, srv: &mut Server, conn: ConnId) {
        if srv.connection(conn).is_some_and(|c| !c.is_ready) {
            srv.set_client_ready(conn, self);
        }
    }
    /// `OnServerAddPlayer` (only called when the connection has no player yet).
    fn on_add_player(&mut self, _srv: &mut Server, _conn: ConnId) {}
    /// `RemoteProcedureCalls.CommandRequiresAuthority`.
    fn command_requires_authority(&self, _function_hash: u16) -> bool {
        true
    }
    /// A validated `CommandMessage` (`HandleRemoteCall`).
    fn on_command(&mut self, _srv: &mut Server, _conn: ConnId, _net_id: u32, _component: u8, _hash: u16, _payload: &[u8]) {}
    /// Handler for an id registered with [`Server::register_handler`]. `Err` disconnects.
    fn on_message(&mut self, _srv: &mut Server, _conn: ConnId, _id: u16, _r: &mut NetworkReader<'_>) -> sl_mirror::Result<()> {
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct ServerConfig {
    /// LiteNetLib4MirrorTransport endpoint for SrvCfgCommand.
    pub bind_address: SocketAddr,
    /// `NetworkServer.tickRate` (= `sendRate`).
    /// data/network_manager.json has sendRate 60.
    pub tick_rate: u32,
    /// `NetworkServer.maxConnections` (`CustomNetworkManager.MaxPlayers`).
    pub max_connections: usize,
    /// LiteNetLib peer MTU (`Host.FirstPeer.Mtu`).
    pub mtu: usize,
    /// `NetworkManager.disconnectInactiveConnections`, off in data/network_manager.json.
    pub disconnect_inactive_connections: bool,
    pub disconnect_inactive_timeout: f32,
    /// `NetworkManager.onlineScene` (level1: `Assets/_Scenes/Facility.unity`).
    pub online_scene: String,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind_address: ([0, 0, 0, 0], 0).into(),
            tick_rate: 60,
            max_connections: 20,
            mtu: sl_netlib::consts::POSSIBLE_MTU[0],
            disconnect_inactive_connections: false,
            disconnect_inactive_timeout: 60.0,
            online_scene: "Assets/_Scenes/Facility.unity".into(),
        }
    }
}

/// How much earlier than due a frame may send, in seconds.
const SEND_SLACK: f64 = 0.003;

/// Caps for batches buffered while `isLoadingScene` (C# buffers without limit).
const MAX_PENDING_BATCHES: usize = 4096;
const MAX_PENDING_BYTES: usize = 8 * 1024 * 1024;

/// `NetworkIdentitySerialization`: the packed state of an object that changed this frame.
struct Change {
    net_id: u32,
    owner: Option<ConnId>,
    to_owner: Option<Vec<u8>>,
    to_observers: Option<Vec<u8>>,
}

struct PendingBatch {
    data: Vec<u8>,
    pos: usize,
    timestamp: f64,
}

pub struct Server {
    net: NetHandle,
    pub cfg: ServerConfig,
    start: Instant,
    now: f64,
    frame: u64,
    last_send_time: f64,
    connections: IdMap<ConnId, Connection>,
    pending: BTreeMap<ConnId, std::collections::VecDeque<PendingBatch>>,
    spawned: IdMap<u32, Identity>,
    next_net_id: u32,
    /// Given to the next spawn instead of a new id.
    reserved_net_id: Option<u32>,
    /// Reused by `serialize_changes`.
    changed: Vec<u32>,
    /// `DummyNetworkConnection._idGenerator` (static, counts down from 65535).
    next_dummy_id: ConnId,
    /// Registered handler ids -> `requireAuthentication`.
    handlers: std::collections::HashMap<u16, bool>,
    /// `NetworkServer.isLoadingScene`.
    pub is_loading_scene: bool,
    /// `NetworkManager.networkSceneName`.
    pub network_scene_name: String,
    /// `NetworkServer.actualTickRate`.
    pub actual_tick_rate: i32,
    tick_counter: i32,
    tick_start: f64,
    /// The time a repeatable test sets.
    #[cfg(feature = "test-support")]
    pub virtual_time: Option<f64>,
    /// Every batch handed to the transport, if a test wants to see them.
    #[cfg(feature = "test-support")]
    pub tap: Option<Vec<(ConnId, u8, Vec<u8>)>>,
}

/// `(uint)(1 << i)`: the C# int shift masks the count to 5 bits.
#[inline]
fn bit(i: usize) -> u64 {
    (1u32 << (i & 31)) as u64
}

/// `LiteNetLib4MirrorCore.GetMaxPacketSize`.
pub fn max_packet_size(method: DeliveryMethod, mtu: usize) -> usize {
    match method {
        // Same as C#, although LiteNetLib fragments at mtu - 10: the top ~262 KB of this
        // range fails in the transport (TooManyFragments) exactly like the original.
        DeliveryMethod::ReliableUnordered | DeliveryMethod::ReliableOrdered => 65535 * mtu.saturating_sub(6),
        DeliveryMethod::Sequenced | DeliveryMethod::ReliableSequenced => mtu.saturating_sub(4),
        DeliveryMethod::Unreliable => mtu.saturating_sub(1),
    }
}

fn channel_index(channel: u8) -> usize {
    if (channel as usize) < CHANNELS.len() {
        channel as usize
    } else {
        0
    }
}

impl Server {
    pub fn new(net: NetHandle, cfg: ServerConfig) -> Self {
        Self {
            net,
            cfg,
            start: Instant::now(),
            now: 0.0,
            frame: 0,
            last_send_time: 0.0,
            connections: IdMap::default(),
            pending: BTreeMap::new(),
            spawned: IdMap::default(),
            next_net_id: 1,
            reserved_net_id: None,
            changed: Vec::new(),
            next_dummy_id: 65535,
            handlers: std::collections::HashMap::new(),
            is_loading_scene: false,
            network_scene_name: String::new(),
            actual_tick_rate: 0,
            tick_counter: 0,
            tick_start: 0.0,
            #[cfg(feature = "test-support")]
            virtual_time: None,
            #[cfg(feature = "test-support")]
            tap: None,
        }
    }

    pub fn net(&self) -> &NetHandle {
        &self.net
    }

    /// `NetworkTime.localTime` (frame start, `Time.unscaledTimeAsDouble`).
    pub fn local_time(&self) -> f64 {
        self.now
    }

    /// `Time.frameCount`.
    pub fn frame(&self) -> u64 {
        self.frame
    }

    /// `NetworkServer.sendInterval`.
    pub fn send_interval(&self) -> f64 {
        1.0 / self.cfg.tick_rate.max(1) as f64
    }

    /// Start of a Unity frame: advance time and frame counter, and let the transport turn what has arrived into events.
    pub fn begin_frame(&mut self) {
        self.net.begin_frame();
        self.frame += 1;
        self.now = self.start.elapsed().as_secs_f64();
        #[cfg(feature = "test-support")]
        if let Some(time) = self.virtual_time {
            self.now = time;
        }
    }

    /// `RegisterHandler<T>`: messages with ids not registered here (or built in) disconnect.
    pub fn register_handler(&mut self, id: u16, require_authentication: bool) {
        self.handlers.insert(id, require_authentication);
    }

    pub fn unregister_handler(&mut self, id: u16) {
        self.handlers.remove(&id);
    }

    // ---- connections ---------------------------------------------------------------------

    pub fn connection(&self, id: ConnId) -> Option<&Connection> {
        self.connections.get(&id)
    }

    pub fn connection_mut(&mut self, id: ConnId) -> Option<&mut Connection> {
        self.connections.get_mut(&id)
    }

    /// `NetworkServer.connections`: dummy connections are never registered there.
    pub fn connections(&self) -> impl Iterator<Item = &Connection> {
        self.connections.values().filter(|c| !c.dummy)
    }

    pub fn connection_ids(&self) -> Vec<ConnId> {
        self.connections().map(|c| c.id).collect()
    }

    pub fn connection_count(&self) -> usize {
        self.connections().count()
    }

    /// `new DummyNetworkConnection()`: authenticated, without transport or address.
    pub fn add_dummy_connection(&mut self) -> ConnId {
        let mut id = self.next_dummy_id;
        while self.connections.contains_key(&id) {
            id -= 1;
        }
        self.next_dummy_id = id - 1;
        let addr = SocketAddr::from(([127, 0, 0, 1], 0));
        let mut c = Connection::new(id, -1, addr, self.now);
        c.is_authenticated = true;
        c.dummy = true;
        self.connections.insert(id, c);
        id
    }

    /// Forget a dummy connection after its player object was destroyed.
    pub fn remove_dummy_connection(&mut self, conn: ConnId) {
        if self.connections.get(&conn).is_some_and(|c| c.dummy) {
            if let Some(net_id) = self.connections.get(&conn).and_then(|c| c.identity) {
                if let Some(i) = self.spawned.get_mut(&net_id) {
                    i.owner = None;
                }
            }
            self.connections.remove(&conn);
        }
    }

    /// `OnTransportConnected(peer.Id + 1)`.
    pub fn on_transport_connected<A: App + ?Sized>(&mut self, peer: PeerId, addr: SocketAddr, app: &mut A) {
        let Some(id) = peer.checked_add(1) else {
            self.net.disconnect(peer, Vec::new());
            return;
        };
        if id == 0 || self.connections.contains_key(&id) {
            self.net.disconnect(peer, Vec::new());
            return;
        }
        if self.connections.len() >= self.cfg.max_connections {
            self.net.disconnect(peer, Vec::new());
            return;
        }
        self.connections.insert(id, Connection::new(id, peer, addr, self.now));
        // OnServerConnectInternal -> OnServerAuthenticated (no authenticator).
        if let Some(c) = self.connections.get_mut(&id) {
            c.is_authenticated = true;
        }
        if !self.network_scene_name.is_empty() {
            let name = self.network_scene_name.clone();
            self.send(id, &SceneMessage { scene_name: Some(&name), scene_operation: SceneOperation::Normal, custom_handling: false }, RELIABLE);
        }
        app.on_connected(self, id);
    }

    /// `OnTransportDisconnected(peer.Id + 1)`: `RemoveConnection` first, then the callback.
    pub fn on_transport_disconnected<A: App + ?Sized>(&mut self, peer: PeerId, app: &mut A) {
        let Some(id) = peer.checked_add(1) else { return };
        let Some(mut c) = self.connections.remove(&id) else { return };
        self.pending.remove(&id);
        c.is_ready = false;
        c.disconnecting = true;
        app.on_disconnected(self, &mut c);
        // Whatever the callback left behind must not dangle in identities.
        if !c.owned.is_empty() || !c.observing.is_empty() {
            for net_id in std::mem::take(&mut c.owned) {
                if let Some(i) = self.spawned.get_mut(&net_id) {
                    if i.owner == Some(id) {
                        i.owner = None;
                    }
                }
            }
            for net_id in std::mem::take(&mut c.observing) {
                if let Some(i) = self.spawned.get_mut(&net_id) {
                    i.observers.retain(|o| *o != id);
                }
            }
        }
    }

    /// `OnTransportData(peer.Id + 1, data, -1)`.
    pub fn on_transport_data<A: App + ?Sized>(&mut self, peer: PeerId, data: Vec<u8>, app: &mut A) {
        let Some(id) = peer.checked_add(1) else { return };
        let now = self.now;
        let Some(c) = self.connections.get_mut(&id) else {
            debug!("HandleData Unknown connectionId:{id}");
            return;
        };
        if c.disconnecting {
            return;
        }
        if !c.allowance.take(now, 0, data.len()) {
            warn!("connection({id}) sends more than any client would. Disconnecting.");
            self.disconnect(id);
            return;
        }
        // Unbatcher.AddBatch
        if data.len() < sl_mirror::batching::TIMESTAMP_SIZE {
            warn!("NetworkServer: received Message was too short (messages should start with message id)");
            self.disconnect(id);
            return;
        }
        let timestamp = f64::from_le_bytes(data[..8].try_into().unwrap());
        let q = self.pending.entry(id).or_default();
        let queued: usize = q.iter().map(|b| b.data.len() - b.pos).sum();
        if q.len() >= MAX_PENDING_BATCHES || queued + data.len() > MAX_PENDING_BYTES {
            warn!("connection({id}) exceeded the pending batch limit while the scene is loading. Disconnecting.");
            self.disconnect(id);
            return;
        }
        q.push_back(PendingBatch { data, pos: 8, timestamp });
        self.process_pending(id, app);
    }

    /// `NetworkManager.ServerChangeScene`: everyone not ready, `SceneMessage` to all,
    /// `isLoadingScene` until [`Self::finish_load_scene`].
    pub fn server_change_scene(&mut self, name: &str) {
        if name.trim().is_empty() {
            error!("ServerChangeScene empty scene name");
            return;
        }
        if self.is_loading_scene && name == self.network_scene_name {
            error!("Scene change is already in progress for {name}");
            return;
        }
        self.set_all_clients_not_ready();
        self.network_scene_name = name.to_string();
        self.is_loading_scene = true;
        let msg = SceneMessage { scene_name: Some(name), scene_operation: SceneOperation::Normal, custom_handling: false };
        self.send_to_all(&msg, RELIABLE, false);
    }

    /// `FinishLoadScene`: clear `isLoadingScene` and process batches buffered meanwhile.
    pub fn finish_load_scene<A: App + ?Sized>(&mut self, app: &mut A) {
        self.is_loading_scene = false;
        let ids: Vec<ConnId> = self.pending.iter().filter(|(_, q)| !q.is_empty()).map(|(id, _)| *id).collect();
        for id in ids {
            self.process_pending(id, app);
        }
    }

    fn process_pending<A: App + ?Sized>(&mut self, id: ConnId, app: &mut A) {
        while !self.is_loading_scene {
            let Some(mut batch) = self.pending.get_mut(&id).and_then(|q| q.pop_front()) else { return };
            while batch.pos < batch.data.len() {
                if self.is_loading_scene {
                    self.pending.entry(id).or_default().push_front(batch);
                    return;
                }
                let mut r = NetworkReader::new(&batch.data[batch.pos..]);
                let len = match decompress_var_uint(&mut r) {
                    Ok(l) if l <= i32::MAX as u64 => l as usize,
                    Ok(_) => {
                        warn!("NetworkServer: message length exceeds int.MaxValue. Disconnecting {id}.");
                        self.disconnect(id);
                        return;
                    }
                    Err(e) => {
                        warn!("NetworkServer: exception occured during deserialization: {e}. Disconnecting {id}.");
                        self.disconnect(id);
                        return;
                    }
                };
                let start = batch.pos + r.position();
                if batch.data.len() - start < len {
                    debug!("Unbatcher: message size {len} exceeds batch remaining; dropping batch from {id}");
                    break;
                }
                batch.pos = start + len;
                let msg = &batch.data[start..start + len];
                if msg.len() < 2 {
                    warn!("NetworkServer: received Message was too short (messages should start with message id). Disconnecting {id}");
                    self.disconnect(id);
                    return;
                }
                let Some(c) = self.connections.get_mut(&id) else { return };
                if c.disconnecting {
                    return;
                }
                if !c.allowance.take(self.now, 1, 0) {
                    warn!("connection({id}) sends more messages than any client would. Disconnecting.");
                    self.disconnect(id);
                    return;
                }
                c.remote_time_stamp = batch.timestamp;
                match self.unpack_and_invoke(id, msg, app) {
                    Ok(true) => {}
                    Ok(false) => {
                        warn!("NetworkServer: failed to unpack and invoke message. Disconnecting {id}.");
                        self.disconnect(id);
                        return;
                    }
                    Err(e) => {
                        warn!("NetworkServer: exception occured during deserialization: {e}. Disconnecting {id}.");
                        self.disconnect(id);
                        return;
                    }
                }
            }
        }
    }

    /// `UnpackAndInvoke` + `NetworkMessages.WrapHandler`.
    fn unpack_and_invoke<A: App + ?Sized>(&mut self, conn: ConnId, msg: &[u8], app: &mut A) -> sl_mirror::Result<bool> {
        let mut r = NetworkReader::new(msg);
        let id = r.read_u16()?;
        let builtin_noauth = id == NetworkPingMessage::id()
            || id == NetworkPongMessage::id()
            || self.handlers.get(&id) == Some(&false);
        let known = builtin_noauth
            || id == ReadyMessage::id()
            || id == AddPlayerMessage::id()
            || id == CommandMessage::id()
            || id == EntityStateMessage::id()
            || id == TimeSnapshotMessage::id()
            || self.handlers.contains_key(&id);
        if !known {
            warn!("Unknown message id: {id} for connection: connection({conn}). This can happen if no handler was registered for this message.");
            return Ok(false);
        }
        let authed = self.connections.get(&conn).is_some_and(|c| c.is_authenticated);
        if !builtin_noauth && !authed {
            warn!("Disconnecting connection: connection({conn}). Received message {id} that required authentication, but the user has not authenticated yet");
            self.disconnect(conn);
        } else if id == NetworkPingMessage::id() {
            let m = NetworkPingMessage::read(&mut r)?;
            self.send(conn, &NetworkPongMessage { local_time: m.local_time }, UNRELIABLE);
        } else if id == NetworkPongMessage::id() {
            let m = NetworkPongMessage::read(&mut r)?;
            let now = self.now;
            if m.local_time.is_finite() && m.local_time <= now {
                if let Some(c) = self.connections.get_mut(&conn) {
                    c.rtt.add(now - m.local_time);
                }
            }
        } else if id == ReadyMessage::id() {
            app.on_ready(self, conn);
        } else if id == AddPlayerMessage::id() {
            if self.connections.get(&conn).is_some_and(|c| c.identity.is_some()) {
                debug!("There is already a player for this connection.");
            } else {
                app.on_add_player(self, conn);
            }
        } else if id == CommandMessage::id() {
            let m = CommandMessage::read(&mut r)?;
            self.on_command_message(conn, m, app);
        } else if id == EntityStateMessage::id() {
            let m = EntityStateMessage::read(&mut r)?;
            self.on_entity_state_message(conn, m, app);
        } else if id == TimeSnapshotMessage::id() {
            let now = self.now;
            if let Some(c) = self.connections.get_mut(&conn) {
                c.last_time_snapshot = Some((c.remote_time_stamp, now));
            }
        } else {
            app.on_message(self, conn, id, &mut r)?;
        }
        let now = self.now;
        if let Some(c) = self.connections.get_mut(&conn) {
            c.last_message_time = now;
        }
        Ok(true)
    }

    fn on_command_message<A: App + ?Sized>(&mut self, conn: ConnId, m: CommandMessage<'_>, app: &mut A) {
        if !self.connections.get(&conn).is_some_and(|c| c.is_ready) {
            return;
        }
        let Some(identity) = self.spawned.get(&m.net_id) else {
            return;
        };
        if app.command_requires_authority(m.function_hash) && identity.owner != Some(conn) {
            debug!("Command for object without authority [netId={}]", m.net_id);
            return;
        }
        if m.component_index as usize >= identity.components.len() {
            debug!("Component [{}] not found for [netId={}]", m.component_index, m.net_id);
            return;
        }
        app.on_command(self, conn, m.net_id, m.component_index, m.function_hash, m.payload.unwrap_or(&[]));
    }

    fn on_entity_state_message<A: App + ?Sized>(&mut self, conn: ConnId, m: EntityStateMessage<'_>, app: &mut A) {
        let Some(identity) = self.spawned.get(&m.net_id) else { return };
        if identity.owner != Some(conn) {
            debug!("EntityStateMessage from connection({conn}) for {} without authority.", m.net_id);
            return;
        }
        let components: Vec<sl_mirror::sync::Component> = identity
            .components
            .iter()
            .map(|c| sl_mirror::sync::Component { dirty: false, client_to_server: c.client_to_server, owner_only: c.owner_only })
            .collect();
        let net_id = m.net_id;
        let mut r = NetworkReader::new(m.payload.unwrap_or(&[]));
        let mut accepted = Vec::new();
        let res = sl_mirror::sync::deserialize_server(&mut r, &components, |i, r| {
            app.deserialize_client(net_id, i, r)?;
            accepted.push(i);
            Ok(())
        });
        match res {
            Ok(_) => {
                for i in accepted {
                    app.mark_dirty(net_id, i);
                }
            }
            Err(e) => {
                warn!("Server failed to deserialize client state for netId={net_id} ({e}), Disconnecting.");
                self.disconnect(conn);
            }
        }
    }

    /// `NetworkConnectionToClient.Disconnect`.
    pub fn disconnect(&mut self, conn: ConnId) {
        self.disconnect_with(conn, Vec::new());
    }

    /// Disconnect with a LiteNetLib disconnect payload (`ServerDisconnect(id, writer)`).
    pub fn disconnect_with(&mut self, conn: ConnId, data: Vec<u8>) {
        if let Some(c) = self.connections.get_mut(&conn).filter(|c| !c.dummy) {
            c.is_ready = false;
            if !c.disconnecting {
                c.disconnecting = true;
                self.net.disconnect(c.peer, data);
            }
        }
        self.pending.remove(&conn);
    }

    /// `CustomNetworkManager.DisconnectConnection(conn, message)` (`KickedResponse`).
    pub fn kick(&mut self, conn: ConnId, message: &str) {
        self.disconnect_with(conn, crate::disconnect::kicked(message));
    }

    /// `NetworkServer.DisconnectAll` (shutdown).
    pub fn disconnect_all<A: App + ?Sized>(&mut self, app: &mut A) {
        for id in self.connection_ids() {
            let Some(peer) = self.connections.get(&id).map(|c| c.peer) else { continue };
            self.disconnect(id);
            self.on_transport_disconnected(peer, app);
        }
        self.connections.clear();
        self.pending.clear();
    }

    // ---- sending -------------------------------------------------------------------------

    /// `NetworkMessages.MaxMessageSize(channelId)`.
    pub fn max_message_size(&self, channel: u8) -> usize {
        let max = max_packet_size(CHANNELS[channel_index(channel)], self.cfg.mtu);
        max.saturating_sub(2 + max_message_overhead(max)) + 2
    }

    fn pack<'a, M: NetworkMessage<'a>>(&self, msg: &M, channel: u8) -> Option<Vec<u8>> {
        let mut w = NetworkWriter::new();
        if let Err(e) = msg.pack(&mut w) {
            error!("failed to serialize {}: {e}", M::FULL_NAME);
            return None;
        }
        let max = self.max_message_size(channel);
        if w.position() > max {
            error!(
                "NetworkConnection.Send: message of type {} with a size of {} bytes is larger than the max allowed message size in one batch: {max}.\nThe message was dropped, please make it smaller.",
                M::FULL_NAME,
                w.position()
            );
            return None;
        }
        Some(w.into_vec())
    }

    /// `NetworkConnection.Send<T>`.
    pub fn send<'a, M: NetworkMessage<'a>>(&mut self, conn: ConnId, msg: &M, channel: u8) {
        if let Some(bytes) = self.pack(msg, channel) {
            self.send_bytes(conn, &bytes, channel);
        }
    }

    /// `NetworkConnection.Send(segment, channelId)`: queue into the channel batcher.
    pub fn send_bytes(&mut self, conn: ConnId, bytes: &[u8], channel: u8) {
        let now = self.now;
        if let Some(b) = self.outgoing(conn, channel) {
            b.add_message(bytes, now);
        }
    }

    pub fn send_group(&mut self, conn: ConnId, group: &sl_mirror::batching::MessageGroup, channel: u8) {
        let now = self.now;
        if let Some(b) = self.outgoing(conn, channel) {
            b.add_group(group, now);
        }
    }

    #[cfg(feature = "test-support")]
    pub fn pop_outgoing(&mut self, conn: ConnId, channel: u8) -> Option<Vec<u8>> {
        self.connections.get_mut(&conn)?.batches[channel_index(channel)].as_mut()?.pop_batch()
    }

    fn outgoing(&mut self, conn: ConnId, channel: u8) -> Option<&mut sl_mirror::Batcher> {
        let mtu = self.cfg.mtu;
        self.connections.get_mut(&conn).filter(|c| !c.disconnecting && !c.dummy).map(|c| {
            #[cfg(feature = "test-support")]
            { c.enqueue_count += 1; }
            let idx = channel_index(channel);
            // Mirror keys batchers by the raw channel id; the transport then clamps it.
            let waits = c.reloaded.is_some() && idx == channel_index(RELIABLE);
            let batcher = if waits { &mut c.reloaded } else { &mut c.batches[idx] };
            batcher.get_or_insert_with(|| sl_mirror::Batcher::new(max_packet_size(CHANNELS[idx], mtu)))
        })
    }

    /// `NetworkServer.SendToAll`.
    pub fn send_to_all<'a, M: NetworkMessage<'a>>(&mut self, msg: &M, channel: u8, ready_only: bool) {
        let Some(bytes) = self.pack(msg, channel) else { return };
        let targets: Vec<ConnId> = self.connections.values().filter(|c| !ready_only || c.is_ready).map(|c| c.id).collect();
        for id in targets {
            self.send_bytes(id, &bytes, channel);
        }
    }

    /// `NetworkServer.SendToReady`.
    pub fn send_to_ready<'a, M: NetworkMessage<'a>>(&mut self, msg: &M, channel: u8) {
        self.send_to_all(msg, channel, true);
    }

    /// `NetworkServer.SendToObservers` (ready or not).
    pub fn send_to_observers<'a, M: NetworkMessage<'a>>(&mut self, net_id: u32, msg: &M, channel: u8) {
        let Some(identity) = self.spawned.get(&net_id) else { return };
        if identity.observers.is_empty() {
            return;
        }
        let targets = identity.observers.clone();
        let Some(bytes) = self.pack(msg, channel) else { return };
        for id in targets {
            self.send_bytes(id, &bytes, channel);
        }
    }

    /// `NetworkServer.SendToReadyObservers`.
    pub fn send_to_ready_observers<'a, M: NetworkMessage<'a>>(&mut self, net_id: u32, msg: &M, include_owner: bool, channel: u8) {
        let Some(identity) = self.spawned.get(&net_id) else { return };
        if identity.observers.is_empty() {
            return;
        }
        let owner = identity.owner;
        let targets: Vec<ConnId> = identity
            .observers
            .iter()
            .copied()
            .filter(|id| (Some(*id) != owner || include_owner) && self.connections.get(id).is_some_and(|c| c.is_ready))
            .collect();
        let Some(bytes) = self.pack(msg, channel) else { return };
        for id in targets {
            self.send_bytes(id, &bytes, channel);
        }
    }

    /// `NetworkBehaviour.SendRPCInternal` (ClientRpc).
    pub fn send_rpc(&mut self, net_id: u32, component: u8, function_hash: u16, payload: &[u8], channel: u8, include_owner: bool) {
        let msg = RpcMessage { net_id, component_index: component, function_hash, payload: Some(payload) };
        self.send_to_ready_observers(net_id, &msg, include_owner, channel);
    }

    /// `NetworkBehaviour.SendTargetRPCInternal` (`conn == None` targets the owner).
    pub fn send_target_rpc(&mut self, conn: Option<ConnId>, net_id: u32, component: u8, function_hash: u16, payload: &[u8], channel: u8) {
        let Some(target) = conn.or_else(|| self.spawned.get(&net_id).and_then(|i| i.owner)) else {
            error!("TargetRPC {function_hash} was given a null connection, make sure the object [netId={net_id}] has an owner");
            return;
        };
        let msg = RpcMessage { net_id, component_index: component, function_hash, payload: Some(payload) };
        self.send(target, &msg, channel);
    }

    // ---- identities ----------------------------------------------------------------------

    pub fn spawned(&self) -> &IdMap<u32, Identity> {
        &self.spawned
    }

    pub fn identity(&self, net_id: u32) -> Option<&Identity> {
        self.spawned.get(&net_id)
    }

    pub fn identity_mut(&mut self, net_id: u32) -> Option<&mut Identity> {
        self.spawned.get_mut(&net_id)
    }

    /// `NetworkIdentity.GetNextNetworkId`.
    fn alloc_net_id(&mut self) -> u32 {
        if let Some(id) = self.reserved_net_id.take() {
            return id;
        }
        self.reserve_net_id()
    }
    /// Takes an id for something that spawns later, with [`Self::use_net_id`].
    pub fn reserve_net_id(&mut self) -> u32 {
        let id = self.next_net_id;
        self.next_net_id = self.next_net_id.wrapping_add(1);
        id
    }
    /// The next object to spawn gets this reserved id. False if it cannot.
    pub fn use_net_id(&mut self, id: Option<u32>) -> bool {
        self.reserved_net_id = id.filter(|id| (1..self.next_net_id).contains(id) && !self.spawned.contains_key(id));
        self.reserved_net_id == id
    }

    /// `NetworkIdentity.ResetStatics` (round restart).
    pub fn reset_net_ids(&mut self) {
        self.next_net_id = 1;
    }

    fn set_owner(&mut self, net_id: u32, owner: Option<ConnId>, identity: &mut Identity) {
        if let Some(prev) = identity.owner {
            if let Some(c) = self.connections.get_mut(&prev) {
                c.owned.remove(&net_id);
            }
        }
        identity.owner = owner;
        if let Some(o) = owner {
            if let Some(c) = self.connections.get_mut(&o) {
                c.owned.insert(net_id);
            }
        }
    }

    /// `NetworkServer.Spawn(obj, ownerConnection)`. Returns the net id.
    pub fn spawn<E: EntityStore + ?Sized>(&mut self, mut identity: Identity, owner: Option<ConnId>, store: &mut E) -> u32 {
        if identity.net_id != 0 && self.spawned.contains_key(&identity.net_id) {
            warn!("{} [netId={}] was already spawned.", identity.name, identity.net_id);
            return identity.net_id;
        }
        if identity.net_id == 0 {
            identity.net_id = self.alloc_net_id();
        }
        let net_id = identity.net_id;
        let owner = owner.filter(|o| {
            let ok = self.connections.contains_key(o);
            if !ok {
                warn!("Spawn: owner connection({o}) does not exist; spawning without owner");
            }
            ok
        });
        self.set_owner(net_id, owner, &mut identity);
        store.on_spawned(&identity);
        self.spawned.insert(net_id, identity);
        self.rebuild_observers(net_id, true, store);
        net_id
    }

    /// `NetworkServer.RebuildObservers` without interest management.
    pub fn rebuild_observers<E: EntityStore + ?Sized>(&mut self, net_id: u32, initialize: bool, store: &mut E) {
        let Some(identity) = self.spawned.get(&net_id) else { return };
        if initialize && identity.visibility != Visibility::ForceHidden {
            let ready: Vec<ConnId> = self.connections().filter(|c| c.is_ready).map(|c| c.id).collect();
            for c in ready {
                self.add_observer(net_id, c, store);
            }
        }
    }

    /// `NetworkIdentity.AddObserver` + `AddToObserving` + `ShowForConnection`.
    pub fn add_observer<E: EntityStore + ?Sized>(&mut self, net_id: u32, conn: ConnId, store: &mut E) {
        let now = self.now;
        if !self.connections.get(&conn).is_some_and(|c| !c.disconnecting && !c.dummy) {
            return;
        }
        let Some(identity) = self.spawned.get_mut(&net_id) else { return };
        if identity.observers.contains(&conn) {
            return;
        }
        if identity.observers.is_empty() {
            for i in 0..identity.components.len() {
                store.clear_changes(net_id, i);
                identity.last_sync[i] = now;
            }
        }
        identity.observers.push(conn);
        let ready = match self.connections.get_mut(&conn) {
            Some(c) => {
                c.observing.insert(net_id);
                c.is_ready
            }
            None => false,
        };
        if ready {
            self.send_spawn_message(net_id, conn, store);
        }
    }

    /// `NetworkIdentity.RemoveObserver` + `RemoveFromObserving(isDestroyed: false)`.
    pub fn remove_observer(&mut self, net_id: u32, conn: ConnId) {
        let mut removed = false;
        if let Some(identity) = self.spawned.get_mut(&net_id) {
            let before = identity.observers.len();
            identity.observers.retain(|c| *c != conn);
            removed = identity.observers.len() != before;
        }
        if let Some(c) = self.connections.get_mut(&conn) {
            removed |= c.observing.remove(&net_id);
        }
        if removed {
            self.send(conn, &ObjectHideMessage { net_id }, RELIABLE);
        }
    }

    /// `NetworkServer.SendSpawnMessage`.
    pub fn send_spawn_message<E: EntityStore + ?Sized>(&mut self, net_id: u32, conn: ConnId, store: &mut E) {
        let now = self.now;
        let local_identity = self.connections.get(&conn).and_then(|c| c.identity);
        let Some(identity) = self.spawned.get_mut(&net_id) else { return };
        if identity.server_only {
            return;
        }
        let is_owner = identity.owner == Some(conn);
        let mut owner_w = NetworkWriter::new();
        let mut obs_w = NetworkWriter::new();
        let has_payload = !identity.components.is_empty();
        if has_payload {
            serialize_server(identity, true, now, store, &mut owner_w, &mut obs_w);
        }
        let payload = if !has_payload {
            None
        } else if is_owner {
            Some(owner_w.as_slice())
        } else {
            Some(obs_w.as_slice())
        };
        let msg = SpawnMessage {
            net_id,
            is_local_player: local_identity == Some(net_id),
            is_owner,
            scene_id: identity.scene_id,
            asset_id: identity.asset_id,
            position: identity.position,
            rotation: identity.rotation,
            scale: identity.scale,
            payload,
        };
        if let Some(bytes) = self.pack(&msg, RELIABLE) {
            self.send_bytes(conn, &bytes, RELIABLE);
        }
    }

    /// `NetworkServer.SendChangeOwnerMessage`.
    fn send_change_owner_message(&mut self, net_id: u32, conn: ConnId) {
        let Some(identity) = self.spawned.get(&net_id) else { return };
        let Some(c) = self.connections.get(&conn) else { return };
        if net_id != 0 && !identity.server_only && c.observing.contains(&net_id) {
            let msg = ChangeOwnerMessage { net_id, is_owner: identity.owner == Some(conn), is_local_player: c.identity == Some(net_id) };
            self.send(conn, &msg, RELIABLE);
        }
    }

    /// `NetworkIdentity.AssignClientAuthority`.
    pub fn assign_client_authority(&mut self, net_id: u32, conn: ConnId) -> bool {
        if !self.connections.contains_key(&conn) {
            return false;
        }
        let Some(mut identity) = self.spawned.remove(&net_id) else { return false };
        if identity.owner.is_some() && identity.owner != Some(conn) {
            error!("AssignClientAuthority for {} already has an owner. Use RemoveClientAuthority() first.", identity.name);
            self.spawned.insert(net_id, identity);
            return false;
        }
        self.set_owner(net_id, Some(conn), &mut identity);
        self.spawned.insert(net_id, identity);
        self.send_change_owner_message(net_id, conn);
        true
    }

    /// `NetworkIdentity.RemoveClientAuthority`.
    pub fn remove_client_authority(&mut self, net_id: u32) {
        let Some(owner) = self.spawned.get(&net_id).and_then(|i| i.owner) else { return };
        if self.connections.get(&owner).is_some_and(|c| c.identity == Some(net_id)) {
            error!("RemoveClientAuthority cannot remove authority for a player object");
            return;
        }
        let Some(mut identity) = self.spawned.remove(&net_id) else { return };
        self.set_owner(net_id, None, &mut identity);
        self.spawned.insert(net_id, identity);
        self.send_change_owner_message(net_id, owner);
    }

    /// `NetworkServer.Destroy`.
    pub fn destroy<E: EntityStore + ?Sized>(&mut self, net_id: u32, store: &mut E) {
        self.destroy_object(net_id, store);
    }

    /// `NetworkServer.UnSpawn`: returns the reset identity so a scene object can be respawned.
    pub fn unspawn<E: EntityStore + ?Sized>(&mut self, net_id: u32, store: &mut E) -> Option<Identity> {
        let mut identity = self.destroy_object(net_id, store)?;
        identity.reset();
        Some(identity)
    }

    fn destroy_object<E: EntityStore + ?Sized>(&mut self, net_id: u32, store: &mut E) -> Option<Identity> {
        self.send_to_observers(net_id, &ObjectDestroyMessage { net_id }, RELIABLE);
        let mut identity = self.spawned.remove(&net_id)?;
        if let Some(o) = identity.owner {
            if let Some(c) = self.connections.get_mut(&o) {
                c.owned.remove(&net_id);
            }
        }
        for conn in identity.observers.drain(..) {
            if let Some(c) = self.connections.get_mut(&conn) {
                c.observing.remove(&net_id);
            }
        }
        store.on_destroyed(net_id);
        Some(identity)
    }

    // ---- readiness / players -------------------------------------------------------------

    /// `NetworkServer.SetClientReady`.
    pub fn set_client_ready<E: EntityStore + ?Sized>(&mut self, conn: ConnId, store: &mut E) {
        let Some(c) = self.connections.get_mut(&conn) else { return };
        c.is_ready = true;
        if let Some(reloaded) = c.reloaded.take() {
            let idx = channel_index(RELIABLE);
            if let Some(mut before) = c.batches[idx].replace(reloaded) {
                while let Some(batch) = before.next_batch() {
                    #[cfg(feature = "test-support")]
                    if let Some(tap) = &mut self.tap {
                        tap.push((conn, idx as u8, batch.to_vec()));
                        continue;
                    }
                    self.net.send(c.peer, idx as u8, CHANNELS[idx], batch);
                }
            }
        }
        if c.identity.is_some() {
            self.spawn_observers_for_connection(conn, store);
        }
    }

    /// `NetworkServer.SpawnObserversForConnection`.
    fn spawn_observers_for_connection<E: EntityStore + ?Sized>(&mut self, conn: ConnId, store: &mut E) {
        if !self.connections.get(&conn).is_some_and(|c| c.is_ready) {
            return;
        }
        self.send(conn, &ObjectSpawnStartedMessage, RELIABLE);
        let ids: Vec<u32> = self
            .spawned
            .values()
            .filter(|i| i.active && i.visibility != Visibility::ForceHidden)
            .map(|i| i.net_id)
            .collect();
        for id in ids {
            self.add_observer(id, conn, store);
        }
        self.send(conn, &ObjectSpawnFinishedMessage, RELIABLE);
    }

    /// `NetworkServer.SetClientNotReady`.
    pub fn set_client_not_ready(&mut self, conn: ConnId) {
        let Some(c) = self.connections.get_mut(&conn) else { return };
        c.is_ready = false;
        let observing = std::mem::take(&mut c.observing);
        for id in observing {
            if let Some(i) = self.spawned.get_mut(&id) {
                i.observers.retain(|o| *o != conn);
            }
        }
        self.send(conn, &NotReadyMessage, RELIABLE);
    }

    /// `NetworkServer.SetAllClientsNotReady`.
    pub fn set_all_clients_not_ready(&mut self) {
        for id in self.connection_ids() {
            self.set_client_not_ready(id);
        }
    }

    /// Holds back the reliable messages to every client until it is ready again. The C# server
    /// needs seconds to load a scene, so its clients always start first. Here the next scene is
    /// there at once, and a client throws away what it hears of it before its own scene changes,
    /// like the seed of the map.
    pub fn await_scene_reload(&mut self) {
        let idx = channel_index(RELIABLE);
        let max = max_packet_size(CHANNELS[idx], self.cfg.mtu);
        for c in self.connections.values_mut().filter(|c| !c.dummy && !c.disconnecting) {
            c.reloaded.get_or_insert_with(|| sl_mirror::Batcher::new(max));
        }
    }

    /// Unloading the online scene (round restart): every spawned object is destroyed on the
    /// server. Clients that are not ready observe nothing, so no destroy messages go out, and
    /// each connection's player reference becomes null like a destroyed Unity object.
    pub fn unload_scene<E: EntityStore + ?Sized>(&mut self, store: &mut E) {
        let ids: Vec<u32> = self.spawned.keys().rev().copied().collect();
        for id in ids {
            self.destroy_object(id, store);
        }
        for c in self.connections.values_mut() {
            c.identity = None;
            c.owned.clear();
            c.observing.clear();
        }
    }

    /// `NetworkServer.AddPlayerForConnection` for a new (unspawned) player object.
    pub fn add_player_for_connection<E: EntityStore + ?Sized>(&mut self, conn: ConnId, mut identity: Identity, store: &mut E) -> Option<u32> {
        if self.connections.get(&conn)?.identity.is_some() {
            warn!("AddPlayer: player object already exists");
            return None;
        }
        if identity.net_id != 0 {
            error!("AddPlayer: identity must be unspawned (netId 0); use replace_player_for_connection");
            return None;
        }
        identity.net_id = self.alloc_net_id();
        let net_id = identity.net_id;
        self.connections.get_mut(&conn)?.identity = Some(net_id);
        self.set_owner(net_id, Some(conn), &mut identity);
        self.set_client_ready(conn, store);
        // Respawn: netId was 0, so Spawn (owner already set).
        store.on_spawned(&identity);
        self.spawned.insert(net_id, identity);
        self.rebuild_observers(net_id, true, store);
        Some(net_id)
    }

    /// `NetworkServer.ReplacePlayerForConnection` with an already spawned object.
    pub fn replace_player_for_connection<E: EntityStore + ?Sized>(&mut self, conn: ConnId, net_id: u32, keep_authority: bool, store: &mut E) -> bool {
        let Some(owner) = self.spawned.get(&net_id).map(|i| i.owner) else { return false };
        if owner.is_some() && owner != Some(conn) {
            error!("Cannot replace player for connection. New player is already owned by a different connection");
            return false;
        }
        let Some(c) = self.connections.get_mut(&conn) else { return false };
        let previous = c.identity.replace(net_id);
        if let Some(mut identity) = self.spawned.remove(&net_id) {
            self.set_owner(net_id, Some(conn), &mut identity);
            self.spawned.insert(net_id, identity);
        }
        self.spawn_observers_for_connection(conn, store);
        self.send_spawn_message(net_id, conn, store);
        if let Some(prev) = previous {
            if keep_authority {
                self.send_change_owner_message(prev, conn);
            } else {
                self.remove_client_authority(prev);
            }
        }
        true
    }

    /// `NetworkServer.RemovePlayerForConnection`.
    pub fn remove_player_for_connection<E: EntityStore + ?Sized>(&mut self, conn: ConnId, destroy_server_object: bool, store: &mut E) {
        let Some(net_id) = self.connections.get_mut(&conn).and_then(|c| c.identity.take()) else { return };
        if destroy_server_object {
            self.destroy(net_id, store);
        } else {
            self.unspawn(net_id, store);
        }
    }

    /// `NetworkServer.DestroyPlayerForConnection` for a connection still registered.
    pub fn destroy_player_for_connection<E: EntityStore + ?Sized>(&mut self, conn: ConnId, store: &mut E) {
        let Some(mut c) = self.connections.remove(&conn) else { return };
        self.destroy_player_for(&mut c, store);
        self.connections.insert(conn, c);
    }

    /// `DestroyOwnedObjects` + `RemoveFromObservingsObservers` + `identity = null`.
    pub fn destroy_player_for<E: EntityStore + ?Sized>(&mut self, c: &mut Connection, store: &mut E) {
        for id in std::mem::take(&mut c.owned) {
            match self.spawned.get(&id).map(|i| i.scene_id) {
                Some(0) => self.destroy(id, store),
                Some(_) => {
                    self.unspawn(id, store);
                }
                None => {}
            }
        }
        for id in std::mem::take(&mut c.observing) {
            if let Some(i) = self.spawned.get_mut(&id) {
                i.observers.retain(|o| *o != c.id);
            }
        }
        c.identity = None;
    }

    // ---- per-frame -----------------------------------------------------------------------

    /// `NetworkServer.NetworkLateUpdate`.
    pub fn late_update<E: EntityStore + ?Sized>(&mut self, store: &mut E) {
        let interval = self.send_interval();
        // Mirror's AccurateInterval cuts time into pieces and sends once in each. With as many frames as sends, those that
        // begin right between two pieces fall into the wrong one now and then, and the clients get nothing for two frames.
        let due = self.last_send_time + interval;
        if self.now >= due - (interval * 0.25).min(SEND_SLACK) {
            self.last_send_time = due.max(self.now - interval);
            self.broadcast(store);
            self.net.end_frame();
        }
        self.tick_counter += 1;
        if self.now >= self.tick_start + 1.0 {
            let elapsed = (self.now - self.tick_start) as f32;
            self.actual_tick_rate = (self.tick_counter as f32 / elapsed).round() as i32;
            self.tick_start = self.now;
            self.tick_counter = 0;
        }
    }

    /// `NetworkServer.Broadcast`. Every connection gets the same bytes of an object,
    /// so the changed ones are serialized and packed once, before the connections.
    fn broadcast<E: EntityStore + ?Sized>(&mut self, store: &mut E) {
        let mut ready = Vec::new();
        let ids = self.connection_ids();
        for &id in &ids {
            let Some(c) = self.connections.get(&id) else { continue };
            if self.cfg.disconnect_inactive_connections && !c.is_alive(self.now, self.cfg.disconnect_inactive_timeout) {
                warn!("Disconnecting connection({id}) for inactivity!");
                self.disconnect(id);
            } else if c.is_ready {
                ready.push(id);
            }
        }
        let changes = self.serialize_changes(&ready, store);
        for &id in &ready {
            self.send(id, &TimeSnapshotMessage, UNRELIABLE);
        }
        self.broadcast_changes(&ready, &changes);
        for id in ids {
            self.update_connection(id);
        }
    }

    /// The state messages of the changed objects that a ready connection observes, by net id.
    fn serialize_changes<E: EntityStore + ?Sized>(&mut self, ready: &[ConnId], store: &mut E) -> Vec<Change> {
        let now = self.now;
        let (mut owner_w, mut obs_w) = (NetworkWriter::new(), NetworkWriter::new());
        let mut written = Vec::new();
        let mut changed = std::mem::take(&mut self.changed);
        changed.clear();
        if store.changed(&mut changed) {
            changed.sort_unstable();
        } else {
            changed.clear();
            changed.extend(self.spawned.keys());
        }
        for id in &changed {
            let Some(identity) = self.spawned.get_mut(id) else { continue };
            if !identity.observers.iter().any(|o| ready.binary_search(o).is_ok()) {
                continue;
            }
            owner_w.reset();
            obs_w.reset();
            serialize_server(identity, false, now, store, &mut owner_w, &mut obs_w);
            if owner_w.position() + obs_w.position() != 0 {
                let of = |w: &NetworkWriter| w.as_slice().to_vec();
                written.push((identity.net_id, identity.owner, of(&owner_w), of(&obs_w)));
            }
        }
        self.changed = changed;
        let pack = |net_id, payload: Vec<u8>| {
            let msg = EntityStateMessage { net_id, payload: Some(&payload) };
            if payload.is_empty() { None } else { self.pack(&msg, RELIABLE) }
        };
        written
            .into_iter()
            .map(|(net_id, owner, to_owner, to_observers)| Change {
                net_id,
                owner,
                to_owner: owner.and_then(|_| pack(net_id, to_owner)),
                to_observers: pack(net_id, to_observers),
            })
            .collect()
    }

    /// `NetworkServer.BroadcastToConnection` for all of them at once. Each gets the changes in the same order as from there.
    fn broadcast_changes(&mut self, ready: &[ConnId], changes: &[Change]) {
        let now = self.now;
        for change in changes {
            let Some(observers) = self.spawned.get_mut(&change.net_id).map(|i| std::mem::take(&mut i.observers)) else {
                continue;
            };
            for &conn in observers.iter().filter(|c| ready.binary_search(c).is_ok()) {
                let bytes = if change.owner == Some(conn) { &change.to_owner } else { &change.to_observers };
                let Some(bytes) = bytes else { continue };
                if let Some(b) = self.outgoing(conn, RELIABLE) {
                    b.add_message(bytes, now);
                }
            }
            if let Some(identity) = self.spawned.get_mut(&change.net_id) {
                identity.observers = observers;
            }
        }
    }

    /// `NetworkConnectionToClient.Update`: ping, then flush every batcher to the transport.
    fn update_connection(&mut self, conn: ConnId) {
        let now = self.now;
        let Some(c) = self.connections.get_mut(&conn) else { return };
        if now >= c.last_ping_time + PING_INTERVAL {
            c.last_ping_time = now;
            self.send(conn, &NetworkPingMessage { local_time: now }, UNRELIABLE);
        }
        let Some(c) = self.connections.get_mut(&conn) else { return };
        if c.disconnecting {
            return;
        }
        for (idx, slot) in c.batches.iter_mut().enumerate() {
            if let Some(b) = slot {
                while let Some(batch) = b.next_batch() {
                    #[cfg(feature = "test-support")]
                    if let Some(tap) = &mut self.tap {
                        tap.push((conn, idx as u8, batch.to_vec()));
                        continue;
                    }
                    self.net.send(c.peer, idx as u8, CHANNELS[idx], batch);
                }
            }
        }
    }

    /// Log helper used by callers.
    pub fn debug_state(&self) {
        debug!(connections = self.connections.len(), spawned = self.spawned.len(), "mirror server state");
    }
}

/// `NetworkIdentity.SerializeServer`.
fn serialize_server<E: EntityStore + ?Sized>(
    identity: &mut Identity,
    initial: bool,
    now: f64,
    store: &mut E,
    owner_w: &mut NetworkWriter,
    obs_w: &mut NetworkWriter,
) {
    let net_id = identity.net_id;
    let (mut owner_mask, mut obs_mask) = (0u64, 0u64);
    for (i, meta) in identity.components.iter().enumerate() {
        let dirty = store.has_changes(net_id, i) && now - identity.last_sync[i] >= meta.sync_interval as f64;
        if initial || (!meta.client_to_server && dirty) {
            owner_mask |= bit(i);
        }
        if !meta.owner_only && (initial || dirty) {
            obs_mask |= bit(i);
        }
    }
    if owner_mask != 0 {
        compress_var_uint(owner_w, owner_mask);
    }
    if obs_mask != 0 {
        compress_var_uint(obs_w, obs_mask);
    }
    if owner_mask | obs_mask == 0 {
        return;
    }
    let mut tmp = NetworkWriter::new();
    for i in 0..identity.components.len() {
        let (to_owner, to_obs) = (owner_mask & bit(i) != 0, obs_mask & bit(i) != 0);
        if !(to_owner || to_obs) {
            continue;
        }
        // NetworkBehaviour.Serialize: safety byte = low 8 bits of the body length.
        tmp.reset();
        tmp.write_u8(0);
        if let Err(e) = store.serialize(net_id, i, &mut tmp, initial) {
            error!("OnSerialize failed for: object={} component={i} sceneId={:X}\n\n{e}", identity.name, identity.scene_id);
        }
        let mut bytes = tmp.as_slice().to_vec();
        if bytes.is_empty() {
            bytes.push(0);
        } else {
            bytes[0] = ((bytes.len() - 1) & 0xFF) as u8;
        }
        if to_owner {
            owner_w.write_bytes(&bytes);
        }
        if to_obs {
            obs_w.write_bytes(&bytes);
        }
        if !initial {
            store.clear_changes(net_id, i);
            identity.last_sync[i] = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_sizes() {
        assert_eq!(max_packet_size(DeliveryMethod::Unreliable, 1024), 1023);
        assert_eq!(max_packet_size(DeliveryMethod::Sequenced, 1024), 1020);
        assert_eq!(max_packet_size(DeliveryMethod::ReliableOrdered, 1024), 65535 * 1018);
    }

    #[derive(Default)]
    struct Store(std::collections::BTreeSet<(u32, usize)>);
    impl EntityStore for Store {
        fn has_changes(&self, net_id: u32, component: usize) -> bool {
            self.0.contains(&(net_id, component))
        }
        fn serialize(&mut self, _: u32, component: usize, w: &mut NetworkWriter, _: bool) -> sl_mirror::Result<()> {
            w.write_u8(component as u8 + 7);
            Ok(())
        }
        fn clear_changes(&mut self, net_id: u32, component: usize) {
            self.0.remove(&(net_id, component));
        }
        fn deserialize_client(&mut self, _: u32, _: usize, _: &mut NetworkReader<'_>) -> sl_mirror::Result<()> {
            Ok(())
        }
        fn mark_dirty(&mut self, net_id: u32, component: usize) {
            self.0.insert((net_id, component));
        }
    }
    impl App for Store {}

    #[tokio::test]
    async fn changes_reach_the_owner_and_the_other_observers() {
        let config = sl_netlib::NetConfig { port: 0, bind_v4: std::net::Ipv4Addr::LOCALHOST, bind_v6: None, ..Default::default() };
        let (net, _events) = sl_netlib::NetManager::start(config).await.unwrap();
        let (mut srv, mut store) = (Server::new(net, Default::default()), Store::default());
        for peer in 0..3 {
            srv.on_transport_connected(peer, "127.0.0.1:2222".parse().unwrap(), &mut store);
        }
        let (owner, other, loading) = (1, 2, 3);
        srv.set_client_ready(owner, &mut store);
        srv.set_client_ready(other, &mut store);
        let shared = crate::identity::ComponentMeta::default();
        let private = crate::identity::ComponentMeta { owner_only: true, ..shared };
        let player = srv.spawn(Identity::new(1, 0, vec![shared, private]), Some(owner), &mut store);
        let door = srv.spawn(Identity::new(2, 0, vec![shared]), None, &mut store);
        let mut hidden = Identity::new(3, 0, vec![shared]);
        hidden.visibility = Visibility::ForceHidden;
        let hidden = srv.spawn(hidden, None, &mut store);
        let sent = |srv: &mut Server, store: &mut Store| {
            for c in srv.connections.values_mut() {
                while c.batches[0].as_mut().is_some_and(|b| b.next_batch().is_some()) {}
            }
            let changes = srv.serialize_changes(&[owner, other], store);
            srv.broadcast_changes(&[owner, other], &changes);
            [owner, other, loading].map(|conn| {
                let batches = srv.connections.get_mut(&conn).unwrap().batches[0].as_mut();
                // A batch starts with its timestamp, and each message with its size.
                batches.and_then(|b| b.next_batch()).map(|b| b[8..].to_vec())
            })
        };
        let state = |net_id, payload: &[u8]| {
            let mut w = NetworkWriter::new();
            EntityStateMessage { net_id, payload: Some(payload) }.pack(&mut w).unwrap();
            let mut framed = NetworkWriter::new();
            compress_var_uint(&mut framed, w.position() as u64);
            framed.write_bytes(w.as_slice());
            framed.into_vec()
        };

        assert_eq!(sent(&mut srv, &mut store), [None, None, None]);
        store.0.extend([(player, 0), (player, 1), (hidden, 0)]);
        let expected = [Some(state(player, &[3, 1, 7, 1, 8])), Some(state(player, &[1, 1, 7])), None];
        assert_eq!(sent(&mut srv, &mut store), expected);
        // Nobody sees the hidden one, so it still has to change for its first observer.
        assert_eq!(store.0.iter().copied().collect::<Vec<_>>(), [(hidden, 0)]);

        store.0.extend([(player, 1), (door, 0)]);
        let both = [state(player, &[2, 1, 8]), state(door, &[1, 1, 7])].concat();
        assert_eq!(sent(&mut srv, &mut store), [Some(both), Some(state(door, &[1, 1, 7])), None]);
    }

    #[test]
    fn bit_wraps_like_csharp() {
        assert_eq!(bit(0), 1);
        assert_eq!(bit(31), 0x8000_0000);
        assert_eq!(bit(32), 1);
    }
}
