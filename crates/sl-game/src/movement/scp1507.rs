//! SCP-1507 and its Alpha, SCP-049, NTF and CI variants: the swarm, the peck,
//! the vocalization and the revival of fallen flamingos.
use super::{ripples::FLAMINGO_STEP, visibility::flamingo, World};
use crate::{
    damage::{DamageHandler, Kind},
    inventory::effects::index::CONCUSSED,
    layout::{doors, geometry::{ATTACK, INTERACTABLE}},
    roles::{is_enemy, PlayerRoleManager, RoleChangeReason, RoleTypeId as Role, SpawnPoint, Team},
    stats::StatId,
    subroutines::{AbilityCooldown, Recipients, TolerantAbilityCooldown},
    templates::evaluate,
};
use rapier3d::{na::UnitQuaternion, prelude::Vector};
use sl_core::Server;
use sl_mirror::NetworkReader;

const SWARM: &str = "Scp1507SwarmAbility";
const HOSTILE_VISION: &str = "Scp1507HostileVision";
const ATTACK_ABILITY: &str = "Scp1507AttackAbility";
const PECK_AUDIO: &str = "Scp1507PeckAudio";
const VOCALIZE: &str = "Scp1507VocalizeAbility";
pub(super) const INDICATORS: &str = "Scp1507Indicators";

/// Scp1507SwarmAbility constants.
const COMBAT_COOLDOWN: f32 = 0.7;
const SWARM_RANGE_SQR: f32 = 56.25;
const REGEN_RATE: f32 = 1.;
const ADJUST_SPEED: f32 = 0.6;
/// Scp1507MovementModule.SpeedPerSwarmAlly and the SpeedBoost limit.
const SPEED_PER_ALLY: f32 = 0.2;
const MAX_SPEED_BOOST: f32 = 1.4;
/// Scp1507AttackAbility.
const DETECTION_OFFSET: f32 = 0.5;
const DETECTION_RADIUS: f32 = 0.7;
const SCP_DAMAGE_MULTIPLIER: f32 = 2.;
const DOOR_DISTANCE: f32 = 1.728;
const DOOR_DAMAGE: f32 = 20.;
const PECK_COOLDOWN: f64 = 0.6f32 as f64;
/// Scp1507VocalizeAbility.
const VOCALIZE_COOLDOWN: f64 = 5.;
const CONCUSSION_DURATION: f32 = 2.;
const CONCUSSION_RANGE_SQR: f32 = 9.;
/// Scp1507Ragdoll.
const REVIVAL_MAX_TIME: f64 = 12.;
const REVIVE_RANGE_SQR: f32 = 15.;
const REVIVE_PROGRESS: f32 = 1. / 12.;
const ALPHA_BOOST: f32 = 2.;

/// `_damage`: only the Alpha prefab differs.
fn peck_damage(role: Role) -> f32 {
    if role == Role::AlphaFlamingo { 25. } else { 20. }
}

/// The per-role subroutine state.
#[derive(Default)]
pub(super) struct Flamingo {
    flock: u8,
    multiplier: f32,
    regen_cooldown: f32,
    nearby: Vec<u32>,
    peck: TolerantAbilityCooldown,
    triggered: bool,
    /// AttackResult.
    result: u8,
    attacked_door: bool,
    vocalize: AbilityCooldown,
    model: Model,
}

/// Scp1507Model: the bird stands still until the hub leaves it behind, then
/// hops after it. The hitboxes follow the model.
struct Model {
    /// _prevRelPosition and _prevRelRotation.
    from: SpawnPoint,
    progress: f32,
    last: f64,
    /// The model relative to the hub, its world rotation and UpdateHitboxes.
    offset: Vector<f32>,
    rotation: Option<UnitQuaternion<f32>>,
    size: f32,
}
impl Default for Model {
    fn default() -> Self {
        Self {
            from: SpawnPoint { waypoint: 0, relative: [0.; 3], yaw: 0. },
            progress: 0.,
            last: 0.,
            offset: Vector::zeros(),
            rotation: None,
            size: 1.,
        }
    }
}

/// Scp1507Model serialized fields, equal in the five variants.
const MIN_POS_DIFF: f32 = 0.5;
const MIN_ANGULAR_DIFF: f32 = 15.;
const RELOCATION_SPEED: f32 = 5.;

fn curve<const N: usize>(keys: [(f32, f32, f32); N], t: f32) -> f32 {
    let keys = keys.map(|(t, v, slope)| {
        let slope = slope.is_finite().then_some(slope);
        (t, v, slope, slope)
    });
    evaluate(&keys, t)
}
/// _relocationLerpOverProgress.
fn relocation_lerp(t: f32) -> f32 {
    curve([(0., 0., 0.018382078), (0.7, 1., 0.038225867)], t)
}
/// _relocationHeightAnim.
fn relocation_height(t: f32) -> f32 {
    curve([(0., 0., 0.2527891), (0.39558667, 0.1, 0.043669708), (1., 0., -0.1654497)], t)
}
/// _hitboxesSizeMultiplierOverTime.
fn hitbox_size(t: f32) -> f32 {
    const INF: f32 = f32::INFINITY;
    curve([(0., 1., INF), (0.01, 2., INF), (0.3, 2., -1.3044038), (1., 1., -0.12117885)], t)
}

impl World {
    /// Scp1507Model.LateUpdate.
    pub(super) fn update_flamingo_model(&mut self, srv: &mut Server, id: u32, dt: f32) {
        let Some(hub) = srv.identity(id).map(|i| Vector::from(i.position)) else {
            return;
        };
        let Some(motor) = self.movement.motors.get(&id) else {
            return;
        };
        let (yaw, grounded) = (motor.yaw(&self.layout), motor.grounded);
        let Some(f) = self.movement.flamingos.get_mut(&id) else {
            return;
        };
        let m = &mut f.model;
        m.size = hitbox_size((srv.local_time() - m.last) as f32);
        let turn = |yaw: f32| UnitQuaternion::from_axis_angle(&Vector::y_axis(), yaw.to_radians());
        let old = self.layout.absolute(m.from.waypoint, m.from.relative).unwrap_or(m.from.relative);
        let old = Vector::from(old);
        let old_rotation = turn(self.layout.world_yaw(m.from.waypoint, m.from.yaw));
        let rotation = turn(yaw);
        if grounded
            && m.progress <= 0.
            && old_rotation.angle_to(&rotation).to_degrees() <= MIN_ANGULAR_DIFF
            && (old - hub).norm() <= MIN_POS_DIFF
        {
            m.offset = Vector::new(old.x - hub.x, 0., old.z - hub.z);
            m.rotation = Some(old_rotation);
            return;
        }
        m.progress = (m.progress + dt * RELOCATION_SPEED).min(1.);
        let t = relocation_lerp(m.progress).clamp(0., 1.);
        let height = Vector::y() * relocation_height(m.progress);
        m.offset = old.lerp(&(hub + height), t) - hub;
        m.rotation = Some(old_rotation.nlerp(&rotation, t));
        if m.progress < 1. || !grounded {
            return;
        }
        if let Some(point) = self.layout.relative(hub.into(), yaw) {
            m.from = SpawnPoint { yaw: self.layout.relative_yaw(point.waypoint, yaw), ..point };
        }
        m.progress = 0.;
        m.last = srv.local_time();
        self.footstep_played(srv, id, FLAMINGO_STEP, false);
    }

    /// The model of a flamingo: its offset from the hub, its rotation and the
    /// size of its hitboxes.
    pub(super) fn flamingo_model(&self, id: u32) -> Option<(Vector<f32>, UnitQuaternion<f32>, f32)> {
        let m = &self.movement.flamingos.get(&id)?.model;
        Some((m.offset, m.rotation?, m.size))
    }

    pub(crate) fn scp1507_role_change(&mut self, id: u32, role: Role) {
        self.movement.flamingos.remove(&id);
        if flamingo(role) {
            self.movement.flamingos.insert(id, Default::default());
            self.movement.skin_indicators.insert(id, Default::default());
        }
    }

    /// Scp1507SwarmAbility.OnPlayerDamaged for the victim and the attacker.
    pub(crate) fn scp1507_damaged(&mut self, victim: u32, attacker: Option<u32>) {
        for id in std::iter::once(victim).chain(attacker) {
            if let Some(f) = self.movement.flamingos.get_mut(&id) {
                f.regen_cooldown = COMBAT_COOLDOWN;
            }
        }
    }

    /// Scp1507SwarmAbility.Update, Scp1507MovementModule.UpdateMovement and
    /// Scp1507Indicators.Update.
    pub(super) fn tick_1507(&mut self, srv: &mut Server, id: u32, dt: f32, ids: &[u32]) {
        let (Some(team), Some(at)) = (
            self.current_role(id).map(|r| r.role.team()),
            srv.identity(id).map(|i| Vector::from(i.position)),
        ) else {
            return;
        };
        let Some(f) = self.movement.flamingos.get_mut(&id) else {
            return;
        };
        let step = ADJUST_SPEED * dt;
        f.multiplier += (f32::from(f.flock) - f.multiplier).clamp(-step, step);
        let mut nearby = std::mem::take(&mut f.nearby);
        nearby.clear();
        nearby.extend(ids.iter().copied().filter(|&other| {
            self.movement.flamingos.contains_key(&other)
                && self.current_role(other).is_some_and(|r| r.role.team() == team)
                && srv
                    .identity(other)
                    .is_some_and(|i| (Vector::from(i.position) - at).norm_squared() <= SWARM_RANGE_SQR)
        }));
        self.movement.flamingos.get_mut(&id).unwrap().nearby = nearby;
        // The flock also holds everyone near a nearby flamingo.
        let nearby = &self.movement.flamingos[&id].nearby;
        let flock = ids
            .iter()
            .filter(|&other| {
                nearby.iter().any(|n| {
                    n == other || self.movement.flamingos.get(n).is_some_and(|f| f.nearby.contains(other))
                })
            })
            .count()
            .saturating_sub(1) as u8;
        let f = self.movement.flamingos.get_mut(&id).unwrap();
        let changed = f.flock != flock;
        f.flock = flock;
        let heal = if f.regen_cooldown >= COMBAT_COOLDOWN {
            f.regen_cooldown -= dt;
            0.
        } else {
            f.multiplier * REGEN_RATE * dt
        };
        if changed {
            self.sync_1507(srv, id, SWARM, Recipients::Ready);
        }
        if heal > 0. && self.stats(id).is_some_and(|s| s.cur(StatId::Health) < s.max(StatId::Health)) {
            self.stats_mut(id).heal(heal);
        }
        if let Some(m) = self.movement.motors.get_mut(&id) {
            // Crouching, walking and sprinting share MovementSpeed.
            let speed = m.settings.speeds[2] + (f32::from(flock) * SPEED_PER_ALLY).min(MAX_SPEED_BOOST);
            for state in [0, 2, 3] {
                m.speeds[state] = speed;
            }
        }
        self.update_body_indicators(srv, id);
    }

    fn sync_1507(&self, srv: &mut Server, id: u32, class: &str, to: Recipients) {
        let Some(f) = self.movement.flamingos.get(&id) else {
            return;
        };
        let position = srv.identity(id).map_or([0.; 3], |i| i.position);
        self.server_send_rpc(srv, id, class, to, |w| match class {
            SWARM => w.write_u8(f.flock),
            ATTACK_ABILITY if !f.triggered => w.write_u8(f.result),
            PECK_AUDIO => w.write_bool(f.attacked_door),
            VOCALIZE => {
                f.vocalize.write(w);
                self.write_relative_position(w, position);
            }
            _ => {}
        });
    }

    pub(super) fn disclose_1507(&self, srv: &mut Server, id: u32, class: &str, to: Recipients) {
        match class {
            INDICATORS => self.sync_skin_indicators(srv, id, to),
            SWARM | HOSTILE_VISION | ATTACK_ABILITY | PECK_AUDIO | VOCALIZE => self.sync_1507(srv, id, class, to),
            _ => {}
        }
    }

    pub(crate) fn scp1507_input(&mut self, srv: &mut Server, id: u32, class: &str, r: &mut NetworkReader<'_>) {
        match class {
            ATTACK_ABILITY => self.peck(srv, id, r),
            _ => self.vocalize(srv, id),
        }
    }

    /// Scp1507AttackAbility through ScpAttackAbilityBase.ServerProcessCmd.
    fn peck(&mut self, srv: &mut Server, id: u32, r: &mut NetworkReader<'_>) {
        let Some(role) = self.current_role(id).map(|r| r.role) else {
            return;
        };
        let Some(f) = self.movement.flamingos.get_mut(&id) else {
            return;
        };
        let Ok(wp) = r.read_u8() else { return };
        if wp == 0 {
            f.triggered = true;
            self.sync_1507(srv, id, ATTACK_ABILITY, Recipients::Ready);
            return;
        }
        let now = srv.local_time();
        if !f.peck.tolerant_is_ready(now) {
            return;
        }
        let Some(attack) = self.read_melee(srv, id, r, wp, true) else {
            return;
        };
        let mut best = None;
        for other in self.hub_ids() {
            if other == id || !self.current_role(other).is_some_and(|r| is_enemy(role.team(), r.role.team())) {
                continue;
            }
            let Some(score) = attack.score(self, srv, other, DETECTION_OFFSET, DETECTION_RADIUS) else {
                continue;
            };
            if best.is_none_or(|(prev, _)| score >= prev) {
                best = Some((score, other));
            }
        }
        let mut result =
            attack.strike_windows(self, srv, id, DETECTION_OFFSET, DETECTION_RADIUS, peck_damage(role));
        if let Some((_, target)) = best {
            let scp = self.current_role(target).is_some_and(|r| r.role.team() == Team::Scps);
            let damage = peck_damage(role) * if scp { SCP_DAMAGE_MULTIPLIER } else { 1. };
            let h = DamageHandler::new(Kind::Scp1507, damage, self.footprint(id));
            result |= if !self.deal_damage(srv, target, h) {
                8
            } else if self.is_dead(target) {
                6
            } else {
                2
            };
        } else if result == 0 {
            let door = self.peck_door(srv, id, attack.camera, attack.rotation * Vector::z());
            self.movement.flamingos.get_mut(&id).unwrap().attacked_door = door;
            self.sync_1507(srv, id, PECK_AUDIO, Recipients::Ready);
        }
        let Some(f) = self.movement.flamingos.get_mut(&id) else {
            return;
        };
        f.triggered = false;
        f.result = result;
        f.peck.trigger(now, PECK_COOLDOWN);
        self.sync_1507(srv, id, ATTACK_ABILITY, Recipients::Ready);
    }

    /// Scp1507AttackAbility.TryAttackDoor.
    fn peck_door(&mut self, srv: &mut Server, id: u32, camera: Vector<f32>, forward: Vector<f32>) -> bool {
        let ray = self
            .layout
            .scene
            .raycast_hit(camera.into(), forward * DOOR_DISTANCE, ATTACK | INTERACTABLE);
        let Some(door) = ray.and_then(|hit| self.door_of(hit.collider)) else {
            return false;
        };
        if self.doors.list[door].vars.target {
            return false;
        }
        if self.damage_door(srv, door, DOOR_DAMAGE, doors::damage::SCP_096, Some(id)) {
            self.sized_hitmarker(srv, id, DOOR_DAMAGE, true);
            return true;
        }
        let mode = doors::lock_mode(self.doors.list[door].vars.locks);
        if self.doors.allow_interacting(door) && mode & doors::mode::CAN_OPEN != 0 {
            self.door_set_target(door, true);
            return true;
        }
        false
    }

    /// Scp1507VocalizeAbility.ServerProcessCmd and ServerScream.
    fn vocalize(&mut self, srv: &mut Server, id: u32) {
        let now = srv.local_time();
        let (Some(role), Some(at)) = (
            self.current_role(id).map(|r| r.role),
            srv.identity(id).map(|i| Vector::from(i.position)),
        ) else {
            return;
        };
        let Some(f) = self.movement.flamingos.get_mut(&id).filter(|f| f.vocalize.is_ready(now)) else {
            return;
        };
        f.vocalize.trigger(now, VOCALIZE_COOLDOWN);
        for other in self.hub_ids() {
            let enemy = self.current_role(other).is_some_and(|r| is_enemy(role.team(), r.role.team()));
            let near = srv
                .identity(other)
                .is_some_and(|i| (Vector::from(i.position) - at).norm_squared() <= CONCUSSION_RANGE_SQR);
            if enemy && near && self.movement.active(other) {
                self.add_effect_duration(other, CONCUSSED, 1, CONCUSSION_DURATION);
            }
        }
        self.revive_flamingos(srv, id, role, at);
        self.sync_1507(srv, id, VOCALIZE, Recipients::Ready);
    }

    /// Scp1507Ragdoll.ValidateRevive.
    pub(super) fn can_revive_flamingo(&self, vocalizer: u32, net: u32, now: f64) -> bool {
        let Some(body) = self.deaths.ragdolls.get(&net) else {
            return false;
        };
        self.flamingo_revival(net)
            .is_some_and(|r| !r.already_revived && now - r.last_reset <= REVIVAL_MAX_TIME)
            && self.current_role(vocalizer).is_some_and(|r| r.role.team() == body.role.team())
            && self.current_role(body.hub).is_some_and(|r| r.role == Role::Spectator)
    }

    /// Scp1507Ragdoll.OnVocalize: any gib or the start position in range.
    fn revive_flamingos(&mut self, srv: &mut Server, id: u32, role: Role, at: Vector<f32>) {
        let now = srv.local_time();
        let mut bodies: Vec<u32> = self
            .deaths
            .ragdolls
            .iter()
            .filter(|(&net, b)| {
                // The C# comparison includes the range itself.
                self.deaths.rigs.near(net, at, REVIVE_RANGE_SQR.next_up()).is_some() || self.layout
                    .absolute(b.point.waypoint, b.point.relative)
                    .is_some_and(|p| (Vector::from(p) - at).norm_squared() <= REVIVE_RANGE_SQR)
            })
            .map(|(&net, _)| net)
            .collect();
        bodies.sort_unstable();
        for net in bodies {
            // An earlier body may have just revived the owner of this one.
            if !self.can_revive_flamingo(id, net, now) {
                continue;
            }
            let boost = if role == Role::AlphaFlamingo { ALPHA_BOOST } else { 1. };
            if self.add_revival_progress(net, REVIVE_PROGRESS * boost, now) >= 1. {
                let body = &self.deaths.ragdolls[&net];
                let (owner, role) = (body.hub, body.role);
                let new = PlayerRoleManager { role, reason: RoleChangeReason::Revived, ..Default::default() };
                self.server_set_role(srv, owner, new);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        damage::SPAWN_PROTECTED,
        subroutines::{Received, MESSAGE},
        test_support::Lobby,
    };

    async fn flock(roles: &[Role]) -> Lobby {
        let mut l = Lobby::new(roles.len(), Default::default()).await;
        l.world.holiday = crate::Holiday::Christmas;
        for (i, &role) in roles.iter().enumerate() {
            let id = l.players[i];
            l.set_role(id, role);
            l.world.server_set_effect(id, SPAWN_PROTECTED, 0);
        }
        let at = l.server.identity(l.players[0]).unwrap().position;
        for id in l.players.clone() {
            l.server.identity_mut(id).unwrap().position = at;
        }
        l
    }
    fn command(l: &mut Lobby, id: u32, class: &str, payload: Vec<u8>) {
        let role = l.world.current_role(id).unwrap().role;
        let index = l.world.subroutine_index(role, class).unwrap();
        let msg = Received { index, target: 0, role: role as i8, payload };
        l.world.process_subroutine(&mut l.server, id, msg);
    }
    fn frames(l: &mut Lobby, viewer: u32, class: &str) -> Vec<Vec<u8>> {
        let index = l.world.subroutine_index(Role::AlphaFlamingo, class).unwrap();
        l.outgoing(viewer, MESSAGE)
            .into_iter()
            .filter(|f| f[2] == index)
            .map(|f| f[6..6 + usize::from(f[5])].to_vec())
            .collect()
    }

    #[tokio::test]
    async fn a_flamingo_hops_after_its_hub_and_scp939_hears_it() {
        let mut l = flock(&[Role::Flamingo, Role::Scp939]).await;
        let [bird, dog] = l.players[..] else { unreachable!() };
        l.server.begin_frame();
        let hop = |l: &mut Lobby| {
            l.world.movement.motors.get_mut(&bird).unwrap().grounded = true;
            l.world.update_flamingo_model(&mut l.server, bird, 0.05);
            l.outgoing(dog, MESSAGE).len()
        };
        // Setup leaves the last position at the origin, so the first hop is due.
        l.drain();
        assert_eq!([0; 4].map(|_| hop(&mut l)), [0, 0, 0, 1]);
        assert!(l.world.visibility_links(dog, bird).last_footstep.is_none());
        let place = |l: &mut Lobby, x: f32| l.server.identity_mut(bird).unwrap().position[0] += x;
        // Short moves leave the model where it stands.
        place(&mut l, 0.4);
        assert_eq!([0; 4].map(|_| hop(&mut l)), [0; 4]);
        let (offset, _, _) = l.world.flamingo_model(bird).unwrap();
        assert!((offset.x + 0.4).abs() < 0.01 && offset.y == 0.);
        place(&mut l, 0.4);
        assert_eq!([0; 2].map(|_| hop(&mut l)), [0; 2]);
        let (offset, _, _) = l.world.flamingo_model(bird).unwrap();
        assert!(offset.x > -0.4 && offset.x < 0. && offset.y > 0.05);
        assert_eq!([0; 2].map(|_| hop(&mut l)), [0, 1]);
        // A turn beyond 15 degrees also moves the feet.
        l.world.movement.motors.get_mut(&bird).unwrap().look[0] ^= 1 << 13;
        assert_eq!([0; 4].map(|_| hop(&mut l)), [0, 0, 0, 1]);
    }

    #[tokio::test]
    async fn a_hop_doubles_the_flamingo_hitboxes_for_a_moment() {
        assert_eq!([-1., 0.005, 0.1, 5.].map(hitbox_size), [1., 1., 2., 1.]);
        let mut l = flock(&[Role::Flamingo]).await;
        let bird = l.players[0];
        let at = Vector::new(10., 5., 10.);
        l.world.update_flamingo_model(&mut l.server, bird, 0.);
        l.world.movement.flamingos.get_mut(&bird).unwrap().model.offset = Vector::zeros();
        let mut hit = |size: f32, x: f32| {
            l.world.movement.flamingos.get_mut(&bird).unwrap().model.size = size;
            let posed = l.world.hitboxes(bird, at).unwrap();
            !posed.overlap_sphere(posed.center(0) + Vector::x() * x, 0.01).is_empty()
        };
        let edge = |hit: &mut dyn FnMut(f32) -> bool| (0..200).rev().map(|i| i as f32 * 0.01).find(|&x| hit(x)).unwrap();
        let normal = edge(&mut |x| hit(1., x));
        let grown = edge(&mut |x| hit(2., x));
        assert!(grown > normal + 0.03, "{normal} {grown}");
    }

    #[tokio::test]
    async fn the_swarm_speeds_up_and_heals_its_members() {
        let mut l = flock(&[Role::AlphaFlamingo, Role::Flamingo, Role::Flamingo, Role::NtfFlamingo]).await;
        let [a, b, c, d] = l.players[..] else { unreachable!() };
        let ids = l.players.clone();
        // C is only near B, which still makes it part of A's flock.
        l.server.identity_mut(b).unwrap().position[0] += 5.;
        l.server.identity_mut(c).unwrap().position[0] += 10.;
        for _ in 0..2 {
            for &id in &ids {
                l.world.tick_1507(&mut l.server, id, 0.1, &ids);
            }
        }
        assert_eq!(l.world.movement.flamingos[&a].flock, 2);
        assert_eq!(l.world.movement.flamingos[&d].flock, 0);
        assert!(frames(&mut l, d, SWARM).contains(&vec![2]));
        assert!((l.world.movement.motors[&a].speeds[2] - 6.2).abs() < 1e-5);

        l.world.stats_mut(a).set(StatId::Health, 100., 0.);
        l.world.scp1507_damaged(a, None);
        l.world.tick_1507(&mut l.server, a, 0.1, &ids);
        assert_eq!(l.world.stats(a).unwrap().cur(StatId::Health), 100.);
        for _ in 0..40 {
            l.world.tick_1507(&mut l.server, a, 0.1, &ids);
        }
        assert_eq!(l.world.movement.flamingos[&a].multiplier, 2.);
        let before = l.world.stats(a).unwrap().cur(StatId::Health);
        l.world.tick_1507(&mut l.server, a, 0.1, &ids);
        assert!((l.world.stats(a).unwrap().cur(StatId::Health) - before - 0.2).abs() < 1e-3);
    }

    #[tokio::test]
    async fn pecks_hit_one_enemy_and_misses_play_audio() {
        let mut l = flock(&[Role::AlphaFlamingo, Role::Scientist]).await;
        let (a, b) = (l.players[0], l.players[1]);
        l.server.identity_mut(b).unwrap().position[2] += 0.8;
        l.drain();
        command(&mut l, a, ATTACK_ABILITY, vec![0]);
        assert_eq!(frames(&mut l, b, ATTACK_ABILITY), [Vec::<u8>::new()]);
        let mut w = sl_mirror::NetworkWriter::new();
        l.world.write_relative_position(&mut w, l.server.identity(a).unwrap().position);
        w.write_bytes(&[0, 0, 0, 127]);
        let attack = w.as_slice().to_vec();
        command(&mut l, a, ATTACK_ABILITY, attack.clone());
        assert_eq!(l.world.stats(b).unwrap().cur(StatId::Health), 75.);
        assert_eq!(frames(&mut l, b, ATTACK_ABILITY), [vec![2]]);
        // Still cooling down.
        command(&mut l, a, ATTACK_ABILITY, attack.clone());
        assert_eq!(l.world.stats(b).unwrap().cur(StatId::Health), 75.);
        l.world.movement.flamingos.get_mut(&a).unwrap().peck = Default::default();
        l.server.identity_mut(b).unwrap().position[2] += 20.;
        l.drain();
        command(&mut l, a, ATTACK_ABILITY, attack);
        assert_eq!(frames(&mut l, b, PECK_AUDIO), [vec![0]]);
    }

    #[tokio::test]
    async fn vocalizing_concusses_enemies_and_revives_the_fallen() {
        let mut l = flock(&[Role::AlphaFlamingo, Role::Flamingo, Role::Scientist]).await;
        let [a, b, c] = l.players[..] else { unreachable!() };
        let kill = |l: &mut Lobby| {
            l.world.server_set_effect(b, SPAWN_PROTECTED, 0);
            let h = DamageHandler::new(Kind::Scp1507, 1000., l.world.footprint(c));
            assert!(l.world.deal_damage(&mut l.server, b, h));
            let owned = l.world.deaths.ragdolls.iter().filter(|(_, r)| r.hub == b);
            *owned.map(|(net, _)| net).max().unwrap()
        };
        let net = kill(&mut l);
        let now = l.server.local_time();
        assert!(l.world.can_revive_flamingo(a, net, now));
        assert!(!l.world.can_revive_flamingo(c, net, now));
        assert!(!l.world.can_revive_flamingo(a, net, now + 12.1));
        // The body shows up in the indicators after 0.16 s.
        l.world.deaths.ragdolls.get_mut(&net).unwrap().creation = -1.;
        l.drain();
        l.world.update_body_indicators(&mut l.server, a);
        let mut add = vec![1];
        add.extend(net.to_le_bytes());
        assert_eq!(frames(&mut l, a, INDICATORS), [add]);

        command(&mut l, a, VOCALIZE, vec![]);
        assert_eq!(l.world.effect(c, CONCUSSED), 1);
        assert_eq!(frames(&mut l, c, VOCALIZE).len(), 1);
        let progress = l.world.flamingo_revival(net).unwrap().progress;
        assert!((progress - 1. / 6.).abs() < 1e-6);
        // Cooldown.
        command(&mut l, a, VOCALIZE, vec![]);
        assert_eq!(l.world.flamingo_revival(net).unwrap().progress, progress);
        // The sixth scream may still round below one.
        for _ in 0..6 {
            l.world.movement.flamingos.get_mut(&a).unwrap().vocalize = Default::default();
            command(&mut l, a, VOCALIZE, vec![]);
        }
        let revived = *l.world.current_role(b).unwrap();
        assert_eq!((revived.role, revived.reason), (Role::Flamingo, RoleChangeReason::Revived));
        assert_eq!(l.world.stats(b).unwrap().max(StatId::Health), 150.);

        // A revived flamingo can't be revived again.
        let second = kill(&mut l);
        assert_ne!(second, net);
        assert!(l.world.flamingo_revival(second).unwrap().already_revived);
        assert!(!l.world.can_revive_flamingo(a, second, now));
    }
}
