//! SingleTrajectoryProjectile with TrajectoryPhysics, FlybyDetectorProjectile
//! and its Christmas subclasses: snowballs, coal and Scp2536Projectile.
use super::{effects::index::SNOWED, projectiles::projectile, throwables::request, ItemType, World};
use crate::{
    damage::{DamageHandler, Hitbox, Kind},
    layout::geometry::ATTACK,
    roles::{SpawnPoint, Team},
};
use rapier3d::prelude::Vector;
use serde::Deserialize;
use sl_core::{Server, RELIABLE};
use sl_mirror::{rpc::function_hash, NetworkWriter};

const STOP_RPC: &str =
    "System.Void InventorySystem.Items.ThrowableProjectiles.FlybyDetectorProjectile::RpcStopProjectile()";
const BONK_RPC: &str = "System.Void InventorySystem.Items.ThrowableProjectiles.SnowballProjectile::RpcBonk()";
/// Physics.gravity.y.
const GRAVITY: f32 = -9.81;
/// The longest flight to plan, in seconds.
const MOST_FLIGHT: f32 = 60.;
/// 1 / TrajectoryPhysics.UpdateFrequency.
const STEP: f32 = 0.1;
/// TrajectoryPhysics.InaccuracyCompensation.
const INACCURACY: f32 = 0.04;
/// SnowballItem.CookingTime.
const COOKING_TIME: f64 = 4.;
/// SnowballProjectile.BaseDamage and SnowedDuration.
const DAMAGE: f32 = 15.;
const SNOWED_DURATION: f32 = 5.;

/// The serialized fields of FlybyDetectorProjectile and its base.
#[derive(Deserialize)]
pub(crate) struct Flyby {
    /// ProjectileRadius.
    radius: f32,
    /// _destroyTime.
    destroy: f32,
    /// _selfDamageDelay.
    delay: f32,
    /// FriendlyFireInteraction.CollideWithEveryone.
    everyone: bool,
}

/// TrajectoryPhysics and the FlybyDetectorProjectile state.
#[derive(Clone, Debug)]
pub(crate) struct Flight {
    /// Start and end on the throwable clock.
    start: f64,
    end: f64,
    from: SpawnPoint,
    to: SpawnPoint,
    vertical: f32,
    /// TrajectoryPhysics.LastVelocity.
    velocity: Vector<f32>,
    reached: bool,
    stopped: bool,
    destroy: f32,
    delay: f32,
    hit: Vec<u32>,
    /// _prevPosition.
    previous: SpawnPoint,
    last: f64,
}

/// `new RelativePosition(p)`: the point on the 1/256 m waypoint grid, and
/// whether it is in range.
fn compress(world: &World, p: Vector<f32>) -> (SpawnPoint, bool) {
    let Some(mut point) = world.layout.relative(p.into(), 0.) else {
        return (SpawnPoint::default(), false);
    };
    let range = f32::from(i16::MIN)..=f32::from(i16::MAX);
    let inside = point.relative.iter().all(|v| range.contains(&(v * 256.)));
    point.relative = point.relative.map(|v| f32::from((v * 256.) as i16) / 256.);
    (point, inside)
}

impl World {
    fn expand(&self, p: &SpawnPoint) -> Vector<f32> {
        self.layout.absolute(p.waypoint, p.relative).unwrap_or(p.relative).into()
    }

    /// TrajectoryPhysics.ServerSetup: predicts where the projectile lands.
    fn plan_flight(&self, kind: ItemType, mut position: Vector<f32>, mut velocity: Vector<f32>) -> Option<Flight> {
        let settings = projectile(kind)?.flyby.as_ref()?;
        let half = Vector::y() * GRAVITY / 2. * STEP;
        let from = compress(self, position).0;
        let vertical = velocity.y;
        let mut duration = 0f32;
        let to = loop {
            velocity += half;
            let motion = velocity * STEP;
            let hit = self.layout.scene.sphere_cast(position.into(), settings.radius, motion, ATTACK as u32);
            let share = hit.as_ref().map_or(1., |h| h.distance / motion.norm().max(1e-6));
            velocity += half;
            position += motion * share;
            duration += STEP;
            let (point, inside) = compress(self, position);
            let near = settings.radius + INACCURACY;
            let lost = duration.partial_cmp(&MOST_FLIGHT) != Some(std::cmp::Ordering::Less);
            if hit.is_some() || !inside || lost || self.layout.scene.overlap(position.into(), near, ATTACK as u32) {
                break point;
            }
        };
        let now = self.inventory.throwables.time;
        Some(Flight {
            start: now,
            end: now + f64::from(duration),
            from,
            to,
            vertical,
            velocity: Vector::zeros(),
            reached: false,
            stopped: false,
            destroy: settings.destroy,
            delay: settings.delay,
            hit: Vec::new(),
            previous: from,
            last: now,
        })
    }

    /// TrajectoryPhysics.ServerSetup's sync data.
    fn flight_data(&self, srv: &Server, flight: &Flight) -> NetworkWriter {
        let mut w = NetworkWriter::with_capacity(34);
        w.write_f64(self.network_time(srv, flight.start));
        w.write_f64(self.network_time(srv, flight.end));
        flight.from.write_position(&mut w);
        flight.to.write_position(&mut w);
        w.write_f32(flight.vertical);
        w
    }

    /// SingleTrajectoryProjectile.Awake.
    pub(super) fn awake_flight(&self, srv: &Server, kind: ItemType, at: [f32; 3]) -> Option<(Flight, NetworkWriter)> {
        let flight = self.plan_flight(kind, at.into(), Vector::zeros())?;
        let data = self.flight_data(srv, &flight);
        Some((flight, data))
    }

    /// SingleTrajectoryProjectile.ServerOnThrown.
    pub(super) fn launch(&mut self, srv: &Server, net: u32, velocity: Vector<f32>) {
        let position = self.inventory.pickups.bodies.get(&net).map(|b| b.position);
        let live = self.inventory.throwables.projectiles.get(&net).filter(|live| live.flight.is_some());
        let Some((position, kind)) = position.zip(live.map(|live| live.kind)) else {
            return;
        };
        let Some(flight) = self.plan_flight(kind, position, velocity) else {
            return;
        };
        let data = self.flight_data(srv, &flight);
        self.set_physics_data(srv, net, data.as_slice());
        self.inventory.throwables.projectiles.get_mut(&net).unwrap().flight = Some(flight);
    }

    /// TrajectoryPhysics.UpdateTrajectory, then FlybyDetectorProjectile.Update.
    pub(super) fn update_flight(&mut self, srv: &mut Server, net: u32) {
        let live = self.inventory.throwables.projectiles.get_mut(&net);
        let Some((kind, mut flight)) = live.and_then(|live| Some((live.kind, live.flight.take()?))) else {
            return;
        };
        let now = self.inventory.throwables.time;
        let dt = (now - flight.last) as f32;
        flight.last = now;
        let position = self.advance_flight(&mut flight, now);
        if let Some(body) = self.inventory.pickups.bodies.get_mut(&net) {
            body.position = position;
        }
        if let Some(identity) = srv.identity_mut(net) {
            identity.position = position.into();
        }
        if flight.reached || flight.stopped {
            flight.destroy -= dt;
            if flight.destroy <= 0. {
                self.destroy_pickup(srv, net);
                return;
            }
        } else {
            flight.delay -= dt;
            self.flyby_hits(srv, net, kind, &mut flight, position);
            flight.previous = compress(self, position).0;
        }
        if let Some(live) = self.inventory.throwables.projectiles.get_mut(&net) {
            live.flight = Some(flight);
        }
    }

    fn advance_flight(&self, flight: &mut Flight, now: f64) -> Vector<f32> {
        let total = flight.end - flight.start;
        let elapsed = (now - flight.start).clamp(0., total);
        let share = elapsed / total;
        let (from, to) = (self.expand(&flight.from), self.expand(&flight.to));
        let fallen = (-f64::from(flight.vertical) * elapsed - f64::from(GRAVITY / 2.) * elapsed * elapsed) as f32;
        let mut position = from + (to - from) * share as f32;
        let y = from.y - fallen;
        position.y = y + (to.y - y) * share.powi(4) as f32;
        if share >= 1. {
            flight.reached = true;
        } else {
            let velocity = (to - from) / total as f32;
            flight.velocity = Vector::new(velocity.x, flight.vertical + GRAVITY * elapsed as f32, velocity.z);
        }
        position
    }

    /// Physics.OverlapCapsule over the segment flown since the last frame. It
    /// has no defined order, so prefab order picks the hitbox.
    fn flyby_hits(&mut self, srv: &mut Server, net: u32, kind: ItemType, flight: &mut Flight, position: Vector<f32>) {
        let Some(settings) = projectile(kind).and_then(|p| p.flyby.as_ref()) else {
            return;
        };
        let owner = self.inventory.throwables.projectiles[&net].owner.clone();
        let previous = self.expand(&flight.previous);
        let mut ids = self.hub_ids();
        ids.sort_unstable();
        for id in ids {
            if owner.hub == Some(id) && flight.delay > 0. || flight.hit.contains(&id) {
                continue;
            }
            let Some(center) = srv.identity(id).map(|i| Vector::from(i.position)) else {
                continue;
            };
            let Some(boxes) = self.hitboxes(id, center) else {
                continue;
            };
            let Some(&touched) = boxes.overlap_capsule(position, previous, settings.radius).first() else {
                continue;
            };
            let hitbox = boxes.kind(touched);
            flight.hit.push(id);
            let role = self.current_role(id).map_or(crate::roles::RoleTypeId::None, |r| r.role);
            if !settings.everyone && !self.role_damageable(owner.role, role) {
                continue;
            }
            match kind {
                ItemType::Snowball => self.snowball_hit(srv, net, id, hitbox, flight.velocity),
                ItemType::SpecialCoal => self.special_coal_hit(srv, id),
                _ => {}
            }
            srv.send_rpc(net, 0, function_hash(STOP_RPC), &[], RELIABLE, true);
            flight.stopped = true;
            return;
        }
    }

    /// SnowballProjectile.ServerProcessHit.
    fn snowball_hit(&mut self, srv: &mut Server, net: u32, id: u32, hitbox: Hitbox, velocity: Vector<f32>) {
        let owner = self.inventory.throwables.projectiles[&net].owner.clone();
        let serial = self.pickup(net).map_or(0, |p| p.info.serial);
        let head = matches!(hitbox, Hitbox::Headshot);
        let cooked = self.inventory.throwables.cooked.contains(&serial);
        let scale = if head { 2. } else { 1. } * if cooked { 2. } else { 1. };
        if head && cooked {
            srv.send_rpc(net, 0, function_hash(BONK_RPC), &[], RELIABLE, true);
        }
        self.enable_effect_for(id, SNOWED, 1, SNOWED_DURATION);
        let team = owner.hub.and_then(|hub| self.current_role(hub)).map(|r| r.role.team());
        if owner.is_set && team == Some(Team::Scps) {
            return;
        }
        let attacker = owner.hub;
        let handler = DamageHandler::new(Kind::Snowball { direction: velocity.into() }, DAMAGE * scale, owner);
        if self.deal_damage(srv, id, handler.clone()) && self.hitmarker_allowed(&handler, id) {
            if let Some(attacker) = attacker {
                self.sized_hitmarker(srv, attacker, scale, true);
            }
        }
    }

    /// Scp2536Projectile.ServerProcessHit: a human goes to the nearest SCP.
    fn special_coal_hit(&mut self, srv: &mut Server, id: u32) {
        if !self.current_role(id).is_some_and(|r| r.role.is_human()) {
            return;
        }
        let at = |id: u32| srv.identity(id).map(|i| Vector::from(i.position));
        let Some(position) = at(id) else {
            return;
        };
        let scp = |id: &u32| {
            self.movement.active(*id) && self.current_role(*id).is_some_and(|r| r.role.team() == Team::Scps)
        };
        let nearest = self
            .hub_ids()
            .into_iter()
            .filter(scp)
            .filter_map(at)
            .min_by(|a, b| (a - position).norm_squared().total_cmp(&(b - position).norm_squared()));
        if let Some(target) = nearest {
            self.override_position(srv, id, target.into());
            self.override_fpc_rotation(srv, id, [0.; 2]);
        }
    }

    /// SnowballItem.ProcessRequest, after the request was handled.
    pub(super) fn cook_snowball(&mut self, serial: u16, kind: ItemType, request: u8) {
        if kind != ItemType::Snowball {
            return;
        }
        let throwables = &mut self.inventory.throwables;
        match request {
            request::BEGIN => {
                throwables.cooking.insert(serial, throwables.time);
            }
            request::CANCEL => {
                throwables.cooking.remove(&serial);
            }
            request::WEAK | request::FULL
                if throwables.cooking.get(&serial).is_some_and(|start| throwables.time - start > COOKING_TIME) =>
            {
                throwables.cooked.insert(serial);
            }
            _ => {}
        }
    }

    /// SnowballItem.EquipUpdate: whether a full throw uses _cookedSettings.
    pub(super) fn throws_cooked(&self, start: Option<f64>) -> bool {
        start.is_some_and(|start| self.inventory.throwables.time - start > COOKING_TIME)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        inventory::throwables::tests::{confirm, tick},
        roles::RoleTypeId as Role,
        stats::StatId,
        test_support::Lobby,
    };

    /// A thrower and a target of the given roles facing each other two meters
    /// apart where the Class-D spawn.
    async fn duel(roles: [Role; 2]) -> (Lobby, u32, u32) {
        let mut l = Lobby::christmas(2, 1).await;
        let (a, b) = (l.players[0], l.players[1]);
        let (spawn, _) = l.world.layout.spawn(Role::ClassD).unwrap();
        for (id, role) in [a, b].into_iter().zip(roles) {
            l.set_role(id, role);
            l.server.identity_mut(id).unwrap().position = spawn;
        }
        l.server.identity_mut(b).unwrap().position[2] += 1.5;
        l.drain();
        (l, a, b)
    }
    fn throw(l: &mut Lobby, from: u32, to: u32, kind: ItemType, height: f32, serial: u16) -> u32 {
        let at = Vector::from(l.server.identity(from).unwrap().position) + Vector::y() * height;
        let goal = Vector::from(l.server.identity(to).unwrap().position) + Vector::y() * height;
        let info = crate::inventory::pickups::Info { kind, serial, weight: 0.5, flags: 0 };
        let asset = projectile(kind).unwrap().asset;
        let spawned = l.world.spawn_pickup_prefab(&mut l.server, asset, info, at.into(), [0., 0., 0., 1.], |_| {});
        let net = spawned.unwrap();
        let owner = l.world.footprint(from);
        l.world.set_projectile_owner(net, owner);
        l.world.launch(&l.server, net, (goal - at).normalize() * 15. + Vector::y());
        net
    }
    fn health(l: &Lobby, id: u32) -> f32 {
        l.world.stats(id).unwrap().cur(StatId::Health)
    }

    #[test]
    fn rpc_hashes_match_the_build() {
        assert_eq!(function_hash(STOP_RPC), 646104935i32 as u16);
        assert_eq!(function_hash(BONK_RPC), -925982122i32 as u16);
    }

    #[tokio::test]
    async fn the_flight_is_synchronized_and_ends_on_the_floor() {
        let (mut l, a, b) = duel([Role::ClassD, Role::NtfPrivate]).await;
        let floor = l.server.identity(a).unwrap().position[1] - 0.96;
        let net = throw(&mut l, a, b, ItemType::Coal, 0.6, 700);
        let flight = l.world.inventory.throwables.projectiles[&net].flight.clone().unwrap();
        // Two doubles, two positions and the vertical velocity.
        let data = l.world.flight_data(&l.server, &flight);
        assert_eq!(data.as_slice().len(), 8 + 8 + 7 + 7 + 4);
        assert_eq!(data.as_slice()[30..], 1f32.to_le_bytes());
        // Without a player in the way it falls until something stops it.
        l.server.identity_mut(b).unwrap().position[1] += 50.;
        l.server.identity_mut(a).unwrap().position[1] += 50.;
        let end = l.world.expand(&flight.to);
        assert!(end.y > floor - 0.2, "{end:?} {floor}");
        tick(&mut l, (flight.end - flight.start) as f32 + 0.1);
        let live = l.world.inventory.throwables.projectiles[&net].flight.as_ref().unwrap();
        assert!(live.reached && !live.stopped);
        assert!((l.world.inventory.pickups.bodies[&net].position - end).norm() < 0.01);
        // CoalProjectile._destroyTime.
        tick(&mut l, 2.7);
        assert!(l.world.pickup(net).is_some());
        tick(&mut l, 0.4);
        assert!(l.world.pickup(net).is_none());
    }

    #[tokio::test]
    async fn snowballs_hurt_enemies_and_cover_them_in_snow() {
        let (mut l, a, b) = duel([Role::ClassD, Role::NtfPrivate]).await;
        let full = health(&l, b);
        let net = throw(&mut l, a, b, ItemType::Snowball, 0., 700);
        tick(&mut l, 0.3);
        assert_eq!(full - health(&l, b), DAMAGE);
        assert_eq!(l.world.effect(b, SNOWED), 1);
        assert!(!l.outgoing(a, "Hitmarker+HitmarkerMessage").is_empty());
        assert!(l.world.inventory.throwables.projectiles[&net].flight.as_ref().unwrap().stopped);
        // A cooked one to the head does four times the damage.
        l.world.inventory.throwables.cooked.insert(701);
        throw(&mut l, a, b, ItemType::Snowball, 0.75, 701);
        tick(&mut l, 0.3);
        assert_eq!(full - health(&l, b), DAMAGE * 5.);
        // SCPs only cover their target in snow.
        let (mut l, a, b) = duel([Role::Scp0492, Role::NtfPrivate]).await;
        let full = health(&l, b);
        throw(&mut l, a, b, ItemType::Snowball, 0., 700);
        tick(&mut l, 0.3);
        assert_eq!((health(&l, b), l.world.effect(b, SNOWED)), (full, 1));
        // Snowballs follow the friendly fire setting, coal hits everyone.
        let (mut l, a, b) = duel([Role::ClassD, Role::ClassD]).await;
        let ball = throw(&mut l, a, b, ItemType::Snowball, 0., 700);
        let coal = throw(&mut l, a, b, ItemType::Coal, 0., 701);
        tick(&mut l, 0.2);
        let stopped = |net| l.world.inventory.throwables.projectiles[&net].flight.as_ref().unwrap().stopped;
        assert_eq!((stopped(ball), stopped(coal), l.world.effect(b, SNOWED)), (false, true, 0));
    }

    #[tokio::test]
    async fn special_coal_sends_humans_to_the_nearest_scp() {
        let mut l = Lobby::christmas(3, 1).await;
        let [a, b, scp] = l.players[..] else { unreachable!() };
        let (spawn, _) = l.world.layout.spawn(Role::ClassD).unwrap();
        for (id, role) in [(a, Role::ClassD), (b, Role::ClassD), (scp, Role::Scp173)] {
            l.set_role(id, role);
            l.server.identity_mut(id).unwrap().position = spawn;
        }
        l.server.identity_mut(b).unwrap().position[2] += 1.5;
        let (lair, _) = l.world.layout.spawn(Role::Scp173).unwrap();
        l.server.identity_mut(scp).unwrap().position = lair;
        throw(&mut l, a, b, ItemType::SpecialCoal, 0., 700);
        tick(&mut l, 0.3);
        let at = l.server.identity(b).unwrap().position;
        assert!((Vector::from(at) - Vector::from(lair)).norm() < 0.1, "{at:?} {lair:?}");
    }

    #[tokio::test]
    async fn holding_a_snowball_for_four_seconds_packs_it() {
        for (wait, cooked, force) in [(1., false, 15f32), (4.2, true, 30.)] {
            let (mut l, a, _) = duel([Role::ClassD, Role::Spectator]).await;
            let serial = l.world.server_add_item(&mut l.server, a, ItemType::Snowball).unwrap();
            l.world.cmd_select_item(&mut l.server, a, serial);
            let mut request = confirm(&l, a, serial, request::BEGIN);
            l.world.receive_throwable(&mut l.server, a, request);
            tick(&mut l, wait);
            request.kind = request::FULL;
            l.world.receive_throwable(&mut l.server, a, request);
            assert_eq!(l.world.inventory.throwables.cooked.contains(&serial), cooked);
            let live = l.world.inventory.throwables.projectiles.values().next().unwrap();
            let flight = live.flight.as_ref().unwrap();
            // GetCameraVector raises a level throw by the upward factor.
            let upwards = if cooked { 0.07 } else { 0.2 };
            assert!((flight.vertical - force * upwards).abs() < 0.3, "{}", flight.vertical);
            assert_eq!(l.world.inventory.pickups.bodies.values().filter(|b| b.kinematic).count(), 1);
        }
    }
}
