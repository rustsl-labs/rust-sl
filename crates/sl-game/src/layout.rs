//! SeedSynchronizer, AtlasZoneGenerator and RoomRoleSpawnpoint.
use crate::HashMap;
use crate::unity_random::UnityRandom;
use crate::{
    roles::{RoleTypeId, SpawnPoint},
    world::{Behaviour, Component},
    World,
};
use serde::Deserialize;
use sl_core::{ComponentMeta, Identity, Server};
use sl_mirror::{NetworkWriter, Result};
use std::sync::OnceLock;

pub(crate) mod cameras;
mod connectors;
pub(crate) mod doors;
mod elevators;
mod rooms;
mod structures;
mod lights;
mod workstations;
mod generators;
pub(crate) mod rigs;
pub(crate) mod recontainer;
mod helicopter;
mod surface;
pub(crate) mod geometry;
use connectors::{Connector, Socket};

#[derive(Default, Clone, Copy)]
#[repr(u8)]
pub enum Holiday {
    #[default]
    None,
    Christmas,
    Halloween,
}

type Vec3 = [f32; 3];
#[derive(Deserialize)]
struct Tables {
    distributor: structures::Settings,
    helicopter: helicopter::Prefab,
    chaos_car: surface::Prefab,
    charge: ChargeBox,
    hearing: Hearing,
    audio: HashMap<u8, f32>,
    chambers: HashMap<i32, elevators::Prefab>,
    controllers: HashMap<u32, [f32; 6]>,
    motors: HashMap<i8, MotorSettings>,
    glyphs: Vec<Glyph>,
    rooms: HashMap<u32, Room>,
    connectors: Vec<Connector>,
    zones: Vec<Zone>,
    spawns: HashMap<i8, Vec<Bounds>>,
    conditional: HashMap<i8, HashMap<u8, elevators::Conditional>>,
    #[serde(default)]
    scenarios: Vec<Scenario>,
}
/// DistributorScenario: MinSelections, MaxSelections, BlacklistedAttachments.
#[derive(Deserialize)]
pub(crate) struct Scenario {
    pub min: f32,
    pub max: f32,
    pub blacklist: Vec<i32>,
}
/// A root-relative Transform: position and rotation.
pub(crate) type LocalPose = (Vec3, [f32; 4]);
/// RandomItemGroupSpawnpoint.ItemPreset: TargetItem and Position.
pub(crate) type GroupItem = (i32, Option<LocalPose>);
/// ItemSpawnpointBase subclasses inside a room prefab.
#[derive(Deserialize)]
pub(crate) struct ItemSpawnpoint {
    pub kind: String,
    /// SpawnEmptyChance.
    pub empty: i32,
    /// TriggerDoorName.
    pub door: Option<String>,
    pub scenario: Option<usize>,
    /// (TargetItem, Chance, PossibleSpawnpoints) for Predefined and Random.
    #[serde(default)]
    pub presets: Vec<(i32, f32, Vec<Option<LocalPose>>)>,
    /// (Chance, [(TargetItem, Position)]) for RandomItemGroup.
    #[serde(default)]
    pub groups: Vec<(f32, Vec<GroupItem>)>,
}
pub(crate) fn scenarios() -> &'static [Scenario] {
    &tables().scenarios
}
#[derive(Deserialize)]
pub(crate) struct MotorSettings {
    preset: u32,
    pub camera_offset: f32,
    pub speeds: [f32; 5],
    pub jump_rage: Option<f32>,
    pub team: Option<u8>,
    pub fall: FallSettings,
    pub crouch: f32,
}
#[derive(Deserialize)]
pub(crate) struct ChargeBox {
    pub offset: Vec3,
    pub extents: Vec3,
}
pub(crate) fn charge_box() -> &'static ChargeBox {
    &tables().charge
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(crate) struct FallSettings {
    pub enabled: u8,
    pub min_velocity: f32,
    pub power: f32,
    pub multiplier: f32,
    pub absolute: f32,
    pub immunity_time: f32,
    pub max_damage: f32,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Hearing {
    pub default_range: f32,
    pub ping_tolerance: f32,
    pub recent_footstep_range_multiplier: f32,
    pub recent_footstep_time: f32,
    pub focus_multiplier: f32,
    pub exhaustion_multiplier: f32,
    pub sustain: f32,
}
pub(crate) fn hearing() -> &'static Hearing {
    &tables().hearing
}
pub(crate) fn audio_distance(state: u8) -> f32 {
    tables().audio.get(&state).copied().unwrap_or_default()
}
impl MotorSettings {
    pub fn controller(&self) -> [f32; 6] {
        tables().controllers[&self.preset]
    }
}
pub(crate) fn settings(role: RoleTypeId) -> Option<&'static MotorSettings> {
    tables().motors.get(&(role as i8))
}
#[derive(Deserialize)]
struct Glyph {
    shape: u8,
    rooms: Vec<u8>,
    angles: Vec<f32>,
}
#[derive(Deserialize)]
struct Zone {
    zone: u8,
    height: f32,
    rooms: Vec<HashMap<u8, u32>>,
    atlases: Vec<Vec<[usize; 3]>>,
}
#[derive(Deserialize)]
struct Room {
    structures: Vec<structures::Point>,
    #[serde(default)]
    items: Vec<ItemSpawnpoint>,
    /// Active SinkholeSpawnpoints.
    #[serde(default)]
    sinkholes: Vec<(Vec3, [f32; 4])>,
    /// Scp2536Spawnpoints.
    #[serde(default)]
    trees: Vec<(Vec3, [f32; 4])>,
    /// The Scp559Spawnpoint and its HidePedestal.
    cake: Option<(Vec3, bool)>,
    /// PitItemDestroyer triggers: center, rotation, half size.
    #[serde(default)]
    pit_items: Vec<(Vec3, [f32; 4], Vec3)>,
    objects: Vec<Template>,
    sockets: Vec<Socket>,
    name: u8,
    shape: u8,
    special: bool,
    minimum: u32,
    maximum: u32,
    weight: f32,
    adjacent: f32,
}
#[derive(Deserialize)]
struct Part {
    glass: Option<geometry::glass::Config>,
    kind: String,
    interval: f32,
    initial: Vec<u8>,
    #[serde(default)]
    door: bool,
    phone: Option<String>,
    pose: Option<(Vec3, [f32; 4])>,
    stop: Option<(i32, Vec3, Vec3, Vec3)>,
    leaves: Option<u32>,
    /// The Animator of a BlastDoor or an exterior ElevatorDoor.
    rig: Option<rigs::Instance>,
    #[serde(default)]
    panels: Vec<elevators::Panel>,
    rays: Option<[Vec3; 2]>,
    /// Serialized DoorVariant, extension and button data (doors.rs).
    cfg: Option<doors::Config>,
    /// AirlockController `_doorA`, `_doorB`, lockdown duration and cooldown.
    airlock: Option<(u32, u32, f32, f32)>,
    /// EmergencyDoorRelease `_controlledDoor` and `_initialTimer`.
    release: Option<(u32, f32)>,
    /// InteractableCollider ids and verification points of a non-door interactable.
    #[serde(default)]
    colliders: Vec<(u8, Vec3)>,
    locker: Option<crate::inventory::lockers::Data>,
    #[serde(default)]
    prevent_blackouts: bool,
    activate: Option<u8>,
    generator: Option<generators::Settings>,
    emergency: Option<generators::Emergency>,
    scp914: Option<crate::scp914::Settings>,
    /// AudioLog _clipSkipSeconds and _audioDuration.
    log: Option<[f32; 2]>,
    /// Snowpile _regenerate and _regenerationDuration.
    snow: Option<(bool, f32)>,
    mice: Option<crate::mouse::Mice>,
    /// Trigger box of a BarbedWireHazard or MetalGateHazard: center, rotation, half size.
    trigger: Option<(Vec3, [f32; 4], Vec3)>,
}
impl Part {
    /// transform.position of a component with an extracted `pose`, which is
    /// relative to the room even when nested identities hold the component.
    fn world(&self, spawn: &Spawn) -> Vec3 {
        let local = self.pose.expect("component transform").0;
        (spawn.room_pose * rapier3d::prelude::Point::from(local)).coords.into()
    }
    /// Snowpile._remainingUses, after the pose set by ServerUpdate.
    fn snow_uses(&self) -> i32 {
        self.initial[28..].try_into().map_or(0, i32::from_le_bytes)
    }
}
#[derive(Deserialize)]
struct Template {
    point: Option<Vec3>,
    parts: Vec<Part>,
    local: Vec3,
    rotation: [f32; 4],
    scale: Vec3,
}
#[derive(Deserialize)]
struct Bounds {
    name: u8,
    zone: u8,
    shape: u8,
    point: Vec3,
    yaw: f32,
    variance: f32,
    size: [f32; 2],
    grid: [usize; 2],
    near: Vec<u8>,
    distance: f32,
}
fn tables() -> &'static Tables {
    static DATA: OnceLock<Tables> = OnceLock::new();
    DATA.get_or_init(|| serde_json::from_str(include_str!("../../../data/layout.json")).unwrap())
}

#[cfg(test)]
pub(crate) fn mice() -> &'static crate::mouse::Mice {
    let parts = tables().rooms.values().flat_map(|r| &r.objects).flat_map(|o| &o.parts);
    parts.filter_map(|p| p.mice.as_ref()).next().unwrap()
}

// Mono's seeded System.Random. Even Next(1) consumes a sample.
pub(crate) struct Random {
    state: [i32; 56],
    i: usize,
    j: usize,
}
impl Random {
    fn subtract(a: i32, b: i32) -> i32 {
        let n = a.wrapping_sub(b);
        if n < 0 {
            n + i32::MAX
        } else {
            n
        }
    }
    pub(crate) fn new(seed: i32) -> Self {
        let mut state = [0; 56];
        let mut last = 161803398 - seed.checked_abs().unwrap_or(i32::MAX);
        state[55] = last;
        let mut next = 1;
        for i in 1..55 {
            state[(21 * i) % 55] = next;
            (last, next) = (next, Self::subtract(last, next));
        }
        for _ in 0..4 {
            for i in 1..56 {
                state[i] = Self::subtract(state[i], state[1 + (i + 30) % 55]);
            }
        }
        Self { state, i: 0, j: 21 }
    }
    fn sample(&mut self) -> i32 {
        self.i = self.i % 55 + 1;
        self.j = self.j % 55 + 1;
        let value = Self::subtract(self.state[self.i], self.state[self.j]).min(i32::MAX - 1);
        self.state[self.i] = value;
        value
    }
    pub(crate) fn double(&mut self) -> f64 {
        self.sample() as f64 * (1. / i32::MAX as f64)
    }
    pub(crate) fn index(&mut self, n: usize) -> usize {
        (self.double() * n as f64) as usize
    }
}

// BoundsRoleSpawnpoint builds a permutation once and increments before reading.
struct SpawnGrid {
    positions: Vec<Vec3>,
    next: usize,
    yaw: f32,
    variance: f32,
}
impl SpawnGrid {
    fn new(b: &Bounds, room: &Placed, rng: &mut UnityRandom<impl crate::unity_random::Source>) -> Self {
        let center = room.world(b.point);
        let [w, l] = b.size;
        let [nx, nz] = b.grid;
        let (sin, cos) = room.yaw.to_radians().sin_cos();
        let (width, length) = (cos * w + sin * l, cos * l - sin * w);
        let (nx, nz) = if sin.abs() > 0.5 { (nz, nx) } else { (nx, nz) };
        let mut pool = Vec::with_capacity(nx * nz);
        for x in 0..nx {
            for z in 0..nz {
                pool.push([
                    center[0] + width * ((x as f32 + 0.5) / nx as f32 - 0.5),
                    center[1],
                    center[2] + length * ((z as f32 + 0.5) / nz as f32 - 0.5),
                ]);
            }
        }
        let positions = (0..pool.len())
            .map(|_| pool.remove(rng.index(pool.len())))
            .collect();
        Self {
            positions,
            next: 0,
            yaw: room.yaw.rem_euclid(360.) + b.yaw,
            variance: b.variance,
        }
    }
    fn sample(&mut self, rng: &mut UnityRandom<impl crate::unity_random::Source>) -> (Vec3, f32) {
        self.next = (self.next + 1) % self.positions.len();
        (
            self.positions[self.next],
            rng.float(self.yaw - self.variance, self.yaw + self.variance),
        )
    }
}

/// The space a [`ToyWaypoint`] claims.
enum Claim {
    /// AdminToyWaypoint: BoundsSize and Priority.
    Toy(Vec3, f32),
    /// LockerWaypoint.WorldspaceBounds (center and extents) while it moves.
    Drawer(Option<(Vec3, Vec3)>),
}
/// AdminToyWaypoint of a WaypointToy, or the LockerWaypoint of a drawer.
pub(crate) struct ToyWaypoint {
    id: u8,
    pub(crate) pose: geometry::Pose,
    claim: Claim,
}
impl ToyWaypoint {
    /// SqrDistanceTo of a toy that is not static, or of a drawer.
    fn score(&self, position: Vec3) -> Option<f32> {
        match &self.claim {
            Claim::Toy(bounds, priority) => {
                let local = self.pose.inverse_transform_point(&position.into()).coords;
                (0..3)
                    .all(|i| bounds[i] / 2. - local[i].abs() >= 0.)
                    .then(|| local.norm_squared() - priority * priority.abs())
            }
            Claim::Drawer(bounds) => bounds
                .as_ref()
                .is_some_and(|(center, half)| (0..3).all(|i| (position[i] - center[i]).abs() <= half[i]))
                .then_some(-1.),
        }
    }
}
struct Placed {
    key: u32,
    room: &'static Room,
    zone: u8,
    position: Vec3,
    yaw: f32,
    first: u32,
}
impl Placed {
    /// World poses of transforms of the room.
    fn poses(&self, local: &'static [(Vec3, [f32; 4])]) -> Vec<(Vec3, [f32; 4])> {
        let yaw = self.yaw.to_radians();
        let turn = rapier3d::na::UnitQuaternion::from_axis_angle(&rapier3d::prelude::Vector::y_axis(), yaw);
        let world = |&(at, rotation): &(Vec3, [f32; 4])| {
            let rotation = turn * geometry::pose([0.; 3], rotation).rotation;
            (self.world(at), rotation.coords.into())
        };
        local.iter().map(world).collect()
    }
    fn world(&self, [x, y, z]: Vec3) -> Vec3 {
        let (s, c) = self.yaw.to_radians().sin_cos();
        [
            self.position[0] + x * c + z * s,
            self.position[1] + y,
            self.position[2] + z * c - x * s,
        ]
    }
}
/// The places of the waypoints axis by axis, to find the nearest one.
#[derive(Default)]
struct Nearest {
    at: [Vec<f32>; 3],
    /// The squares of the distances up to which each one is certainly the nearest: less than halfway to the next one.
    calm: Vec<f32>,
    /// The last answers. Several parts of a frame ask where the same player is, and many players stand still.
    recent: Vec<std::cell::Cell<([u32; 3], u16)>>,
    /// The last answers in every part of the map. Most players stay with one for some time.
    around: Vec<std::cell::Cell<u16>>,
}
impl Nearest {
    const RECENT: usize = 512;
    const NOTHING: u16 = u16::MAX;
    fn new(waypoints: &[Vec3]) -> Self {
        let next = |i: usize| {
            let others = waypoints.iter().enumerate().filter(|&(j, _)| j != i);
            others.map(|(_, w)| distance2(*w, waypoints[i])).fold(f32::INFINITY, f32::min)
        };
        Self {
            calm: (0..waypoints.len()).map(|i| next(i) / 4. * 0.99).collect(),
            around: vec![std::cell::Cell::new(0); Self::RECENT],
            at: std::array::from_fn(|axis| waypoints.iter().map(|w| w[axis]).collect()),
            recent: vec![std::cell::Cell::new(([0; 3], Self::NOTHING)); Self::RECENT],
        }
    }
    /// The last of the nearest ones.
    fn find(&self, position: Vec3) -> usize {
        let key = position.map(f32::to_bits);
        let hash = key.iter().fold(0_u64, |h, &k| (h.rotate_left(5) ^ u64::from(k)).wrapping_mul(0x517C_C1B7_2722_0A95));
        let Some(slot) = self.recent.get(hash as usize >> 20 & (Self::RECENT - 1)) else { return 0 };
        let (known, index) = slot.get();
        if known == key && index != Self::NOTHING {
            return index.into();
        }
        let cell = position.iter().fold(0_u32, |h, &v| (h.rotate_left(5) ^ (v * 0.25).floor() as i32 as u32).wrapping_mul(0x9E37_79B1));
        let around = &self.around[cell as usize >> 16 & (Self::RECENT - 1)];
        let index = usize::from(around.get());
        if self.calm.get(index).is_some_and(|&calm| distance2(self.at.each_ref().map(|v| v[index]), position) < calm) {
            slot.set((key, index as u16));
            return index;
        }
        let [x, y, z] = &self.at;
        let count = x.len().min(y.len()).min(z.len()).min(256);
        let mut distances = [0_f32; 256];
        let mut least = f32::INFINITY;
        for (((d, x), y), z) in distances[..count].iter_mut().zip(&x[..count]).zip(&y[..count]).zip(&z[..count]) {
            let (x, y, z) = (x - position[0], y - position[1], z - position[2]);
            *d = x * x + y * y + z * z;
        }
        for &d in &distances[..count] {
            least = if d < least { d } else { least };
        }
        let index = distances[..count].iter().rposition(|&d| d == least).unwrap_or(0);
        around.set(index as u16);
        slot.set((key, index as u16));
        index
    }
}

fn distance2(a: Vec3, b: Vec3) -> f32 {
    a.into_iter().zip(b).map(|(a, b)| (a - b) * (a - b)).sum()
}

/// RoomCullingConnection of every spawned connector with a valid Link.
struct Link {
    pose: (Vec3, Vec3),
    rooms: [usize; 2],
}

#[derive(Default)]
pub(crate) struct Layout {
    cameras: cameras::Cameras,
    toy_waypoints: Vec<ToyWaypoint>,
    structures: structures::Distributor,
    lights: Vec<lights::Controller>,
    stations: Vec<workstations::Station>,
    generators: Vec<generators::Controller>,
    pub(crate) recontainer: recontainer::Recontainer,
    helicopter: Option<helicopter::Sequence>,
    surface: surface::Surface,
    room_coords: HashMap<[i32; 3], usize>,
    links: Vec<Link>,
    rooms: Vec<Placed>,
    pub(crate) elevators: Vec<elevators::Chamber>,
    waypoints: Vec<Vec3>,
    nearest: Nearest,
    surface_height: Option<f32>,
    /// Where the first room of each name is.
    named: HashMap<u8, Vec3>,
    stream: Vec<Spawn>,
    pub(crate) scene: geometry::Scene,
    pub(super) pending: Option<Vec<Component>>,
    guard: Option<(usize, usize)>,
    grids: HashMap<RoleTypeId, Vec<Vec<SpawnGrid>>>,
    /// DoorRandomInitialStateExtension results, drawn in Start order.
    opened: HashMap<doors::ObjectKey, bool>,
}

struct Spawn {
    doors: Vec<(usize, Vec<rapier3d::prelude::ColliderHandle>)>,
    /// Static colliders of a spawned (non-room) prefab.
    frames: Vec<rapier3d::prelude::ColliderHandle>,
    room_pose: geometry::Pose,
    walls: u8,
    asset: u32,
    template: &'static Template,
    position: Vec3,
    rotation: [f32; 4],
}
impl Layout {
    #[cfg(test)]
    pub fn generate(seed: i32) -> Self {
        Self::for_holiday(seed, Holiday::None)
    }
    fn for_holiday(seed: i32, holiday: Holiday) -> Self {
        let mut registered = HashMap::default();
        let mut next = 1;
        let mut layout = Self::default();
        let mut rng = Random::new(seed);
        let mut checkpoint = [0., 0.];
        for zone in &tables().zones {
            // Keep duplicate candidates for weighting, but share registration and instance counts.
            let rooms: Vec<_> = zone
                .rooms
                .iter()
                .map(|variants| {
                    let key = *variants.get(&(holiday as u8)).unwrap_or(&variants[&0]);
                    let room = &tables().rooms[&key];
                    let first = *registered.entry(key).or_insert_with(|| {
                        let start = next;
                        next += room.maximum.clamp(1, 12) * room.objects.len() as u32;
                        start
                    });
                    (key, room, first)
                })
                .collect();
            if zone.atlases.is_empty() {
                let (key, room, first) = rooms[0];
                layout.rooms.push(Placed {
                    key,
                    room,
                    zone: zone.zone,
                    first,
                    position: [0., zone.height, 0.],
                    yaw: 0.,
                });
                continue;
            }
            let atlas = &zone.atlases[rng.index(zone.atlases.len())];
            let mut cells = Vec::new();
            let mut center = [0., 0.];
            for &[x, z, index] in atlas {
                let glyph = &tables().glyphs[index];
                let angle = glyph.angles[rng.index(glyph.angles.len())];
                if glyph.shape == 2 && glyph.rooms.contains(&13) {
                    center[0] += x as f32 * 7.5;
                    center[1] += z as f32 * 7.5;
                }
                cells.push((x, z, glyph, angle));
            }
            if zone.zone == 2 {
                checkpoint = center;
            }
            for i in (1..cells.len()).rev() {
                cells.swap(i, rng.index(i + 1));
            }
            let mut previous = HashMap::<u32, Vec<(usize, usize)>>::default();
            for (x, z, glyph, mut yaw) in cells {
                let mut candidates = Vec::new();
                let mut total = 0.;
                let mut selected = None;
                for (i, &(key, room, _)) in rooms.iter().enumerate() {
                    let prior = previous.entry(key).or_default();
                    let count = prior.len() as u32;
                    if room.special == glyph.rooms.is_empty()
                        || (room.special && !glyph.rooms.contains(&room.name))
                        || room.shape != glyph.shape
                        || count >= room.maximum
                    {
                        continue;
                    }
                    if count < room.minimum {
                        selected = Some(i);
                        break;
                    }
                    let mut weight = room.weight;
                    for &(px, pz) in prior.iter() {
                        if x.abs_diff(px) + z.abs_diff(pz) == 1 {
                            weight *= room.adjacent;
                        }
                    }
                    total += weight;
                    candidates.push((i, total));
                }
                if selected.is_none() && total > 0. {
                    let roll = rng.double() * f64::from(total);
                    selected = candidates
                        .into_iter()
                        .find(|(_, cutoff)| roll <= f64::from(*cutoff))
                        .map(|v| v.0);
                }
                let Some(i) = selected else { continue };
                let (key, room, start) = rooms[i];
                let prior = previous.entry(key).or_default();
                let first = start + (room.objects.len() * prior.len()) as u32;
                prior.push((x, z));
                let mut position = [x as f32 * 15., zone.height, z as f32 * 15.];
                if zone.zone == 3 {
                    position[0] += checkpoint[0] - center[0] + 15.;
                    position[2] += checkpoint[1] - center[1];
                    yaw += 270.;
                }
                layout.rooms.push(Placed {
                    key,
                    room,
                    first,
                    position,
                    yaw,
                    zone: zone.zone,
                });
            }
        }
        for (i, placed) in layout.rooms.iter().enumerate() {
            layout.room_coords.insert(room_coords(placed.position), i);
            // RoomIdentifier._additionalPreCullingPoints. These four
            // sharedassets2 prefabs each register the adjacent -X grid cell.
            if matches!(placed.key, 407434 | 406220 | 391021 | 399234) {
                layout.room_coords.insert(room_coords(placed.world([-15., 0., 0.])), i);
            }
            for (index, t) in placed.room.objects.iter().enumerate() {
                if let Some(point) = t.point {
                    layout.waypoints.push(placed.world(point));
                }
                layout.stream.push(Spawn {
                    doors: Vec::new(),
                    frames: Vec::new(),
                    room_pose: placed.pose(),
                    walls: 0,
                    asset: placed.first + index as u32,
                    template: t,
                    position: t.local,
                    rotation: t.rotation,
                });
            }
        }
        for spawn in connectors::generate(&layout.rooms, seed) {
            if spawn.template.point.is_some() {
                layout.waypoints.push(spawn.position);
            }
            layout.link_rooms(&spawn);
            layout.stream.push(spawn);
        }
        layout.register_cameras();
        layout.nearest = Nearest::new(&layout.waypoints);
        layout.surface_height = layout.rooms.iter().find(|r| r.zone == 4).map(|r| r.position[1]);
        for r in &layout.rooms {
            layout.named.entry(r.room.name).or_insert(r.position);
        }
        layout
    }
    fn spawn_grids(&self, role: RoleTypeId, rng: &mut UnityRandom<impl crate::unity_random::Source>) -> Option<Vec<Vec<SpawnGrid>>> {
        let mut matches = Vec::new();
        for b in tables().spawns.get(&(role as i8))? {
            let mut grids = Vec::new();
            for p in &self.rooms {
                if p.room.name == 13
                    || (b.zone != 0 && b.zone != p.zone)
                    || (b.name != 0 && b.name != p.room.name)
                    || (b.shape != 0 && b.shape != p.room.shape)
                {
                    continue;
                }
                let grid = SpawnGrid::new(b, p, rng);
                if !grid.positions.is_empty() {
                    grids.push(grid);
                }
            }
            // FilterSpawnpointsByDistance calls TryGetSpawnpoint on each candidate.
            if b.distance > 0. && !b.near.is_empty() {
                grids.retain_mut(|grid| {
                    let (pos, _) = grid.sample(rng);
                    self.rooms.iter().any(|p| {
                        b.near.contains(&p.room.name)
                            && distance2(p.position, pos) < b.distance * b.distance
                    })
                });
            }
            if !grids.is_empty() {
                matches.push(grids);
            }
        }
        (!matches.is_empty()).then_some(matches)
    }
    pub(crate) fn skeleton_chamber(&self, local: Vec3) -> Option<(Vec3, f32)> {
        let room = self
            .rooms
            .iter()
            .find(|p| p.zone == 1 && p.room.name == 7)?;
        Some((room.world(local), room.yaw))
    }
    pub fn spawn(&mut self, role: RoleTypeId) -> Option<(Vec3, SpawnPoint)> {
        self.spawn_with(role, &mut crate::unity_random::stream())
    }
    pub(crate) fn spawn_with(
        &mut self,
        role: RoleTypeId,
        rng: &mut UnityRandom<impl crate::unity_random::Source>,
    ) -> Option<(Vec3, SpawnPoint)> {
        if !self.grids.contains_key(&role) {
            let grids = self.spawn_grids(role, rng)?;
            self.grids.insert(role, grids);
        }
        let groups = self.grids.get_mut(&role)?;
        let (group, room) = if role == RoleTypeId::FacilityGuard {
            *self.guard.get_or_insert_with(|| {
                let i = rng.index(groups.len());
                (i, rng.index(groups[i].len() - 1))
            })
        } else {
            // ScpStandardSpawnpoint calls its single RoomRoleSpawnpoint
            // directly, unlike StandardSpawnpointHandler.RandomItem().
            use RoleTypeId::*;
            let i = match role {
                Scp173 | Scp106 | Scp049 | Scp096 | Scp939 | Scp3114 | Scp953 | Flamingo
                | AlphaFlamingo | ZombieFlamingo | NtfFlamingo | ChaosFlamingo => 0,
                _ => rng.index(groups.len()),
            };
            (i, rng.index(groups[i].len()))
        };
        let (position, yaw) = groups[group][room].sample(rng);
        Some((position, self.relative(position, yaw)?))
    }
    pub(crate) fn relative(&self, position: Vec3, yaw: f32) -> Option<SpawnPoint> {
        let lift = self.elevators.iter().rev().find_map(|e| e.relative(position, yaw));
        if let Some(point) = self.relative_to_toy(position, yaw, lift.is_some()).or(lift) {
            return Some(point);
        }
        let index = self.nearest.find(position);
        let anchor = self.waypoints.get(index)?;
        Some(SpawnPoint {
            waypoint: u8::try_from(index + 32).ok()?,
            relative: std::array::from_fn(|axis| position[axis] - anchor[axis]),
            yaw,
        })
    }
    pub(crate) fn absolute(&self, waypoint: u8, relative: Vec3) -> Option<Vec3> {
        if let Some(toy) = self.toy_waypoint(waypoint) {
            return Some((toy.pose * rapier3d::prelude::Point::from(relative)).coords.into());
        }
        if waypoint < 32 {
            return self.elevator(waypoint).map(|e| e.absolute(relative));
        }
        let anchor = self.waypoints.get(usize::from(waypoint.checked_sub(32)?))?;
        Some(std::array::from_fn(|axis| anchor[axis] + relative[axis]))
    }
    pub(crate) fn toy_waypoint(&self, id: u8) -> Option<&ToyWaypoint> {
        self.toy_waypoints.iter().find(|w| w.id == id)
    }
    /// The AdminToyWaypoint that wins WaypointBase.ExtractWaypointData.
    fn relative_to_toy(&self, position: Vec3, yaw: f32, inside_lift: bool) -> Option<SpawnPoint> {
        let (toy, score) = self
            .toy_waypoints
            .iter()
            .filter_map(|w| Some((w, w.score(position)?)))
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        // ElevatorWaypoint.SqrDistanceTo is -1 inside the chamber.
        if inside_lift && score > -1. || self.waypoints.iter().any(|w| distance2(*w, position) < score) {
            return None;
        }
        let local = toy.pose.inverse_transform_point(&position.into());
        Some(SpawnPoint {
            waypoint: toy.id,
            relative: local.coords.into(),
            yaw: self.relative_yaw(toy.id, yaw),
        })
    }
    /// WaypointToy.OnStartServer with WaypointBase.FindFreeId, 0 when full.
    pub(crate) fn add_toy_waypoint(&mut self, pose: geometry::Pose, bounds: Vec3, priority: f32) -> u8 {
        self.add_waypoint(pose, Claim::Toy(bounds, priority))
    }
    /// The id LockerWaypoint.OnDoorSet assigns to a drawer and keeps.
    pub(crate) fn add_drawer_waypoint(&mut self, pose: geometry::Pose) -> u8 {
        self.add_waypoint(pose, Claim::Drawer(None))
    }
    /// The transform of a drawer, and its bounds while it moves.
    pub(crate) fn move_drawer(&mut self, id: u8, pose: geometry::Pose, bounds: Option<(Vec3, Vec3)>) {
        if let Some(drawer) = self.toy_waypoints.iter_mut().find(|w| w.id == id) {
            drawer.pose = pose;
            drawer.claim = Claim::Drawer(bounds);
        }
    }
    fn add_waypoint(&mut self, pose: geometry::Pose, claim: Claim) -> u8 {
        let rooms = 32..32 + self.waypoints.len();
        let used = |id: u8| {
            usize::from(id) <= self.elevators.len()
                || rooms.contains(&usize::from(id))
                || self.toy_waypoint(id).is_some()
        };
        let id = (1..u8::MAX).find(|&id| !used(id)).unwrap_or(0);
        if id != 0 {
            self.toy_waypoints.push(ToyWaypoint { id, pose, claim });
        }
        id
    }
    pub(crate) fn change_toy_waypoint(&mut self, id: u8, pose: geometry::Pose, bounds: Vec3, priority: f32) {
        if let Some(waypoint) = self.toy_waypoints.iter_mut().find(|w| w.id == id) {
            waypoint.pose = pose;
            waypoint.claim = Claim::Toy(bounds, priority);
        }
    }
    pub(crate) fn remove_toy_waypoint(&mut self, id: u8) {
        self.toy_waypoints.retain(|w| w.id != id);
    }
    /// The PitItemDestroyer triggers: world pose and half size.
    pub(crate) fn pit_items(&self) -> impl Iterator<Item = (geometry::Pose, Vec3)> + '_ {
        let boxes = |r: &'_ Placed| {
            let root = r.pose();
            r.room.pit_items.iter().map(move |&(at, rotation, half)| (root * geometry::pose(at, rotation), half))
        };
        self.rooms.iter().flat_map(boxes)
    }
    /// World poses of the HazardSpawnpointBase instances.
    pub(crate) fn sinkhole_spawnpoints(&self) -> Vec<(Vec3, [f32; 4])> {
        self.rooms.iter().flat_map(|r| r.poses(&r.room.sinkholes)).collect()
    }
    /// Scp2536Spawnpoint.Spawnpoints.
    pub(crate) fn tree_spawnpoints(&self) -> Vec<(Vec3, [f32; 4])> {
        self.rooms.iter().flat_map(|r| r.poses(&r.room.trees)).collect()
    }
    /// Scp559Spawnpoint.InstancesPerRoom: the position and HidePedestal.
    pub(crate) fn cake_spawnpoint(&self, room: usize) -> Option<(Vec3, bool)> {
        let placed = &self.rooms[room];
        placed.room.cake.map(|(at, hidden)| (placed.world(at), hidden))
    }
    /// ItemSpawnpointBase instances of the placed rooms with each room's
    /// position and yaw.
    /// ItemSpawnpointBase.Instances is filled in Start order. Here rooms are
    /// visited in placement order and spawnpoints in hierarchy order; the
    /// distributor picks among them at random, so the order never shows.
    pub(crate) fn item_spawnpoints(&self) -> Vec<(&'static ItemSpawnpoint, Vec3, f32)> {
        self.rooms
            .iter()
            .flat_map(|r| r.room.items.iter().map(move |i| (i, r.position, r.yaw)))
            .collect()
    }
    pub(crate) fn surface(&self, position: Vec3) -> bool {
        self.surface_height.is_some_and(|height| (position[1] - height).abs() < 100.)
    }
    pub(crate) fn inside_lift(&self, position: Vec3) -> bool {
        self.elevators.iter().any(|c| c.relative(position, 0.).is_some())
    }
    /// RoomIdentifier.RoomsByCoords lookup.
    pub(crate) fn room_by_coords(&self, position: Vec3) -> Option<usize> {
        self.room_coords.get(&room_coords(position)).copied()
    }
    /// The transform position and the world box of the room's MainCoords cell.
    pub(crate) fn room_grid(&self, index: usize) -> (Vec3, (Vec3, Vec3)) {
        let position = self.rooms[index].position;
        let cell = room_coords(position);
        let grid = [15f32, 100., 15.];
        let at = |sign: f32| std::array::from_fn(|i| (cell[i] as f32 + sign * 0.5) * grid[i]);
        (position, (at(-1.), at(1.)))
    }
    /// RoomIdentifier.WorldspaceBounds as minimum and maximum corners.
    pub(crate) fn room_bounds(&self, index: usize) -> (Vec3, Vec3) {
        static DATA: OnceLock<HashMap<u32, [Vec3; 2]>> = OnceLock::new();
        let data = DATA.get_or_init(|| serde_json::from_str(include_str!("../../../data/room_bounds.json")).unwrap());
        let placed = &self.rooms[index];
        let [lo, hi] = data.get(&placed.key).copied().unwrap_or_default();
        let (a, b) = (placed.world(lo), placed.world(hi));
        (std::array::from_fn(|i| a[i].min(b[i])), std::array::from_fn(|i| a[i].max(b[i])))
    }
    /// World positions of local points in the rooms of a zone, by RoomName.
    pub(crate) fn rooms_named(&self, zone: u8, points: &[(u8, Vec3)]) -> Vec<Vec3> {
        self.rooms
            .iter()
            .filter(|r| r.zone == zone)
            .filter_map(|r| points.iter().find(|p| p.0 == r.room.name).map(|p| r.world(p.1)))
            .collect()
    }
    pub(crate) fn room_at(&self, position: Vec3) -> Option<usize> {
        self.room_coords.get(&room_coords(position)).copied()
            .or_else(|| self.scene.raycast_room(position))
    }
    /// RoomUtils.TryFindRoom by RoomName: the first placed room's origin.
    pub(crate) fn room_position(&self, name: u8) -> Option<Vec3> {
        self.named.get(&name).copied()
    }
    pub(crate) fn room_count(&self) -> usize {
        self.rooms.len()
    }
    /// FacilityZone and transform position of a placed room.
    pub(crate) fn room_name(&self, index: usize) -> u8 {
        self.rooms[index].room.name
    }
    #[cfg(test)]
    pub(crate) fn room_key(&self, index: usize) -> u32 {
        self.rooms[index].key
    }
    /// RoomIdentifier.Zone.
    pub(crate) fn zone_of(&self, index: usize) -> u8 {
        self.rooms[index].zone
    }
    /// The RoomShape of a placed room and where it faces.
    pub(crate) fn room_shape(&self, index: usize) -> (u8, f32) {
        let r = &self.rooms[index];
        (r.room.shape, r.yaw)
    }
    pub(crate) fn room_info(&self, index: usize) -> (u8, Vec3) {
        let r = &self.rooms[index];
        (r.zone, r.position)
    }
    /// IRoomConnector.RegisterRooms and RoomCullingConnection.OnRoomsRegistered.
    fn link_rooms(&mut self, spawn: &Spawn) {
        let [x, y, z] = spawn.position;
        let mut rooms = Vec::new();
        for (dx, dz) in [(0., 1.), (0., -1.), (-1., 0.), (1., 0.)] {
            if let Some(&room) = self.room_coords.get(&room_coords([x + dx, y, z + dz])) {
                if !rooms.contains(&room) {
                    rooms.push(room);
                }
            }
        }
        if let Ok(rooms) = rooms.try_into() {
            let [i, j, k, w] = spawn.rotation;
            let forward = [2. * (i * k + w * j), 2. * (j * k - w * i), 1. - 2. * (i * i + j * j)];
            self.links.push(Link { pose: (spawn.position, forward), rooms });
        }
    }
    /// SafeLocationFinder.GetLocations: position and forward of the accepted
    /// connections, then of the doors that do not share a connection's pose.
    pub(crate) fn safe_locations(
        &self,
        connection: impl Fn([usize; 2]) -> bool,
        doors: impl Iterator<Item = (Vec3, Vec3)>,
    ) -> Vec<(Vec3, Vec3)> {
        let mut poses: Vec<_> = self.links.iter().filter(|l| connection(l.rooms)).map(|l| l.pose).collect();
        for door in doors {
            if !poses.iter().any(|p| distance2(p.0, door.0) < 1e-6 && distance2(p.1, door.1) < 1e-6) {
                poses.push(door);
            }
        }
        poses
    }
    pub(crate) fn room_zone(&self, position: Vec3) -> Option<u8> {
        self.rooms.get(self.room_at(position)?).map(|r| r.zone)
    }
}

pub(crate) fn room_coords([x, y, z]: Vec3) -> [i32; 3] {
    [x / 15., y / 100., z / 15.].map(|v| v.round_ties_even() as i32)
}

// Component payloads are immutable until gameplay changes their SyncVars.
struct Initial {
    bytes: Vec<u8>,
    masks: usize,
}
impl Behaviour for Initial {
    fn serialize(&self, w: &mut NetworkWriter, initial: bool, _: u64) -> Result<()> {
        if initial {
            w.write_bytes(&self.bytes);
        } else {
            for _ in 0..self.masks {
                w.write_u64(0);
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Registration {
    /// DoorVariant._serverDoorIdClock. Each Awake increments it once, even
    /// for a door that nested identities list twice.
    door: u8,
    door_ids: HashMap<doors::ObjectKey, u8>,
    /// The world positions of the LandlinePhones that share a prefab name, in
    /// Start order. A phone that nested identities list twice counts once.
    phones: HashMap<&'static str, Vec<Vec3>>,
}
impl Registration {
    fn new(stream: &[Spawn]) -> Self {
        let mut r = Self::default();
        for spawn in stream {
            for part in &spawn.template.parts {
                let Some(name) = part.phone.as_deref() else { continue };
                let position = part.world(spawn);
                let known = r.phones.entry(name).or_default();
                if !known.iter().any(|&p| crate::landline::same_phone(p, position)) {
                    known.push(position);
                }
            }
        }
        r
    }
    fn component(&mut self, part: &'static Part, spawn: &Spawn) -> Component {
        if matches!(part.kind.as_str(), "AlphaWarheadNukesitePanel" | "AlphaWarheadActivationPanel") {
            return Component::new(crate::state::WarheadPanel { enabled: part.initial[0] != 0 });
        }
        if part.glass.is_some() {
            return Component::new(geometry::glass::Glass::default());
        }
        if part.kind == "BlastDoor" {
            return Component::new(crate::state::BlastDoor::default());
        }
        if part.generator.is_some() {
            return Component::new(crate::state::Generator::from_prefab(part));
        }
        if part.kind == "WorkstationController" {
            return Component::new(crate::state::Workstation { status: part.initial[0] });
        }
        if part.kind == "RoomLightController" {
            return Component::new(crate::state::RoomLight::from_prefab(part));
        }
        if part.locker.is_some() {
            return Component::new(crate::state::LockerState {
                opened: u16::from_le_bytes(part.initial[..2].try_into().unwrap()),
                drawer: part.initial.get(2).map(|&b| b != 0),
            });
        }
        if part.kind == "HelicopterSequenceAnimator" {
            return Component::new(helicopter::Animator::default());
        }
        if part.kind == "SqueakSpawner" {
            return Component::new(crate::state::SqueakSpawner::default());
        }
        if part.kind == "EscapeBarrier" {
            return Component::new(surface::Barrier::default());
        }
        if part.kind == "Intercom" {
            return Component::new(crate::voice::Intercom::default());
        }
        if part.kind == "IntercomDisplay" {
            return Component::new(crate::voice::IntercomDisplay::default());
        }
        if part.scp914.is_some() {
            return Component::new(crate::state::Scp914Controller { knob: part.initial[0] });
        }
        if part.kind == "EnvironmentalAlarmSync" {
            return Component::new(crate::state::Alarm::default());
        }
        if part.kind == "TeslaGate" {
            return Component::new(crate::tesla::TeslaState::default());
        }
        let mut bytes = part.initial.clone();
        if part.door {
            let key = doors::object_key(part, spawn);
            let clock = &mut self.door;
            bytes[3] = *self.door_ids.entry(key).or_insert_with(|| {
                *clock = clock.wrapping_add(1).max(1);
                *clock
            });
            if part.stop.is_some() {
                return Component::new(elevators::DoorState(bytes));
            }
            if let Some(view) = doors::DoorView::new(part, &bytes) {
                return Component::new(view);
            }
        }
        if let Some(phone) = &part.phone {
            let known = &self.phones[phone.as_str()];
            let mut name = phone.clone();
            if known.len() > 1 {
                let position = part.world(spawn);
                let index = known.iter().position(|&p| crate::landline::same_phone(p, position)).unwrap();
                let codes="ALPHA BRAVO CHARLIE DELTA ECHO FOXTROT GOLF HOTEL INDIA JULIETT KILO LIMA MIKE NOVEMBER OSCAR PAPA QUEBEC ROMEO SIERRA TANGO UNIFORM VICTOR WHISKEY XRAY YANKEE ZULU";
                name.push(' ');
                name.push_str(
                    &codes
                        .split_whitespace()
                        .nth(index)
                        .map(str::to_owned)
                        .unwrap_or_else(|| index.to_string()),
                );
            }
            return Component::new(crate::landline::PhoneView::new(name));
        }
        if part.kind == "Snowpile" {
            let (p, q) = part.pose.expect("snowpile transform");
            let world = spawn.room_pose * geometry::pose(p, q);
            return Component::new(crate::state::Snowpile {
                position: world.translation.vector.into(),
                rotation: world.rotation.coords.into(),
                uses: part.snow_uses(),
            });
        }
        if part.rays.is_some() {
            bytes[0] = spawn.walls;
        }
        let masks = usize::from(!bytes.is_empty()) + usize::from(part.door && bytes.len() > 4);
        Component::new(Initial { bytes, masks })
    }
}
impl World {
    pub fn with_holiday(mut self, holiday: Holiday) -> Self {
        self.holiday = holiday;
        self
    }
    /// Lockers exist from their instantiation, before a door lets them spawn
    /// (netId 0).
    fn register_locker(&mut self, net: u32, component: usize, spawn: &Spawn) {
        let part = &spawn.template.parts[component];
        let Some(data) = &part.locker else {
            return;
        };
        let world = |p| (spawn.room_pose * rapier3d::prelude::Point::from(p)).coords.into();
        let colliders = part.colliders.iter().map(|&(id, p)| (id, world(p))).collect();
        self.inventory
            .lockers
            .register((net, component), &part.kind, data, spawn.room_pose, colliders, &self.layout.scene);
    }

    fn spawn_layout_identity(&mut self, srv: &mut Server, registration: &mut Registration, spawn: &Spawn) -> u32 {
        let t = spawn.template;
        let meta = t
            .parts
            .iter()
            .map(|p| ComponentMeta {
                sync_interval: p.interval,
                ..Default::default()
            })
            .collect();
        let mut id = Identity::new(spawn.asset, 0, meta)
            .with_transform(spawn.position, spawn.rotation)
            .named(t.parts.first().map_or("Room", |p| p.kind.as_str()));
        id.scale = t.scale;
        self.layout.pending = Some(
            t.parts
                .iter()
                .map(|p| registration.component(p, spawn))
                .collect(),
        );
        let net_id = srv.spawn(id, None, self);
        for (component, part) in t.parts.iter().enumerate() {
            if let Some(config) = &part.glass {
                self.layout.scene.bind_window((net_id, component), spawn.room_pose, config);
            }
            if let Some((center, rotation, half)) = part.trigger {
                let pose = spawn.room_pose * geometry::pose(center, rotation);
                let gate = (part.kind == "MetalGateHazard").then_some((net_id, component));
                self.hazards.triggers.add(pose, half.into(), gate);
            }
            match part.kind.as_str() {
                "AlphaWarheadNukesitePanel" | "AlphaWarheadActivationPanel" => {
                    self.warhead.bind_panel(net_id, component, &part.kind, &part.colliders, |p| {
                        (spawn.room_pose * rapier3d::prelude::Point::from(p)).coords.into()
                    });
                }
                "BlastDoor" => {
                    let rig = part.rig.expect("BlastDoor animator");
                    let mut door = rigs::Mover::new(rig, spawn.room_pose);
                    // BlastDoor.OnStartClient.
                    door.set(true);
                    self.warhead.blast_doors.push((net_id, component, door));
                }
                "TeslaGate" => {
                    let local = part.pose.expect("TeslaGate transform").0;
                    let world = spawn.room_pose * rapier3d::prelude::Point::from(local);
                    self.teslas.register(net_id, component, world.coords.into());
                }
                "EnvironmentalAlarmSync" => self.bind_alarm(net_id, component, spawn.room_pose),
                "Intercom" => self.intercom.component = Some((net_id, component)),
                "LandlinePhone" => {
                    self.landlines.register(net_id, component, part.world(spawn));
                }
                "AudioLog" => {
                    let world = |p| (spawn.room_pose * rapier3d::prelude::Point::from(p)).coords.into();
                    let colliders = part.colliders.iter().map(|&(id, p)| (id, world(p))).collect();
                    let settings = part.log.expect("AudioLog clip");
                    self.audio_logs.push(crate::audio_log::AudioLog::new(net_id, component, colliders, settings));
                }
                "Snowpile" => {
                    let world = |p| (spawn.room_pose * rapier3d::prelude::Point::from(p)).coords.into();
                    let colliders = part.colliders.iter().map(|&(id, p)| (id, world(p))).collect();
                    let growth = part.snow.filter(|s| s.0).map(|s| s.1);
                    self.register_snowpile(net_id, component, colliders, part.snow_uses(), growth);
                }
                "IntercomDisplay" => self.intercom.display = Some((net_id, component)),
                "PocketDimensionTeleport" => {
                    self.pocket.teleports.push(crate::pocket::Teleport {
                        position: part.world(spawn),
                        exit: false,
                    });
                }
                "RoomLightController" => self.bind_light(net_id, component, part, spawn),
                "WorkstationController" => self.bind_station(net_id, component, part, spawn),
                "Scp330Interobject" => {
                    if let Some(&(_, p)) = part.colliders.iter().rev().find(|c| c.0 == 0) {
                        let world = spawn.room_pose * rapier3d::prelude::Point::from(p);
                        self.register_scp330_bowl(net_id, component, world.coords.into());
                    }
                }
                "Scp079Generator" | "EmergencyGenerator" => self.bind_generator(srv, net_id, component, part, spawn),
                "SqueakSpawner" => {
                    let mice = part.mice.as_ref().expect("SqueakSpawner mice");
                    self.register_mice(net_id, component, &spawn.room_pose, mice);
                }
                "EscapeBarrier" => self.layout.surface.bind(net_id, component),
                "Scp914Controller" => {
                    if let Some(data) = &part.scp914 {
                        let doors = data.doors.map(|key| doors::sibling_key(key, spawn));
                        self.bind_scp914(net_id, component, data, doors, &part.colliders, spawn.room_pose);
                    }
                }
                _ => {}
            }
            if part.locker.is_some() {
                self.register_locker(net_id, component, spawn);
            }
        }
        if t.parts.first().is_some_and(|p| p.kind == "HelicopterSequenceAnimator") {
            self.layout.helicopter = Some(helicopter::Sequence::new(net_id, spawn.room_pose));
        }
        net_id
    }

    pub(crate) fn generate_layout(&mut self, srv: &mut Server, seed: i32) {
        self.relock_disguises();
        self.layout = Layout::for_holiday(seed, self.holiday);
        let chambers = self.layout.build_scene();
        let stream = std::mem::take(&mut self.layout.stream);
        self.inventory.lockers = Default::default();
        self.inventory.distributor = Default::default();
        self.teslas = Default::default();
        self.intercom = Default::default();
        self.landlines = Default::default();
        self.audio_logs.clear();
        self.snowpiles.clear();
        self.mouse = None;
        self.scp914 = None;
        self.pocket.teleports.clear();
        self.hazards.map = Default::default();
        self.hazards.triggers = Default::default();
        self.clear_scp330_bowls();
        let mut registration = Registration::new(&stream);
        registration.door = self.doors.clock;
        self.doors.reset();
        let mut ids = Vec::with_capacity(stream.len());
        for spawn in stream {
            let net_id = self.spawn_layout_identity(srv, &mut registration, &spawn);
            self.layout.scene.bind_doors(net_id, &spawn);
            self.bind_door_views(net_id, &spawn);
            ids.push(net_id);
        }
        self.doors.clock = registration.door;
        self.finish_doors();
        self.containment_gates(false,true);
        // PocketDimensionTeleport.OnInstancesUpdated.
        self.randomize_teleports();
        self.spawn_chambers(srv, chambers, &ids);
        self.fill_lockers(srv);
        self.spawn_scp244(srv);
        self.spawn_holidays(srv, seed);
        self.layout.structures.started = srv.local_time();
    }
}

#[test]
fn seeded_layout_and_spawn_anchors() {
    let mut rng = Random::new(1);
    assert_eq!(
        [rng.sample(), rng.sample(), rng.sample()],
        [534011718, 237820880, 1002897798]
    );
    // A plugin may choose any number. System.Random takes it without its sign.
    for (seed, same) in [(-7, 7), (i32::MIN, i32::MAX), (i32::MIN + 1, i32::MAX)] {
        assert_eq!(Random::new(seed).sample(), Random::new(same).sample());
    }
    for seed in (1..=256).chain([123456, i32::MAX]) {
        let mut layout = Layout::generate(seed);
        assert!(layout.waypoints.len() <= 224);
        for role in [
            RoleTypeId::ClassD,
            RoleTypeId::Scientist,
            RoleTypeId::FacilityGuard,
            RoleTypeId::Scp173,
            RoleTypeId::Scp049,
            RoleTypeId::Scp106,
            RoleTypeId::Scp096,
            RoleTypeId::Scp939,
            RoleTypeId::Scp953,
        ] {
            let (position, point) = layout
                .spawn(role)
                .unwrap_or_else(|| panic!("missing {role:?} spawn for {seed}"));
            for (axis, v) in position.iter().enumerate() {
                assert!(
                    (v - layout.waypoints[point.waypoint as usize - 32][axis]
                        - point.relative[axis])
                        .abs()
                        < 0.001
                );
                assert!(
                    point.relative[axis].abs() < 128.,
                    "{seed} {role:?} {position:?} {point:?}"
                );
            }
        }
    }
}

#[test]
fn registration_streams() {
    for (seed, holiday, total, rooms, points, digest) in [
        (1, Holiday::None, 604, 469, 146, 0x1323656e1de1d444),
        (123456, Holiday::None, 603, 468, 142, 0x7604cab7d0ec0710),
        (1, Holiday::Christmas, 557, 420, 140, 0x5c7b3291b89a6343),
        (1, Holiday::Halloween, 604, 469, 146, 0x1323656e1de1d444),
    ] {
        let layout = Layout::for_holiday(seed, holiday);
        let ids: Vec<_> = layout.stream.iter().map(|s| s.asset).collect();
        let hash = ids
            .iter()
            .flat_map(|id| id.to_le_bytes())
            .fold(0xcbf29ce484222325u64, |v, b| {
                (v ^ u64::from(b)).wrapping_mul(0x100000001b3)
            });
        let embedded = ids.iter().take_while(|&&id| id < 100000).count();
        assert_eq!(
            (ids.len(), embedded, layout.waypoints.len(), hash),
            (total, rooms, points, digest)
        );
        let surface = layout.rooms.iter().find(|r| r.zone == 4).unwrap();
        let count = if matches!(holiday, Holiday::Christmas) {
            28
        } else {
            65
        };
        assert_eq!(surface.room.objects.len(), count);
        assert!(ids.windows(count).any(|window| window
            .iter()
            .copied()
            .eq(surface.first..surface.first + count as u32)));
        assert_eq!(ids[embedded], 1883254029);
        // SpawnableRoom reserves at most 12 copies even for MaxAmount=15.
        // The 13th Christmas T-cross in seed 1 overlaps the next range.
        let collisions = if matches!(holiday, Holiday::Christmas) {
            1
        } else {
            0
        };
        assert_eq!(
            ids[..embedded]
                .iter()
                .collect::<crate::HashSet<_>>()
                .len(),
            embedded - collisions
        );
        let mut registration = Registration::new(&layout.stream);
        // DoorId counts DoorVariant.Awake calls. A checkpoint sub-door is
        // listed by the checkpoint identity and by its own, but awakes once.
        let mut objects = HashMap::default();
        let mut views = 0;
        for (spawn, part) in layout
            .stream
            .iter()
            .flat_map(|s| s.template.parts.iter().map(move |p| (s, p)))
        {
            let mut w = NetworkWriter::new();
            registration
                .component(part, spawn)
                .behaviour
                .serialize(&mut w, true, 0)
                .unwrap();
            if part.door {
                let next = objects.len();
                let index = *objects
                    .entry(doors::object_key(part, spawn))
                    .or_insert(next);
                assert_eq!(w.as_slice()[3], (index % 255 + 1) as u8);
                views += 1;
            }
        }
        assert!(objects.len() > 100 && views > objects.len());
    }
}

#[test]
fn christmas_snowpiles_send_placed_pose_and_remaining_uses() {
    let layout = Layout::for_holiday(1, Holiday::Christmas);
    let mut registration = Registration::new(&layout.stream);
    let mut rotated = 0;
    let mut spawns = layout.stream.iter();
    for room in &layout.rooms {
        for _ in &room.room.objects {
            let spawn = spawns.next().unwrap();
            for part in &spawn.template.parts {
                if part.kind != "Snowpile" {
                    continue;
                }
                let (local, [x, y, z, w]) = part.pose.unwrap();
                let (s, c) = (room.yaw.to_radians() / 2.).sin_cos();
                let expected = [c * x + s * z, c * y + s * w, c * z - s * x, c * w - s * y];
                let mut writer = NetworkWriter::new();
                registration
                    .component(part, spawn)
                    .behaviour
                    .serialize(&mut writer, true, 0)
                    .unwrap();
                let data = writer.as_slice();
                assert_eq!(&data[28..], &3i32.to_le_bytes());
                for (raw, value) in data[..28]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(room.world(local).into_iter().chain(expected))
                {
                    assert!((f32::from_le_bytes(*raw) - value).abs() < 0.0001);
                }
                rotated += usize::from(room.yaw != 0.);
            }
        }
    }
    assert!(rotated > 0);
}

#[test]
fn stock_spawn_handler_stream() {
    let mut map = Layout::generate(1);
    let mut rng = UnityRandom::seed(1234);
    // One 1x1 permutation, then room and yaw on each SCP spawn.
    // Two 7x1 permutations, then group, room and yaw on each human spawn.
    for role in [RoleTypeId::Scp173, RoleTypeId::ClassD] {
        map.spawn_with(role, &mut rng).unwrap();
        map.spawn_with(role, &mut rng).unwrap();
    }
    assert_eq!(rng.0, [4266042159, 2642301593, 1674312536, 733387434]);
}
