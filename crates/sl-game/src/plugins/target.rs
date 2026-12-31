//! What a ray from a plugin hits.
use super::{
    facility::{normal_of, ray_hit},
    finite, point,
};
use crate::{
    layout::geometry::{HITREG, INTERACTABLE},
    World,
};
use rapier3d::prelude::{ColliderHandle, Ray, Vector};
use sl_core::Server;
use sl_plugin::{api::*, math::Vec3};

/// InteractableNoPlayerCollision, the layer of door buttons.
const BUTTONS: usize = 9;

impl World {
    /// The nearest collider, pickup or player on a ray.
    pub(super) fn target(
        &self,
        srv: &Server,
        from: Vec3,
        direction: Vec3,
        distance: f32,
        ignore: Option<Player>,
    ) -> Option<(Target, RayHit)> {
        let (from, mut nearest) = (Vector::from(point(from)), finite(distance).clamp(0., 10_000.));
        let direction = Vector::from(point(direction)).try_normalize(1e-6)?;
        let ray = Ray::new(from.into(), direction);
        let mut found = None;
        if let Some(touch) = self.layout.scene.raycast_hit(from.into(), direction * nearest, HITREG | INTERACTABLE) {
            nearest = touch.distance;
            found = Some((self.target_of_collider(touch.collider), normal_of(&self.layout.scene, &ray, &touch)));
        }
        for (&net, body) in self.inventory.pickups.bodies.iter() {
            if self.scp244_model_destroyed(net) {
                continue;
            }
            if let Some((d, normal)) = body.raycast(&ray, nearest) {
                nearest = d;
                found = Some((Target::Pickup(Pickup(net)), normal));
            }
        }
        for &id in self.sessions.keys().filter(|&&id| ignore != Some(Player(id))) {
            let Some(position) = srv.identity(id).map(|i| i.position.into()) else { continue };
            let hit = self.hitboxes(id, position).and_then(|boxes| boxes.raycast(from, direction, nearest));
            if let Some((d, _)) = hit {
                nearest = d;
                found = Some((Target::Player(Player(id)), -direction));
            }
        }
        let (target, normal) = found?;
        Some((target, ray_hit(&ray, nearest, normal)))
    }

    fn target_of_collider(&self, collider: ColliderHandle) -> Target {
        let scene = &self.layout.scene;
        if let Some(window) = scene.window_of(collider) {
            return Target::Window(Window(window as u32));
        }
        if let Some((l, chamber, keypad)) = self.inventory.lockers.button(collider) {
            return Target::Locker { locker: Locker(l as u32), chamber: chamber as u32, keypad };
        }
        if let Some(lift) = self.layout.panel_lift(collider) {
            return Target::ElevatorPanel(Elevator(lift as u32));
        }
        if scene.flagged(collider, INTERACTABLE) {
            if let Some(d) = (scene.layer(collider) == BUTTONS).then(|| self.button_door(collider)).flatten() {
                return Target::DoorButton(Door(d as u32));
            }
            let bounds = scene.colliders[collider].compute_aabb();
            let near = |p: [f32; 3]| rapier3d::parry::bounding_volume::BoundingVolume::loosened(&bounds, 0.05).contains_local_point(&p.into());
            match self.warhead_button(near) {
                Some(false) => return Target::WarheadStart,
                Some(true) => return Target::WarheadStop,
                None => {}
            }
        }
        self.door_with(collider).map_or(Target::Scenery, |d| Target::Door(Door(d as u32)))
    }
}
