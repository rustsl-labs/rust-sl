//! The server application: `CustomNetworkManager` callbacks wired to the Mirror runtime.
//! Game subsystems plug in through [`Game`].
use crate::scene::SceneProgress;
use crate::shared::Shared;
use sl_core::{App, ConnId, Connection, EntityStore, Server};
use sl_mirror::{NetworkReader, NetworkWriter};
use std::sync::Arc;
use tracing::info;

use sl_game::Game;

pub struct ServerApp<G: Game> {
    pub game: G,
    pub shared: Arc<Shared>,
    pub scene: SceneProgress,
    /// `disconnect_drop`.
    pub disconnect_drop: bool,
}

impl<G: Game> ServerApp<G> {
    pub fn new(game: G, shared: Arc<Shared>, disconnect_drop: bool) -> Self {
        Self { game, shared, scene: SceneProgress::default(), disconnect_drop }
    }

    pub fn register_handlers(&self, srv: &mut Server) {
        for (id, auth) in self.game.message_ids() {
            srv.register_handler(id, auth);
        }
    }
}

impl<G: Game> EntityStore for ServerApp<G> {
    fn on_spawned(&mut self, identity: &sl_core::Identity) {
        self.game.on_spawned(identity)
    }
    fn changed(&mut self, ids: &mut Vec<u32>) -> bool {
        self.game.changed(ids)
    }
    fn has_changes(&self, n: u32, c: usize) -> bool {
        self.game.has_changes(n, c)
    }
    fn serialize(&mut self, n: u32, c: usize, w: &mut NetworkWriter, initial: bool) -> sl_mirror::Result<()> {
        self.game.serialize(n, c, w, initial)
    }
    fn clear_changes(&mut self, n: u32, c: usize) {
        self.game.clear_changes(n, c)
    }
    fn deserialize_client(&mut self, n: u32, c: usize, r: &mut NetworkReader<'_>) -> sl_mirror::Result<()> {
        self.game.deserialize_client(n, c, r)
    }
    fn mark_dirty(&mut self, n: u32, c: usize) {
        self.game.mark_dirty(n, c)
    }
    fn on_destroyed(&mut self, n: u32) {
        self.game.on_destroyed(n)
    }
}

impl<G: Game> App for ServerApp<G> {
    fn on_connected(&mut self, srv: &mut Server, conn: ConnId) {
        // CustomNetworkManager.ServerOnClientConnected -> ServerSceneProgressSynchronizer.
        self.scene.on_connected(srv, conn);
        self.game.on_connected(srv, conn);
    }

    fn on_disconnected(&mut self, srv: &mut Server, conn: &mut Connection) {
        self.game.on_leaving(srv, conn, self.disconnect_drop);
        self.shared.preauth.real_ip_addresses.remove(&conn.peer);
        srv.destroy_player_for(conn, self);
        info!("connection({}) disconnected", conn.id);
    }

    fn on_add_player(&mut self, srv: &mut Server, conn: ConnId) {
        self.game.on_add_player(srv, conn);
    }

    fn command_requires_authority(&self, hash: u16) -> bool {
        self.game.command_requires_authority(hash)
    }

    fn on_command(&mut self, srv: &mut Server, conn: ConnId, net_id: u32, component: u8, hash: u16, payload: &[u8]) {
        self.game.on_command(srv, conn, net_id, component, hash, payload);
    }

    fn on_message(&mut self, srv: &mut Server, conn: ConnId, id: u16, r: &mut NetworkReader<'_>) -> sl_mirror::Result<()> {
        self.game.on_message(srv, conn, id, r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::idle::IdleMode;
    use sl_game::World;
    use sl_mirror::messages::{AddPlayerMessage, CommandMessage, ReadyMessage};
    use sl_mirror::{Batcher, NetworkMessage};
    use sl_netlib::{NetConfig, NetManager};

    #[tokio::test]
    async fn ready_and_add_player_reach_world_through_mirror() {
        let (net, _events) = NetManager::start(NetConfig {
            bind_v4: std::net::Ipv4Addr::LOCALHOST,
            bind_v6: None,
            port: 0,
            ..Default::default()
        }).await.unwrap();
        let mut srv = Server::new(net.clone(), Default::default());
        let shared = Shared::new(IdleMode::new(false, 0, 0, 1));
        let mut config = sl_config::GameConfig::from_yaml(&Default::default(), &Default::default(), 0);
        config.online_mode = false;
        let world = World::new(config, shared.preauth.clone(), Default::default());
        let mut app = ServerApp::new(world, shared, false);
        app.register_handlers(&mut srv);
        let host = app.game.spawn_host(&mut srv);
        srv.on_transport_connected(0, "127.0.0.1:1000".parse().unwrap(), &mut app);

        let mut batch = Batcher::new(1200);
        let mut w = NetworkWriter::new();
        ReadyMessage.pack(&mut w).unwrap();
        batch.add_message(w.as_slice(), 0.);
        w.reset();
        AddPlayerMessage.pack(&mut w).unwrap();
        batch.add_message(w.as_slice(), 0.);
        srv.on_transport_data(0, batch.pop_batch().unwrap(), &mut app);
        let player = srv.connection(1).unwrap().identity.unwrap();
        assert_eq!(srv.identity(player).unwrap().owner(), Some(1));
        assert!(srv.identity(host).unwrap().is_observed_by(1));
        assert_eq!(app.game.hub_count(), 2);

        w.reset();
        CommandMessage {
            net_id: player,
            component_index: 3,
            function_hash: sl_mirror::rpc::function_hash("System.Void NicknameSync::CmdSetNick(System.String)"),
            payload: Some(&[3, 0, b'J', b'o']),
        }.pack(&mut w).unwrap();
        batch.add_message(w.as_slice(), 0.);
        srv.on_transport_data(0, batch.pop_batch().unwrap(), &mut app);
        w.reset();
        app.serialize(player, 3, &mut w, false).unwrap();
        assert_eq!(&w.as_slice()[16..], &[3, 0, b'J', b'o']);
        w.reset();
        app.serialize(player, 7, &mut w, false).unwrap();
        let mut r = NetworkReader::new(w.as_slice());
        assert_eq!(r.read_u64().unwrap(), 0);
        assert_eq!(r.read_u64().unwrap(), 1);
        assert_eq!(r.read_string().unwrap().unwrap().len(), 128);
        assert!(srv.connection(1).unwrap().is_ready);
        w.reset();
        w.write_u16(sl_mirror::message_id("VoiceChat.VoiceChatPrivacySettings+VcPrivacyMessage"));
        batch.add_message(w.as_slice(), 0.);
        srv.on_transport_data(0, batch.pop_batch().unwrap(), &mut app);
        assert!(!srv.connection(1).unwrap().is_ready);
        srv.on_transport_disconnected(0, &mut app);
        assert_eq!(app.game.hub_count(), 1);
        assert!(srv.identity(player).is_none());
        net.stop();
    }
}
