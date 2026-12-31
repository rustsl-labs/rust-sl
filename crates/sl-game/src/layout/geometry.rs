//! Unity prefab shapes, shared across room instances and round resets.
#[path = "glass.rs"]
pub(crate) mod glass;
use crate::HashMap;
use super::{
    rigs::{Instance, Posed},
    Layout, Placed, Spawn, Vec3,
};
use rapier3d::{
    na::{DMatrix, Quaternion},
    parry::{
        bounding_volume::{BoundingVolume, SimdAabb},
        partitioning::{Qbvh, QbvhUpdateWorkspace, SimdVisitStatus, SimdVisitor},
        query::{cast_shapes, visitors::BoundingVolumeIntersectionsVisitor, ShapeCastOptions},
        simba::simd::{SimdBool, SimdPartialOrd, SimdValue},
    },
    prelude::*,
};
use std::sync::OnceLock;

pub(crate) const DEFAULT_LAYER: u128 = 1;
const PLAYER_SOLID: u128 = 2;
/// A collider under an InteractableCollider.
pub(crate) const INTERACTABLE: u128 = 4;
const PASSABLE: u128 = 8;
pub(crate) const DOOR: u128 = 16;
const VISION_BLOCKER: u128 = 32;
const GLASS: u128 = 64;
const SCP_ONLY: u128 = 128;
const OPEN: u128 = 256;
const HITREG_EXTRA: u128 = 512;
const LAYER_SHIFT: u32 = 10;
/// Set in the stored layer of trigger colliders.
const TRIGGER: u128 = 32;
const MATERIAL_SHIFT: u32 = 16;
/// A solid collider turned into a trigger (DoorVariant.SetColliders). Queries
/// still hit it, bodies and players do not.
const GHOST: u128 = 1 << 20;
/// The trigger of a PitKiller.
const PIT: u128 = 1 << 21;
/// The collider of a KeycardButton.
pub(crate) const CARD_BUTTON: u128 = 1 << 22;
const ROOM_SHIFT: u32 = 32;

pub(crate) const VISION: u128 = DEFAULT_LAYER | DOOR;
pub(crate) const SCP_VISION: u128 = VISION | VISION_BLOCKER;
pub(crate) const ATTACK: u128 = VISION | GLASS;
pub(crate) const HITREG: u128 = ATTACK | HITREG_EXTRA;
pub(crate) const MOVEMENT: u128 = PLAYER_SOLID;
/// Native query word for player-solid shapes outside the ScpOnly layer
/// (Scp173MovementModule.TpMask and other player-collision masks without
/// SCP-only barriers).
pub(crate) const NATIVE_PLAYER_NO_SCP_ONLY: u32 = 1 << 17;
/// The query word of a player that nothing solid lets through, the same shapes as `PLAYER_SOLID`.
const EVERY_PLAYER_SOLID: u32 = 1 << 16;
#[derive(Default)]
pub(crate) struct Queries {
    native: std::cell::RefCell<Option<sl_physics::Scene>>,
    /// Pickup rigidbodies and the static colliders near them.
    simulation: std::cell::RefCell<Option<sl_physics::Simulation>>,
    tree: Qbvh<ColliderHandle>,
    workspace: QbvhUpdateWorkspace,
    /// `tree` has yet to follow the colliders that moved.
    stale: bool,
    /// The triggers of every PitKiller and their bounds.
    pits: Vec<(ColliderHandle, Aabb)>,
    /// The same bounds, four at a time.
    pit_groups: Vec<SimdAabb>,
    /// Changes when a region already streamed into `native` may miss a collider.
    epoch: u64,
    moved: Moved,
}
/// The colliders that moved lately, so that a player at rest far from them stays at rest.
#[derive(Default)]
struct Moved {
    revision: u64,
    /// Revisions before this one are forgotten.
    horizon: u64,
    recent: std::collections::VecDeque<(u64, Aabb)>,
    /// Where each collider that ever moved was left.
    placed: HashMap<ColliderHandle, (Pose, Aabb)>,
}
impl Moved {
    const KEPT: usize = 1024;
    /// Notes where a collider is. Returns whether it was elsewhere.
    fn record(&mut self, h: ColliderHandle, c: &Collider) -> bool {
        let now = (*c.position(), c.compute_aabb());
        let before = self.placed.insert(h, now);
        if before == Some(now) {
            return false;
        }
        self.revision += 1;
        let Some((_, before)) = before else {
            // It left an unknown place.
            self.horizon = self.revision;
            self.recent.clear();
            return true;
        };
        if self.recent.len() == Self::KEPT {
            self.horizon = self.recent.pop_front().unwrap().0;
        }
        self.recent.push_back((self.revision, before.merged(&now.1)));
        true
    }
    /// Whether nothing moved in `area` after a revision.
    fn still(&self, since: u64, area: &Aabb) -> bool {
        since >= self.horizon
            && self.recent.iter().rev().take_while(|m| m.0 > since).all(|m| !m.1.intersects(area))
    }
}
/// Query bits of a collider in the native scene, zero for the ones it never holds.
fn native_mask(flags: u128) -> u32 {
    let mut mask = (flags & (HITREG | VISION_BLOCKER | PLAYER_SOLID | INTERACTABLE)) as u32;
    // Separate query bits prevent phase/SCP exceptions from leaking
    // into another player's movement or a projectile sweep.
    if flags & PLAYER_SOLID != 0 {
        for (i, ignore) in [0, SCP_ONLY, PASSABLE, SCP_ONLY | PASSABLE].iter().enumerate() {
            if flags & ignore == 0 {
                mask |= 1 << (16 + i);
            }
        }
    }
    mask
}
impl Queries {
    /// Epochs are unique among scenes: players outlive the map.
    fn invalidate(&mut self) {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.epoch = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    pub(crate) fn update(&mut self, set: &ColliderSet) {
        self.invalidate();
        let pits = set.iter().filter(|(_, c)| c.user_data & PIT != 0);
        self.pits = pits.map(|(h, c)| (h, c.compute_aabb())).collect();
        self.group_pits();
        self.moved.placed.clear();
        self.stale = false;
        self.native.get_mut().take();
        self.simulation.get_mut().take();
        self.tree
            .clear_and_rebuild(set.iter().map(|(id, c)| (id, c.compute_aabb())), 0.);
    }
    fn group_pits(&mut self) {
        let nowhere = Aabb::new_invalid();
        let group = |four: &[(ColliderHandle, Aabb)]| std::array::from_fn(|i| four.get(i).map_or(nowhere, |p| p.1));
        self.pit_groups = self.pits.chunks(SIMD_WIDTH).map(|four| SimdAabb::from(group(four))).collect();
    }
    fn update_incremental(&mut self, set: &ColliderSet, handles: &[ColliderHandle]) {
        self.follow(set, handles);
        self.settle(set);
    }
    /// Moves colliders everywhere but in the tree, which `settle` updates for
    /// all of them at once: rebalancing it takes longer than anything else here.
    fn follow(&mut self, set: &ColliderSet, handles: &[ColliderHandle]) {
        let mut missing = false;
        for &h in handles {
            let c = &set[h];
            if c.user_data & PIT != 0 {
                self.pits.retain(|pit| pit.0 != h);
                self.pits.push((h, c.compute_aabb()));
                self.group_pits();
            }
            // Animators at the end of a clip keep posing the same leaves.
            if !self.moved.record(h, c) {
                continue;
            }
            self.stale = true;
            if let Some(scene) = self.native.get_mut() {
                // A collider without an actor may enter a streamed region.
                let mask = native_mask(c.user_data);
                if !scene.relocate(h, c) && mask != 0 && c.user_data & OPEN == 0 {
                    missing |= !scene.insert(h, c, mask);
                }
            }
            if let Some(simulation) = self.simulation.get_mut() {
                simulation.relocate(h, c);
            }
            self.tree.pre_update_or_insert(h);
        }
        if missing {
            self.invalidate();
        }
    }
    fn settle(&mut self, set: &ColliderSet) {
        if std::mem::take(&mut self.stale) {
            self.tree
                .refit(0., &mut self.workspace, |h| set[*h].compute_aabb());
            self.tree.rebalance(0., &mut self.workspace);
        }
    }
    fn evict(&mut self, handle: ColliderHandle) {
        self.invalidate();
        self.moved.placed.remove(&handle);
        if let Some(scene) = self.native.get_mut() {
            scene.evict(handle);
        }
        if let Some(simulation) = self.simulation.get_mut() {
            simulation.evict(handle);
        }
    }
    fn visit(
        &self,
        bounds: &Aabb,
        stack: &mut Vec<u32>,
        mut callback: impl FnMut(&ColliderHandle) -> bool,
    ) {
        debug_assert!(!self.stale, "query before `Scene::settle`");
        self.tree.traverse_depth_first_with_stack(
            &mut BoundingVolumeIntersectionsVisitor::new(bounds, &mut callback),
            stack,
        );
    }
}
/// How far from a moving shape something still counts as close to it, in meters. More than any test is off.
const NEAR_MARGIN: f32 = 0.01;
/// Visits only what a box touches on its way, instead of all in the bounds of the whole way.
struct Swept<'a, F> {
    from: Point<SimdReal>,
    inverse: Vector<SimdReal>,
    half: Vector<SimdReal>,
    bounds: SimdAabb,
    test: &'a mut F,
}
impl<'a, F> Swept<'a, F> {
    fn new(from: Point<f32>, motion: Vector<f32>, half: Vector<f32>, bounds: &Aabb, test: &'a mut F) -> Self {
        // A direction of zero leaves a slab at a huge distance, or never.
        let inverse = motion.map(|v| 1. / if v.abs() < 1e-12 { 1e-12 } else { v });
        Self {
            from: Point::splat(from),
            inverse: Vector::splat(inverse),
            half: Vector::splat(half),
            bounds: SimdAabb::splat(*bounds),
            test,
        }
    }
}
impl<D, F: FnMut(&D) -> bool> SimdVisitor<D, SimdAabb> for Swept<'_, F> {
    fn visit(&mut self, boxes: &SimdAabb, leaves: Option<[Option<&D>; SIMD_WIDTH]>) -> SimdVisitStatus {
        let (mut enter, mut leave) = (SimdReal::splat(0.), SimdReal::splat(1.));
        for axis in 0..3 {
            let a = (boxes.mins[axis] - self.half[axis] - self.from[axis]) * self.inverse[axis];
            let b = (boxes.maxs[axis] + self.half[axis] - self.from[axis]) * self.inverse[axis];
            enter = enter.simd_max(a.simd_min(b));
            leave = leave.simd_min(a.simd_max(b));
        }
        let hit = enter.simd_le(leave) & boxes.intersects(&self.bounds);
        if let Some(leaves) = leaves {
            let mask = hit.bitmask();
            for (i, leaf) in leaves.into_iter().enumerate().filter(|(i, _)| mask & (1 << i) != 0) {
                debug_assert!(i < SIMD_WIDTH);
                if leaf.is_some_and(|leaf| !(self.test)(leaf)) {
                    return SimdVisitStatus::ExitEarly;
                }
            }
        }
        SimdVisitStatus::MaybeContinue(hit)
    }
}
/// The queries of one player, or of the scene itself.
pub(crate) struct Scratch {
    tree: Vec<u32>,
    mesh: Vec<u32>,
    // Colliders disabled for a single CharacterController.Move. Keep this
    // local to the motor so another hub's queries always see the scene.
    ignored: [Option<ColliderHandle>; 32],
    count: usize,
    /// A passable door leaf found while its door is still shut.
    pub(crate) shut: Option<ColliderHandle>,
    streamed: Streamed,
    /// Identifies the player's CharacterController in the native scene.
    owner: u64,
    rest: Option<Rest>,
}
impl Default for Scratch {
    fn default() -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        Self {
            tree: Vec::new(),
            mesh: Vec::new(),
            ignored: [None; 32],
            count: 0,
            shut: None,
            streamed: Streamed::default(),
            owner: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            rest: None,
        }
    }
}
/// A capsule the ground stopped from falling, and the state of the scene then.
struct Rest {
    center: Vector<f32>,
    /// Height, radius, skin, step and slope.
    size: [f32; 5],
    filters: u32,
    epoch: u64,
    revision: u64,
}
/// How far a capsule at rest may drift by rounding, in meters.
const REST_DRIFT: f32 = 1e-4;
/// A region whose colliders are all in the native scene of an epoch.
#[derive(Default)]
pub(crate) struct Streamed(Option<(Aabb, u64)>);
/// How far beyond a player's queries their region reaches, in meters.
const STREAM_MARGIN: f32 = 1.5;
/// PxControllerCollisionFlag::eCOLLISION_DOWN.
pub(crate) const DOWN: u8 = 4;
#[derive(Clone, Copy, Default)]
pub(crate) struct CollisionModifiers {
    pub scp: bool,
    pub phase: bool,
}
pub(crate) struct Hit {
    pub fraction: f32,
    /// Normal displacement needed when a cast starts inside the contact margin.
    pub recovery: f32,
    pub normal: Vector<f32>,
}
impl Scratch {
    /// FpcCollisionProcessor.ProcessPair, using the expanded detection capsule
    /// (distinct from the movement capsule) for overlap and forward casts.
    pub fn process_colliders(
        &mut self,
        scene: &Scene,
        at: Vector<f32>,
        capsule: Capsule,
        motion: Vector<f32>,
        modifiers: CollisionModifiers,
    ) -> f32 {
        self.count = 0;
        let mask =
            if modifiers.scp { SCP_ONLY } else { 0 } | if modifiers.phase { PASSABLE } else { 0 };
        if mask == 0 {
            return 0.;
        }
        let start = Pose::new(at, Vector::zeros());
        let bounds = capsule.compute_swept_aabb(&start, &Pose::new(at + motion, Vector::zeros()));
        let options = ShapeCastOptions::with_max_time_of_impact(1.);
        let mut casts = 0;
        let mut slowdown = 0.;
        scene.queries.visit(&bounds, &mut self.tree, |handle| {
            let collider = &scene.colliders[*handle];
            if collider.user_data & mask == 0 || collider.user_data & OPEN != 0 {
                return true;
            }
            // Impassable and fully open doors keep their colliders.
            if collider.user_data & SCP_ONLY == 0 && scene.slowdown(*handle) == 0. {
                return true;
            }
            let overlaps = rapier3d::parry::query::intersection_test(
                &start,
                &capsule,
                collider.position(),
                collider.shape(),
            )
            .unwrap_or(false);
            if !overlaps {
                if casts == 16
                    || motion == Vector::zeros()
                    || !matches!(
                        cast_shapes(
                            &start,
                            &motion,
                            &capsule,
                            collider.position(),
                            &Vector::zeros(),
                            collider.shape(),
                            options,
                        ),
                        Ok(Some(_))
                    )
                {
                    return true;
                }
                casts += 1;
            }
            self.ignored[self.count] = Some(*handle);
            self.count += 1;
            if collider.user_data & PASSABLE != 0 {
                let own = scene.slowdown(*handle);
                slowdown = f32::max(slowdown, own);
                if own >= 1. && collider.user_data & DOOR != 0 {
                    self.shut = Some(*handle);
                }
            }
            self.count < self.ignored.len()
        });
        slowdown
    }
    pub fn restore_colliders(&mut self) {
        self.count = 0;
    }

    /// Whether `sweep` of an upright capsule without skin finds anything. That takes a long way through a crowded part
    /// of the map and none of the time: it stops at the first obstacle and only looks at what is right next to the way.
    pub fn blocked(&mut self, scene: &Scene, capsule: &Capsule, start: Vector<f32>, motion: Vector<f32>) -> bool {
        let at = Pose::translation(start.x, start.y, start.z);
        let end = Pose::from_parts((start + motion).into(), at.rotation);
        let bounds = capsule.compute_swept_aabb(&at, &end);
        let options = ShapeCastOptions {
            target_distance: 0.,
            stop_at_penetration: false,
            ..ShapeCastOptions::with_max_time_of_impact(1.)
        };
        let (axis, radius) = (capsule.segment.b.coords, capsule.radius);
        let reach = |axis: Vector<f32>| axis.abs() + Vector::repeat(radius + NEAR_MARGIN);
        let mut found = false;
        let Self { tree, mesh: stack, ignored, count, .. } = self;
        let mut look = |h: &ColliderHandle| {
            let c = &scene.colliders[*h];
            if c.user_data & (PLAYER_SOLID | OPEN) != PLAYER_SOLID || ignored[..*count].contains(&Some(*h)) {
                return true;
            }
            let mut test = |other: &dyn Shape| {
                let hit = cast_shapes(c.position(), &Vector::zeros(), other, &at, &motion, capsule, options);
                if let Ok(Some(hit)) = hit {
                    found |= (c.rotation() * *hit.normal1).dot(&motion) < -1e-6;
                }
                !found
            };
            let inverse = c.position().inverse();
            let (from, way) = (inverse * Point::from(start), inverse.rotation * motion);
            let half = reach(inverse.rotation * axis);
            if let Some(mesh) = c.shape().as_trimesh() {
                let mut face = |i: &u32| test(&mesh.triangle(*i));
                let local = bounds.transform_by(&inverse);
                mesh.qbvh().traverse_depth_first_with_stack(&mut Swept::new(from, way, half, &local, &mut face), stack);
            } else if let Some(field) = c.shape().as_heightfield() {
                // Cell by cell along the way. A field has too many of them to go through all in its bounds.
                let local = bounds.transform_by(&inverse);
                let parts = (way.x.hypot(way.z) / 2.).ceil().max(1.);
                for part in 0..parts as u32 {
                    let [a, b] = [part, part + 1].map(|i| from + way * (i as f32 / parts));
                    let near = Aabb::new(a.inf(&b) - half, a.sup(&b) + half);
                    let Some(near) = near.intersection(&local) else { continue };
                    let mut open = true;
                    field.map_elements_in_local_aabb(&near, &mut |_, t| {
                        let (lo, hi) = (t.a.inf(&t.b).inf(&t.c), t.a.sup(&t.b).sup(&t.c));
                        if open && hi.iter().zip(near.mins.iter()).all(|(a, b)| a >= b) && lo.iter().zip(near.maxs.iter()).all(|(a, b)| a <= b) {
                            open = test(t);
                        }
                    });
                    if !open {
                        break;
                    }
                }
            } else {
                test(c.shape());
            }
            !found
        };
        debug_assert!(!scene.queries.stale, "query before `Scene::settle`");
        let mut visitor = Swept::new(start.into(), motion, reach(axis), &bounds, &mut look);
        scene.queries.tree.traverse_depth_first_with_stack(&mut visitor, tree);
        found
    }

    // Reuse both traversal stacks. The default best-first visitor allocates
    // a fresh priority queue for each sweep, including nested mesh queries.
    pub fn sweep(
        &mut self,
        scene: &Scene,
        shape: &dyn Shape,
        start: Vector<f32>,
        motion: Vector<f32>,
        skin: f32,
    ) -> Option<Hit> {
        self.sweep_pose(scene, shape, Pose::translation(start.x, start.y, start.z), motion, skin)
    }

    pub(crate) fn sweep_pose(
        &mut self,
        scene: &Scene,
        shape: &dyn Shape,
        at: Pose,
        motion: Vector<f32>,
        skin: f32,
    ) -> Option<Hit> {
        let start = at.translation.vector;
        let bounds = shape
            .compute_swept_aabb(&at, &Pose::from_parts((start + motion).into(), at.rotation))
            .loosened(skin);
        if let Some(ball) = shape.as_ball() {
            let radius = ball.radius + skin;
            let owner = self.owner;
            if let Some(hit) = scene.native_near(&mut self.streamed, bounds, |px| {
                px.sphere_cast_near(owner, start, radius, motion, [PLAYER_SOLID as u32, EVERY_PLAYER_SOLID])
            }) {
                // Resolve initial overlap with signed witness separation. Some
                // PhysX geometries return zero MTD even for deep contacts.
                match hit {
                    None => return None,
                    Some(h) if h.distance > 0. => {
                        return Some(Hit {
                            fraction: h.distance / motion.norm(),
                            recovery: 0.,
                            normal: h.normal,
                        })
                    }
                    _ => {}
                }
            }
        }
        let mut closest = None;
        let mut options = ShapeCastOptions {
            target_distance: skin,
            stop_at_penetration: false,
            ..ShapeCastOptions::with_max_time_of_impact(1.)
        };
        scene.queries.visit(&bounds, &mut self.tree, |h| {
            let c = &scene.colliders[*h];
            if c.user_data & (PLAYER_SOLID | OPEN) != PLAYER_SOLID
                || self.ignored[..self.count].contains(&Some(*h))
            {
                return true;
            }
            let mut test = |other: &dyn Shape| {
                if let Ok(Some(hit)) = cast_shapes(
                    c.position(),
                    &Vector::zeros(),
                    other,
                    &at,
                    &motion,
                    shape,
                    options,
                ) {
                    let normal = c.rotation() * *hit.normal1;
                    if normal.dot(&motion) < -1e-6 {
                        options.max_time_of_impact = hit.time_of_impact;
                        // At TOI zero Parry returns contact witnesses on the uninflated
                        // shapes. Resolve their signed separation in world space. A
                        // fixed epsilon alone leaves spawned bodies sunk for seconds.
                        let recovery = if hit.time_of_impact == 0. {
                            let separation = at * hit.witness2 - c.position() * hit.witness1;
                            (skin - separation.dot(&normal)).max(0.)
                        } else {
                            0.
                        };
                        closest = Some(Hit {
                            recovery,
                            fraction: hit.time_of_impact,
                            normal,
                        });
                    }
                }
            };
            if let Some(mesh) = c.shape().as_trimesh() {
                let local = bounds.transform_by(&c.position().inverse());
                let mut face = |i: &u32| {
                    test(&mesh.triangle(*i));
                    true
                };
                mesh.qbvh().traverse_depth_first_with_stack(
                    &mut BoundingVolumeIntersectionsVisitor::new(&local, &mut face),
                    &mut self.mesh,
                );
            } else if let Some(field) = c.shape().as_heightfield() {
                field.map_elements_in_local_aabb(
                    &bounds.transform_by(&c.position().inverse()),
                    &mut |_, t| test(t),
                );
            } else {
                test(c.shape());
            }
            true
        });
        closest
    }
}
pub(crate) type Pose = Isometry<f32>;
pub(crate) fn pose(p: Vec3, [x, y, z, w]: [f32; 4]) -> Pose {
    Pose::from_parts(
        p.into(),
        Rotation::new_normalize(Quaternion::new(w, x, y, z)),
    )
}
impl Placed {
    pub(super) fn pose(&self) -> Pose {
        Pose::new(self.position.into(), Vector::y() * self.yaw.to_radians())
    }
}

struct ShapeRecord {
    local: Pose,
    flags: u128,
    wall: u8,
    shape: SharedShape,
    /// Animator instance, bone and animated BoxCollider.
    rig: Option<(Instance, Option<u8>, Option<u8>)>,
}
struct Library {
    contact_offset: f32,
    prefabs: HashMap<u32, Vec<ShapeRecord>>,
    #[cfg(test)]
    names: HashMap<&'static str, Vec<u32>>,
}
struct Reader(&'static [u8]);
impl Reader {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let (a, b) = self.0.split_at(N);
        self.0 = b;
        a.try_into().unwrap()
    }
    fn number(&mut self) -> u32 {
        u32::from_le_bytes(self.take())
    }
    fn floats<const N: usize>(&mut self) -> [f32; N] {
        std::array::from_fn(|_| f32::from_le_bytes(self.take()))
    }
}

/// Cooks the meshes of the facility. Otherwise the first player to come near one of them holds up the frame.
pub(crate) fn prepare() {
    for ShapeRecord { shape, .. } in library().prefabs.values().flatten() {
        sl_physics::prepare(shape);
    }
}

// geometry.py stores offsets relative to the end of the variable-length record table.
fn library() -> &'static Library {
    static DATA: OnceLock<Library> = OnceLock::new();
    DATA.get_or_init(|| {
        let mut r = Reader(include_bytes!("../../../../data/geometry.bin"));
        assert_eq!(r.take(), *b"SLG4", "unsupported collider format");
        let [contact_offset] = r.floats();
        assert!(contact_offset.is_finite() && contact_offset > 0.);
        let mut names: HashMap<_, Vec<_>> = HashMap::default();
        for _ in 0..r.number() {
            let key = r.number();
            let len = u16::from_le_bytes(r.take()) as usize;
            let (name, rest) = r.0.split_at(len);
            r.0 = rest;
            names
                .entry(std::str::from_utf8(name).unwrap())
                .or_default()
                .push(key);
        }
        let mut records = Vec::new();
        for _ in 0..r.number() {
            let key = r.number();
            let [flags, layer, wall, tag] = r.take();
            let (tag, material) = (tag & 15, tag >> 4);
            let flags = u128::from(flags)
                | (u128::from(layer & 63) << LAYER_SHIFT)
                | (u128::from(material) << MATERIAL_SHIFT)
                | if layer & 64 != 0 { HITREG_EXTRA } else { 0 }
                | if layer & 128 != 0 { PIT } else { 0 }
                | if wall & 128 != 0 { CARD_BUTTON } else { 0 };
            let wall = wall & 127;
            let instance = u16::from_le_bytes(r.take());
            let [bone, extents] = r.take().map(|i| (i != 0xFF).then_some(i));
            let rig = (instance != 0xFFFF).then_some((instance, bone, extents));
            let local = pose(r.floats(), r.floats());
            let offset = if tag >= 3 { r.number() as usize } else { 0 };
            let n = if tag == 5 { r.number() as usize } else { 0 };
            let size = if tag == 1 {
                [r.floats::<1>()[0], 0., 0.]
            } else {
                r.floats()
            };
            records.push((key, flags, wall, tag, rig, local, offset, n, size));
        }
        let mut meshes = HashMap::default();
        let mut result: HashMap<u32, Vec<ShapeRecord>> = HashMap::default();
        for (key, flags, wall, tag, rig, mut local, offset, n, [x, y, z]) in records {
            let mut blob = Reader(&r.0[offset..]);
            let shape = match tag {
                0 => SharedShape::cuboid(x.abs() / 2., y.abs() / 2., z.abs() / 2.),
                1 => SharedShape::ball(x),
                2 => {
                    let mut end = Vector::zeros();
                    end[x as usize] = y;
                    SharedShape::capsule((-end).into(), end.into(), z)
                }
                3 | 4 => meshes
                    .entry((tag, offset, [x, y, z].map(f32::to_bits)))
                    .or_insert_with(|| {
                        let vertices = blob.number();
                        let faces = blob.number();
                        let (corners, rest) = blob.0.split_at(vertices as usize * 12);
                        let asset = sl_physics::Asset {
                            vertices: corners,
                            triangles: &rest[..faces as usize * 12],
                            convex: tag == 4,
                        };
                        let points: Vec<_> = (0..vertices)
                            .map(|_| {
                                let [a, b, c] = blob.floats();
                                point![a * x, b * y, c * z]
                            })
                            .collect();
                        if tag == 4 {
                            if let Some(hull) = SharedShape::convex_hull(&points) {
                                sl_physics::share(&hull, asset, vector![x, y, z]);
                                return hull;
                            }
                        }
                        let indices = (0..faces)
                            .map(|_| {
                                let mut tri = std::array::from_fn(|_| blob.number());
                                if x * y * z < 0. {
                                    tri.swap(1, 2);
                                }
                                tri
                            })
                            .collect();
                        let mesh = SharedShape::trimesh(points, indices);
                        sl_physics::share(&mesh, asset, vector![x, y, z]);
                        mesh
                    })
                    .clone(),
                5 => {
                    let size = (n - 1) as f32;
                    let scale = vector![x * size, y, z * size];
                    local *= Pose::translation(scale.x / 2., 0., scale.z / 2.);
                    let heights = DMatrix::from_row_iterator(
                        n,
                        n,
                        (0..n * n).map(|_| f32::from(i16::from_le_bytes(blob.take())) / 32767.),
                    );
                    SharedShape::heightfield(heights, scale)
                }
                _ => unreachable!(),
            };
            result.entry(key).or_default().push(ShapeRecord {
                local,
                shape,
                flags,
                wall,
                rig,
            });
        }
        Library {
            prefabs: result,
            contact_offset,
            #[cfg(test)]
            names,
        }
    })
}

/// physics.json: the PhysicsMaterial assets and Physics.GetIgnoreLayerCollision.
struct Contacts {
    materials: Vec<sl_physics::Material>,
    collisions: [u32; 32],
}
/// The simulation surface of a collider on `layer` with a physics.json material.
pub(crate) fn surface(layer: usize, material: usize) -> sl_physics::Surface {
    static DATA: OnceLock<Contacts> = OnceLock::new();
    #[derive(serde::Deserialize)]
    struct Raw {
        materials: Vec<(f32, f32, f32, u8, u8)>,
        collisions: [u32; 32],
    }
    let data = DATA.get_or_init(|| {
        let raw: Raw = serde_json::from_str(include_str!("../../../../data/physics.json")).unwrap();
        let material = |(dynamic_friction, static_friction, bounciness, friction_combine, bounce_combine)| {
            sl_physics::Material { dynamic_friction, static_friction, bounciness, friction_combine, bounce_combine }
        };
        Contacts {
            materials: raw.materials.into_iter().map(material).collect(),
            collisions: raw.collisions,
        }
    });
    sl_physics::Surface {
        layer: 1 << layer,
        collides: data.collisions[layer],
        material: data.materials[material],
    }
}

#[derive(Default)]
pub(crate) struct Scene {
    windows: Vec<glass::Window>,
    ray_scratch: std::cell::RefCell<Scratch>,
    pub(crate) colliders: ColliderSet,
    pub(crate) queries: Queries,
    doors: HashMap<(u32, usize), Vec<ColliderHandle>>,
    /// The same the other way round.
    leaves: HashMap<ColliderHandle, (u32, usize)>,
    /// Static colliders of spawned prefabs by root netId.
    frames: HashMap<ColliderHandle, u32>,
    /// Colliders moved by each Animator, keyed by its placed prefab.
    rigged: HashMap<Slot, Vec<Rigged>>,
    /// Scp106MovementModule.GetSlowdownFromCollider of the door leaves and
    /// whether SCP-106 may pass them.
    slowdowns: HashMap<ColliderHandle, (f32, bool)>,
}
/// Animator instance and the translation bits its prefab was placed at.
pub(crate) type Slot = (Instance, [u32; 3]);
pub(crate) fn slot(instance: Instance, root: &Pose) -> Slot {
    (instance, root.translation.vector.map(f32::to_bits).into())
}
struct Rigged {
    handle: ColliderHandle,
    bone: Option<u8>,
    extents: Option<u8>,
    local: Pose,
}
impl Scene {
    #[cfg(test)]
    pub(crate) fn room(key: u32, origin: Vec3) -> Self {
        let mut scene = Self::default();
        scene.place(key, Pose::new(origin.into(), Vector::zeros()), 0, |_| {});
        scene.queries.update(&scene.colliders);
        scene
    }
    pub(super) fn movable(&mut self, key: u32, transform: Pose) -> Vec<ColliderHandle> {
        let mut handles = Vec::new();
        self.place(key, transform, 0, |h| handles.push(h));
        handles
    }
    fn place(
        &mut self,
        key: u32,
        transform: Pose,
        walls: u8,
        mut on_insert: impl FnMut(ColliderHandle),
    ) {
        for record in library().prefabs.get(&key).into_iter().flatten() {
            if (walls == 0 && record.wall != 0) || (walls != 0 && record.wall & walls == 0) {
                continue;
            }
            let handle = self.colliders.insert(
                ColliderBuilder::new(record.shape.clone())
                    .position(transform * record.local)
                    .contact_skin(library().contact_offset)
                    .user_data(record.flags),
            );
            if let Some((instance, bone, extents)) = record.rig {
                self.rigged.entry(slot(instance, &transform)).or_default().push(Rigged {
                    handle,
                    bone,
                    extents,
                    local: record.local,
                });
            }
            on_insert(handle);
        }
    }
    /// The colliders under an Animator placed at `slot`.
    pub(crate) fn rigged(&self, slot: &Slot) -> impl Iterator<Item = ColliderHandle> + '_ {
        self.rigged.get(slot).into_iter().flatten().map(|part| part.handle)
    }
    /// Moves the colliders under an Animator placed at `slot` to its pose.
    /// Queries see it after `settle`.
    pub(super) fn animate(&mut self, slot: &Slot, root: &Pose, posed: &Posed) {
        let Some(parts) = self.rigged.get(slot) else {
            return;
        };
        let mut handles = Vec::with_capacity(parts.len());
        for part in parts {
            let mut local = part.local;
            if let Some(extents) = part.extents {
                let (center, half) = posed.extents(extents);
                local.translation.vector = center;
                let shape = self.colliders[part.handle].shape().as_cuboid();
                if shape.is_none_or(|c| (c.half_extents - half).norm_squared() > 1e-10) {
                    self.queries.evict(part.handle);
                    self.colliders[part.handle].set_shape(SharedShape::cuboid(half.x, half.y, half.z));
                }
            }
            let pose = root * posed.carry(part.bone) * local;
            self.colliders[part.handle].set_position(pose);
            handles.push(part.handle);
        }
        self.queries.follow(&self.colliders, &handles);
    }
    pub(super) fn settle(&mut self) {
        self.queries.settle(&self.colliders);
    }
    /// Object.Instantiate of a prefab into the running scene.
    pub(super) fn instantiate(&mut self, key: u32, root: Pose) -> Vec<ColliderHandle> {
        let handles = self.movable(key, root);
        self.queries.update_incremental(&self.colliders, &handles);
        handles
    }
    /// Moves a scaled prefab and arms or disarms its PitKiller.
    pub(super) fn drive(&mut self, key: u32, handles: &[ColliderHandle], root: Pose, scale: f32, deadly: bool) {
        let factor = Vector::repeat(scale);
        for (&h, record) in handles.iter().zip(library().prefabs.get(&key).into_iter().flatten()) {
            let mut local = record.local;
            local.translation.vector *= scale;
            let collider = &mut self.colliders[h];
            collider.set_position(root * local);
            if record.flags & PIT != 0 {
                collider.user_data = if deadly { record.flags } else { record.flags & !PIT };
            }
            // The bounds tell whether the shape already has this scale.
            let wanted = record.shape.compute_local_aabb().half_extents() * scale;
            if (collider.shape().compute_local_aabb().half_extents() - wanted).norm() > 1e-4 {
                let shape = match (record.shape.as_cuboid(), record.shape.as_convex_polyhedron()) {
                    (Some(b), _) => Some(SharedShape::new(b.scaled(&factor))),
                    (_, Some(hull)) => hull.clone().scaled(&factor).map(SharedShape::new),
                    _ => None,
                };
                if let Some(shape) = shape {
                    collider.set_shape(shape);
                    self.queries.evict(h);
                }
            }
        }
        self.queries.update_incremental(&self.colliders, handles);
    }
    /// Colliders created at runtime, each with its Unity layer and trigger bit.
    pub(crate) fn insert_shapes(
        &mut self,
        parts: impl IntoIterator<Item = (Pose, SharedShape, usize)>,
        interactable: bool,
    ) -> Vec<ColliderHandle> {
        const PLAYER: usize = 8;
        let mut handles = Vec::new();
        for (at, shape, layer) in parts {
            let trigger = layer & TRIGGER as usize != 0;
            let mut flags = match layer & 31 {
                0 => DEFAULT_LAYER,
                13 | 18 => HITREG_EXTRA,
                14 => GLASS,
                23 => VISION_BLOCKER,
                24 => SCP_ONLY,
                27 => DOOR,
                _ => 0,
            } | (layer as u128) << LAYER_SHIFT;
            if !trigger && surface(layer & 31, 0).collides & (1 << PLAYER) != 0 {
                flags |= PLAYER_SOLID;
            }
            if interactable {
                flags |= INTERACTABLE;
            }
            let collider = ColliderBuilder::new(shape)
                .position(at)
                .contact_skin(library().contact_offset)
                .user_data(flags);
            handles.push(self.colliders.insert(collider));
        }
        self.queries.update_incremental(&self.colliders, &handles);
        handles
    }
    /// The BoxColliders of a room: Unity layer, pose and world size.
    pub(crate) fn room_boxes(&self, room: usize) -> Vec<(usize, Pose, Vec3)> {
        let boxes = self.colliders.iter().filter(|(_, c)| (c.user_data >> ROOM_SHIFT) as usize == room + 1);
        boxes
            .filter_map(|(_, c)| {
                let half = c.shape().as_cuboid()?.half_extents;
                Some(((c.user_data >> LAYER_SHIFT & 31) as usize, *c.position(), (half * 2.).into()))
            })
            .collect()
    }
    /// Object.Destroy of an instantiated prefab.
    pub(crate) fn remove(&mut self, handles: &[ColliderHandle]) {
        let (mut islands, mut bodies) = (IslandManager::new(), RigidBodySet::new());
        for &h in handles {
            self.queries.evict(h);
            self.queries.tree.remove(h);
            self.queries.pits.retain(|pit| pit.0 != h);
            self.queries.group_pits();
            self.colliders.remove(h, &mut islands, &mut bodies, false);
        }
    }
    #[cfg(test)]
    pub(super) fn center(&self, handle: ColliderHandle) -> Vec3 {
        self.colliders[handle].compute_aabb().center().into()
    }
    /// RaycastDistanceVerification: the way from the camera to an interactable's
    /// verification point is free, or first blocked by one of its own colliders.
    /// `own` receives that collider and its bounds.
    pub(crate) fn interactable_visible(&self, camera: Vec3, point: Vec3, own: impl Fn(ColliderHandle, &Aabb) -> bool) -> bool {
        /// AnticheatMask: Default, InteractableNoPlayerCollision, Glass, Door.
        const LAYERS: u32 = 1 | 1 << 9 | 1 << 14 | 1 << 27;
        const RADIUS: f32 = 0.025;
        const DISTANCE: f32 = 5.;
        let (a, b) = (Point::from(camera), Point::from(point));
        let motion = b - a;
        let Some(dir) = motion.try_normalize(1e-6) else {
            return true;
        };
        let mut clear = true;
        let mut first: Option<(f32, ColliderHandle)> = None;
        let end = a + dir * DISTANCE;
        let bounds = Aabb::new(a.inf(&end), a.sup(&end)).loosened(RADIUS);
        let ball = Ball::new(RADIUS);
        self.queries.visit(&bounds, &mut self.ray_scratch.borrow_mut().tree, |h| {
            let c = &self.colliders[*h];
            if c.user_data & OPEN != 0 || LAYERS >> (c.user_data >> LAYER_SHIFT & 31) & 1 == 0 {
                return true;
            }
            let ray = Ray::new(a, motion);
            clear &= c.shape().cast_ray(c.position(), &ray, 1., false).is_none_or(|t| t <= 0.);
            let options = ShapeCastOptions::with_max_time_of_impact(DISTANCE);
            let hit = cast_shapes(
                &Pose::translation(a.x, a.y, a.z),
                &dir,
                &ball,
                c.position(),
                &Vector::zeros(),
                c.shape(),
                options,
            );
            if let Ok(Some(hit)) = hit {
                // Unity ignores what the sphere already overlaps.
                if hit.time_of_impact > 0. && first.is_none_or(|(t, _)| hit.time_of_impact < t) {
                    first = Some((hit.time_of_impact, *h));
                }
            }
            true
        });
        clear || first.is_some_and(|(_, h)| self.colliders[h].user_data & INTERACTABLE != 0 && own(h, &self.colliders[h].compute_aabb()))
    }
    /// The PitKiller triggers around a character capsule.
    pub(crate) fn pits(&self, center: Vec3, half: f32, radius: f32) -> Vec<ColliderHandle> {
        let capsule = Capsule::new_y((half - radius).max(0.), radius);
        let at = Pose::translation(center[0], center[1], center[2]);
        let bounds = capsule.compute_aabb(&at);
        let all = SimdAabb::splat(bounds);
        let groups = self.queries.pit_groups.iter().zip(self.queries.pits.chunks(SIMD_WIDTH));
        let near = groups.filter(|(group, _)| group.intersects(&all).any()).flat_map(|(_, pits)| pits);
        let touched = near.filter(|(h, area)| {
            if !area.intersects(&bounds) {
                return false;
            }
            let c = &self.colliders[*h];
            c.user_data & PIT != 0
                && rapier3d::parry::query::intersection_test(&at, &capsule, c.position(), c.shape()).unwrap_or(false)
        });
        touched.map(|&(h, _)| h).collect()
    }
    #[cfg(test)]
    pub(crate) fn pit_centers(&self) -> Vec<(ColliderHandle, Vec3)> {
        let pits = self.colliders.iter().filter(|(_, c)| c.user_data & PIT != 0);
        pits.map(|(h, c)| (h, c.compute_aabb().center().into())).collect()
    }
    /// The door view a leaf belongs to.
    pub(crate) fn leaf_view(&self, handle: ColliderHandle) -> Option<(u32, usize)> {
        self.leaves.get(&handle).copied()
    }
    pub(super) fn relocate(&mut self, key: u32, handles: &[ColliderHandle], transform: Pose) {
        for (&h, record) in handles
            .iter()
            .zip(library().prefabs.get(&key).into_iter().flatten())
        {
            self.colliders[h].set_position(transform * record.local);
        }
        self.queries.update_incremental(&self.colliders, handles);
    }
    pub(super) fn bind_doors(&mut self, net: u32, spawn: &Spawn) {
        self.frames.extend(spawn.frames.iter().map(|&h| (h, net)));
        for (index, handles) in &spawn.doors {
            self.leaves.extend(handles.iter().map(|&h| (h, (net, *index))));
            self.doors.insert((net, *index), handles.clone());
        }
    }
    /// DoorVariant.SetColliders on every BoxCollider of a door, and the
    /// destroyed leaves of a BreakableDoor.
    pub(super) fn set_leaves(&mut self, net: u32, index: usize, trigger: bool, removed: bool) {
        for &h in self.doors.get(&(net, index)).into_iter().flatten() {
            let c = &mut self.colliders[h];
            let mut data = c.user_data & !(OPEN | GHOST);
            if c.user_data & GHOST != 0 {
                data |= PLAYER_SOLID;
            }
            if trigger && data & PLAYER_SOLID != 0 {
                data = data & !PLAYER_SOLID | GHOST;
            }
            data |= u128::from(removed) * OPEN;
            if data != c.user_data {
                c.user_data = data;
                self.queries.evict(h);
            }
        }
    }
    pub(super) fn set_slowdown(&mut self, net: u32, index: usize, slowdown: (f32, bool)) {
        for &h in self.doors.get(&(net, index)).into_iter().flatten() {
            self.slowdowns.insert(h, slowdown);
        }
    }
    /// Other passable boxes slow SCP-106 down completely.
    fn slowdown(&self, h: ColliderHandle) -> f32 {
        self.slowdowns.get(&h).map_or(1., |s| s.0)
    }
    /// Scp106HuntersAtlasAbility.TryClearPath against PassableDetectionMask:
    /// the glass and door layers.
    pub(crate) fn passable_path(&self, start: Vec3, motion: Vector<f32>) -> bool {
        const GLASS_LAYER: u128 = 14;
        const DOOR_LAYER: u128 = 27;
        let from = Point::from(start);
        let to = from + motion;
        let Some(dir) = motion.try_normalize(1e-6) else {
            return true;
        };
        let (ray, length) = (Ray::new(from, dir), motion.norm());
        let mut clear = true;
        self.queries.visit(&Aabb::new(from.inf(&to), from.sup(&to)), &mut self.ray_scratch.borrow_mut().tree, |h| {
            let c = &self.colliders[*h];
            let layer = c.user_data >> LAYER_SHIFT & 31;
            let passable = c.user_data & PASSABLE != 0 && self.slowdowns.get(h).is_none_or(|s| s.1);
            if matches!(layer, GLASS_LAYER | DOOR_LAYER) && c.user_data & OPEN == 0 && !passable {
                // A ray never hits the collider it starts in.
                clear &= c.shape().contains_point(c.position(), &from)
                    || c.shape().cast_ray(c.position(), &ray, length, false).is_none();
            }
            clear
        });
        clear
    }
    /// Whether a sphere touches a collider on the object placed at `origin`.
    pub(crate) fn touches_object(&self, center: Vec3, radius: f32, origin: Vec3) -> bool {
        let ball = Ball::new(radius);
        let at = Pose::translation(center[0], center[1], center[2]);
        let origin = Vector::from(origin);
        let mut found = false;
        self.queries.visit(&ball.compute_aabb(&at), &mut self.ray_scratch.borrow_mut().tree, |h| {
            let c = &self.colliders[*h];
            found = (c.translation() - origin).norm() < 1e-3
                && rapier3d::parry::query::intersection_test(&at, &ball, c.position(), c.shape()).unwrap_or(false);
            !found
        });
        found
    }
    /// The solid leaves of a door view and their positions.
    #[cfg(test)]
    pub(crate) fn leaves(&self, net: u32, index: usize) -> Vec<(ColliderHandle, bool, Vector<f32>)> {
        let handles = self.doors.get(&(net, index)).into_iter().flatten();
        handles
            .filter(|&&h| self.colliders[h].user_data & (PLAYER_SOLID | GHOST) != 0)
            .map(|&h| {
                let c = &self.colliders[h];
                (h, c.user_data & (PLAYER_SOLID | OPEN) == PLAYER_SOLID, *c.translation())
            })
            .collect()
    }
    // Stream nearby candidates into a persistent PxScene. The broad phase
    // only supplies candidates. All narrow-phase tests run against native
    // shapes. If cooking fails, use the complete original query for this move.
    fn native<T>(&self, bounds: Aabb, run: impl FnOnce(&mut sl_physics::Scene) -> T) -> Option<T> {
        let mut native = self.queries.native.borrow_mut();
        let px = native.get_or_insert_with(Default::default);
        self.stream_native(px, &bounds).then(|| run(px))
    }
    /// `native` for the queries around one player, which mostly stay in the same region.
    fn native_near<T>(
        &self,
        streamed: &mut Streamed,
        bounds: Aabb,
        run: impl FnOnce(&mut sl_physics::Scene) -> T,
    ) -> Option<T> {
        let mut native = self.queries.native.borrow_mut();
        let px = native.get_or_insert_with(Default::default);
        let epoch = self.queries.epoch;
        if !streamed.0.is_some_and(|(region, at)| at == epoch && region.contains(&bounds)) {
            let region = bounds.loosened(STREAM_MARGIN);
            streamed.0 = self.stream_native(px, &region).then_some((region, epoch));
            // A shape that cannot be cooked only matters near the query.
            if streamed.0.is_none() && !self.stream_native(px, &bounds) {
                return None;
            }
        }
        Some(run(px))
    }
    fn stream_native(&self, px: &mut sl_physics::Scene, bounds: &Aabb) -> bool {
        let mut complete = true;
        self.queries
            .visit(bounds, &mut self.ray_scratch.borrow_mut().tree, |h| {
                let c = &self.colliders[*h];
                if c.user_data & OPEN != 0 {
                    return true;
                }
                let mask = native_mask(c.user_data);
                if mask != 0 && !px.insert(*h, c, mask) {
                    tracing::debug!(target:"fpc", ?h, "PhysX shape unavailable, using fallback");
                    complete = false;
                }
                complete
            });
        complete
    }

    /// Whether nothing that a body in the simulation rests on is gone.
    pub(crate) fn undisturbed(&self) -> bool {
        self.queries.simulation.borrow().as_ref().is_some_and(|s| !s.disturbed())
    }
    /// The rigidbody simulation, created empty after a scene rebuild.
    pub(crate) fn simulation(&self) -> std::cell::RefMut<'_, sl_physics::Simulation> {
        std::cell::RefMut::map(self.queries.simulation.borrow_mut(), |s| s.get_or_insert_with(Default::default))
    }
    /// Adds the colliders in `bounds` that collide with any layer in `layers`.
    pub(crate) fn stream(&self, simulation: &mut sl_physics::Simulation, bounds: &Aabb, layers: u32) {
        self.queries.visit(bounds, &mut self.ray_scratch.borrow_mut().tree, |h| {
            let c = &self.colliders[*h];
            let layer = c.user_data >> LAYER_SHIFT & 63;
            if c.user_data & (OPEN | GHOST) != 0 || layer & TRIGGER != 0 {
                return true;
            }
            let surface = surface(layer as usize, (c.user_data >> MATERIAL_SHIFT & 15) as usize);
            if surface.collides & layers != 0 && !simulation.insert(*h, c, &surface) {
                tracing::debug!(target: "pickups", ?h, "PhysX simulation shape unavailable");
            }
            true
        });
    }

    /// CharacterController.Move of the player `scratch` belongs to.
    pub(crate) fn move_capsule(
        &self,
        scratch: &mut Scratch,
        m: &sl_physics::CapsuleMove,
        filters: CollisionModifiers,
    ) -> Option<(Vector<f32>, u8)> {
        let from = Point::from(m.center);
        let to = from + m.motion;
        let bounds = Aabb::new(from.inf(&to), from.sup(&to))
            .loosened(m.height * 0.5 + m.skin + m.step + m.motion.norm());
        let i = u32::from(filters.scp) | (u32::from(filters.phase) << 1);
        let size = [m.height, m.radius, m.skin, m.step, m.slope];
        let falling = m.motion.x == 0. && m.motion.z == 0. && m.motion.y < 0.;
        let (epoch, moved) = (self.queries.epoch, &self.queries.moved);
        if let Some(rest) = scratch.rest.as_mut().filter(|r| {
            falling
                && (r.size, r.filters, r.epoch) == (size, i, epoch)
                && (r.center - m.center).norm_squared() <= REST_DRIFT * REST_DRIFT
                && moved.still(r.revision, &bounds)
        }) {
            rest.revision = moved.revision;
            return Some((rest.center, DOWN));
        }
        let owner = scratch.owner;
        let (center, flags) = self
            .native_near(&mut scratch.streamed, bounds, |px| px.move_capsule(owner, m, 1 << (16 + i)))
            .flatten()?;
        let rests = falling && flags == DOWN && (center - m.center).norm_squared() <= REST_DRIFT * REST_DRIFT;
        scratch.rest = rests.then_some(Rest { center, size, filters: i, epoch, revision: moved.revision });
        Some((center, flags))
    }

    pub(crate) fn obstructed(&self, from: Vec3, to: Vec3, mask: u128) -> bool {
        let dir = Vector::from(to) - Vector::from(from);
        if dir.norm_squared() < 1e-12 {
            return false;
        }
        let a = Point::from(from);
        let b = Point::from(to);
        self.native(Aabb::new(a.inf(&b), a.sup(&b)), |px| {
            px.raycast(from.into(), dir, mask as u32)
        })
        .unwrap_or_else(|| self.ray_hit(Ray::new(a, dir), 1., mask))
    }
    /// Physics.Raycast with a RaycastHit.
    pub(crate) fn raycast_hit(&self, from: Vec3, motion: Vector<f32>, mask: u128) -> Option<sl_physics::Touch> {
        let a = Point::from(from);
        let b = a + motion;
        let bounds = Aabb::new(a.inf(&b), a.sup(&b));
        let native = self.native(bounds, |px| px.raycast_hit(from.into(), motion, mask as u32));
        native.unwrap_or_else(|| {
            let ray = Ray::new(a, motion.try_normalize(1e-6)?);
            let mut nearest = motion.norm();
            let mut hit = None;
            self.queries.visit(&bounds, &mut self.ray_scratch.borrow_mut().tree, |h| {
                let c = &self.colliders[*h];
                if c.user_data & mask != 0 && c.user_data & OPEN == 0 {
                    if let Some(t) = c.shape().cast_ray(c.position(), &ray, nearest, false).filter(|t| *t > 0.) {
                        nearest = t;
                        hit = Some(*h);
                    }
                }
                true
            });
            let point = ray.point_at(nearest).coords;
            hit.map(|collider| sl_physics::Touch { collider, distance: nearest, point })
        })
    }
    /// Physics.SphereCast against native query words (`mask` matches the
    /// word0 bits built in `native`). `None` when nothing was hit or the
    /// shapes could not be cooked. A radius near zero behaves as a raycast.
    pub(crate) fn sphere_cast(
        &self,
        start: Vec3,
        radius: f32,
        motion: Vector<f32>,
        mask: u32,
    ) -> Option<sl_physics::Contact> {
        let a = Point::from(start);
        let b = a + motion;
        let bounds = Aabb::new(a.inf(&b), a.sup(&b)).loosened(radius + 0.01);
        self.native(bounds, |px| {
            px.sphere_cast(start.into(), radius.max(1e-4), motion, mask)
        })
        .flatten()
    }
    /// Physics.SphereCastNonAlloc against native query words.
    pub(crate) fn sphere_cast_all(
        &self,
        start: Vec3,
        radius: f32,
        motion: Vector<f32>,
        mask: u32,
    ) -> Vec<sl_physics::Touch> {
        let a = Point::from(start);
        let b = a + motion;
        let bounds = Aabb::new(a.inf(&b), a.sup(&b)).loosened(radius + 0.01);
        self.native(bounds, |px| {
            px.sphere_cast_all(start.into(), radius.max(1e-4), motion, mask)
        })
        .unwrap_or_default()
    }
    /// The DoorVariant view above a collider: a moving leaf by component, or
    /// the root component for the static parts of a door prefab.
    pub(crate) fn door_view(&self, collider: ColliderHandle) -> Option<(u32, usize)> {
        self.leaf_view(collider).or_else(|| self.frames.get(&collider).map(|&net| (net, 0)))
    }
    /// Whether the collider has any of the given flags.
    pub(crate) fn flagged(&self, collider: ColliderHandle, flags: u128) -> bool {
        self.colliders[collider].user_data & flags != 0
    }
    /// The Unity layer of a collider.
    pub(crate) fn layer(&self, collider: ColliderHandle) -> usize {
        (self.colliders[collider].user_data >> LAYER_SHIFT & 31) as usize
    }
    /// The door views of the colliders with any of `flags` touching a shape.
    pub(crate) fn doors_touching(&self, at: &Pose, shape: &dyn Shape, flags: u128) -> Vec<(u32, usize)> {
        let mut found = Vec::new();
        let tree = &mut self.ray_scratch.borrow_mut().tree;
        self.queries.visit(&shape.compute_aabb(at), tree, |h| {
            let c = &self.colliders[*h];
            if c.user_data & flags != 0
                && c.user_data & OPEN == 0
                && rapier3d::parry::query::intersection_test(at, shape, c.position(), c.shape()).unwrap_or(false)
            {
                if let Some(view) = self.door_view(*h).filter(|v| !found.contains(v)) {
                    found.push(view);
                }
            }
            true
        });
        found
    }
    /// Physics.CheckSphere with an arbitrary native query mask.
    pub(crate) fn overlap(&self, center: Vec3, radius: f32, mask: u32) -> bool {
        let bounds = Ball::new(radius).compute_aabb(&Pose::translation(center[0], center[1], center[2]));
        self.native(bounds, |px| px.overlap(center.into(), radius, mask))
            .unwrap_or(false)
    }
    /// Physics.CheckCapsule against FpcStateProcessor.Mask.
    pub(crate) fn check_capsule(&self, from: Vec3, to: Vec3, radius: f32) -> bool {
        let motion = Vector::from(to) - Vector::from(from);
        self.check_sphere(from, radius)
            || motion.norm_squared() > 0. && self.sphere_cast(from, radius, motion, MOVEMENT as u32).is_some()
    }
    /// Physics.CheckSphere against FpcStateProcessor.Mask (closed door leaves included).
    pub(crate) fn check_sphere(&self, center: Vec3, radius: f32) -> bool {
        let ball = Ball::new(radius);
        let at = Pose::translation(center[0], center[1], center[2]);
        let bounds = ball.compute_aabb(&at);
        if let Some(hit) = self.native(bounds, |px| {
            px.overlap(center.into(), radius, PLAYER_SOLID as u32)
        }) {
            return hit;
        }
        let mut found = false;
        let Scratch { tree, .. } = &mut *self.ray_scratch.borrow_mut();
        self.queries.visit(&bounds, tree, |h| {
            let c = &self.colliders[*h];
            if c.user_data & (PLAYER_SOLID | OPEN) != PLAYER_SOLID {
                return true;
            }
            found = rapier3d::parry::query::intersection_test(&at, &ball, c.position(), c.shape())
                .unwrap_or(false);
            !found
        });
        found
    }
    /// RoomUtils.TryGetRoom checks the ceiling first, then the floor.
    pub(super) fn raycast_room(&self, position: Vec3) -> Option<usize> {
        let origin = Point::from(position);
        let mut scratch = self.ray_scratch.borrow_mut();
        for direction in [Vector::y(), -Vector::y()] {
            let ray = Ray::new(origin, direction);
            let end = ray.point_at(15.);
            let bounds = Aabb::new(origin.inf(&end), origin.sup(&end));
            let mut distance = 15.;
            let mut room = None;
            self.queries.visit(&bounds, &mut scratch.tree, |handle| {
                let collider = &self.colliders[*handle];
                let key = (collider.user_data >> ROOM_SHIFT) as usize;
                if key != 0 && collider.user_data & (DEFAULT_LAYER | PLAYER_SOLID) != 0 {
                    if let Some(d) =
                        collider
                            .shape()
                            .cast_ray(collider.position(), &ray, distance, false)
                    {
                        distance = d;
                        room = Some(key - 1);
                    }
                }
                true
            });
            if room.is_some() {
                return room;
            }
        }
        None
    }
    fn hit(&self, ray: Ray) -> bool {
        self.ray_hit(ray, 0.4, DEFAULT_LAYER)
    }
    fn ray_hit(&self, ray: Ray, length: f32, mask: u128) -> bool {
        let mut found = false;
        let end = ray.point_at(length);
        let bounds = Aabb::new(ray.origin.inf(&end), ray.origin.sup(&end));
        let Scratch {
            tree, mesh: stack, ..
        } = &mut *self.ray_scratch.borrow_mut();
        self.queries.visit(&bounds, tree, |h| {
            let c = &self.colliders[*h];
            if c.user_data & mask == 0 || (mask != DEFAULT_LAYER && c.user_data & OPEN != 0) {
                return true;
            }
            let local = ray.inverse_transform_by(c.position());
            if let Some(mesh) = c.shape().as_trimesh() {
                // Reject backfaces before choosing a hit, including on folded meshes.
                let end = local.point_at(length);
                let aabb = Aabb::new(local.origin.inf(&end), local.origin.sup(&end));
                let mut face = |i: &u32| {
                    let tri = mesh.triangle(*i);
                    found = tri.scaled_normal().dot(&local.dir) < 0.
                        && tri
                            .cast_local_ray(&local, length, true)
                            .is_some_and(|t| t > 0.);
                    !found
                };
                mesh.qbvh().traverse_depth_first_with_stack(
                    &mut BoundingVolumeIntersectionsVisitor::new(&aabb, &mut face),
                    stack,
                );
            } else {
                found = c
                    .shape()
                    .cast_local_ray(&local, length, true)
                    .is_some_and(|t| t > 0.);
            }
            !found
        });
        found
    }
    fn walls(&self, chambers: &Scene, spawn: &Spawn, origins: [Vec3; 2]) -> u8 {
        let t = pose(spawn.position, spawn.rotation);
        let forward = t * Vector::z();
        let [a, b] = origins.map(|o| {
            t * Point::from(Vector::from(o).component_mul(&Vector::from(spawn.template.scale)))
        });
        let hit = |ray| self.hit(ray) || chambers.hit(ray);
        u8::from(!hit(Ray::new(a, forward))) | (u8::from(!hit(Ray::new(b, -forward))) << 1)
    }
}
impl Layout {
    pub(crate) fn build_scene(&mut self) -> Vec<super::elevators::StagedChamber> {
        let mut scene = Scene::default();
        let mut handles = Vec::new();
        for (index, room) in self.rooms.iter().enumerate() {
            scene.place(room.key, room.pose(), 0, |h| handles.push(h));
            for h in handles.drain(..) {
                scene.colliders[h].user_data |= (index as u128 + 1) << ROOM_SHIFT;
            }
        }
        if let Some(room) = self.rooms.iter().find(|r| r.key == super::surface::ROOM) {
            self.surface.place(room.pose(), |key, at| scene.movable(key, at));
        }
        let mut leaves = HashMap::default();
        for spawn in &mut self.stream {
            let root = if spawn.asset >= 100000 {
                pose(spawn.position, spawn.rotation)
            } else {
                spawn.room_pose
            };
            for (index, part) in spawn.template.parts.iter().enumerate() {
                if let Some(key) = part.leaves {
                    let instance = (key, root.translation.vector.map(f32::to_bits));
                    let handles = leaves
                        .entry(instance)
                        .or_insert_with(|| scene.movable(key, root));
                    spawn.doors.push((index, handles.clone()));
                }
            }
            if spawn.asset >= 100000 {
                scene.place(spawn.asset, root, 0, |h| spawn.frames.push(h));
            }
        }
        // Door extensions start before the chambers ElevatorManager spawns last.
        self.roll_door_states();
        let mut roots = Scene::default();
        let mut chambers = self.stage_chambers(&mut roots);
        roots.queries.update(&roots.colliders);
        // Start runs after the connector batch has been instantiated. UpdateMask
        // activates optional children after each pair of casts.
        scene.queries.update(&scene.colliders);
        let mut added = Vec::new();
        for spawn in &mut self.stream {
            if let Some(origins) = spawn.template.parts.iter().find_map(|p| p.rays) {
                spawn.walls = scene.walls(&roots, spawn, origins);
                if spawn.walls != 0 {
                    added.clear();
                    scene.place(
                        spawn.asset,
                        pose(spawn.position, spawn.rotation),
                        spawn.walls,
                        |h| added.push(h),
                    );
                    scene.queries.update_incremental(&scene.colliders, &added);
                }
            }
        }
        Self::land_chambers(&mut scene, &mut chambers);
        scene.queries.update(&scene.colliders);
        self.scene = scene;
        chambers
    }
}

#[test]
fn seed_one_wall_masks() {
    use super::Registration;
    use sl_mirror::NetworkWriter;
    let mut layout = Layout::generate(1);
    assert!(!layout.build_scene().is_empty());
    let door = layout
        .stream
        .iter()
        .find(|s| {
            s.template.parts.iter().all(|p| p.stop.is_none())
                && s.doors.iter().any(|(_, h)| !h.is_empty())
        })
        .unwrap();
    let (index, handles) = door.doors.iter().find(|(_, h)| !h.is_empty()).unwrap();
    // Button panels and other triggers of the door never become solid.
    let leaf = |h: &&ColliderHandle| layout.scene.colliders[**h].user_data & PLAYER_SOLID != 0;
    let leaf = *handles.iter().find(leaf).unwrap();
    layout.scene.bind_doors(42, door);
    for closing in [false, true, false] {
        layout.scene.set_leaves(42, *index, closing, false);
        let data = layout.scene.colliders[leaf].user_data;
        assert_eq!((data & GHOST != 0, data & PLAYER_SOLID != 0), (closing, !closing));
        assert_eq!(data & OPEN, 0);
    }
    let mut reg = Registration::new(&layout.stream);
    let mut masks = Vec::new();
    for spawn in &layout.stream {
        for part in &spawn.template.parts {
            if part.rays.is_some() {
                let mut w = NetworkWriter::new();
                reg.component(part, spawn)
                    .behaviour
                    .serialize(&mut w, true, 0)
                    .unwrap();
                masks.extend_from_slice(w.as_slice());
            }
        }
    }
    // ElevatorManager instantiates at generation finish. At connector Start
    // only the forward cast of the first pair hits a prefab chamber. A miss
    // sets bit 0 (forward) or 1 (back), so this gives 2. Moving the chambers
    // to their landings in Update before these casts would give 3 instead.
    let mut roots = Scene::default();
    layout.stage_chambers(&mut roots);
    roots.queries.update(&roots.colliders);
    let empty = Scene::default();
    for (i, (spawn, origins)) in layout
        .stream
        .iter()
        .filter_map(|s| Some((s, s.template.parts.iter().find_map(|p| p.rays)?)))
        .enumerate()
    {
        assert_eq!(
            empty.walls(&roots, spawn, origins),
            if i == 0 { 2 } else { 3 }
        );
    }
    assert_eq!(
        masks,
        [
            // The restored ProBuilder walls block the reverse casts at indices 13 and 14.
            2, 3, 3, 3, 3, 3, 1, 1, 1, 0, 1, 1, 0, 1, 1, 1, 1, 3, 1, 1, 3, 3, 3, 3, 3, 3, 3, 3, 3,
            3, 3, 3, 3, 3, 2, 1, 1, 3, 3
        ]
    );
}

#[test]
fn physx_takes_the_colliders_of_the_map() {
    let refused = library().prefabs.iter().flat_map(|(key, records)| {
        let refused = records.iter().filter(|r| !sl_physics::prepare(&r.shape));
        refused.map(move |r| (key, r.flags, r.shape.compute_local_aabb().extents()))
    });
    let refused: Vec<_> = refused.collect();
    assert!(refused.is_empty(), "{refused:?}");
}

#[test]
fn backface_does_not_occlude_front_face_in_same_mesh() {
    for both in [false, true] {
        let mut scene = Scene::default();
        let vertices = [0.1, 0.2]
            .into_iter()
            .flat_map(|z| [point![-1., -1., z], point![1., -1., z], point![0., 1., z]])
            .collect();
        let mut indices = vec![[0, 1, 2]];
        if both {
            indices.push([3, 5, 4]);
        }
        scene
            .colliders
            .insert(ColliderBuilder::trimesh(vertices, indices).user_data(DEFAULT_LAYER));
        scene.queries.update(&scene.colliders);
        assert_eq!(scene.hit(Ray::new(Point::origin(), Vector::z())), both);
    }
}

#[test]
fn collision_modifiers_are_scoped_to_one_move() {
    let mut scene = Scene::default();
    let h = scene.colliders.insert(
        ColliderBuilder::cuboid(0.1, 2., 2.)
            .translation(Vector::x())
            .user_data(PLAYER_SOLID | GLASS | PASSABLE),
    );
    scene.queries.update(&scene.colliders);
    let mut scratch = Scratch::default();
    let start = Vector::zeros();
    let direction = Vector::x() * 2.;
    let detection = Capsule::new_y(1., 0.35);
    let body = Capsule::new_y(0.65, 0.3);
    for (flags, scp, phase, blocked, slowdown) in [
        (GLASS | PASSABLE, false, false, true, 0.),
        (GLASS | PASSABLE, true, false, true, 0.),
        (GLASS | PASSABLE, true, true, false, 1.),
        (DOOR | PASSABLE, false, true, false, 1.),
        (DOOR, true, true, true, 0.),
        (SCP_ONLY, true, false, false, 0.),
        (SCP_ONLY, false, true, true, 0.),
    ] {
        scene.colliders[h].user_data = PLAYER_SOLID | flags;
        let filters = CollisionModifiers { scp, phase };
        assert_eq!(
            scratch.process_colliders(&scene, start, detection, direction, filters),
            slowdown
        );
        assert_eq!(
            scratch.sweep(&scene, &body, start, direction, 0.).is_some(),
            blocked
        );
        // Another motor sees the solid even before OnPositionUpdated.
        assert!(Scratch::default()
            .sweep(&scene, &body, start, direction, 0.)
            .is_some());
        scratch.restore_colliders();
        assert!(scratch.sweep(&scene, &body, start, direction, 0.).is_some());
    }
    scene.colliders[h].user_data = PLAYER_SOLID | PASSABLE | DOOR;
    let phase = CollisionModifiers {
        scp: false,
        phase: true,
    };
    assert_eq!(
        scratch.process_colliders(&scene, Vector::x(), detection, Vector::zeros(), phase),
        1.
    );
    scratch.restore_colliders();
    // GetSlowdownFromCollider reports the shut door once.
    assert_eq!(scratch.shut.take(), Some(h));
    // An impassable or fully open door keeps its collider.
    scene.slowdowns.insert(h, (0., true));
    assert_eq!(
        scratch.process_colliders(&scene, Vector::x(), detection, Vector::zeros(), phase),
        0.
    );
    assert_eq!(scratch.count, 0);
}

#[test]
fn embedded_prefabs_preserve_unity_layers_triggers_and_meshes() {
    let lib = library();
    assert_eq!(lib.contact_offset, 0.01);
    assert!(lib.names["HCZ_ServerRoom"].contains(&401866));
    assert!(lib.names["ElevatorChamberNuke"]
        .iter()
        .any(|id| lib.prefabs.contains_key(id)));
    assert!(lib.prefabs[&401866]
        .iter()
        .any(|r| r.shape.as_trimesh().is_some()));
    let mut triggers = 0;
    let mut interactable = 0;
    for r in lib.prefabs.values().flatten() {
        if r.flags >> LAYER_SHIFT & 32 != 0 {
            triggers += 1;
            assert_eq!(r.flags & PLAYER_SOLID, 0);
        }
        if r.flags & INTERACTABLE != 0 {
            interactable += 1;
        }
        if r.flags & HITREG_EXTRA != 0 {
            assert!(matches!(r.flags >> LAYER_SHIFT & 31, 13 | 18));
        }
    }
    assert!(triggers > 0 && interactable > 0);
}

#[test]
fn native_controller_walks_hcz_server_room_stair_slope() {
    let scene = Scene::room(401866, [0.; 3]);
    // Lower stair flight, 37.7 degrees, rising toward local -X.
    let (sin, cos) = 37.7_f32.to_radians().sin_cos();
    let mut center = vector![-1.437 + sin * 0.5675, -3.435 + cos * 0.5675 + 0.54, -5.602];
    let start = center;
    let mut scratch = Scratch::default();
    for _ in 0..20 {
        let step = sl_physics::CapsuleMove {
            center,
            motion: vector![-cos * 3.9 / 60., -10. / 60., 0.],
            radius: 0.36,
            height: 1.8,
            step: 0.22,
            skin: 0.06,
            slope: 45.,
            min_move: 0.001,
            dt: 1. / 60.,
        };
        let (next, flags) = scene
            .move_capsule(&mut scratch, &step, CollisionModifiers::default())
            .unwrap();
        assert_ne!(flags & 4, 0, "{center:?} -> {next:?}");
        center = next;
    }
    assert!(
        center.x < start.x - 0.95 && center.y > start.y + 0.7,
        "{center:?}"
    );
}

#[test]
fn native_queries_observe_door_changes_and_chamber_relocation() {
    let mut scene = Scene::default();
    let h = scene
        .colliders
        .insert(ColliderBuilder::cuboid(0.1, 1., 1.).user_data(DOOR | PLAYER_SOLID));
    scene.doors.insert((1, 0), vec![h]);
    scene.queries.update(&scene.colliders);
    let blocked = |s: &Scene| s.obstructed([-1., 0., 0.], [1., 0., 0.], HITREG);
    assert!(blocked(&scene));
    assert!(scene.check_sphere([0.; 3], 0.1));
    scene.set_leaves(1, 0, false, true);
    assert!(!blocked(&scene));
    // Raycasts hit triggers, player collision does not.
    scene.set_leaves(1, 0, true, false);
    assert!(blocked(&scene));
    assert!(!scene.check_sphere([0.; 3], 0.1));
    scene.set_leaves(1, 0, false, false);
    assert!(scene.check_sphere([0.; 3], 0.1));
    scene.colliders[h].set_translation(Vector::x() * 5.);
    scene.queries.update_incremental(&scene.colliders, &[h]);
    assert!(!blocked(&scene));
    assert!(scene.check_sphere([5., 0., 0.], 0.1));
}

#[test]
fn a_kept_controller_moves_like_a_new_one() {
    use crate::roles::RoleTypeId as Role;
    const ROLES: [Role; 6] =
        [Role::ClassD, Role::Scientist, Role::FacilityGuard, Role::NtfSergeant, Role::Scp049, Role::Scp173];
    let mut map = Layout::generate(1);
    map.build_scene();
    let mut rng = crate::unity_random::UnityRandom::seed(7);
    let spawns: Vec<Vector<f32>> =
        (0..36).map(|i| map.spawn_with(ROLES[i % ROLES.len()], &mut rng).unwrap().0.into()).collect();
    let scene = &map.scene;
    let (mut kept_time, mut new_time) = (std::time::Duration::ZERO, std::time::Duration::ZERO);
    let (mut grounded, mut blocked, mut strayed) = (0, 0, 0);
    for (i, spawn) in spawns.into_iter().enumerate() {
        let mut center = spawn;
        let mut kept = Scratch::default();
        for tick in 0..600 {
            // A walk that turns, crouches, steps over things and changes its filters.
            let angle = i as f32 + (tick / 40) as f32 * 1.9;
            let phase = CollisionModifiers { scp: i % 6 >= 4, phase: tick % 200 >= 150 };
            let step = sl_physics::CapsuleMove {
                center,
                motion: vector![angle.sin() * 0.08, -10. / 60., angle.cos() * 0.08],
                radius: 0.36,
                height: 1.8 - 0.01 * (tick % 90) as f32,
                step: 0.22,
                skin: 0.06,
                slope: 45.,
                min_move: 0.001,
                dt: 1. / 60.,
            };
            let start = std::time::Instant::now();
            let (next, flags) = scene.move_capsule(&mut kept, &step, phase).unwrap();
            let middle = std::time::Instant::now();
            let (expected, expected_flags) = scene.move_capsule(&mut Scratch::default(), &step, phase).unwrap();
            new_time += middle.elapsed();
            kept_time += middle - start;
            // A kept controller tests the triangle it touched last first, which
            // may settle a tie between equally close ones differently.
            let gap = (next - expected).norm();
            assert!(gap < 0.02, "{i} {tick}: {next:?} {expected:?}");
            strayed += u32::from(gap > 1e-4 || flags != expected_flags);
            grounded += u32::from(flags & DOWN != 0);
            blocked += u32::from(flags & 1 != 0);
            center = next;
        }
    }
    // PxControllerCollisionFlag::eCOLLISION_SIDES is 1.
    assert!(grounded > 36 * 500 && blocked > 36 * 20, "{grounded} {blocked}");
    assert!(strayed <= 20, "{strayed}");
    eprintln!("kept {kept_time:?}, new {new_time:?}, {strayed} strayed");
}

#[test]
fn a_player_at_rest_notices_what_moves_nearby() {
    let mut scene = Scene::default();
    let mut slab = |x: f32, y: f32| {
        scene.colliders.insert(ColliderBuilder::cuboid(1., 0.5, 1.).translation(vector![x, y, 0.]).user_data(PLAYER_SOLID))
    };
    let (platform, far) = (slab(0., 2.), slab(50., 0.));
    slab(0., -5.);
    scene.queries.update(&scene.colliders);
    let mut player = Scratch::default();
    let mut center = vector![0., 3.5, 0.];
    let mut fall = |scene: &Scene, ticks: u32| {
        for _ in 0..ticks {
            let step = sl_physics::CapsuleMove {
                center,
                motion: vector![0., -10. / 60., 0.],
                radius: 0.36,
                height: 1.8,
                step: 0.22,
                skin: 0.06,
                slope: 45.,
                min_move: 0.001,
                dt: 1. / 60.,
            };
            center = scene.move_capsule(&mut player, &step, CollisionModifiers::default()).unwrap().0;
        }
        (center.y, player.rest.as_ref().map(|r| r.revision))
    };
    let shift = |scene: &mut Scene, h: ColliderHandle, by: Vector<f32>| {
        let to = scene.colliders[h].translation() + by;
        scene.colliders[h].set_translation(to);
        scene.queries.update_incremental(&scene.colliders, &[h]);
    };
    let (standing, rest) = fall(&scene, 20);
    assert!((standing - 3.46).abs() < 0.01 && rest.is_some(), "{standing}");
    // Something far away does not disturb the rest, except by leaving a place nobody knew.
    for _ in 0..3 {
        shift(&mut scene, far, vector![0.1, 0., 0.]);
        let (y, rest) = fall(&scene, 1);
        assert_eq!((y, rest), (standing, Some(scene.queries.moved.revision)));
    }
    // Neither does posing it where it already was.
    shift(&mut scene, far, vector![0., 0., 0.]);
    assert_eq!(fall(&scene, 1), (standing, rest.map(|r| r + 3)));
    shift(&mut scene, platform, vector![0., -0.5, 0.]);
    assert!((fall(&scene, 20).0 - standing + 0.5).abs() < 0.01);
    shift(&mut scene, platform, vector![0., 0.05, 0.]);
    shift(&mut scene, platform, vector![0., -0.55, 0.]);
    assert!((fall(&scene, 20).0 - standing + 1.).abs() < 0.01);
    // A destroyed leaf stops holding whoever stands on it.
    scene.colliders[platform].user_data |= OPEN;
    scene.queries.evict(platform);
    assert!(fall(&scene, 60).0 < standing - 6.);
}
