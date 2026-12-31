//! HitboxIdentity colliders of the role's CharacterModel, posed from the hub transform.
//!
//! The Animator of the model poses them (see bodies.rs). data/hitboxes.json
//! holds the resting poses of the models before their first frame, and of the
//! few whose Animator does not run.
use crate::HashMap;
use super::{Scp096State, World};
use crate::{damage::Hitbox, Holiday};
use rapier3d::{
    na::{Quaternion, UnitQuaternion},
    parry::query::{cast_shapes, intersection_test, ShapeCastOptions},
    prelude::*,
};
use std::{sync::{Arc, OnceLock},
};

/// HitboxIdentity: `_dmgMultiplier`, CenterOfMass and TargetColliders.
struct Identity {
    kind: Hitbox,
    center: Vector<f32>,
    colliders: Vec<(Isometry<f32>, SharedShape)>,
}

/// No hitbox of an unscaled player gets this far from its hub, in meters.
const MAX_REACH: f32 = 6.;

/// CharacterModel.Hitboxes and the radius around the hub that encloses them.
pub(super) struct Model {
    boxes: Vec<Identity>,
    reach: f32,
    head: Option<[f32; 3]>,
}

#[derive(serde::Deserialize)]
enum Shape {
    Box([f32; 3]),
    Capsule(usize, f32, f32),
}

type RawIdentity = (u8, [f32; 3], Vec<([f32; 3], [f32; 4], Shape)>);

#[derive(serde::Deserialize)]
struct Raw {
    roles: HashMap<i8, HashMap<u8, String>>,
    models: HashMap<String, Vec<RawIdentity>>,
    /// Scp096CharacterModel.Head.
    heads: HashMap<String, [f32; 3]>,
    /// CharacterModelTemplate.transform.localPosition.
    roots: HashMap<String, [f32; 3]>,
}

struct Data {
    roles: HashMap<i8, HashMap<u8, String>>,
    models: HashMap<String, Arc<Model>>,
    roots: HashMap<String, [f32; 3]>,
}

fn load(boxes: Vec<RawIdentity>) -> Model {
    let mut reach = 0_f32;
    let boxes = boxes
        .into_iter()
        .map(|(kind, center, colliders)| Identity {
            kind: match kind {
                0 => Hitbox::Body,
                1 => Hitbox::Limb,
                _ => Hitbox::Headshot,
            },
            center: center.into(),
            colliders: colliders
                .into_iter()
                .map(|(p, [x, y, z, w], shape)| {
                    let shape = match shape {
                        Shape::Box([x, y, z]) => SharedShape::cuboid(x, y, z),
                        Shape::Capsule(axis, half, radius) => {
                            let v = Vector::ith(axis, half);
                            SharedShape::capsule((-v).into(), v.into(), radius)
                        }
                    };
                    let rotation = UnitQuaternion::new_normalize(Quaternion::new(w, x, y, z));
                    let at = Isometry::from_parts(p.into(), rotation);
                    let sphere = shape.compute_bounding_sphere(&at);
                    reach = reach.max(sphere.center().coords.norm() + sphere.radius());
                    (at, shape)
                })
                .collect(),
        })
        .collect();
    Model { boxes, reach, head: None }
}

impl Model {
    /// The hitboxes of a rig whose nodes are at `frames`.
    pub(super) fn posed(rig: &super::animator::Rig, frames: &[Isometry<f32>]) -> Self {
        use super::animator::Shape as Collider;
        let boxes = rig.boxes.iter().map(|(kind, node, colliders)| {
            let at = frames[*node];
            let parts = colliders.iter().map(|(center, shape)| {
                let shape = match *shape {
                    Collider::Box(half) => Shape::Box(half),
                    Collider::Capsule(axis, half, radius) => Shape::Capsule(axis, half, radius),
                };
                let q = at.rotation.coords;
                ((at.translation.vector + at.rotation * Vector::from(*center)).into(), [q.x, q.y, q.z, q.w], shape)
            });
            (*kind, at.translation.vector.into(), parts.collect())
        });
        let head = usize::try_from(rig.head).ok().map(|i| frames[i].translation.vector.into());
        Model { head, ..load(boxes.collect()) }
    }
}

pub(super) fn prepare() {
    data();
}
fn data() -> &'static Data {
    static DATA: OnceLock<Data> = OnceLock::new();
    DATA.get_or_init(|| {
        let raw: Raw =
            serde_json::from_str(include_str!("../../../../data/hitboxes.json")).unwrap();
        Data {
            roles: raw.roles,
            roots: raw.roots,
            models: raw.models.into_iter().map(|(k, v)| {
                let head = raw.heads.get(&k).copied();
                (k, Arc::new(Model { head, ..load(v) }))
            }).collect(),
        }
    })
}
/// The prefab name of FpcModule.CharacterModelTemplate.
pub(super) fn model_name(role: crate::roles::RoleTypeId, holiday: Holiday) -> Option<&'static str> {
    let variants = data().roles.get(&(role as i8))?;
    variants.get(&(holiday as u8)).or_else(|| variants.get(&0)).map(String::as_str)
}
#[cfg(test)]
fn model(role: crate::roles::RoleTypeId, holiday: Holiday) -> Option<&'static Arc<Model>> {
    data().models.get(model_name(role, holiday)?)
}
/// What the role's CharacterModel subclass does to its transform and hitboxes.
#[derive(Default)]
struct Stance {
    pose: Option<&'static str>,
    /// CharacterModel.ModelPositionOffset in hub space.
    offset: Vector<f32>,
    yaw: Option<f32>,
    size: Option<f32>,
}

/// A CharacterModel at a (possibly backtracked) hub position.
#[derive(Clone)]
pub(crate) struct Posed {
    pose: Isometry<f32>,
    scale: Vector<f32>,
    model: Arc<Model>,
    /// Scp1507Model.UpdateHitboxes: the scale of every capsule.
    size: f32,
}

impl World {
    fn stance(&self, id: u32, role: crate::roles::RoleTypeId) -> Stance {
        use crate::roles::RoleTypeId as Role;
        let motor = &self.movement.motors[&id];
        match role {
            // Scp096CharacterModel.UpdateHitboxes: HitboxRageMultiplier.
            Role::Scp096 => {
                let (pose, size) = match motor.effects.scp096 {
                    Scp096State::Enraged | Scp096State::PryingGate => (Some("enraged"), 1.5),
                    Scp096State::Charging => (Some("charge"), 1.5),
                    Scp096State::TryingNotToCry => (Some("cry"), 1.),
                    _ => (None, 1.),
                };
                Stance { pose, size: Some(size), ..Default::default() }
            }
            Role::Scp106 => Stance { offset: Vector::y() * motor.sinkhole.model_height(), ..Default::default() },
            // Scp939Model: _focusOverrideAnim passes one half at 0.885.
            Role::Scp939 => Stance {
                pose: (motor.effects.focus > 0.885).then_some("focus"),
                yaw: self.dog_model_yaw(id),
                ..Default::default()
            },
            Role::Scp953 => {
                let (hunting, clip) = self.fox_model(id);
                Stance {
                    pose: hunting.then_some("hunt"),
                    // FoxHuntTransitionAnimation._foxHuntOffset.
                    offset: Vector::new(0., if hunting && !self.movement.bodies.contains_key(&id) { 0.13 } else { 0. }, clip),
                    ..Default::default()
                }
            }
            _ => Stance::default(),
        }
    }

    /// The prefab name of the model others see.
    pub(super) fn shown_model(&self, id: u32) -> Option<&'static str> {
        let current = self.current_role(id)?;
        // Scp953MovementModule.OnDisguiseChanged swaps the model. An SCP-3114
        // disguise only changes the skin of its own model.
        let shown = current.disguise.filter(|_| current.role == crate::roles::RoleTypeId::Scp953);
        model_name(shown.unwrap_or(current.role), self.holiday)
    }

    /// How far from its hub the hitboxes of a player can be, in meters.
    pub(super) fn hitbox_reach(&self, id: u32, scale: [f32; 3]) -> f32 {
        // The model of a flamingo stays behind until its next hop.
        let hop = self.flamingo_model(id).map_or(0., |(offset, ..)| offset.norm());
        MAX_REACH * scale.map(f32::abs).into_iter().fold(1., f32::max) + hop
    }

    /// FpcModule.CharacterModelInstance.Hitboxes with the hub moved to `position`.
    /// FpcBacktracker leaves a target's rotation at its current value.
    pub(crate) fn hitboxes(&self, id: u32, position: Vector<f32>) -> Option<Posed> {
        let motor = self.movement.motors.get(&id)?;
        let current = self.current_role(id)?;
        let shown = current
            .disguise
            .filter(|_| current.role == crate::roles::RoleTypeId::Scp953)
            .unwrap_or(current.role);
        let name = model_name(shown, self.holiday)?;
        let body = self.movement.bodies.get(&id).filter(|b| b.shows(name));
        let mut stance = if shown == current.role { self.stance(id, shown) } else { Stance::default() };
        let models = &data().models;
        let model = match body {
            Some(body) => {
                stance.offset.y += body.hunt_offset();
                body.model()
            }
            None => {
                let pose = stance.pose.and_then(|pose| models.get(&format!("{name}@{pose}")));
                pose.or_else(|| models.get(name))?.clone()
            }
        };
        let hub_yaw = motor.yaw(&self.layout).to_radians();
        let yaw = stance.yaw.unwrap_or(hub_yaw);
        let hub = UnitQuaternion::from_axis_angle(&Vector::y_axis(), hub_yaw);
        let mut offset = hub * stance.offset.component_mul(&Vector::from(motor.scale));
        if shown != current.role {
            // Scp953RoleDisguise.ModelExtraOffset keeps the feet on the ground.
            let height = |role| crate::layout::settings(role).map_or(0., |s| s.controller()[0]);
            offset.y = (height(shown) - height(current.role)) * 0.5 * motor.scale[1];
        }
        let mut rotation = UnitQuaternion::from_axis_angle(&Vector::y_axis(), yaw);
        let mut size = stance.size.unwrap_or(1.);
        if let Some(turned) = body.and_then(|_| self.body_rotation(id)) {
            rotation = turned;
        }
        if let Some(flamingo) = self.flamingo_model(id) {
            (offset, rotation, size) = flamingo;
        }
        let shrunk = self.cake_scale(id);
        if shrunk != 1. {
            // Scp559Effect.UpdateSize scales the model around its own root.
            offset += Vector::from(data().roots[name]).component_mul(&Vector::from(motor.scale)) * (1. - shrunk);
        }
        let scale = Vector::from(motor.scale).map(|v| v * shrunk).map(|v| if v.abs() < 1e-4 { 1e-4 } else { v });
        debug_assert!(offset.norm() + model.reach * size * scale.amax() <= self.hitbox_reach(id, motor.scale));
        Some(Posed { pose: Isometry::from_parts((position + offset).into(), rotation), size, scale, model })
    }
}

impl Posed {
    fn local(&self, p: Vector<f32>) -> Vector<f32> {
        self.pose.inverse_transform_point(&p.into()).coords.component_div(&self.scale)
    }
    fn local_dir(&self, v: Vector<f32>) -> Vector<f32> {
        self.pose.inverse_transform_vector(&v).component_div(&self.scale)
    }
    fn shape(&self, shape: &SharedShape) -> SharedShape {
        match shape.as_capsule() {
            Some(c) if self.size != 1. => {
                let half = c.segment.b.coords * self.size;
                SharedShape::capsule((-half).into(), half.into(), c.radius * self.size)
            }
            _ => shape.clone(),
        }
    }
    /// A pose relative to the model in the world, and the reverse.
    pub(super) fn place(&self, at: &Isometry<f32>) -> Isometry<f32> {
        let local = at.translation.vector.component_mul(&self.scale);
        self.pose * Isometry::from_parts(local.into(), at.rotation)
    }
    pub(super) fn unplace(&self, at: &Isometry<f32>) -> Isometry<f32> {
        let local = self.pose.inv_mul(at);
        Isometry::from_parts(local.translation.vector.component_div(&self.scale).into(), local.rotation)
    }
    fn mean_scale(&self) -> f32 {
        self.scale.abs().mean()
    }
    /// Whether anything within `radius` of the segment can touch a collider.
    fn near(&self, from: Vector<f32>, motion: Vector<f32>, radius: f32) -> bool {
        let d = self.pose.translation.vector - from;
        let t = (d.dot(&motion) / motion.norm_squared().max(1e-12)).clamp(0., 1.);
        let reach = self.model.reach * self.size * self.scale.abs().max() + radius;
        (d - motion * t).norm_squared() <= reach * reach
    }

    #[cfg(test)]
    pub(crate) fn count(&self) -> usize {
        self.model.boxes.len()
    }
    pub(crate) fn kind(&self, index: usize) -> Hitbox {
        self.model.boxes[index].kind
    }
    /// Scp096CharacterModel.Head.
    pub(super) fn head(&self) -> Option<Vector<f32>> {
        let head = Vector::from(self.model.head?).component_mul(&self.scale);
        Some((self.pose * Point::from(head)).coords)
    }
    /// HitboxIdentity.CenterOfMass.
    pub(crate) fn center(&self, index: usize) -> Vector<f32> {
        (self.pose * Point::from(self.model.boxes[index].center.component_mul(&self.scale))).coords
    }

    /// Physics.Raycast: the nearest collider, ignoring those containing the origin.
    pub(crate) fn raycast(&self, origin: Vector<f32>, dir: Vector<f32>, max: f32) -> Option<(f32, usize)> {
        if !self.near(origin, dir * max, 0.) {
            return None;
        }
        let ray = Ray::new(self.local(origin).into(), self.local_dir(dir));
        let mut best: Option<(f32, usize)> = None;
        for (i, b) in self.model.boxes.iter().enumerate() {
            for (at, shape) in &b.colliders {
                let shape = self.shape(shape);
                if shape.contains_point(at, &ray.origin) {
                    continue;
                }
                let limit = best.map_or(max, |(d, _)| d);
                if let Some(d) = shape.cast_ray(at, &ray, limit, true) {
                    if best.is_none_or(|(b, _)| d < b) {
                        best = Some((d, i));
                    }
                }
            }
        }
        best
    }

    /// The point of a hitbox closest to `p`, for the contact of a sphere cast.
    pub(crate) fn closest(&self, index: usize, p: Vector<f32>) -> Vector<f32> {
        let local = Point::from(self.local(p));
        let colliders = self.model.boxes[index].colliders.iter();
        let points = colliders.map(|(at, shape)| self.shape(shape).project_point(at, &local, true).point);
        let nearest = points.min_by(|a, b| (a - local).norm().total_cmp(&(b - local).norm()));
        nearest.map_or(p, |q| (self.pose * Point::from(q.coords.component_mul(&self.scale))).coords)
    }

    /// Physics.SphereCastNonAlloc: every touched hitbox and its first contact
    /// distance. Colliders overlapping the start report zero.
    pub(crate) fn sphere_cast(&self, origin: Vector<f32>, dir: Vector<f32>, radius: f32, max: f32) -> Vec<(f32, usize)> {
        if !self.near(origin, dir * max, radius) {
            return Vec::new();
        }
        let start = Isometry::from(self.local(origin));
        let motion = self.local_dir(dir);
        let ball = Ball::new(radius / self.mean_scale());
        let options = ShapeCastOptions {
            max_time_of_impact: max,
            compute_impact_geometry_on_penetration: false,
            ..Default::default()
        };
        self.hits(|at, shape| {
            cast_shapes(&start, &motion, &ball, at, &Vector::zeros(), shape, options)
                .ok()
                .flatten()
                .map(|hit| hit.time_of_impact)
        })
    }

    fn hits(&self, test: impl Fn(&Isometry<f32>, &dyn rapier3d::parry::shape::Shape) -> Option<f32>) -> Vec<(f32, usize)> {
        let boxes = self.model.boxes.iter().enumerate();
        boxes
            .filter_map(|(i, b)| {
                let hits = b.colliders.iter().filter_map(|(at, shape)| test(at, self.shape(shape).as_ref()));
                Some((hits.min_by(f32::total_cmp)?, i))
            })
            .collect()
    }

    /// Physics.OverlapCapsule, or OverlapSphere when `to` equals `from`.
    pub(crate) fn overlap_capsule(&self, from: Vector<f32>, to: Vector<f32>, radius: f32) -> Vec<usize> {
        if !self.near(from, to - from, radius) {
            return Vec::new();
        }
        let radius = radius / self.mean_scale();
        let capsule = Capsule::new(self.local(from).into(), self.local(to).into(), radius);
        self.touching(&Isometry::identity(), &capsule)
    }
    /// Physics.OverlapSphere.
    pub(crate) fn overlap_sphere(&self, center: Vector<f32>, radius: f32) -> Vec<usize> {
        if !self.near(center, Vector::zeros(), radius) {
            return Vec::new();
        }
        self.touching(&Isometry::from(self.local(center)), &Ball::new(radius / self.mean_scale()))
    }
    /// Physics.OverlapBox.
    pub(crate) fn overlap_box(&self, center: Vector<f32>, half: Vector<f32>, rotation: UnitQuaternion<f32>) -> Vec<usize> {
        if !self.near(center, Vector::zeros(), half.norm()) {
            return Vec::new();
        }
        let at = Isometry::from_parts(self.local(center).into(), self.pose.rotation.inverse() * rotation);
        self.touching(&at, &Cuboid::new(half / self.mean_scale()))
    }
    fn touching(&self, at: &Isometry<f32>, query: &dyn rapier3d::parry::shape::Shape) -> Vec<usize> {
        self.hits(|pose, shape| intersection_test(at, query, pose, shape).unwrap_or(false).then_some(0.))
            .into_iter()
            .map(|(_, i)| i)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{roles::RoleTypeId as Role, test_support::Lobby};

    #[test]
    fn every_fpc_role_has_posed_hitboxes() {
        for role in (0..=30).filter_map(Role::from_i8) {
            if matches!(role, Role::Spectator | Role::Scp079 | Role::Overwatch | Role::Filmmaker | Role::Destroyed | Role::CustomRole) {
                continue;
            }
            let m = model(role, Holiday::None).unwrap_or_else(|| panic!("{role:?}"));
            assert!(!m.boxes.is_empty() && m.reach > 0.3 && m.reach < 2.5, "{role:?} {}", m.reach);
        }
        let kinds: Vec<_> = model(Role::NtfCaptain, Holiday::None).unwrap().boxes.iter().map(|b| b.kind).collect();
        let count = |k| kinds.iter().filter(|x| **x == k).count();
        assert_eq!([Hitbox::Body, Hitbox::Limb, Hitbox::Headshot].map(count), [8, 6, 1]);
    }

    #[tokio::test]
    async fn models_change_pose_size_and_height_with_their_state() {
        for role in [Role::Scp096, Role::Scp939, Role::Scp953] {
            for pose in ["enraged", "charge", "cry", "focus", "hunt"] {
                let key = format!("{}@{pose}", model_name(role, Holiday::None).unwrap());
                let expected = matches!(
                    (role, pose),
                    (Role::Scp096, "enraged" | "charge" | "cry") | (Role::Scp939, "focus") | (Role::Scp953, "hunt")
                );
                assert_eq!(data().models.contains_key(&key), expected, "{key}");
            }
        }
        let mut l = Lobby::new(1, Default::default()).await;
        let id = l.players[0];
        let at = Vector::new(100., 50., 3.);
        l.set_role(id, Role::Scp096);
        let calm = l.world.hitboxes(id, at).unwrap();
        l.world.movement.motors.get_mut(&id).unwrap().effects.scp096 = Scp096State::Enraged;
        let rage = l.world.hitboxes(id, at).unwrap();
        assert_eq!((calm.size, rage.size), (1., 1.5));
        assert!((calm.head().unwrap() - rage.head().unwrap()).norm() > 0.05);
        l.set_role(id, Role::Scp939);
        let top = |l: &Lobby| {
            let p = l.world.hitboxes(id, at).unwrap();
            (0..p.model.boxes.len()).map(|i| p.center(i).y).fold(f32::MIN, f32::max)
        };
        let standing = top(&l);
        l.world.movement.motors.get_mut(&id).unwrap().effects.focus = 1.;
        assert!(top(&l) < standing - 0.1);
    }

    #[tokio::test]
    async fn rays_resolve_bones_and_follow_the_hub_rotation() {
        let mut l = Lobby::new(1, Default::default()).await;
        let id = l.players[0];
        l.set_role(id, Role::NtfCaptain);
        let at = Vector::new(100., 50., 3.);
        let kind = |w: &World, x: f32, y: f32| {
            let p = w.hitboxes(id, at).unwrap();
            let yaw = w.movement.motors[&id].yaw(&w.layout).to_radians();
            let q = UnitQuaternion::from_axis_angle(&Vector::y_axis(), yaw);
            p.raycast(at + q * Vector::new(x, y, -5.), q * Vector::z(), 10.).map(|(_, i)| p.kind(i))
        };
        for look in [0, 16384, 50000] {
            l.world.movement.motors.get_mut(&id).unwrap().look[0] = look;
            assert_eq!(kind(&l.world, 0., 0.7), Some(Hitbox::Headshot));
            assert_eq!(kind(&l.world, 0., 0.3), Some(Hitbox::Body));
            assert_eq!(kind(&l.world, -0.12, -0.6), Some(Hitbox::Limb));
            // Inside the controller capsule, but between the legs and beside the neck.
            assert_eq!(kind(&l.world, 0.01, -0.8), None);
            assert_eq!(kind(&l.world, 0.17, 0.75), None);
            // The idle animation lowers the arms of the T-posed prefab.
            assert_eq!(kind(&l.world, 0.5, 0.45), None);
        }
        let p = l.world.hitboxes(id, at).unwrap();
        assert!(!p.overlap_sphere(at, 0.1).is_empty());
        assert!(p.overlap_sphere(at + Vector::y() * 1.2, 0.3).is_empty());
        let hits = p.sphere_cast(at - Vector::z() * 5., Vector::z(), 0.3, 10.);
        assert!(hits.iter().all(|h| h.0 > 4. && h.0 < 5.1), "{hits:?}");
    }
    #[tokio::test]
    async fn bullets_apply_the_struck_bone_multiplier_and_pass_between_the_legs() {
        use crate::{movement::ballistics::Bullet, stats::StatId};
        let config = sl_config::GameConfig { spawn_protect_enabled: false, ..Default::default() };
        let mut l = Lobby::new(2, config).await;
        let (a, b) = (l.players[0], l.players[1]);
        l.set_role(a, Role::ChaosRifleman);
        l.world.movement.motors.get_mut(&a).unwrap().look = [0, 32767];
        let (camera, rotation) = l.world.camera_pose(&l.server, a).unwrap();
        for (x, y, expected) in [(0., 0.7, 20.), (0., 0.3, 10.), (-0.12, -0.6, 7.), (0.01, -0.8, 0.)] {
            l.set_role(b, Role::Scp0492);
            l.set_role(b, Role::FacilityGuard);
            // Face the same way as the shooter, so x is the victim's own right.
            l.world.movement.motors.get_mut(&b).unwrap().look = [0, 32767];
            let offset = rotation * Vector::new(-x, 0., 3.) - Vector::y() * y;
            l.server.identity_mut(b).unwrap().position = (camera + offset).into();
            let hp = l.world.stats(b).unwrap().cur(StatId::Health);
            let shot = l.world.current_shot(&l.server, a).unwrap();
            let bullet = Bullet {
                beam: None,
                buckshot: None,
                impact: None,
                reason: None,
                weapon: 0,
                ammo: 0,
                damage: 10.,
                penetration: 1.,
                full: 50.,
                falloff: 10.,
                inaccuracy: 0.,
                running: 0.,
                count: 1,
                barrels: &[],
            };
            l.world.movement.motors.get_mut(&a).unwrap().grounded = true;
            l.world.hitscan(&mut l.server, a, &shot, bullet);
            let dealt = hp - l.world.stats(b).unwrap().cur(StatId::Health);
            assert!((dealt - expected).abs() < 0.01, "{x} {y}: {dealt}");
        }
    }

    #[tokio::test]
    async fn overwatch_sees_the_shots_of_its_target() {
        use crate::movement::ballistics::Bullet;
        let config = sl_config::GameConfig { spawn_protect_enabled: false, ..Default::default() };
        let mut l = Lobby::new(3, config).await;
        let [a, b, watcher] = l.players[..] else { unreachable!() };
        l.set_role(a, Role::FacilityGuard);
        l.set_role(b, Role::ClassD);
        l.set_role(watcher, Role::Overwatch);
        l.world.deaths.spectating.insert(watcher, a);
        l.world.movement.motors.get_mut(&a).unwrap().look = [0, 32767];
        l.world.movement.motors.get_mut(&a).unwrap().grounded = true;
        let (camera, rotation) = l.world.camera_pose(&l.server, a).unwrap();
        let mut fire = |distance: f32| {
            let at = camera + rotation * Vector::z() * distance - Vector::y() * 0.3;
            l.server.identity_mut(b).unwrap().position = at.into();
            let shot = l.world.current_shot(&l.server, a).unwrap();
            let bullet = Bullet {
                beam: None, buckshot: None, impact: None, reason: None, weapon: 0, ammo: 0, damage: 1.,
                penetration: 1., full: 50., falloff: 10., inaccuracy: 0., running: 0., count: 1, barrels: &[],
            };
            l.drain();
            l.world.hitscan(&mut l.server, a, &shot, bullet);
            let sent = l.outgoing(watcher, "PlayerRoles.Subroutines.SubroutineMessage");
            let [m] = &sent[..] else { panic!("{sent:?}") };
            let tail = &m[m.len() - 26..];
            let depth = f32::from_le_bytes(tail[22..].try_into().unwrap());
            (tail[0], depth - camera.z)
        };
        let (mark, depth) = fire(3.);
        assert!(mark == b'X' && (2. ..3.).contains(&depth), "{mark} {depth}");
        // A shot into the air repeats the last line.
        assert_eq!(fire(500.), (b'O', depth));

        // The player info asks for the target's round trip, unknown in tests.
        l.drain();
        l.world.overwatch_ping(&mut l.server, watcher);
        let sent = l.outgoing(watcher, "PlayerRoles.Subroutines.SubroutineMessage");
        assert_eq!(sent[0][sent[0].len() - 4..], [0; 4]);
    }

    #[tokio::test]
    async fn single_disruptor_shots_pierce_players_and_doors() {
        use crate::{movement::ballistics::{Beam, Bullet}, stats::StatId};
        let config = sl_config::GameConfig { spawn_protect_enabled: false, ..Default::default() };
        let mut l = Lobby::new(3, config).await;
        let ids = l.players.clone();
        l.set_role(ids[0], Role::FacilityGuard);
        let bullet = |state, penetrations| Bullet {
            beam: Some(Beam { state, penetrations }),
            buckshot: None,
            impact: None,
            reason: None,
            weapon: 0,
            ammo: -1,
            damage: 90.,
            penetration: 1.,
            full: 25.,
            falloff: 75.,
            inaccuracy: 0.,
            running: 0.,
            count: 1,
            barrels: &[],
        };
        l.world.movement.motors.get_mut(&ids[0]).unwrap().look = [0, 32767];
        let fire = |l: &mut Lobby, distances: [f32; 2], state, count| {
            let (camera, rotation) = l.world.camera_pose(&l.server, ids[0]).unwrap();
            for (id, distance) in [ids[1], ids[2]].into_iter().zip(distances) {
                l.set_role(id, Role::ClassD);
                let at = camera + rotation * Vector::z() * distance - Vector::y() * 0.3;
                l.server.identity_mut(id).unwrap().position = at.into();
            }
            l.world.movement.motors.get_mut(&ids[0]).unwrap().grounded = true;
            let shot = l.world.current_shot(&l.server, ids[0]).unwrap();
            let count = l.world.hitscan(&mut l.server, ids[0], &shot, bullet(state, count));
            let hp = |id| 100. - l.world.stats(id).unwrap().cur(StatId::Health);
            (count, hp(ids[1]), hp(ids[2]))
        };
        let near = |a: f32, b: f32| assert!((a - b).abs() < 0.01, "{a} {b}");
        // One extra target divides the damage of both, whatever their order.
        let (count, a, b) = fire(&mut l, [2., 4.], 2, 0);
        assert_eq!(count, Some(1));
        near(a, 90. / 1.45);
        near(b, 90. / 1.45);
        // Rapid shots stop at the first target and reuse the last count.
        let (count, a, b) = fire(&mut l, [2., 4.], 1, 1);
        assert_eq!(count, None);
        near(a, 90. / 1.45);
        near(b, 0.);

        // A closed door is damaged and passed through.
        l.world.generate_layout(&mut l.server, 1);
        let (door, from, dir) = l.world.breakable_door();
        l.look_along(ids[0], from, dir);
        *l.world.door_health(door) = 1000.;
        let (count, a, b) = fire(&mut l, [2.2, 2.2], 2, 0);
        assert_eq!(count, Some(1));
        near(a, 90. / 1.45);
        near(b, 90. / 1.45);
        assert!(*l.world.door_health(door) <= 910.);
        // A rapid shot only reaches the door.
        let health = *l.world.door_health(door);
        let (_, a, _) = fire(&mut l, [2.2, 2.2], 1, 0);
        near(a, 0.);
        near(*l.world.door_health(door), health - 90.);
    }
}
