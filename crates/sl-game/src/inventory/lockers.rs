//! Locker, LockerChamber and the MicroHID pedestal placed inside room prefabs.
use crate::sleepers::{Sleeper, Sleepers};
use crate::HashMap;
use super::{pickups::Info, template, ItemType, World};
use crate::layout::{
    doors::{permissions::Requester, Policy},
    geometry::{pose, slot, Pose, Scene, INTERACTABLE},
    rigs::{Instance, Mover},
};
use rapier3d::{
    parry::bounding_volume::BoundingVolume,
    prelude::{ColliderHandle, Point as Point3, Vector},
};
use serde::Deserialize;
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, rpc::function_hash, NetworkWriter};
use sl_plugin::{api::{self, Player}, types::LockerKind};

const DENIED_RPC: &str = "System.Void MapGeneration.Distributors.Locker::RpcPlayDenied(System.Byte,Interactables.Interobjects.DoorUtils.DoorPermissionFlags)";
const DRAWER_MESSAGE: &str = "RelativePositioning.LockerWaypoint+LockerWaypointAssignMessage";
const DENIED_COOLDOWN: f32 = 1.;
/// MicroHIDPedestal._hidDoor and its disconnect limits.
const HID_DOOR: &str = "HID_CHAMBER";
const DISCONNECT_OFFSET_SQR: f32 = 0.0001;
const DISCONNECT_ROTATION_DOT: f32 = 0.99;

/// Serialized Locker fields.
#[derive(Deserialize)]
pub(crate) struct Data {
    chambers: Vec<ChamberData>,
    drawer: Option<f32>,
    /// PersonnelLockerLoot: Chance and its items with their Count.
    personnel: Vec<(f32, Vec<(i32, u16)>)>,
    /// ExperimentalWeaponLocker._globalLimits.
    limits: Vec<(i32, u32)>,
    /// LockerLoot: TargetItem, RemainingUses, MaxPerChamber, ProbabilityPoints, MinPerChamber.
    loot: Vec<(i32, i32, i32, i32, i32)>,
    min: i32,
    max: i32,
}

#[derive(Deserialize)]
struct ChamberData {
    accept: Vec<i32>,
    perms: u16,
    /// SpawnOnFirstChamberOpening.
    first: bool,
    points: Vec<Option<crate::layout::LocalPose>>,
    /// PrecisionLockerChamber._spawnpointOverrides.
    overrides: Vec<(Vec<i32>, crate::layout::LocalPose)>,
    /// _animator, and its bone (or -1) above each spawnpoint, then override.
    #[serde(default)]
    rig: Option<Instance>,
    bones: Vec<i32>,
    /// LockerWaypoint: transform, _localBounds center and extents. Its bone
    /// follows those of the spawnpoints.
    waypoint: Option<(crate::layout::LocalPose, [f32; 3], [f32; 3])>,
    time: f32,
    /// RequesterLogSignature.
    signature: String,
}

/// A world position and rotation.
type WorldPose = ([f32; 3], [f32; 4]);
fn components(p: &Pose) -> WorldPose {
    let r = p.rotation;
    (p.translation.vector.into(), [r.i, r.j, r.k, r.w])
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Locker,
    MicroHid,
    Experimental,
    Personnel,
}

/// A resting world pose and the bone that carries it.
type Point = (Pose, Option<u8>);
/// A pickup of a chamber, parented to the bone above its spawnpoint.
type Content = (u32, Option<u8>);

/// A LockerWaypoint, which carries every pickup in a moving drawer.
struct Drawer {
    rest: Pose,
    bone: Option<u8>,
    center: Vector<f32>,
    extents: Vector<f32>,
    /// _prevWaypointId.
    id: Option<u8>,
    moving: bool,
    /// _adoptedPickups.
    adopted: Vec<u32>,
}
impl Drawer {
    /// The transform, and WorldspaceBounds (center and extents).
    fn world(&self, mover: Option<&Mover>) -> (Pose, ([f32; 3], [f32; 3])) {
        let moved = self.bone.and_then(|b| Some(mover?.delta(None, b))).unwrap_or_else(Pose::identity);
        let pose = moved * self.rest;
        let center = pose * Point3::from(self.center);
        (pose, (center.coords.into(), (pose.rotation * self.extents).abs().into()))
    }
}
fn inside((center, half): &([f32; 3], [f32; 3]), at: Vector<f32>) -> bool {
    (0..3).all(|i| (at[i] - center[i]).abs() <= half[i])
}

struct Chamber {
    data: &'static ChamberData,
    points: Vec<Point>,
    overrides: Vec<(&'static [i32], Point)>,
    drawer: Option<Drawer>,
    mover: Option<Mover>,
    open: bool,
    ever_opened: bool,
    /// Pickups spawned from this chamber (LockerChamber.Content).
    content: Vec<Content>,
    to_spawn: Vec<ToSpawn>,
    cooldown: f32,
}

/// LockerChamber.ToBeSpawned.
#[derive(Clone, Copy)]
struct ToSpawn {
    kind: ItemType,
    /// Serial drawn by the PickupSyncInfo.
    created: u16,
    point: Point,
    /// AmmoPickup.SavedAmmo, 0 for the prefab value.
    ammo: u16,
}

pub(crate) struct Locker {
    /// 0 until the structure spawns.
    net: u32,
    position: [f32; 3],
    component: usize,
    kind: Kind,
    data: &'static Data,
    chambers: Vec<Chamber>,
    /// Remaining uses per loot entry.
    uses: Vec<i32>,
    /// InteractableColliders and their verification points.
    colliders: Vec<(u8, [f32; 3])>,
    solids: Vec<ColliderHandle>,
    opened: u16,
    denied: f32,
    drawer_cooldown: f32,
    /// MicroHIDPedestal: _trackedPickup with its spawn pose, and !_hasHidDoorOpened.
    tracked: Option<(u32, WorldPose)>,
    hid_locked: bool,
}

impl Sleeper for Locker {
    fn rests(&self) -> bool {
        let still = |c: &Chamber| {
            c.cooldown <= 0. && c.mover.as_ref().is_none_or(Mover::idle) && !c.drawer.as_ref().is_some_and(|d| d.moving)
        };
        self.denied <= 0. && self.drawer_cooldown <= 0. && self.tracked.is_none() && self.chambers.iter().all(still)
    }
}

#[derive(Default)]
pub(crate) struct Lockers {
    list: Sleepers<Locker>,
    filled: usize,
    by_net: HashMap<u32, usize>,
    /// ExperimentalWeaponLocker.GloballySpawned.
    globally: HashMap<i32, u32>,
    /// The colliders that open something: the locker, the chamber and whether it is a keypad.
    buttons: HashMap<ColliderHandle, (usize, usize, bool)>,
}
impl Lockers {
    pub(crate) fn contains(&self, net: u32) -> bool {
        self.by_net.contains_key(&net)
    }
    /// How many lockers there are.
    pub(crate) fn count(&self) -> usize {
        self.list.len()
    }
    pub(crate) fn chambers(&self, locker: usize) -> Option<usize> {
        self.list.get(locker).map(|l| l.chambers.len())
    }
    pub(crate) fn position(&self, locker: usize) -> Option<[f32; 3]> {
        self.list.get(locker).map(|l| l.position)
    }
    /// Whether a chamber is open, its permissions and the pickups put into it.
    pub(crate) fn chamber(&self, locker: usize, chamber: usize) -> Option<(bool, u16, Vec<u32>)> {
        let c = self.list.get(locker)?.chambers.get(chamber)?;
        Some((c.open, c.data.perms, c.content.iter().map(|c| c.0).collect()))
    }
    pub(crate) fn sort(&self, locker: usize) -> Option<LockerKind> {
        let l = self.list.get(locker)?;
        Some(match l.kind {
            Kind::MicroHid => LockerKind::MicroHid,
            Kind::Experimental => LockerKind::ExperimentalWeapon,
            Kind::Personnel => LockerKind::Personnel,
            Kind::Locker if l.data.drawer.is_some() => LockerKind::Pedestal,
            // Every prefab has its own number of chambers.
            Kind::Locker => match l.chambers.len() {
                1 => LockerKind::Scp127,
                3 => LockerKind::WallCabinet,
                5 | 7 => LockerKind::RifleRack,
                10 => LockerKind::WeaponGrid,
                _ => LockerKind::Standard,
            },
        })
    }
    /// LockerChamber.CanInteract. A chamber without an animator has no door.
    pub(crate) fn chamber_ready(&self, locker: usize, chamber: usize) -> bool {
        let chamber = self.list.get(locker).and_then(|l| l.chambers.get(chamber));
        chamber.is_some_and(|c| c.data.rig.is_some() && c.cooldown <= 0.)
    }
    /// The locker and chamber a collider opens, and whether it is a keypad.
    pub(crate) fn button(&self, collider: ColliderHandle) -> Option<(usize, usize, bool)> {
        self.buttons.get(&collider).copied()
    }
    /// The colliders of the locker instantiated at `position`.
    pub(crate) fn solids(&mut self, position: [f32; 3], handles: Vec<ColliderHandle>, scene: &Scene) {
        let Some(l) = self.list.iter().rposition(|l| l.position == position) else { return };
        if self.list[l].data.drawer.is_some() {
            // The keypad of a pedestal is its only collider on the Default layer.
            let keypads = handles.iter().filter(|&&h| scene.flagged(h, INTERACTABLE) && scene.layer(h) == 0);
            self.buttons.extend(keypads.map(|&h| (h, (l, 0, true))));
        }
        self.list[l].solids = handles;
    }
    /// Registers an instantiated locker, or the netId it later spawns with.
    pub(crate) fn register(
        &mut self,
        (net, component): (u32, usize),
        kind: &str,
        data: &'static Data,
        root: Pose,
        colliders: Vec<(u8, [f32; 3])>,
        scene: &Scene,
    ) {
        let position = root.translation.vector.into();
        if let Some(l) = self.list.iter().position(|l| l.net == 0 && l.position == position) {
            self.list[l].net = net;
            self.by_net.insert(net, l);
            return;
        }
        let kind = match kind {
            "Locker" | "PedestalScpLocker" => Kind::Locker,
            "MicroHIDPedestal" => Kind::MicroHid,
            "ExperimentalWeaponLocker" => Kind::Experimental,
            "PersonnelLocker" => Kind::Personnel,
            _ => return,
        };
        let chambers = data
            .chambers
            .iter()
            .map(|c| {
                let mut bones = c.bones.iter().map(|&b| u8::try_from(b).ok());
                let mut world = |&(p, q): &crate::layout::LocalPose| (root * pose(p, q), bones.next().flatten());
                Chamber {
                data: c,
                points: c.points.iter().flatten().map(&mut world).collect(),
                overrides: c.overrides.iter().map(|(items, p)| (items.as_slice(), world(p))).collect(),
                drawer: c.waypoint.as_ref().map(|(p, center, extents)| {
                    let (rest, bone) = world(p);
                    let (center, extents) = ((*center).into(), (*extents).into());
                    Drawer { rest, bone, center, extents, id: None, moving: false, adopted: Vec::new() }
                }),
                mover: c.rig.map(|rig| Mover::new(rig, root)),
                open: false,
                ever_opened: false,
                content: Vec::new(),
                to_spawn: Vec::new(),
                cooldown: 0.,
                }
            })
            .collect();
        if net != 0 {
            self.by_net.insert(net, self.list.len());
        }
        // Every chamber has its own animator, which moves the colliders of its door.
        let l = self.list.len();
        for (c, rig) in data.chambers.iter().enumerate().filter_map(|(c, d)| Some((c, d.rig?))) {
            let doors = scene.rigged(&slot(rig, &root)).filter(|&h| scene.flagged(h, INTERACTABLE));
            self.buttons.extend(doors.map(|h| (h, (l, c, false))));
        }
        self.list.push(Locker {
            net,
            position,
            component,
            kind,
            data,
            chambers,
            uses: data.loot.iter().map(|l| l.1).collect(),
            colliders,
            solids: Vec::new(),
            opened: 0,
            denied: 0.,
            drawer_cooldown: 0.,
            tracked: None,
            hid_locked: false,
        });
    }
}

impl World {
    /// BaseLocker.Update on the first frame: ServerFillChambers, then SetDoor
    /// opens every chamber without an animator.
    pub(crate) fn fill_lockers(&mut self, srv: &mut Server) {
        let end = self.inventory.lockers.list.len();
        let start = std::mem::replace(&mut self.inventory.lockers.filled, end);
        for l in start..end {
            match self.inventory.lockers.list[l].kind {
                Kind::Locker | Kind::Experimental => self.fill_locker(srv, l),
                Kind::Personnel => self.fill_personnel(srv, l),
                Kind::MicroHid => {
                    self.chamber_spawn_item(srv, l, 0, ItemType::MicroHID, 1, 0);
                    // MicroHIDPedestal.ServerFillChambers: the pickup stays locked.
                    let locker = &self.inventory.lockers.list[l];
                    let Some(&(net, _)) = locker.chambers[0].content.first() else {
                        continue;
                    };
                    let pose = components(&locker.chambers[0].points[0].0);
                    let locker = &mut self.inventory.lockers.list[l];
                    locker.tracked = Some((net, pose));
                    locker.hid_locked = true;
                    if let Some(serial) = self.pickup(net).map(|p| p.info.serial) {
                        self.micro_register_pickup(srv, serial);
                    }
                }
            }
            for c in 0..self.inventory.lockers.list[l].chambers.len() {
                if !self.inventory.lockers.list[l].chambers[c].data.rig.is_some() {
                    self.chamber_set_door(srv, l, c, true);
                }
            }
        }
    }

    /// Locker.ServerFillChambers.
    fn fill_locker(&mut self, srv: &mut Server, l: usize) {
        let locker = &self.inventory.lockers.list[l];
        let mut list: Vec<usize> = (0..locker.chambers.len()).collect();
        let data = locker.data;
        if data.min != 0 && data.max >= data.min {
            let remove = list.len() as i32 - crate::unity_random::stream().int(data.min, data.max + 1);
            for _ in 0..remove {
                let i = crate::unity_random::stream().index(list.len());
                list.remove(i);
            }
        }
        let experimental = locker.kind == Kind::Experimental;
        for c in list {
            if experimental {
                self.fill_experimental(srv, l, c);
            } else {
                self.fill_chamber(srv, l, c);
            }
        }
    }

    /// ExperimentalWeaponLocker.FillChamber.
    fn fill_experimental(&mut self, srv: &mut Server, l: usize, c: usize) {
        let lockers = &self.inventory.lockers;
        let data = lockers.list[l].data;
        let under_limit = |item: &i32| {
            let limit = data.limits.iter().find(|limit| limit.0 == *item);
            limit.is_none_or(|limit| lockers.globally.get(item).copied().unwrap_or_default() < limit.1)
        };
        let items: Vec<i32> = data.loot.iter().map(|loot| loot.0).filter(under_limit).collect();
        if items.is_empty() {
            return;
        }
        let item = items[crate::unity_random::stream().index(items.len())];
        *self.inventory.lockers.globally.entry(item).or_default() += 1;
        if let Some(kind) = ItemType::from_i32(item) {
            self.chamber_spawn_item(srv, l, c, kind, 1, 0);
        }
    }

    /// PersonnelLocker.ServerFillChambers and FillChamber.
    fn fill_personnel(&mut self, srv: &mut Server, l: usize) {
        let data = self.inventory.lockers.list[l].data;
        if data.personnel.is_empty() {
            return;
        }
        for c in 0..self.inventory.lockers.list[l].chambers.len() {
            let mut roll = crate::unity_random::stream().value();
            let chosen = data.personnel.iter().find(|loot| {
                roll -= loot.0;
                roll <= 0.
            });
            let accept = &self.inventory.lockers.list[l].chambers[c].data.accept;
            for &(item, count) in chosen.map_or(&[][..], |loot| &loot.1) {
                let Some(kind) = ItemType::from_i32(item) else {
                    continue;
                };
                if !accept.is_empty() && !accept.contains(&item) {
                    continue;
                }
                if template(kind).is_some_and(|t| t.category == super::CATEGORY_AMMO) {
                    self.chamber_spawn_item(srv, l, c, kind, 1, count);
                } else {
                    self.chamber_spawn_item(srv, l, c, kind, i32::from(count), 0);
                }
            }
        }
    }

    /// Locker.FillChamber.
    fn fill_chamber(&mut self, srv: &mut Server, l: usize, c: usize) {
        let locker = &self.inventory.lockers.list[l];
        let accept = &locker.chambers[c].data.accept;
        let mut list = Vec::new();
        for (i, loot) in locker.data.loot.iter().enumerate() {
            if locker.uses[i] > 0 && (accept.is_empty() || accept.contains(&loot.0)) {
                for _ in 0..=loot.3 {
                    list.push(i);
                }
            }
        }
        if list.is_empty() {
            return;
        }
        let i = list[crate::unity_random::stream().index(list.len())];
        let (item, _, max, _, min) = locker.data.loot[i];
        let amount = crate::unity_random::stream().int(min, max + 1);
        if let Some(kind) = ItemType::from_i32(item) {
            self.chamber_spawn_item(srv, l, c, kind, amount, 0);
        }
        self.inventory.lockers.list[l].uses[i] -= 1;
    }

    /// LockerChamber.SpawnItem: locked pickups, spawned now or at the first opening.
    #[allow(clippy::too_many_arguments)]
    fn chamber_spawn_item(&mut self, srv: &mut Server, l: usize, c: usize, kind: ItemType, amount: i32, ammo: u16) {
        let Some(t) = template(kind) else {
            return;
        };
        if t.pickup.is_none() {
            return;
        }
        for i in 0..amount.max(0) as usize {
            let chamber = &self.inventory.lockers.list[l].chambers[c];
            // PrecisionLockerChamber.GetSpawnpoint, then LockerChamber's.
            let special = chamber.overrides.iter().find(|o| o.0.contains(&(kind as i32))).map(|o| o.1);
            let Some(point) = special.or_else(|| chamber.points.get(i % chamber.points.len().max(1)).copied()) else {
                return;
            };
            let first = chamber.data.first;
            let position = components(&point.0).0.into();
            let Some(asked) = ask!(self, srv, ItemSpawning { kind, position }) else {
                continue;
            };
            let kind = asked.kind;
            let Some(t) = template(kind).filter(|t| t.pickup.is_some()) else {
                continue;
            };
            let serial = self.inventory.next_serial();
            if t.firearm.is_some() {
                self.distribute_firearm(srv, serial, kind, None);
            }
            let item = ToSpawn { kind, created: serial, point, ammo };
            if first {
                let (position, rotation) = components(&point.0);
                self.settle_unspawned(serial, kind, position, rotation);
                self.inventory.lockers.list[l].chambers[c].to_spawn.push(item);
            } else if let Some(net) = self.spawn_locker_pickup(srv, item, point.0, true) {
                self.inventory.lockers.list[l].chambers[c].content.push((net, point.1));
            }
        }
    }

    /// ItemDistributor.SpawnPickup keeps Locked and draws the final serial.
    fn spawn_locker_pickup(&mut self, srv: &mut Server, item: ToSpawn, at: Pose, locked: bool) -> Option<u32> {
        let ToSpawn { kind, created, ammo, .. } = item;
        let weight = template(kind)?.weight;
        let serial = self.inventory.next_serial();
        self.rename_map_gun(srv, created, serial);
        let flags = if locked { Info::LOCKED } else { 0 };
        let (position, rotation) = components(&at);
        let info = Info { kind, serial, weight, flags };
        let net = self.spawn_pickup(srv, info, position, rotation, |extra| {
            if let (super::pickups::Extra::Ammo(saved), 1..) = (extra, ammo) {
                *saved = ammo;
            }
        })?;
        let frozen = !self.layout.unfrozen();
        if let Some(body) = self.inventory.pickups.bodies.get_mut(&net) {
            // LockerChamber.SpawnItem: BodiesToUnfreeze.
            body.frozen = frozen;
        }
        tell!(self, srv, ItemSpawned { pickup: api::Pickup(net), kind });
        Some(net)
    }

    fn set_locked(&mut self, net: u32, locked: bool) {
        if let Some(info) = self.pickup(net).map(|p| p.info) {
            let flags = if locked { info.flags | Info::LOCKED } else { info.flags & !Info::LOCKED };
            self.set_pickup_info(net, Info { flags, ..info });
        }
    }

    /// LockerChamber.SetDoor.
    fn chamber_set_door(&mut self, srv: &mut Server, l: usize, c: usize, open: bool) {
        let chamber = &mut self.inventory.lockers.list[l].chambers[c];
        if chamber.open == open {
            return;
        }
        chamber.open = open;
        if let Some(mover) = &mut chamber.mover {
            mover.set(open);
        }
        if chamber.data.rig.is_some() {
            chamber.cooldown = chamber.data.time;
        }
        if open && !std::mem::replace(&mut chamber.ever_opened, true) {
            self.chamber_first_open(srv, l, c);
        }
        self.start_drawer(srv, l, c);
    }

    /// LockerChamber.OnFirstTimeOpen.
    fn chamber_first_open(&mut self, srv: &mut Server, l: usize, c: usize) {
        let chamber = &mut self.inventory.lockers.list[l].chambers[c];
        let content = chamber.content.clone();
        let to_spawn = std::mem::take(&mut chamber.to_spawn);
        for (net, _) in content {
            self.set_locked(net, false);
        }
        for item in to_spawn {
            let (rest, bone) = item.point;
            let settled = self.take_unspawned(item.created);
            let at = settled.map_or(rest, |(position, rotation, _)| pose(position, rotation));
            if let Some(net) = self.spawn_locker_pickup(srv, item, at, false) {
                if let (Some((.., false)), Some(body)) = (settled, self.inventory.pickups.bodies.get_mut(&net)) {
                    body.sleeping = true;
                }
                self.inventory.lockers.list[l].chambers[c].content.push((net, bone));
            }
        }
    }

    /// LockerWaypoint.OnDoorSet.
    fn start_drawer(&mut self, srv: &mut Server, l: usize, c: usize) {
        let chamber = &mut self.inventory.lockers.list[l].chambers[c];
        let Some(drawer) = chamber.drawer.as_mut().filter(|d| !d.moving) else {
            return;
        };
        let (pose, _) = drawer.world(chamber.mover.as_ref());
        let id = *drawer.id.get_or_insert_with(|| self.layout.add_drawer_waypoint(pose));
        self.set_drawer(srv, l, c, id);
    }

    /// LockerWaypoint.ServerSetWaypoint and RevalidateAdoptedPickups.
    fn set_drawer(&mut self, srv: &mut Server, l: usize, c: usize, id: u8) {
        let locker = &mut self.inventory.lockers.list[l];
        let net = locker.net;
        let chamber = &mut locker.chambers[c];
        let Some(drawer) = &mut chamber.drawer else {
            return;
        };
        drawer.moving = id != 0;
        let (pose, bounds) = drawer.world(chamber.mover.as_ref());
        let bodies = &mut self.inventory.pickups.bodies;
        drawer.adopted.retain(|pickup| {
            let body = bodies.get_mut(pickup).filter(|b| inside(&bounds, b.position));
            match body {
                Some(body) => body.wake(),
                None => {
                    chamber.content.retain(|(net, _)| net != pickup);
                    return false;
                }
            }
            true
        });
        let waypoint = drawer.id.unwrap_or(0);
        self.layout.move_drawer(waypoint, pose, drawer.moving.then_some(bounds));
        self.adopt_pickups(l, c);
        let mut w = NetworkWriter::new();
        w.write_u16(const { message_id(DRAWER_MESSAGE) });
        w.write_u32(net);
        w.write_u8(c as u8);
        w.write_u8(id);
        self.send_to_ready(srv, w.as_slice());
    }

    /// LockerWaypoint.AdoptPickups while the drawer moves.
    fn adopt_pickups(&mut self, l: usize, c: usize) {
        let chamber = &mut self.inventory.lockers.list[l].chambers[c];
        let Some(drawer) = chamber.drawer.as_mut().filter(|d| d.moving) else {
            return;
        };
        let (pose, bounds) = drawer.world(chamber.mover.as_ref());
        for (&net, body) in self.inventory.pickups.bodies.iter() {
            if !drawer.adopted.contains(&net) && inside(&bounds, body.position) {
                drawer.adopted.push(net);
                chamber.content.retain(|c| c.0 != net);
                chamber.content.push((net, drawer.bone));
            }
        }
        self.layout.move_drawer(drawer.id.unwrap_or(0), pose, Some(bounds));
    }

    /// BaseLocker.RefreshOpenedSyncvar.
    fn refresh_opened(&mut self, l: usize) {
        let locker = &self.inventory.lockers.list[l];
        let opened = locker
            .chambers
            .iter()
            .enumerate()
            .filter(|(_, c)| c.open)
            .fold(0u16, |m, (i, _)| m | (1 << i));
        if opened != locker.opened && locker.net != 0 {
            let (net, component) = (locker.net, locker.component);
            self.inventory.lockers.list[l].opened = opened;
            self.edit::<crate::state::LockerState>(net, component, 1).opened = opened;
        }
    }

    /// RaycastDistanceVerification.ServerCanInteract on a collider of the locker.
    fn locker_reachable(&self, srv: &Server, player: u32, l: usize, point: [f32; 3]) -> bool {
        let locker = &self.inventory.lockers.list[l];
        // A locker that is part of its room has no colliders of its own: the
        // collider around one of its verification points belongs to it.
        let own = |h, bounds: &rapier3d::prelude::Aabb| {
            let bounds = bounds.loosened(0.05);
            locker.solids.contains(&h)
                || (locker.solids.is_empty()
                    && locker.colliders.iter().any(|&(_, p)| bounds.contains_local_point(&p.into())))
        };
        self.can_interact_at(srv, player, point)
            && self.camera_pose(srv, player).is_some_and(|(camera, _)| {
                self.layout.scene.interactable_visible(camera.into(), point, own)
            })
    }

    pub(crate) fn open_chamber(&mut self, srv: &mut Server, l: usize, c: usize, open: bool) {
        if self.inventory.lockers.chamber(l, c).is_some() {
            self.chamber_set_door(srv, l, c, open);
            self.refresh_opened(l);
        }
    }

    /// Locker.RpcPlayDenied, with `flags` as the permissions of whoever tried.
    fn play_locker_denied(&mut self, srv: &mut Server, l: usize, chamber: u8, flags: u16) -> bool {
        let locker = &mut self.inventory.lockers.list[l];
        if locker.denied > 0. {
            return false;
        }
        locker.denied = DENIED_COOLDOWN;
        let mut payload = vec![chamber];
        payload.extend(flags.to_le_bytes());
        srv.send_rpc(locker.net, locker.component as u8, function_hash(DENIED_RPC), &payload, RELIABLE, true);
        true
    }
    pub(crate) fn deny_chamber(&mut self, srv: &mut Server, l: usize, c: usize) {
        let known = self.inventory.lockers.list.get(l).is_some_and(|l| l.net != 0 && c < l.chambers.len());
        if known {
            self.play_locker_denied(srv, l, c as u8, 0);
        }
    }

    /// Locker.ServerInteract.
    pub(crate) fn interact_locker(&mut self, srv: &mut Server, player: u32, net: u32, collider: u8) {
        let Some(&l) = self.inventory.lockers.by_net.get(&net) else {
            return;
        };
        let (by, handle, chamber) = (Player(player), api::Locker(l as u32), u32::from(collider));
        let locker = &self.inventory.lockers.list[l];
        if let (1, Some(delay)) = (collider, locker.data.drawer) {
            let Some(&(_, p)) = locker.colliders.iter().rev().find(|p| p.0 == collider) else { return };
            if locker.drawer_cooldown <= 0. && self.locker_reachable(srv, player, l, p) {
                let component = locker.component;
                let event = ask!(self, srv, PlayerInteractingLocker { player: by, locker: handle, chamber, can_open: true });
                if !event.is_some_and(|e| e.can_open) {
                    return;
                }
                self.inventory.lockers.list[l].drawer_cooldown = delay;
                let state = self.edit::<crate::state::LockerState>(net, component, 2);
                state.drawer = state.drawer.map(|open| !open);
                tell!(self, srv, PlayerInteractedLocker { player: by, locker: handle, chamber, can_open: true });
            }
            return;
        }
        let c = usize::from(collider);
        let Some(part) = locker.chambers.get(c) else {
            return;
        };
        if part.data.rig.is_none() || part.cooldown > 0. {
            return;
        }
        let point = locker.colliders.iter().rev().find(|p| p.0 == collider).map(|p| p.1);
        if !point.is_some_and(|p| self.locker_reachable(srv, player, l, p)) {
            return;
        }
        let open = !part.open;
        if locker.kind == Kind::Personnel {
            let event = ask!(self, srv, PlayerInteractingLocker { player: by, locker: handle, chamber, can_open: true });
            if event.is_some_and(|e| e.can_open) {
                self.chamber_set_door(srv, l, c, open);
                self.refresh_opened(l);
                tell!(self, srv, PlayerInteractedLocker { player: by, locker: handle, chamber, can_open: true });
            }
            return;
        }
        let policy = Policy { required: part.data.perms, require_all: true, bypass_2176: false };
        let requester = Requester { required: part.data.perms, signature: part.data.signature.clone() };
        let (flags, callback) = self.facility_permissions(player);
        let can_open = locker.kind != Kind::MicroHid && policy.check(flags);
        let event = ask!(self, srv, PlayerInteractingLocker { player: by, locker: handle, chamber, can_open });
        let Some(can_open) = event.map(|e| e.can_open) else { return };
        if !can_open {
            if self.play_locker_denied(srv, l, collider, flags) {
                self.permission_used(srv, callback, false, &requester);
            }
            tell!(self, srv, PlayerInteractedLocker { player: by, locker: handle, chamber, can_open });
            return;
        }
        self.chamber_set_door(srv, l, c, open);
        self.refresh_opened(l);
        self.permission_used(srv, callback, true, &requester);
        tell!(self, srv, PlayerInteractedLocker { player: by, locker: handle, chamber, can_open });
    }

    pub(crate) fn update_lockers(&mut self, srv: &mut Server, dt: f32) {
        for l in 0..self.inventory.lockers.list.len() {
            if !self.inventory.lockers.list.awake(l) {
                continue;
            }
            let locker = self.inventory.lockers.list.quiet(l);
            locker.denied -= dt;
            locker.drawer_cooldown -= dt;
            for chamber in &mut locker.chambers {
                chamber.cooldown -= dt;
                let Some(mover) = &mut chamber.mover else {
                    continue;
                };
                let Some(before) = mover.update(&mut self.layout.scene, dt) else {
                    continue;
                };
                // The content is parented to the animated spawnpoints.
                for &(net, bone) in &chamber.content {
                    let Some(bone) = bone.filter(|_| self.inventory.pickups.bodies.contains_key(&net)) else {
                        continue;
                    };
                    let delta = mover.delta(before.as_ref(), bone);
                    if delta.translation.vector.norm_squared() + delta.rotation.angle() < 1e-10 {
                        continue;
                    }
                    let body = self.inventory.pickups.bodies.get_mut(&net).unwrap();
                    body.position = (delta * rapier3d::prelude::Point::from(body.position)).coords;
                    body.rotation = delta.rotation * body.rotation;
                    body.wake();
                }
            }
        }
        for l in 0..self.inventory.lockers.list.len() {
            if !self.inventory.lockers.list.awake(l) {
                continue;
            }
            for c in 0..self.inventory.lockers.list[l].chambers.len() {
                // LockerWaypoint.Update.
                let chamber = &self.inventory.lockers.list[l].chambers[c];
                if !chamber.drawer.as_ref().is_some_and(|d| d.moving) {
                    continue;
                }
                let arrived = chamber.cooldown <= 0.;
                self.adopt_pickups(l, c);
                if arrived {
                    self.set_drawer(srv, l, c, 0);
                }
            }
            if let Some((net, pose)) = self.inventory.lockers.list[l].tracked {
                self.update_pedestal(srv, l, net, pose);
            }
        }
        self.inventory.lockers.list.sleep();
    }

    /// MicroHIDPedestal.Update while _isTrackingPickup.
    fn update_pedestal(&mut self, srv: &mut Server, l: usize, net: u32, (position, rotation): WorldPose) {
        // _hidDoor is the BreakableDoor of the same room.
        if self.inventory.lockers.list[l].hid_locked
            && self.doors.named(HID_DOOR).is_some_and(|i| {
                let vars = &self.doors.list[i].vars;
                vars.target || vars.extra[0]
            })
        {
            self.inventory.lockers.list[l].hid_locked = false;
            self.set_locked(net, false);
        }
        let connected = self.inventory.pickups.bodies.get(&net).is_some_and(|body| {
            let [x, y, z, w] = rotation;
            let q = body.rotation.coords;
            let offset = body.position - rapier3d::prelude::Vector::from(position);
            offset.norm_squared() < DISCONNECT_OFFSET_SQR
                && (q.x * x + q.y * y + q.z * z + q.w * w).abs() > DISCONNECT_ROTATION_DOT
        });
        if !connected {
            // ReleaseConnectionWithPickup; BaseLocker.Update then opens the chamber.
            self.inventory.lockers.list[l].tracked = None;
            self.chamber_set_door(srv, l, 0, true);
            self.refresh_opened(l);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{roles::RoleTypeId, test_support::Lobby};

    #[test]
    fn denied_rpc_hash_matches_the_weaver() {
        assert_eq!(function_hash(DENIED_RPC), 1380298176u32 as u16);
    }

    #[tokio::test]
    async fn the_pedestal_unlocks_with_its_door_and_opens_without_the_micro() {
        let mut l = Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.world.generate_layout(&mut l.server, 1);
        l.set_role(a, RoleTypeId::FacilityGuard);
        let i = l.world.inventory.lockers.list.iter().position(|k| k.kind == Kind::MicroHid).unwrap();
        let (pickup, _) = l.world.inventory.lockers.list[i].tracked.unwrap();
        let net = l.world.inventory.lockers.list[i].net;
        let locked = |l: &Lobby| l.world.pickup(pickup).unwrap().info.flags & Info::LOCKED != 0;
        l.world.update_lockers(&mut l.server, 0.1);
        assert!(locked(&l));
        l.world.interact_locker(&mut l.server, a, net, 0);
        assert_eq!(l.world.inventory.lockers.list[i].opened, 0);
        let door = l.world.doors.named(HID_DOOR).unwrap();
        l.world.door_set_target(door, true);
        l.world.update_lockers(&mut l.server, 0.1);
        assert!(!locked(&l));
        assert_eq!(l.world.inventory.lockers.list[i].opened, 0);
        l.world.complete_pickup(&mut l.server, a, pickup);
        l.world.update_lockers(&mut l.server, 0.1);
        assert_eq!(l.world.inventory.lockers.list[i].opened, 1);
    }

    #[tokio::test]
    async fn chambers_fill_unlock_on_first_opening_and_sync_the_mask() {
        let mut l = Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.world.generate_layout(&mut l.server, 1);
        l.world.place_spawnables(&mut l.server);
        l.set_role(a, RoleTypeId::FacilityGuard);
        let lockers = &l.world.inventory.lockers.list;
        assert!(!lockers.is_empty());
        let filled = lockers
            .iter()
            .flat_map(|k| &k.chambers)
            .filter(|c| !c.content.is_empty() || !c.to_spawn.is_empty())
            .count();
        assert!(filled > 0);
        // Pick an animated chamber without permissions that holds loot.
        let (index, c) = lockers
            .iter()
            .enumerate()
            .find_map(|(i, k)| {
                k.chambers
                    .iter()
                    .position(|c| {
                        c.data.rig.is_some() && c.data.perms == 0 && (!c.content.is_empty() || !c.to_spawn.is_empty())
                    })
                    .map(|c| (i, c))
            })
            .unwrap();
        let net = lockers[index].net;
        // Chambers without an animator open at the first update and stay in the mask.
        let fixed = lockers[index]
            .chambers
            .iter()
            .enumerate()
            .filter(|(_, c)| c.data.rig.is_none())
            .fold(0u16, |m, (i, _)| m | (1 << i));
        // In front of the chamber door, wherever the locker faces.
        let point = lockers[index].colliders.iter().rev().find(|p| usize::from(p.0) == c).unwrap().1;
        let seen = (0..32).any(|i| {
            let (s, k) = (i as f32 * std::f32::consts::TAU / 32.).sin_cos();
            l.server.identity_mut(a).unwrap().position = [point[0] + s, point[1], point[2] + k];
            l.world.locker_reachable(&l.server, a, index, point)
        });
        assert!(seen);
        let before = l.world.inventory.pickups.bodies.len();
        l.world.interact_locker(&mut l.server, a, net, c as u8);
        let locker = &l.world.inventory.lockers.list[index];
        assert_eq!(locker.opened, fixed | (1 << c));
        assert!(locker.chambers[c].to_spawn.is_empty());
        let content = locker.chambers[c].content.clone();
        assert!(!content.is_empty());
        assert!(l.world.inventory.pickups.bodies.len() >= before);
        for (net, _) in content {
            assert_eq!(l.world.pickup(net).unwrap().info.flags & Info::LOCKED, 0);
        }
        // The animation cooldown blocks an immediate close.
        l.world.interact_locker(&mut l.server, a, net, c as u8);
        assert_eq!(l.world.inventory.lockers.list[index].opened, fixed | (1 << c));
        l.world.update_lockers(&mut l.server, 1.1);
        l.world.interact_locker(&mut l.server, a, net, c as u8);
        assert_eq!(l.world.inventory.lockers.list[index].opened, fixed);
    }

    /// A generated map whose structures were placed, with the lobby's clock at
    /// the unfreeze delay.
    async fn placed() -> Lobby {
        let mut l = Lobby::new(1, Default::default()).await;
        l.world.generate_layout(&mut l.server, 1);
        l.world.place_spawnables(&mut l.server);
        l
    }

    #[tokio::test]
    async fn personnel_and_experimental_lockers_fill_from_their_own_tables() {
        let l = placed().await;
        let list = &l.world.inventory.lockers.list;
        let of = |kind| list.iter().filter(move |k: &&Locker| k.kind == kind);
        assert!(of(Kind::Personnel).count() > 0 && of(Kind::Experimental).count() > 0);
        for locker in of(Kind::Experimental) {
            // One global-limited weapon at its PrecisionLockerChamber override.
            let [chamber] = &locker.chambers[..] else { panic!() };
            let [item] = &chamber.to_spawn[..] else { panic!("{}", chamber.to_spawn.len()) };
            let special = chamber.overrides.iter().find(|o| o.0.contains(&(item.kind as i32))).unwrap();
            assert_eq!(item.point.0, special.1 .0);
        }
        for (item, count) in &l.world.inventory.lockers.globally {
            let limit = of(Kind::Experimental).next().unwrap().data.limits.iter().find(|x| x.0 == *item).unwrap();
            assert!(*count <= limit.1);
        }
        for item in of(Kind::Personnel).flat_map(|k| &k.chambers).flat_map(|c| &c.to_spawn) {
            let ammo = template(item.kind).unwrap().category == super::super::CATEGORY_AMMO;
            assert_eq!(item.ammo > 0, ammo, "{:?}", item.kind);
        }
    }

    #[tokio::test]
    async fn frozen_contents_rest_on_the_shelves_after_the_unfreeze_delay() {
        let mut l = placed().await;
        let contents: Vec<(u32, rapier3d::prelude::Vector<f32>)> = l
            .world
            .inventory
            .lockers
            .list
            .iter()
            .flat_map(|k| &k.chambers)
            .flat_map(|c| &c.content)
            .map(|&(net, _)| (net, l.world.inventory.pickups.bodies[&net].position))
            .collect();
        assert!(contents.len() > 10);
        let frozen = |l: &Lobby| contents.iter().all(|(net, _)| l.world.inventory.pickups.bodies[net].frozen);
        for _ in 0..10 {
            l.world.update_pickups(&mut l.server, 0.02);
        }
        assert!(frozen(&l));
        for (net, at) in &contents {
            assert_eq!(l.world.inventory.pickups.bodies[net].position, *at);
        }
        l.world.layout.expire_structures();
        l.world.update_structures(&mut l.server);
        assert!(l.world.layout.unfrozen() && !frozen(&l));
        for _ in 0..200 {
            l.world.update_pickups(&mut l.server, 0.02);
        }
        for (net, at) in &contents {
            let body = &l.world.inventory.pickups.bodies[net];
            let kind = l.world.pickup(*net).unwrap().info.kind;
            // LCZ medkit cabinets hold their spawnpoints up to 0.4 m over the shelf.
            assert!(body.sleeping && (body.position - at).norm() < 0.6, "{kind:?} {at:?} {:?}", body.position);
        }
    }

    /// Several grenades or ammo boxes share a spawnpoint of the small chambers. They push each
    /// other apart before anybody sees them, and appear where they came to rest when the chamber
    /// opens. Only then do those fall that leaned on its door.
    #[tokio::test]
    async fn contents_come_to_rest_before_the_first_opening() {
        // One time in twenty something slides off its shelf.
        crate::golden::seed(1);
        let mut l = placed().await;
        let spawned = l.world.inventory.pickups.bodies.len();
        l.world.layout.expire_structures();
        l.world.update_structures(&mut l.server);
        let mut wait = |seconds: usize| {
            for _ in 0..50 * seconds {
                l.world.update_pickups(&mut l.server, 0.02);
            }
            l.world.inventory.pickups.waiting.iter().map(|(&key, b)| (key, b.position)).collect::<HashMap<_, _>>()
        };
        let (before, rest) = (wait(10), wait(1));
        // Some flashlights keep wobbling on their shelf.
        for (key, at) in &rest {
            assert!((at - before[key]).norm() < 0.05, "{at:?} still moves");
        }
        assert_eq!(l.world.inventory.pickups.bodies.len(), spawned);
        let (mut opened, mut shared) = (0, 0);
        for i in 0..l.world.inventory.lockers.list.len() {
            for c in 0..l.world.inventory.lockers.list[i].chambers.len() {
                let keys: Vec<_> = l.world.inventory.lockers.list[i].chambers[c].to_spawn.iter().map(|t| super::super::pickups::WAITING | u32::from(t.created)).collect();
                l.world.chamber_set_door(&mut l.server, i, c, true);
                let content = &l.world.inventory.lockers.list[i].chambers[c].content;
                if keys.is_empty() {
                    continue;
                }
                assert_eq!(content.len(), keys.len());
                for key in &keys {
                    let there = |(net, _): &Content| (l.world.inventory.pickups.bodies[net].position - rest[key]).norm() < 0.001;
                    assert!(content.iter().any(there), "locker {i} chamber {c}: nothing at {:?}", rest[key]);
                }
                opened += 1;
                shared += usize::from(keys.len() > 2);
            }
        }
        assert!(opened > 10 && shared > 3, "{opened} {shared}");
    }

    #[tokio::test]
    async fn opening_a_chamber_swings_its_solid_door() {
        let mut l = placed().await;
        let list = &l.world.inventory.lockers.list;
        let i = list.iter().position(|k| !k.solids.is_empty() && k.kind == Kind::Locker && k.drawer_cooldown == 0. && k.chambers[0].mover.is_some());
        let i = i.unwrap();
        let solids = list[i].solids.clone();
        assert!(!solids.is_empty());
        let at = |l: &Lobby| -> Vec<_> {
            solids.iter().map(|&h| *l.world.layout.scene.colliders[h].position()).collect()
        };
        l.world.update_lockers(&mut l.server, 0.02);
        let closed = at(&l);
        l.world.chamber_set_door(&mut l.server, i, 0, true);
        for _ in 0..100 {
            l.world.update_lockers(&mut l.server, 0.02);
        }
        let open = at(&l);
        let moved = closed.iter().zip(&open).filter(|(a, b)| a.rotation.angle_to(&b.rotation) > 0.5
            || (a.translation.vector - b.translation.vector).norm() > 0.1).count();
        assert!(moved > 0 && moved < solids.len(), "{moved}/{}", solids.len());
    }

    #[tokio::test]
    async fn a_moving_drawer_is_a_waypoint_that_carries_its_pickups() {
        let mut l = placed().await;
        let a = l.players[0];
        let list = &l.world.inventory.lockers.list;
        let i = list.iter().position(|k| k.kind == Kind::Personnel && k.net != 0).unwrap();
        let c = list[i].chambers.iter().position(|c| c.drawer.is_some()).unwrap();
        l.world.update_lockers(&mut l.server, 0.02);
        l.drain();
        l.world.chamber_set_door(&mut l.server, i, c, true);
        let state = |l: &Lobby| {
            let chamber = &l.world.inventory.lockers.list[i].chambers[c];
            let drawer = chamber.drawer.as_ref().unwrap();
            (drawer.world(chamber.mover.as_ref()), drawer.moving, drawer.id)
        };
        let ((start, (center, _)), moving, id) = state(&l);
        let id = id.unwrap();
        assert!(moving && id != 0);
        // Something that was not part of the loot travels along.
        let info = Info { kind: ItemType::Coin, serial: 990, weight: 0.0025, flags: 0 };
        let coin = l.world.spawn_pickup(&mut l.server, info, center, [0., 0., 0., 1.], |_| {}).unwrap();
        assert_eq!(l.world.layout.relative(center, 0.).unwrap().waypoint, id);
        let local = start.inverse_transform_point(&center.into());
        l.world.update_lockers(&mut l.server, 0.001);
        for _ in 0..200 {
            l.world.update_lockers(&mut l.server, 0.02);
        }
        let ((end, _), moving, _) = state(&l);
        assert!((end.translation.vector - start.translation.vector).norm() > 0.1);
        let at = l.world.inventory.pickups.bodies[&coin].position;
        assert!((at - (end * local).coords).norm() < 0.01, "{at:?} {:?}", end * local);
        // The waypoint ends with the animation but keeps its id.
        assert!(!moving);
        assert_ne!(l.world.layout.relative(at.into(), 0.).unwrap().waypoint, id);
        let back = l.world.layout.absolute(id, local.coords.into()).unwrap();
        assert!((Vector::from(back) - at).norm() < 0.01);
        let net = l.world.inventory.lockers.list[i].net.to_le_bytes();
        let sent = l.outgoing(a, DRAWER_MESSAGE);
        let expected = [id, 0].map(|id| [&net[..], &[c as u8, id]].concat());
        assert_eq!(sent.iter().map(|m| m[2..].to_vec()).collect::<Vec<_>>(), expected);
    }
}
