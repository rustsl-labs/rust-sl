//! SCP-939 ripples: the server halves of the RippleTriggerBase subroutines
//! and the AnimatedCharacterModel footsteps that feed them.
//!
//! Only FootstepRippleTrigger, SurfaceRippleTrigger (with DoorRippleTrigger's
//! server branch) and PickupRippleTrigger send RPCs. RipplePlayer itself and
//! the AudioLog, Grenade, Generator, HeldItem, SpawnableRipples, Tesla and
//! VoiceChat triggers only run where `IsLocalOrSpectated` holds, so a
//! dedicated server never executes them. FirearmRippleTrigger listens to
//! AudioModule.OnSoundPlayed, which a dedicated server raises only for
//! viewmodels it never has, so its RPC is never sent either (and
//! Scp939VisibilityController._lastShotSound stays empty).
use crate::HashMap;
use super::{Role, World};
use crate::{
    inventory::{effects::index::INVISIBLE, ItemType},
    roles::{is_enemy, Team},
    templates::{evaluate, Curve},
};
use sl_core::Server;
use sl_mirror::NetworkWriter;
use std::collections::VecDeque;

const FOOTSTEP: &str = "FootstepRippleTrigger";
const SURFACE: &str = "SurfaceRippleTrigger";
const PICKUP: &str = "PickupRippleTrigger";

// SurfaceRippleTrigger.
const TIME_BETWEEN_SURFACE_RIPPLES: f64 = 10.;
const NATURAL_RIPPLE_COOLDOWN: f64 = 20.;
// PickupRippleTrigger: MinVelSqr, SoundRangeMin, SoundRangeKg, RateLimiter(0, 8, 0.2).
const MIN_VEL_SQR: f32 = 8.5;
const SOUND_RANGE_MIN: f32 = 4.;
const SOUND_RANGE_KG: f32 = 0.75;
const RATE_INPUTS: usize = 8;
const RATE_WINDOW: f64 = 0.2;
// DoorRippleTrigger.PosOffset.
const DOOR_OFFSET: f32 = 1.25;
// AnimatedCharacterModel (every human model shares the walk layer and timings).
const FOOTSTEP_TIMES: [f32; 2] = [0.25, 0.75];
const SPAWN_GROUNDED_SUPPRESSION: f32 = 0.3;
const SILENT_VELOCITY_MULTIPLIER: f32 = 0.7;
const SPRINTING_LOUDNESS_MULTIPLIER: f32 = 2.;
/// The Movement layer of "Human Animator Main": a freeform directional blend
/// tree over Strafe and Forward. Clip length times speed is the same for every
/// walk, run and sprint child; only walk/middle, at the origin, differs.
const MOVING_CYCLE: f32 = 1.0666667 * 0.625;
const MIDDLE_CYCLE: f32 = 0.21666667 * 5.;
/// The children nearest to the origin: their distance and their angles from
/// Forward (walk forward, backwards, side and backwards_side).
const WALK_RING: f32 = 0.35;
const WALK_ANGLES: [f32; 6] = [0., 180., -90., 90., -135., 135.];
/// AnimatedCharacterModel._thirdpersonDampTime of the human models.
const DAMP_TIME: f32 = 0.12;
/// AnimatedCharacterModel.Setup: Animator.Rebind, then Animator.Update(10).
const SETUP_CYCLE: f32 = 10. / MIDDLE_CYCLE;
/// Scp1507Model.FootstepRange.
pub(super) const FLAMINGO_STEP: f32 = 30.;

/// The weight of the child at the origin of the walk blend tree.
fn middle_weight([strafe, forward]: [f32; 2]) -> f32 {
    let reach = strafe.hypot(forward) / WALK_RING;
    if reach >= 1. {
        return 0.;
    }
    if reach == 0. {
        return 1.;
    }
    let turn = |from: f32, to: f32| (to - from + 540.).rem_euclid(360.) - 180.;
    let heading = strafe.atan2(forward).to_degrees();
    let ring: f32 = WALK_ANGLES
        .iter()
        .map(|&angle| {
            let others = WALK_ANGLES.iter().filter(|&&other| other != angle);
            others
                .map(|&other| 1. - turn(angle, heading) / turn(angle, other))
                .fold(reach, f32::min)
                .max(0.)
        })
        .sum();
    (1. - reach) / (1. - reach + ring)
}

/// Per-939 trigger state.
#[derive(Default)]
pub(super) struct Ripples {
    /// SurfaceRippleTrigger._lastRipples: IsNatural and the uptime it was set.
    last: HashMap<u32, (bool, f64)>,
    /// PickupRippleTrigger._rateLimiter window.
    inputs: VecDeque<f64>,
}
impl Ripples {
    /// SurfaceRippleTrigger.ProcessRipple: LastRippleInformation.Default.
    fn process(&mut self, hub: u32, now: f64) {
        self.last.insert(hub, (true, now));
    }
    /// RateLimiter.RateReady.
    fn rate_ready(&mut self, now: f64) -> bool {
        if self.inputs.len() < RATE_INPUTS {
            return true;
        }
        while self.inputs.front().is_some_and(|&t| now - t >= RATE_WINDOW) {
            self.inputs.pop_front();
        }
        self.inputs.len() < RATE_INPUTS
    }
}

/// AnimatedCharacterModel footstep state for one hub.
#[derive(Clone, Copy)]
pub(super) struct Stride {
    role: Role,
    /// Walk layer normalizedTime.
    cycle: f32,
    /// _lastFootstep.
    next: usize,
    grounded: bool,
    /// PlayerRoleBase.ActiveTime.
    age: f32,
    /// The damped Strafe, Forward and Speed parameters.
    parameters: [f32; 3],
}
impl Stride {
    fn new(role: Role) -> Self {
        Self {
            role,
            cycle: SETUP_CYCLE.fract(),
            next: 0,
            grounded: true,
            age: 0.,
            parameters: [0., 0., 1.],
        }
    }
}

/// AnimatedCharacterModel._footstepLoudness (FootstepLoudness) of human models.
fn footstep_loudness(role: Role) -> Option<f32> {
    match role {
        Role::ClassD | Role::Scientist => Some(8.),
        r if r.is_human() => Some(12.),
        _ => None,
    }
}

/// AnimatedCharacterModel._walkVelocityScale of the human models.
fn walk_velocity_scale(v: f32) -> f32 {
    let keys: Curve = [
        (0., 0.5, 0.07456713),
        (1., 0.9, 0.74837744),
        (1.2742223, 1., 0.13491583),
        (1.5121882, 1.0724087, 0.7134375),
        (2.6153712, 1.9439644, 0.42488918),
        (16.322054, 9.11481, 1.0802382),
    ]
    .iter()
    .map(|&(t, v, s)| (t, v, Some(s), Some(s)))
    .collect();
    evaluate(&keys, v)
}

/// Whether the pickup prefab uses CollisionDetectionPickup.
pub(crate) fn collision_detection(kind: ItemType, projectile: bool) -> bool {
    collision_sounds(kind, projectile).is_some()
}

/// Pickup range of CollisionDetectionPickup.GetRangeOfCollisionVelocity: the
/// prefab _soundsOverVelocity entries (minimal squared velocity, max range),
/// None for pickups that are not CollisionDetectionPickups.
fn collision_sounds(kind: ItemType, projectile: bool) -> Option<&'static [(f32, f32)]> {
    use ItemType::*;
    Some(match kind {
        Ammo9x19 | Ammo12gauge | Ammo44cal | Ammo556x45 | Ammo762x39 | ArmorLight
        | ArmorCombat | ArmorHeavy | MarshmallowItem | None => return Option::None,
        GrenadeHE if projectile => &[(7., 25.)],
        GrenadeFlash if projectile => &[(7., 20.)],
        SCP018 => &[(4., 20.), (150., 30.), (400., 55.)],
        SCP1576 => &[(5., 8.)],
        k if matches!(k as i32, 0..=11 | 61 | 63..=66) => &[(15., 5.)],
        _ => &[],
    })
}

fn dist2(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

impl World {
    /// RippleTriggerBase.ServerSendRpcToObservers: the 939 and its spectators.
    fn ripple_rpc(&self, srv: &mut Server, dog: u32, class: &str, write: impl FnOnce(&mut NetworkWriter)) {
        let spectating = &self.deaths.spectating;
        self.server_send_rpc_where(
            srv,
            dog,
            class,
            |x| x == dog || spectating.get(&x) == Some(&dog),
            write,
        );
    }

    fn ripple_clock(&self) -> f64 {
        f64::from(self.uptime)
    }

    /// AnimatedCharacterModel.Update (UpdateFootsteps, UpdateAnimatorParameters)
    /// and OnGrounded for human models. Scp1507Model has its own steps.
    pub(super) fn tick_footsteps(&mut self, srv: &mut Server, id: u32, dt: f32) {
        let Some((role, loudness)) = self
            .current_role(id)
            .and_then(|r| Some((r.role, footstep_loudness(r.role)?)))
        else {
            self.movement.strides.remove(&id);
            return;
        };
        let Some(m) = self.movement.motors.get(&id) else {
            return;
        };
        let horizontal = (m.velocity[0].powi(2) + m.velocity[2].powi(2)).sqrt();
        let (sneak, walk) = (m.speeds[1], m.speeds[2]);
        let max = m.speed();
        // AnimatedCharacterModel.FootstepPlayable.
        let playable = m.grounded
            && horizontal > 0.
            && !(max <= sneak && max > 0.)
            && horizontal >= sneak * SILENT_VELOCITY_MULTIPLIER;
        // FootstepLoudnessDistance.
        let distance = loudness * if m.state == 3 { SPRINTING_LOUDNESS_MULTIPLIER } else { 1. };
        let grounded = m.grounded;
        let normalized = if walk == 0. { 1. } else { horizontal / walk };
        let yaw = m.yaw(&self.layout).to_radians();
        let (east, north) = (m.velocity[0], m.velocity[2]);
        let noclip = m.noclip;
        let s = self.movement.strides.entry(id).or_insert_with(|| Stride::new(role));
        if s.role != role {
            *s = Stride::new(role);
        }
        let mut play = false;
        let time = s.cycle.fract();
        if s.next < FOOTSTEP_TIMES.len() {
            if time >= FOOTSTEP_TIMES[s.next] {
                s.next += 1;
                play |= playable;
            }
        } else if time < FOOTSTEP_TIMES[0] {
            s.next = 0;
        }
        let still = noclip || !(grounded || s.age < SPAWN_GROUNDED_SUPPRESSION);
        let normalized = if still { 0. } else { normalized };
        let scale = if horizontal > 0. { normalized / horizontal } else { 0. };
        let target = [
            (east * yaw.cos() - north * yaw.sin()) * scale,
            (east * yaw.sin() + north * yaw.cos()) * scale,
            walk_velocity_scale(normalized),
        ];
        // Animator.SetFloat with a damp time.
        for (value, target) in s.parameters.iter_mut().zip(target) {
            *value += (target - *value) * dt / (DAMP_TIME + dt);
        }
        let [strafe, forward, speed] = s.parameters;
        let duration = MOVING_CYCLE + (MIDDLE_CYCLE - MOVING_CYCLE) * middle_weight([strafe, forward]);
        s.cycle = (s.cycle + speed / duration * dt).fract();
        // FirstPersonMovementModule.OnGrounded.
        if grounded && !s.grounded && s.age >= SPAWN_GROUNDED_SUPPRESSION {
            play = true;
        }
        s.grounded = grounded;
        s.age += dt;
        if play {
            self.footstep_played(srv, id, distance, true);
        }
    }

    /// AnimatedCharacterModel.OnFootstepPlayed subscribers:
    /// Scp939VisibilityController.OnFootstepPlayed and FootstepRippleTrigger.
    /// Only the latter hears Scp1507Model.OnFootstepPlayed.
    pub(super) fn footstep_played(&mut self, srv: &mut Server, owner: u32, distance: f32, animated: bool) {
        let Some(team) = self.current_role(owner).map(|r| r.role.team()) else {
            return;
        };
        let Some(pos) = srv.identity(owner).map(|i| i.position) else {
            return;
        };
        // HitboxIdentity.IsEnemy(939, owner).
        if !is_enemy(Team::Scps, team) || self.movement.dogs.is_empty() {
            return;
        }
        let invisible = self.effect(owner, INVISIBLE) != 0;
        let mut dogs: Vec<u32> = self.movement.dogs.keys().copied().collect();
        dogs.sort_unstable();
        for dog in dogs {
            let Some(dog_pos) = srv.identity(dog).map(|i| i.position) else {
                continue;
            };
            if dist2(dog_pos, pos) > distance * distance {
                continue;
            }
            let now = self.uptime;
            if animated {
                self.visibility_links(dog, owner).last_footstep = Some(now);
            }
            if invisible {
                continue;
            }
            self.ripple_rpc(srv, dog, FOOTSTEP, |w| {
                super::scp939::write_hub(self, w, Some(owner));
                self.write_relative_position(w, pos);
                w.write_u8(distance.min(255.) as u8);
            });
        }
    }

    /// Whom SurfaceRippleTrigger can show, with their positions. They are the same for every SCP-939.
    pub(super) fn surface_enemies(&self, srv: &Server, ids: &[u32]) -> Vec<(u32, [f32; 3])> {
        let enemy = |hub: u32| {
            let role = self.current_role(hub)?.role;
            let position = srv.identity(hub)?.position;
            let shown = self.layout.surface(position)
                && is_enemy(Team::Scps, role.team())
                && self.movement.active(hub)
                && self.effect(hub, INVISIBLE) == 0;
            shown.then_some((hub, position))
        };
        ids.iter().filter_map(|&hub| enemy(hub)).collect()
    }

    /// SurfaceRippleTrigger.LateUpdate on the server.
    pub(super) fn tick_surface_ripples(&mut self, srv: &mut Server, dog: u32, enemies: &[(u32, [f32; 3])]) {
        let now = self.ripple_clock();
        for &(hub, pos) in enemies {
            let Some(d) = self.movement.dogs.get_mut(&dog) else {
                return;
            };
            match d.ripples.last.get(&hub) {
                None => {
                    d.ripples.last.insert(hub, (false, now));
                    continue;
                }
                Some(&(natural, time)) => {
                    let cooldown = if natural {
                        NATURAL_RIPPLE_COOLDOWN
                    } else {
                        TIME_BETWEEN_SURFACE_RIPPLES
                    };
                    if now - time < cooldown {
                        continue;
                    }
                }
            }
            d.ripples.last.insert(hub, (false, now));
            self.ripple_rpc(srv, dog, SURFACE, |w| {
                super::scp939::write_hub(self, w, Some(hub));
                self.write_relative_position(w, pos);
            });
        }
    }

    /// SurfaceRippleTrigger.ServerProcessCmd: the client played a ripple for the hub.
    pub(super) fn surface_ripple_cmd(&mut self, dog: u32, r: &mut sl_mirror::NetworkReader<'_>) {
        let Ok(Some(hub)) = self.read_hub(r) else {
            return;
        };
        let now = self.ripple_clock();
        if let Some(d) = self.movement.dogs.get_mut(&dog) {
            d.ripples.process(hub, now);
        }
    }

    /// DoorRippleTrigger.OnDoorAction on the server for an opened or closed
    /// BasicDoor, kept until the next surface ripple pass.
    pub(crate) fn queue_door_ripple(&mut self, door: [f32; 3], range: f32, hub: u32) {
        if !self.movement.dogs.is_empty() {
            self.movement.door_ripples.push((door, range, hub));
        }
    }

    /// An enemy opener within the door's audio range counts as a natural
    /// ripple for SurfaceRippleTrigger.
    pub(super) fn door_ripples(&mut self, srv: &Server) {
        let now = self.ripple_clock();
        for (door, range, hub) in std::mem::take(&mut self.movement.door_ripples) {
            if !self
                .current_role(hub)
                .is_some_and(|r| is_enemy(Team::Scps, r.role.team()))
            {
                continue;
            }
            let point = [door[0], door[1] + DOOR_OFFSET, door[2]];
            for (&dog, d) in &mut self.movement.dogs {
                if srv
                    .identity(dog)
                    .is_some_and(|i| dist2(point, i.position) <= range * range)
                {
                    d.ripples.process(hub, now);
                }
            }
        }
    }

    /// PickupRippleTrigger.OnCollided for every CollisionDetectionPickup
    /// contact of the last physics steps.
    pub(crate) fn update_pickup_ripples(&mut self, srv: &mut Server) {
        if self.pickups_rest() {
            return;
        }
        if self.movement.dogs.is_empty() {
            for body in self.inventory.pickups.bodies.values_mut() {
                body.contacts.clear();
            }
            return;
        }
        let mut contacts = Vec::new();
        let mut nets: Vec<u32> = self.inventory.pickups.bodies.keys().copied().collect();
        nets.sort_unstable();
        for net in nets {
            let body = self.inventory.pickups.bodies.get_mut(&net).unwrap();
            if body.contacts.is_empty() {
                continue;
            }
            let projectile = body.projectile.is_some();
            for (sqr, point) in std::mem::take(&mut body.contacts) {
                contacts.push((net, projectile, sqr, point));
            }
        }
        let now = srv.local_time();
        let mut dogs: Vec<u32> = self.movement.dogs.keys().copied().collect();
        dogs.sort_unstable();
        for (net, projectile, sqr, point) in contacts {
            if sqr < MIN_VEL_SQR {
                continue;
            }
            let Some(info) = self.pickup(net).map(|p| p.info) else {
                continue;
            };
            let Some(sounds) = collision_sounds(info.kind, projectile) else {
                continue;
            };
            let mut range = SOUND_RANGE_MIN.max(info.weight * SOUND_RANGE_KG);
            let sound = sounds.iter().rev().find(|(min, _)| sqr >= *min).map_or(0., |s| s.1);
            range = range.max(sound);
            let point: [f32; 3] = point.into();
            for &dog in &dogs {
                let Some(pos) = srv.identity(dog).map(|i| i.position) else {
                    continue;
                };
                let d = self.movement.dogs.get_mut(&dog).unwrap();
                if !d.ripples.rate_ready(now) || dist2(point, pos) >= range * range {
                    continue;
                }
                d.ripples.inputs.push_back(now);
                self.ripple_rpc(srv, dog, PICKUP, |w| self.write_relative_position(w, point));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{subroutines::MESSAGE, test_support::Lobby};

    #[test]
    fn footstep_constants() {
        assert_eq!(footstep_loudness(Role::ClassD), Some(8.));
        assert_eq!(footstep_loudness(Role::NtfCaptain), Some(12.));
        assert_eq!(footstep_loudness(Role::Scp939), Option::None);
        assert!((walk_velocity_scale(1.) - 0.9).abs() < 1e-5);
        assert_eq!(collision_sounds(ItemType::ArmorHeavy, false), Option::None);
        assert_eq!(collision_sounds(ItemType::GrenadeHE, true), Some(&[(7., 25.)][..]));
        assert_eq!(collision_sounds(ItemType::GrenadeHE, false), Some(&[][..]));
    }

    #[test]
    fn the_walk_blend_tree_fades_out_its_middle_clip() {
        assert_eq!(middle_weight([0., 0.]), 1.);
        assert_eq!(middle_weight([0., 0.35]), 0.);
        assert_eq!(middle_weight([1., 0.]), 0.);
        // Halfway to a child, both have the same weight.
        assert!((middle_weight([0., 0.175]) - 0.5).abs() < 1e-5);
        assert!((middle_weight([-0.175, 0.]) - 0.5).abs() < 1e-5);
        // Between two children each of them is limited to one half.
        let side = 0.175 / 2_f32.sqrt();
        assert!((middle_weight([side, side]) - 1. / 3.).abs() < 1e-5);
    }

    #[tokio::test]
    async fn walking_humans_send_footstep_ripples_to_nearby_939() {
        let mut l = Lobby::new(2, Default::default()).await;
        let (dog, human) = (l.players[0], l.players[1]);
        l.set_role(dog, Role::Scp939);
        l.set_role(human, Role::ClassD);
        let pos = l.server.identity(dog).unwrap().position;
        l.world.override_position(&mut l.server, human, [pos[0] + 3., pos[1], pos[2]]);
        l.drain();
        {
            let m = l.world.movement.motors.get_mut(&human).unwrap();
            m.grounded = true;
            m.velocity = [3.9, 0., 0.];
        }
        let mut steps = 0;
        for _ in 0..40 {
            l.world.tick_footsteps(&mut l.server, human, 0.05);
            steps += l.outgoing(dog, MESSAGE).len();
        }
        // Two steps per 0.667 s cycle, played at 0.9 speed when walking.
        assert!((5..=6).contains(&steps), "{steps}");
        assert!(l.world.visibility_links(dog, human).last_footstep.is_some());
        // Sneaking is silent.
        l.world.movement.motors.get_mut(&human).unwrap().velocity = [1., 0., 0.];
        for _ in 0..40 {
            l.world.tick_footsteps(&mut l.server, human, 0.05);
        }
        assert!(l.outgoing(dog, MESSAGE).is_empty());
    }

    #[tokio::test]
    async fn surface_ripples_respect_natural_cooldown() {
        let mut l = Lobby::new(2, Default::default()).await;
        let (dog, human) = (l.players[0], l.players[1]);
        l.set_role(dog, Role::Scp939);
        l.set_role(human, Role::ClassD);
        let Some(surface) = (0..l.world.layout.room_count())
            .map(|i| l.world.layout.room_info(i))
            .find(|r| r.0 == 4)
            .map(|r| r.1)
        else {
            return;
        };
        l.world.override_position(&mut l.server, human, surface);
        l.drain();
        let ids = l.world.hub_ids();
        let enemies = l.world.surface_enemies(&l.server, &ids);
        l.world.tick_surface_ripples(&mut l.server, dog, &enemies);
        assert!(l.outgoing(dog, MESSAGE).is_empty());
        l.world.uptime += 10.;
        let enemies = l.world.surface_enemies(&l.server, &ids);
        l.world.tick_surface_ripples(&mut l.server, dog, &enemies);
        assert_eq!(l.outgoing(dog, MESSAGE).len(), 1);
        // A natural ripple (door, client report) delays the next one to 20 s.
        let mut w = NetworkWriter::new();
        super::super::scp939::write_hub(&l.world, &mut w, Some(human));
        let mut r = sl_mirror::NetworkReader::new(w.as_slice());
        l.world.surface_ripple_cmd(dog, &mut r);
        l.world.uptime += 15.;
        let enemies = l.world.surface_enemies(&l.server, &ids);
        l.world.tick_surface_ripples(&mut l.server, dog, &enemies);
        assert!(l.outgoing(dog, MESSAGE).is_empty());
        l.world.uptime += 5.;
        let enemies = l.world.surface_enemies(&l.server, &ids);
        l.world.tick_surface_ripples(&mut l.server, dog, &enemies);
        assert_eq!(l.outgoing(dog, MESSAGE).len(), 1);
    }

    #[tokio::test]
    async fn door_openers_count_as_natural_ripples() {
        let mut l = Lobby::new(2, Default::default()).await;
        let (dog, human) = (l.players[0], l.players[1]);
        l.world.queue_door_ripple([0.; 3], 10., human);
        assert!(l.world.movement.door_ripples.is_empty());
        l.set_role(dog, Role::Scp939);
        l.set_role(human, Role::ClassD);
        l.server.identity_mut(dog).unwrap().position = [0.; 3];
        l.world.queue_door_ripple([20., 0., 0.], 10., human);
        l.world.door_ripples(&l.server);
        assert!(l.world.movement.dogs[&dog].ripples.last.is_empty());
        l.world.queue_door_ripple([5., 0., 0.], 10., human);
        l.world.door_ripples(&l.server);
        assert!(l.world.movement.dogs[&dog].ripples.last[&human].0);
    }

    #[test]
    fn pickup_rate_limiter_allows_eight_per_window() {
        let mut r = Ripples::default();
        for _ in 0..8 {
            assert!(r.rate_ready(0.));
            r.inputs.push_back(0.);
        }
        assert!(!r.rate_ready(0.1));
        assert!(r.rate_ready(0.2));
    }

    #[tokio::test]
    async fn an_scp939_sees_whoever_talks_within_the_voice_range() {
        let mut l = Lobby::new(3, Default::default()).await;
        let [dog, human, other] = l.players[..] else { unreachable!() };
        l.set_role(dog, Role::Scp939);
        l.set_role(human, Role::ClassD);
        l.set_role(other, Role::ClassD);
        let at = l.server.identity(dog).unwrap().position;
        l.server.identity_mut(human).unwrap().position = [at[0] + 20., at[1], at[2]];
        l.world.movement.views.clear();
        assert!(!l.world.validate_visibility(&l.server, dog, human).0);
        l.world.sessions.get_mut(&human).unwrap().voice.talk(l.server.local_time() + 10.);
        assert!(l.world.validate_visibility(&l.server, dog, human).0);
    }
}
