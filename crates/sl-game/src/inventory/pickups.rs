//! ItemPickupBase with its PickupSyncInfo SyncVar, the subclass SyncVars and
//! PickupStandardPhysics: a PhysX rigid body simulated against the facility
//! scene, the PhysicsModuleSyncData SyncList and the physics RPC.
#[path = "pickup_shapes.rs"]
pub(crate) mod shapes;
use crate::HashMap;
use super::{template, ItemType, World};
use crate::{
    death::ragdolls::Rigs,
    layout::geometry::Scratch,
    touched::Touched,
    world::{Behaviour, Component},
};
use rapier3d::{
    na::{Quaternion, UnitQuaternion},
    prelude::Vector,
};
use sl_core::{Identity, Server, RELIABLE};
use sl_mirror::{
    rpc::function_hash,
    sync::{self, ListOp},
    NetworkWriter, Result,
};

pub const PHYSICS_RPC: &str = "System.Void InventorySystem.Items.Pickups.ItemPickupBase::SendPhysicsModuleRpc(System.ArraySegment`1<System.Byte>)";
/// PickupStandardPhysics.UpdateCooldown.
const UPDATE_COOLDOWN: f64 = 0.25;
/// PickupStandardPhysics.UnfreezeVelocitySqr.
const UNFREEZE_VELOCITY_SQR: f32 = 6.25;
/// Marks a pending SyncList change in the component dirty mask. It never
/// reaches the wire: the SyncVar mask only carries the declared bits.
const OBJECTS: u64 = 1 << 63;
/// CollisionDetectionPickup.MinimalJoulesToInduceDamage and DamagePerJoule.
const MIN_DAMAGE_JOULES: f32 = 15.;
const DAMAGE_PER_JOULE: f32 = 0.4;
/// TimeManager "Fixed Timestep".
const PHYSICS_STEP: f32 = 0.02;
/// Meters per second. Nothing in the game comes near that.
const TOP_SPEED: f32 = 1000.;
/// PickupStandardPhysics.MinWeight.
const MIN_WEIGHT: f32 = 0.001;
/// BodyArmorPickup ReleaseVelocity, ReleaseDelay, DotProductThreshold,
/// HeightOffset and WeightLimit.
const ARMOR_RELEASE_VELOCITY: f32 = 0.1;
const ARMOR_RELEASE_DELAY: f32 = 0.15;
const ARMOR_DOT: f32 = -0.8;
const ARMOR_HEIGHT: f32 = 0.16;
const ARMOR_WEIGHT_LIMIT: f32 = 2.1;
// Fallback for prefabs without exported shapes.
const RADIUS: f32 = 0.08;
const GRAVITY: f32 = -9.81;
/// Rigidbody.angularDamping default.
const ANGULAR_DRAG: f32 = 0.05;

/// PickupSyncInfo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Info {
    pub kind: ItemType,
    pub serial: u16,
    pub weight: f32,
    pub flags: u8,
}
impl Info {
    pub const LOCKED: u8 = 1;
    pub const IN_USE: u8 = 2;
    /// PickupSyncInfoSerializer.WritePickupSyncInfo.
    pub fn write(&self, w: &mut NetworkWriter) {
        w.write_i8(self.kind as i8);
        w.write_u16(self.serial);
        w.write_f32(self.weight);
        w.write_u8(self.flags);
    }
    /// PickupSyncInfo.Equals ignores the serial.
    fn same(&self, other: &Info) -> bool {
        self.kind == other.kind && self.weight == other.weight && self.flags == other.flags
    }
}

/// SyncVars declared by ItemPickupBase subclasses, after Info (bit 0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Extra {
    None,
    /// AmmoPickup.SavedAmmo.
    Ammo(u16),
    /// JailbirdPickup.Wear.
    Jailbird(u8),
    /// RadioPickup.SavedEnabled and SavedRange.
    Radio(bool, u8),
    /// Scp1576Pickup._syncHorn.
    Horn(u8),
    /// Scp330Pickup.ExposedCandy.
    Candy(u8),
    /// Scp244DeployablePickup._syncSizePercent and _syncState.
    Scp244(u8, u8),
    /// TimeGrenade._syncTargetTime (ExplosionGrenade, FlashbangGrenade, Scp018Projectile).
    Timed(f64),
    /// TimeGrenade._syncTargetTime and Scp2176Projectile._playedDropSound.
    Scp2176(f64, bool),
}
impl Extra {
    /// The subclass defaults of a fresh pickup prefab.
    fn for_class(class: &str, kind: ItemType) -> Self {
        match class {
            "InventorySystem.Items.Firearms.Ammo.AmmoPickup" => Extra::Ammo(
                template(kind)
                    .and_then(|t| t.ammo.as_ref())
                    .map_or(0, |a| a.saved),
            ),
            "InventorySystem.Items.Jailbird.JailbirdPickup" => Extra::Jailbird(0),
            "InventorySystem.Items.Radio.RadioPickup" => Extra::Radio(false, 1),
            "InventorySystem.Items.Usables.Scp1576.Scp1576Pickup" => Extra::Horn(0),
            "InventorySystem.Items.Usables.Scp330.Scp330Pickup" => Extra::Candy(0),
            "InventorySystem.Items.Usables.Scp244.Scp244DeployablePickup" => Extra::Scp244(0, 0),
            "InventorySystem.Items.ThrowableProjectiles.ExplosionGrenade"
            | "InventorySystem.Items.ThrowableProjectiles.FlashbangGrenade"
            | "InventorySystem.Items.ThrowableProjectiles.Scp018Projectile" => Extra::Timed(0.),
            "InventorySystem.Items.ThrowableProjectiles.Scp2176Projectile" => {
                Extra::Scp2176(0., false)
            }
            _ => Extra::None,
        }
    }
    fn serialize(&self, w: &mut NetworkWriter, initial: bool, dirty: u64) -> Result<()> {
        match *self {
            Extra::None => Ok(()),
            Extra::Ammo(n) => sync::write_sync_vars(w, initial, 2, dirty, |_, w| {
                w.write_u16(n);
                Ok(())
            }),
            Extra::Jailbird(v) => sync::write_sync_vars(w, initial, 2, dirty, |_, w| {
                // JailbirdWearState is an int.
                w.write_i32(v.into());
                Ok(())
            }),
            Extra::Horn(v) | Extra::Candy(v) => {
                sync::write_sync_vars(w, initial, 2, dirty, |_, w| {
                    w.write_u8(v);
                    Ok(())
                })
            }
            Extra::Radio(enabled, range) => sync::write_sync_vars(w, initial, 6, dirty, |i, w| {
                if i == 1 {
                    w.write_bool(enabled);
                } else {
                    w.write_u8(range);
                }
                Ok(())
            }),
            Extra::Scp244(size, state) => sync::write_sync_vars(w, initial, 6, dirty, |i, w| {
                w.write_u8(if i == 1 { size } else { state });
                Ok(())
            }),
            Extra::Timed(time) => sync::write_sync_vars(w, initial, 2, dirty, |_, w| {
                w.write_f64(time);
                Ok(())
            }),
            Extra::Scp2176(time, played) => {
                sync::write_sync_vars(w, initial, 2, dirty, |_, w| {
                    w.write_f64(time);
                    Ok(())
                })?;
                sync::write_sync_vars(w, initial, 4, dirty, |_, w| {
                    w.write_bool(played);
                    Ok(())
                })
            }
        }
    }
}

/// The networked ItemPickupBase component (index 0 on every pickup prefab).
pub(crate) struct Pickup {
    pub info: Info,
    pub extra: Extra,
    /// PhysicsModuleSyncData.
    data: Vec<u8>,
    changes: Vec<ListOp<u8>>,
}
impl Behaviour for Pickup {
    fn serialize_objects(&self, w: &mut NetworkWriter, initial: bool) -> Result<()> {
        sync::write_sync_objects(w, initial, 1, u64::from(!self.changes.is_empty()), |_, w| {
            if initial {
                sync::write_snapshot(w, &self.data, self.changes.len() as u32)
            } else {
                sync::write_delta(w, &self.changes)
            }
        })
    }
    fn serialize(&self, w: &mut NetworkWriter, initial: bool, dirty: u64) -> Result<()> {
        let dirty = dirty & !OBJECTS;
        sync::write_sync_vars(w, initial, 1, dirty, |_, w| {
            self.info.write(w);
            Ok(())
        })?;
        self.extra.serialize(w, initial, dirty)
    }
    fn clear(&mut self) {
        self.changes.clear();
    }
}

/// PickupStandardPhysics with the Rigidbody it drives.
#[derive(Clone, Debug)]
pub(crate) struct Body {
    collider_id: i64,
    drag: f32,
    angular_drag: f32,
    /// Rigidbody.mass, from Info.WeightKg (UpdateWeight).
    mass: f32,
    /// Farthest collider point from the origin.
    reach: f32,
    /// The waypoint of PickupStandardPhysics.LastRelPos. Elevators carry the
    /// pickup while it is theirs.
    waypoint: u8,
    pub position: Vector<f32>,
    pub rotation: UnitQuaternion<f32>,
    pub velocity: Vector<f32>,
    pub angular: Vector<f32>,
    pub sleeping: bool,
    order: u8,
    prev_sleeping: bool,
    ever_decelerated: bool,
    prev_velocity: f32,
    next_update: f64,
    /// ItemPickupBase.PreviousOwner.
    pub previous_owner: Option<u32>,
    /// OnCollisionEnter relative velocities (squared) since the last projectile update.
    pub impacts: Vec<f32>,
    /// CollisionDetectionPickup.OnCollided contacts (squared relative velocity
    /// and contact point) since the last PickupRippleTrigger pass.
    pub contacts: Vec<(f32, Vector<f32>)>,
    /// Contacts of the last steps against BreakableGlass colliders.
    glass: Vec<(f32, usize)>,
    /// Projectile subclass, for contact reporting and SCP-018's distinct
    /// freezing and rebound rules.
    pub projectile: Option<super::projectiles::Class>,
    /// Another physics module drives the body (Scp018Physics): no step, no sync.
    pub kinematic: bool,
    /// Rigidbody.isKinematic until SpawnablesDistributorBase unfreezes it.
    pub frozen: bool,
    /// Function hash of the SendPhysicsModuleRpc override on the prefab.
    pub rpc: u16,
    /// Collider radius of spherical projectiles.
    pub radius: f32,
    pub radio_battery: f32,
    /// KeycardPickup._openDoorsOnCollision.
    opens_doors: bool,
    /// KeycardButton colliders hit since the last update.
    buttons: Vec<rapier3d::prelude::ColliderHandle>,
    /// BodyArmorPickup._remainingReleaseTime until _released.
    release: Option<f32>,
    /// BodyArmorPickup._alreadyMovedPickups.
    lifted: Vec<u16>,
}
impl Body {
    fn lost(&self) -> bool {
        !(self.position + self.velocity + self.angular + self.rotation.coords.xyz()).iter().all(|v| v.is_finite())
    }
    fn new(position: Vector<f32>, rotation: UnitQuaternion<f32>) -> Self {
        Self {
            collider_id: 0,
            drag: 0.,
            angular_drag: ANGULAR_DRAG,
            mass: 1.,
            reach: 0.,
            waypoint: 0,
            position,
            rotation,
            velocity: Vector::zeros(),
            angular: Vector::zeros(),
            sleeping: false,
            order: 0,
            prev_sleeping: false,
            ever_decelerated: false,
            prev_velocity: 0.,
            next_update: 0.,
            previous_owner: None,
            impacts: Vec::new(),
            contacts: Vec::new(),
            glass: Vec::new(),
            projectile: None,
            kinematic: false,
            frozen: false,
            rpc: function_hash(PHYSICS_RPC),
            radius: RADIUS,
            radio_battery: 100.,
            opens_doors: false,
            buttons: Vec::new(),
            release: None,
            lifted: Vec::new(),
        }
    }
    fn of(asset: u32, kind: ItemType, weight: f32, position: [f32; 3], rotation: [f32; 4]) -> Self {
        let mut body = Body::new(position.into(), quaternion(rotation));
        // FirearmPickup uses an item-specific world model on a shared prefab.
        body.collider_id = if template(kind).is_some_and(|t| t.firearm.is_some()) {
            -(kind as i64)
        } else {
            asset.into()
        };
        body.prefab_physics(asset);
        body.opens_doors = template(kind).is_some_and(|t| t.open_doors);
        body.mass = weight.max(MIN_WEIGHT);
        body
    }
    /// BodyArmorPickup.Start of an armor dropped by a hub facing `yaw`.
    pub(super) fn drop_armor(&mut self, yaw: f32) {
        let axis = |v: Vector<f32>, degrees: f32| UnitQuaternion::new(v * degrees.to_radians());
        self.rotation = axis(Vector::y(), yaw) * axis(Vector::z(), -90.);
        self.release = Some(ARMOR_RELEASE_DELAY);
    }
    pub fn wake(&mut self) {
        self.sleeping = false;
    }
    /// PickupStandardPhysics.ServerSendFreeze for FreezingMode.Default.
    fn send_freeze(&self) -> bool {
        if self.projectile == Some(super::projectiles::Class::Scp018) {
            return self.sleeping;
        }
        self.ever_decelerated && self.velocity.norm_squared() < UNFREEZE_VELOCITY_SQR
    }
    fn state(&self) -> sl_physics::State {
        sl_physics::State {
            position: self.position,
            rotation: self.rotation,
            // PhysX looks at everything on the way of a step, and only plugins make things this fast.
            velocity: self.velocity.cap_magnitude(TOP_SPEED),
            angular: self.angular,
            mass: self.mass,
            sleeping: self.sleeping,
            kinematic: self.kinematic || self.frozen,
            upright: self.release.is_some(),
        }
    }
    /// CollisionDetectionPickup.OnCollisionEnter.
    fn collided(&mut self, impact: &sl_physics::Impact, scene: &crate::layout::geometry::Scene) {
        use super::projectiles::Class;
        let sqr = impact.velocity.norm_squared();
        self.contacts.push((sqr, impact.point));
        if matches!(self.projectile, Some(Class::Scp018 | Class::Scp2176)) {
            self.impacts.push(sqr);
        }
        if let sl_physics::Other::Static(collider) = impact.other {
            self.glass.extend(scene.window_of(collider).map(|window| (sqr, window)));
            if self.opens_doors && scene.flagged(collider, crate::layout::geometry::CARD_BUTTON) {
                self.buttons.push(collider);
            }
        }
    }
}

/// Whether there still is what a body in the simulation stands for.
fn exists(id: u32, bodies: &HashMap<u32, Body>, rigs: &Rigs) -> bool {
    match crate::death::ragdolls::owner(id) {
        Some(net) => rigs.keeps(net),
        None => bodies.contains_key(&id),
    }
}

/// One FixedUpdate of the PhysX scene holding every pickup Rigidbody.
/// and ragdoll part.
fn step(scene: &crate::layout::geometry::Scene, bodies: &mut HashMap<u32, Body>, nets: &[u32], rigs: &mut Rigs) {
    let mut simulation = scene.simulation();
    simulation.retain(|id| exists(id, bodies, rigs));
    let disturbed = simulation.disturbed();
    let mut active = disturbed;
    for &net in nets {
        let body = bodies.get_mut(&net).unwrap();
        if !simulation.contains(net) {
            let (parts, reach) = body.solids();
            body.reach = reach;
            simulation.add(net, &parts, [body.drag, body.angular_drag], body.state(), true);
        }
        simulation.push(net, body.state());
        // Sleeping bodies keep the colliders they came to rest on. One that
        // lost its support wakes in this step and needs its surroundings.
        if body.kinematic || body.frozen || (body.sleeping && !disturbed) {
            continue;
        }
        active |= !body.sleeping;
        let (parts, _) = body.solids();
        let layers = parts.iter().fold(0, |mask, p| mask | p.surface.layer);
        // Speculative contacts reach as far as the motion of the step.
        let margin = body.reach + (body.velocity.norm() - GRAVITY * PHYSICS_STEP) * PHYSICS_STEP + 0.05;
        let extents = Vector::repeat(margin);
        let bounds = rapier3d::prelude::Aabb::new((body.position - extents).into(), (body.position + extents).into());
        scene.stream(&mut simulation, &bounds, layers);
    }
    active |= rigs.prepare(scene, &mut simulation, disturbed, PHYSICS_STEP);
    if !active {
        return;
    }
    for impact in simulation.step(PHYSICS_STEP) {
        if let Some(body) = bodies.get_mut(&impact.body) {
            body.collided(impact, scene);
        }
    }
    for net in nets {
        let Some(state) = simulation.pull(*net) else {
            continue;
        };
        let body = bodies.get_mut(net).unwrap();
        body.position = state.position;
        body.rotation = state.rotation;
        body.velocity = state.velocity;
        body.angular = state.angular;
        body.sleeping = state.sleeping;
    }
    rigs.pull(&mut simulation);
}

/// Marks the keys of items that aren't spawned, which have no netId yet. The simulation uses the
/// highest bit for ragdolls.
pub(super) const WAITING: u32 = 1 << 30;

fn is_armor(kind: ItemType) -> bool {
    template(kind).is_some_and(|t| t.category == super::CATEGORY_ARMOR)
}

#[derive(Default)]
pub(crate) struct Pickups {
    pub bodies: Touched<HashMap<u32, Body>>,
    /// Items in chambers that nobody opened yet. The original instantiates them with the map and
    /// only spawns them at the first opening, when they already came to rest.
    pub(super) waiting: Touched<HashMap<u32, Body>>,
    /// ScpItemPickupObjective.BlacklistedItems, reset with the round.
    pub blacklisted: crate::HashSet<u16>,
    pub(super) scratch: Scratch,
    remainder: f32,
    /// How long radios on the ground have not been charged for.
    pub(crate) radio_time: f32,
    /// The versions of the items and the ragdolls when all of them had come to rest and nothing was left to do for them.
    rest: Option<[u64; 3]>,
}
impl Pickups {
    fn versions(&self, rigs: &Touched<Rigs>) -> [u64; 3] {
        [self.bodies.version(), self.waiting.version(), rigs.version()]
    }
}

/// WaypointBase.GetRelativeRotation.
fn relative_rotation(world: &World, waypoint: u8, rotation: UnitQuaternion<f32>) -> UnitQuaternion<f32> {
    world.layout.anchor_rotation(waypoint).inverse() * rotation
}

pub(crate) fn quaternion([x, y, z, w]: [f32; 4]) -> UnitQuaternion<f32> {
    UnitQuaternion::new_normalize(Quaternion::new(w, x, y, z))
}
pub(crate) fn components(q: &UnitQuaternion<f32>) -> [f32; 4] {
    [q.i, q.j, q.k, q.w]
}

impl World {
    /// PickupStandardPhysics.ServerWriteRigidbody. Returns false when the
    /// moving pickup left the relative position range and must be destroyed.
    fn write_rigidbody(&self, body: &mut Body, w: &mut NetworkWriter) -> bool {
        w.write_u8(body.order);
        body.order = body.order.wrapping_add(1);
        let point = self.layout.relative(body.position.into(), 0.).unwrap_or_default();
        let out_of_range = point
            .relative
            .iter()
            .any(|v| !(f32::from(i16::MIN)..=f32::from(i16::MAX)).contains(&(v * 256.)));
        body.waypoint = point.waypoint;
        let rotation = relative_rotation(self, point.waypoint, body.rotation);
        point.write_position(w);
        // LowPrecisionQuaternion truncates each component times sbyte.MaxValue.
        for v in components(&rotation) {
            w.write_i8((v * 127.) as i8);
        }
        if !body.send_freeze() {
            for v in [body.velocity, body.angular] {
                w.write_f32(v.x);
                w.write_f32(v.y);
                w.write_f32(v.z);
            }
            return !out_of_range;
        }
        true
    }

    /// InventoryExtensions.ServerCreatePickup followed by NetworkServer.Spawn.
    pub(crate) fn spawn_pickup(
        &mut self,
        srv: &mut Server,
        info: Info,
        position: [f32; 3],
        rotation: [f32; 4],
        setup: impl FnOnce(&mut Extra),
    ) -> Option<u32> {
        let asset = template(info.kind)?.pickup?;
        self.spawn_pickup_prefab(srv, asset, info, position, rotation, setup)
    }

    /// Instantiate and spawn any ItemPickupBase prefab (pickups and thrown projectiles).
    pub(crate) fn spawn_pickup_prefab(
        &mut self,
        srv: &mut Server,
        asset: u32,
        info: Info,
        position: [f32; 3],
        rotation: [f32; 4],
        setup: impl FnOnce(&mut Extra),
    ) -> Option<u32> {
        let (meta, class, name) = crate::death::prefab_info(asset)?;
        let mut body = Body::of(asset, info.kind, info.weight, position, rotation);
        // PickupStandardPhysics constructor: ServerSetSyncData before spawning,
        // which leaves the waypoint unset (_ignoreWaypoint).
        let mut w = NetworkWriter::new();
        let mut flight = None;
        if super::projectiles::class_of(&class) == Some(super::projectiles::Class::Flyby) {
            if let Some((planned, data)) = self.awake_flight(srv, info.kind, position) {
                flight = Some(planned);
                w = data;
            }
        } else {
            self.write_rigidbody(&mut body, &mut w);
        }
        body.waypoint = 0;
        let mut extra = Extra::for_class(&class, info.kind);
        setup(&mut extra);
        self.process_card(srv, info.kind, info.serial, None, Some(position));
        let pickup = Pickup {
            info,
            extra,
            data: w.as_slice().to_vec(),
            changes: Vec::new(),
        };
        self.layout.pending = Some(vec![Component::new(pickup)]);
        let identity = Identity::new(asset, 0, meta)
            .with_transform(position, rotation)
            .named(name);
        let net = srv.spawn(identity, None, self);
        self.inventory.pickups.bodies.insert(net, body);
        self.register_projectile(net, &class, info.kind);
        if let Some(live) = self.inventory.throwables.projectiles.get_mut(&net) {
            live.flight = flight;
        }
        self.scp_pickup_spawned(srv, net, info.kind);
        tell!(self, srv, PickupCreated { pickup: sl_plugin::api::Pickup(net), kind: info.kind });
        Some(net)
    }

    /// Lets an item come to rest that no client knows yet.
    pub(super) fn settle_unspawned(&mut self, created: u16, kind: ItemType, position: [f32; 3], rotation: [f32; 4]) {
        let Some((asset, t)) = template(kind).and_then(|t| Some((t.pickup?, t))) else {
            return;
        };
        let mut body = Body::of(asset, kind, t.weight, position, rotation);
        body.frozen = !self.layout.unfrozen();
        self.inventory.pickups.waiting.insert(WAITING | u32::from(created), body);
    }
    /// Where the item came to rest, and whether it still moves.
    pub(super) fn take_unspawned(&mut self, created: u16) -> Option<([f32; 3], [f32; 4], bool)> {
        let body = self.inventory.pickups.waiting.remove(&(WAITING | u32::from(created)))?;
        Some((body.position.into(), components(&body.rotation), !body.sleeping))
    }
    /// SpawnablesDistributorBase.BodiesToUnfreeze.
    pub(crate) fn unfreeze_pickups(&mut self) {
        let pickups = &mut self.inventory.pickups;
        for body in pickups.bodies.values_mut().chain(pickups.waiting.values_mut()).filter(|b| b.frozen) {
            body.frozen = false;
            body.wake();
        }
    }

    /// The pickup prefab of an item with its default root rotation.
    pub(crate) fn pickup_rotation(kind: ItemType) -> [f32; 4] {
        template(kind)
            .and_then(|t| t.pickup)
            .and_then(crate::death::prefab_rotation)
            .unwrap_or([0., 0., 0., 1.])
    }

    pub(crate) fn pickup(&self, net: u32) -> Option<&Pickup> {
        self.inventory.pickups.bodies.get(&net)?;
        self.get::<Pickup>(net, 0)
    }

    /// ItemPickupBase.NetworkInfo with the generated SyncVar equality check.
    pub(crate) fn set_pickup_info(&mut self, net: u32, info: Info) {
        let Some(current) = self.pickup(net).map(|p| p.info) else {
            return;
        };
        let dirty = u64::from(!current.same(&info));
        // PickupStandardPhysics.UpdateWeight through InfoReceivedHook.
        if let Some(body) = self.inventory.pickups.bodies.get_mut(&net).filter(|_| dirty != 0) {
            body.mass = info.weight.max(MIN_WEIGHT);
        }
        self.edit::<Pickup>(net, 0, dirty).info = info;
    }

    pub(crate) fn set_pickup_extra(&mut self, net: u32, extra: Extra) {
        let Some(current) = self.pickup(net).map(|p| p.extra) else {
            return;
        };
        let bits = match (current, extra) {
            (a, b) if a == b => 0,
            (Extra::Radio(e0, r0), Extra::Radio(e1, r1)) => {
                (u64::from(e0 != e1) << 1) | (u64::from(r0 != r1) << 2)
            }
            (Extra::Scp244(s0, t0), Extra::Scp244(s1, t1)) => {
                (u64::from(s0 != s1) << 1) | (u64::from(t0 != t1) << 2)
            }
            (Extra::Scp2176(s0, t0), Extra::Scp2176(s1, t1)) => {
                (u64::from(s0 != s1) << 1) | (u64::from(t0 != t1) << 2)
            }
            _ => 2,
        };
        self.edit::<Pickup>(net, 0, bits).extra = extra;
    }

    /// ItemPickupBase.Position setter: the moved rigidbody wakes up.
    pub(crate) fn move_pickup(&mut self, srv: &mut Server, net: u32, position: [f32; 3]) {
        if let Some(body) = self.inventory.pickups.bodies.get_mut(&net) {
            body.position = position.into();
            body.wake();
        }
        if let Some(identity) = srv.identity_mut(net) {
            identity.position = position;
        }
    }

    /// ItemPickupBase.DestroySelf.
    pub(crate) fn destroy_pickup(&mut self, srv: &mut Server, net: u32) {
        if self.inventory.pickups.bodies.contains_key(&net) {
            let kind = self.pickup(net).map_or(ItemType::None, |p| p.info.kind);
            self.forget_projectile(net);
            self.scp_pickup_destroyed(net);
            srv.destroy(net, self);
            tell!(self, srv, PickupDestroyed { pickup: sl_plugin::api::Pickup(net), kind });
        }
    }

    /// PickupPhysicsModule.ServerSetSyncData: Clear, then one Add per byte,
    /// recorded only while the pickup has observers.
    pub(super) fn set_physics_data(&mut self, srv: &Server, net: u32, bytes: &[u8]) {
        let recording = srv.identity(net).is_some_and(|i| !i.observers().is_empty());
        let pickup = self.edit::<Pickup>(net, 0, if recording { OBJECTS } else { 0 });
        pickup.data.clear();
        pickup.data.extend_from_slice(bytes);
        if recording {
            pickup.changes.push(ListOp::Clear);
            pickup.changes.extend(bytes.iter().map(|&b| ListOp::Add(b)));
        }
    }

    /// CollisionDetectionPickup.ProcessCollision: the kinetic energy damages glass.
    fn pickup_glass_collision(&mut self, srv: &mut Server, net: u32, sqr: f32, window: usize) {
        let Some(info) = self.pickup(net).map(|p| p.info) else {
            return;
        };
        let projectile = self.inventory.pickups.bodies[&net].projectile.is_some();
        let joules = info.weight * sqr / 2.;
        if joules > MIN_DAMAGE_JOULES && crate::movement::ripples::collision_detection(info.kind, projectile) {
            self.damage_window(srv, window, joules * DAMAGE_PER_JOULE, None);
        }
    }

    /// BodyArmorPickup.OnTriggerStay: an armor lying on its back lifts the
    /// small items inside it over itself, once each.
    fn lift_from_armor(&mut self, nets: &[u32]) {
        let bodies = &self.inventory.pickups.bodies;
        let flat = |b: &Body| (b.rotation * Vector::x()).y <= ARMOR_DOT && b.has_triggers();
        // Most items are no armor, and of the others there are few enough to put them in order again.
        let mut vests: Vec<u32> = bodies.iter().filter(|(_, b)| flat(b)).map(|(&net, _)| net).collect();
        vests.retain(|net| nets.binary_search(net).is_ok());
        vests.sort_unstable();
        for armor in vests {
            if self.pickup(armor).is_none_or(|p| !is_armor(p.info.kind)) {
                continue;
            }
            for &net in nets.iter().filter(|&&net| net != armor) {
                let bodies = &self.inventory.pickups.bodies;
                let (vest, item) = (&bodies[&armor], &bodies[&net]);
                if vest.sleeping && item.sleeping || (vest.position - item.position).norm() > 2. {
                    continue;
                }
                let Some(info) = self.pickup(net).map(|p| p.info) else {
                    continue;
                };
                if info.weight > ARMOR_WEIGHT_LIMIT
                    || is_armor(info.kind)
                    || vest.lifted.contains(&info.serial)
                    || !vest.trigger_touches(item)
                {
                    continue;
                }
                let up = (vest.position.y - item.position.y) * 2. + ARMOR_HEIGHT;
                let bodies = &mut self.inventory.pickups.bodies;
                bodies.get_mut(&armor).unwrap().lifted.push(info.serial);
                let item = bodies.get_mut(&net).unwrap();
                item.position.y += up;
                item.wake();
            }
        }
    }

    /// PitItemDestroyer.OnTriggerEnter.
    fn destroy_pit_items(&mut self, srv: &mut Server, nets: &[u32]) {
        let pits: Vec<_> = self.layout.pit_items().collect();
        let near = |body: &Body, (pose, half): &(crate::layout::geometry::Pose, [f32; 3])| {
            let reach = Vector::from(*half).norm() + body.reach * 2. + 0.1;
            (pose.translation.vector - body.position).norm_squared() <= reach * reach
        };
        let bodies = &self.inventory.pickups.bodies;
        let mut close: Vec<u32> =
            bodies.iter().filter(|(_, body)| pits.iter().any(|pit| near(body, pit))).map(|(&net, _)| net).collect();
        close.retain(|net| nets.binary_search(net).is_ok());
        close.sort_unstable();
        for (pose, half) in pits {
            for &net in &close {
                let fallen = self.inventory.pickups.bodies.get(&net).is_some_and(|body| {
                    let local = pose.inverse_transform_point(&body.position.into());
                    let near = (0..3).all(|i| local[i].abs() < half[i] + body.reach);
                    near && body.touches_box(&pose, half.into())
                });
                if fallen {
                    self.destroy_pickup(srv, net);
                }
            }
        }
    }

    /// Whether every item and ragdoll lies where it did after the last update and nothing around them has changed.
    pub(crate) fn pickups_rest(&self) -> bool {
        let pickups = &self.inventory.pickups;
        pickups.rest == Some(pickups.versions(&self.deaths.rigs)) && self.layout.scene.undisturbed() && !self.layout.any_waypoint_moved()
    }

    /// Rigidbody simulation at the fixed step, then PickupStandardPhysics.UpdateServer.
    pub(crate) fn update_pickups(&mut self, srv: &mut Server, dt: f32) {
        if self.pickups_rest() {
            let pickups = &mut self.inventory.pickups;
            pickups.remainder += dt;
            while pickups.remainder >= PHYSICS_STEP {
                pickups.remainder -= PHYSICS_STEP;
            }
            return;
        }
        let pickups = &mut self.inventory.pickups;
        let settling = pickups.waiting.values().any(|b| !b.frozen && !b.sleeping);
        if pickups.bodies.is_empty() && self.deaths.rigs.is_empty() && !settling {
            return;
        }
        // The flyby projectiles are kinematic and have no colliders.
        let flies = |b: &Body| b.projectile == Some(super::projectiles::Class::Flyby);
        let bodies = self.inventory.pickups.bodies.iter();
        let mut nets: Vec<u32> = bodies.filter(|(_, b)| !flies(b)).map(|(&net, _)| net).collect();
        nets.sort_unstable();
        let pickups = &mut self.inventory.pickups;
        // Pickups are children of the elevator chamber they rest in, and
        // PickupStandardPhysics.OnWaypointMoved turns their velocity with it.
        let moving = self.layout.any_waypoint_moved();
        for body in pickups.bodies.values_mut().filter(|b| moving && b.waypoint != 0 && !b.kinematic) {
            if let Some(delta) = self.layout.waypoint_delta(body.waypoint) {
                body.position = (delta * rapier3d::na::Point3::from(body.position)).coords;
                body.rotation = delta.rotation * body.rotation;
                body.velocity = delta.rotation * body.velocity;
            }
        }
        pickups.remainder += dt;
        // Only the simulation knows the items that aren't spawned.
        let spawned = nets.len();
        if settling {
            nets.extend(pickups.waiting.keys());
            nets[spawned..].sort_unstable();
            pickups.bodies.extend(pickups.waiting.drain());
        }
        while self.inventory.pickups.remainder >= PHYSICS_STEP {
            self.inventory.pickups.remainder -= PHYSICS_STEP;
            step(&self.layout.scene, &mut self.inventory.pickups.bodies, &nets, &mut self.deaths.rigs);
            self.lift_from_armor(&nets);
        }
        let pickups = &mut self.inventory.pickups;
        pickups.waiting.extend(nets.drain(spawned..).filter_map(|net| pickups.bodies.remove_entry(&net)));
        // Plugins can put things where no numbers are left to say where that is. Nobody could get them there.
        let lost: Vec<u32> = nets.iter().copied().filter(|net| self.inventory.pickups.bodies.get(net).is_some_and(Body::lost)).collect();
        for &net in &lost {
            self.destroy_pickup(srv, net);
        }
        nets.retain(|net| !lost.contains(net));
        for &net in &nets {
            let body = self.inventory.pickups.bodies.get_mut(&net).unwrap();
            // BodyArmorPickup.Update.
            if let Some(left) = body.release.as_mut().filter(|_| body.velocity.y.abs() <= ARMOR_RELEASE_VELOCITY) {
                *left -= dt;
                if *left <= 0. {
                    body.release = None;
                }
            }
            let buttons = std::mem::take(&mut body.buttons);
            for (sqr, window) in std::mem::take(&mut body.glass) {
                self.pickup_glass_collision(srv, net, sqr, window);
            }
            for button in buttons {
                let kind = self.pickup(net).map(|p| p.info.kind);
                if let (Some(door), Some(kind)) = (self.card_button_door(button), kind) {
                    self.card_hits_button(door, kind);
                }
            }
        }
        self.destroy_pit_items(srv, &nets);
        let now = srv.local_time();
        for net in nets {
            let Some(body) = self.inventory.pickups.bodies.get(&net).filter(|b| !b.kinematic) else {
                continue;
            };
            if let Some(identity) = srv.identity_mut(net) {
                identity.position = body.position.into();
                identity.rotation = components(&body.rotation);
            }
            let sleeping = body.sleeping || body.frozen;
            if sleeping && body.prev_sleeping {
                continue;
            }
            let mut body = body.clone();
            let mut destroy = false;
            if sleeping {
                body.ever_decelerated = true;
                let mut w = NetworkWriter::new();
                destroy = !self.write_rigidbody(&mut body, &mut w);
                self.set_physics_data(srv, net, w.as_slice());
            } else {
                let speed = body.velocity.norm_squared();
                if speed < body.prev_velocity {
                    body.ever_decelerated = true;
                }
                body.prev_velocity = speed;
                if body.prev_sleeping || body.next_update <= now {
                    let mut w = NetworkWriter::new();
                    destroy = !self.write_rigidbody(&mut body, &mut w);
                    let mut payload = NetworkWriter::new();
                    payload.write_bytes_and_size(Some(w.as_slice())).unwrap();
                    srv.send_rpc(
                        net,
                        0,
                        body.rpc,
                        payload.as_slice(),
                        RELIABLE,
                        true,
                    );
                    body.next_update = now + UPDATE_COOLDOWN;
                }
            }
            body.prev_sleeping = sleeping;
            self.inventory.pickups.bodies.insert(net, body);
            if destroy {
                self.destroy_pickup(srv, net);
            }
        }
        let pickups = &self.inventory.pickups;
        let still = |b: &Body| {
            (b.kinematic || (b.sleeping || b.frozen) && b.prev_sleeping)
                && b.release.is_none()
                && b.contacts.is_empty()
                && b.glass.is_empty()
                && b.buttons.is_empty()
        };
        let rest = pickups.bodies.values().all(still)
            && pickups.waiting.values().all(|b| b.sleeping || b.frozen)
            && self.deaths.rigs.rest()
            && {
                // The simulation only learns in a step who came and who went. The order in which it does decides on the last
                // digits of whatever moves next, so nobody may rest before.
                let simulation = self.layout.scene.simulation();
                simulation.all(|id| exists(id, &pickups.bodies, &self.deaths.rigs))
                    && pickups.bodies.iter().all(|(&net, b)| flies(b) || simulation.contains(net))
                    && self.deaths.rigs.simulated(&simulation)
            };
        let versions = pickups.versions(&self.deaths.rigs);
        self.inventory.pickups.rest = rest.then_some(versions);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn projectiles_sweep_the_room_floor_and_use_the_reflected_velocity_immediately() {
        use crate::{layout::Layout, roles::RoleTypeId, unity_random::UnityRandom};
        let mut l = crate::test_support::Lobby::new(1, Default::default()).await;
        l.world.layout = Layout::generate(1);
        l.world.layout.build_scene();
        let mut rng = UnityRandom::seed(1);
        for role in [
            RoleTypeId::ClassD,
            RoleTypeId::Scientist,
            RoleTypeId::FacilityGuard,
        ] {
            let (mut spawn, _) = l.world.layout.spawn_with(role, &mut rng).unwrap();
            // Close enough to reach the floor in one step at the speed of a throw.
            spawn[1] -= 0.45;
            for (kind, asset, radius, bounce) in [
                (ItemType::GrenadeHE, 427210814, 0.11, 0.3),
                (ItemType::GrenadeFlash, 2409733045, 0.037, 0.3),
                (ItemType::SCP018, 3525743409, 0.046656, 0.98),
            ] {
                let info = Info {
                    kind,
                    serial: 41,
                    weight: 0.5,
                    flags: 0,
                };
                let net = l
                    .world
                    .spawn_pickup_prefab(
                        &mut l.server,
                        asset,
                        info,
                        spawn,
                        [0., 0., 0., 1.],
                        |_| {},
                    )
                    .unwrap();
                l.world
                    .inventory
                    .pickups
                    .bodies
                    .get_mut(&net)
                    .unwrap()
                    .velocity
                    .y = -30.;
                l.world.update_pickups(&mut l.server, PHYSICS_STEP);
                let body = &l.world.inventory.pickups.bodies[&net];
                assert_eq!(body.radius, radius);
                assert!(body.position.y > spawn[1] - 0.5, "{role:?} {body:?}");
                assert!(
                    (body.velocity.y - 30.1962 * bounce).abs() < 0.1,
                    "{role:?} {body:?}"
                );
                if kind == ItemType::SCP018 {
                    assert_eq!(body.impacts.len(), 1);
                    // Collision.relativeVelocity, before the solver.
                    assert!(body.impacts[0] > 895.);
                    assert!(!body.send_freeze());
                }
                l.world.destroy_pickup(&mut l.server, net);
            }
        }
    }

    #[tokio::test]
    async fn dropped_keycard_rests_on_its_thin_edge_colliders() {
        let mut l = crate::test_support::Lobby::new(1, Default::default()).await;
        let [x, y, z] = l.world.layout.absolute(32, [0.; 3]).unwrap();
        let scene = &mut l.world.layout.scene;
        scene.colliders.insert(rapier3d::prelude::ColliderBuilder::cuboid(2., 0.01, 2.)
            .translation([x, y - 0.01, z].into()).user_data(crate::layout::geometry::MOVEMENT));
        scene.queries.update(&scene.colliders);
        let info = Info { kind: ItemType::KeycardJanitor, serial: 42, weight: 0.01, flags: 0 };
        let net = l.world.spawn_pickup(&mut l.server, info, [x, y + 1., z],
            [0., 0., 0., 1.], |_| {}).unwrap();
        for _ in 0..60 {
            l.world.update_pickups(&mut l.server, PHYSICS_STEP);
        }
        let body = &l.world.inventory.pickups.bodies[&net];
        assert!(body.sleeping && (0.005..0.025).contains(&(body.position.y - y)), "{body:?}");
    }

    /// A solid floor at the first room waypoint.
    async fn floor() -> (crate::test_support::Lobby, [f32; 3]) {
        let mut l = crate::test_support::Lobby::new(1, Default::default()).await;
        let at = l.world.layout.absolute(32, [0.; 3]).unwrap();
        let scene = &mut l.world.layout.scene;
        let floor = rapier3d::prelude::ColliderBuilder::cuboid(4., 0.5, 4.)
            .user_data(crate::layout::geometry::MOVEMENT);
        scene.colliders.insert(floor.translation([at[0], at[1] - 0.5, at[2]].into()));
        scene.queries.update(&scene.colliders);
        (l, at)
    }

    #[tokio::test]
    async fn dropped_armor_falls_flat_and_lifts_small_items_out_of_itself() {
        let (mut l, [x, y, z]) = floor().await;
        let a = l.players[0];
        l.set_role(a, crate::roles::RoleTypeId::ClassD);
        l.server.identity_mut(a).unwrap().position = [x, y + 0.6, z];
        let serial = l.world.server_add_item(&mut l.server, a, ItemType::ArmorLight).unwrap();
        let vest = l.world.server_drop_item(&mut l.server, a, serial).unwrap();
        let body = |l: &crate::test_support::Lobby, net: u32| l.world.inventory.pickups.bodies[&net].clone();
        let down = |b: &Body| (b.rotation * Vector::x()).y;
        assert!(body(&l, vest).release.is_some() && down(&body(&l, vest)) < -0.999);
        // It keeps lying on its back while it falls.
        let mut fell = false;
        for _ in 0..100 {
            l.world.update_pickups(&mut l.server, PHYSICS_STEP);
            let b = body(&l, vest);
            fell |= b.velocity.y < -1.;
            if b.release.is_some() {
                assert!(down(&b) < -0.99, "{b:?}");
            }
        }
        let rest = body(&l, vest);
        assert!(fell && rest.release.is_none() && down(&rest) < ARMOR_DOT, "{rest:?}");
        // A coin inside the vest moves on top of it, a rifle stays.
        for (kind, weight, lifted) in [(ItemType::Coin, 0.0025, true), (ItemType::GunE11SR, 3., false)] {
            let info = Info { kind, serial: 900 + kind as u16, weight, flags: 0 };
            let inside = rest.position + rest.rotation * Vector::new(0.1, 0., 0.);
            let net = l.world.spawn_pickup(&mut l.server, info, inside.into(), [0., 0., 0., 1.], |_| {}).unwrap();
            let nets = [vest.min(net), vest.max(net)];
            l.world.lift_from_armor(&nets);
            let up = body(&l, net).position.y - inside.y;
            let expected = (rest.position.y - inside.y) * 2. + ARMOR_HEIGHT;
            assert!((up - if lifted { expected } else { 0. }).abs() < 1e-4, "{kind:?} {up} {expected}");
            // Only once.
            l.world.inventory.pickups.bodies.get_mut(&net).unwrap().position = inside;
            l.world.lift_from_armor(&nets);
            assert_eq!(body(&l, net).position, inside);
            l.world.destroy_pickup(&mut l.server, net);
        }
    }

    #[tokio::test]
    async fn the_incinerator_pit_destroys_items() {
        let mut l = crate::test_support::Lobby::new(1, Default::default()).await;
        let pit = (1..60).find_map(|seed| {
            l.world.layout = crate::layout::Layout::generate(seed);
            l.world.layout.pit_items().next()
        });
        let (pose, half) = pit.expect("a map with the incinerator wayside");
        for (offset, stays) in [(half[1] + 1., true), (0., false)] {
            let at = pose * rapier3d::na::Point3::new(0., offset, 0.);
            let info = Info { kind: ItemType::Coin, serial: 77, weight: 0.1, flags: 0 };
            let net = l.world.spawn_pickup(&mut l.server, info, at.coords.into(), [0., 0., 0., 1.], |_| {}).unwrap();
            l.world.update_pickups(&mut l.server, 0.);
            assert_eq!(l.world.pickup(net).is_some(), stays);
        }
    }

    #[tokio::test]
    async fn overlapping_pickup_recovers_and_freezes_at_its_synced_transform() {
        use crate::{layout::Layout, test_support::Lobby};
        use rapier3d::prelude::ColliderBuilder;
        let mut l = Lobby::new(1, Default::default()).await;
        l.world.layout = Layout::generate(1);
        let [x, y, z] = l.world.layout.absolute(32, [0.; 3]).unwrap();
        let scene = &mut l.world.layout.scene;
        scene.colliders.insert(
            ColliderBuilder::cuboid(4., 0.01, 4.)
                .translation([x, y - 0.01, z].into())
                .user_data(crate::layout::geometry::MOVEMENT),
        );
        scene.queries.update(&scene.colliders);
        let info = Info {
            kind: ItemType::SCP018,
            serial: 41,
            weight: 0.5,
            flags: 0,
        };
        let net = l
            .world
            .spawn_pickup(
                &mut l.server,
                info,
                [x - 0.25, y + 0.02, z + 0.5],
                [0., 0., 0., 1.],
                |_| {},
            )
            .unwrap();
        let moving = &l.world.pickup(net).unwrap().data;
        assert_eq!(moving.len(), 36);
        assert_eq!(moving[0], 0);
        // Depenetration, then the 0.4 s PhysX wake counter.
        for _ in 0..60 {
            l.world.update_pickups(&mut l.server, PHYSICS_STEP);
        }
        let body = &l.world.inventory.pickups.bodies[&net];
        assert!(body.sleeping, "{body:?}");
        assert!((body.position.y - y - body.radius).abs() < 0.005, "{body:?}");
        let transform = l.server.identity(net).unwrap().position;
        assert_eq!(Vector::from(transform), body.position);
        let pickup = l.world.pickup(net).unwrap();
        assert_eq!(pickup.info, info);
        let data = &pickup.data;
        // Order, waypoint + three signed offsets, low precision quaternion.
        // Sleeping bodies omit both velocity vectors.
        assert_eq!(data.len(), 12);
        assert_eq!(data[0], 2);
        let relative = std::array::from_fn(|i| {
            f32::from(i16::from_le_bytes([data[2 + 2 * i], data[3 + 2 * i]])) / 256.
        });
        let synced = l.world.layout.absolute(data[1], relative).unwrap();
        for (actual, wire) in transform.into_iter().zip(synced) {
            assert!((actual - wire).abs() <= 1. / 256.);
        }
    }

    #[tokio::test]
    async fn stacked_pickups_collide_and_wake_when_their_support_goes() {
        let mut l = crate::test_support::Lobby::new(1, Default::default()).await;
        let [x, y, z] = l.world.layout.absolute(32, [0.; 3]).unwrap();
        let scene = &mut l.world.layout.scene;
        let floor = rapier3d::prelude::ColliderBuilder::cuboid(2., 0.5, 2.)
            .user_data(crate::layout::geometry::MOVEMENT);
        scene.colliders.insert(floor.translation([x, y - 0.5, z].into()));
        scene.queries.update(&scene.colliders);
        let spawn = |l: &mut crate::test_support::Lobby, height: f32| {
            let info = Info { kind: ItemType::Medkit, serial: 42, weight: 0.8, flags: 0 };
            l.world.spawn_pickup(&mut l.server, info, [x, y + height, z], [0., 0., 0., 1.], |_| {}).unwrap()
        };
        let below = spawn(&mut l, 0.3);
        let above = spawn(&mut l, 0.9);
        for _ in 0..200 {
            l.world.update_pickups(&mut l.server, PHYSICS_STEP);
        }
        let height = |l: &crate::test_support::Lobby, net: u32| {
            let body = &l.world.inventory.pickups.bodies[&net];
            assert!(body.sleeping && body.velocity == Vector::zeros(), "{body:?}");
            body.position.y
        };
        let (low, high) = (height(&l, below), height(&l, above));
        assert!(high > low + 0.05, "{low} {high}");
        assert_eq!(l.world.inventory.pickups.bodies[&above].mass, 0.8);
        // The upper medkit falls once the lower one is picked up.
        l.world.destroy_pickup(&mut l.server, below);
        for _ in 0..200 {
            l.world.update_pickups(&mut l.server, PHYSICS_STEP);
        }
        assert!((height(&l, above) - low).abs() < 0.02);
    }

    #[test]
    fn info_and_subclass_sync_vars_follow_the_shared_mask() {
        assert_eq!(function_hash(PHYSICS_RPC), 254399230u32 as u16);
        let pickup = Pickup {
            info: Info {
                kind: ItemType::Ammo9x19,
                serial: 0x1234,
                weight: 0.4,
                flags: Info::IN_USE,
            },
            extra: Extra::Ammo(15),
            data: vec![7, 8],
            changes: vec![],
        };
        let mut w = NetworkWriter::new();
        pickup.serialize_objects(&mut w, true).unwrap();
        pickup.serialize(&mut w, true, 0).unwrap();
        let mut expected = vec![2, 0, 0, 0, 7, 8, 0, 0, 0, 0, 29, 0x34, 0x12];
        expected.extend(0.4f32.to_le_bytes());
        expected.extend([2, 15, 0]);
        assert_eq!(w.as_slice(), expected);
        // A delta with only SavedAmmo dirty writes the full mask at both levels.
        let mut w = NetworkWriter::new();
        pickup.serialize_objects(&mut w, false).unwrap();
        pickup.serialize(&mut w, false, 2 | OBJECTS).unwrap();
        let mut expected = vec![0; 8];
        expected.extend(2u64.to_le_bytes());
        expected.extend(2u64.to_le_bytes());
        expected.extend([15, 0]);
        assert_eq!(w.as_slice(), expected);
        let a = pickup.info;
        assert!(a.same(&Info { serial: 9, ..a }));
    }
}
