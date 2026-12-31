//! Shared server camera, VisionInformation, movement history and hit feedback.
use super::{Motor, SpawnPoint, World};
use crate::{join::FIXED_STEP, layout::Layout, state::AspectRatioSync};
use rapier3d::prelude::Vector;
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, NetworkReader, NetworkWriter};
use sl_plugin::api::Player;

#[derive(Default)]
pub(super) struct Trace {
    samples: [Option<SpawnPoint>; 15],
    timeline: std::collections::VecDeque<(f64, Vector<f32>)>,
    clock: usize,
    cooldown: u8,
}

impl Trace {
    /// MovementTracer samples in world space for targets without a client claim.
    fn sample(&mut self, now: f64, position: Vector<f32>) {
        if let Some(&(time, last)) = self.timeline.back() {
            if now < time || now - time > 0.4 || (last - position).norm_squared() > 50. * 50. {
                self.timeline.clear();
            } else if now == time {
                self.timeline.pop_back();
            }
        }
        if self.timeline.len() >= 32 {
            self.timeline.pop_front();
        }
        self.timeline.push_back((now, position));
    }

    pub(super) fn rewind(&self, when: f64, now: f64, current: Vector<f32>) -> Vector<f32> {
        if when >= now || now - when > 0.400001 {
            return current;
        }
        let mut next = (now, current);
        for &(time, position) in self.timeline.iter().rev() {
            if next.0 - time > 0.4 || (next.1 - position).norm_squared() > 50. * 50. {
                return current;
            }
            if time <= when {
                let t = ((when - time) / (next.0 - time)) as f32;
                return position.lerp(&next.1, t);
            }
            next = (time, position);
        }
        next.1
    }

    fn record(&mut self, layout: &Layout, pos: [f32; 3]) {
        if self.cooldown > 0 {
            self.cooldown -= 1;
            return;
        }
        self.clock = (self.clock + 1) % self.samples.len();
        self.samples[self.clock] = layout.relative(pos, 0.).map(|mut p| {
            p.relative = p.relative.map(|v| (v * 256.) as i16 as f32 / 256.);
            p
        });
        self.cooldown = 3;
    }

    pub(super) fn closest(
        &self,
        layout: &Layout,
        fallback: [f32; 3],
        claim: [f32; 3],
        seconds: f32,
        forecast: Option<[f32; 3]>,
        ignore_teleports: bool,
    ) -> [f32; 3] {
        let (lo, hi) = self.bounds(layout, fallback, seconds, ignore_teleports);
        std::array::from_fn(|i| {
            let extra = forecast.map_or(lo[i], |p| p[i]);
            crate::clamp(claim[i], lo[i].min(extra), hi[i].max(extra))
        })
    }

    /// MovementTracer.GenerateBounds. Reconstruct relative samples at query time.
    fn bounds(
        &self,
        layout: &Layout,
        fallback: [f32; 3],
        seconds: f32,
        ignore_teleports: bool,
    ) -> ([f32; 3], [f32; 3]) {
        let count = if seconds <= 0. {
            0
        } else {
            ((seconds / FIXED_STEP / 4.).floor() as usize).clamp(1, 15)
        };
        let mut range: Option<([f32; 3], [f32; 3])> = None;
        for i in 0..count {
            // C# advances by size-1 on underflow.
            let idx = if i > self.clock {
                self.clock + 14 - i
            } else {
                self.clock - i
            };
            let Some(p) = self.samples[idx] else { break };
            // ElevatorWaypoint is IMovableWaypoint only. AdminToyWaypoint is
            // the only IBacktrackableWaypoint, and without plugins a spawned
            // toy never moves, so its history is its current pose.
            let Some(position) = layout.absolute(p.waypoint, p.relative) else {
                continue;
            };
            let (lo, hi) = range.get_or_insert((position, position));
            if !ignore_teleports {
                let nearest: [f32; 3] = std::array::from_fn(|i| crate::clamp(position[i], lo[i], hi[i]));
                if (Vector::from(position) - Vector::from(nearest)).norm_squared() > 50. * 50. {
                    break;
                }
            }
            for i in 0..3 {
                lo[i] = lo[i].min(position[i]);
                hi[i] = hi[i].max(position[i]);
            }
        }
        range.unwrap_or((fallback, fallback))
    }
}

impl Motor {
    pub(super) fn forward(&self, layout: &Layout) -> Vector<f32> {
        let (s, c) = self.yaw(layout).to_radians().sin_cos();
        let (v, h) = (f32::from(self.look[1]) / 65535. * 176. - 88.)
            .to_radians()
            .sin_cos();
        Vector::new(s * h, v, c * h)
    }
}

impl World {
    /// NetworkConnection.remoteTimeStamp is on the sender's local clock.
    /// Translate batch deltas via the last time snapshot and cap rewind at
    /// FpcBacktracker's target window even for stale or malformed batches.
    pub(super) fn attack_time(&self, srv: &Server, id: u32) -> f64 {
        let now = srv.local_time();
        let Some(c) = self.sessions.get(&id).and_then(|s| srv.connection(s.conn)) else {
            return now;
        };
        let sent = c.last_time_snapshot.map_or(now, |(remote, local)| {
            local + (c.remote_time_stamp - remote)
        }) - 0.5 * c.rtt.value;
        if sent.is_finite() { sent.clamp(now - 0.4, now) } else { now }
    }

    pub(crate) fn record_traces(&mut self, srv: &Server) {
        for (&id, m) in &mut self.movement.motors {
            if let Some(identity) = srv.identity(id) {
                m.trace.sample(srv.local_time(), identity.position.into());
                m.trace.record(&self.layout, identity.position);
            }
        }
    }

    /// PlayerCameraReference: position and rotation (yaw, then pitch) of an FPC.
    pub(crate) fn camera_pose(
        &self,
        srv: &Server,
        id: u32,
    ) -> Option<(Vector<f32>, rapier3d::na::UnitQuaternion<f32>)> {
        let m = self.movement.motors.get(&id)?;
        let pitch = f32::from(m.look[1]) / 65535. * 176. - 88.;
        let yaw = m.yaw(&self.layout).to_radians();
        let rotation = rapier3d::na::UnitQuaternion::from_axis_angle(&Vector::y_axis(), yaw)
            * rapier3d::na::UnitQuaternion::from_axis_angle(&Vector::x_axis(), -pitch.to_radians());
        Some((self.camera(srv, id)?, rotation))
    }

    /// ReferenceHub.GenerateTracerBounds of the hub positions.
    pub(crate) fn tracer_bounds(&self, srv: &Server, id: u32, seconds: f32) -> (Vector<f32>, Vector<f32>) {
        let position = srv.identity(id).map_or([0.; 3], |i| i.position);
        let (lo, hi) = self
            .movement
            .motors
            .get(&id)
            .map_or((position, position), |m| m.trace.bounds(&self.layout, position, seconds, false));
        (Vector::from(lo), Vector::from(hi))
    }

    /// FpcMotor.Tracer.GenerateBounds(seconds, ignoreTeleports: true).
    pub(super) fn tracer_bounds_ignoring_teleports(
        &self,
        srv: &Server,
        id: u32,
        seconds: f32,
    ) -> (Vector<f32>, Vector<f32>) {
        let position = srv.identity(id).map_or([0.; 3], |i| i.position);
        let (lo, hi) = self
            .movement
            .motors
            .get(&id)
            .map_or((position, position), |m| m.trace.bounds(&self.layout, position, seconds, true));
        (Vector::from(lo), Vector::from(hi))
    }

    /// FpcMotor.Velocity of an FPC role.
    pub(crate) fn hub_velocity(&self, id: u32) -> Vector<f32> {
        self.movement
            .motors
            .get(&id)
            .map_or_else(Vector::zeros, |m| Vector::from(m.velocity))
    }

    pub(super) fn camera(&self, srv: &Server, id: u32) -> Option<Vector<f32>> {
        let m = self.movement.motors.get(&id)?;
        Some(Vector::from(srv.identity(id)?.position) + Vector::y() * m.camera_height())
    }

    pub(super) fn sees(
        &self,
        srv: &Server,
        id: u32,
        target: Vector<f32>,
        radius: f32,
        range: f32,
        mask: u128,
    ) -> bool {
        self.vision(srv, id, target, radius, range, true, Some(mask), false)
    }

    /// VisionInformation.GetVisionInformation(...).IsLooking with explicit
    /// fog, line-of-sight and darkness switches.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn vision(
        &self,
        srv: &Server,
        id: u32,
        target: Vector<f32>,
        radius: f32,
        range: f32,
        fog: bool,
        line_of_sight: Option<u128>,
        darkness: bool,
    ) -> bool {
        let Some(start) = self.camera(srv, id) else {
            return false;
        };
        let delta = target - start;
        let max = if !fog || self.layout.surface(target.into()) {
            range
        } else {
            range * 0.5
        };
        if delta.y.abs() >= 50. || delta.norm_squared() > max * max {
            return false;
        }
        let m = &self.movement.motors[&id];
        let (s, c) = m.yaw(&self.layout).to_radians().sin_cos();
        let right = Vector::new(c, 0., -s);
        let forward = m.forward(&self.layout);
        if delta.norm_squared() < radius * radius {
            let d = target - Vector::from(srv.identity(id).unwrap().position);
            if d.x * s + d.z * c <= 0. {
                return false;
            }
        } else {
            let x_edge = self.get::<AspectRatioSync>(id, 17).map_or(35., |a| a.edge);
            let z = delta.dot(&forward);
            let angle = |d: f32| (d.abs() - radius).max(0.).atan2(z).to_degrees();
            if angle(delta.dot(&right)) >= x_edge || angle(delta.dot(&forward.cross(&right))) >= 35.
            {
                return false;
            }
            if !self.scp244_visible(start, target) {
                return false;
            }
        }
        if let Some(mask) = line_of_sight {
            if self.layout.scene.obstructed(start.into(), target.into(), mask) {
                return false;
            }
        }
        // VisionInformation.CheckIsInDarkness.
        !(darkness
            && self.is_in_darkened_room(target.into())
            && self.effect(id, crate::inventory::effects::index::NIGHT_VISION) == 0
            && !self.emits_light(id))
    }

    /// VisionInformation.IsInView(ReferenceHub, ReferenceHub).
    pub(crate) fn in_view(&self, srv: &Server, id: u32, target: u32) -> bool {
        let Some(m) = self.movement.motors.get(&target) else {
            return false;
        };
        let Some(position) = srv.identity(target).map(|i| i.position) else {
            return false;
        };
        let range = if self.layout.surface(position) { 60. } else { 30. };
        let mask = crate::layout::geometry::VISION;
        self.vision(srv, id, position.into(), m.body().1, range, false, Some(mask), true)
    }

    /// StareCommand; None when the role has nothing to simulate.
    pub(crate) fn simulate_stare(
        &mut self,
        srv: &mut Server,
        id: u32,
        role: crate::roles::RoleTypeId,
        duration: f32,
    ) -> Option<&'static str> {
        use crate::roles::RoleTypeId as Role;
        let now = srv.local_time();
        match role {
            Role::Scp173 => {
                self.movement.statues.get_mut(&id)?.simulated_until = now + f64::from(duration);
                Some("SCP-173 stared at successfully!")
            }
            Role::Scp0492 => {
                self.movement.motors.get_mut(&id)?.bloodlust.simulated_until = now + f64::from(duration);
                Some("SCP-049-2 targeting a fake human successfully!")
            }
            Role::Scp096 => {
                self.try_enable_rage_input(srv, id, f64::from(duration));
                Some("SCP-096's rage cycle has begun, you can now ENRAGE!")
            }
            _ => None,
        }
    }

    pub(super) fn read_hub(
        &self,
        reader: &mut NetworkReader<'_>,
    ) -> sl_mirror::Result<Option<u32>> {
        let mut player = 0;
        loop {
            let byte = reader.read_u8()?;
            player += i32::from(byte);
            if byte != 255 {
                break;
            }
        }
        Ok(self
            .sessions
            .keys()
            .copied()
            .find(|&id| player != 0 && self.player_id(id) == Some(player)))
    }

    pub(super) fn hitmarker(&mut self, srv: &mut Server, id: u32, audio: bool) {
        self.sized_hitmarker(srv, id, 1., audio);
    }

    /// Hitmarker.CheckHitmarkerPerms: IHitmarkerPreventer effects, then roles.
    pub(crate) fn hitmarker_allowed(&self, h: &crate::damage::DamageHandler, victim: u32) -> bool {
        use crate::roles::RoleTypeId as Role;
        if self.effect(victim, super::MovementEffect::Invisible as usize) != 0 {
            return false;
        }
        let Some((role, disguise)) = self.current_role(victim).and_then(|r| Some((r.role, r.disguise?))) else {
            return true;
        };
        // Scp953Role.TryPreventHitmarker needs a finished disguise.
        !matches!(role, Role::Scp3114 | Role::Scp953)
            || (role == Role::Scp953 && !self.fox_disguised(victim))
            || self.auth.config.friendly_fire
            || crate::roles::is_enemy(h.attacker.role.team(), disguise.team())
    }

    pub(crate) fn sized_hitmarker(&mut self, srv: &mut Server, id: u32, size: f32, audio: bool) {
        self.typed_hitmarker(srv, id, size, audio, 1);
    }

    /// Hitmarker.SendHitmarkerDirectly with its HitmarkerType.
    pub(crate) fn typed_hitmarker(&mut self, srv: &mut Server, id: u32, size: f32, audio: bool, kind: i32) {
        let Some(asked) = ask!(self, srv, HitmarkerSending { player: Player(id), size: size.clamp(0., 2.55) }) else {
            return;
        };
        let size = asked.size;
        let mut w = NetworkWriter::new();
        w.write_u16(const { message_id("Hitmarker+HitmarkerMessage") });
        w.write_u8((size.clamp(0., 2.55) / 2.55 * 255.).round_ties_even() as u8);
        w.write_bool(audio);
        w.write_i32(kind);
        for (&observer, session) in &self.sessions {
            if observer == id || self.deaths.spectating.get(&observer) == Some(&id) {
                srv.send_bytes(session.conn, w.as_slice(), RELIABLE);
            }
        }
        tell!(self, srv, HitmarkerSent { player: Player(id), size });
    }
}

impl World {
    pub(super) fn read_position(&self, r: &mut NetworkReader<'_>) -> Option<[f32; 3]> {
        let wp = r.read_u8().ok()?;
        self.read_axes(r, wp)
    }
    pub(super) fn read_axes(&self, r: &mut NetworkReader<'_>, wp: u8) -> Option<[f32; 3]> {
        if wp == 0 {
            return None;
        }
        let axes = [r.read_i16().ok()?, r.read_i16().ok()?, r.read_i16().ok()?];
        self.layout.absolute(wp, axes.map(|v| f32::from(v) / 256.))
    }

    /// FpcBacktracker supplies a temporary pose for hit queries. Keep the
    /// authoritative transform intact even if damage kills the player.
    pub fn backtracked_position(
        &self,
        srv: &Server,
        id: u32,
        claimed: [f32; 3],
        backtrack: f32,
        forecast_seconds: f32,
        ignore_teleports: bool,
    ) -> Option<[f32; 3]> {
        let m = self.movement.motors.get(&id)?;
        let current = srv.identity(id)?.position;
        let forecast = if forecast_seconds > 0.
            && !self.layout.scene.obstructed(
                self.camera(srv, id)?.into(),
                claimed,
                crate::layout::geometry::VISION,
            ) {
            Some(std::array::from_fn(|i| {
                current[i] + m.velocity[i] * forecast_seconds
            }))
        } else {
            None
        };
        Some(m.trace.closest(
            &self.layout,
            current,
            claimed,
            backtrack,
            forecast,
            ignore_teleports,
        ))
    }
}

#[cfg(test)]
impl World {
    pub(crate) fn aim_motor(&mut self, id: u32, yaw: f32) {
        let current = {
            let m = self.movement.motors.get_mut(&id).unwrap();
            m.look = [0, 32767];
            m.yaw(&self.layout)
        };
        let turn = (yaw - current).rem_euclid(360.) / 360. * 65535.;
        self.movement.motors.get_mut(&id).unwrap().look[0] = turn as u16;
    }
}

/// Scp939Motor and Scp953Motor detection capsule and its downward shift.
pub(super) const LEAP_RADIUS: f32 = 0.6;

impl World {
    /// Scp939Motor.GetFrameMove and Scp953Motor.GetFrameMove: a lunge or pounce
    /// breaks the glass it is about to touch.
    pub(crate) fn leap_through_glass(&mut self, srv: &mut Server, id: u32, dt: f32) {
        if !self.lunging(id) && !self.pouncing(id) {
            return;
        }
        let (Some(m), Some(identity)) = (self.movement.motors.get(&id), srv.identity(id)) else {
            return;
        };
        let from = Vector::from(identity.position);
        let dt = dt.min(super::motor::MAX_FRAME_TIME);
        let to = from + m.frame_move(&self.layout, identity.position, dt);
        for shift in [Vector::zeros(), Vector::y() * -LEAP_RADIUS] {
            let (a, b) = (from + shift, to + shift);
            let capsule = rapier3d::prelude::Capsule::new(a.into(), b.into(), LEAP_RADIUS);
            let panes = self.layout.scene.overlap_glass(&Default::default(), &capsule);
            if !panes.is_empty() {
                self.shatter_windows(srv, panes, &self.footprint(id));
            }
        }
    }
}

pub(crate) struct Melee {
    pub(crate) camera: Vector<f32>,
    pub(crate) rotation: rapier3d::na::UnitQuaternion<f32>,
    claims: crate::HashMap<u32, Vector<f32>>,
    /// The first target the client named.
    reported: Option<u32>,
}

impl World {
    pub(crate) fn read_melee(
        &self,
        srv: &Server,
        id: u32,
        r: &mut NetworkReader<'_>,
        wp: u8,
        low_precision: bool,
    ) -> Option<Melee> {
        self.read_attack(srv, id, r, wp, low_precision, false)
    }

    /// MeleeAutoSync.ServerAttack: full rotation and a target count byte.
    pub(crate) fn read_counted_melee(
        &self,
        srv: &Server,
        id: u32,
        r: &mut NetworkReader<'_>,
        wp: u8,
    ) -> Option<Melee> {
        self.read_attack(srv, id, r, wp, false, true)
    }

    fn read_attack(
        &self,
        srv: &Server,
        id: u32,
        r: &mut NetworkReader<'_>,
        wp: u8,
        low_precision: bool,
        counted: bool,
    ) -> Option<Melee> {
        use rapier3d::na::{Quaternion, UnitQuaternion};
        let claim = self.read_axes(r, wp)?;
        let origin = Vector::from(self.backtracked_position(srv, id, claim, 0.1, 0.15, true)?);
        let mut component = || {
            if low_precision {
                r.read_i8().ok().map(|v| f32::from(v) / 127.)
            } else {
                r.read_f32().ok()
            }
        };
        let [x, y, z, w] = [component()?, component()?, component()?, component()?];
        let rotation = Quaternion::new(w, x, y, z);
        if !rotation.norm_squared().is_finite() || rotation.norm_squared() < 1e-8 {
            return None;
        }
        let camera = origin + Vector::y() * self.movement.motors.get(&id)?.camera_height();
        let mut claims = crate::HashMap::default();
        let mut reported = None;
        let mut left = if counted { usize::from(r.read_u8().ok()?) } else { usize::MAX };
        while left > 0 && r.remaining() > 0 {
            left -= 1;
            let other = self.read_hub(r).ok()?;
            let pos = self.read_position(r)?;
            // A client names everybody once. Others could keep the server busy with a single message.
            if let Some(other) = other.filter(|other| !claims.contains_key(other)) {
                reported = reported.or(Some(other));
                if let Some(pose) = self.backtracked_position(srv, other, pos, 0.4, 0., true) {
                    claims.insert(other, Vector::from(pose));
                }
            }
        }
        let when = self.attack_time(srv, id);
        for (&other, motor) in &self.movement.motors {
            if other != id && when < srv.local_time() {
                if let Some(identity) = srv.identity(other) {
                    claims.entry(other).or_insert_with(|| {
                        motor.trace.rewind(when, srv.local_time(), identity.position.into())
                    });
                }
            }
        }
        Some(Melee {
            camera,
            rotation: UnitQuaternion::new_normalize(rotation),
            claims,
            reported,
        })
    }
}
impl Melee {
    /// An attack from the authoritative poses.
    pub(crate) fn from_pose(camera: Vector<f32>, rotation: rapier3d::na::UnitQuaternion<f32>) -> Self {
        Self { camera, rotation, claims: Default::default(), reported: None }
    }
    pub(crate) fn reported(&self) -> Option<u32> {
        self.reported
    }
    #[cfg(test)]
    pub(crate) fn claim(&mut self, target: u32, center: Vector<f32>) {
        self.claims.insert(target, center);
        self.reported = Some(target);
    }
    /// The backtracked center of a target.
    pub(crate) fn center(&self, srv: &Server, other: u32) -> Option<Vector<f32>> {
        let claim = self.claims.get(&other).copied();
        claim.or_else(|| srv.identity(other).map(|i| Vector::from(i.position)))
    }
    /// Dot product of the camera forward and the direction of `center`.
    pub(crate) fn dot(&self, center: Vector<f32>) -> f32 {
        (center - self.camera).normalize().dot(&(self.rotation * Vector::z()))
    }
    /// Glass found by ScpAttackAbilityBase.DetectDestructibles is damaged once
    /// per collider, next to any detected player. Returns AttackResult.AttackedObject.
    pub(crate) fn strike_windows(
        &self,
        world: &mut World,
        srv: &mut Server,
        id: u32,
        offset: f32,
        size: f32,
        damage: f32,
    ) -> u8 {
        let center = self.camera + self.rotation * Vector::z() * offset;
        let mut panes = world.layout.scene.glass_in_sphere(center, size);
        panes.retain(|pane| world.layout.scene.pane_visible(self.camera, pane));
        if panes.is_empty() {
            return 0;
        }
        let attacker = world.footprint(id);
        for pane in panes {
            world.damage_window(srv, pane.window, damage, Some(&attacker));
        }
        1
    }

    /// Damages the first pane of DetectDestructibles that can be damaged.
    pub(crate) fn strike_window(&self, world: &mut World, srv: &mut Server, id: u32, offset: f32, size: f32, damage: f32) -> bool {
        let center = self.camera + self.rotation * Vector::z() * offset;
        let mut panes = world.layout.scene.glass_in_sphere(center, size);
        panes.retain(|pane| world.layout.scene.pane_visible(self.camera, pane));
        let attacker = world.footprint(id);
        panes.iter().any(|pane| world.damage_window(srv, pane.window, damage, Some(&attacker)))
    }

    /// ScpAttackAbilityBase.DetectDestructibles: any hitbox inside the attack
    /// sphere whose CenterOfMass is visible, then the primary-target ordering.
    pub(crate) fn score(
        &self,
        world: &World,
        srv: &Server,
        other: u32,
        offset: f32,
        size: f32,
    ) -> Option<(f32, f32)> {
        let (center, sphere) = (self.center(srv, other)?, self.camera + self.rotation * Vector::z() * offset);
        // Most others are somewhere else, and to pose them takes far longer than this.
        let reach = world.hitbox_reach(other, world.movement.motors.get(&other)?.scale) + size;
        if (center - sphere).norm_squared() > reach * reach {
            return None;
        }
        let boxes = world.hitboxes(other, center)?;
        let detected = boxes
            .overlap_sphere(sphere, size)
            .into_iter()
            .any(|i| {
                !world.layout.scene.obstructed(
                    self.camera.into(),
                    boxes.center(i).into(),
                    crate::layout::geometry::ATTACK,
                )
            });
        detected.then(|| self.order(world, srv, other)).flatten()
    }

    /// FpcExtensionMethods.GetDot and SqrDistanceTo, as compared by GetPrimaryTarget.
    pub(crate) fn order(&self, world: &World, srv: &Server, other: u32) -> Option<(f32, f32)> {
        let (half, radius) = world.movement.motors.get(&other)?.body();
        let delta = self.center(srv, other)? - self.camera;
        let mut local = self.rotation.inverse_transform_vector(&delta);
        local.x = (local.x.abs() - radius * 0.5).max(0.);
        local.y = (local.y.abs() - half).max(0.);
        Some((
            local.try_normalize(1e-5).map_or(0., |v| v.z),
            -delta.norm_squared(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{roles::RoleTypeId as Role, test_support::Lobby};

    #[tokio::test]
    async fn scp_attacks_and_leaps_break_glass_next_to_players() {
        let mut l = Lobby::new(1, Default::default()).await;
        let id = l.players[0];
        l.world.generate_layout(&mut l.server, 1);
        l.set_role(id, Role::Scp939);
        let (window, from, dir) = l.world.exposed_window();
        l.look_along(id, from, dir);
        let (camera, rotation) = l.world.camera_pose(&l.server, id).unwrap();
        let attack = Melee::from_pose(camera, rotation);
        let health = l.world.window_health(window);
        assert_eq!(attack.strike_windows(&mut l.world, &mut l.server, id, 0.8, 1., 1.), 1);
        assert_eq!(l.world.window_health(window), health - 1.);
        // Walking next to the glass leaves it alone, lunging breaks it.
        l.world.leap_through_glass(&mut l.server, id, 0.02);
        assert!(l.world.window_health(window) > 0.);
        l.world.force_lunge(id);
        l.world.leap_through_glass(&mut l.server, id, 0.02);
        assert!(l.world.window_health(window) <= 0.);
        assert_eq!(attack.strike_windows(&mut l.world, &mut l.server, id, 0.8, 0.1, 1.), 0);
    }

    #[test]
    fn interpolates_unclaimed_targets_without_crossing_teleports() {
        let mut trace = Trace::default();
        trace.sample(1., Vector::zeros());
        trace.sample(1.1, Vector::x());
        let current = Vector::x() * 2.;
        assert!((trace.rewind(1.05, 1.2, current).x - 0.5).abs() < 0.001);
        assert_eq!(trace.rewind(0.5, 1.2, current), current);
        trace.sample(1.2, current * 100.);
        assert_eq!(trace.rewind(1.05, 1.21, current * 100.), current * 100.);
    }

    #[test]
    fn rewind_samples_every_four_ticks_and_stops_at_teleports_when_requested() {
        let layout = Layout::generate(1);
        let pos = |x| layout.absolute(32, [x, 0., 0.]).unwrap();
        let mut trace = Trace::default();
        let current = pos(70.);
        for step in 0..=8 {
            let x = match step {
                0 => 0.,
                4 => 68.,
                8 => 69.,
                _ => 50.,
            };
            trace.record(&layout, pos(x));
        }
        assert_eq!(
            trace.closest(&layout, current, pos(0.), 0., None, true),
            current
        );
        // Tracer.Record quantizes against the nearest waypoint, which can
        // change during the teleport. Each axis loses less than one unit.
        for (seconds, ignore, expected) in [(0.1, true, 69.), (0.4, false, 68.)] {
            let result = trace.closest(&layout, current, pos(0.), seconds, None, ignore);
            for (actual, expected) in result.into_iter().zip(pos(expected)) {
                assert!((actual - expected).abs() < 1. / 256.);
            }
        }
        assert_eq!(
            trace.closest(&layout, current, pos(0.), 0.4, None, true),
            pos(0.)
        );
    }

    #[tokio::test]
    async fn forecast_requires_unobstructed_view_and_never_moves_authoritative_pose() {
        use rapier3d::prelude::ColliderBuilder;
        let mut l = Lobby::new(1, Default::default()).await;
        let id = l.players[0];
        l.set_role(id, Role::ClassD);
        let current = l.server.identity(id).unwrap().position;
        let mut claim = current;
        claim[0] += 4.;
        l.world.movement.motors.get_mut(&id).unwrap().velocity = [10., 0., 0.];
        let rewind = |l: &Lobby| {
            l.world
                .backtracked_position(&l.server, id, claim, 0., 0.15, true)
                .unwrap()
        };
        assert_eq!(rewind(&l)[0], current[0] + 1.5);
        let scene = &mut l.world.layout.scene;
        scene.colliders.insert(
            ColliderBuilder::cuboid(0.1, 3., 3.)
                .translation(Vector::from(current) + Vector::x() * 2.)
                .user_data(crate::layout::geometry::DEFAULT_LAYER),
        );
        scene.queries.update(&scene.colliders);
        assert_eq!(rewind(&l), current);
        assert_eq!(l.server.identity(id).unwrap().position, current);
    }
}
