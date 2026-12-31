//! ElevatorManager registration, chamber motion and movable relative waypoints.
use super::{
    geometry::{pose, slot, Pose, Slot},
    rigs::{Animator, Instance},
    tables, Initial, Layout, Spawn, Vec3,
};
use crate::{
    roles::SpawnPoint,
    world::{Behaviour, Component},
    World,
};
use rapier3d::prelude::*;
use serde::Deserialize;
use sl_core::{ComponentMeta, Identity, Server};
use sl_mirror::{NetworkWriter, Result};
use sl_plugin::api::{Elevator, Player};
use std::collections::BTreeMap;

mod commands;
mod spawning;
pub(super) use spawning::Conditional;

// Collider id, panel origin and verification point, all prefab-local.
pub(super) type Panel = (u8, Vec3, Vec3);
type Curve = Vec<[f32; 4]>;
#[derive(Deserialize)]
pub(super) struct Prefab {
    asset: u32,
    geometry_key: Option<u32>,
    stop_scale: Option<Vec3>,
    length_scale: Option<f32>,
    arrival_level: Option<usize>,
    reset_level: Option<usize>,
    padding: Option<f32>,
    height_offset: Option<f32>,
    center: Vec3,
    half: Vec3,
    offset: Vec3,
    rotation: [f32; 4],
    random: bool,
    close: f32,
    open: f32,
    travel: f32,
    teleport: f32,
    lag: f32,
    turn: f32,
    translation: Curve,
    rotation_curve: Curve,
    departure: Curve,
    arrival: Curve,
    panels: Vec<Panel>,
    parts: Vec<(String, f32)>,
    /// StandardElevatorChamber._doorAnimator or
    /// DiagonalCargoElevatorChamber._sequenceAnimator.
    rig: Option<Instance>,
    /// DiagonalCargoElevatorChamber: the bone that holds the ElevatorWaypoint,
    /// _animatorTicksWhileActive and _boundsScaleOverTravel.
    carrier: Option<u8>,
    ticks: Option<u32>,
    shrink: Option<crate::templates::Curve>,
}
/// Half the size no ElevatorPanel reaches.
const PANEL: f32 = 0.5;
/// TimeManager "Fixed Timestep".
const FIXED_STEP: f32 = 0.02;
fn sample(keys: &Curve, t: f32) -> f32 {
    let i = keys.partition_point(|k| k[0] < t).clamp(1, keys.len() - 1);
    let [start, a, _, outgoing] = keys[i - 1];
    let [end, b, incoming, _] = keys[i];
    let span = end - start;
    let t = ((t - start) / span).clamp(0., 1.);
    let u = 1. - t;
    a * u * u * (1. + 2. * t)
        + b * t * t * (1. + 2. * u)
        + span * t * u * (u * outgoing - t * incoming)
}
pub(super) struct DoorState(pub(super) Vec<u8>);
impl Behaviour for DoorState {
    fn serialize(&self, w: &mut NetworkWriter, initial: bool, dirty: u64) -> Result<()> {
        if initial {
            w.write_bytes(&self.0);
        } else {
            w.write_u64(dirty & 3);
            if dirty & 1 != 0 {
                w.write_u8(self.0[0]);
            }
            if dirty & 2 != 0 {
                w.write_bytes(&self.0[1..3]);
            }
        }
        Ok(())
    }
}
struct ChamberState {
    group: i32,
    destination: u8,
    waypoint: u8,
}
impl Behaviour for ChamberState {
    fn serialize(&self, w: &mut NetworkWriter, initial: bool, dirty: u64) -> Result<()> {
        if initial {
            w.write_i32(self.group);
        } else {
            w.write_u64(dirty & 2);
        }
        if initial || dirty & 2 != 0 {
            w.write_u8(self.destination);
        }
        if initial {
            w.write_u8(self.waypoint);
        }
        Ok(())
    }
}

pub(super) struct Stop {
    net: u32,
    component: usize,
    door: Pose,
    target: Pose,
    top: Vector<f32>,
    bottom: Vector<f32>,
    panels: Vec<(u8, Point<f32>)>,
    locks: u16,
    exterior: Exterior,
}
/// The BasicDoor state of an ElevatorDoor. Its interrupt threshold is zero, so
/// every new target reaches the driver at once.
struct Exterior {
    root: Pose,
    /// AnimatorDoorDriver, or None for a DelegatedDoorDriver.
    animator: Option<Animator>,
    open: bool,
    /// CollisionsDisablingReasons.DoorClosing.
    closing: bool,
    exact: f32,
    posed: bool,
}
impl Exterior {
    fn new(root: Pose, rig: Option<Instance>) -> Self {
        Exterior {
            root,
            animator: rig.map(Animator::new),
            open: false,
            closing: false,
            exact: 0.,
            posed: false,
        }
    }
    /// BasicDoor.AnticheatPassageApproved with the default thresholds.
    fn passable(&self) -> bool {
        self.exact > 0.7 || (!self.open && self.exact > 0.2)
    }
}
/// The Animator inside a chamber.
struct Inner {
    animator: Animator,
    slot: Slot,
    posed: bool,
    /// DiagonalCargoElevatorChamber: _animatorRemainingTicks, _prevSequence
    /// and the rest of the last fixed step.
    ticks: u32,
    sequence: i32,
    remainder: f32,
}
/// ElevatorAutoReturn.TopIdleDurationThresholdSeconds.
const AUTO_RETURN: f32 = 5.;
type Groups = BTreeMap<i32, Vec<Stop>>;
// A stopped sequence (elapsed == None) is Ready. Otherwise elapsed is
// relative to the current phase, with both movement phases sharing a clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Starting,
    Closing,
    MovingAway,
    Arriving,
    Opening,
}
pub(crate) struct Chamber {
    pub(crate) group: i32,
    spawning: spawning::Spawning,
    prefab: &'static Prefab,
    net: u32,
    component: usize,
    waypoint: u8,
    stops: Vec<Stop>,
    from: usize,
    to: usize,
    elapsed: Option<f32>,
    phase: Phase,
    queued: Option<usize>,
    /// SequenceElapsed while Ready.
    idle: f32,
    dynamic_lock: bool,
    pose: Pose,
    handles: Vec<ColliderHandle>,
    delta: Option<Pose>,
    inner: Option<Inner>,
    /// How the sequence animation displaces the waypoint.
    carried: Pose,
    /// The square of the distance from `pose` up to which it can hold anything.
    reach: f32,
}
impl Prefab {
    fn reach(&self) -> f32 {
        // The curve that shrinks the bounds stays below two.
        let scale = self.stop_scale.unwrap_or([1.; 3]).into_iter().fold(self.length_scale.unwrap_or(1.).abs().max(1.), |a, b| a * b.abs().max(1.));
        let reach = Vector::from(self.center).norm() + Vector::from(self.half).norm() * scale * 2. + 0.1;
        reach * reach
    }
}
impl Chamber {
    /// ElevatorAutoReturn sits on the chambers of SCP-914 and the cargo lift.
    fn returns(&self) -> bool {
        matches!(self.prefab.asset, 1939239137 | 1323017091)
    }
    pub(crate) fn position(&self) -> Vec3 {
        self.pose.translation.vector.into()
    }
    /// The level it is at or on its way to.
    pub(crate) fn level(&self) -> usize {
        self.to
    }
    /// How many panels it has, inside and on its floors.
    #[cfg(test)]
    pub(crate) fn panel_points(&self) -> usize {
        let outside: usize = self.stops.iter().map(|s| s.panels.len()).sum();
        if self.prefab.arrival_level.is_none() { self.prefab.panels.len() + outside } else { 0 }
    }
    pub(crate) fn levels(&self) -> usize {
        self.stops.len()
    }
    /// The reasons any of its doors is locked for.
    pub(crate) fn locks(&self) -> u16 {
        self.stops.iter().fold(0, |bits, stop| bits | stop.locks)
    }
    /// ElevatorChamber.IsReadyForUserInput with this DestinationDoor.
    pub(crate) fn at(&self, level: usize) -> bool {
        self.elapsed.is_none() && self.queued.is_none() && self.to == level
    }
    /// ElevatorChamber.CurSequence.
    pub(crate) fn sequence(&self) -> i32 {
        match (self.elapsed, self.phase) {
            (None, _) => 5,
            (_, Phase::Starting) => 0,
            (_, Phase::Closing) => 1,
            (_, Phase::MovingAway) => 2,
            (_, Phase::Arriving) => 3,
            (_, Phase::Opening) => 4,
        }
    }
    /// SetInnerDoor. The diagonal chamber animates its sequence instead.
    fn set_inner(&mut self, open: bool) {
        let open = open && self.prefab.arrival_level.is_none_or(|a| a == self.to);
        if let Some(inner) = self.inner.as_mut().filter(|_| self.prefab.ticks.is_none()) {
            inner.animator.set(0, i32::from(open));
        }
    }
    /// The Animator update, or DiagonalCargoElevatorChamber.FixedUpdate.
    fn animate(&mut self, scene: &mut super::geometry::Scene, dt: f32) {
        let (sequence, moving) = (self.sequence(), matches!(self.phase, Phase::MovingAway | Phase::Arriving));
        let moving = moving && self.elapsed.is_some();
        let Some(inner) = &mut self.inner else {
            return;
        };
        let mut moved = !std::mem::replace(&mut inner.posed, true) || moving;
        if let Some(ticks) = self.prefab.ticks {
            if inner.sequence != sequence || moving {
                inner.ticks = ticks;
                inner.sequence = sequence;
                inner.animator.set(0, self.to as i32);
                inner.animator.set(1, sequence);
            }
            inner.remainder += dt;
            while inner.remainder >= FIXED_STEP {
                inner.remainder -= FIXED_STEP;
                if inner.ticks > 0 {
                    inner.ticks -= 1;
                    moved |= inner.animator.tick(FIXED_STEP);
                }
            }
        } else {
            moved |= inner.animator.tick(dt);
        }
        if moved {
            let posed = inner.animator.posed();
            if self.prefab.carrier.is_some() {
                self.carried = posed.carry(self.prefab.carrier);
            }
            scene.animate(&inner.slot, &self.pose, &posed);
        }
    }
    pub(crate) fn carry(&self, pos: &mut Vec3) {
        if let Some(delta) = self.delta {
            *pos = (delta * Point::from(*pos)).coords.into();
        }
    }
    fn anchor(&self) -> Pose {
        self.pose * self.carried * pose(self.prefab.offset, self.prefab.rotation)
    }
    fn yaw(&self) -> f32 {
        let dir = self.anchor() * Vector::z();
        dir.x.atan2(dir.z).to_degrees()
    }
    fn extents(&self) -> Vec3 {
        let mut scale = self.prefab.stop_scale.unwrap_or([1.; 3]);
        scale[0] *= self.prefab.length_scale.unwrap_or(1.);
        // _boundsScaleOverride, from UpdateMovement until SetInnerDoor.
        let shrink = match (&self.prefab.shrink, self.elapsed) {
            (Some(curve), Some(time)) if matches!(self.phase, Phase::MovingAway | Phase::Arriving) => {
                crate::templates::evaluate(curve, time / self.prefab.travel)
            }
            _ => 1.,
        };
        std::array::from_fn(|i| self.prefab.half[i] * scale[i] * shrink)
    }
    pub(super) fn relative(&self, pos: Vec3, yaw: f32) -> Option<SpawnPoint> {
        let p = Point::from(pos);
        if (self.pose.translation.vector - p.coords).norm_squared() > self.reach {
            return None;
        }
        let local = self.pose.inverse_transform_point(&p) - Point::from(self.prefab.center);
        let half = self.extents();
        if (0..3).any(|i| local[i].abs() > half[i]) {
            return None;
        }
        Some(SpawnPoint {
            waypoint: self.waypoint,
            relative: self.anchor().inverse_transform_point(&p).coords.into(),
            yaw: yaw - self.yaw(),
        })
    }
    pub(super) fn absolute(&self, relative: Vec3) -> Vec3 {
        (self.anchor() * Point::from(relative)).coords.into()
    }
    fn sample_pose(&self, seconds: f32) -> Pose {
        let p = self.prefab;
        let progress = (seconds / (p.travel - p.lag)).clamp(0., 1.);
        let arriving = self.phase == Phase::Arriving;
        let up = self.to > self.from;
        let (stop, t) = if arriving {
            (
                &self.stops[self.to],
                (progress - p.teleport) / (1. - p.teleport),
            )
        } else {
            (&self.stops[self.from], (progress / p.teleport).min(1.))
        };
        let end = if up != arriving {
            stop.top
        } else {
            stop.bottom
        };
        let start = stop.target.translation.vector;
        if !p.departure.is_empty() {
            let curve = if arriving { &p.arrival } else { &p.departure };
            return Pose::from_parts(
                start.lerp(&end, sample(curve, t)).into(),
                stop.target.rotation,
            );
        }
        let distance = if arriving {
            1. - sample(&p.translation, t)
        } else {
            1. - sample(&p.translation, 1. - t)
        };
        let turn = sample(
            &p.rotation_curve,
            (seconds / p.travel - p.turn) / (1. - 2. * p.turn),
        );
        let a = self.stops[self.from].target.rotation;
        let mut b = self.stops[self.to].target.rotation;
        if a.coords.dot(&b.coords) < 0. {
            b = Rotation::new_unchecked(-b.into_inner());
        }
        Pose::from_parts(start.lerp(&end, distance).into(), a.nlerp(&b, turn))
    }
    /// IsReadyForUserInput. The lifts of small waves never are.
    fn ready(&self) -> bool {
        self.prefab.arrival_level.is_none() && self.elapsed.is_none() && self.queued.is_none()
    }
    /// The panel a request means, the closest one with its number, and the locks of the door it belongs to if it is not inside.
    fn panel(&self, target: u32, panel: u8, player: Point<f32>) -> Option<(Point<f32>, Option<u16>)> {
        let closest = |places: &mut dyn Iterator<Item = Point<f32>>| {
            places.min_by(|a, b| (a - player).norm_squared().total_cmp(&(b - player).norm_squared()))
        };
        if target == self.net {
            let panels = self.prefab.panels.iter().filter(|p| p.0 == panel);
            return closest(&mut panels.map(|&(_, _, p)| self.pose * Point::from(p))).map(|p| (p, None));
        }
        let stop = self.stops.iter().find(|s| s.net == target)?;
        closest(&mut stop.panels.iter().filter(|p| p.0 == panel).map(|p| p.1)).map(|p| (p, Some(stop.locks)))
    }
}

impl Layout {
    fn collect_stops(groups: &mut Groups, spawn: &Spawn, net: u32) {
        for (component, part) in spawn.template.parts.iter().enumerate() {
            let Some((group, target, top, bottom)) = part.stop else {
                continue;
            };
            let (position, rotation) = part.pose.unwrap();
            let door = spawn.room_pose * pose(position, rotation);
            let point = |p: Vec3| (spawn.room_pose * Point::from(p)).coords;
            let target = Pose::from_parts(point(target).into(), door.rotation);
            // A miniwave door occurs in both its own and its parent's Mirror components.
            let stops = groups.entry(group).or_default();
            if stops.iter().any(|s| s.target == target) {
                continue;
            }
            let panels = part
                .panels
                .iter()
                .map(|&(_, origin, point)| {
                    let y = (spawn.room_pose * Point::from(origin)).y;
                    let id = (((y + 200.).abs() * 0.3).round_ties_even() as i32 + 1) as u8;
                    (id, spawn.room_pose * Point::from(point))
                })
                .collect();
            stops.push(Stop {
                net,
                component,
                door,
                panels,
                target,
                top: point(top),
                bottom: point(bottom),
                locks: u16::from_le_bytes([part.initial[1], part.initial[2]]),
                exterior: Exterior::new(spawn.room_pose, part.rig),
            });
        }
    }
    /// The lift whose ElevatorPanel a collider is.
    pub(crate) fn panel_lift(&self, collider: ColliderHandle) -> Option<usize> {
        let c = &self.scene.colliders[collider];
        let half = c.shape().as_cuboid().map(|b| b.half_extents).filter(|half| half.max() < PANEL)?;
        let holds = |p: Point<f32>| {
            let local = c.position().inverse_transform_point(&p);
            (0..3).all(|i| local[i].abs() <= half[i] + 0.02)
        };
        self.elevators.iter().position(|e| {
            let inside = e.prefab.panels.iter().any(|&(_, _, p)| holds(e.pose * Point::from(p)));
            let outside = e.stops.iter().any(|s| s.panels.iter().any(|&(_, p)| holds(p)));
            e.prefab.arrival_level.is_none() && (inside || outside)
        })
    }
    pub(crate) fn elevator(&self, id: u8) -> Option<&Chamber> {
        self.elevators.get(usize::from(id.checked_sub(1)?))
    }
    /// The lift a waypoint belongs to.
    pub(crate) fn elevator_index(&self, waypoint: u8) -> Option<usize> {
        usize::from(waypoint).checked_sub(1).filter(|i| *i < self.elevators.len())
    }
    pub(crate) fn anchor_yaw(&self, id: u8) -> f32 {
        match self.toy_waypoint(id) {
            Some(toy) => {
                let dir = toy.pose * Vector::z();
                dir.x.atan2(dir.z).to_degrees()
            }
            None => self.elevator(id).map_or(0., Chamber::yaw),
        }
    }
    /// WaypointBase.GetWorldspaceRotation. Elevators stay upright.
    pub(crate) fn anchor_rotation(&self, id: u8) -> Rotation<f32> {
        match self.toy_waypoint(id) {
            Some(toy) => toy.pose.rotation,
            None => Rotation::from_axis_angle(&Vector::y_axis(), self.anchor_yaw(id).to_radians()),
        }
    }
    /// GetWorldRotation(id, Quaternion.Euler(0, yaw, 0)).eulerAngles.y.
    pub(crate) fn world_yaw(&self, id: u8, yaw: f32) -> f32 {
        match self.toy_waypoint(id) {
            Some(toy) => heading(toy.pose.rotation * upright(yaw)),
            None => self.anchor_yaw(id) + yaw,
        }
    }
    /// GetRelativeRotation(id, Quaternion.Euler(0, yaw, 0)).eulerAngles.y.
    pub(crate) fn relative_yaw(&self, id: u8, yaw: f32) -> f32 {
        match self.toy_waypoint(id) {
            Some(toy) => heading(toy.pose.rotation.inverse() * upright(yaw)),
            None => yaw - self.anchor_yaw(id),
        }
    }
    /// Some `waypoint_delta` is not nothing.
    pub(crate) fn any_waypoint_moved(&self) -> bool {
        self.elevators.iter().any(|e| e.delta.is_some())
    }
    /// The motion of a movable waypoint in the last frame.
    pub(crate) fn waypoint_delta(&self, id: u8) -> Option<Pose> {
        self.elevator(id)?.delta
    }
}
fn upright(yaw: f32) -> Rotation<f32> {
    Rotation::from_axis_angle(&Vector::y_axis(), yaw.to_radians())
}
fn heading(rotation: Rotation<f32>) -> f32 {
    let dir = rotation * Vector::z();
    dir.x.atan2(dir.z).to_degrees()
}
pub(crate) struct StagedChamber {
    group: i32,
    stops: Vec<Stop>,
    level: usize,
    handles: Vec<ColliderHandle>,
}

impl Layout {
    // Before Mirror registration, stop.net indexes the room spawn stream.
    pub(super) fn stage_chambers(&self, scene: &mut super::geometry::Scene) -> Vec<StagedChamber> {
        let mut groups = Groups::new();
        for (index, spawn) in self.stream.iter().enumerate() {
            Self::collect_stops(&mut groups, spawn, index as u32);
        }
        let mut staged = Vec::new();
        let prefabs = &tables().chambers;
        for (group, mut stops) in groups {
            stops.sort_by(|a, b| a.target.translation.y.total_cmp(&b.target.translation.y));
            let p = prefabs.get(&group).unwrap_or(&prefabs[&-1]);

            let level = if p.random {
                crate::unity_random::stream().index(stops.len())
            } else {
                0
            };
            // Instantiate(original, null) preserves the prefab root. Even the
            // miniwave resizer is untouched until the first Update.
            let (position, rotation) = crate::facility::prefab_root(p.asset);
            scene.movable(p.asset, pose(position, rotation));
            staged.push(StagedChamber {
                group,
                stops,
                level,
                handles: Vec::new(),
            });
        }
        staged
    }

    pub(super) fn land_chambers(scene: &mut super::geometry::Scene, staged: &mut [StagedChamber]) {
        let prefabs = &tables().chambers;
        for c in staged {
            let p = prefabs.get(&c.group).unwrap_or(&prefabs[&-1]);
            c.handles = scene.movable(p.geometry_key.unwrap_or(p.asset), c.stops[c.level].target);
        }
    }
}

impl World {
    pub(super) fn spawn_chambers(
        &mut self,
        srv: &mut Server,
        staged: Vec<StagedChamber>,
        ids: &[u32],
    ) {
        let prefabs = &tables().chambers;
        for StagedChamber {
            group,
            mut stops,
            level,
            handles,
        } in staged
        {
            for stop in &mut stops {
                stop.net = ids[stop.net as usize];
            }
            let waypoint = (1 + self.layout.elevators.len()) as u8;
            let p = prefabs.get(&group).unwrap_or(&prefabs[&-1]);
            let pose = stops[level].target;
            self.set_exterior(&mut stops[level], true);
            let component = p
                .parts
                .iter()
                .position(|(name, _)| name.ends_with("ElevatorChamber"))
                .unwrap();
            let meta = p
                .parts
                .iter()
                .map(|&(_, sync_interval)| ComponentMeta {
                    sync_interval,
                    ..Default::default()
                })
                .collect();
            self.layout.pending = Some(
                (0..p.parts.len())
                    .map(|i| {
                        if i == component {
                            Component::new(ChamberState {
                                group,
                                destination: level as u8,
                                waypoint,
                            })
                        } else {
                            Component::new(Initial {
                                bytes: Vec::new(),
                                masks: 0,
                            })
                        }
                    })
                    .collect(),
            );
            let identity = Identity::new(p.asset, 0, meta)
                .with_transform(pose.translation.vector.into(), pose.rotation.coords.into())
                .named(&p.parts[component].0);
            let net = srv.spawn(identity, None, self);
            let inner = p.rig.map(|rig| Inner {
                animator: Animator::new(rig),
                slot: slot(rig, &pose),
                posed: false,
                ticks: 0,
                sequence: -1,
                remainder: 0.,
            });
            let mut chamber = Chamber {
                group,
                spawning: Default::default(),
                prefab: p,
                net,
                component,
                waypoint,
                stops,
                from: level,
                to: level,
                elapsed: None,
                phase: Phase::Starting,
                queued: None,
                idle: 0.,
                dynamic_lock: false,
                pose,
                handles,
                delta: None,
                inner,
                carried: Pose::identity(),
                reach: p.reach(),
            };
            chamber.set_inner(true);
            self.layout.elevators.push(chamber);
        }
    }

    /// ElevatorDoor.NetworkTargetState with the DoorVariant collider state.
    fn set_exterior(&mut self, stop: &mut Stop, open: bool) {
        if stop.exterior.open == open {
            return;
        }
        let door = &mut stop.exterior;
        (door.open, door.closing) = (open, !open);
        match &mut door.animator {
            Some(animator) => animator.set(0, i32::from(open)),
            None => door.exact = f32::from(u8::from(open)),
        }
        let closing = door.closing;
        self.layout.scene.set_leaves(stop.net, stop.component, closing, false);
        self.edit::<DoorState>(stop.net, stop.component, 1).0[0] = u8::from(open);
    }
    fn set_stop(&mut self, index: usize, level: usize, open: bool) {
        let mut stops = std::mem::take(&mut self.layout.elevators[index].stops);
        self.set_exterior(&mut stops[level], open);
        self.layout.elevators[index].stops = stops;
    }

    /// Animator and BasicDoor updates of the exterior and inner doors.
    fn animate_elevators(&mut self, dt: f32) {
        let layout = &mut self.layout;
        for c in &mut layout.elevators {
            for stop in &mut c.stops {
                let door = &mut stop.exterior;
                if let Some(animator) = &mut door.animator {
                    if animator.tick(dt) || !door.posed {
                        door.posed = true;
                        layout.scene.animate(&slot(animator.instance(), &door.root), &door.root, &animator.posed());
                        door.exact = animator.exact(&door.root);
                    }
                }
                if door.closing && !door.passable() {
                    door.closing = false;
                    layout.scene.set_leaves(stop.net, stop.component, false, false);
                }
            }
            c.animate(&mut layout.scene, dt);
        }
        layout.scene.settle();
    }

    pub(crate) fn lock_elevators(&mut self, groups: &[i32], reason: u16, lock: bool) {
        for i in 0..self.layout.elevators.len() {
            let c = &self.layout.elevators[i];
            if !groups.is_empty() && !groups.contains(&c.group) {
                continue;
            }
            for j in 0..c.stops.len() {
                self.lock_lift_stop(i, j, reason, lock);
            }
        }
    }

    pub(crate) fn lock_lift_stop(&mut self, index: usize, level: usize, reason: u16, lock: bool) {
        let stop = &mut self.layout.elevators[index].stops[level];
        let old = stop.locks;
        let bits = if lock { old | reason } else { old & !reason };
        if old != bits {
            stop.locks = bits;
            let (n, k) = (stop.net, stop.component);
            self.edit::<DoorState>(n, k, 2).0[1..3].copy_from_slice(&bits.to_le_bytes());
        }
    }

    /// The ElevatorDoors whose DoorVariant.Rooms include a zone.
    pub(crate) fn lift_doors_in_zone(&self, zone: u8) -> Vec<(usize, usize)> {
        let chambers = self.layout.elevators.iter().enumerate();
        let doors = chambers.flat_map(|(i, c)| c.stops.iter().enumerate().map(move |(j, stop)| (i, j, stop)));
        doors
            .filter(|(_, _, stop)| self.layout.room_zone(stop.door.translation.vector.into()) == Some(zone))
            .map(|(i, j, _)| (i, j))
            .collect()
    }
    /// Scp079Recontainer.BeginOvercharge: only stays open during the warhead.
    pub(crate) fn lock_lift_door(&mut self, index: usize, level: usize, keep: bool) {
        if !keep {
            self.set_stop(index, level, false);
        }
        self.lock_lift_stop(index, level, super::doors::lock::NO_POWER, true);
    }
    /// Scp079Recontainer.EndOvercharge: opens where the chamber waits.
    pub(crate) fn release_lift_door(&mut self, index: usize, level: usize) {
        self.lock_lift_stop(index, level, super::doors::lock::NO_POWER, false);
        if self.layout.elevators[index].at(level) {
            self.set_stop(index, level, true);
        }
    }
    #[cfg(test)]
    pub(crate) fn lift_door(&self, index: usize, level: usize) -> (bool, u16) {
        let stop = &self.layout.elevators[index].stops[level];
        (stop.exterior.open, stop.locks)
    }

    fn update_dynamic_lock(&mut self, index: usize) {
        let c = &self.layout.elevators[index];
        let (active, destination) = (c.dynamic_lock, c.to);
        for level in 0..c.stops.len() {
            self.lock_lift_stop(
                index,
                level,
                super::doors::lock::ADMIN_COMMAND,
                active && level != destination,
            );
        }
    }

    pub(crate) fn queue_destination(&mut self, index: usize, destination: usize) {
        let c = &mut self.layout.elevators[index];
        if c.elapsed.is_some() {
            c.queued = Some(destination);
        } else if c.to != destination {
            self.move_chamber(index, destination);
        } else {
            c.queued = None;
        }
    }

    pub(crate) fn evacuate_lifts(&mut self, groups: &[i32]) {
        for index in 0..self.layout.elevators.len() {
            let c = &mut self.layout.elevators[index];
            if !groups.contains(&c.group) || c.to == 1 || c.stops.len() < 2 {
                continue;
            }
            self.queue_destination(index, 1);
        }
    }

    /// ElevatorDoor.ServerInteract and ElevatorChamber.ServerInteract.
    pub(crate) fn interact_elevator(&mut self, srv: &mut Server, player: u32, target: u32, panel: u8) {
        let Some(at) = srv.identity(player).map(|id| Point::from(id.position)) else {
            return;
        };
        let lifts = self.layout.elevators.iter().enumerate();
        let Some((index, (point, outside))) = lifts.filter(|(_, c)| c.stops.len() >= 2).find_map(|(i, c)| Some((i, c.panel(target, panel, at)?))) else {
            return;
        };
        if !self.verify_facility_interaction(srv, player, point.into()) {
            return;
        }
        let c = &self.layout.elevators[index];
        if !c.ready() || c.stops[c.to].locks != 0 || outside.is_some_and(|locks| locks != 0) {
            return;
        }
        let destination = (c.to + 1) % c.stops.len();
        let (by, elevator) = (Player(player), Elevator(index as u32));
        if allowed!(self, srv, PlayerInteractingElevator { player: by, elevator }) {
            self.move_chamber(index, destination);
            tell!(self, srv, PlayerInteractedElevator { player: by, elevator });
        }
    }

    /// Scp079ElevatorStateChanger.ServerProcessCmd after the aux check: the
    /// rooms of every door in the group and, when the door in the camera's
    /// room was open, its position for OnServerElevatorDoorClosed.
    pub(crate) fn computer_elevator(&mut self, group: u8, room: usize) -> Option<(Vec<usize>, Option<Vec3>)> {
        let index = self.layout.elevators.iter().position(|c| {
            c.group == i32::from(group)
                && c.prefab.arrival_level.is_none()
                && c.elapsed.is_none()
                && c.queued.is_none()
                && c.stops.len() >= 2
                && c.stops.iter().any(|stop| stop.locks == 0)
                && c.stops.iter().any(|stop| {
                    self.layout.room_at(stop.door.translation.vector.into()) == Some(room)
                })
        })?;
        let chamber = &self.layout.elevators[index];
        let rooms: Vec<usize> = chamber
            .stops
            .iter()
            .filter_map(|stop| self.layout.room_at(stop.door.translation.vector.into()))
            .collect();
        let first = chamber
            .stops
            .iter()
            .position(|stop| self.layout.room_at(stop.door.translation.vector.into()) == Some(room))?;
        // A ready chamber holds the doors of its current stop open.
        let closed = (first == chamber.to).then(|| chamber.stops[first].door.translation.vector.into());
        self.move_chamber(index, (chamber.to + 1) % chamber.stops.len());
        Some((rooms, closed))
    }

    /// Sends a lift to its next level, whatever its panels allow.
    #[cfg(test)]
    pub(crate) fn send_elevator(&mut self, waypoint: u8) {
        let index = usize::from(waypoint) - 1;
        let c = &self.layout.elevators[index];
        self.move_chamber(index, (c.to + 1) % c.stops.len());
    }
    fn move_chamber(&mut self, index: usize, destination: usize) {
        let c = &mut self.layout.elevators[index];
        c.queued = None;
        c.from = c.to;
        c.to = destination;
        c.phase = Phase::Starting;
        // A mini-wave travels directly out of its closed holding stop.
        c.elapsed = Some(if c.prefab.arrival_level == Some(destination) {
            c.prefab.close
        } else {
            0.
        });
        let (net, component, dest, from) = (c.net, c.component, c.to, c.from);
        self.set_stop(index, from, false);
        self.edit::<ChamberState>(net, component, 2).destination = dest as u8;
    }
    /// ElevatorSquish.Update for the PitKiller below a chamber: None for the
    /// pits of the map, else whether it is active, and the RPC target.
    pub(crate) fn squisher(&self, pit: ColliderHandle) -> Option<(bool, u32, Option<u8>)> {
        let c = self.layout.elevators.iter().find(|c| c.handles.contains(&pit))?;
        let component = c.prefab.parts.iter().position(|p| p.0 == "ElevatorSquish");
        Some((c.to == 0 && c.phase == Phase::Arriving, c.net, component.map(|i| i as u8)))
    }
    #[cfg(test)]
    pub(crate) fn arrive_at_bottom(&mut self, pit: ColliderHandle) {
        let c = self.layout.elevators.iter_mut().find(|c| c.handles.contains(&pit)).unwrap();
        (c.to, c.phase) = (0, Phase::Arriving);
    }
    pub(crate) fn update_elevators(&mut self, srv: &mut Server, dt: f32) {
        // One that waits does not move in this frame.
        let anchors: Vec<_> = self.layout.elevators.iter().map(|c| c.elapsed.map(|_| c.anchor())).collect();
        self.move_elevators(srv, dt);
        self.animate_elevators(dt);
        for (c, before) in self.layout.elevators.iter_mut().zip(anchors) {
            // ElevatorWaypoint.OnMoved.
            if let (Some(_), Some(before)) = (c.delta, before) {
                c.delta = Some(c.anchor() * before.inverse());
            }
        }
    }
    fn move_elevators(&mut self, srv: &mut Server, dt: f32) {
        for i in 0..self.layout.elevators.len() {
            let c = &mut self.layout.elevators[i];
            c.delta = None;
            let Some(previous) = c.elapsed else {
                c.idle += dt;
                let back = c.returns() && c.to != 0 && c.idle >= AUTO_RETURN && c.stops[c.to].locks == 0;
                if let Some(destination) = c.queued.take() {
                    self.queue_destination(i, destination);
                } else if back {
                    self.move_chamber(i, 0);
                }
                continue;
            };
            let p = c.prefab;
            let time = previous + dt;
            c.elapsed = Some(time);
            // UpdateSequence advances at most one phase per frame. A door
            // boundary restarts the stopwatch, whereas teleporting does not.
            match c.phase {
                Phase::Starting if time >= p.lag => {
                    c.elapsed = Some(0.);
                    c.phase = if p.arrival_level == Some(c.to) {
                        Phase::MovingAway
                    } else {
                        Phase::Closing
                    };
                    c.set_inner(false);
                    if c.phase == Phase::Closing {
                        continue;
                    }
                }
                Phase::Closing if time >= p.close => {
                    c.phase = Phase::MovingAway;
                    c.elapsed = Some(0.);
                }
                Phase::Opening if time >= p.open + p.lag => {
                    c.elapsed = None;
                    c.idle = 0.;
                    c.phase = Phase::Starting;
                    continue;
                }
                Phase::MovingAway | Phase::Arriving => {}
                _ => continue,
            }
            if c.elapsed == Some(0.) && c.phase == Phase::MovingAway {
                continue;
            }
            let travel = p.travel - p.lag;
            let arrived = c.phase == Phase::Arriving && time >= travel;
            c.pose = if arrived {
                c.stops[c.to].target
            } else {
                c.sample_pose(time)
            };
            if c.phase == Phase::MovingAway && time >= travel * p.teleport {
                c.phase = Phase::Arriving;
            }
            c.delta = Some(Pose::identity());
            self.layout
                .scene
                .relocate(p.geometry_key.unwrap_or(p.asset), &c.handles, c.pose);
            if let Some(identity) = srv.identity_mut(c.net) {
                identity.position = c.pose.translation.vector.into();
                identity.rotation = c.pose.rotation.coords.into();
            }
            if arrived {
                c.phase = Phase::Opening;
                c.elapsed = Some(0.);
                c.set_inner(true);
                let (to, dynamic) = (c.to, c.dynamic_lock);
                self.set_stop(i, to, true);
                if dynamic {
                    self.update_dynamic_lock(i);
                }
            }
        }
    }
}

/// PickupStandardPhysics parents a resting pickup to the chamber waypoint.
#[cfg(test)]
#[tokio::test]
async fn pickups_ride_the_chamber_they_rest_in() {
    use crate::inventory::{pickups::Info, ItemType};
    let mut l = crate::test_support::Lobby::new(1, Default::default()).await;
    l.world.generate_layout(&mut l.server, 1);
    let chamber = l.world.layout.elevators.iter().position(|c| c.stops.len() == 2 && c.prefab.arrival_level.is_none());
    let chamber = chamber.unwrap();
    let c = &l.world.layout.elevators[chamber];
    let (from, to) = (c.anchor(), 1 - c.to);
    let info = Info { kind: ItemType::Medkit, serial: 900, weight: 0.8, flags: 0 };
    let spawn = (from * Point::new(0.3, 0.5, 0.2)).coords;
    let net = l.world.spawn_pickup(&mut l.server, info, spawn.into(), [0., 0., 0., 1.], |_| {}).unwrap();
    for _ in 0..200 {
        l.world.update_pickups(&mut l.server, 0.02);
    }
    let local = |l: &crate::test_support::Lobby| {
        let body = &l.world.inventory.pickups.bodies[&net];
        assert!(body.sleeping, "{body:?}");
        l.world.layout.elevators[chamber].anchor().inverse() * Point::from(body.position)
    };
    let rest = local(&l);
    l.world.move_chamber(chamber, to);
    for _ in 0..1000 {
        l.world.update_elevators(&mut l.server, 0.02);
        l.world.update_pickups(&mut l.server, 0.02);
    }
    let end = l.world.layout.elevators[chamber].anchor();
    assert!((end.translation.vector - from.translation.vector).norm() > 5.);
    assert!((local(&l) - rest).norm() < 0.1, "{rest:?} {:?}", local(&l));
}

#[cfg(test)]
#[tokio::test]
async fn idle_chambers_return_to_their_first_level() {
    let mut l = crate::test_support::Lobby::new(1, Default::default()).await;
    l.world.generate_layout(&mut l.server, 1);
    let lift = l.world.layout.elevators.iter().position(Chamber::returns).unwrap();
    let until = |l: &mut crate::test_support::Lobby, secs: f32| {
        for _ in 0..(secs * 10.) as usize {
            l.world.move_elevators(&mut l.server, 0.1);
        }
        (l.world.layout.elevators[lift].to, l.world.layout.elevators[lift].elapsed.is_none())
    };
    until(&mut l, 60.);
    l.world.move_chamber(lift, 1);
    while l.world.layout.elevators[lift].elapsed.is_some() {
        l.world.move_elevators(&mut l.server, 0.1);
    }
    assert_eq!(until(&mut l, 4.5), (1, true));
    // A locked destination door holds it there.
    let locks = std::mem::replace(&mut l.world.layout.elevators[lift].stops[1].locks, 8);
    assert_eq!(until(&mut l, 2.), (1, true));
    l.world.layout.elevators[lift].stops[1].locks = locks;
    assert_eq!(until(&mut l, 0.2), (0, false));
}

#[cfg(test)]
#[tokio::test]
async fn evacuation_queues_a_return_and_preserves_other_lock_reasons() {
    let mut l = crate::test_support::Lobby::new(
        0,
        sl_config::GameConfig {
            map_seed: 1,
            ..Default::default()
        },
    )
    .await;
    let world = &mut l.world;
    world.spawn_host(&mut l.server);
    let i = world
        .layout
        .elevators
        .iter()
        .position(|c| c.group == 2)
        .unwrap();
    if world.layout.elevators[i].to == 0 {
        world.move_chamber(i, 1);
        for _ in 0..200 {
            world.update_elevators(&mut l.server, 0.05);
        }
    }
    world.move_chamber(i, 0);
    world.lock_elevators(&[2], 4, true);
    world.lock_elevators(&[2], 0x10, true);
    world.evacuate_lifts(&[2]);
    assert_eq!(world.layout.elevators[i].queued, Some(1));
    for _ in 0..200 {
        world.update_elevators(&mut l.server, 0.05);
    }
    assert_eq!(world.layout.elevators[i].to, 1);
    world.lock_elevators(&[2], 0x10, false);
    for stop in &world.layout.elevators[i].stops {
        assert_eq!(stop.locks, 4);
        let door = world.get::<DoorState>(stop.net, stop.component).unwrap();
        let mut delta = NetworkWriter::new();
        door.serialize(&mut delta, false, 2).unwrap();
        assert_eq!(delta.as_slice(), &[2, 0, 0, 0, 0, 0, 0, 0, 4, 0]);
    }
}

#[cfg(test)]
#[tokio::test]
async fn riding_a_turning_elevator() {
    use crate::{
        roles::{PlayerRoleManager, RoleTypeId},
        Game,
    };
    use sl_netlib::{NetConfig, NetManager};
    let (net, _events) = NetManager::start(NetConfig {
        port: 0,
        bind_v4: std::net::Ipv4Addr::LOCALHOST,
        bind_v6: None,
        ..Default::default()
    })
    .await
    .unwrap();
    let mut srv = Server::new(net.clone(), Default::default());
    let mut world = World::new(
        sl_config::GameConfig {
            online_mode: false,
            ..Default::default()
        },
        Default::default(),
        Default::default(),
    );
    world.generate_layout(&mut srv, 1);
    srv.on_transport_connected(0, "127.0.0.1:2222".parse().unwrap(), &mut world);
    world.on_add_player(&mut srv, 1);
    let player = srv.connection(1).unwrap().identity.unwrap();
    // Gate A01 changes both yaw and zone, whichever floor Unity picked at startup.
    assert_eq!(world.layout.elevators.len(), 20);
    assert!(world.layout.elevators.iter().all(|c| c.stops.len() == 2));
    let c = &world.layout.elevators[0];
    assert_eq!(c.stops.len(), 2);
    assert!(
        c.stops[0]
            .target
            .rotation
            .angle_to(&c.stops[1].target.rotation)
            > 1.
    );
    let waypoint = c.waypoint;
    assert_eq!(waypoint, 1);
    let initial_level = c.to;
    let destination = 1 - initial_level;
    let point = SpawnPoint {
        waypoint,
        relative: [0.23, 0.95, -0.25],
        yaw: 47.,
    };
    let target = c.net;
    let panel = c.prefab.panels[0].0;
    let expected = c.stops[destination].target;
    let mut cmd = target.to_le_bytes().to_vec();
    cmd.push(panel);
    world.server_set_role(
        &mut srv,
        player,
        PlayerRoleManager {
            role: RoleTypeId::ClassD,
            point,
            ..Default::default()
        },
    );
    srv.on_transport_connected(1, "127.0.0.1:2223".parse().unwrap(), &mut world);
    world.on_add_player(&mut srv, 2);
    let observer = srv.connection(2).unwrap().identity.unwrap();
    world.sessions.get_mut(&observer).unwrap().user = None; // Capture each delta directly.
                                                            // The client sends look in the received waypoint frame, even on look-only frames.
    let mut input = NetworkWriter::new();
    input.write_u8(32 | 2);
    input.write_u16(point.horizontal());
    input.write_u16(9876);
    world.apply_input(
        player,
        crate::movement::Input::read(&mut sl_mirror::NetworkReader::new(input.as_slice())).unwrap(),
    );
    world.on_command(&mut srv, 1, player, 18, (-1093998769i32) as u16, &cmd);
    assert_eq!(world.layout.elevator(waypoint).unwrap().to, destination);
    let mut initial = NetworkWriter::new();
    world
        .get::<ChamberState>(target, 0)
        .unwrap()
        .serialize(&mut initial, true, 0)
        .unwrap();
    assert_eq!(
        initial.as_slice(),
        &[0, 0, 0, 0, destination as u8, waypoint]
    );
    let mut delta = NetworkWriter::new();
    world
        .get::<ChamberState>(target, 0)
        .unwrap()
        .serialize(&mut delta, false, 2)
        .unwrap();
    assert_eq!(
        delta.as_slice(),
        &[2, 0, 0, 0, 0, 0, 0, 0, destination as u8]
    );
    // Emit a quantized waypoint-relative position every client Update. The
    // chamber changes world zones while the rider rests in its local frame.
    let report = |world: &mut World, point: SpawnPoint| {
        let mut bytes = NetworkWriter::new();
        bytes.write_u8(64 | 2);
        point.write_position(&mut bytes);
        world.apply_input(
            player,
            crate::movement::Input::read(&mut sl_mirror::NetworkReader::new(bytes.as_slice()))
                .unwrap(),
        );
    };
    for i in 0..300 {
        if i > 0 {
            report(&mut world, point);
            world.update_movement(&mut srv, 1. / 20.);
            assert!(
                crate::movement::tests::outgoing(&mut srv, 1, crate::movement::OVERRIDE).is_empty(),
                "unexpected override at {i}"
            );
        }
        let p = world.current_role(player).unwrap().point;
        assert_eq!(p.waypoint, waypoint, "frame {i} {p:?}");
        assert_eq!(p.horizontal(), point.horizontal());
        let msg = world.position_message(&mut srv, observer, &[player, observer]);
        if i == 0 {
            assert_eq!(msg.as_slice()[6], waypoint);
            assert_eq!(&msg.as_slice()[13..15], &point.horizontal().to_le_bytes());
            assert_eq!(&msg.as_slice()[15..], &9876u16.to_le_bytes());
        } else {
            assert_eq!(msg.as_slice()[5] & 32, 0);
        }
        let absolute = SpawnPoint {
            yaw: world.layout.anchor_yaw(waypoint) + f32::from(point.horizontal()) * 360. / 65535.,
            ..point
        };
        assert_eq!(
            &world.role_pack(&srv, observer).as_slice()[16..18],
            &absolute.horizontal().to_le_bytes()
        );
        assert!(
            (p.relative[0] - 0.23).abs() < 0.03
                && (p.relative[2] + 0.25).abs() < 0.03
                && (p.relative[1] - 0.9).abs() < 0.15,
            "frame {i} {p:?}"
        );
    }
    let c = world.layout.elevator(waypoint).unwrap();
    assert_eq!(c.pose, expected);
    let id = srv.identity(player).unwrap();
    let yaw = pose(id.position, id.rotation).rotation;
    assert!(
        yaw.angle_to(
            &(expected.rotation
                * Rotation::from_axis_angle(&Vector::y_axis(), point.yaw.to_radians()))
        ) < 0.001
    );
    let mini = world
        .layout
        .elevators
        .iter_mut()
        .find(|c| c.prefab.geometry_key == Some(0x3000000e))
        .unwrap();
    assert!((mini.prefab.stop_scale.unwrap()[1] - 0.8887466).abs() < 1e-5);
    assert!(!mini.handles.is_empty());
    let inside = mini.absolute([2., 0.91, 0.]);
    assert!(mini.relative(inside, 0.).is_some());
    assert!(mini.relative(mini.absolute([0., 2.60, 0.]), 0.).is_none());
    let waypoint = mini.waypoint;
    let point = SpawnPoint {
        waypoint,
        relative: [0.12, 0.91, 0.],
        yaw: 0.,
    };
    mini.from = 0;
    mini.to = 1;
    mini.elapsed = Some(0.);
    world.server_set_role(
        &mut srv,
        player,
        PlayerRoleManager {
            role: RoleTypeId::ClassD,
            point,
            ..Default::default()
        },
    );
    let mut live = point.relative;
    live[0] += 0.00213;
    srv.identity_mut(player).unwrap().position =
        world.layout.elevator(waypoint).unwrap().absolute(live);
    for i in 0..180 {
        report(&mut world, point);
        world.update_movement(&mut srv, 0.05);
        let p = world.current_role(player).unwrap().point;
        assert_eq!(p.waypoint, waypoint, "miniwave {i} {p:?}");
        assert!((p.relative[0] - live[0]).abs() < 0.0015, "frame {i} {p:?}");
        assert!(
            crate::movement::tests::outgoing(&mut srv, 1, crate::movement::OVERRIDE).is_empty()
        );
    }
    let mini = world.layout.elevator(waypoint).unwrap();
    assert_eq!(mini.pose, mini.stops[1].target);
    let outside = mini.absolute([3.2, 0.9, 0.]);
    srv.identity_mut(player).unwrap().position = outside;
    world.update_movement(&mut srv, 0.05);
    assert_ne!(world.current_role(player).unwrap().point.waypoint, waypoint);
    net.stop();
}

#[cfg(test)]
#[tokio::test]
async fn plugins_can_keep_somebody_from_sending_a_chamber() {
    use crate::plugins::tests::Spy;
    use sl_plugin::events::{PlayerInteractedElevator, PlayerInteractingElevator};
    let mut l = crate::test_support::Lobby::new(1, Default::default()).await;
    l.world.generate_layout(&mut l.server, 1);
    let id = l.players[0];
    l.set_role(id, crate::roles::RoleTypeId::ClassD);
    let spy = Spy::new(&mut l);
    let lift = l.world.layout.elevators.iter().position(|c| c.stops.len() == 2 && c.prefab.arrival_level.is_none()).unwrap();
    let c = &l.world.layout.elevators[lift];
    let (panel, _, point) = c.prefab.panels[0];
    let (net, before, at) = (c.net, c.to, c.pose * Point::from(point));
    l.world.override_position(&mut l.server, id, at.into());
    spy.on(|e: &mut PlayerInteractingElevator| e.cancel());
    l.interact(id, net, panel);
    assert_eq!(spy.took::<PlayerInteractingElevator>()[0].elevator, Elevator(lift as u32));
    assert_eq!(l.world.layout.elevators[lift].to, before);
    assert!(spy.took::<PlayerInteractedElevator>().is_empty());
    spy.on(|_: &mut PlayerInteractingElevator| {});
    l.interact(id, net, panel);
    assert_eq!(l.world.layout.elevators[lift].to, 1 - before);
    assert_eq!(spy.took::<PlayerInteractedElevator>()[0].player, Player(id));
}
