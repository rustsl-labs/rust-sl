//! DynamicRagdoll: the server's own simulation of a body. Nothing here is
//! synchronized, but corpse abilities measure to LinkedRigidbodiesTransforms.
//! Players pass through the bodies: the Ragdoll layer collides with neither
//! Player nor Hitbox.
use crate::HashMap;
use crate::{
    damage::{DamageHandler, Hitbox, Kind, Scp3114Attack},
    inventory::pickups::shapes::{colliders, reach, RawCollider},
    roles::RoleTypeId as Role,
    World,
};
use rapier3d::{
    na::{Isometry3, Matrix3, Rotation3, UnitQuaternion, Vector3 as Vector3Of},
    parry::query::Ray,
    prelude::Aabb,
};
use serde::Deserialize;
use sl_core::Server;
use sl_physics::{Joint, Part, Simulation, State};
use std::sync::OnceLock;

type Vector = Vector3Of<f32>;

/// Marks simulation ids of ragdoll parts, next to the net ids of pickups.
const PART_ID: u32 = 1 << 31;
const MAX_PARTS: u32 = 32;
fn part_id(net: u32, index: usize) -> u32 {
    PART_ID | (net * MAX_PARTS + index as u32)
}
/// The ragdoll owning a simulation id, or None for a pickup.
pub(crate) fn owner(id: u32) -> Option<u32> {
    (id & PART_ID != 0).then_some((id & !PART_ID) / MAX_PARTS)
}

const GRAVITY: f32 = -9.81;
/// Scp1507Ragdoll._unfreezeDelay, in FixedUpdates.
const UNFREEZE_DELAY: u8 = 3;
/// FirearmDamageHandler.HitboxToForce by HitboxType, and UpwardVelocityFactor
/// times the 127 of a full direction.
const HITBOX_FORCE: [f32; 3] = [0.08, 0.016, 0.08];
const UPWARD_FORCE: f32 = 12.7;
/// Scp018DamageHandler.ProcessRagdoll.
const BALL_BOOST: f32 = 3.;
/// Scp939DamageHandler and Scp953DamageHandler force scales.
const LUNGE_FORCE: f32 = 6.;
const POUNCE_FORCE: f32 = 3.;
const SECONDARY_HEIGHT: f32 = 3.5;
const SECONDARY_SPEED: f32 = 5.5;
/// Scp953GrappleReceiverDeathAnimation: KillDestroyDelay and 1 / _dissolveSpeed.
const RELEASE_DELAY: f64 = 1.1;
const DISSOLVE_TIME: f64 = 1. / 1.13;

#[derive(Deserialize)]
struct RawJoint {
    parent: usize,
    axis: [f32; 3],
    swing_axis: [f32; 3],
    /// Low twist, high twist, swing 1 and swing 2, in degrees.
    limits: [f32; 4],
    twist_spring: [f32; 2],
    swing_spring: [f32; 2],
    preprocessing: bool,
}
#[derive(Deserialize)]
struct RawBody {
    name: String,
    position: [f32; 3],
    rotation: [f32; 4],
    mass: f32,
    damping: [f32; 2],
    colliders: Vec<RawCollider>,
    joint: Option<RawJoint>,
    hitbox: Option<u8>,
}
/// One Rigidbody of a ragdoll prefab, posed relative to its root.
struct Body {
    name: String,
    local: Isometry3<f32>,
    mass: f32,
    damping: [f32; 2],
    solids: Vec<Part>,
    joint: Option<(usize, Joint)>,
    hitbox: Option<u8>,
}
struct Data {
    prefabs: HashMap<u32, Vec<Body>>,
    /// Scp1507Ragdoll variants by role.
    flamingos: HashMap<i8, Vec<Vec<Body>>>,
    /// Scp3114RagdollToBonesConverter._boneParts.
    bones: Vec<Body>,
}
pub(super) fn prepare() {
    data();
}
fn data() -> &'static Data {
    #[derive(Deserialize)]
    struct Raw {
        prefabs: HashMap<u32, Vec<RawBody>>,
        flamingos: HashMap<i8, Vec<Vec<RawBody>>>,
        bones: Vec<RawBody>,
    }
    static DATA: OnceLock<Data> = OnceLock::new();
    DATA.get_or_init(|| {
        let raw: Raw = serde_json::from_str(include_str!("../../../../data/ragdolls.json")).unwrap();
        let variants = |v: Vec<Vec<RawBody>>| v.into_iter().map(load).collect();
        Data {
            prefabs: raw.prefabs.into_iter().map(|(id, v)| (id, load(v))).collect(),
            flamingos: raw.flamingos.into_iter().map(|(role, v)| (role, variants(v))).collect(),
            bones: load(raw.bones),
        }
    })
}
fn load(raw: Vec<RawBody>) -> Vec<Body> {
    let poses: Vec<_> = raw
        .iter()
        .map(|b| Isometry3::from_parts(b.position.into(), crate::inventory::pickups::quaternion(b.rotation)))
        .collect();
    raw.into_iter()
        .enumerate()
        .map(|(i, b)| Body {
            name: b.name.to_lowercase(),
            local: poses[i],
            mass: b.mass,
            damping: b.damping,
            solids: colliders(b.colliders).0,
            joint: b.joint.map(|j| {
                // The anchor is the origin of the jointed body and Unity
                // configures the connected one from the initial pose.
                let x = Vector::from(j.axis).normalize();
                let z = x.cross(&Vector::from(j.swing_axis)).normalize();
                let basis = Matrix3::from_columns(&[x, z.cross(&x), z]);
                let turn = UnitQuaternion::from_rotation_matrix(&Rotation3::from_matrix_unchecked(basis));
                let child = Isometry3::from_parts(Vector::zeros().into(), turn);
                let [low, high, swing1, swing2] = j.limits.map(f32::to_radians);
                let joint = Joint {
                    parent: poses[j.parent].inverse() * poses[i] * child,
                    child,
                    twist: [low, high],
                    swing: [swing1, swing2],
                    twist_spring: j.twist_spring,
                    swing_spring: j.swing_spring,
                    preprocessing: j.preprocessing,
                };
                (j.parent, joint)
            }),
            hitbox: b.hitbox,
        })
        .collect()
}
/// `Instantiate` under a root of this scale. Every ragdoll
/// of the game is scaled uniformly.
fn scaled(solids: &[Part], scale: f32) -> Vec<Part> {
    solids
        .iter()
        .map(|p| {
            let mut part = p.clone();
            part.local.translation.vector *= scale;
            if scale != 1. {
                part.shape = crate::inventory::pickups::shapes::resize(&p.shape, scale);
            }
            part
        })
        .collect()
}

struct Piece {
    body: &'static Body,
    solids: Vec<Part>,
    reach: f32,
    state: State,
}
impl Piece {
    fn new(body: &'static Body, at: Isometry3<f32>, scale: f32) -> Self {
        let solids = scaled(&body.solids, scale);
        Self {
            body,
            reach: reach(&solids),
            solids,
            state: State {
                position: at.translation.vector,
                rotation: at.rotation,
                velocity: Vector::zeros(),
                angular: Vector::zeros(),
                mass: body.mass,
                sleeping: false,
                kinematic: false,
                upright: false,
            },
        }
    }
    fn pose(&self) -> Isometry3<f32> {
        Isometry3::from_parts(self.state.position.into(), self.state.rotation)
    }
}
/// The rigidbodies of one DynamicRagdoll.
pub(crate) struct Rig {
    pieces: Vec<Piece>,
    scale: f32,
    /// Scp1507Ragdoll._unfreezeDelay.
    delay: u8,
    /// The pieces were replaced and the simulated ones must go.
    stale: bool,
    /// Kinematic in the jaws of an SCP-953.
    held: bool,
    /// Its colliders are disabled.
    ghost: bool,
    /// When a finished grapple lets go of the body or dissolves it.
    release: Option<f64>,
}
impl Rig {
    fn new(net_role: Role, asset: u32, root: Isometry3<f32>, scale: f32) -> Option<Self> {
        let data = data();
        let flamingo = data.flamingos.get(&(net_role as i8)).filter(|_| !data.prefabs.contains_key(&asset));
        let bodies = match flamingo {
            Some(variants) => {
                let pick = crate::unity_random::stream().int(0, variants.len() as i32);
                &variants[pick as usize]
            }
            None => data.prefabs.get(&asset)?,
        };
        let pose = |b: &Body| {
            let offset = b.local.translation.vector * scale;
            root * Isometry3::from_parts(offset.into(), b.local.rotation)
        };
        let mut pieces: Vec<_> = bodies.iter().map(|b| Piece::new(b, pose(b), scale)).collect();
        for piece in &mut pieces {
            piece.state.kinematic = flamingo.is_some();
        }
        let delay = if flamingo.is_some() { UNFREEZE_DELAY } else { 0 };
        Some(Self { pieces, scale, delay, stale: false, held: false, ghost: false, release: None })
    }
    fn set_velocity(&mut self, velocity: Vector) {
        for piece in &mut self.pieces {
            piece.state.velocity = velocity;
        }
    }
    /// DamageHandlerBase.ProcessRagdoll, run by BasicRagdoll.Start. `hit` is
    /// the attacker position a secondary SCP-939 lunge pushes away from.
    fn process(&mut self, handler: &DamageHandler, root: Vector, hit: Option<Vector>) {
        let start = Vector::from(handler.start_velocity.map(|v| (v * 100.).round_ties_even() as i16 as f32 / 100.));
        match &handler.kind {
            Kind::Scp3114 { kind: Scp3114Attack::SkinSteal(replaced), .. } => {
                self.process(replaced, root, hit);
                self.convert();
            }
            Kind::Scp3114 { starting_ragdoll: true, .. } => self.set_velocity(Vector::y() * GRAVITY),
            Kind::Scp939 { kind: 15, rotation, .. } => self.pounce(*rotation, LUNGE_FORCE),
            Kind::Scp939 { kind: 16, .. } => {
                let mut away = root - hit.unwrap_or(root);
                away.y = SECONDARY_HEIGHT;
                self.set_velocity(away.normalize() * SECONDARY_SPEED);
            }
            Kind::Scp953 { kind: 2, rotation } => self.pounce(*rotation, POUNCE_FORCE),
            // DisruptorActionModule.FiringState.FiringRapid only.
            Kind::Disruptor { state } if *state != 1 => {}
            Kind::Scp018 { .. } => {
                self.set_velocity(start);
                for piece in self.pieces.iter_mut().filter(|p| p.body.hitbox == Some(Hitbox::Body as u8)) {
                    piece.state.velocity *= BALL_BOOST;
                }
            }
            Kind::Firearm(f) | Kind::CustomReasonFirearm { firearm: f, .. } => {
                self.set_velocity(start);
                use crate::inventory::ItemType::{Ammo12gauge, Ammo44cal, Ammo9x19};
                // FirearmDamageHandler.AmmoToForce.
                let ammo = match i32::from(f.ammo) {
                    a if a == Ammo12gauge as i32 => 1.9,
                    a if a == Ammo44cal as i32 => 1.2,
                    a if a == Ammo9x19 as i32 => 0.7,
                    _ => 1.,
                };
                let force = HITBOX_FORCE[handler.hitbox as usize] * ammo;
                let push = Vector::new(f.direction_x.into(), 0., f.direction_z.into()) * force;
                for piece in &mut self.pieces {
                    piece.state.velocity.y += force * UPWARD_FORCE;
                    if piece.body.hitbox == Some(handler.hitbox as u8) {
                        piece.state.velocity += push;
                    }
                }
            }
            _ => self.set_velocity(start),
        }
    }
    /// Scp939RagdollPounceAnimation.ProcessRagdoll: the legs fly back and the
    /// upper body is thrown to the ground.
    fn pounce(&mut self, rotation: u8, scale: f32) {
        let heights = self.pieces.iter().map(|p| p.state.position.y);
        let (low, high) = heights.fold((f32::MAX, f32::MIN), |(a, b), y| (a.min(y), b.max(y)));
        let middle = (low + high) * 0.5;
        let yaw = (f32::from(rotation) * (360. / 255.)).to_radians();
        let (sin, cos) = 45f32.to_radians().sin_cos();
        let forward = Vector::new(yaw.sin() * cos, -sin, yaw.cos() * cos) * scale;
        let lerp = |a: f32, b: f32, v: f32| if a == b { 0. } else { ((v - a) / (b - a)).clamp(0., 1.) };
        for piece in &mut self.pieces {
            let y = piece.state.position.y;
            let factor = if y < middle { -lerp(middle, low, y) } else { 5. * lerp(middle, high, y) };
            piece.state.velocity = forward * factor;
        }
    }
    /// Scp3114RagdollToBonesConverter.ConvertExisting: loose bones replace the
    /// parts whose name contains theirs.
    fn convert(&mut self) {
        let mut bones = Vec::new();
        for piece in &self.pieces {
            let Some(bone) = data().bones.iter().find(|b| piece.body.name.contains(&b.name)) else {
                continue;
            };
            let offset = bone.local.translation.vector * self.scale;
            let at = piece.pose() * Isometry3::from_parts(offset.into(), bone.local.rotation);
            let mut new = Piece::new(bone, at, self.scale);
            new.state.velocity = piece.state.velocity;
            new.state.angular = piece.state.angular;
            bones.push(new);
        }
        self.pieces = bones;
        self.stale = true;
    }
    fn set_kinematic(&mut self, kinematic: bool) {
        for piece in &mut self.pieces {
            piece.state.kinematic = kinematic;
            piece.state.sleeping = false;
        }
    }
    /// Collider.enabled of every part.
    fn set_colliders(&mut self, enabled: bool) {
        self.stale |= self.ghost == enabled;
        self.ghost = !enabled;
    }
    /// The first linked transform within the range, as IsCorpseNearby finds it.
    fn near(&self, from: Vector, range_squared: f32) -> Option<usize> {
        self.pieces.iter().position(|p| (p.state.position - from).norm_squared() < range_squared)
    }
    /// Prepares one FixedUpdate. Returns whether anything can move.
    fn prepare(&mut self, net: u32, scene: &crate::layout::geometry::Scene, simulation: &mut Simulation, disturbed: bool, dt: f32) -> bool {
        if self.delay > 0 {
            self.delay -= 1;
            if self.delay == 0 {
                self.set_kinematic(false);
            }
        }
        let fresh = !simulation.contains(part_id(net, 0));
        if fresh {
            // Joint frames come from the prefab, so the current pose is kept.
            for (i, p) in self.pieces.iter().enumerate() {
                let solids: &[Part] = if self.ghost { &[] } else { &p.solids };
                simulation.add(part_id(net, i), solids, p.body.damping, p.state, false);
            }
            let scale = self.scale;
            for (i, p) in self.pieces.iter().enumerate() {
                if let Some((parent, joint)) = &p.body.joint {
                    let mut joint = *joint;
                    joint.parent.translation.vector *= scale;
                    simulation.link(part_id(net, *parent), part_id(net, i), &joint);
                }
            }
        }
        let mut active = false;
        for (i, p) in self.pieces.iter().enumerate() {
            simulation.push(part_id(net, i), p.state);
            if p.state.kinematic || (p.state.sleeping && !disturbed && !fresh) {
                continue;
            }
            active |= !p.state.sleeping;
            let margin = p.reach + (p.state.velocity.norm() - GRAVITY * dt) * dt + 0.05;
            let extents = Vector::repeat(margin);
            let bounds = Aabb::new((p.state.position - extents).into(), (p.state.position + extents).into());
            let layers = p.solids.iter().fold(0, |mask, s| mask | s.surface.layer);
            scene.stream(simulation, &bounds, layers);
        }
        active
    }
}

#[derive(Default)]
pub(crate) struct Rigs(HashMap<u32, Rig>);
impl Rigs {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub(super) fn insert(&mut self, net: u32, rig: Option<Rig>) {
        self.0.extend(rig.map(|r| (net, r)));
    }
    pub(crate) fn remove(&mut self, net: u32) {
        self.0.remove(&net);
    }
    /// Whether every part of every ragdoll lies still, with nothing to do for any.
    pub(crate) fn rest(&self) -> bool {
        let still = |p: &Piece| p.state.kinematic || p.state.sleeping;
        self.0.values().all(|r| !r.stale && r.delay == 0 && r.pieces.iter().all(still))
    }
    /// Whether the simulation holds the parts of all of them.
    pub(crate) fn simulated(&self, simulation: &Simulation) -> bool {
        self.0.keys().all(|&net| simulation.contains(part_id(net, 0)))
    }
    /// Whether the simulated parts of this ragdoll still belong to it.
    pub(crate) fn keeps(&self, net: u32) -> bool {
        self.0.get(&net).is_some_and(|r| !r.stale)
    }
    /// Before one FixedUpdate of the scene, after the stale bodies are gone.
    pub(crate) fn prepare(&mut self, scene: &crate::layout::geometry::Scene, simulation: &mut Simulation, disturbed: bool, dt: f32) -> bool {
        let mut nets: Vec<u32> = self.0.keys().copied().collect();
        nets.sort_unstable();
        let mut active = false;
        for net in nets {
            let rig = self.0.get_mut(&net).unwrap();
            rig.stale = false;
            active |= rig.prepare(net, scene, simulation, disturbed, dt);
        }
        active
    }
    pub(crate) fn pull(&mut self, simulation: &mut Simulation) {
        for (&net, rig) in &mut self.0 {
            for (i, piece) in rig.pieces.iter_mut().enumerate() {
                if let Some(state) = simulation.pull(part_id(net, i)) {
                    piece.state = state;
                }
            }
        }
    }
    /// RagdollAbilityBase.IsCorpseNearby: the linked transform in range. SCPs
    /// without a DynamicRagdoll, and SCP-173 with its empty list, have none.
    pub(crate) fn near(&self, net: u32, from: Vector, range_squared: f32) -> Option<usize> {
        self.0.get(&net)?.near(from, range_squared)
    }
    /// The position of the transform an ability locked on to.
    pub(crate) fn part(&self, net: u32, index: usize) -> Option<Vector> {
        Some(self.0.get(&net)?.pieces.get(index)?.state.position)
    }
    /// The distance to the first collider of this ragdoll along a ray.
    pub(crate) fn raycast(&self, net: u32, origin: Vector, dir: Vector, max: f32) -> Option<f32> {
        let ray = Ray::new(origin.into(), dir);
        let parts = self.0.get(&net).filter(|r| !r.ghost)?.pieces.iter().flat_map(|p| p.solids.iter().map(|s| (p.pose() * s.local, s)));
        parts.filter_map(|(at, s)| s.shape.cast_ray(&at, &ray, max, true)).min_by(f32::total_cmp)
    }
    /// Rigidbody.AddForce with ForceMode.Impulse on every part.
    pub(crate) fn push(&mut self, net: u32, impulse: Vector) {
        for piece in self.0.get_mut(&net).into_iter().flat_map(|r| &mut r.pieces) {
            piece.state.velocity += impulse / piece.state.mass;
        }
    }
    /// Runs out the delay after a grapple.
    #[cfg(test)]
    pub(crate) fn expire(&mut self, net: u32) {
        self.0.get_mut(&net).unwrap().release = Some(0.);
    }
    pub(super) fn convert(&mut self, net: u32) {
        if let Some(rig) = self.0.get_mut(&net) {
            rig.convert();
        }
    }
}

/// The part of a finished or running grapple that moves its victim's body.
pub(crate) enum Grapple {
    Dragged,
    Disguised,
    Abandoned,
}

impl World {
    /// DynamicRagdoll of a body just spawned, pushed by its damage handler.
    pub(super) fn create_rig(&mut self, srv: &Server, net: u32, asset: u32) {
        let (Some(identity), Some(body)) = (srv.identity(net), self.deaths.ragdolls.get(&net)) else {
            return;
        };
        let at = Vector::from(identity.position);
        let root = Isometry3::from_parts(at.into(), crate::inventory::pickups::quaternion(identity.rotation));
        let hit = match &body.handler.kind {
            Kind::Scp939 { hit, .. } => self.layout.absolute(hit.waypoint, hit.relative).map(Vector::from),
            _ => None,
        };
        // One as large as the map, or a point, would take the simulation forever.
        let scale = Vector::from(body.scale).mean().clamp(0.05, 10.);
        let mut rig = Rig::new(body.role, asset, root, scale);
        if let Some(rig) = &mut rig {
            rig.process(&body.handler, at, hit);
        }
        self.deaths.rigs.insert(net, rig);
    }

    /// Scp953GrappleReceiverDeathAnimation.UpdateGrapple.
    pub(crate) fn update_grappled_bodies(&mut self, srv: &mut Server) {
        let now = srv.local_time();
        for (simulator, serial, grapple) in self.grapples() {
            let Some(net) = self.deaths.ragdolls.iter().find(|(_, r)| r.serial == serial).map(|(&net, _)| net) else {
                continue;
            };
            let Some(mut rig) = self.deaths.rigs.0.remove(&net) else {
                continue;
            };
            // UpdatePhysics.
            if !rig.held {
                rig.held = true;
                rig.set_kinematic(true);
                rig.set_colliders(false);
            }
            for piece in &mut rig.pieces {
                if let Some(at) = self.grappled_piece(simulator, &piece.body.name) {
                    (piece.state.position, piece.state.rotation) = (at.translation.vector, at.rotation);
                }
            }
            match grapple {
                Grapple::Dragged => {}
                Grapple::Abandoned => {
                    rig.set_colliders(true);
                    if now >= *rig.release.get_or_insert(now + RELEASE_DELAY) {
                        rig.held = false;
                        rig.set_kinematic(false);
                        self.destroy_grapple(simulator);
                    }
                }
                Grapple::Disguised => {
                    if now >= *rig.release.get_or_insert(now + DISSOLVE_TIME) {
                        self.destroy_grapple(simulator);
                        srv.destroy(net, self);
                        continue;
                    }
                }
            }
            self.deaths.rigs.0.insert(net, rig);
        }
    }
}

#[cfg(test)]
mod tests;
