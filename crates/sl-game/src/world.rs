//! NetworkBehaviour dispatch and lifecycle.
use crate::HashMap;
use crate::{auth::Auth, join::Session, player, wire};
use sl_core::{EntityStore, Identity, Server};
use sl_mirror::{Error, NetworkReader, NetworkWriter, Result};
use std::{
    any::Any,
    collections::VecDeque,
};

pub(crate) trait Behaviour: Any {
    fn serialize_objects(&self, w: &mut NetworkWriter, initial: bool) -> Result<()> {
        if !initial {
            w.write_u64(0);
        }
        Ok(())
    }
    fn serialize(&self, _w: &mut NetworkWriter, _initial: bool, _dirty: u64) -> Result<()> {
        Ok(())
    }
    fn deserialize_client(&mut self, _r: &mut NetworkReader<'_>) -> Result<()> {
        Err(Error::Invalid("server-only component"))
    }
    fn clear(&mut self) {}
    fn handle_command(
        &mut self,
        index: u8,
        hash: u16,
        r: &mut NetworkReader<'_>,
    ) -> Result<wire::Action> {
        wire::decode(index, hash, r)
    }
}

pub(crate) struct Component {
    pub(crate) behaviour: Box<dyn Behaviour>,
    dirty: u64,
}
impl Component {
    pub fn new(b: impl Behaviour) -> Self {
        Self {
            behaviour: Box::new(b),
            dirty: 0,
        }
    }
}

/// The components of every object. Net ids go up by one with each object, so they are the places in a list. It begins with
/// the first object of the round, for the ids go on from round to round.
#[derive(Default)]
struct Entities {
    first: u32,
    of: Vec<Vec<Component>>,
    /// Objects with a dirty component. Those without anymore leave at the next `EntityStore::changed`.
    changed: Vec<u32>,
    /// A bit for each net id in `changed`.
    listed: Vec<u64>,
}
impl Entities {
    #[inline]
    fn get(&self, n: u32) -> Option<&[Component]> {
        self.of.get(self.place(n)).map(Vec::as_slice)
    }
    /// An id from before the round gets a place that no list has.
    #[inline]
    fn place(&self, n: u32) -> usize {
        n.wrapping_sub(self.first) as usize
    }
    #[inline]
    fn component(&mut self, n: u32, c: usize) -> Option<&mut Component> {
        let i = self.place(n);
        self.of.get_mut(i)?.get_mut(c)
    }
    fn insert(&mut self, n: u32, components: Vec<Component>) {
        if self.of.is_empty() {
            self.first = n;
        } else if n < self.first {
            // Reserved before the round by a plugin.
            let more = (self.first - n).div_ceil(64) * 64;
            let more = more.min(self.first);
            self.of.splice(0..0, (0..more).map(|_| Vec::new()));
            self.first -= more;
            self.listed = vec![0; self.of.len().div_ceil(64)];
            for i in 0..self.changed.len() {
                let i = self.place(self.changed[i]);
                self.listed[i / 64] |= 1 << (i % 64);
            }
        }
        let i = self.place(n);
        if i >= self.of.len() {
            self.of.resize_with((i + 1).next_power_of_two(), Vec::new);
            self.listed.resize(self.of.len().div_ceil(64), 0);
        }
        self.of[i] = components;
    }
    fn remove(&mut self, n: u32) -> Vec<Component> {
        let i = self.place(n);
        self.of.get_mut(i).map(std::mem::take).unwrap_or_default()
    }
    fn list(&mut self, n: u32) {
        let i = self.place(n);
        let (word, bit) = (i / 64, 1 << (i % 64));
        if self.listed[word] & bit == 0 {
            self.listed[word] |= bit;
            self.changed.push(n);
        }
    }
    fn changed(&mut self) -> &[u32] {
        let Self { first, of, changed, listed } = self;
        changed.retain(|&n| {
            let i = (n - *first) as usize;
            let dirty = of[i].iter().any(|c| c.dirty != 0);
            if !dirty {
                listed[i / 64] &= !(1 << (i % 64));
            }
            dirty
        });
        changed
    }
}

/// ReferenceHub.Awake allocates an ID independently of Mirror's netId.
#[derive(Default)]
struct PlayerIds {
    next: i32,
    free: VecDeque<i32>,
    assigned: HashMap<u32, i32>,
}
impl PlayerIds {
    fn allocate(&mut self, net_id: u32) -> i32 {
        let id = if self.free.len() >= 16 {
            self.free.pop_front().unwrap()
        } else {
            self.next += 1;
            self.next
        };
        self.assigned.insert(net_id, id);
        id
    }
    fn release(&mut self, net_id: u32) {
        if let Some(id) = self.assigned.remove(&net_id) {
            self.free.push_back(id);
        }
    }
}

pub struct World {
    pub(crate) ticket_path: Option<std::path::PathBuf>,
    pub(crate) human_history: HashMap<String, [crate::roles::RoleTypeId; 5]>,
    pub(crate) assignment: Option<crate::roles::Assignment>,
    pub(crate) holiday: crate::Holiday,
    pub(crate) layout: crate::layout::Layout,
    pub(crate) doors: crate::layout::doors::Doors,
    pub(crate) seed: Option<i32>,
    pub(crate) lobby: Option<crate::facility::Lobby>,
    pub(crate) scene_config: crate::facility::SyncConfig,
    /// `ServerConsole.NewPlayers`.
    pub(crate) new_players: Vec<crate::NewPlayer>,
    /// `ServerConsole.Ip`.
    pub(crate) public_ip: String,
    /// Seconds until `PlayerList._RefreshTitleLoop` runs again.
    pub(crate) title_in: f32,
    /// Identity and component of the ServerConfigSynchronizer.
    pub(crate) config_sync: Option<(u32, usize)>,
    pub(crate) permissions: crate::permissions::Permissions,
    pub(crate) guesses: crate::join::Guesses,
    pub(crate) auth: Auth,
    pub(crate) defined_settings: HashMap<(u8, i32), usize>,
    pub(crate) pending_settings: HashMap<sl_core::ConnId, crate::incoming::Settings>,
    pub(crate) sessions: HashMap<u32, Session>,
    pub(crate) host: Option<u32>,
    pub(crate) pending_start: Vec<u32>,
    pub(crate) fixed_remainder: f64,
    pub(crate) movement: crate::movement::Distributor,
    pub(crate) uptime: f32,
    /// Time.smoothDeltaTime.
    pub(crate) smooth_delta: f32,
    /// The extra health of SCPs when there are more of them than usual (RoleAssigner).
    pub(crate) scp_overflow: Option<f32>,
    pub(crate) deaths: crate::death::Deaths,
    pub(crate) intercom: crate::voice::Intercom,
    pub(crate) landlines: crate::landline::Landlines,
    /// The radios the last packet sounds from.
    pub(crate) radio_sounds: Vec<[f32; 3]>,
    pub(crate) audio_logs: Vec<crate::audio_log::AudioLog>,
    pub(crate) snowpiles: Vec<crate::snowpile::Snowpile>,
    pub(crate) mouse: Option<crate::mouse::Mouse>,
    pub(crate) holidays: crate::holidays::Holidays,
    pub(crate) computers: HashMap<u32, crate::scp079::Computer>,
    pub(crate) rewards079: crate::scp079::Rewards,
    pub(crate) subroutines: crate::subroutines::Subroutines,
    pub(crate) inventory: crate::inventory::Inventories,
    pub(crate) round: crate::round::RoundControl,
    pub(crate) warhead: crate::warhead::Controller,
    pub(crate) outlines: crate::outlines::Outlines,
    pub(crate) lines: crate::join::DrawableLines,
    pub(crate) logs: crate::server_logs::ServerLogs,
    pub(crate) query: crate::query::Query,
    pub(crate) metrics: crate::metrics::Metrics,
    /// CmdBinding.Bindings: key codes and commands.
    pub(crate) bindings: Vec<(i32, String)>,
    pub(crate) achievements: crate::achievements::Achievements,
    pub(crate) afk: crate::afk::Afk,
    /// The static ChaosCarAnimPlayer.LastFrame, kept over round restarts.
    pub(crate) chaos_car_frame: usize,
    /// DebugStatsCrosshair.Enabled.
    pub(crate) accuracy_stats: bool,
    /// Buffer sizes of the LocalAdmin connection, in use and requested.
    pub(crate) tcp_console: Option<[i32; 4]>,
    pub(crate) stripdown: crate::join::Stripdown,
    pub(crate) waves: crate::waves::Manager,
    pub(crate) decon_id: Option<(u32, usize)>,
    pub(crate) decon: crate::decontamination::Controller,
    pub(crate) teslas: crate::tesla::Teslas,
    pub(crate) scp914: Option<crate::scp914::Controller>,
    pub(crate) dummies: crate::dummies::Dummies,
    pub(crate) cassie: crate::cassie::Dispatcher,
    pub(crate) pocket: crate::pocket::Pocket,
    pub(crate) hazards: crate::hazards::Hazards,
    pub(crate) toys: crate::toys::Toys,
    pub(crate) specific: crate::settings::Specific,
    pub(crate) disarmed: crate::disarming::Disarmed,
    pub(crate) friendly_fire: crate::friendly_fire::FriendlyFire,
    pub(crate) plugins: crate::plugins::Plugins,
    ids: PlayerIds,
    entities: Entities,
}
impl World {
    pub fn new(
        config: sl_config::GameConfig,
        preauth: std::sync::Arc<sl_auth::preauth::SharedPreauth>,
        central: std::sync::Arc<sl_auth::keys::CentralKey>,
    ) -> Self {
        crate::unity_random::initialize();
        Self {
            ticket_path: None,
            human_history: HashMap::default(),
            assignment: None,
            holiday: Default::default(),
            layout: Default::default(),
            doors: Default::default(),
            seed: None,
            lobby: None,
            config_sync: None,
            scene_config: crate::facility::SyncConfig::new(&config, &Default::default()),
            public_ip: String::new(),
            new_players: Vec::new(),
            title_in: 0.,
            permissions: crate::permissions::Permissions::load(&Default::default()),
            guesses: Default::default(),
            auth: Auth {
                config,
                preauth,
                central,
                test_central: false,
                moderation: None,
            },
            defined_settings: HashMap::default(),
            pending_settings: HashMap::default(),
            sessions: HashMap::default(),
            host: None,
            pending_start: Vec::new(),
            fixed_remainder: 0.,
            uptime: 0.,
            smooth_delta: 1. / 60.,
            scp_overflow: None,
            deaths: Default::default(),
            inventory: Default::default(),
            intercom: Default::default(),
            landlines: Default::default(),
            radio_sounds: Vec::new(),
            audio_logs: Vec::new(),
            snowpiles: Vec::new(),
            mouse: None,
            holidays: Default::default(),
            computers: Default::default(),
            rewards079: Default::default(),
            subroutines: Default::default(),
            round: Default::default(),
            warhead: Default::default(),
            outlines: Default::default(),
            lines: Default::default(),
            logs: Default::default(),
            query: Default::default(),
            metrics: Default::default(),
            bindings: Vec::new(),
            achievements: Default::default(),
            afk: Default::default(),
            chaos_car_frame: 0,
            accuracy_stats: false,
            tcp_console: None,
            stripdown: Default::default(),
            decon_id: None,
            decon: Default::default(),
            waves: Default::default(),
            teslas: Default::default(),
            scp914: None,
            dummies: Default::default(),
            cassie: Default::default(),
            pocket: Default::default(),
            hazards: Default::default(),
            toys: Default::default(),
            specific: Default::default(),
            disarmed: Default::default(),
            friendly_fire: Default::default(),
            plugins: Default::default(),
            movement: Default::default(),
            ids: PlayerIds::default(),
            entities: Entities::default(),
        }
    }
    pub fn with_ticket_path(mut self, path: std::path::PathBuf) -> Self {
        self.ticket_path = Some(path);
        self
    }
    /// CmdBinding.LoadFile: a `key:command` per line of cmdbinding.txt.
    pub fn with_command_bindings(mut self, file: &str) -> Self {
        let bind = |line: &str| {
            let mut fields = line.split(':');
            Some((fields.next()?.trim().parse().ok()?, fields.next()?.to_owned()))
        };
        self.bindings = file.lines().filter_map(bind).collect();
        self
    }
    pub fn with_tcp_console(mut self, buffers: [i32; 4]) -> Self {
        self.tcp_console = Some(buffers);
        self
    }
    pub fn with_roles(self, config: &sl_config::YamlConfig) -> Self {
        let empty = sl_config::YamlConfig::default();
        self.with_shared_roles(config, &empty, &empty, &empty)
    }
    pub fn with_shared_roles(
        mut self,
        config: &sl_config::YamlConfig,
        sharing: &sl_config::YamlConfig,
        groups: &sl_config::YamlConfig,
        members: &sl_config::YamlConfig,
    ) -> Self {
        self.scene_config = crate::facility::SyncConfig::new(&self.auth.config, config);
        self.permissions =
            crate::permissions::Permissions::shared(config, sharing, groups, members);
        self
    }
    pub fn with_auth_policy(
        mut self,
        test_central: bool,
        moderation: std::sync::Arc<dyn crate::Moderation>,
    ) -> Self {
        self.auth.test_central = test_central;
        self.auth.moderation = Some(moderation);
        self
    }
    pub(crate) fn hub_ids(&self) -> Vec<u32> {
        let mut ids=Vec::new();
        self.fill_hub_ids(&mut ids);
        ids
    }
    pub(crate) fn fill_hub_ids(&self,ids:&mut Vec<u32>) {
        ids.clear();
        ids.extend(self.ids.assigned.keys().copied());
        ids.sort_unstable();
    }
    /// StartHost's local player is never owned by a remote transport peer.
    pub fn spawn_host(&mut self, srv: &mut Server) -> u32 {
        if let Some(id) = self.host {
            return id;
        }
        self.spawn_facility(srv);
        let id = srv.spawn(player::identity(), None, self);
        self.start_host(id);
        id
    }
    /// The facility scene reloaded: a fresh World keeps only process-wide statics
    /// (configuration, permissions, recycled player ids, SCP tickets, persistent
    /// overwatch, server specific settings and the round statics).
    pub(crate) fn reset_round(&mut self) {
        let fresh = World::new(
            self.auth.config.clone(),
            self.auth.preauth.clone(),
            self.auth.central.clone(),
        );
        let mut old = std::mem::replace(self, fresh);
        self.round = old.round.carry();
        self.outlines = old.outlines.carry();
        self.lines = old.lines;
        self.holidays = old.holidays.carry();
        self.logs = old.logs.carry();
        self.query = old.query;
        self.metrics = old.metrics;
        self.bindings = old.bindings;
        self.accuracy_stats = old.accuracy_stats;
        self.ticket_path = old.ticket_path;
        self.human_history = old.human_history;
        self.holiday = old.holiday;
        self.scene_config = old.scene_config;
        self.permissions = old.permissions;
        self.guesses = old.guesses;
        self.auth = old.auth;
        self.defined_settings = old.defined_settings;
        self.pending_settings = old.pending_settings;
        self.uptime = old.uptime;
        self.deaths.overwatch_users = old.deaths.overwatch_users;
        self.ids = old.ids;
        self.specific = old.specific.carry();
        self.plugins = old.plugins.carry();
    }
    pub(crate) fn get<T: Behaviour>(&self, n: u32, index: usize) -> Option<&T> {
        let component = self.entities.get(n)?.get(index)?;
        (&*component.behaviour as &dyn Any).downcast_ref()
    }
    pub(crate) fn edit<T: Behaviour>(&mut self, n: u32, index: usize, bits: u64) -> &mut T {
        if bits != 0 {
            self.entities.list(n);
        }
        let b = self.component(n, index).expect("spawned component");
        b.dirty |= bits;
        (&mut *b.behaviour as &mut dyn Any)
            .downcast_mut()
            .expect("prefab type")
    }
    pub(crate) fn component(&mut self, n: u32, c: usize) -> Result<&mut Component> {
        self.entities.component(n, c).ok_or(Error::Invalid("missing behaviour"))
    }
}
impl EntityStore for World {
    fn on_spawned(&mut self, id: &Identity) {
        if id.scene_id != 0 {
            if let Some(components) = self.facility_components(id) {
                self.entities.insert(id.net_id, components);
            }
        } else if let Some(components) = self.layout.pending.take() {
            if let Some(info) = self.deaths.pending.take() {
                self.deaths.ragdolls.insert(id.net_id, info);
            }
            self.entities.insert(id.net_id, components);
        } else if id.asset_id == player::ASSET_ID {
            if id.owner().is_none() {
                self.host = Some(id.net_id);
            }
            self.pending_start.push(id.net_id);
            let player_id = self.ids.allocate(id.net_id);
            self.entities.insert(id.net_id, player::components());
            let life = self.metrics.next_life();
            self.edit::<crate::roles::PlayerRoleManager>(id.net_id, crate::roles::MANAGER, 0).life = life;
            let range = self.auth.config.player_info_range;
            self.edit::<crate::state::NicknameSync>(id.net_id, 3, 0).range = range;
            let (holiday, protection) = (self.holiday, self.auth.config.spawn_protect_enabled);
            let effects = self.edit::<crate::state::PlayerEffectsController>(id.net_id, 2, 0);
            effects.holiday = holiday;
            effects.protection = protection;
            self.edit::<crate::state::ReferenceHub>(id.net_id, 16, 0).id =
                crate::state::PlayerId(player_id);
            if let Some(nick) = self.dummies.pending.take() {
                self.init_dummy(id.net_id, nick);
            }
        }
    }
    fn changed(&mut self, ids: &mut Vec<u32>) -> bool {
        ids.extend_from_slice(self.entities.changed());
        true
    }
    fn has_changes(&self, n: u32, c: usize) -> bool {
        self.entities.get(n).and_then(|v| v.get(c)).is_some_and(|b| b.dirty != 0)
    }
    fn serialize(&mut self, n: u32, c: usize, w: &mut NetworkWriter, initial: bool) -> Result<()> {
        self.component(n, c)?
            .behaviour
            .serialize_objects(w, initial)?;
        if c == 0 && (initial || self.has_changes(n, c)) {
            if let Some(info) = self.deaths.ragdolls.get(&n) {
                if !initial {
                    w.write_u64(1);
                }
                info.write(w, &|hub| self.player_id(hub));
            }
        }
        let b = self.component(n, c)?;
        b.behaviour.serialize(w, initial, b.dirty)
    }
    fn clear_changes(&mut self, n: u32, c: usize) {
        if let Ok(b) = self.component(n, c) {
            b.dirty = 0;
            b.behaviour.clear();
        }
    }
    fn deserialize_client(&mut self, n: u32, c: usize, r: &mut NetworkReader<'_>) -> Result<()> {
        self.component(n, c)?.behaviour.deserialize_client(r)
    }
    fn mark_dirty(&mut self, n: u32, c: usize) {
        if let Ok(b) = self.component(n, c) {
            b.dirty = u64::MAX;
            self.entities.list(n);
        }
    }
    fn on_destroyed(&mut self, n: u32) {
        self.metrics_left(n);
        if self.host == Some(n) {
            self.host = None;
        }
        if self.round.summary.as_ref().is_some_and(|s| s.net_id == n) {
            self.round.summary = None;
        }
        if self.lobby.as_ref().is_some_and(|l| l.net_id == n) {
            self.lobby = None;
            self.assignment = None;
        }
        self.pending_start.retain(|id| *id != n);
        if self.sessions.remove(&n).is_some() {
            self.reset_subroutines(n);
            self.clear_grip(n);
            if let Some(inv) = self.inventory.users.get(&n) {
                for (serial, _) in inv.items.iter() {
                    self.inventory.radios.remove(&serial);
                }
            }
        }
        self.toy_destroyed(n);
        self.stop_computer(n);
        self.computer_player_removed(n);
        self.landline_left(n);
        self.pocket_left(n);
        self.scp1509_left(n);
        self.scp127_left(n);
        self.lights_left(n);
        self.tape_left(n);
        self.dummy_left(n);
        self.waves.spectators.remove(&n);
        self.forget_outlines(n);
        self.logs.forget(n);
        self.achievements.forget(n);
        self.afk_left(n);
        self.chaos_car_role(n, crate::roles::RoleTypeId::None);
        self.decon.remove(n);
        self.deaths.ragdolls.remove(&n);
        self.deaths.rigs.remove(n);
        self.deaths.units.remove(&n);
        self.movement.remove(n);
        self.reserve_ammo_left(n);
        self.inventory.users.remove(&n);
        self.inventory.pickups.bodies.remove(&n);
        self.ids.release(n);
        self.entities.remove(n);
    }
}
#[test]
fn player_ids_keep_a_queue_of_recent_disconnects() {
    let mut ids = PlayerIds::default();
    for n in 10..26 {
        assert_eq!(ids.allocate(n), (n - 9) as i32);
        ids.release(n);
    }
    assert_eq!(ids.allocate(26), 1);
    assert_eq!(ids.allocate(27), 17);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Nothing;
    impl Behaviour for Nothing {}

    #[test]
    fn a_round_costs_the_same_after_weeks() {
        let one = || vec![Component::new(Nothing)];
        let mut e = Entities::default();
        // The first object of a round after three billion others.
        const START: u32 = 3_000_000_000;
        (0..500).for_each(|i| e.insert(START + i, one()));
        assert_eq!(e.of.len(), 512);
        assert!(e.get(START).is_some_and(|c| c.len() == 1) && e.get(START + 499).is_some_and(|c| c.len() == 1));
        assert!(e.get(START - 1).is_none() && e.get(0).is_none() && e.get(u32::MAX).is_none());
        assert!(e.component(5, 0).is_none() && e.component(START + 7, 1).is_none());
        e.remove(3);
        for n in [START + 499, START, START + 64] {
            e.component(n, 0).unwrap().dirty = 1;
            e.list(n);
            e.list(n);
        }
        assert_eq!(e.changed(), [START + 499, START, START + 64]);
        // A plugin took an id before the round and uses it now.
        e.insert(START - 70, one());
        e.component(START - 70, 0).unwrap().dirty = 1;
        [START - 70, START + 64, START].into_iter().for_each(|n| e.list(n));
        assert_eq!(e.changed(), [START + 499, START, START + 64, START - 70]);
        assert!(e.get(START - 70).is_some_and(|c| c.len() == 1) && e.get(START - 69).is_some_and(<[_]>::is_empty));
        assert!(e.get(START + 499).is_some_and(|c| c.len() == 1));
        e.component(START, 0).unwrap().dirty = 0;
        e.remove(START + 64);
        assert_eq!(e.changed(), [START + 499, START - 70]);
        e.component(START, 0).unwrap().dirty = 2;
        e.list(START);
        assert_eq!(e.changed(), [START + 499, START - 70, START]);
    }
}
