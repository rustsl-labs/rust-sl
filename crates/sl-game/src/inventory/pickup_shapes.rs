/// ItemPickupBase colliders, simulated by PickupStandardPhysics and used by
/// Scp914Controller's Physics.OverlapBox.
use super::*;
use rapier3d::{
    na::{Isometry3, Point3},
    parry::query::intersection_test,
    prelude::{Cuboid, SharedShape},
};
use std::sync::{Arc, OnceLock};

/// InteractableNoPlayerCollision, also for prefabs without exported colliders.
const PICKUP_LAYER: usize = 9;

#[derive(serde::Deserialize)]
pub(crate) enum Shape {
    Box([f32; 3]),
    Sphere(f32),
    Capsule(usize, f32, f32),
    Hull(Vec<[f32; 3]>),
}

/// A collider exported by pickup_colliders.py: pose, shape, layer (32 marks a
/// trigger) and physics.json material.
pub(crate) type RawCollider = ([f32; 3], [f32; 4], Shape, usize, usize);
type Placed = (Isometry3<f32>, SharedShape);

/// The solid colliders, the triggers and both together.
pub(crate) fn colliders(raw: Vec<RawCollider>) -> (Vec<sl_physics::Part>, Vec<Placed>, Vec<Placed>) {
    let (mut solid, mut triggers, mut all) = (Vec::new(), Vec::new(), Vec::new());
    for (p, q, shape, layer, material) in raw {
        let s = match shape {
            Shape::Box([x, y, z]) => SharedShape::cuboid(x, y, z),
            Shape::Sphere(r) => SharedShape::ball(r),
            Shape::Capsule(axis, h, r) => {
                let mut v = Vector::zeros();
                v[axis] = h;
                SharedShape::capsule((-v).into(), v.into(), r)
            }
            Shape::Hull(points) => {
                let vertices: Vec<_> = points.into_iter().map(Point3::from).collect();
                SharedShape::convex_hull(&vertices).unwrap()
            }
        };
        let local = Isometry3::from_parts(p.into(), quaternion(q));
        if layer < 32 {
            let surface = crate::layout::geometry::surface(layer, material);
            solid.push(sl_physics::Part { local, shape: s.clone(), surface });
        } else {
            triggers.push((local, s.clone()));
        }
        all.push((local, s));
    }
    (solid, triggers, all)
}
/// A uniformly scaled copy of a collider.
pub(crate) fn resize(shape: &SharedShape, size: f32) -> SharedShape {
    shape.scale_dyn(&Vector::repeat(size), 16).map_or_else(|| shape.clone(), |s| SharedShape(Arc::from(s)))
}
/// The radius around the body's origin that holds its colliders.
pub(crate) fn reach(parts: &[sl_physics::Part]) -> f32 {
    let reach = |p: &sl_physics::Part| {
        let sphere = p.shape.compute_bounding_sphere(&p.local);
        sphere.center().coords.norm() + sphere.radius()
    };
    parts.iter().map(reach).fold(0., f32::max)
}

/// The colliders of a prefab. Triggers only take part in queries.
struct Parts {
    all: Vec<(Isometry3<f32>, SharedShape)>,
    solid: Vec<sl_physics::Part>,
    triggers: Vec<(Isometry3<f32>, SharedShape)>,
}

pub(crate) fn prepare() {
    for (_, shape) in shapes().values().flat_map(|p| &p.all) {
        sl_physics::prepare(shape);
    }
}
fn shapes() -> &'static HashMap<i64, Parts> {
    static DATA: OnceLock<HashMap<i64, Parts>> = OnceLock::new();
    DATA.get_or_init(|| {
        let raw: HashMap<i64, Vec<RawCollider>> =
            serde_json::from_str(include_str!("../../../../data/pickup_colliders.json")).unwrap();
        raw.into_iter()
            .map(|(id, parts)| {
                let (solid, triggers, all) = colliders(parts);
                (id, Parts { all, solid, triggers })
            })
            .collect()
    })
}

impl Body {
    /// The simulated colliders and the radius around the origin that holds them.
    pub(super) fn solids(&self) -> (std::borrow::Cow<'static, [sl_physics::Part]>, f32) {
        let parts = shapes().get(&self.collider_id).map(|p| &p.solid[..]).filter(|p| !p.is_empty());
        let parts: std::borrow::Cow<_> = match parts {
            Some(parts) => parts.into(),
            None => vec![sl_physics::Part {
                local: Isometry3::identity(),
                shape: SharedShape::ball(self.radius),
                surface: crate::layout::geometry::surface(PICKUP_LAYER, 0),
            }]
            .into(),
        };
        let radius = reach(&parts);
        (parts, radius)
    }

    pub(super) fn prefab_physics(&mut self, asset: u32) {
        static DATA: OnceLock<HashMap<u32, [f32; 3]>> = OnceLock::new();
        let bodies = DATA.get_or_init(|| {
            serde_json::from_str(include_str!("../../../../data/pickup_bodies.json")).unwrap()
        });
        // PickupStandardPhysics.Initialize overrides mass with Info.WeightKg.
        if let Some(&[_, linear, angular]) = bodies.get(&asset) {
            self.drag = linear;
            self.angular_drag = angular;
        }
        if let Some([(_, shape)]) = shapes().get(&self.collider_id).map(|p| &p.all[..]) {
            if let Some(ball) = shape.as_ball() {
                self.radius = ball.radius;
            }
        }
    }

    /// The nearest solid collider on a ray that starts outside of it: how far away it is, and
    /// its normal.
    pub(crate) fn raycast(&self, ray: &rapier3d::prelude::Ray, max: f32) -> Option<(f32, Vector<f32>)> {
        let (parts, reach) = self.solids();
        let offset = Point3::from(self.position) - ray.origin;
        let nearest = offset.dot(&ray.dir).clamp(0., max);
        if (offset - ray.dir * nearest).norm_squared() > reach * reach {
            return None;
        }
        let at = Isometry3::from_parts(self.position.into(), self.rotation);
        let hits = parts.iter().filter_map(|p| p.shape.cast_ray_and_get_normal(&(at * p.local), ray, max, true));
        let hits = hits.map(|hit| (hit.time_of_impact, hit.normal)).filter(|hit| hit.0 > 0.);
        hits.min_by(|a, b| a.0.total_cmp(&b.0))
    }

    pub(super) fn has_triggers(&self) -> bool {
        shapes().get(&self.collider_id).is_some_and(|p| !p.triggers.is_empty())
    }

    /// Whether a trigger of this pickup holds a solid pickup collider of `other`.
    pub(super) fn trigger_touches(&self, other: &Body) -> bool {
        let Some(parts) = shapes().get(&self.collider_id) else {
            return false;
        };
        let at = |b: &Body| Isometry3::from_parts(b.position.into(), b.rotation);
        let between = at(self).inv_mul(&at(other));
        let (solids, _) = other.solids();
        let mut items = solids.iter().filter(|p| p.surface.layer == 1 << PICKUP_LAYER);
        items.any(|item| {
            parts.triggers.iter().any(|(local, shape)| {
                intersection_test(local, shape.as_ref(), &(between * item.local), item.shape.as_ref()).unwrap_or(false)
            })
        })
    }

    pub(crate) fn overlaps_intake(&self, center: Vector<f32>, extents: Vector<f32>) -> bool {
        self.touches_box(&Isometry3::from_parts(center.into(), UnitQuaternion::identity()), extents)
    }

    pub(super) fn touches_box(&self, at: &Isometry3<f32>, extents: Vector<f32>) -> bool {
        let pose = at.inv_mul(&Isometry3::from_parts(self.position.into(), self.rotation));
        let intake = Cuboid::new(extents);
        shapes().get(&self.collider_id).is_some_and(|parts| {
            parts.all.iter().any(|(local, shape)| {
                intersection_test(
                    &Isometry3::identity(),
                    &intake,
                    &(pose * local),
                    shape.as_ref(),
                )
                .unwrap()
            })
        })
    }
}
