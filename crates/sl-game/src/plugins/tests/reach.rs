//! Events that need more than a player to come up.
use super::*;
use crate::test_support::Store;
use api_types::*;
use sl_auth::bans::BanHandler;

/// Tells the game who left, like the server does.
struct Leaving<'a>(&'a mut World, bool);
impl sl_core::EntityStore for Leaving<'_> {
    fn has_changes(&self, _: u32, _: usize) -> bool {
        false
    }
    fn serialize(&mut self, _: u32, _: usize, _: &mut sl_mirror::NetworkWriter, _: bool) -> sl_mirror::Result<()> {
        Ok(())
    }
    fn clear_changes(&mut self, _: u32, _: usize) {}
    fn deserialize_client(&mut self, _: u32, _: usize, _: &mut sl_mirror::NetworkReader<'_>) -> sl_mirror::Result<()> {
        Ok(())
    }
    fn mark_dirty(&mut self, _: u32, _: usize) {}
}
impl sl_core::App for Leaving<'_> {
    fn on_disconnected(&mut self, srv: &mut Server, conn: &mut sl_core::Connection) {
        crate::Game::on_leaving(self.0, srv, conn, self.1);
    }
}

#[tokio::test]
async fn whoever_leaves_drops_what_they_carry() {
    for (drops, role, left) in [(true, Role::ClassD, 1), (false, Role::ClassD, 0), (true, Role::Spectator, 0)] {
        let mut l = lobby(2).await;
        let id = l.players[0];
        l.set_role(id, role);
        l.plugin(|| {
            Player(id).clear_items();
            Player(id).give_item(ItemType::KeycardO5);
        });
        let cards = |l: &mut Lobby| l.plugin(|| map::pickups().into_iter().filter(|p| p.kind() == ItemType::KeycardO5).count());
        assert_eq!(cards(&mut l), 0);
        l.server.on_transport_disconnected(0, &mut Leaving(&mut l.world, drops));
        assert_eq!(cards(&mut l), left, "{drops} {role:?}");
        l.players.remove(0);
    }
}

#[tokio::test]
async fn who_joins_and_who_leaves() {
    let mut l = lobby(2).await;
    let spy = Spy::new(&mut l);
    assert!(l.world.plugins_ask_who_joins());
    assert_eq!(l.world.may_join(&mut l.server, "1@steam", "192.0.2.1", "BR"), Ok(()));
    spy.on(|e: &mut PlayerPreAuthenticating| {
        if e.country == "BR" {
            e.reason = format!("{} may not", e.user_id);
            e.cancel();
        }
    });
    assert_eq!(l.world.may_join(&mut l.server, "1@steam", "192.0.2.1", "BR"), Err("1@steam may not".into()));
    assert_eq!(l.world.may_join(&mut l.server, "1@steam", "192.0.2.1", "PT"), Ok(()));

    // The second player never got past the login.
    l.world.sessions.get_mut(&l.players[1]).unwrap().user = None;
    for peer in 0..2 {
        l.server.on_transport_disconnected(peer, &mut Leaving(&mut l.world, false));
    }
    let left: Vec<_> = spy.took::<PlayerLeft>().iter().map(|e| e.player).collect();
    assert_eq!(left, [Player(l.players[0])]);
    l.players.clear();
    l.world.stop_plugins(&mut l.server);
    assert_eq!(spy.names().last(), Some(&"ServerShutdown"));
}

#[tokio::test]
async fn bans_are_shown_changed_and_refused() {
    use api_types::server;
    let mut l = lobby(1).await;
    let spy = Spy::new(&mut l);
    let dir = std::env::temp_dir().join(format!("sl-plugin-bans-{}", rand::random::<u64>()));
    l.world.auth.moderation = Some(std::sync::Arc::new(Store(BanHandler::open(&dir).unwrap())));
    let banned = |l: &Lobby| l.world.auth.moderation.as_ref().unwrap().banned("7@steam");
    spy.on(|e: &mut BanIssuing| e.ban.reason = "Rewritten".into());
    l.world.issue_ban(&mut l.server, BanKind::UserId, "7@steam", ("Somebody", "Me"), "Reason", 60).unwrap();
    assert!(banned(&l));
    let issued = spy.took::<BanIssued>();
    assert_eq!((issued[0].ban.reason.as_str(), issued[0].ban.expires - issued[0].ban.issued), ("Rewritten", 60));
    spy.on(|e: &mut BanRevoking| e.cancel());
    l.plugin(|| server::unban(BanKind::UserId, "7@steam"));
    assert!(banned(&l) && spy.took::<BanRevoked>().is_empty());
    spy.on(|_: &mut BanRevoking| {});
    l.plugin(|| server::unban(BanKind::UserId, "7@steam"));
    assert!(!banned(&l));
    let revoked = spy.took::<BanRevoked>();
    assert_eq!((revoked[0].kind, revoked[0].id.as_str()), (BanKind::UserId, "7@steam"));
    std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn ammo_drops_as_plugins_like() {
    let mut l = lobby(1).await;
    let spy = Spy::new(&mut l);
    let a = Player(l.players[0]);
    l.set_role(a.0, Role::NtfSergeant);
    let drop = |l: &mut Lobby, amount: u16| {
        let mut payload = vec![ItemType::Ammo9x19 as u8];
        payload.extend(amount.to_le_bytes());
        l.command(a.0, 19, "System.Void InventorySystem.Inventory::CmdDropAmmo(System.Byte,System.UInt16)", &payload);
        l.plugin(|| a.ammo(ItemType::Ammo9x19))
    };
    l.plugin(|| a.set_ammo(ItemType::Ammo9x19, 40));
    spy.on(|e: &mut PlayerDroppingAmmo| e.cancel());
    assert_eq!(drop(&mut l, 30), 40);
    assert!(spy.took::<PlayerDroppedAmmo>().is_empty());
    spy.on(|e: &mut PlayerDroppingAmmo| e.amount /= 2);
    assert_eq!(drop(&mut l, 30), 25);
    let dropped = spy.took::<PlayerDroppedAmmo>();
    assert_eq!((dropped.len(), dropped[0].amount), (1, 15));
    assert_eq!(l.plugin(|| dropped[0].pickup.kind()), ItemType::Ammo9x19);
}

#[tokio::test]
async fn noclip_can_be_forbidden() {
    let mut l = lobby(1).await;
    let spy = Spy::new(&mut l);
    let a = Player(l.players[0]);
    l.set_role(a.0, Role::Tutorial);
    let press = |l: &mut Lobby| {
        l.receive(a.0, "PlayerRoles.FirstPersonControl.NetworkMessages.FpcNoclipToggleMessage", &[]);
        l.plugin(|| a.is_noclipping())
    };
    assert!(!press(&mut l) && spy.took::<PlayerTogglingNoclip>().is_empty());
    l.plugin(|| a.allow_noclip(true));
    spy.on(|e: &mut PlayerTogglingNoclip| e.cancel());
    assert!(!press(&mut l) && spy.took::<PlayerToggledNoclip>().is_empty());
    spy.on(|_: &mut PlayerTogglingNoclip| {});
    assert!(press(&mut l) && !press(&mut l));
    let toggled: Vec<_> = spy.took::<PlayerToggledNoclip>().iter().map(|e| e.enabled).collect();
    assert_eq!(toggled, [true, false]);
}

#[tokio::test]
async fn waves_come_as_plugins_say() {
    let mut l = lobby(4).await;
    let spy = Spy::new(&mut l);
    l.world.force_round_start(&mut l.server);
    let hubs = l.players.clone();
    let spectate = |l: &mut Lobby| hubs.iter().for_each(|&id| l.set_role(id, Role::Spectator));
    let alive = |l: &mut Lobby| l.plugin(|| hubs.iter().filter(|&&id| Player(id).role() != Role::Spectator).count());
    spectate(&mut l);
    spy.on(|e: &mut WaveRespawning| e.cancel());
    l.world.spawn_wave(&mut l.server, 0);
    assert_eq!((spy.took::<WaveRespawning>()[0].players.len(), alive(&mut l)), (4, 0));
    assert!(spy.took::<WaveRespawned>().is_empty());

    // Whoever is there twice comes once, and nobody comes who is not on the server.
    let two = [hubs[0], hubs[1]].map(Player);
    spy.on(move |e: &mut WaveRespawning| e.players = vec![two[0], two[1], Player(u32::MAX), two[0]]);
    l.world.spawn_wave(&mut l.server, 0);
    assert_eq!(alive(&mut l), 2);
    let respawned = spy.took::<WaveRespawned>();
    assert_eq!((respawned[0].wave, respawned[0].players.as_slice()), (WaveKind::ALL[0], &two[..]));

    // Without anybody to respawn there is nothing to ask.
    hubs.iter().for_each(|&id| l.set_role(id, Role::ClassD));
    spy.names();
    l.world.spawn_wave(&mut l.server, 0);
    assert!(spy.took::<WaveRespawning>().is_empty() && spy.took::<WaveRespawned>().is_empty());
}

/// A plugin takes the number of what it adds at once, here before the first object of the round has one.
#[tokio::test]
async fn what_a_plugin_adds_before_the_map_is_there_appears_on_it() {
    let mut l = lobby(1).await;
    let spy = Spy::new(&mut l);
    let lamp = Rc::new(Cell::new(None));
    let made = lamp.clone();
    spy.on(move |_: &mut MapGenerating| made.set(Some(Toy::light(Color::WHITE, 1., 5., Vec3::new(0., 300., 0.)))));
    l.world.round.restart_pending = true;
    crate::Game::update(&mut l.world, &mut l.server, 0.05);
    let lamp = lamp.take().expect("a new map");
    assert!(l.world.toy(lamp.0).is_some());
    assert_eq!(l.plugin(|| lamp.position()), Vec3::new(0., 300., 0.));
    assert_eq!(l.server.spawned().keys().next(), Some(&lamp.0));
}
