//! FpcMotor server target validation, ground projection and capsule motion.
use super::{MovementModifiers, Role, Scp096State};
use crate::{
    layout::{
        geometry::{CollisionModifiers, Scene, Scratch, DOWN},
        Layout, MotorSettings,
    },
    roles::SpawnPoint,
};
use rapier3d::prelude::*;

pub(super) use crate::MAX_FRAME_TIME;

pub(super) struct Motor {
    pub speeds: [f32; 5],
    speed_state: u8,
    active_time: f32,
    regen_time: f32,
    pub(super) settings: &'static MotorSettings,
    crouch: f32,
    role: Role,
    pub effects: MovementModifiers,
    pub(super) rage: super::scp096::Rage,
    pub(super) concussion: f32,
    pub(super) sinkhole: super::scp106::Sinkhole,
    pub(super) trace: super::combat::Trace,
    pub(super) bloodlust: super::scp049::Bloodlust,
    pub(super) corpse: super::scp049::CorpseAction,
    pub(super) drive: super::scp953::Drive,
    pub(super) cardiac: Option<super::scp049::Cardiac>,
    pub inventory_sprint_lock: bool,
    pub modifiers: MovementModifiers,
    immunity: f32,
    peak_fall: f32,
    pub landing_damage: Option<f32>,
    /// FpcMotor.Velocity: the last tick's displacement over its duration.
    pub velocity: [f32; 3],
    pub(super) gravity: [f32; 3],
    pub(super) scale: [f32; 3],
    pub reported: SpawnPoint,
    pub look: [u16; 2],
    pub state: u8,
    pub jump: bool,
    pub grounded: bool,
    vertical: f32,
    /// The speed of a jump plugins have not seen yet.
    pub jumped: Option<f32>,
    pub(super) scratch: Scratch,
    correction: f32,
    pub locked: bool,
    pub noclip: bool,
    recent_noclip: f32,
    grace_age: f32,
    pub has_report: bool,
    /// More than a meter behind the client, for the log.
    behind: bool,
    /// Where the client went since the motor last stood at its position.
    trail: std::collections::VecDeque<Place>,
    /// Whether the client jumped at a place of the trail that the motor has yet to reach.
    jumps: bool,
    /// The state whose speed a late motor keeps until it has caught up.
    pace: Option<u8>,
    /// The next place of the trail while the motor walks along it, and where that is now.
    next: Option<usize>,
    aim: Option<[f32; 3]>,
    /// The time since the motor looked for its way, and where it stood.
    looked: f32,
    stood: [f32; 3],
}

/// A position a client sent, the state it got there with, and whether it jumped there.
struct Place {
    waypoint: u8,
    relative: [f32; 3],
    state: u8,
    jump: bool,
}
impl Place {
    fn at(&self, layout: &Layout) -> Option<[f32; 3]> {
        layout.absolute(self.waypoint, self.relative)
    }
}

/// The time a client may be ahead before its motor counts as late. Messages that come in time
/// leave it one or two frames ahead.
const LATE: f32 = 0.1;
/// How many places of the client a motor remembers, enough for the longest gap that is allowed.
const TRAIL: usize = 64;

impl Motor {
    pub fn new(settings: &'static MotorSettings, role: Role, target: SpawnPoint) -> Self {
        Self {
            speeds: settings.speeds,
            speed_state: 2,
            active_time: 0.,
            regen_time: 0.,
            settings,
            role,
            effects: MovementModifiers::default(),
            rage: Default::default(),
            concussion: 0.,
            sinkhole: Default::default(),
            trace: Default::default(),
            bloodlust: super::scp049::Bloodlust::spawn(),
            corpse: Default::default(),
            drive: Default::default(),
            cardiac: None,
            inventory_sprint_lock: false,
            modifiers: MovementModifiers::default(),
            crouch: 0.,
            immunity: settings.fall.immunity_time,
            peak_fall: 0.,
            landing_damage: None,
            reported: target,
            look: [target.horizontal(), 32768],
            velocity: [0.; 3],
            gravity: [0., -19.6, 0.],
            scale: [1.; 3],
            state: 2,
            jump: false,
            grounded: true,
            vertical: 0.,
            jumped: None,
            scratch: Scratch::default(),
            correction: 0.4,
            locked: false,
            noclip: false,
            recent_noclip: 0.,
            grace_age: 2.,
            has_report: false,
            behind: false,
            trail: Default::default(),
            jumps: false,
            pace: None,
            next: None,
            aim: None,
            looked: 0.,
            stood: [0.; 3],
        }
    }
    /// Scp3114MovementModule changes only walk/sprint speed when stealing a role.
    pub(super) fn apply_disguise(&mut self, disguise: Option<Role>) {
        if self.role == Role::Scp953 {
            if self.drive.usage > 0. {
                self.modifiers.usage *= self.drive.usage;
            }
            if self.drive.no_jump {
                self.modifiers.jump = 0.;
            }
        }
        if self.role != Role::Scp3114 {
            return;
        }
        if disguise.is_none() {
            self.modifiers.usage *= 1.8;
        }
        let source = disguise.filter(|role| role.is_human()).unwrap_or(self.role);
        if let Some(settings) = crate::layout::settings(source) {
            self.speeds[2..4].copy_from_slice(&settings.speeds[2..4]);
        }
    }
    /// FpcStateProcessor stamina use and regeneration on the hub's StaminaStat.
    pub fn update_stamina(
        &mut self,
        config: &sl_config::GameConfig,
        dt: f32,
        stamina: &mut f32,
    ) -> bool {
        // PlayerRoleBase.ActiveTime runs for every role, with or without stamina.
        self.active_time += dt;
        let (usage, cooldown, regen, ramp) = if self.role == Role::Scp939 {
            (0.09, 5., 0.1, 0.1)
        } else if (super::scp(self.role) && !matches!(self.role, Role::Scp3114 | Role::Scp953))
            || super::visibility::flamingo(self.role)
            || config.stamina_balance_use == 0.
        {
            return false;
        } else {
            (
                config.stamina_balance_use,
                config.stamina_balance_regen_cd,
                0.126 * config.stamina_balance_regen_speed,
                3.11,
            )
        };
        let encode = |value: f32| (value * 255.).round_ties_even() as u8;
        let prev = encode(*stamina);
        self.regen_time += dt;
        if (self.state == 3 || self.pace == Some(3)) && *stamina > 0. && !self.modifiers.sprint_disabled {
            if self.active_time > config.stamina_balance_immunity {
                *stamina = (*stamina - dt * usage * self.modifiers.usage).clamp(0., 1.);
            }
            self.regen_time = 0.;
        } else {
            if self.state == 3 {
                self.state = 2;
            }
            if *stamina <= 0. || self.modifiers.sprint_disabled {
                self.pace = self.pace.map(|s| s.min(2));
                self.trail.iter_mut().for_each(|p| p.state = p.state.min(2));
            }
            // Cubic Hermite interpolation between the last two regeneration keys.
            let t = ((self.regen_time - cooldown) / ramp).clamp(0., 1.);
            let rate = regen * t * t * (3. - 2. * t) + ramp * 0.00926 * t * t * (t - 1.);
            *stamina = (*stamina + dt * rate * self.modifiers.regen).clamp(0., 1.);
        }
        let next = encode(*stamina);
        next != prev
    }
    pub fn yaw(&self, layout: &Layout) -> f32 {
        layout.world_yaw(self.reported.waypoint, f32::from(self.look[0]) * 360. / 65535.)
    }
    fn controller(&self) -> [f32; 6] {
        let [height, radius, slope, step, skin, min_move] = self.settings.controller();
        let [x, y, z] = self.scale.map(f32::abs);
        let lateral = x.max(z).max(0.0001);
        let radius = radius * lateral;
        [
            (height * y).max(2. * radius),
            radius,
            slope,
            step * y,
            skin * lateral,
            min_move,
        ]
    }
    /// PlayerRoleBase.ActiveTime.
    pub(super) fn active_time(&self) -> f32 {
        self.active_time
    }
    #[cfg(test)]
    pub(super) fn age(&mut self, seconds: f32, grounded: bool) {
        self.active_time = seconds;
        self.grounded = grounded;
    }
    pub(super) fn body(&self) -> (f32, f32) {
        let [height, radius, ..] = self.controller();
        let height = height * (1. - self.crouch * (1. - self.settings.crouch));
        ((height * 0.5).max(radius), radius)
    }
    pub(super) fn camera_height(&self) -> f32 {
        let standing = self.controller()[0];
        2. * self.body().0 - standing * 0.5 - self.settings.camera_offset * self.scale[1]
    }
    pub(super) fn ability_locked(&self) -> bool {
        // Scp096TryNotToCryAbility registers itself as an FpcMotor movement lock.
        let crying =
            self.role == Role::Scp096 && self.modifiers.scp096 == Scp096State::TryingNotToCry;
        self.sinkhole.animating() || self.corpse.active() || crying
    }
    fn jump_attacks(&self) -> bool {
        matches!(self.role, Role::Scp939 | Role::Scp953)
    }
    /// The position a client sent, and whether it jumped there.
    pub fn report(&mut self, waypoint: u8, relative: [f32; 3], jump: bool) {
        self.has_report = true;
        self.reported.waypoint = waypoint;
        self.reported.relative = relative;
        // The attacks of these begin with a jump and look at it before the motor moves.
        let now = self.jump_attacks();
        self.jump |= jump && now;
        let jump = jump && !now;
        self.jumps |= jump;
        let close = |p: &&mut Place| p.waypoint == waypoint && (Vector::from(p.relative) - Vector::from(relative)).norm_squared() <= 0.01;
        if let Some(last) = self.trail.back_mut().filter(close) {
            last.jump |= jump;
            return;
        }
        if self.trail.len() == TRAIL {
            self.trail.pop_front();
            self.next = self.next.map(|i| i.saturating_sub(1));
        }
        self.trail.push_back(Place { waypoint, relative, state: self.state, jump });
    }
    /// The original always moves straight to the last position it received. Messages that come
    /// late leave it behind a client that keeps running, and around a corner the straight line
    /// then ends at the wall until the client is sent back. The way the client took is free, so a
    /// late motor walks along it instead when something is in between, as fast and with the same
    /// collisions.
    fn follow_trail(&mut self, layout: &Layout, pos: [f32; 3], target: [f32; 3], late: bool, dt: f32) {
        self.aim = None;
        self.forget_passed(layout, pos);
        if self.next.is_none() && !late {
            self.looked = LATE;
            return;
        }
        let place = |i: usize| self.trail.get(i).and_then(|p| p.at(layout));
        let near = (self.speed() * dt).max(0.1);
        let far = |p: [f32; 3]| (p[0] - pos[0]).hypot(p[2] - pos[2]) > near;
        if let Some(next) = self.next {
            // Where the client fell, the motor has to fall as well.
            let fell = |p: [f32; 3]| self.grounded && p[1] - pos[1] < -0.3;
            self.next = (next..self.trail.len()).find(|&i| place(i).is_some_and(|p| far(p) || fell(p)));
        }
        self.looked += dt;
        if self.looked >= LATE {
            self.looked = 0.;
            let stood = std::mem::replace(&mut self.stood, pos);
            let stuck = (stood[0] - pos[0]).hypot(stood[2] - pos[2]) < 0.25 * LATE * self.speed();
            if let Some(next) = self.next.filter(|_| stuck) {
                // Something is in the way here as well. Either the client jumped over it and the
                // motor did not get that far, or it tries the straight line for a while.
                let above = place(next).is_some_and(|p| p[1] - pos[1] > self.controller()[3]);
                if above && self.grounded && !self.jump_attacks() {
                    self.jump = true;
                    self.looked = -2. * LATE;
                    self.aim = place(next);
                } else {
                    self.looked = -LATE;
                    self.next = None;
                }
                return;
            }
            // The body without the feet, which step over what is in their way.
            let [standing, _, _, step, ..] = self.controller();
            let (half, radius) = self.body();
            let height = (2. * half - step - 0.07).max(2. * radius);
            let body = Capsule::new_y(height / 2. - radius, radius);
            let top = 2. * half - standing / 2. - 0.05;
            let center = Vector::from(pos) + Vector::y() * (top - height / 2.);
            let scratch = &mut self.scratch;
            let mut free = |way| !scratch.blocked(&layout.scene, &body, center, way);
            let way = |p: [f32; 3]| Vector::from(p) - Vector::from(pos);
            // Neither up the side of a flight of stairs, nor down to another floor. In a jump it
            // would fall onto what it looks over, so it keeps to the way of the client.
            let grounded = self.grounded;
            let mut seen = |p: [f32; 3]| grounded && (-1. ..step).contains(&way(p).y) && free(way(p));
            if seen(target) {
                self.next = None;
                return;
            }
            if self.next.is_none() {
                let last = (0..self.trail.len()).rev().find(|&i| place(i).is_some_and(|p| far(p) && seen(p)));
                let distance = |i: &usize| place(*i).map_or(f32::MAX, |p| way(p).norm_squared());
                let nearest = (0..self.trail.len()).min_by(|a, b| distance(a).total_cmp(&distance(b)));
                // Not back to a place it passed already, only because the client jumped after it.
                let passed = nearest.filter(|&i| Some(i) > last).and_then(place).is_some_and(|p| {
                    let way = way(p);
                    (step..0.9).contains(&way.y) && free(vector![way.x, 0., way.z])
                });
                self.next = if passed { nearest } else { last.or(nearest) };
            }
        }
        self.aim = self.next.and_then(place);
    }
    /// Drops what comes before the last place the motor is at, also if the client went away from
    /// there and came back.
    fn forget_passed(&mut self, layout: &Layout, pos: [f32; 3]) {
        let from = |p: &Place| p.at(layout).map_or(f32::MAX, |p| (Vector::from(p) - Vector::from(pos)).norm());
        let Some(here) = self.trail.iter().rposition(|p| from(p) < 0.15) else { return };
        // A jump right before it is due, the others belong to the way that is cut short.
        self.jump |= self.trail.drain(..here).any(|p| p.jump && from(&p) < 0.3);
        self.next = self.next.map(|i| i.saturating_sub(here));
    }
    /// A motor can land on an edge that the client slid past, a few centimeters aside, and would
    /// walk on above it. It gets back down if only its rim is in the way.
    fn slip_off(&mut self, layout: &Layout, pos: [f32; 3]) -> Option<[f32; 3]> {
        let aim = self.aim.filter(|_| self.grounded)?;
        let way = Vector::from(aim) - Vector::from(pos);
        if way.x.hypot(way.z) > 0.25 || !(-2. ..-0.3).contains(&way.y) {
            return None;
        }
        let (half, radius) = self.body();
        let core = Capsule::new_y(half - radius, 0.7 * radius);
        let center = Vector::from(pos) - Vector::y() * (self.controller()[0] * 0.5 - half);
        (!self.scratch.blocked(&layout.scene, &core, center, way)).then_some(aim)
    }
    /// The motor jumps where the client did instead of short of it.
    fn release_jumps(&mut self, layout: &Layout, pos: [f32; 3], target: [f32; 3]) {
        if !self.jumps {
            return;
        }
        let flat = |a: [f32; 3], b: [f32; 3]| (a[0] - b[0]).hypot(a[2] - b[2]);
        let (next, goal) = (self.next.unwrap_or(usize::MAX), self.aim.unwrap_or(target));
        self.jumps = false;
        for (i, place) in self.trail.iter_mut().enumerate().filter(|(_, p)| p.jump) {
            let before = |at| flat(at, pos) > 0.1 && flat(at, goal) < flat(pos, goal);
            let ahead = place.at(layout).is_some_and(|at| i >= next || before(at));
            if ahead {
                self.jumps = true;
                break;
            }
            place.jump = false;
            self.jump = true;
        }
    }
    /// The original moves at the speed of the last state it received, so a client that sprinted
    /// while its messages were late and walks now stays ahead, or is even sent back. The motor
    /// keeps the fastest speed of what it has yet to walk, which costs stamina as usual.
    fn keep_pace(&mut self) {
        let speed = |&s: &u8| self.speeds[usize::from(s)] * if s == 3 { self.modifiers.sprint } else { 1. };
        let states = self.trail.iter().map(|p| p.state).chain([self.pace.unwrap_or(self.speed_state)]);
        self.pace = states.max_by(|a, b| speed(a).total_cmp(&speed(b)));
    }
    fn forget_trail(&mut self) {
        self.jump |= std::mem::take(&mut self.jumps);
        self.pace = None;
        self.trail.clear();
        self.next = None;
        self.aim = None;
    }
    pub fn advance(
        &mut self,
        layout: &Layout,
        pos: &mut [f32; 3],
        dt: f32,
        id: u32,
    ) -> Option<(SpawnPoint, &'static str)> {
        let target = layout
            .absolute(self.reported.waypoint, self.reported.relative)
            .unwrap_or(*pos);
        // Stopwatch-based cooldowns use real time. Unity caps Time.deltaTime
        // at TimeManager.Maximum Allowed Timestep even on an overloaded frame.
        self.correction -= dt;
        self.grace_age += dt;
        self.recent_noclip -= dt;
        let dt = dt.min(MAX_FRAME_TIME);
        let locked = self.locked || self.ability_locked();
        if locked && self.grace_age > 1. {
            self.grace_age = 0.;
        }
        let locked = locked && self.grace_age > 0.1;
        if self.noclip || self.recent_noclip > 0. {
            self.forget_trail();
        }
        if self.noclip {
            self.recent_noclip = 2.5;
            self.immunity = self.settings.fall.immunity_time;
            self.vertical = 0.;
            let [height, radius, ..] = self.controller();
            self.update_height(&layout.scene, *pos, height, radius, dt);
            if self.state != 0 {
                self.speed_state = self.state;
            }
            let t = if (Vector::from(target) - Vector::from(*pos)).norm_squared() > 25. {
                1.
            } else {
                (16. * dt).min(1.)
            };
            *pos = Vector::from(*pos).lerp(&target.into(), t).into();
            return None;
        }
        if self.recent_noclip > 0. {
            // DesiredMove resynchronizes the transform and returns zero
            // horizontal drive. Grounding and gravity still run in Move.
            *pos = target;
            if !layout.scene.colliders.is_empty() {
                self.step(&layout.scene, pos, target, dt);
            }
            return None;
        }
        let before = *pos;
        // Scp096Motor only replaces DesiredMove on the local client.
        let destination = if locked { before } else { target };
        if locked {
            self.forget_trail();
        }
        let gap = |pos: [f32; 3]| (target[0] - pos[0]).hypot(target[2] - pos[2]);
        // It can also stand on an edge that the client fell off, right above it.
        let above = |motor: &Self, pos: [f32; 3]| motor.grounded && pos[1] - target[1] > 1.;
        let late = !locked && (gap(before) > LATE * self.speed() || above(self, before));
        if late {
            self.keep_pace();
        }
        self.follow_trail(layout, before, target, late, dt);
        self.release_jumps(layout, before, target);
        if let Some(below) = self.slip_off(layout, before) {
            *pos = below;
        }
        let rejected = self.step(&layout.scene, pos, destination, dt);
        // A correction comes only once the gap is wide, far from what caused it.
        let gap = gap(*pos);
        if gap < 0.03 && !above(self, *pos) {
            self.forget_trail();
        }
        if self.behind != (gap > if self.behind { 0.5 } else { 1. }) {
            self.behind = !self.behind;
            tracing::debug!(target: "fpc", id, behind = self.behind, ?before, after = ?*pos, ?target, "player held back");
        }

        // DesiredMove validates before Move, so a correction during a fall
        // refers to the pre-move pose. Movement locks bypass the cooldown.
        // These two are the only corrections of the original: a capsule held
        // back by a wall, a door or a step the client already passed keeps
        // following until the gap exceeds one second of movement.
        let reason = if locked && (Vector::from(target) - Vector::from(before)).norm() >= 0.1 {
            Some("movement_lock")
        } else if self.has_report {
            rejected
        } else {
            None
        };
        if let Some(reason) = reason {
            tracing::debug!(target: "fpc", id, reason, ?before, ?target, waypoint = self.reported.waypoint,
                room = ?layout.room_at(before).map(|i| layout.room_name(i)), after = ?*pos, dt,
                cooldown = self.correction, "position rejected");
            if locked || self.correction < 0. {
                let point = layout.relative(before, self.yaw(layout))?;
                self.override_position(point);
                return Some((point, reason));
            }
        }

        None
    }
    /// ServerOverridePosition resets the correction timer but does not grant fall immunity.
    pub(super) fn override_position(&mut self, mut point: SpawnPoint) {
        self.correction = 0.4;
        self.has_report = false;
        self.forget_trail();
        point.relative = point.relative.map(|v| (v * 256.) as i16 as f32 / 256.);
        self.reported = point;
        self.look[0] = point.horizontal();
    }
    fn update_height(
        &mut self,
        scene: &Scene,
        pos: [f32; 3],
        height: f32,
        radius: f32,
        dt: f32,
    ) -> f32 {
        let ratio = self.settings.crouch;
        if ratio >= 1. {
            return height;
        }
        let c = self.crouch;
        if self.state == 0 {
            let smooth = c * c * (3. - 2. * c);
            self.crouch = (c + dt * (4.5 - 3.7 * smooth)).min(1.);
        } else if c > 0. {
            let speed = 5. - 4.6 * (2. * c - 1.).abs();
            let base = Vector::from(pos) - Vector::y() * (height / 2. - radius);
            let clearance = self
                .scratch
                .sweep(scene, &Ball::new(radius), base, Vector::y() * height, 0.)
                .map_or(height, |hit| hit.fraction * height + radius);
            let minimum = ((height - clearance) / (height * (1. - ratio))).clamp(0., 1.);
            self.crouch = (c - speed * dt).max(minimum);
        }
        (height * (1. - self.crouch * (1. - ratio))).max(2. * radius)
    }
    pub(super) fn jump_speed(&self) -> f32 {
        if self.role == Role::Scp096
            && matches!(
                self.modifiers.scp096,
                Scp096State::Charging | Scp096State::Enraged
            )
        {
            return self.settings.jump_rage.unwrap_or(self.speeds[4]);
        }
        self.speeds[4]
    }
    pub fn jumping(&self) -> bool {
        !self.grounded && self.vertical > 0.
    }
    pub fn speed(&self) -> f32 {
        if self.drive.triggered {
            return self.drive.forward;
        }
        let m = self.modifiers;
        let state = self.pace.unwrap_or(self.speed_state);
        let base = if self.role == Role::Scp096 {
            match m.scp096 {
                Scp096State::Charging => 18.5,
                Scp096State::Distressed | Scp096State::Calming => 3.3,
                Scp096State::Enraged => 7.5,
                Scp096State::Calm | Scp096State::PryingGate | Scp096State::TryingNotToCry => 4.2,
            }
        } else if state == 3 {
            self.speeds[3] * m.sprint
        } else {
            self.speeds[state as usize]
        };
        ((base + (self.speeds[0] - base) * self.crouch) * m.speed)
            .abs()
            .min(m.limit)
    }
    /// FpcMotor.GetFrameMove before collisions: MoveDirection over `dt`,
    /// limited horizontally by the received position.
    pub(super) fn frame_move(&self, layout: &Layout, pos: [f32; 3], dt: f32) -> Vector<f32> {
        let target = layout
            .absolute(self.reported.waypoint, self.reported.relative)
            .unwrap_or(pos);
        let flat = vector![target[0] - pos[0], 0., target[2] - pos[2]];
        let mut motion = flat.cap_magnitude(self.speed() * dt);
        motion.y = self.vertical * dt;
        motion
    }
    pub(super) fn force_jump(&mut self, layout: &Layout, pos: &mut [f32; 3], force: f32, dt: f32) {
        let target = layout
            .absolute(self.reported.waypoint, self.reported.relative)
            .unwrap_or(*pos);
        self.vertical = force * self.modifiers.jump;
        self.jumped = Some(self.vertical);
        self.grounded = false;
        let before = *pos;
        self.step(&layout.scene, pos, target, dt);
        self.velocity = std::array::from_fn(|i| (pos[i] - before[i]) / dt);
    }
    /// Returns whether FpcMotor.DesiredMove rejected this target.
    fn step(
        &mut self,
        scene: &Scene,
        pos: &mut [f32; 3],
        target: [f32; 3],
        dt: f32,
    ) -> Option<&'static str> {
        let [standing, radius, slope, step, skin, min_move] = self.controller();
        self.immunity -= dt;
        if self.grounded {
            let f = &self.settings.fall;
            let excess = std::mem::take(&mut self.peak_fall) - f.min_velocity;
            if excess > 0. && self.immunity <= 0. && f.enabled != 0 {
                let damage =
                    (excess.powf(f.power) * f.multiplier + f.absolute).clamp(0., f.max_damage);
                self.landing_damage = Some(damage);
            }
        }
        let height = self.update_height(scene, *pos, standing, radius, dt);
        let center_offset = Vector::y() * ((standing - height) * 0.5);
        let speed = self.speed();
        if self.state != 0 {
            self.speed_state = self.state;
        }
        // Scp939Motor changes the impulse in UpdateGrounded, after DesiredMove.
        let jump_speed = self.jump_speed();
        let module_jump = if self.role == Role::Scp939 {
            self.settings.speeds[4]
        } else {
            jump_speed
        };
        let delta = Vector::from(target) - Vector::from(*pos);
        let distance = delta.x.hypot(delta.z);
        let mut motion = Vector::zeros();
        let rejected = if distance < 0.03 {
            None
        } else if distance - 0.5 >= speed {
            Some("horizontal_limit")
        } else if delta.y.abs() >= module_jump.max(self.vertical.abs()) {
            Some("vertical_limit")
        } else {
            None
        };
        let delta = self.aim.map_or(delta, |aim| Vector::from(aim) - Vector::from(*pos));
        if distance >= 0.03 && rejected.is_none() {
            let mut dir = vector![delta.x, 0., delta.z];
            if let Some(hit) = self.scratch.sweep(
                scene,
                &Ball::new(radius),
                Vector::from(*pos),
                -Vector::y() * height * 0.5,
                0.,
            ) {
                dir -= hit.normal * dir.dot(&hit.normal);
            }
            motion = dir.try_normalize(1e-5).unwrap_or_default() * (speed * dt);
        }
        // Scp953Motor.UpdateGrounded: WantsToPounce replaces the jump and
        // charging swallows it.
        let pounce = self.grounded && self.drive.ready && (self.drive.requested || self.jump);
        if pounce {
            self.drive.triggered = true;
            self.drive.fired = true;
            self.drive.ready = false;
            self.jump = false;
            self.aim_pounce();
        } else if self.grounded && self.drive.charge > 0. {
            self.jump = false;
        }
        let jump_speed = if pounce { self.drive.jump } else { jump_speed };
        let requested =
            pounce || self.grounded && self.modifiers.jump > 0. && std::mem::take(&mut self.jump);
        let sticking = self.grounded && (!requested || jump_speed <= 0.);
        if self.grounded {
            self.vertical = if pounce {
                jump_speed
            } else if requested {
                jump_speed * self.modifiers.jump
            } else {
                -10.
            };
            if !sticking {
                self.jumped = Some(self.vertical);
            }
        }
        // Scp953Motor.UpdateFloating pulls a fully charged fox down.
        if !self.grounded && self.drive.charge == 1. && !self.drive.triggered {
            self.vertical = self.vertical.min(-self.drive.jump);
        }
        // UpdateFloating integrates gravity in two half steps around Move.
        // Metal.UpdateGravity quadruples it while falling.
        let metal = if self.modifiers.metal && self.vertical < 0. { 4. } else { 1. };
        let half = Vector::from(self.gravity) * metal * if sticking { 0. } else { 0.5 * dt };
        motion.y = (self.vertical + half.y) * dt;
        self.vertical += 2. * half.y;
        // GetFrameMove also clamps horizontal gravity to the reported position.
        for axis in [0, 2] {
            let limit = delta[axis].abs();
            motion[axis] = crate::clamp(motion[axis] + half[axis] * dt, -limit, limit);
        }
        let filters = CollisionModifiers {
            scp: super::scp(self.role) || super::visibility::flamingo(self.role),
            phase: self.role == Role::Scp106 || self.drive.phase || self.modifiers.ghostly || self.modifiers.ghost_candy,
        };
        self.sinkhole.obstacle = self.scratch.process_colliders(
            scene,
            Vector::from(*pos),
            Capsule::new_y(height / 2., radius + skin),
            motion,
            filters,
        );
        if motion.norm_squared() < min_move * min_move {
            self.scratch.restore_colliders();
            return rejected;
        }
        let extra = (delta.y * 1.6).clamp(0., 0.35 * module_jump);
        let max_step = (step + extra).min(standing);
        let walkable = slope.to_radians().cos();
        // PhysX sweeps the full controller plus its skin. The transform stays
        // at half standing height + skin above a flat floor, even when crouching.
        let capsule = Capsule::new_y(height / 2. - radius, radius);
        let mut center = Vector::from(*pos) - center_offset;
        let grounded = if let Some((resolved, flags)) = scene.move_capsule(
            &mut self.scratch,
            &sl_physics::CapsuleMove {
                center,
                motion,
                radius,
                height,
                skin,
                step: max_step,
                slope,
                min_move,
                dt,
            },
            filters,
        ) {
            center = resolved;
            flags & DOWN != 0
        } else {
            // Resolve one combined Move. A downward contact consumes the ground
            // force before projecting the remaining drive onto the walkable plane.
            let mut grounded = false;
            let mut stepped = false;
            for _ in 0..6 {
                if motion.norm_squared() < min_move * min_move {
                    break;
                }
                let Some(hit) = self.scratch.sweep(scene, &capsule, center, motion, skin) else {
                    center += motion;
                    break;
                };
                center += motion * hit.fraction + hit.normal * hit.recovery;
                motion *= 1. - hit.fraction;
                let n = hit.normal;
                if n.y >= walkable && motion.y <= 0. {
                    grounded = true;
                }
                let lateral = vector![motion.x, 0., motion.z];
                if sticking
                    && !stepped
                    && n.y < walkable
                    && lateral.norm_squared() > min_move * min_move
                {
                    let lift = Vector::y() * max_step;
                    let probe = lateral.normalize() * (radius + skin);
                    if self
                        .scratch
                        .sweep(scene, &capsule, center, lift, skin)
                        .is_none()
                        && self
                            .scratch
                            .sweep(scene, &capsule, center + lift, probe, skin)
                            .is_none()
                        && self
                            .scratch
                            .sweep(scene, &capsule, center + lift + probe, -lift, skin)
                            .is_some_and(|h| h.normal.y >= walkable)
                    {
                        center += lift;
                        motion = lateral - lift;
                        stepped = true;
                        continue;
                    }
                }
                if n.y >= walkable && motion.y <= 0. {
                    motion.y = -lateral.dot(&n) / n.y;
                } else if n.y > 0. && n.y < walkable {
                    let wall = vector![n.x, 0., n.z].normalize();
                    motion -= wall * motion.dot(&wall).min(0.);
                    motion.y = motion.y.max(0.);
                } else {
                    motion -= n * motion.dot(&n).min(0.);
                }
                center += n * 0.0001;
            }
            if sticking && !grounded {
                let down = -Vector::y() * skin;
                if let Some(h) = self.scratch.sweep(scene, &capsule, center, down, skin) {
                    grounded = h.normal.y >= walkable;
                    center += down * h.fraction + h.normal * h.recovery;
                }
            }
            grounded
        };
        self.scratch.restore_colliders();
        self.grounded = grounded;
        *pos = (center + center_offset).into();
        if !sticking {
            self.peak_fall = self.peak_fall.max(-self.vertical);
        }
        if sticking && !self.grounded {
            self.vertical = 0.;
        }
        rejected
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{layout::settings, roles::RoleTypeId};
    fn human() -> Motor {
        Motor::new(
            settings(RoleTypeId::ClassD).unwrap(),
            Role::ClassD,
            SpawnPoint::default(),
        )
    }
    fn scene(boxes: &[([f32; 3], [f32; 3], f32)]) -> Scene {
        let mut scene = Scene::default();
        for &(p, [a, b, c], angle) in boxes {
            scene.colliders.insert(
                ColliderBuilder::cuboid(a, b, c)
                    .translation(p.into())
                    .rotation(Vector::z() * angle.to_radians())
                    .user_data(2),
            );
        }
        scene.queries.update(&scene.colliders);
        scene
    }
    #[test]
    fn cloud_does_not_reduce_the_position_limit() {
        let mut m = Motor::new(settings(Role::Scp939).unwrap(), Role::Scp939, SpawnPoint::default());
        m.speeds[4] = 0.;
        m.grounded = false;
        let mut pos = [0.; 3];
        assert_eq!(m.step(&Scene::default(), &mut pos, [0.06, 0., 0.], 1. / 60.), None);
    }
    #[test]
    fn lock_grace_and_recent_noclip() {
        let map = Layout::generate(1);
        let mut pos = map.absolute(32, [0.; 3]).unwrap();
        let mut m = human();
        m.reported.waypoint = 32;
        m.locked = true;
        for i in 1..=4 {
            m.reported.relative[0] += 0.15;
            m.has_report = true;
            assert_eq!(m.advance(&map, &mut pos, 0.05, 1).is_some(), i == 4);
        }
        m.noclip = true;
        m.reported.relative[0] = 50.;
        assert!(m.advance(&map, &mut pos, 0.05, 1).is_none());
        m.noclip = false;
        m.has_report = true;
        m.reported.relative[0] = 70.;
        assert!(m.advance(&map, &mut pos, 0.05, 1).is_none());
        assert_eq!(pos, map.absolute(32, m.reported.relative).unwrap());
    }
    /// Sends the positions of a client to a motor on a floor with a wall, 18 of them at once at
    /// every moment of the way, and expects it to keep up.
    fn follows_late(wall: ([f32; 3], [f32; 3]), way: &[([f32; 3], bool)]) {
        let map = walled(wall);
        let start = map.absolute(32, [0.; 3]).unwrap();
        let end = way.last().unwrap().0;
        for first in 1..way.len() - 18 {
            let mut m = human();
            m.reported.waypoint = 32;
            let mut pos = std::array::from_fn(|i| start[i] + way[0].0[i]);
            for t in 0..way.len() + 60 {
                if !(first..first + 18).contains(&t) {
                    let from = if t == first + 18 { first } else { t };
                    for &(p, jump) in way.iter().take(t + 1).skip(from) {
                        m.state = 3;
                        m.report(32, p, jump);
                    }
                }
                let back = m.advance(&map, &mut pos, 1. / 60., 1);
                assert!(back.is_none(), "late from {first} on: sent back at {t}");
            }
            let gap = (pos[0] - start[0] - end[0]).hypot(pos[2] - start[2] - end[2]);
            let above = pos[1] - start[1] - end[1];
            assert!(gap < 0.1 && above.abs() < 0.1, "late from {first} on: {gap} m behind and {above} m above");
        }
    }
    fn walled((center, half): ([f32; 3], [f32; 3])) -> Layout {
        let mut map = Layout::generate(1);
        let start = map.absolute(32, [0.; 3]).unwrap();
        for (center, half) in [([0., -1.46, 0.], [50., 0.5, 50.]), (center, half)] {
            map.scene.colliders.insert(
                ColliderBuilder::cuboid(half[0], half[1], half[2])
                    .translation(std::array::from_fn::<_, 3, _>(|i| start[i] + center[i]).into())
                    .user_data(2),
            );
        }
        map.scene.queries.update(&map.scene.colliders);
        map
    }
    /// The straight line to a client that ran around the end of a wall ends at the wall, but the
    /// way it took does not.
    #[test]
    fn a_late_message_does_not_leave_players_behind_a_corner() {
        let mut way = vec![([-2f32, 0., -0.65], false)];
        for to in [[0.45f32, -0.65], [0.45, 0.65], [-6., 0.65]] {
            let from = way.last().unwrap().0;
            let steps = ((to[0] - from[0]).hypot(to[1] - from[2]) * 60. / 5.4) as usize;
            let part = |i: usize, a: f32, b: f32| a + (b - a) * i as f32 / steps as f32;
            way.extend((1..=steps).map(|i| ([part(i, from[0], to[0]), 0., part(i, from[2], to[1])], false)));
        }
        follows_late(([-10., 0., 0.], [10., 3., 0.2]), &way);
    }
    /// Where a client goes with the direction and the jumps of `keys`.
    fn client(map: &Layout, from: [f32; 3], keys: impl Fn([f32; 3]) -> ([f32; 2], bool), done: impl Fn([f32; 3]) -> bool) -> Vec<([f32; 3], bool)> {
        let start = map.absolute(32, [0.; 3]).unwrap();
        let mut m = human();
        let mut pos: [f32; 3] = std::array::from_fn(|i| start[i] + from[i]);
        let mut way = vec![(from, false)];
        while !done(way.last().unwrap().0) {
            assert!(way.len() < 200, "the client got stuck at {:?}", way.last());
            let p = way.last().unwrap().0;
            let (dir, jump) = keys(p);
            m.state = 3;
            m.jump = jump && m.grounded;
            let jump = m.jump;
            m.reported = SpawnPoint { waypoint: 32, relative: [p[0] + 0.4 * dir[0], p[1], p[2] + 0.4 * dir[1]], ..m.reported };
            m.advance(map, &mut pos, 1. / 60., 1);
            way.push((std::array::from_fn(|i| pos[i] - start[i]), jump));
        }
        way
    }
    /// A jump that takes effect when its late message arrives ends short of what the client
    /// jumped over.
    #[test]
    fn a_late_message_does_not_make_players_jump_too_early() {
        let wall = ([0., -0.76, 0.], [0.1, 0.2, 5.]);
        let jump = |p: [f32; 3]| ([1., 0.], (-0.9..0.).contains(&p[0]));
        follows_late(wall, &client(&walled(wall), [-3., 0., 0.], jump, |p| p[0] > 5.));
    }
    /// The straight line to a client that fell off a ledge and went on below it stays on the
    /// ledge.
    #[test]
    fn a_late_message_does_not_leave_players_on_a_ledge() {
        let ledge = ([0., 1.94, 0.], [5., 0.1, 2.]);
        let keys = |p: [f32; 3]| ([0., if p[1] > 1. { 1. } else { -1. }], false);
        follows_late(ledge, &client(&walled(ledge), [0., 3., -0.5], keys, |p| p[2] < -4.));
    }
    /// The original would go on at the speed of the last message and send a client back that
    /// sneaks after a sprint. The way is still sprinted, and only with stamina.
    #[test]
    fn a_late_message_does_not_slow_sprinters_down() {
        let map = walled(([0., 50., 0.], [1.; 3]));
        let start = map.absolute(32, [0.; 3]).unwrap();
        for mut stamina in [1f32, 0.] {
            let rested = stamina > 0.;
            let mut m = human();
            m.age(60., true);
            m.reported.waypoint = 32;
            let (mut pos, mut x) = (start, 0.);
            for tick in 0..120 {
                let state = |tick| if tick < 30 { 3u8 } else { 1 };
                x += m.speeds[usize::from(state(tick))] / 60.;
                // Half a second of messages comes at once.
                if tick >= 30 {
                    for i in if tick == 30 { 0..=30 } else { 30..=30 } {
                        m.state = state(i);
                        m.report(32, [x * (i + 1) as f32 / 31., 0., 0.], false);
                    }
                }
                m.update_stamina(&Default::default(), 1. / 60., &mut stamina);
                let before = pos;
                assert!(m.advance(&map, &mut pos, 1. / 60., 1).is_none(), "sent back at {tick}");
                let speed = (pos[0] - before[0]) * 60.;
                assert!(rested || speed < m.speeds[2] + 0.01, "{speed} m/s without stamina");
            }
            assert!(!rested || (pos[0] - start[0] - x).abs() < 0.05, "{} of {x} m", pos[0] - start[0]);
            assert!(!rested || stamina < 1.);
        }
    }
    #[test]
    fn inventory_effects_and_role_speeds() {
        let mut m = human();
        let inv = crate::state::Inventory {
            movement: 1.5,
            sprint: 1.1,
            limit: 12.,
            stamina: 2.,
            ..Default::default()
        };
        m.speed_state = 3;
        m.modifiers = MovementModifiers {
            speed: 0.5,
            ..Default::default()
        }
        .inventory(&inv);
        assert!((m.speed() - m.speeds[3] * 1.1 * 0.75).abs() < 1e-5);
        m.modifiers.sprint_disabled = true;
        m.state = 3;
        m.update_stamina(&Default::default(), 4., &mut 1.);
        assert_eq!(m.state, 2);
        let mut m = Motor::new(
            settings(Role::Scp096).unwrap(),
            Role::Scp096,
            Default::default(),
        );
        m.modifiers.scp096 = Scp096State::Charging;
        assert_eq!(m.speed(), 18.5);
        m.modifiers.limit = 10.;
        assert_eq!(m.speed(), 10.);
    }
    #[test]
    fn disguise_changes_skeleton_sprint_and_stamina_but_preserves_other_modifiers() {
        for (role, disguise, expected) in [
            (Role::Scp3114, None, 0.82),
            (Role::Scp3114, Some(Role::ClassD), 0.9),
            (Role::Scp953, Some(Role::ClassD), 0.9),
            (Role::Scp049, None, 1.),
        ] {
            let mut motor = Motor::new(settings(role).unwrap(), role, Default::default());
            let config = sl_config::GameConfig::default();
            let mut stamina = 1.;
            motor.state = 3;
            motor.modifiers.usage = 2.;
            motor.apply_disguise(disguise);
            motor.update_stamina(&config, 3., &mut stamina);
            motor.update_stamina(&config, 1., &mut stamina);
            assert!((stamina - expected).abs() < 1e-6, "{role:?} {stamina}");
            if role == Role::Scp3114 {
                let source = settings(disguise.unwrap_or(role)).unwrap();
                assert_eq!(motor.speeds[2..4], source.speeds[2..4]);
                motor.apply_disguise(None);
                assert_eq!(motor.speeds, settings(role).unwrap().speeds);
            }
        }
    }
    #[test]
    fn sprint_exhaustion_and_regeneration() {
        let config = sl_config::GameConfig::default();
        let mut motor = human();
        motor.state = 3;
        let mut stamina = 1.;
        assert!(!motor.update_stamina(&config, 3., &mut stamina));
        for _ in 0..21 {
            motor.update_stamina(&config, 1., &mut stamina);
        }
        assert_eq!(motor.state, 2);
        assert_eq!(stamina, 0.);
        assert!(motor.update_stamina(&config, 1., &mut stamina));
    }
    #[test]
    fn pro_builder_floors_support_players_in_all_939_variants() {
        for key in [419181, 419554, 421455] {
            let room = Scene::room(key, [0.; 3]);
            let mut motor = human();
            let mut pos = [0., 2., 0.];
            for _ in 0..60 {
                motor.step(&room, &mut pos, [0.; 3], 1. / 60.);
            }
            assert!(motor.grounded && pos[1] > 0., "{key} {pos:?}");
        }
    }

    #[test]
    fn active_time_runs_for_roles_without_stamina() {
        let mut motor = Motor::new(settings(Role::Scp049).unwrap(), Role::Scp049, SpawnPoint::default());
        for _ in 0..4 {
            motor.update_stamina(&Default::default(), 0.5, &mut 1.);
        }
        assert_eq!(motor.active_time(), 2.);
    }

    #[test]
    fn placed_room_floors_support_role_spawns() {
        use RoleTypeId::*;
        let mut map = Layout::generate(1);
        let mut rng = crate::unity_random::UnityRandom::seed(1);
        map.build_scene();
        for role in [
            ClassD,
            Scientist,
            FacilityGuard,
            Scp173,
            Scp049,
            Scp096,
            Scp939,
            Scp106,
            Scp953,
        ] {
            let (mut pos, point) = map.spawn_with(role, &mut rng).unwrap();
            let start = pos;
            let mut motor = Motor::new(settings(role).unwrap(), role, point);
            for _ in 0..30 {
                motor.advance(&map, &mut pos, 1. / 60., 1);
            }
            // Probe the floor independently of the standing capsule. Spawn
            // bounds already contain transform positions, including on HCZ's
            // lower levels. The solver must also recover initial overlap.
            let floor = Scratch::default()
                .sweep(
                    &map.scene,
                    &Ball::new(0.08),
                    start.into(),
                    -Vector::y() * 3.,
                    0.,
                )
                .unwrap();
            let floor_y = start[1] - floor.fraction * 3. - 0.08;
            let [height, _, _, _, skin, _] = motor.controller();
            // Like in the original, a capsule that starts within the skin stays
            // at its height.
            let gap = pos[1] - floor_y - height * 0.5;
            assert!(
                (-0.005..skin + 0.005).contains(&gap),
                "{role:?}: {pos:?} is {gap} above the floor"
            );
            assert!(
                motor.grounded && (pos[1] - start[1]).abs() < 1.,
                "{role:?} {start:?} -> {pos:?}"
            );
        }
    }
    #[test]
    fn grounded_transform_includes_skin_and_jump_uses_two_gravity_half_steps() {
        let scene = scene(&[([0., -0.5, 0.], [4., 0.5, 4.], 0.)]);
        let mut m = human();
        let mut pos = [0., 1., 0.];
        let dt = 0.05;
        m.step(&scene, &mut pos, [0., 0.91, 0.], dt);
        assert!((pos[1] - 0.96).abs() < 0.001);
        let ground = pos[1];
        m.jump = true;
        for i in 1..=5 {
            let t = i as f32 * dt;
            let target = [0., ground + 4.9 * t - 9.8 * t * t, 0.];
            m.step(&scene, &mut pos, target, dt);
            assert!(!m.grounded);
            assert!((pos[1] - target[1]).abs() < 0.001);
        }
    }

    #[test]
    fn hard_landings_respect_spawn_immunity() {
        let scene = scene(&[([0., -0.5, 0.], [4., 0.5, 4.], 0.)]);
        for (height, immune) in [(7., true), (7., false), (14., false)] {
            let mut motor = human();
            motor.grounded = false;
            if !immune {
                motor.immunity = 0.;
            }
            let mut pos = [0., height + 0.9, 0.];
            for _ in 0..100 {
                motor.step(&scene, &mut pos, [0., 0.9, 0.], 1. / 60.);
            }
            assert!(motor.grounded);
            if immune {
                assert_eq!(motor.landing_damage, None);
            } else if height < 10. {
                assert!(motor.landing_damage.is_some_and(|h| h > 0. && h < 100.));
            } else {
                assert!(motor.landing_damage.unwrap() >= 100.);
            }
        }
    }
    #[test]
    fn stairs_and_wall() {
        let scene = scene(&[
            ([0., -0.5, 0.], [8., 0.5, 3.], 0.),
            ([1., 0.09, 0.], [0.5, 0.09, 2.], 0.),
            ([2.5, 0.18, 0.], [1., 0.18, 2.], 0.),
            ([3., 1., 0.], [0.1, 2., 2.], 0.),
        ]);
        let mut motor = human();
        let mut pos = [0., 0.9, 0.];
        for _ in 0..65 {
            motor.step(&scene, &mut pos, [4., 0.9, 0.], 1. / 60.);
        }
        assert!(
            (2.45..2.50).contains(&pos[0]) && (pos[1] - 1.32).abs() < 0.02,
            "{pos:?}"
        );
        assert!(motor.grounded);
    }
    #[test]
    fn slope_limit_and_drop() {
        for (angle, climb) in [(25f32, true), (60., false)] {
            let scene = scene(&[
                ([-3., -0.5, 0.], [3., 0.5, 3.], 0.),
                (
                    [0., -0.1 / angle.to_radians().cos(), 0.],
                    [4., 0.1, 3.],
                    angle,
                ),
            ]);
            let mut motor = human();
            let mut pos = [-0.6, 0.9, 0.];
            for _ in 0..48 {
                motor.step(&scene, &mut pos, [3., 0.9, 0.], 1. / 60.);
            }
            assert_eq!(pos[0] > 1. && pos[1] > 1.35, climb, "{pos:?}");
        }
        let scene = scene(&[
            ([-2., -0.5, 0.], [2., 0.5, 3.], 0.),
            ([0., -4.5, 0.], [6., 0.5, 3.], 0.),
        ]);
        let mut motor = human();
        let mut pos = [-0.6, 0.9, 0.];
        for _ in 0..25 {
            motor.step(&scene, &mut pos, [2., 0.9, 0.], 1. / 60.);
        }
        assert!(!motor.grounded && pos[1] < 0.8, "{pos:?}");
        for _ in 0..56 {
            motor.step(&scene, &mut pos, [2., 0.9, 0.], 1. / 60.);
        }
        assert!(motor.grounded && (pos[1] + 3.04).abs() < 0.01, "{pos:?}");
    }
}
