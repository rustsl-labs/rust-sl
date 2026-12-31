//! FpcFromClientMessage, server motor and per-observer FpcPositionMessage deltas.
use crate::{HashMap, HashSet};
use crate::{
    roles::{PlayerRoleManager, RoleTypeId as Role, SpawnPoint, MANAGER},
    stats::StatId,
    state::{PlayerId, ReferenceHub},
    World,
};
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, NetworkReader, NetworkWriter, Result, WireWrite};

const LOOK: u8 = 32;
const POSITION: u8 = 64;
const CUSTOM: u8 = 128;
pub(crate) const POSITIONS: &str = "PlayerRoles.FirstPersonControl.NetworkMessages.FpcPositionMessage";
pub(crate) const OVERRIDE: &str =
    "PlayerRoles.FirstPersonControl.NetworkMessages.FpcPositionOverrideMessage";

pub(crate) struct Input {
    state: u8,
    jump: bool,
    position: Option<(u8, [f32; 3])>,
    look: Option<[u16; 2]>,
}
impl Input {
    pub fn read(r: &mut NetworkReader<'_>) -> Result<Self> {
        let flags = r.read_u8()?;
        let position = if flags & POSITION != 0 {
            let id = r.read_u8()?;
            if id == 0 {
                tracing::debug!(target: "fpc", reason = "null_waypoint", "position rejected");
                None
            } else {
                Some((
                    id,
                    [r.read_i16()?, r.read_i16()?, r.read_i16()?].map(|v| f32::from(v) / 256.),
                ))
            }
        } else {
            None
        };
        let look = if flags & LOOK != 0 {
            Some([r.read_u16()?, r.read_u16()?])
        } else {
            None
        };
        Ok(Self {
            state: flags & 31,
            jump: flags & CUSTOM != 0,
            position,
            look,
        })
    }
}

/// Loads what the bodies of players need.
pub(crate) fn prepare() {
    animator::prepare();
    hitboxes::prepare();
}
mod motor;
mod animator;
pub(crate) mod bodies;
mod grapple;
pub(crate) mod hitboxes;
mod controllers;
mod chaos_car;
mod thirdperson;
pub(crate) use thirdperson::EMOTION;
mod combat;
pub(crate) use combat::Melee;
pub(crate) mod ballistics;
mod scp049;
mod scp096;
mod scp106;
mod scp106_attack;
mod scp1507;
mod scp173;
mod scp939;
pub(crate) mod scp953;
pub(crate) mod ripples;
mod scp3114;
mod cooldowns;
mod dummy;
pub(crate) use scp3114::colored_name;
mod providers;
mod subcontrollers;
#[cfg(test)]
pub(crate) mod replay;
#[cfg(test)]
mod record;
pub use providers::MovementEffect;
pub(crate) use scp173::SOUND_HIT as SCP173_SOUND_HIT;
pub(crate) use scp939::{write_hub, Cloud};
pub(crate) mod visibility;
use motor::Motor;
pub use visibility::VisibilityLinks;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scp096State {
    #[default]
    Calm,
    Distressed,
    Calming,
    Enraged,
    Charging,
    PryingGate,
    /// Docile rage with Scp096AbilityState.TryingNotToCry.
    TryingNotToCry,
}
/// Aggregate of active IMovementSpeedModifier and IStaminaModifier providers.
#[derive(Clone, Copy)]
pub struct MovementModifiers {
    pub speed: f32,
    pub jump: f32,
    pub limit: f32,
    pub sprint: f32,
    pub usage: f32,
    pub regen: f32,
    pub sprint_disabled: bool,
    pub scp096: Scp096State,
    pub stalking: bool,
    pub ghostly: bool,
    pub invisible: bool,
    pub scp1344: bool,
    pub sinkhole_hidden: bool,
    pub focus: f32,
    /// Metal and WhiteCandy.
    pub metal: bool,
    pub ghost_candy: bool,
}
impl Default for MovementModifiers {
    fn default() -> Self {
        Self {
            speed: 1.,
            jump: 1.,
            limit: f32::MAX,
            sprint: 1.,
            usage: 1.,
            regen: 1.,
            sprint_disabled: false,
            scp096: Scp096State::Calm,
            stalking: false,
            ghostly: false,
            invisible: false,
            scp1344: false,
            sinkhole_hidden: false,
            focus: 0.,
            metal: false,
            ghost_candy: false,
        }
    }
}
impl MovementModifiers {
    fn inventory(mut self, inv: &crate::state::Inventory) -> Self {
        // The four SyncVars are zero until Start initializes the inventory.
        if inv.limit != 0. || inv.movement != 0. || inv.sprint != 0. || inv.stamina != 0. {
            self.speed *= inv.movement;
            self.sprint *= inv.sprint;
            self.limit = self.limit.min(inv.limit);
            self.usage *= inv.stamina;
        }
        self
    }
}
fn scp(role: Role) -> bool {
    use Role::*;
    matches!(
        role,
        Scp173
            | Scp106
            | Scp049
            | Scp0492
            | Scp079
            | Scp096
            | Scp939
            | Scp3114
            | Scp953
            | ZombieFlamingo
    )
}

#[derive(Default, Clone, Copy)]
struct Sample {
    waypoint: u8,
    relative: [i16; 3],
    look: [u16; 2],
}
/// Room for the longest `Sample::encode`: an id of eight bytes, the flags, seven bytes of position and four of rotation. All of it
/// is copied, whatever its length, because that takes less than to go by the length.
const ENCODED: usize = 24;
impl Subject {
    /// The id, and what is new since `prev`. Returns the length.
    fn write(&self, out: &mut [u8], prev: Sample) -> usize {
        let (bytes, length) = self.sample.encode(self.player_id, prev, self.state, self.grounded);
        out[..ENCODED].copy_from_slice(&bytes);
        length
    }
}
impl Sample {
    fn encode(self, (id, mut length): ([u8; 8], usize), prev: Self, state: u8, grounded: bool) -> ([u8; ENCODED], usize) {
        let Self { waypoint, relative, look } = self;
        let moved = waypoint != prev.waypoint || relative != prev.relative;
        let rotated = look != prev.look;
        let mut bytes = [0; ENCODED];
        bytes[..8].copy_from_slice(&id);
        bytes[length] = state
            | if moved { POSITION } else { 0 }
            | if rotated { LOOK } else { 0 }
            | if grounded { CUSTOM } else { 0 };
        length += 1;
        if moved {
            let [x, y, z] = relative.map(|axis| u64::from(axis as u16));
            let position = u64::from(waypoint) | x << 8 | y << 24 | z << 40;
            bytes[length..length + 8].copy_from_slice(&position.to_le_bytes());
            length += if waypoint == 0 { 1 } else { 7 };
        }
        if rotated {
            let [across, up] = look.map(u32::from);
            bytes[length..length + 4].copy_from_slice(&(across | up << 16).to_le_bytes());
            length += 4;
        }
        (bytes, length)
    }
    #[cfg(test)]
    fn write(self, w: &mut NetworkWriter, id: ([u8; 8], usize), prev: Self, state: u8, grounded: bool) {
        let (bytes, length) = self.encode(id, prev, state, grounded);
        w.write_bytes(&bytes[..length]);
    }
}
/// What visibility depends on in the receiver, whoever it looks at.
struct Viewer {
    role: Role,
    gameplay: bool,
    origin: [f32; 3],
    surface: bool,
    stamina: f32,
}
/// What the position stream needs of a player, whoever receives it.
struct Subject {
    id: u32,
    /// In `Views`.
    slot: usize,
    /// Only the distance decides who sees it, unless the viewer is special.
    plain: bool,
    scp: bool,
    /// The RecyclablePlayerId on the wire and its length.
    player_id: ([u8; 8], usize),
    /// The state of the motor and whether it stands on something.
    state: u8,
    grounded: bool,
    role: PlayerRoleManager,
    position: [f32; 3],
    /// Speaks on the radio.
    radio: bool,
    global_voice: bool,
    /// Speaks on any channel.
    sending: bool,
    sample: Sample,
}

/// The number of a role in lists that vector instructions go through.
fn number(role: Role) -> u8 {
    role as i8 as u8
}
/// No role has this number.
const UNKNOWN: u8 = 254;
/// What one player last got to know of the other ones, by their slots. A frame looks at the first two of every pair, so they
/// stand close together.
#[derive(Default)]
struct Seen {
    /// Their numbers, or `UNKNOWN`.
    roles: Vec<u8>,
    /// Whether the player is in `sent`.
    shown: Vec<bool>,
    sent: Vec<Sample>,
    /// When an SCP-939 last heard them.
    heard: Vec<Option<f32>>,
    links: Vec<Option<Box<VisibilityLinks>>>,
    /// Whether there are any `links`.
    linked: bool,
}
impl Seen {
    fn resize(&mut self, count: usize) {
        self.roles.resize(count, UNKNOWN);
        self.shown.resize(count, false);
        self.sent.resize(count, Sample::default());
        self.heard.resize(count, None);
        self.links.resize_with(count, || None);
    }
    fn forget(&mut self, slot: usize) {
        self.roles[slot] = UNKNOWN;
        self.shown[slot] = false;
        self.heard[slot] = None;
        self.links[slot] = None;
    }
}
/// Every player's `Seen`. The players have a slot each, because there are a lot of pairs.
#[derive(Default)]
struct Views {
    slots: HashMap<u32, usize>,
    free: Vec<usize>,
    rows: Vec<Seen>,
}
impl Views {
    fn slot(&mut self, id: u32) -> usize {
        if let Some(&slot) = self.slots.get(&id) {
            return slot;
        }
        let slot = self.free.pop().unwrap_or_else(|| {
            self.rows.push(Seen::default());
            let count = self.rows.len();
            self.rows.iter_mut().for_each(|row| row.resize(count));
            count - 1
        });
        self.slots.insert(id, slot);
        slot
    }
    fn links(&mut self, receiver: u32, id: u32) -> &mut VisibilityLinks {
        let (row, slot) = (self.slot(receiver), self.slot(id));
        let row = &mut self.rows[row];
        row.linked = true;
        row.links[slot].get_or_insert_with(Default::default)
    }
    /// Nobody knows anything of a player anymore.
    fn forget(&mut self, id: u32) {
        if let Some(&slot) = self.slots.get(&id) {
            self.rows.iter_mut().for_each(|row| row.forget(slot));
        }
    }
    fn remove(&mut self, id: u32) {
        self.forget(id);
        if let Some(slot) = self.slots.remove(&id) {
            self.clear_row(slot);
            self.free.push(slot);
        }
    }
    fn clear_row(&mut self, row: usize) {
        let count = self.rows.len();
        self.rows[row] = Seen::default();
        self.rows[row].resize(count);
    }
    #[cfg(test)]
    fn clear(&mut self) {
        (0..self.rows.len()).for_each(|row| self.clear_row(row));
    }
    #[cfg(test)]
    fn known(&mut self, receiver: u32, id: u32) -> (Option<Role>, bool) {
        let (row, slot) = (self.slot(receiver), self.slot(id));
        (Role::from_i8(self.rows[row].roles[slot] as i8), self.rows[row].shown[slot])
    }
}
/// Where the subjects are and what else decides whether a viewer has to be told of them. By their slots, so that what a viewer knows
/// lines up with it, and one list for everything, for the sake of vector instructions.
#[derive(Default)]
struct Crowd {
    /// The slots of the subjects in their order.
    slots: Vec<u32>,
    at: [Vec<f32>; 3],
    /// Whoever is not `plain`.
    special: Vec<bool>,
    scp: Vec<bool>,
    /// The number of the role that a player gets to know, without and with access to gameplay data.
    looks: [Vec<u8>; 2],
    /// The squares of the distance and of the difference in height.
    distance: Vec<f32>,
    height: Vec<f32>,
    /// Whether there is anything to do about a subject.
    news: Vec<bool>,
}
impl Crowd {
    /// `count` is the number of slots.
    fn gather(&mut self, subjects: &[Subject], count: usize) {
        self.slots.clear();
        self.slots.extend(subjects.iter().map(|s| s.slot as u32));
        self.at.iter_mut().chain([&mut self.distance, &mut self.height]).for_each(|v| v.resize(count, 0.));
        [&mut self.special, &mut self.scp, &mut self.news].into_iter().for_each(|v| v.resize(count, false));
        self.looks.iter_mut().for_each(|v| v.resize(count, UNKNOWN));
        for subject in subjects {
            let slot = subject.slot;
            for (values, at) in self.at.iter_mut().zip(subject.position) {
                values[slot] = at;
            }
            self.special[slot] = !subject.plain;
            self.scp[slot] = subject.scp;
            for (gameplay, looks) in self.looks.iter_mut().enumerate() {
                looks[slot] = number(subject.role.visible_role(false, gameplay != 0));
            }
        }
    }
    /// How far everybody is from a viewer, and who is or was in sight or looks different from what the viewer `knows`. To say
    /// so of somebody special takes more than that.
    fn look_over(&mut self, viewer: &Viewer, anywhere: bool, hides: bool, range: f32, knows: &Seen) {
        let count = self.news.len();
        let [x, y, z] = self.at.each_ref().map(|v| &v[..count]);
        let (distance, height) = (&mut self.distance[..count], &mut self.height[..count]);
        for i in 0..count {
            height[i] = (y[i] - viewer.origin[1]) * (y[i] - viewer.origin[1]);
            distance[i] = (x[i] - viewer.origin[0]) * (x[i] - viewer.origin[0]) + height[i] + (z[i] - viewer.origin[2]) * (z[i] - viewer.origin[2]);
        }
        let (special, scp, looks) = (&self.special[..count], &self.scp[..count], &self.looks[usize::from(viewer.gameplay)][..count]);
        let (roles, shown) = (&knows.roles[..count], &knows.shown[..count]);
        let news = &mut self.news[..count];
        for i in 0..count {
            let near = anywhere | visibility::near(distance[i], height[i], viewer.surface, visibility::NORMAL, visibility::SURFACE);
            let hidden = !near & hides & !scp[i] & (distance[i] > range * range);
            let looks = if hidden { number(Role::Spectator) } else { looks[i] };
            news[i] = near | special[i] | shown[i] | (looks != roles[i]);
        }
    }
}

/// Receiver, target, controller result. Changes only the position stream.
pub type VisibilityEvent = fn(u32, u32, bool) -> bool;
/// Target, receiver, resolved role and optional bytes before public spawn data.
pub type RoleOverride = fn(u32, u32, Role, &mut NetworkWriter) -> Role;

#[derive(Default)]
pub(crate) struct Distributor {
    appearance: thirdperson::Appearance,
    controllers: HashMap<u32, controllers::Synced>,
    skeletons: HashMap<u32, scp3114::Skeleton>,
    doctors: HashMap<u32, scp049::Doctor>,
    statues: HashMap<u32, scp173::Statue>,
    dogs: HashMap<u32, scp939::Dog>,
    bodies: HashMap<u32, Box<bodies::Body>>,
    /// One-shot animations since the last tick.
    cues: std::sync::Mutex<Vec<bodies::Cue>>,
    strides: HashMap<u32, ripples::Stride>,
    door_ripples: Vec<([f32; 3], f32, u32)>,
    skin_indicators: HashMap<u32, scp3114::Indicators>,
    skin_history: scp3114::History,
    flamingos: HashMap<u32, scp1507::Flamingo>,
    foxes: HashMap<u32, scp953::Fox>,
    subcontrollers: HashMap<u32, subcontrollers::Subcontrollers>,
    den: scp953::Den,
    resurrections: HashMap<u32, u32>,
    dead_zombies: HashSet<u32>,
    pub(crate) permitted: HashSet<u32>,
    motors: HashMap<u32, Motor>,
    views: Views,
    elapsed: f32,
    ids: Vec<u32>,
    subjects: Vec<Subject>,
    crowd: Crowd,
    pub(crate) watchers: Vec<sl_core::ConnId>,
    pub(crate) stat: NetworkWriter,
    pub(crate) stamina: sl_mirror::batching::MessageGroup,
    visibility_event: Option<VisibilityEvent>,
    role_override: Option<RoleOverride>,
    spoofed: NetworkWriter,
    body: Vec<u8>,
    packet: NetworkWriter,
    role_writer: NetworkWriter,
    short: std::cell::RefCell<NetworkWriter>,
    last_human: bool,
}
impl Distributor {
    pub(crate) fn active(&self, id: u32) -> bool {
        self.motors.contains_key(&id)
    }
    pub fn remove(&mut self, id: u32) {
        self.appearance.remove(id);
        self.controllers.remove(&id);
        self.doctors.remove(&id);
        self.statues.remove(&id);
        self.dogs.remove(&id);
        self.bodies.remove(&id);
        self.strides.remove(&id);
        self.skeletons.remove(&id);
        self.skin_indicators.remove(&id);
        self.flamingos.remove(&id);
        self.foxes.remove(&id);
        self.subcontrollers.remove(&id);
        self.den.forget(id);
        self.skin_history.forget(id);
        self.resurrections.remove(&id);
        self.dead_zombies.remove(&id);
        self.permitted.remove(&id);
        self.motors.remove(&id);
        for motor in self.motors.values_mut() {
            motor.rage.remove_target(id);
        }
        self.views.remove(id);
    }
}
fn rotation(yaw: f32) -> [f32; 4] {
    let (s, c) = (yaw.to_radians() * 0.5).sin_cos();
    [0., s, 0., c]
}

impl World {
    pub fn movement_modifiers(&mut self, id: u32) -> Option<&mut MovementModifiers> {
        self.movement.motors.get_mut(&id).map(|m| &mut m.effects)
    }
    pub fn set_movement_locked(&mut self, id: u32, locked: bool) {
        if let Some(m) = self.movement.motors.get_mut(&id) {
            m.locked = locked;
        }
    }
    pub(crate) fn motor_velocity(&self, id: u32) -> [f32; 3] {
        self.movement.motors.get(&id).map_or([0.; 3], |m| m.velocity)
    }
    #[cfg(test)]
    pub(crate) fn set_motor_velocity(&mut self, id: u32, velocity: [f32; 3]) {
        self.movement.motors.get_mut(&id).unwrap().velocity = velocity;
    }
    #[cfg(test)]
    pub(crate) fn set_motor_state(&mut self, id: u32, state: u8) {
        self.movement.motors.get_mut(&id).unwrap().state = state;
    }
    /// FpcMotor.CurrentMovementState (PlayerMovementState).
    pub(crate) fn motor_state(&self, id: u32) -> Option<u8> {
        self.movement.motors.get(&id).map(|m| m.state)
    }
    /// The speed of the last jump, once.
    pub(crate) fn take_jump(&mut self, id: u32) -> Option<f32> {
        self.movement.motors.get_mut(&id)?.jumped.take()
    }
    pub(crate) fn rage_096(&self, id: u32) -> Option<Scp096State> {
        self.movement.motors.get(&id).filter(|_| self.current_role(id).is_some_and(|r| r.role == Role::Scp096)).map(|m| m.effects.scp096)
    }
    /// The slowdown of the passable colliders around a phasing motor.
    pub(crate) fn motor_obstacle(&self, id: u32) -> f32 {
        self.movement.motors.get(&id).map_or(0., |m| m.sinkhole.obstacle)
    }
    /// Takes the shut door leaf the motor last phased into.
    pub(crate) fn motor_shut_leaf(&mut self, id: u32) -> Option<rapier3d::prelude::ColliderHandle> {
        self.movement.motors.get_mut(&id)?.scratch.shut.take()
    }
    /// Center, half height and radius of the CharacterController, its
    /// grounded state and the seconds since the role spawned.
    pub(crate) fn motor_capsule(&self, id: u32) -> Option<(f32, f32, bool, f32)> {
        let m = self.movement.motors.get(&id)?;
        let (half, radius) = m.body();
        Some((half, radius, m.grounded, m.active_time()))
    }
    /// Scp096StateController.AbilityState is Charging.
    pub(crate) fn scp096_charging(&self, id: u32) -> bool {
        self.movement.motors.get(&id).is_some_and(|m| m.effects.scp096 == Scp096State::Charging)
    }
    #[cfg(test)]
    pub(crate) fn set_motor_shut_leaf(&mut self, id: u32, leaf: rapier3d::prelude::ColliderHandle) {
        self.movement.motors.get_mut(&id).unwrap().scratch.shut = Some(leaf);
    }
    #[cfg(test)]
    pub(crate) fn age_motor(&mut self, id: u32, seconds: f32, grounded: bool) {
        self.movement.motors.get_mut(&id).unwrap().age(seconds, grounded);
    }
    pub(crate) fn motor_yaw(&self, id: u32) -> Option<f32> {
        self.movement.motors.get(&id).map(|m| m.yaw(&self.layout))
    }
    pub(crate) fn motor_stalking(&self, id: u32) -> bool {
        self.movement.motors.get(&id).is_some_and(|m| m.effects.stalking)
    }
    pub(crate) fn sinkhole_hidden(&self, id: u32) -> bool {
        self.movement.motors.get(&id).is_some_and(|m| m.effects.sinkhole_hidden)
    }
    /// Scp096TryNotToCryAbility.IsActive doubles the dynamic Hume Shield regeneration.
    pub(crate) fn trying_not_to_cry(&self, id: u32) -> bool {
        self.movement
            .motors
            .get(&id)
            .is_some_and(|m| m.effects.scp096 == Scp096State::TryingNotToCry)
    }
    pub(crate) fn rage_blocks_shield(&self, id: u32) -> bool {
        use Scp096State::*;
        self.movement.motors.get(&id).is_some_and(|m| {
            matches!(m.effects.scp096, Enraged | Charging | PryingGate)
        })
    }
    /// FpcMotor.ServerProcessFall after the Scp106 stalking check.
    pub(crate) fn fall_damage(&mut self, srv: &mut Server, id: u32, damage: f32) -> bool {
        use crate::damage::{translations, DamageHandler};
        let Some(victim) = self.current_role(id).copied() else {
            return false;
        };
        let handler = DamageHandler::universal(damage, translations::FALLDOWN);
        if !self.deal_damage(srv, id, handler) {
            return false;
        }
        // FpcFallDamageMessage falls back to the snapshot once the hub is dead.
        let mut sound = NetworkWriter::new();
        sound.write_u16(message_id(
            "PlayerRoles.FirstPersonControl.NetworkMessages.FpcFallDamageMessage",
        ));
        if self.is_dead(id) {
            crate::state::PlayerId(0).write_to(&mut sound).unwrap();
            victim.point.write_position(&mut sound);
            sound.write_i8(victim.role as i8);
        } else {
            let player = self.player_id(id).unwrap_or(0);
            crate::state::PlayerId(player).write_to(&mut sound).unwrap();
        }
        for s in self.sessions.values().filter(|s| s.user.is_some()) {
            srv.send_bytes(s.conn, sound.as_slice(), RELIABLE);
        }
        true
    }
    /// FpcNoclip.PermitPlayer and UnpermitPlayer.
    pub(crate) fn permit_noclip(&mut self, srv: &mut Server, id: u32, enable: Option<bool>) {
        if enable.unwrap_or(!self.movement.permitted.contains(&id)) {
            self.movement.permitted.insert(id);
            self.game_console(srv, id, "Noclip is now permitted.", "green");
        } else {
            self.movement.permitted.remove(&id);
            self.set_noclip(id, false);
            self.game_console(srv, id, "Noclip permission revoked.", "yellow");
        }
    }
    /// FpcNoclip.IsActive is the AdminFlags noclip bit.
    pub(crate) fn set_noclip(&mut self, id: u32, active: bool) {
        if self.stats(id).is_none() {
            return;
        }
        self.stats_mut(id).set_flag(crate::stats::admin::NOCLIP, active);
        if let Some(m) = self.movement.motors.get_mut(&id) {
            m.noclip = active;
        }
    }
    /// FpcNoclipToggleMessage.ProcessMessage.
    pub(crate) fn toggle_noclip(&mut self, srv: &mut Server, id: u32) {
        if !self.movement.permitted.contains(&id) {
            return;
        }
        if self.movement.motors.contains_key(&id) {
            let active = self
                .stats(id)
                .is_some_and(|s| s.has_flag(crate::stats::admin::NOCLIP));
            let (player, enabled) = (sl_plugin::api::Player(id), !active);
            if allowed!(self, srv, PlayerTogglingNoclip { player, enabled }) {
                self.set_noclip(id, enabled);
                tell!(self, srv, PlayerToggledNoclip { player, enabled });
            }
        } else {
            self.game_console(srv, id, "Noclip is not supported for this class.", "yellow");
        }
    }
    pub(crate) fn reset_movement(
        &mut self,
        srv: &mut Server,
        id: u32,
        role: &mut PlayerRoleManager,
    ) {
        // FpcNoclip.ShutdownModule clears the flag with the old motor.
        if self.movement.motors.remove(&id).is_some() {
            self.set_noclip(id, false);
        }
        self.movement.views.forget(id);
        let Some(settings) = crate::layout::settings(role.role) else {
            return;
        };
        let Some(identity) = srv.identity_mut(id) else {
            return;
        };
        if let Some(position) = self
            .layout
            .absolute(role.point.waypoint, role.point.relative)
        {
            identity.position = position;
        } else if let Some(point) = self.layout.relative(identity.position, role.point.yaw) {
            role.point = point;
        }
        identity.rotation = rotation(self.layout.world_yaw(role.point.waypoint, role.point.yaw));
        let mut motor = Motor::new(settings, role.role, role.point);
        let scale = self.movement.controllers.get(&id).and_then(|values| {
            if let Some(gravity) = values.gravity {
                motor.gravity = controllers::physical_gravity(gravity);
            }
            values.scale
        });
        self.movement.motors.insert(id, motor);
        if let Some(scale) = scale {
            self.set_fpc_scale(srv, id, scale);
        }
    }
    pub(crate) fn live_role(&self, srv: &Server, id: u32) -> PlayerRoleManager {
        let mut role = *self.current_role(id).unwrap();
        if let (Some(motor), Some(identity)) = (self.movement.motors.get(&id), srv.identity(id)) {
            let yaw = motor.yaw(&self.layout);
            role.point = self
                .layout
                .relative(identity.position, yaw)
                .unwrap_or(SpawnPoint { yaw, ..role.point });
            // FpcStandardRoleBase requests GetSyncValues(0) for spawn data.
            role.point.yaw = yaw;
        }
        role
    }
    /// PlayerFollower: `Motor.ReceivedPosition` plus `MouseLook.LookAtDirection` (absolute yaw).
    pub(crate) fn steer_dummy(&mut self, id: u32, position: [f32; 3], yaw: f32) {
        let Some(point) = self.layout.relative(position, yaw) else {
            return;
        };
        if let Some(motor) = self.movement.motors.get_mut(&id) {
            motor.override_position(point);
        }
    }
    pub(crate) fn apply_input(&mut self, id: u32, input: Input) {
        let Some(motor) = self.movement.motors.get_mut(&id) else {
            if input.position.is_some() {
                tracing::debug!(target: "fpc", id, reason = "no_motor", "position rejected");
            }
            return;
        };
        motor.state = if input.state < 4 && motor.speeds[input.state as usize] != 0. {
            input.state
        } else {
            2
        };
        let known = input.position.filter(|&(waypoint, relative)| self.layout.absolute(waypoint, relative).is_some());
        if let Some((waypoint, relative)) = known {
            motor.report(waypoint, relative, input.jump);
        } else {
            motor.jump |= input.jump;
            if let Some((waypoint, relative)) = input.position {
                tracing::debug!(target: "fpc", id, waypoint, ?relative, reason = "unknown_waypoint", "position rejected");
            }
        }
        if let Some(look) = input.look {
            motor.look = look;
        }
    }

    pub(crate) fn update_movement(&mut self, srv: &mut Server, dt: f32) {
        self.update_elevators(srv, dt);
        self.tick_intercom(srv);
        let mut ids = std::mem::take(&mut self.movement.ids);
        self.fill_hub_ids(&mut ids);
        let mut humans = 0;
        for &id in &ids {
            if let Some(role) = self.current_role(id).map(|r| r.role) {
                if role.is_alive() && !scp(role) && !visibility::flamingo(role) && self.movement.active(id) {
                    humans += 1;
                }
            }
        }
        self.movement.last_human = humans == 1;
        self.update_subcontrollers(srv, dt);
        for &id in &ids {
            if self.edit::<crate::state::PlayerEffectsController>(id, 2, 0).tick_durations(dt) {
                self.edit::<crate::state::PlayerEffectsController>(id, 2, 1);
            }
            self.tick_radio(srv, id, dt);
            self.tick_cardiac(srv, id, dt);
            self.tick_concussion(id, dt);
            self.tick_corpse(srv, id);
            let point = self.current_role(id).map(|role| role.point);
            match self.current_role(id).map(|r| r.role) {
                Some(Role::Scp3114) => self.tick_skeleton(srv, id, dt),
                Some(Role::Scp079) => self.tick_computer(srv, id, dt),
                Some(Role::Scp049) => self.tick_doctor(srv, id),
                Some(Role::Scp0492) => self.tick_bloodlust(srv, id, dt, &ids),
                Some(Role::Scp096) => self.tick_096(srv, id, dt, &ids),
                Some(Role::Scp106) => self.tick_106(srv, id, dt),
                Some(Role::Scp173) => self.tick_173(srv, id, &ids),
                Some(Role::Scp953) => self.tick_953(srv, id, dt, &ids),
                Some(role) if visibility::flamingo(role) => self.tick_1507(srv, id, dt, &ids),
                Some(Role::Scp939) => {
                    self.tick_939(srv, id, dt);
                    self.tick_mimic_point(srv, id);
                }
                _ => {}
            }
            let Some(m) = self.movement.motors.get(&id) else {
                continue;
            };
            let mut modifiers = m
                .effects
                .inventory(self.get::<crate::state::Inventory>(id, 19).unwrap());
            modifiers.sprint_disabled |= m.inventory_sprint_lock;
            let disguise = self.current_role(id).and_then(|r| r.disguise);
            let mut stamina = self.stats(id).map_or(1., |s| s.cur(StatId::Stamina));
            let modifiers = self
                .get::<crate::state::PlayerEffectsController>(id, 2)
                .unwrap()
                .movement(modifiers, stamina);
            let mut modifiers = MovementModifiers { speed: modifiers.speed * self.hypothermia_speed(id), ..modifiers };
            if self.caught_by_pinata(id) {
                (modifiers.speed, modifiers.limit) = (0., 0.);
            }
            self.leap_through_glass(srv, id, dt);
            let Some(motor) = self.movement.motors.get_mut(&id) else {
                continue;
            };
            let Some(identity) = srv.identity_mut(id) else {
                continue;
            };
            if let Some(point) = point.filter(|p| p.waypoint < 32) {
                if let Some(chamber) = self.layout.elevator(point.waypoint) {
                    chamber.carry(&mut identity.position);
                }
            }
            motor.modifiers = modifiers;
            motor.apply_disguise(disguise);
            let frame_time = dt.min(motor::MAX_FRAME_TIME);
            motor.update_stamina(&self.auth.config, frame_time, &mut stamina);
            let before = identity.position;
            let correction = motor.advance(&self.layout, &mut identity.position, dt, id);
            // Unity ignores a position that isn't finite, which extreme gravity or scale lead to.
            if identity.position.iter().any(|v| !v.is_finite()) {
                identity.position = before;
            }
            motor.velocity = if frame_time > 0. && !motor.noclip {
                std::array::from_fn(|i| (identity.position[i] - before[i]) / frame_time)
            } else {
                [0.; 3]
            };
            let yaw = motor.yaw(&self.layout);
            let landing = motor.landing_damage.take();
            identity.rotation = rotation(yaw);
            let position = identity.position;
            let now = srv.local_time();
            if self.stats(id).is_some() {
                self.stats_mut(id).set(StatId::Stamina, stamina, now);
            }
            if self.movement.foxes.contains_key(&id) {
                self.fox_moved(srv, id);
            }
            if let Some(point) = self.layout.relative(position, yaw) {
                self.edit::<PlayerRoleManager>(id, MANAGER, 0).point = point;
                if let Some((resolved, reason)) = correction {
                    self.send_position_override(srv, id, resolved, reason);
                }
                if let Some(damage) = landing.filter(|_| !modifiers.stalking) {
                    self.fall_damage(srv, id, damage);
                }
            }
        }
        self.update_simulators(srv);
        for &id in &ids {
            if self.movement.flamingos.contains_key(&id) {
                self.update_flamingo_model(srv, id, dt);
            }
            if self.movement.foxes.contains_key(&id) {
                self.update_fox_model(srv, id, dt);
            }
        }
        self.update_bodies(srv, &ids, dt);
        self.update_grapples(srv, dt);
        self.update_grappled_bodies(srv);
        if self.movement.dogs.is_empty() {
            self.movement.strides.clear();
            self.movement.door_ripples.clear();
        } else {
            self.door_ripples(srv);
            for &id in &ids {
                self.tick_footsteps(srv, id, dt);
            }
            let enemies = self.surface_enemies(srv, &ids);
            for &id in &ids {
                if self.movement.dogs.contains_key(&id) && !enemies.is_empty() {
                    self.tick_surface_ripples(srv, id, &enemies);
                }
            }
        }
        self.update_hazards(srv, &ids, dt);
        self.update_clouds(srv, &ids, dt);
        self.update_spawn_sequences(srv, &ids);
        self.update_helicopter(srv, dt);
        for &id in &ids {
            if self.motor_stalking(id) {
                self.sync_stalk_visibility(srv, id, &ids);
            }
        }
        self.update_firearms(srv, &ids, dt);
        self.update_throwables(srv, &ids, dt);
        self.update_searches(srv, &ids);
        self.update_pickups(srv, dt);
        self.update_pickup_ripples(srv);
        self.update_projectiles(srv);
        self.spawn_for_opened_doors(srv);
        self.update_lockers(srv, dt);
        self.update_usables(srv, dt);
        self.update_inventories(srv, &ids);
        self.tick_spawn_protection(srv);
        // PlayerStats.Update for every hub after the motors moved.
        self.update_stats(srv, &ids, dt);
        self.movement.elapsed += dt;
        let interval = 1. / f32::from(self.auth.config.server_tickrate.clamp(10, 60));
        if self.movement.elapsed < interval {
            self.movement.ids = ids;
            return;
        }
        self.movement.elapsed -= interval;
        let mut subjects = std::mem::take(&mut self.movement.subjects);
        subjects.clear();
        for &id in &ids {
            let slot = self.movement.views.slot(id);
            subjects.extend(self.subject(srv, id, slot));
        }
        self.movement.crowd.gather(&subjects, self.movement.views.rows.len());
        for &id in &ids {
            let Some(receiver) = self.sessions.get(&id).filter(|s| s.user.is_some() && !s.dummy) else {
                continue;
            };
            let conn = receiver.conn;
            let bytes = self.positions(srv, id, &subjects, ids.len());
            srv.send_bytes(conn, bytes.as_slice(), RELIABLE);
            self.movement.packet = bytes;
        }
        self.movement.subjects = subjects;
        self.movement.ids = ids;
    }

    pub fn set_visibility_event(&mut self, event: Option<VisibilityEvent>) {
        self.movement.visibility_event = event;
    }
    pub fn set_role_override(&mut self, event: Option<RoleOverride>) {
        self.movement.role_override = event;
    }
    pub(crate) fn cache_role(&mut self, receiver: u32, id: u32, role: Role) -> bool {
        let views = &mut self.movement.views;
        let (row, slot) = (views.slot(receiver), views.slot(id));
        std::mem::replace(&mut views.rows[row].roles[slot], number(role)) != number(role)
    }
    /// ValidateVisibility without changing the receiver's cached disclosure.
    pub(crate) fn validate_visibility(&mut self, srv: &Server, receiver: u32, id: u32) -> (bool, bool) {
        let slot = self.movement.views.slot(id);
        match self.subject(srv, id, slot).filter(|_| receiver != id) {
            Some(subject) => self.validate(srv, receiver, &self.viewer(srv, receiver), &subject),
            None => (true, false),
        }
    }
    fn viewer(&self, srv: &Server, id: u32) -> Viewer {
        let position = srv.identity(id).unwrap().position;
        Viewer {
            role: self.current_role(id).unwrap().role,
            gameplay: self.gameplay_data(id),
            origin: self.camera_position(id).unwrap_or(position),
            surface: self.layout.surface(position),
            stamina: self.stats(id).map_or(1., |s| s.cur(StatId::Stamina)),
        }
    }
    fn gameplay_data(&self, id: u32) -> bool {
        self.sessions[&id].permissions & 0x800 != 0
    }
    /// None unless the player has a first person role.
    fn subject(&self, srv: &Server, id: u32, slot: usize) -> Option<Subject> {
        let motor = self.movement.motors.get(&id)?;
        let role = *self.current_role(id).unwrap();
        let now = srv.local_time();
        let voice = self.sessions.get(&id).map(|s| &s.voice);
        let radio = voice.is_some_and(|v| v.speaking(now, 2));
        let global_voice = voice.is_some_and(|v| v.broadcasting(now));
        let hidden = role.role == Role::Scp106 && motor.modifiers.sinkhole_hidden;
        let mut w = std::mem::take(&mut *self.movement.short.borrow_mut());
        w.reset();
        PlayerId(self.get::<ReferenceHub>(id, 16).unwrap().id.0).write_to(&mut w).unwrap();
        let mut player_id = ([0; 8], w.position().min(8));
        player_id.0[..player_id.1].copy_from_slice(&w.as_slice()[..player_id.1]);
        *self.movement.short.borrow_mut() = w;
        Some(Subject {
            id,
            slot,
            plain: !(radio || global_voice || hidden || motor.modifiers.invisible)
                && role.role != Role::Scp096
                && !visibility::flamingo(role.role)
                && !self.has_outlines(id),
            scp: scp(role.role),
            player_id,
            state: motor.state,
            grounded: motor.grounded && !motor.noclip,
            role,
            position: srv.identity(id).unwrap().position,
            radio,
            global_voice,
            sending: voice.is_some_and(|v| v.sending(now)),
            sample: Sample {
                waypoint: role.point.waypoint,
                relative: role.point.relative.map(|x| (x * 256.) as i16),
                look: [role.point.horizontal(), motor.look[1]],
            },
        })
    }
    fn validate(&mut self, srv: &Server, receiver: u32, viewer: &Viewer, subject: &Subject) -> (bool, bool) {
        let &Subject { id, slot, role: PlayerRoleManager { role, .. }, position: pos, .. } = subject;
        let origin = viewer.origin;
        let distance = pos
            .into_iter()
            .zip(origin)
            .map(|(x, y)| (x - y).powi(2))
            .sum::<f32>();
        let query = visibility::Query {
            viewer: viewer.role,
            target: role,
            distance,
            surface: viewer.surface,
            gameplay: viewer.gameplay,
            height: (pos[1] - origin[1]).powi(2),
            now: self.uptime,
            last_human: self.movement.last_human,
        };
        let motor = &self.movement.motors[&id];
        let viewer_motor = self.movement.motors.get(&receiver);
        let sinkhole_visible = role == Role::Scp106 && motor.modifiers.sinkhole_hidden
            && self.visible_from_sinkhole(receiver, motor, pos);
        let radio = subject.radio && self.radio_link(srv, id, receiver);
        let landline = self.landlines.connected(receiver, id);
        // Scp939VisibilityController.BaseRangeForPlayer.
        let sound_range = if viewer.role == Role::Scp939 {
            let speaking = role.is_human() && subject.sending;
            self.sound_emission_range(id).max(if speaking { crate::voice::PROXIMITY_RANGE } else { 0. })
        } else {
            0.
        };
        let outlined = self.sees_outline(receiver, id);
        let row = self.movement.views.slot(receiver);
        let seen = &mut self.movement.views.rows[row];
        let mut links = seen.links[slot].as_deref().copied().unwrap_or_default();
        links.radio |= radio;
        links.global_voice |= subject.global_voice;
        links.landline |= landline;
        links.detonated |= self.warhead.detonated;
        links.outline |= outlined;
        links.rage_target |= viewer_motor.is_some_and(|m| m.rage.has_target(id));
        links.sinkhole_visible |= sinkhole_visible;
        if viewer.role == Role::Scp939 {
            links.sound_range = sound_range;
        }
        let validated = query.visible(viewer_motor, viewer.stamina, motor, links, &mut seen.heard[slot]);
        (validated, query.hide_role(validated, links))
    }
    /// The role `receiver` gets to know of a player and whether it is news.
    fn resolve_role(&mut self, receiver: u32, id: u32, role: &PlayerRoleManager, gameplay: bool, hidden: bool) -> (Role, bool) {
        let mut resolved = role.visible_role(id == receiver, gameplay);
        if hidden {
            resolved = Role::Spectator;
        }
        self.movement.spoofed.reset();
        if let Some(f) = self.movement.role_override {
            resolved = f(id, receiver, resolved, &mut self.movement.spoofed);
        }
        (resolved, self.cache_role(receiver, id, resolved))
    }
    pub(crate) fn initial_role(
        &mut self,
        srv: &mut Server,
        receiver: u32,
        id: u32,
        role: PlayerRoleManager,
    ) {
        let (_, hidden) = self.validate_visibility(srv, receiver, id);
        let current = *self.current_role(id).unwrap();
        let (resolved, _) = self.resolve_role(receiver, id, &current, self.gameplay_data(receiver), hidden);
        self.send_resolved(srv, receiver, id, role, resolved);
        if resolved == role.role {
            let conn = self.sessions[&receiver].conn;
            self.sync_953(srv, id, "Scp953DisguiseController", crate::subroutines::Recipients::Conn(conn));
            self.sync_camera(srv, id, self.sessions[&receiver].conn);
            self.sync_skeleton(
                srv,
                id,
                crate::subroutines::Recipients::Conn(self.sessions[&receiver].conn),
            );
        }
    }
    fn send_resolved(
        &mut self,
        srv: &mut Server,
        receiver: u32,
        id: u32,
        role: PlayerRoleManager,
        resolved: Role,
    ) {
        let conn = self.sessions[&receiver].conn;
        let screen = (id == receiver && role.role == Role::Spectator && resolved == Role::Spectator)
            .then(|| self.take_death_screen(id))
            .flatten();
        let w = &mut self.movement.role_writer;
        w.reset();
        w.write_u16(const { message_id("PlayerRoles.RoleSyncInfo") });
        w.write_u32(id);
        w.write_i8(resolved as i8);
        match screen {
            // SpectatorRole.WritePrivateSpawnData writes the handler's death screen once.
            Some(screen) => {
                w.write_u8(role.flags);
                w.write_bytes(self.movement.spoofed.as_slice());
                w.write_bytes(&screen);
            }
            // Somebody hidden looks like somebody dead.
            None if id != receiver && matches!(resolved, Role::Spectator | Role::Overwatch) => w.write_bytes(self.movement.spoofed.as_slice()),
            None => role.write_spawn_data(w, id == receiver, self.movement.spoofed.as_slice()),
        }
        srv.send_bytes(conn, w.as_slice(), RELIABLE);
    }
    /// FpcServerPositionDistributor.SendRole follows a newly disclosed role
    /// with the current RPC from each subroutine in prefab order.
    fn disclose_subroutines(&self, srv: &mut Server, id: u32, role: Role, conn: sl_core::ConnId) {
        use crate::subroutines::Recipients;
        let Some(template) = crate::templates::template(role, self.holiday) else {
            return;
        };
        for (index, class) in template.subroutines.iter().enumerate() {
            let audience = Recipients::Conn(conn);
            match role {
                Role::Scp3114 if class == "Scp3114Identity" => {
                    self.sync_skeleton(srv, id, audience)
                }
                Role::Scp3114 if class == "Scp3114Indicators" => {
                    self.sync_skin_indicators(srv, id, audience)
                }
                Role::Scp096 => self.server_send_rpc(srv, id, class, audience, |w| {
                    self.write_096(id, (index + 1) as u8, w)
                }),
                Role::Scp049 | Role::Scp0492 => self.disclose_049(srv, id, class, audience),
                Role::Scp106 => self.disclose_106(srv, id, class, audience),
                Role::Scp173 => self.disclose_173(srv, id, class, audience),
                Role::Scp939 => self.disclose_939(srv, id, class, audience),
                role if visibility::flamingo(role) => self.disclose_1507(srv, id, class, audience),
                Role::Scp953 => self.disclose_953(srv, id, class, audience),
                _ => {}
            }
        }
    }
    #[cfg(test)]
    pub(crate) fn position_message(
        &mut self,
        srv: &mut Server,
        receiver: u32,
        ids: &[u32],
    ) -> NetworkWriter {
        let mut subjects = Vec::new();
        for &id in ids {
            let slot = self.movement.views.slot(id);
            subjects.extend(self.subject(srv, id, slot));
        }
        self.movement.crowd.gather(&subjects, self.movement.views.rows.len());
        self.positions(srv, receiver, &subjects, ids.len())
    }
    /// FpcServerPositionDistributor.WriteAll among `hubs` players.
    fn positions(&mut self, srv: &mut Server, receiver: u32, subjects: &[Subject], hubs: usize) -> NetworkWriter {
        let viewer = self.viewer(srv, receiver);
        let row = self.movement.views.slot(receiver);
        let mut count = 0;
        let mut body = std::mem::take(&mut self.movement.body);
        let mut end = 0;
        if body.len() < subjects.len() * ENCODED {
            body.resize(subjects.len() * ENCODED, 0);
        }
        let motor = self.movement.motors.get(&receiver);
        let anywhere = motor.is_none();
        // Whoever is not special sees whoever is not special by the distance alone: `Query::visible` and `hide_role`.
        let plain = !matches!(viewer.role, Role::Scp939 | Role::Scp096 | Role::Scp0492)
            && !visibility::flamingo(viewer.role)
            && motor.is_none_or(|m| !m.modifiers.scp1344)
            && self.landlines.idle()
            && !self.movement.views.rows[row].linked
            && self.movement.visibility_event.is_none()
            && self.movement.role_override.is_none();
        let range = if scp(viewer.role) { visibility::HIDE_FROM_SCP } else { visibility::HIDE_FROM_HUMAN };
        let hides = !viewer.gameplay && viewer.role != Role::Spectator;
        let mut crowd = std::mem::take(&mut self.movement.crowd);
        let known = &self.movement.views.rows[row];
        crowd.look_over(&viewer, anywhere, hides, range, known);
        for (subject, &slot) in subjects.iter().zip(&crowd.slots) {
            let slot = slot as usize;
            if plain && !crowd.news[slot] {
                continue;
            }
            let id = subject.id;
            if id == receiver || Some(id) == self.host {
                continue;
            }
            let role = &subject.role;
            let (visible, resolved, changed) = if plain && subject.plain {
                let (distance, height) = (crowd.distance[slot], crowd.height[slot]);
                let visible = anywhere || visibility::near(distance, height, viewer.surface, visibility::NORMAL, visibility::SURFACE);
                let hidden = !visible && hides && !subject.scp && distance > range * range;
                let resolved = if hidden { Role::Spectator } else { role.visible_role(false, viewer.gameplay) };
                let known = &mut self.movement.views.rows[row].roles[slot];
                let changed = *known != number(resolved);
                if changed {
                    *known = number(resolved);
                    self.movement.spoofed.reset();
                }
                (visible, resolved, changed)
            } else {
                let (validated, hidden) = self.validate(srv, receiver, &viewer, subject);
                let visible = self.movement.visibility_event.map_or(validated, |f| f(receiver, id, validated));
                let (resolved, changed) = self.resolve_role(receiver, id, role, viewer.gameplay, hidden);
                (visible, resolved, changed)
            };
            let seen = &mut self.movement.views.rows[row];
            let shown = &mut seen.shown[slot];
            if visible {
                count += 1;
                let prev = std::mem::replace(&mut seen.sent[slot], subject.sample);
                end += subject.write(&mut body[end..], if *shown { prev } else { Sample::default() });
                *shown = true;
            } else if *shown {
                *shown = false;
            }
            if changed {
                let wire_role = if resolved == Role::Spectator
                    && hubs >= 6
                    && crate::unity_random::stream().int(0, 500) >= 250
                {
                    Role::Overwatch
                } else {
                    resolved
                };
                self.send_resolved(srv, receiver, id, self.live_role(srv, id), wire_role);
                if resolved == role.role {
                    self.disclose_subroutines(srv, id, role.role, self.sessions[&receiver].conn);
                }
            }
        }
        self.movement.crowd = crowd;
        let mut w = std::mem::take(&mut self.movement.packet);
        w.reset();
        w.write_u16(const { message_id(POSITIONS) });
        w.write_u16(count);
        w.write_bytes(&body[..end]);
        self.movement.body = body;
        w
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::Game;
    use sl_netlib::{NetConfig, NetManager};

    pub(crate) fn outgoing(srv: &mut Server, conn: sl_core::ConnId, name: &str) -> Vec<Vec<u8>> {
        let mut messages = Vec::new();
        while let Some(batch) = srv.pop_outgoing(conn, RELIABLE) {
            let mut reader = sl_mirror::Unbatcher::new();
            reader.add_batch(&batch).unwrap();
            while let Some((bytes, _)) = reader.get_next_message().unwrap() {
                if bytes.starts_with(&message_id(name).to_le_bytes()) {
                    messages.push(bytes.to_vec());
                }
            }
        }
        messages
    }

    #[test]
    fn relative_position_uses_signed_truncated_offsets_and_a_null_waypoint_has_no_payload() {
        let mut w = NetworkWriter::new();
        w.write_u8(POSITION | LOOK | 2);
        SpawnPoint {
            waypoint: 201,
            relative: [-128., -1.007, 127.999],
            yaw: 0.,
        }
        .write_position(&mut w);
        w.write_u16(32768);
        w.write_u16(65535);
        assert_eq!(&w.as_slice()[1..8], &[201, 0, 128, 255, 254, 255, 127]);
        let input = Input::read(&mut NetworkReader::new(w.as_slice())).unwrap();
        assert_eq!(
            input.position,
            Some((201, [-128., -257. / 256., 32767. / 256.]))
        );
        assert_eq!(input.look, Some([32768, 65535]));
        let bytes = [POSITION | LOOK, 0, 1, 0, 2, 0];
        let input = Input::read(&mut NetworkReader::new(&bytes)).unwrap();
        assert_eq!(input.position, None);
        assert_eq!(input.look, Some([1, 2]));
    }

    #[test]
    fn optional_fields_and_jump_are_independent() {
        for flags in 0u8..=255 {
            let mut bytes = vec![flags];
            if flags & POSITION != 0 {
                bytes.extend([32, 0, 1, 0, 255, 0, 0]);
            }
            if flags & LOOK != 0 {
                bytes.extend([1, 2, 3, 4]);
            }
            let mut r = NetworkReader::new(&bytes);
            let input = Input::read(&mut r).unwrap();
            assert_eq!(r.remaining(), 0);
            assert_eq!(input.state, flags & 31);
            assert_eq!(input.jump, flags & CUSTOM != 0);
            assert_eq!(input.look, (flags & LOOK != 0).then_some([513, 1027]));
            assert_eq!(
                input.position,
                (flags & POSITION != 0).then_some((32, [1., -1., 0.]))
            );
            bytes.pop();
            assert!(Input::read(&mut NetworkReader::new(&bytes)).is_err());
        }
    }

    #[tokio::test]
    async fn redisclosure_sends_prefab_order_once_to_recovering_observer() {
        use crate::{subroutines::MESSAGE, test_support::Lobby};
        let mut l = Lobby::new(3, Default::default()).await;
        let [actor, observer, other] = [l.players[0], l.players[1], l.players[2]];
        l.set_role(observer, Role::Spectator);
        l.set_role(other, Role::Spectator);
        let player = l.world.player_id(actor).unwrap() as u8;
        for (role, lengths) in [
            (Role::Scp096, &[2, 1, 0, 1, 32, 4, 4, 16, 0, 0][..]),
            (Role::Scp049, &[1, 18, 13, 33, 32, 0][..]),
            (Role::Scp0492, &[8, 0, 1, 13, 1][..]),
            (Role::Scp106, &[22, 8, 1, 1, 13, 0, 0][..]),
        ] {
            l.set_role(actor, role);
            l.drain();
            l.world
                .set_role_override(Some(|_, _, _, _| Role::Spectator));
            l.world
                .position_message(&mut l.server, observer, &l.players);
            assert!(l.outgoing(observer, MESSAGE).is_empty());
            l.world.set_role_override(None);
            l.world
                .position_message(&mut l.server, observer, &l.players);
            let rpc = l.outgoing(observer, MESSAGE);
            assert_eq!(rpc.len(), lengths.len(), "{role:?}");
            for (i, (packet, &length)) in rpc.iter().zip(lengths).enumerate() {
                assert_eq!(
                    &packet[2..6],
                    &[i as u8 + 1, player, role as u8, length],
                    "{role:?} #{i}"
                );
                assert_eq!(packet.len(), 6 + usize::from(length));
            }
            if role == Role::Scp106 {
                assert_eq!(&rpc[0][6..12], &[0, 0, 0, 0, 0, 255]);
            }
            l.world
                .position_message(&mut l.server, observer, &l.players);
            for id in [actor, observer, other] {
                assert!(l.outgoing(id, MESSAGE).is_empty());
            }
        }
    }

    #[tokio::test]
    async fn forty_players_reuse_buffers_and_coalesce_mixed_lobby_stamina() {
        let (net, _events) = NetManager::start(NetConfig {
            port: 0,
            bind_v4: std::net::Ipv4Addr::LOCALHOST,
            bind_v6: None,
            ..Default::default()
        })
        .await
        .unwrap();
        let mut srv = Server::new(
            net.clone(),
            sl_core::ServerConfig {
                max_connections: 40,
                ..Default::default()
            },
        );
        let mut w = World::new(
            sl_config::GameConfig {
                online_mode: false,
                server_tickrate: 20,
                stamina_balance_immunity: 0.,
                ..Default::default()
            },
            Default::default(),
            Default::default(),
        );
        w.layout = crate::layout::Layout::generate(1);
        let mut ids = Vec::new();
        for peer in 0..40 {
            srv.on_transport_connected(peer, "127.0.0.1:2222".parse().unwrap(), &mut w);
            w.on_add_player(&mut srv, peer + 1);
            let id = srv.connection(peer + 1).unwrap().identity.unwrap();
            ids.push(id);
            w.server_set_role(
                &mut srv,
                id,
                PlayerRoleManager {
                    role: Role::ClassD,
                    point: SpawnPoint {
                        waypoint: 32,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            );
        }
        let start = w.layout.absolute(32, [0.; 3]).unwrap();
        let scene = &mut w.layout.scene;
        scene.colliders.insert(
            rapier3d::prelude::ColliderBuilder::cuboid(10., 0.5, 10.)
                .translation([start[0], start[1] - 1.4, start[2]].into())
                .user_data(2),
        );
        scene.queries.update(&scene.colliders);
        let mut buffer = std::ptr::null();
        for frame in 1..=12 {
            for &id in &ids {
                w.apply_input(
                    id,
                    Input {
                        position: Some((32, [frame as f32 * 0.1, 0., 0.])),
                        state: 3,
                        jump: false,
                        look: None,
                    },
                );
            }
            w.update_movement(&mut srv, 0.05);
            let bytes = w.movement.packet.as_slice();
            assert_eq!(&bytes[2..4], &39u16.to_le_bytes());
            if frame == 2 {
                buffer = bytes.as_ptr();
            }
            if frame > 2 {
                assert_eq!(bytes.as_ptr(), buffer);
            }
        }
        assert!(ids.iter().all(|id| w.stats(*id).unwrap().cur(StatId::Stamina) < 1.));
        for (i, &id) in ids[28..].iter().enumerate() {
            w.server_set_role(
                &mut srv,
                id,
                PlayerRoleManager {
                    role: [
                        Role::None,
                        Role::Filmmaker,
                        Role::Overwatch,
                        Role::Spectator,
                        Role::Destroyed,
                    ][i % 5],
                    ..Default::default()
                },
            );
        }
        // The owner and Team.Dead predicate is independent of verification.
        for i in [0, 28] {
            w.sessions.get_mut(&ids[i]).unwrap().user = None;
        }
        w.update_movement(&mut srv, 0.05);
        for conn in 1..=40 {
            while srv.pop_outgoing(conn, RELIABLE).is_some() {}
            srv.connection_mut(conn).unwrap().enqueue_count = 0;
        }
        // Warm a complete cycle, draining between ticks as the transport does.
        for frame in 14..=17 {
            for &id in &ids[..28] {
                w.apply_input(
                    id,
                    Input {
                        position: Some((32, [frame as f32 * 0.1, 0., 0.])),
                        state: 3,
                        jump: false,
                        look: None,
                    },
                );
            }
            let allocations = allocation_counter::measure(|| w.update_movement(&mut srv, 0.05));
            if frame == 17 {
                assert_eq!(allocations.count_total, 0);
            } else {
                for conn in 1..=40 {
                    while srv.pop_outgoing(conn, RELIABLE).is_some() {}
                    srv.connection_mut(conn).unwrap().enqueue_count = 0;
                }
            }
        }
        for (i, &id) in ids.iter().enumerate() {
            let conn = w.sessions[&id].conn;
            // Only verified receivers also get a position message.
            assert_eq!(
                srv.connection(conn).unwrap().enqueue_count,
                if matches!(i, 0 | 28) { 1 } else { 2 }
            );
            let stats = outgoing(
                &mut srv,
                conn,
                "PlayerStatsSystem.SyncedStatMessages+StatMessage",
            );
            let recipients = if i < 28 { &ids[i..=i] } else { &ids[..28] };
            assert_eq!(stats.len(), recipients.len());
            for (bytes, player) in stats.iter().zip(recipients) {
                assert_eq!(bytes[2..6], player.to_le_bytes());
                assert_eq!(bytes[6..8], [2, 0]);
            }
        }
        net.stop();
    }
    #[tokio::test]
    async fn movement_updates_snapshots_and_observer_deltas() {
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
            sl_config::GameConfig {
                online_mode: false,
                server_tickrate: 60,
                ..Default::default()
            },
            Default::default(),
            Default::default(),
        );
        w.layout = crate::layout::Layout::generate(1);
        let add = |w: &mut World, srv: &mut Server, peer| {
            srv.on_transport_connected(peer, "127.0.0.1:2222".parse().unwrap(), w);
            w.on_add_player(srv, peer + 1);
            srv.connection(peer + 1).unwrap().identity.unwrap()
        };
        let a = add(&mut w, &mut srv, 0);
        let role = PlayerRoleManager {
            role: Role::ClassD,
            point: SpawnPoint {
                waypoint: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        w.server_set_role(&mut srv, a, role);
        let start = srv.identity(a).unwrap().position;
        // Isolate the delta codec from the randomly selected Class-D spawn.
        let scene = &mut w.layout.scene;
        scene.colliders.insert(
            rapier3d::prelude::ColliderBuilder::cuboid(4., 0.5, 4.)
                .translation([start[0], start[1] - 1.4, start[2]].into())
                .user_data(2),
        );
        scene.queries.update(&scene.colliders);
        let input =
            message_id("PlayerRoles.FirstPersonControl.NetworkMessages.FpcFromClientMessage");
        w.on_message(
            &mut srv,
            1,
            input,
            &mut NetworkReader::new(&[POSITION | LOOK | 3, 32, 16, 0, 0, 0, 0, 0, 0, 64, 1, 2]),
        )
        .unwrap();
        w.update_movement(&mut srv, 1. / 60.);
        assert_eq!(srv.identity(a).unwrap().position[0], start[0] + 0.0625);
        let b = add(&mut w, &mut srv, 1);
        let ids = [a, b];
        let snapshot = w.role_pack(&srv, b);
        let point = w.current_role(a).unwrap().point;
        let mut position = NetworkWriter::new();
        point.write_position(&mut position);
        assert_eq!(&snapshot.as_slice()[9..16], position.as_slice());
        assert_eq!(&snapshot.as_slice()[16..18], &[0, 64]);
        let full = w.position_message(&mut srv, b, &ids);
        assert_eq!(
            &full.as_slice()[2..6],
            &[1, 0, 1, POSITION | LOOK | CUSTOM | 3]
        );
        assert_eq!(&full.as_slice()[6..13], position.as_slice());
        assert_eq!(&full.as_slice()[13..], &[0, 64, 1, 2]);
        assert_eq!(
            &w.position_message(&mut srv, b, &ids).as_slice()[2..],
            &[1, 0, 1, CUSTOM | 3]
        );
        assert_eq!(
            &w.position_message(&mut srv, a, &ids).as_slice()[2..],
            &[0, 0]
        );
        w.set_noclip(a, true);
        assert_eq!(w.position_message(&mut srv, b, &ids).as_slice()[5], 3);
        w.set_noclip(a, false);
        w.on_message(&mut srv, 1, input, &mut NetworkReader::new(&[CUSTOM | 2]))
            .unwrap();
        w.update_movement(&mut srv, 0.01);
        assert!(!w.movement.motors[&a].grounded);
        assert!(srv.identity(a).unwrap().position[1] > start[1]);
        assert_eq!(
            w.position_message(&mut srv, b, &ids).as_slice()[5],
            POSITION | 2
        );
        assert_eq!(w.position_message(&mut srv, b, &ids).as_slice()[5], 2);
        w.server_set_role(&mut srv, b, role);
        srv.identity_mut(b).unwrap().position[0] += 150.;
        assert_eq!(
            &w.position_message(&mut srv, b, &ids).as_slice()[2..],
            &[0, 0]
        );
        assert_eq!(w.movement.views.known(b, a).0, Some(Role::Spectator));
        let _ = outgoing(&mut srv, 2, "PlayerRoles.RoleSyncInfo");
        w.set_visibility_event(Some(|_, _, _| true));
        assert_eq!(w.position_message(&mut srv, b, &ids).as_slice()[2], 1);
        assert!(outgoing(&mut srv, 2, "PlayerRoles.RoleSyncInfo").is_empty());
        w.set_role_override(Some(|_, _, role, w| {
            assert_eq!(role, Role::Spectator);
            w.write_u8(77);
            Role::Scientist
        }));
        w.position_message(&mut srv, b, &ids);
        w.position_message(&mut srv, b, &ids);
        let messages = outgoing(&mut srv, 2, "PlayerRoles.RoleSyncInfo");
        assert_eq!(messages.len(), 1);
        assert_eq!(&messages[0][6..8], &[Role::Scientist as u8, 77]);
        w.set_role_override(None);
        w.set_visibility_event(None);
        w.position_message(&mut srv, b, &ids);
        srv.identity_mut(b).unwrap().position = start;
        assert_eq!(
            w.position_message(&mut srv, b, &ids).as_slice()[5],
            POSITION | LOOK | 2
        );
        w.server_set_role(&mut srv, a, role);
        assert_eq!(
            w.position_message(&mut srv, b, &ids).as_slice()[5],
            POSITION | LOOK | CUSTOM | 2
        );
        srv.destroy(a, &mut w);
        assert!(!w.movement.motors.contains_key(&a));
        assert!(!w.movement.views.known(b, a).1);
        net.stop();
    }
}
