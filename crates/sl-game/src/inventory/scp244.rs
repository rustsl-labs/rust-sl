//! SCP-244: Scp244Item, Scp244DeployablePickup with its fog bounds and
//! transfer conditions, Scp244Spawner and the Hypothermia status effect.
use crate::HashMap;
use super::effects::index::*;
use super::{
    pickups::{Extra, Info},
    ItemType, World,
};
use crate::{
    damage::{translations, DamageHandler},
    stats::StatId,
    templates::evaluate,
};
use rapier3d::prelude::Vector;
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, NetworkWriter};

const HUME_BLOCK: &str = "InventorySystem.Items.Usables.Scp244.Hypothermia.HumeShieldSubEffect+HumeBlockMsg";
const FORCED: &str = "InventorySystem.Items.Usables.Scp244.Hypothermia.Hypothermia+ForcedHypothermiaMessage";
/// Scp244State.
const IDLE: u8 = 0;
const ACTIVE: u8 = 1;
const DESTROYED: u8 = 2;
const PICKED_UP: u8 = 3;
/// Scp244DeployablePickup fields shared by both pickup prefabs.
const MAX_DIAMETER: f32 = 18.;
const TIME_TO_DECAY: f32 = 10.;
const TRANSITION_DISTANCE: f32 = 0.9;
const FULL_SUBMERGE_DISTANCE: f32 = 2.;
const MINIMAL_INFLUENCE_DISTANCE: f32 = 5.1;
const ACTIVATION_DOT: f32 = 0.3;
const HEALTH: f32 = 80.;
const DEPLOYED_PICKUP_TIME: f32 = 5.;
const HEIGHT_RADIUS_RATIO: f32 = 0.5;
/// Scp244DeployablePickup.UpdateCooldownTime.
const UPDATE_COOLDOWN: f64 = 2.2;
/// Scp244TransferCondition.DoorDetectionThickness, MinimalDoorGapSqrt and BorderDoorCheck.
const DOOR_THICKNESS: [f32; 3] = [3., 100., 3.];
const DOOR_GAP_SQR: f32 = 9.;
const BORDER_DOOR_CHECK: f32 = 1.05;
/// Scp244Utils.CheckVisibility: closer targets are always visible.
const VISIBLE_SQR: f32 = 73.96;
/// Scp244Utils.IntersectRay minimal CurrentSizePercent.
const VISION_MIN_SIZE: f32 = 0.55;
/// Scp244Spawner.SpawnChance and NameToPos (RoomName, local position).
const SPAWN_CHANCE: f32 = 0.35;
const SPAWN_ROOMS: [(u8, [f32; 3]); 5] = [
    (0, [0., 1., 0.]),
    (16, [6.8, 401., 11.6]),
    (22, [-7.4, 1., -6.8]),
    (23, [-3.8, 1., 0.8]),
    (37, [0., 0.26, 7.]),
];
/// FacilityZone.HeavyContainment.
const HEAVY: u8 = 2;
/// TemperatureSubEffect._maxExitTemp and _temperatureDrop.
const MAX_EXIT_TEMP: f32 = 15.;
const TEMPERATURE_DROP: f32 = 3.;
/// HumeShieldSubEffect._hsSustainTime, _hsDecreaseStartTime,
/// _hsDecreaseAbsolute and _hsDecreasePerExposure.
const HS_SUSTAIN: f64 = 5.;
const HS_DECREASE_START: f32 = 5.;
const HS_DECREASE_ABSOLUTE: f32 = 10.;
const HS_DECREASE_PER_EXPOSURE: f32 = 5.;
/// InstantStatusSubEffect prefab values.
const DECAY_SPEED: f32 = 0.3;
const MAX_EXPOSURE: f32 = 1.5;
const MOVEMENT_MULTIPLIER: f32 = 0.9;
const SEARCH_ADDITION: f32 = 1.5;
const SEARCH_MULTIPLIER: f32 = 1.3;
/// InstantStatusSubEffect._weaponStats.
const WEAPON_STATS: [(u8, f32); 6] = [(8, 2.), (9, 2.), (20, 0.8), (16, 0.8), (10, 0.8), (5, 1.2)];

/// Scp244DeployablePickup._growSpeedOverLifetime.
fn grow_speed(t: f32) -> f32 {
    evaluate(
        &[
            (0., 0.16, Some(-0.000_211_419), Some(-0.000_211_419)),
            (6.060_764, 0.124_731_2, Some(-0.014_887_85), Some(-0.014_887_85)),
            (15., 0.07, Some(-0.001_637_66), Some(-0.001_637_66)),
        ],
        t,
    )
}
/// DamageSubEffect._damageOverTemperature.
fn temperature_damage(t: f32) -> f32 {
    evaluate(
        &[
            (4.95, 0., Some(0.), Some(0.)),
            (5., 2., Some(0.251_752_85), Some(0.251_752_85)),
            (60., 15., Some(0.015_485_617), Some(0.015_485_617)),
        ],
        t,
    )
}
/// Mathf.LerpUnclamped.
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// UnityEngine.Bounds: center and extents.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Bounds {
    center: [f32; 3],
    extents: [f32; 3],
}
impl Bounds {
    fn min_max(lo: [f32; 3], hi: [f32; 3]) -> Self {
        let extents = std::array::from_fn(|i| (hi[i] - lo[i]) * 0.5);
        Self { center: std::array::from_fn(|i| lo[i] + extents[i]), extents }
    }
    fn min(&self) -> [f32; 3] {
        std::array::from_fn(|i| self.center[i] - self.extents[i])
    }
    fn max(&self) -> [f32; 3] {
        std::array::from_fn(|i| self.center[i] + self.extents[i])
    }
    fn encapsulate(&mut self, lo: [f32; 3], hi: [f32; 3]) {
        let (a, b) = (self.min(), self.max());
        *self = Self::min_max(std::array::from_fn(|i| a[i].min(lo[i])), std::array::from_fn(|i| b[i].max(hi[i])));
    }
    fn contains(&self, p: [f32; 3]) -> bool {
        (0..3).all(|i| (p[i] - self.center[i]).abs() <= self.extents[i])
    }
    /// Bounds.ClosestPoint, also for the negative extents of a shrunk box.
    fn closest(&self, p: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| {
            let (d, e) = (p[i] - self.center[i], self.extents[i]);
            self.center[i]
                + if d < -e {
                    -e
                } else if d > e {
                    e
                } else {
                    d
                }
        })
    }
    fn distance(&self, p: [f32; 3]) -> f32 {
        (Vector::from(self.closest(p)) - Vector::from(p)).norm()
    }
    /// Bounds.IntersectRay: the entry distance, negative from inside.
    fn intersect(&self, origin: Vector<f32>, dir: Vector<f32>) -> Option<f32> {
        let (mut t0, mut t1) = (f32::NEG_INFINITY, f32::INFINITY);
        for i in 0..3 {
            let d = self.center[i] - origin[i];
            if dir[i] == 0. {
                if d.abs() > self.extents[i] {
                    return None;
                }
                continue;
            }
            let (a, b) = ((d - self.extents[i]) / dir[i], (d + self.extents[i]) / dir[i]);
            t0 = t0.max(a.min(b));
            t1 = t1.min(a.max(b));
        }
        (t0 <= t1 && t1 > 0.).then_some(t0)
    }
}
/// Vector3.MoveTowards.
fn move_towards(a: [f32; 3], b: [f32; 3], step: f32) -> [f32; 3] {
    let d = Vector::from(b) - Vector::from(a);
    let n = d.norm();
    if n == 0. || (step >= 0. && n <= step) {
        b
    } else {
        (Vector::from(a) + d / n * step).into()
    }
}

/// Scp244TransferCondition.
struct Condition {
    bounds: Bounds,
    doors: Vec<usize>,
}

/// Scp244DeployablePickup instance state.
struct Pot {
    /// CurrentSizePercent, _lastActiveSize and CurrentBounds.
    size: f32,
    last_active_size: f32,
    bounds: Bounds,
    /// _lifeTime start.
    life: f64,
    conditions: Option<Vec<Condition>>,
    previous: [f32; 3],
    last_update: f64,
    decay: f32,
    health: f32,
}

/// Hypothermia with the state of its sub effects.
#[derive(Default, Clone, Copy)]
struct Cold {
    temperature: f32,
    damage: f32,
    /// HumeShieldSubEffect.HumeShieldBlocked, _decreaseTimer and _sustainSw.
    blocked: bool,
    decrease: f32,
    sustain: Option<f64>,
    /// InstantStatusSubEffect._currentIntensity.
    instant: f32,
    /// AttackCooldownSubEffect._prevExpo.
    exposure: f32,
    forced: bool,
    forced_exposure: f32,
}
impl Cold {
    fn sustained(&self, now: f64) -> bool {
        self.blocked || self.sustain.is_some_and(|t| now - t < HS_SUSTAIN)
    }
    fn active(&self, now: f64) -> bool {
        self.temperature > 0. || self.sustained(now) || self.instant > 0. || self.exposure > 0.
    }
}

#[derive(Default)]
pub(crate) struct Scp244 {
    pots: HashMap<u32, Pot>,
    cold: HashMap<u32, Cold>,
}

impl World {
    fn scp244_state(&self, net: u32) -> Option<u8> {
        match self.pickup(net)?.extra {
            Extra::Scp244(_, state) => Some(state),
            _ => None,
        }
    }
    fn set_scp244_state(&mut self, net: u32, state: u8) {
        if let Some(Extra::Scp244(size, _)) = self.pickup(net).map(|p| p.extra) {
            self.set_pickup_extra(net, Extra::Scp244(size, state));
        }
    }
    fn scp244_nets(&self) -> Vec<u32> {
        let mut nets: Vec<u32> = self.inventory.scp244.pots.keys().copied().collect();
        nets.sort_unstable();
        nets
    }

    /// Scp244ItemProcessor.HandleOldPickup: an active vase leaves its fog behind.
    pub(crate) fn scp244_replaced(&mut self, srv: &mut Server, net: u32) {
        if self.scp244_state(net) == Some(ACTIVE) {
            self.set_scp244_state(net, PICKED_UP);
        } else {
            self.destroy_pickup(srv, net);
        }
    }
    /// Scp244ItemProcessor.HandleNone.
    pub(crate) fn scp244_ground(&mut self, net: u32) {
        self.scp244_shatter(net);
    }

    /// The State a hard hit leaves.
    pub(crate) fn scp244_shatter(&mut self, net: u32) {
        if !self.scp244_model_destroyed(net) {
            self.set_scp244_state(net, DESTROYED);
        }
    }

    /// Scp244DeployablePickup.ModelDestroyed.
    pub(crate) fn scp244_model_destroyed(&self, net: u32) -> bool {
        self.scp244_state(net).is_some_and(|s| matches!(s, DESTROYED | PICKED_UP))
    }

    /// The addition of Scp244DeployablePickup.SearchTimeForPlayer.
    pub(super) fn scp244_search_time(&self, net: u32) -> f32 {
        if self.scp244_state(net) == Some(ACTIVE) {
            DEPLOYED_PICKUP_TIME
        } else {
            0.
        }
    }

    pub(super) fn scp244_pickup_spawned(&mut self, net: u32) {
        let pot = Pot {
            size: 0.,
            last_active_size: 0.,
            bounds: Bounds::default(),
            life: self.inventory.usables.time,
            conditions: None,
            previous: [0.; 3],
            last_update: 0.,
            decay: TIME_TO_DECAY,
            health: HEALTH,
        };
        self.inventory.scp244.pots.insert(net, pot);
    }

    pub(super) fn scp244_pickup_destroyed(&mut self, net: u32) {
        self.inventory.scp244.pots.remove(&net);
    }

    /// Scp244Item.ServerDropItem: placed at the owner, active once used.
    pub(super) fn scp244_drop(&mut self, srv: &mut Server, id: u32, serial: u16, kind: ItemType, primed: bool) -> Option<u32> {
        let (position, rotation) = srv.identity(id).map(|i| (i.position, i.rotation))?;
        let info = Info { kind, serial, weight: self.item_weight(serial, kind), flags: 0 };
        let state = if primed { ACTIVE } else { IDLE };
        let net = self.spawn_pickup(srv, info, position, rotation, |e| *e = Extra::Scp244(0, state))?;
        if let Some(body) = self.inventory.pickups.bodies.get_mut(&net) {
            body.previous_owner = Some(id);
        }
        self.server_remove_item(srv, id, serial);
        Some(net)
    }

    /// Scp244SearchCompletor.Complete.
    pub(super) fn scp244_search_complete(&mut self, srv: &mut Server, id: u32, net: u32, info: Info) {
        self.add_from_pickup(srv, id, info, super::AddReason::PickedUp);
        self.set_scp244_state(net, PICKED_UP);
    }

    /// Scp244DeployablePickup.Damage from an explosion.
    pub(super) fn scp244_exploded(&mut self, position: Vector<f32>, damage: impl Fn(f32) -> f32, radius: f32) {
        for net in self.scp244_nets() {
            let Some(center) = self.inventory.pickups.bodies.get(&net).map(|b| b.position) else {
                continue;
            };
            let distance = (center - position).norm();
            if distance > radius
                || self.scp244_model_destroyed(net)
                || self.layout.scene.obstructed(center.into(), position.into(), crate::layout::geometry::ATTACK)
            {
                continue;
            }
            let dealt = damage(distance);
            let Some(pot) = self.inventory.scp244.pots.get_mut(&net).filter(|p| p.health > 0. && dealt > 0.) else {
                continue;
            };
            pot.health -= dealt;
            if pot.health <= 0. {
                self.set_scp244_state(net, DESTROYED);
            }
        }
    }

    /// AlphaWarheadController.Detonate: deployed vases inside elevators.
    pub(crate) fn scp244_detonated(&mut self, srv: &mut Server) {
        for net in self.scp244_nets() {
            let body = self.inventory.pickups.bodies.get(&net);
            if body.is_some_and(|b| self.layout.inside_lift(b.position.into())) {
                self.destroy_pickup(srv, net);
            }
        }
    }

    /// Scp244Spawner.SpawnAllInstances.
    pub(crate) fn spawn_scp244(&mut self, srv: &mut Server) {
        self.inventory.scp244 = Default::default();
        let rooms = self.layout.rooms_named(HEAVY, &SPAWN_ROOMS);
        if rooms.is_empty() || crate::unity_random::stream().value() > SPAWN_CHANCE {
            return;
        }
        let index = crate::unity_random::stream().int(0, rooms.len() as i32) as usize;
        let kind = ItemType::SCP244b;
        let serial = self.inventory.next_serial();
        let info = Info { kind, serial, weight: self.item_weight(serial, kind), flags: 0 };
        self.spawn_pickup(srv, info, rooms[index], [0., 0., 0., 1.], |e| *e = Extra::Scp244(0, ACTIVE));
    }

    /// Scp244TransferCondition.GenerateTransferConditions.
    fn scp244_conditions(&self, position: [f32; 3]) -> Vec<Condition> {
        let Some(room) = self.layout.room_at(position) else {
            let bounds = Bounds { center: position, extents: [MAX_DIAMETER; 3] };
            return vec![Condition { bounds, doors: Vec::new() }];
        };
        // GetBoundsOfEntireRoom.
        let whole = |room: usize| {
            let (center, cell) = self.layout.room_grid(room);
            let (lo, hi) = self.layout.room_bounds(room);
            let mut bounds = Bounds { center, extents: [0.; 3] };
            bounds.encapsulate(cell.0, cell.1);
            bounds.encapsulate(lo, hi);
            bounds
        };
        let (center, _) = self.layout.room_grid(room);
        let start = crate::layout::room_coords(center);
        let own = whole(room);
        let mut all = vec![own];
        // AddNearbyRooms.
        for door in self.doors_in_room(room) {
            let p = self.door_position(door);
            let beyond = std::array::from_fn(|i| center[i] + (p[i] - center[i]) * BORDER_DOOR_CHECK);
            if crate::layout::room_coords(beyond) == start {
                continue;
            }
            if let Some(other) = self.layout.room_by_coords(beyond) {
                let bounds = whole(other);
                if !all.iter().any(|b| b.center == bounds.center) {
                    all.push(bounds);
                }
            }
        }
        let mut result = Vec::new();
        for &bounds in &all {
            let mut area = Bounds { center: own.center, extents: DOOR_THICKNESS.map(|v| v * 0.5) };
            area.encapsulate(bounds.center, bounds.center);
            // AddDoorsFromRoom.
            let mut doors = Vec::new();
            for center in [own.center, bounds.center] {
                let Some(room) = self.layout.room_by_coords(center) else {
                    continue;
                };
                for door in self.doors_in_room(room) {
                    let p = self.door_position(door);
                    let near = all.iter().filter(|b| b.distance(p).powi(2) <= DOOR_GAP_SQR).count();
                    if area.contains(p) && near > 1 && !doors.contains(&door) {
                        doors.push(door);
                    }
                }
            }
            if bounds.distance(position) < MAX_DIAMETER {
                result.push(Condition { bounds, doors });
            }
        }
        result
    }

    /// Scp244DeployablePickup.Update: UpdateCurrentRoom, UpdateConditions and UpdateRange.
    fn update_scp244_pot(&mut self, srv: &mut Server, net: u32, dt: f32) {
        let now = self.inventory.usables.time;
        let body = self.inventory.pickups.bodies.get(&net);
        let Some((at, up)) = body.map(|b| (<[f32; 3]>::from(b.position), (b.rotation * Vector::y()).y)) else {
            return;
        };
        let Some(mut state) = self.scp244_state(net) else {
            return;
        };
        let Some(mut pot) = self.inventory.scp244.pots.remove(&net) else {
            return;
        };
        let moved = (Vector::from(at) - Vector::from(pot.previous)).norm_squared();
        if moved >= 1. && pot.last_update + UPDATE_COOLDOWN <= now {
            pot.conditions = Some(self.scp244_conditions(at));
            pot.previous = at;
            pot.last_update = now;
        }
        if let Some(conditions) = &pot.conditions {
            let mut current: Option<Bounds> = None;
            for c in conditions {
                if !c.doors.iter().all(|&d| self.doors.considered_open(d)) {
                    continue;
                }
                match &mut current {
                    Some(b) => b.encapsulate(c.bounds.min(), c.bounds.max()),
                    None => current = Some(c.bounds),
                }
            }
            let current = current.unwrap_or_default();
            if state == ACTIVE {
                pot.last_active_size = pot.size * MAX_DIAMETER;
            }
            let cube = Bounds { center: at, extents: [pot.last_active_size * 0.5; 3] };
            let (a, b, c, d) = (cube.min(), current.min(), cube.max(), current.max());
            let target = Bounds::min_max(std::array::from_fn(|i| a[i].max(b[i])), std::array::from_fn(|i| c[i].min(d[i])));
            let gap = Vector::from(pot.bounds.center) - Vector::from(target.center);
            if gap.norm_squared() < 100. {
                let still = |i: usize| pot.bounds.extents[i] == target.extents[i];
                let mut speed = dt * MAX_DIAMETER * grow_speed((now - pot.life) as f32);
                speed *= if still(0) || still(2) { 0.5 } else { 2. };
                // Bounds.size moves by `speed`, so the extents by half of it.
                pot.bounds.center = move_towards(pot.bounds.center, target.center, speed / 2.);
                pot.bounds.extents = move_towards(pot.bounds.extents, target.extents, speed / 2.);
            } else {
                pot.bounds = target;
            }
        }
        let destroyed = matches!(state, DESTROYED | PICKED_UP);
        if destroyed {
            // RigidbodyConstraints.FreezeAll.
            if let Some(body) = self.inventory.pickups.bodies.get_mut(&net) {
                body.velocity = Vector::zeros();
                body.angular = Vector::zeros();
                body.kinematic = true;
            }
        }
        if state == IDLE && up < ACTIVATION_DOT {
            state = ACTIVE;
            pot.life = now;
        }
        let rate = if state == ACTIVE { grow_speed((now - pot.life) as f32) } else { -1. / pot.decay };
        pot.size = (pot.size + dt * rate).clamp(0., 1.);
        let byte = (pot.size * 255.).round_ties_even() as u8;
        self.set_pickup_extra(net, Extra::Scp244(byte, state));
        if destroyed && pot.size <= 0. {
            pot.decay -= dt;
            if pot.decay <= 0. {
                self.destroy_pickup(srv, net);
                return;
            }
        }
        self.inventory.scp244.pots.insert(net, pot);
    }

    /// Scp244DeployablePickup.CurrentDiameter.
    fn scp244_diameter(state: u8, pot: &Pot) -> f32 {
        if state == ACTIVE {
            pot.size * MAX_DIAMETER
        } else {
            pot.last_active_size
        }
    }

    /// Scp244DeployablePickup.FogPercentForPoint.
    fn scp244_fog(&self, net: u32, pot: &Pot, point: [f32; 3]) -> f32 {
        let (Some(state), Some(body)) = (self.scp244_state(net), self.inventory.pickups.bodies.get(&net)) else {
            return 0.;
        };
        if state == IDLE {
            return 0.;
        }
        let offset = body.position - Vector::from(point);
        let radius = Self::scp244_diameter(state, pot) * 0.5;
        let distance = offset.norm();
        if distance > radius + TRANSITION_DISTANCE {
            return 0.;
        }
        let vertical = if distance == 0. { 0. } else { (offset.y / distance).abs() };
        let limit = lerp(radius, radius * HEIGHT_RADIUS_RATIO, vertical);
        let mut bounds = pot.bounds;
        for e in &mut bounds.extents {
            *e -= FULL_SUBMERGE_DISTANCE * 0.5;
        }
        let outside = bounds.distance(point).max(distance - limit + FULL_SUBMERGE_DISTANCE);
        let mut fog = 1. - (outside / TRANSITION_DISTANCE).clamp(0., 1.);
        if state != ACTIVE {
            fog *= pot.size;
        }
        if radius < MINIMAL_INFLUENCE_DISTANCE {
            fog *= radius / MINIMAL_INFLUENCE_DISTANCE;
        }
        fog
    }

    /// ObjectClassThaumiel.TryGetScp244Owner: the thickest fog at the point.
    pub(crate) fn scp244_owner_at(&self, point: [f32; 3]) -> Option<u32> {
        let mut best = (0., None);
        for (&net, pot) in &self.inventory.scp244.pots {
            let fog = self.scp244_fog(net, pot, point);
            if fog > best.0 {
                best = (fog, self.inventory.pickups.bodies.get(&net).and_then(|b| b.previous_owner));
            }
        }
        best.1
    }

    /// The summed FogPercentForPoint of every Scp244DeployablePickup.
    pub(crate) fn scp244_fog_at(&self, point: [f32; 3]) -> f32 {
        self.inventory.scp244.pots.iter().map(|(&net, pot)| self.scp244_fog(net, pot, point)).sum()
    }

    /// Scp244Utils.CheckVisibility.
    pub(crate) fn scp244_visible(&self, observer: Vector<f32>, target: Vector<f32>) -> bool {
        let delta = target - observer;
        if self.inventory.scp244.pots.is_empty() || delta.norm_squared() <= VISIBLE_SQR {
            return true;
        }
        let magnitude = delta.norm();
        let dir = delta / magnitude;
        // Scp244Utils.IntersectRay.
        !self.inventory.scp244.pots.iter().any(|(&net, pot)| {
            let Some(state) = self.scp244_state(net).filter(|&s| s != IDLE && pot.size >= VISION_MIN_SIZE) else {
                return false;
            };
            let Some(center) = self.inventory.pickups.bodies.get(&net).map(|b| b.position) else {
                return false;
            };
            if !pot.bounds.intersect(observer, dir).is_some_and(|d| d <= magnitude) {
                return false;
            }
            let radius = Self::scp244_diameter(state, pot) / 2.;
            let closest = observer + dir * crate::clamp((center - observer).dot(&dir), 0., magnitude);
            (center - closest).norm_squared() < radius * radius
        })
    }

    /// RainbowTaste.CurrentMultiplier.
    pub(super) fn rainbow_multiplier(&self, id: u32) -> f32 {
        [1., 0.6, 0.4, 0.35][usize::from(self.effect(id, RAINBOW_TASTE)).min(3)]
    }

    /// InstantStatusSubEffect.CurIntensity.
    fn cold_intensity(&self, id: u32) -> f32 {
        self.inventory.scp244.cold.get(&id).map_or(0., |c| c.instant * self.rainbow_multiplier(id))
    }

    /// Hypothermia.MovementSpeedMultiplier.
    pub(crate) fn hypothermia_speed(&self, id: u32) -> f32 {
        if self.effect(id, HYPOTHERMIA) == 0 || self.effect(id, VITALITY) != 0 {
            return 1.;
        }
        lerp(1., MOVEMENT_MULTIPLIER, self.cold_intensity(id))
    }

    /// Hypothermia.ProcessSearchTime.
    pub(super) fn hypothermia_search_time(&self, id: u32, time: f32) -> f32 {
        if self.effect(id, HYPOTHERMIA) == 0 {
            return time;
        }
        let cold = self.cold_intensity(id);
        time * lerp(1., SEARCH_MULTIPLIER, cold) + SEARCH_ADDITION * cold
    }

    /// Hypothermia.TryGetWeaponParam.
    pub(super) fn hypothermia_weapon_param(&self, id: u32, param: u8) -> Option<f32> {
        if self.effect(id, HYPOTHERMIA) == 0 || self.effect(id, VITALITY) != 0 {
            return None;
        }
        let &(_, value) = WEAPON_STATS.iter().find(|s| s.0 == param)?;
        Some(lerp(1., value, self.cold_intensity(id)))
    }

    /// HumeShieldSubEffect.HumeShieldBlocked.
    pub(crate) fn hypothermia_blocks_shield(&self, id: u32) -> bool {
        self.inventory.scp244.cold.get(&id).is_some_and(|c| c.blocked)
    }

    /// ParentEffectBase.OnRoleChanged: the sub effects reset.
    pub(super) fn hypothermia_role_changed(&mut self, id: u32) {
        if let Some(c) = self.inventory.scp244.cold.get_mut(&id) {
            c.temperature = 0.;
            c.instant = 0.;
        }
    }

    /// Hypothermia.Update.
    fn update_hypothermia(&mut self, srv: &mut Server, id: u32, dt: f32, fog: bool) {
        let now = self.inventory.usables.time;
        let intensity = self.effect(id, HYPOTHERMIA);
        let known = self.inventory.scp244.cold.get(&id).copied();
        if known.is_none() && intensity == 0 {
            let timed = |e: &crate::state::PlayerEffectsController| e.time_left(HYPOTHERMIA) > 0.;
            // Nothing makes anybody cold, and nobody was.
            if self.inventory.scp244.pots.is_empty() || !fog && !self.get(id, 2).is_some_and(timed) {
                return;
            }
        }
        let mut cold = known.unwrap_or_default();
        // CheckForceState.
        let forced = self
            .get::<crate::state::PlayerEffectsController>(id, 2)
            .is_some_and(|e| e.time_left(HYPOTHERMIA) > 0.);
        if forced != cold.forced {
            cold.forced = forced;
            cold.forced_exposure = if forced { f32::from(intensity) / 100. } else { 0. };
            self.send_forced_hypothermia(srv, id, forced, cold.forced_exposure);
        }
        // CanBeAffected and UpdateExposure.
        let immune = self.effect(id, VITALITY) != 0 || self.spawn_protected(id);
        let mut exposure = 0.;
        if !immune && !self.motor_stalking(id) {
            if let Some((camera, _)) = self.camera_pose(srv, id) {
                exposure = self.scp244_fog_at(camera.into());
            }
            exposure += cold.forced_exposure;
        }
        // Each sub effect reports IsActive before its own update.
        let active = cold.active(now);
        // TemperatureSubEffect.
        let alive = self.current_role(id).is_some_and(|r| r.role.is_alive());
        if !alive {
            cold.temperature = 0.;
        } else if exposure > 0. {
            cold.temperature += exposure * self.rainbow_multiplier(id) * dt;
        } else {
            cold.temperature = (cold.temperature - TEMPERATURE_DROP * dt).clamp(0., MAX_EXIT_TEMP);
        }
        // DamageSubEffect.
        let module = self.has_hume_module(id);
        let hume = self.stats(id).map_or(0., |s| s.cur(StatId::HumeShield));
        let mut hurt = None;
        if alive && !self.spawn_protected(id) && !(module && hume > 0.) {
            cold.damage += (temperature_damage(cold.temperature) * dt).max(0.);
            if cold.damage >= 1. {
                hurt = Some(std::mem::take(&mut cold.damage));
            }
        }
        // HumeShieldSubEffect.
        let god = self.stats(id).is_some_and(|s| s.has_flag(crate::stats::admin::GOD_MODE));
        let was_blocked = cold.blocked;
        cold.blocked = exposure > 0. && module && !god;
        let mut drain = 0.;
        if cold.blocked {
            cold.sustain = Some(now);
            cold.decrease += exposure * dt;
            if cold.decrease >= HS_DECREASE_START {
                drain = (exposure * HS_DECREASE_PER_EXPOSURE + HS_DECREASE_ABSOLUTE) * dt;
            }
            if !was_blocked {
                if let Some(session) = self.sessions.get(&id) {
                    srv.send_bytes(session.conn, &const { message_id(HUME_BLOCK) }.to_le_bytes(), RELIABLE);
                }
            }
        } else {
            cold.decrease = 0.;
        }
        // InstantStatusSubEffect.
        cold.instant = (cold.instant - DECAY_SPEED * dt).max(exposure).min(MAX_EXPOSURE);
        // AttackCooldownSubEffect: no ability reads its multiplier in 15.0.
        cold.exposure = exposure;
        if cold.active(now) || cold.forced {
            self.inventory.scp244.cold.insert(id, cold);
        } else {
            self.inventory.scp244.cold.remove(&id);
        }
        let value = if active { (1. + exposure / 0.1).min(255.).round_ties_even() as u8 } else { 0 };
        // StatusEffectBase.AllowEnabling only guards raising the intensity.
        if value != intensity && (value < intensity || !immune) {
            self.edit::<crate::state::PlayerEffectsController>(id, 2, 1).force_intensity(HYPOTHERMIA, value);
        }
        if drain > 0. {
            self.set_hume(srv, id, hume - drain);
        }
        if let Some(damage) = hurt {
            self.deal_damage(srv, id, DamageHandler::universal(damage, translations::HYPOTHERMIA));
        }
    }

    /// Hypothermia.ForcedHypothermiaMessage.
    fn send_forced_hypothermia(&self, srv: &mut Server, id: u32, forced: bool, exposure: f32) {
        use sl_mirror::WireWrite;
        let Some(player) = self.player_id(id) else {
            return;
        };
        let mut w = NetworkWriter::with_capacity(12);
        w.write_u16(const { message_id(FORCED) });
        w.write_bool(forced);
        w.write_f32(exposure);
        crate::state::PlayerId(player).write_to(&mut w).unwrap();
        self.send_authenticated(srv, &w);
    }

    pub(super) fn update_scp244(&mut self, srv: &mut Server, dt: f32) {
        if !self.inventory.scp244.pots.is_empty() {
            for net in self.scp244_nets() {
                self.update_scp244_pot(srv, net, dt);
            }
        }
        let mut ids = std::mem::take(&mut self.inventory.scp244_ids);
        self.fill_hub_ids(&mut ids);
        self.inventory.scp244.cold.retain(|id, _| ids.contains(id));
        let fog = self.inventory.scp244.pots.keys().any(|&net| self.scp244_state(net).is_some_and(|s| s != IDLE));
        for &id in &ids {
            self.update_hypothermia(srv, id, dt, fog);
        }
        self.inventory.scp244_ids = ids;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{roles::RoleTypeId, test_support::Lobby};

    async fn holding() -> (Lobby, u32, u16) {
        let mut l = Lobby::new(2, Default::default()).await;
        let a = l.players[0];
        l.set_role(a, RoleTypeId::ClassD);
        l.world.server_set_effect(a, SPAWN_PROTECTED, 0);
        for net in l.world.scp244_nets() {
            l.world.destroy_pickup(&mut l.server, net);
        }
        let serial = l.world.server_add_item(&mut l.server, a, ItemType::SCP244a).unwrap();
        l.world.cmd_select_item(&mut l.server, a, serial);
        l.drain();
        (l, a, serial)
    }
    fn advance(l: &mut Lobby, seconds: f64) {
        for _ in 0..(seconds / 0.05).round() as usize {
            l.world.update_usables(&mut l.server, 0.05);
        }
    }
    fn active_pot(l: &Lobby) -> Option<u32> {
        l.world.scp244_nets().into_iter().find(|&n| l.world.scp244_state(n) == Some(ACTIVE))
    }
    /// Uses the held vase until it is deployed.
    fn deploy(l: &mut Lobby, a: u32, serial: u16) -> u32 {
        l.world.receive_usable_status(&mut l.server, a, super::super::usables::START, serial);
        for _ in 0..200 {
            advance(l, 0.05);
            if let Some(net) = active_pot(l) {
                return net;
            }
        }
        panic!("the vase was not deployed");
    }

    #[test]
    fn bounds_match_unity() {
        let mut b = Bounds::min_max([0.; 3], [2.; 3]);
        assert_eq!(b.closest([3., 1., -1.]), [2., 1., 0.]);
        assert_eq!(b.intersect(Vector::new(-1., 1., 1.), Vector::x()), Some(1.));
        assert_eq!(b.intersect(Vector::new(-1., 3., 1.), Vector::x()), None);
        assert!(b.intersect(Vector::new(1., 1., 1.), Vector::x()).unwrap() < 0.);
        b.encapsulate([4.; 3], [4.; 3]);
        assert_eq!((b.min(), b.max()), ([0.; 3], [4.; 3]));
    }

    #[tokio::test]
    async fn a_dropped_vase_stays_idle_until_it_tips_over() {
        let (mut l, a, serial) = holding().await;
        let net = l.world.server_drop_item(&mut l.server, a, serial).unwrap();
        advance(&mut l, 1.);
        assert_eq!(l.world.pickup(net).unwrap().extra, Extra::Scp244(0, IDLE));
        assert_eq!(l.world.effect(a, HYPOTHERMIA), 0);
        let body = l.world.inventory.pickups.bodies.get_mut(&net).unwrap();
        body.rotation = rapier3d::na::UnitQuaternion::from_euler_angles(1.5, 0., 0.);
        advance(&mut l, 0.1);
        assert_eq!(l.world.scp244_state(net), Some(ACTIVE));
    }

    #[tokio::test]
    async fn using_the_vase_deploys_fog_that_freezes_and_hides() {
        let (mut l, a, serial) = holding().await;
        let net = deploy(&mut l, a, serial);
        assert!(l.world.inventory(a).unwrap().items.get(serial).is_none());
        advance(&mut l, 6.);
        let hp = l.world.stats(a).unwrap().cur(StatId::Health);
        assert!(l.world.effect(a, HYPOTHERMIA) > 1);
        assert!(l.world.hypothermia_speed(a) < 1.);
        assert!(l.world.hypothermia_search_time(a, 1.) > 1.);
        advance(&mut l, 6.);
        assert!(l.world.stats(a).unwrap().cur(StatId::Health) < hp);
        let p = l.world.inventory.pickups.bodies[&net].position + Vector::y() * 0.5;
        assert!(l.world.scp244_fog_at(p.into()) > 0.5);
        // Fog blocks sight only beyond 8.6 m.
        assert!(!l.world.scp244_visible(p - Vector::x() * 6., p + Vector::x() * 6.));
        assert!(l.world.scp244_visible(p, p + Vector::x() * 5.));
        // Vitality is immune.
        l.world.server_set_effect(a, VITALITY, 1);
        advance(&mut l, 0.1);
        assert_eq!(l.world.hypothermia_speed(a), 1.);
    }

    #[tokio::test]
    async fn picking_up_leaves_the_fog_to_decay() {
        let (mut l, a, serial) = holding().await;
        let net = deploy(&mut l, a, serial);
        advance(&mut l, 2.);
        assert_eq!(l.world.scp244_search_time(net), DEPLOYED_PICKUP_TIME);
        let info = l.world.pickup(net).unwrap().info;
        l.world.scp244_search_complete(&mut l.server, a, net, info);
        assert!(l.world.inventory(a).unwrap().items.get(serial).is_some());
        assert!(l.world.scp244_model_destroyed(net));
        advance(&mut l, 5.);
        assert!(l.world.pickup(net).is_some());
        advance(&mut l, 20.);
        assert!(l.world.pickup(net).is_none());
        assert!(l.world.inventory.scp244.pots.is_empty());
    }

    #[tokio::test]
    async fn forced_hypothermia_is_announced_and_ends() {
        let (mut l, a, _) = holding().await;
        l.world.set_timed_effect(a, HYPOTHERMIA, 50, 1.);
        l.world.update_usables(&mut l.server, 0.05);
        let sent = l.outgoing(a, FORCED);
        assert_eq!(sent.len(), 1);
        l.world.update_usables(&mut l.server, 0.05);
        assert_eq!(l.world.effect(a, HYPOTHERMIA), 6);
        l.world.edit::<crate::state::PlayerEffectsController>(a, 2, 0).tick_durations(2.);
        l.world.update_usables(&mut l.server, 0.05);
        assert_eq!(l.outgoing(a, FORCED).len(), 1);
        advance(&mut l, 8.);
        assert_eq!(l.world.effect(a, HYPOTHERMIA), 0);
        assert!(l.world.inventory.scp244.cold.is_empty());
    }

    #[tokio::test]
    async fn explosions_break_the_vase() {
        let (mut l, a, serial) = holding().await;
        let net = l.world.server_drop_item(&mut l.server, a, serial).unwrap();
        let at = l.world.inventory.pickups.bodies[&net].position;
        l.world.scp244_exploded(at, |_| 50., 5.);
        assert!(!l.world.scp244_model_destroyed(net));
        l.world.scp244_exploded(at, |_| 50., 5.);
        assert!(l.world.scp244_model_destroyed(net));
    }
}
