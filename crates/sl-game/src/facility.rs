//! FinishStartHost spawns serialized Facility identities before the dedicated hub.
use crate::{
    state::*,
    world::{Behaviour, Component},
    World,
};
use serde::Deserialize;
use sl_config::{yaml::parse_comma_separated_string, GameConfig, YamlConfig};
use sl_core::{ComponentMeta, Identity, Server, Visibility, RELIABLE};
use sl_mirror::{sync, NetworkWriter, Result, WireWrite};
use std::sync::OnceLock;

/// SubtitleMessageExtensions.WriteSubtitleMessage for a single part.
pub(crate) fn subtitle(kind: u8, argument: Option<&str>) -> NetworkWriter {
    let mut w = NetworkWriter::new();
    w.write_u16(const { sl_mirror::message_id("Subtitles.SubtitleMessage") });
    w.write_u8(1);
    w.write_bool(argument.is_some());
    if let Some(arg) = argument {
        w.write_string(Some(arg)).expect("short subtitle argument");
    }
    w.write_u8(kind);
    w
}

impl World {
    pub(crate) fn send_authenticated(&self, srv: &mut Server, w: &NetworkWriter) {
        for s in self.sessions.values().filter(|s| s.user.is_some()) {
            srv.send_bytes(s.conn, w.as_slice(), RELIABLE);
        }
    }

    pub(crate) fn facility_broadcast(&self, srv: &mut Server, text: &str, duration: u16) {
        let Some(host) = self.host else { return };
        let mut w = NetworkWriter::new();
        if w.write_string(Some(text)).is_err() {
            return;
        }
        w.write_u16(duration);
        w.write_u8(0);
        let hash = sl_mirror::rpc::function_hash("System.Void Broadcast::RpcAddElement(System.String,System.UInt16,Broadcast/BroadcastFlags)");
        srv.send_rpc(host, 10, hash, w.as_slice(), RELIABLE, true);
    }

    /// StandardDistanceVerification.Default.
    pub(crate) fn verify_facility_interaction(&mut self, srv: &Server, player: u32, point: [f32; 3]) -> bool {
        self.verify_interaction_within(srv, player, point, 2.42)
    }

    /// StandardDistanceVerification.ServerCanInteract.
    pub(crate) fn verify_interaction_within(&mut self, srv: &Server, player: u32, point: [f32; 3], reach: f32) -> bool {
        if self.cuffs_block_interaction(player) || self.has_block(player, crate::blockers::blocked::GENERAL) {
            return false;
        }
        if !self.movement.active(player) || !self.current_role(player).is_some_and(|r| r.role.is_alive()) {
            return false;
        }
        let Some(p) = srv.identity(player) else { return false };
        let d2: f32 = point.into_iter().zip(p.position).map(|(a,b)| (a-b).powi(2)).sum();
        if !d2.is_finite() || d2 > (reach * 1.4).powi(2) {
            return false;
        }
        self.set_movement_effect(player, crate::MovementEffect::Invisible, 0);
        true
    }

}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Object {
    name: String,
    asset_id: u32,
    scene_id: u64,
    server_only: bool,
    visible: u8,
    transform: Transform,
    behaviours: Vec<Meta>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Meta {
    class: String,
    sync_mode: u8,
    sync_direction: u8,
    sync_interval: f32,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Transform {
    local_position: Vec3,
    local_scale: Vec3,
    local_rotation: Rotation,
}
#[derive(Deserialize)]
struct Vec3 {
    x: f32,
    y: f32,
    z: f32,
}
impl Vec3 {
    fn xyz(&self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }
}
#[derive(Deserialize)]
struct Rotation {
    x: f32,
    y: f32,
    z: f32,
    w: f32,
}
fn objects() -> &'static [Object] {
    static OBJECTS: OnceLock<Vec<Object>> = OnceLock::new();
    OBJECTS.get_or_init(|| {
        serde_json::from_str(include_str!("../../../data/scene_objects.json")).unwrap()
    })
}
pub(crate) fn prefab_root(asset: u32) -> ([f32; 3], [f32; 4]) {
    static PREFABS: OnceLock<Vec<Object>> = OnceLock::new();
    let prefabs = PREFABS
        .get_or_init(|| serde_json::from_str(include_str!("../../../data/prefabs.json")).unwrap());
    let t = &prefabs
        .iter()
        .find(|p| p.asset_id == asset)
        .unwrap()
        .transform;
    let q = &t.local_rotation;
    (t.local_position.xyz(), [q.x, q.y, q.z, q.w])
}

fn select_seed(configured: i32) -> i32 {
    if configured > 0 {
        configured
    } else {
        crate::unity_random::stream().int(1, i32::MAX)
    }
}

pub(crate) fn seed_message(seed: i32) -> NetworkWriter {
    let mut w = NetworkWriter::new();
    w.write_u16(sl_mirror::message_id(
        "MapGeneration.SeedSynchronizer+SeedMessage",
    ));
    w.write_i32(seed);
    w
}

#[test]
fn configured_or_random_seed_is_a_single_int() {
    for n in [-1, 0] {
        assert!((1..i32::MAX).contains(&select_seed(n)));
    }
    assert_eq!(select_seed(i32::MAX), i32::MAX);
    assert_eq!(
        &seed_message(select_seed(0x12345678)).as_slice()[2..],
        &[120, 86, 52, 18]
    );
}

struct Tesla;
impl Behaviour for Tesla {}
impl World {
    pub(crate) fn spawn_facility(&mut self, srv: &mut Server) {
        if self.lobby.is_some() {
            return;
        }
        let mut seed = select_seed(self.auth.config.map_seed);
        if let Some(event) = ask!(self, srv, MapGenerating { seed }) {
            seed = event.seed;
        }
        self.seed = Some(seed);
        let message = seed_message(seed);
        for c in srv.connection_ids() {
            srv.send_bytes(c, message.as_slice(), RELIABLE);
        }
        for obj in objects() {
            let meta = obj
                .behaviours
                .iter()
                .map(|m| ComponentMeta {
                    client_to_server: m.sync_direction == 1,
                    owner_only: m.sync_mode == 1,
                    sync_interval: m.sync_interval,
                })
                .collect();
            let mut id = Identity::new(obj.asset_id, obj.scene_id, meta).named(&obj.name);
            let t = &obj.transform;
            id.position = t.local_position.xyz();
            id.scale = t.local_scale.xyz();
            let q = &t.local_rotation;
            id.rotation = [q.x, q.y, q.z, q.w];
            id.server_only = obj.server_only;
            id.visibility = match obj.visible {
                1 => Visibility::ForceHidden,
                2 => Visibility::ForceShown,
                _ => Visibility::Default,
            };
            srv.spawn(id, None, self);
        }
        self.generate_layout(srv, seed);
        tell!(self, srv, MapGenerated { seed });
    }
    pub(crate) fn facility_components(&mut self, id: &Identity) -> Option<Vec<Component>> {
        let obj = objects().iter().find(|o| o.scene_id == id.scene_id)?;
        Some(
            obj.behaviours
                .iter()
                .enumerate()
                .map(|(index, m)| match m.class.as_str() {
                    "GameCore.RoundStart" => {
                        self.lobby = Some(Lobby::new(id.net_id));
                        Component::new(RoundStart::default())
                    }
                    "TeslaGateController" => Component::new(Tesla),
                    "AlphaWarheadController" => {
                        self.warhead = crate::warhead::Controller::new(id.net_id, index, &self.auth.config);
                        Component::new(self.warhead.initial_state())
                    }
                    "RoundSummary" => {
                        self.round.summary = Some(crate::round::RoundSummary::new(
                            id.net_id,
                            index,
                            !self.auth.config.end_round_on_one_player,
                        ));
                        Component::new(Summary::default())
                    }
                    "LightContainmentZoneDecontamination.DecontaminationController" => {
                        self.decon_id = Some((id.net_id, index));
                        Component::new(Decontamination {
                            status: self.auth.config.disable_decontamination.into(),
                            ..Default::default()
                        })
                    }
                    "ServerConfigSynchronizer" => {
                        self.config_sync = Some((id.net_id, index));
                        Component::new(self.scene_config.clone())
                    }
                    "PlayerRoles.PlayableScps.Trackers.LastHumanTracker" => {
                        Component::new(LastHuman::default())
                    }
                    other => panic!("unsupported Facility behaviour {other}"),
                })
                .collect(),
        )
    }
    pub(crate) fn update_lobby(&mut self, srv: &mut Server, dt: f32) {
        let locked = self.round.lobby_lock;
        let (Some(host), Some(mut lobby)) = (self.host, self.lobby.as_mut()) else {
            return;
        };
        if lobby.started {
            return;
        }
        lobby.locked = locked;
        lobby.elapsed += dt;
        while lobby.elapsed >= 1. {
            lobby.elapsed -= 1.;
            if lobby.timer == -1 {
                lobby.started = true;
                self.begin_round(srv, host);
                break;
            }
            let count = self.sessions.values().filter(|s| s.user.is_some()).count() as i32;
            let prev = lobby.timer;
            lobby.tick(count, &self.auth.config);
            let (n, timer) = (lobby.net_id, lobby.timer);
            if timer == -1 {
                // ForceRoundStart -> RoundStart.StartTimer.
                if !self.force_round_start(srv) {
                    // The whole waiting time starts again.
                    if let Some(lobby) = self.lobby.as_mut() {
                        lobby.timer = -2;
                    }
                    self.edit::<RoundStart>(n, 0, 1).timer = -2;
                }
            } else if timer != prev {
                self.edit::<RoundStart>(n, 0, 1).timer = timer;
            }
            lobby = self.lobby.as_mut().unwrap();
        }
    }
}

pub(crate) struct Lobby {
    pub(crate) net_id: u32,
    pub(crate) timer: i16,
    peak: i32,
    elapsed: f32,
    started: bool,
    locked: bool,
}
impl Lobby {
    fn new(net_id: u32) -> Self {
        Self {
            net_id,
            timer: -2,
            peak: 2,
            elapsed: 0.,
            started: false,
            locked: false,
        }
    }
    // CharacterClassManager.Init
    fn tick(&mut self, count: i32, config: &GameConfig) {
        if self.locked || count <= 1 {
            self.timer = -2;
            return;
        }
        let initial = config.lobby_waiting_time;
        if self.timer == -2 {
            self.timer = initial;
        }
        if count > self.peak {
            self.peak = count;
            if self.timer < initial {
                self.timer += 1;
                if self.timer % 5 == 0 && self.timer < initial {
                    self.timer += 1;
                }
            }
        } else {
            self.timer = self.timer.wrapping_sub(1);
        }
        if count >= config.max_players {
            self.timer = -1;
        }
    }
}

#[derive(Clone, PartialEq)]
struct Ammo(u8, u16);
impl WireWrite for Ammo {
    fn write_to(&self, w: &mut NetworkWriter) -> Result<()> {
        w.write_u8(self.0);
        w.write_u16(self.1);
        Ok(())
    }
}
#[derive(Clone, PartialEq)]
struct Template(i32, String, String);
impl Template {
    fn parse(value: String) -> Option<Self> {
        let [duration, reason]: [String; 2] =
            parse_comma_separated_string(&value)?.try_into().ok()?;
        let secs = duration.parse::<i32>().ok().filter(|s| *s >= 0)?;
        let (unit, suffix) = [(31536000, "y"), (86400, "d"), (3600, "h"), (60, "m")]
            .into_iter()
            .find(|(u, _)| secs >= *u)
            .unwrap_or((1, "s"));
        Some(Self(secs / 60, format!("{}{suffix}", secs / unit), reason))
    }
}
impl WireWrite for Template {
    fn write_to(&self, w: &mut NetworkWriter) -> Result<()> {
        w.write_i32(self.0);
        w.write_string(Some(&self.1))?;
        w.write_string(Some(&self.2))
    }
}

#[derive(Clone)]
pub(crate) struct SyncConfig {
    categories: [i8; 10],
    ammo: Vec<Ammo>,
    templates: Vec<Template>,
    pub(crate) flags: u8,
    pub(crate) name: String,
    pub(crate) mode: String,
    pub(crate) url: String,
    pub(crate) token: String,
    /// The lists that are other ones since the last changes went out.
    anew: u64,
}
/// Says that lists changed, in a place no field has.
const LISTS: u64 = 1 << 63;
impl SyncConfig {
    /// Takes the values of another one, and says which are new.
    pub(crate) fn renew(&mut self, next: &Self) -> u64 {
        let lists = [self.categories != next.categories, self.ammo != next.ammo, self.templates != next.templates];
        let fields = [self.flags != next.flags, self.name != next.name, self.templates.is_empty() != next.templates.is_empty(), self.mode != next.mode, self.url != next.url];
        let bits = |all: &[bool]| all.iter().enumerate().map(|(i, &on)| u64::from(on) << i).sum::<u64>();
        let anew = self.anew | bits(&lists);
        *self = Self { anew, ..next.clone() };
        bits(&fields) | if anew == 0 { 0 } else { LISTS }
    }
    pub(crate) fn achievements_enabled(&self) -> bool {
        self.flags & 2 == 0
    }
    pub fn new(game: &GameConfig, roles: &YamlConfig) -> Self {
        let templates = if roles.get_bool("enable_predefined_ban_templates", true) {
            roles
                .get_string_list("PredefinedBanTemplates")
                .into_iter()
                .filter_map(Template::parse)
                .collect()
        } else {
            Vec::new()
        };
        Self {
            anew: 0,
            categories: game.category_limits,
            ammo: [29, 22, 28, 27, 19]
                .into_iter()
                .zip(game.ammo_limits)
                .map(|(id, n)| Ammo(id, n))
                .collect(),
            templates,
            flags: game.friendly_fire.into(),
            name: game.server_name.clone(),
            mode: roles
                .get_string("external_player_lookup_mode", "disabled")
                .trim()
                .to_lowercase(),
            url: roles.get_string("external_player_lookup_url", ""),
            token: roles.get_string("external_player_lookup_token", ""),
        }
    }
}
impl Behaviour for SyncConfig {
    fn serialize_objects(&self, w: &mut NetworkWriter, initial: bool) -> Result<()> {
        /// All of a list, or that it was emptied and filled again. Whoever gets all of it now skips the changes that follow.
        fn list<T: WireWrite + Clone>(w: &mut NetworkWriter, initial: bool, anew: bool, items: &[T]) -> Result<()> {
            if initial {
                return sync::write_snapshot(w, items, if anew { items.len() as u32 + 1 } else { 0 });
            }
            let adds = items.iter().cloned().map(sync::ListOp::Add);
            sync::write_delta(w, &std::iter::once(sync::ListOp::Clear).chain(adds).collect::<Vec<_>>())
        }
        sync::write_sync_objects(w, initial, 3, self.anew, |i, w| {
            let anew = self.anew & 1 << i != 0;
            match i {
                0 => list(w, initial, anew, &self.categories),
                1 => list(w, initial, anew, &self.ammo),
                _ => list(w, initial, anew, &self.templates),
            }
        })
    }
    fn clear(&mut self) {
        self.anew = 0;
    }
    fn serialize(&self, w: &mut NetworkWriter, initial: bool, dirty: u64) -> Result<()> {
        sync::write_sync_vars(w, initial, 31, dirty & !LISTS, |i, w| match i {
            0 => self.flags.write_to(w),
            1 => w.write_string(Some(&self.name)),
            2 => (!self.templates.is_empty()).write_to(w),
            3 => w.write_string(Some(&self.mode)),
            _ => w.write_string(Some(&self.url)),
        })
    }
}
#[test]
fn countdown_resets_on_low_population_and_extends_at_new_peak() {
    let mut l = Lobby::new(1);
    let cfg = GameConfig {
        max_players: 4,
        lobby_waiting_time: 6,
        ..Default::default()
    };
    l.tick(1, &cfg);
    assert_eq!(l.timer, -2);
    l.tick(2, &cfg);
    l.tick(2, &cfg);
    assert_eq!(l.timer, 4);
    l.tick(3, &cfg);
    assert_eq!(l.timer, 6);
    l.tick(1, &cfg);
    assert_eq!(l.timer, -2);
    l.tick(4, &cfg);
    assert_eq!(l.timer, -1);
}

#[cfg(test)]
#[tokio::test]
async fn scene_precedes_host_and_round_starts_for_ready_clients() {
    use crate::Game;
    use sl_core::EntityStore;
    use sl_netlib::{NetConfig, NetManager};
    let (net, _events) = NetManager::start(NetConfig {
        port: 0,
        bind_v4: std::net::Ipv4Addr::LOCALHOST,
        bind_v6: None,
        ..Default::default()
    })
    .await
    .unwrap();
    let mut srv = Server::new(net.clone(), Default::default());
    let mut w = World::new(
        GameConfig {
            online_mode: false,
            lobby_waiting_time: 2,
            max_players: 5,
            late_join_time: 60.,
            ..Default::default()
        },
        Default::default(),
        Default::default(),
    );
    use crate::unity_random::{stream, UnityRandom, ROUND_STREAM};
    static ROUND: std::sync::LazyLock<std::sync::Mutex<UnityRandom>> =
        std::sync::LazyLock::new(|| std::sync::Mutex::new(UnityRandom::seed(1)));
    ROUND_STREAM.set(Some(&ROUND));
    w.auth.config.map_seed = 1;
    let mut w = w.with_holiday(crate::Holiday::Halloween);
    let host = w.spawn_host(&mut srv);
    assert!(host > 9);
    assert_eq!(w.hub_ids(), [host]);
    for (i, obj) in objects().iter().enumerate() {
        let n = i as u32 + 1;
        let id = srv.identity(n).unwrap();
        assert_eq!(id.scene_id, obj.scene_id);
        assert_eq!(id.asset_id, obj.asset_id);
        assert_eq!(id.position, obj.transform.local_position.xyz());
        assert_eq!(id.components.len(), obj.behaviours.len());
        if n == 5 {
            assert!(id.components.is_empty());
            continue;
        }
        let mut buf = NetworkWriter::new();
        w.serialize(n, 0, &mut buf, true).unwrap();
        if n == 7 {
            let mut r = sl_mirror::NetworkReader::new(buf.as_slice());
            assert_eq!(r.read_u32().unwrap(), 10);
            assert_eq!(
                r.read_bytes(10).unwrap(),
                [127, 3, 3, 255, 1, 2, 2, 255, 127, 255]
            );
            assert_eq!(r.read_u32().unwrap(), 0);
            assert_eq!(r.read_u32().unwrap(), 5);
            assert_eq!(r.read_bytes(3).unwrap(), [29, 40, 0]);
        } else {
            let mut expected = vec![0; [10, 0, 16, 8, 0, 3, 0, 5][i]];
            if n == 1 {
                expected[..2].copy_from_slice(&(-2i16).to_le_bytes());
            }
            assert_eq!(buf.as_slice(), expected);
        }
    }
    for peer in 0..2 {
        srv.on_transport_connected(peer, "127.0.0.1:5555".parse().unwrap(), &mut w);
        w.on_add_player(&mut srv, peer + 1);
        w.update(&mut srv, 1.);
        assert_eq!(
            w.edit::<RoundStart>(1, 0, 0).timer,
            if peer == 0 { -2 } else { 1 }
        );
    }
    w.update(&mut srv, 2.);
    assert_eq!(w.edit::<RoundStart>(1, 0, 0).timer, -1);
    let mut delta = NetworkWriter::new();
    w.serialize(1, 0, &mut delta, false).unwrap();
    assert_eq!(&delta.as_slice()[8..16], &3u64.to_le_bytes());
    w.update(&mut srv, 1.);
    assert!(w.edit::<CharacterClassManager>(host, 1, 0).started);
    use crate::roles::{RoleChangeReason, RoleTypeId};
    let initial = [host + 1, host + 2].map(|id| *w.current_role(id).unwrap());
    assert!(initial
        .iter()
        .all(|r| r.reason == RoleChangeReason::RoundStart));
    assert_eq!(
        initial
            .iter()
            .filter(|r| r.role == RoleTypeId::ClassD)
            .count(),
        1
    );
    // Map seed 1 uses one DoorRandomInitialStateExtension roll (HCZ bulk
    // door connector Start), fifteen random chamber destinations and the
    // Locker, ItemDistributor and Scp244Spawner draws. Then one SCP roll, ticket tie, preference and
    // human pick, and 14 grid draws plus group, room and yaw for Class-D.
    assert!(
        initial.iter().any(|r| r.role == RoleTypeId::Scp173),
        "{initial:?}"
    );
    let after_start = stream().state();
    let index = initial
        .iter()
        .position(|r| r.role == RoleTypeId::ClassD)
        .unwrap();
    let id = host + 1 + index as u32;
    let supplied = initial[index];
    w.server_set_role(&mut srv, id, supplied);
    assert_eq!(
        w.current_role(id).unwrap().point.relative,
        supplied.point.relative
    );
    // Cached grid, still consumes group, room and yaw.
    let after_supplied = stream().state();
    assert_eq!(
        (after_start, after_supplied),
        ([960138485, 1043665695, 1161300886, 3278732589], [3278732589, 786242705, 3102105534, 1023907727])
    );
    ROUND_STREAM.set(None);
    for peer in 2..=3 {
        srv.on_transport_connected(peer, "127.0.0.1:5555".parse().unwrap(), &mut w);
        w.on_add_player(&mut srv, peer + 1);
        let id = srv.connection(peer + 1).unwrap().identity.unwrap();
        let role = *w.current_role(id).unwrap();
        assert_eq!(role.reason, RoleChangeReason::LateJoin);
        assert_eq!(
            role.role,
            if peer == 2 {
                RoleTypeId::Scientist
            } else {
                RoleTypeId::Spectator
            }
        );
        let pack = w.role_pack(&srv, id);
        assert_eq!(pack.as_slice()[2], peer as u8 + 2);
        if peer == 2 {
            assert!(role.point.waypoint >= 32);
            let end = pack.as_slice().len();
            assert_eq!(
                &pack.as_slice()[end - 11..end - 8],
                &[6, 255, role.point.waypoint]
            );
        } else {
            assert!(pack.as_slice().ends_with(&[2, 255, 0]));
        }
        w.auth.config.late_join_time = -1.;
    }
    srv.destroy(1, &mut w);
    assert!(w.lobby.is_none());
    w.update(&mut srv, 1.);
    let replacement = srv.spawn(
        Identity::new(
            objects()[0].asset_id,
            objects()[0].scene_id,
            vec![ComponentMeta::default()],
        ),
        None,
        &mut w,
    );
    assert_eq!(w.lobby.as_ref().unwrap().net_id, replacement);
    w.update(&mut srv, 1.);
    assert_eq!(w.edit::<RoundStart>(replacement, 0, 0).timer, 2);
    net.stop();
}
