//! The Animators and RollerDoorDrivers that move colliders on the server,
//! sampled from their clips by tools/asset-dump/animation.py.
use super::{
    geometry::{pose, Pose},
    Vec3,
};
use crate::templates::{evaluate, Curve};
use rapier3d::na::{UnitQuaternion, Vector3};
use serde::Deserialize;
use std::sync::OnceLock;

/// Index into the instances of rigs.json: one Animator layer of one prefab.
pub(crate) type Instance = u16;

#[derive(Clone, Copy)]
struct Motion {
    offset: Vector3<f32>,
    turn: UnitQuaternion<f32>,
}
impl Motion {
    fn blend(&self, to: &Self, t: f32) -> Self {
        let (a, mut b) = (self.turn.into_inner(), to.turn.into_inner());
        if a.coords.dot(&b.coords) < 0. {
            b = -b;
        }
        Motion {
            offset: self.offset.lerp(&to.offset, t),
            turn: UnitQuaternion::new_normalize(a.lerp(&b, t)),
        }
    }
}
/// Uniform keys over the clip, or a single key for a constant curve.
struct Track<T>(Vec<T>);
impl<T: Copy> Track<T> {
    fn sample(&self, t: f32, blend: impl Fn(&T, &T, f32) -> T) -> T {
        let at = t.clamp(0., 1.) * (self.0.len() - 1) as f32;
        let i = (at as usize).min(self.0.len().saturating_sub(2));
        match self.0.get(i + 1) {
            Some(next) => blend(&self.0[i], next, at - i as f32),
            None => self.0[i],
        }
    }
}
type Extents = [f32; 6];
fn mix(a: &Extents, b: &Extents, t: f32) -> Extents {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}
struct Clip {
    length: f32,
    looped: bool,
    bones: Vec<Track<Motion>>,
    boxes: Vec<Track<Extents>>,
}
struct Transition {
    to: usize,
    duration: f32,
    /// Duration in seconds rather than relative to the source state.
    fixed: bool,
    offset: f32,
    exit: Option<f32>,
    /// Parameter, AnimatorConditionMode and threshold.
    conditions: Vec<(usize, u8, f32)>,
}
struct State {
    clip: Option<usize>,
    speed: f32,
    transitions: Vec<Transition>,
}
/// Bone and Animator frame position of a transform.
type Probe = (Option<usize>, Vector3<f32>);
struct Rig {
    /// Parent bone and resting pivot in the Animator frame.
    bones: Vec<(Option<usize>, Vector3<f32>)>,
    clips: Vec<Clip>,
    states: Vec<State>,
    any: Vec<Transition>,
    start: usize,
    /// BasicDoor._stateMoveable and _stateStator with the exact state range.
    probe: Option<([Probe; 2], f32, f32)>,
    /// RollerDoorDriver _openAnimation, _closeAnimation, _pryAnimation and
    /// _pryAuthorityOverTime.
    curves: Option<[Curve; 4]>,
}
struct Data {
    rigs: Vec<Rig>,
    instances: Vec<(usize, Pose)>,
}

pub(crate) fn prepare() {
    data();
}
fn data() -> &'static Data {
    type RawProbe = (i32, Vec3);
    type RawTransition = (usize, f32, bool, f32, Option<f32>, Vec<(usize, u8, f32)>);
    #[derive(Deserialize)]
    struct RawClip {
        length: f32,
        r#loop: bool,
        bones: Vec<Vec<Vec<f32>>>,
        boxes: Vec<Vec<Extents>>,
    }
    #[derive(Deserialize)]
    struct RawRig {
        bones: Vec<(i32, Vec3)>,
        clips: Vec<RawClip>,
        states: Vec<(i32, f32, Vec<RawTransition>)>,
        any: Vec<RawTransition>,
        start: usize,
        probe: Option<(RawProbe, RawProbe, f32, f32)>,
        curves: Option<[Curve; 4]>,
    }
    #[derive(Deserialize)]
    struct Raw {
        rigs: Vec<RawRig>,
        instances: Vec<(usize, Vec3, [f32; 4])>,
    }
    static DATA: OnceLock<Data> = OnceLock::new();
    DATA.get_or_init(|| {
        let raw: Raw = serde_json::from_str(include_str!("../../../../data/rigs.json")).unwrap();
        let index = |i: i32| usize::try_from(i).ok();
        let motion = |v: Vec<f32>| Motion {
            offset: Vector3::new(v[0], v[1], v[2]),
            turn: v.get(3..7).map_or_else(UnitQuaternion::identity, |q| {
                UnitQuaternion::new_normalize(rapier3d::na::Quaternion::new(q[3], q[0], q[1], q[2]))
            }),
        };
        let transitions = |list: Vec<RawTransition>| {
            let map = |(to, duration, fixed, offset, exit, conditions)| Transition {
                to,
                duration,
                fixed,
                offset,
                exit,
                conditions,
            };
            list.into_iter().map(map).collect::<Vec<_>>()
        };
        let rig = |r: RawRig| Rig {
            bones: r.bones.into_iter().map(|(p, v)| (index(p), v.into())).collect(),
            clips: r
                .clips
                .into_iter()
                .map(|c| Clip {
                    length: c.length.max(1e-3),
                    looped: c.r#loop,
                    bones: c.bones.into_iter().map(|t| Track(t.into_iter().map(motion).collect())).collect(),
                    boxes: c.boxes.into_iter().map(Track).collect(),
                })
                .collect(),
            states: r
                .states
                .into_iter()
                .map(|(clip, speed, list)| State {
                    clip: index(clip),
                    speed,
                    transitions: transitions(list),
                })
                .collect(),
            any: transitions(r.any),
            start: r.start,
            probe: r.probe.map(|(a, b, min, max)| {
                ([a, b].map(|(bone, p)| (index(bone), p.into())), min, max)
            }),
            curves: r.curves,
        };
        Data {
            rigs: raw.rigs.into_iter().map(rig).collect(),
            instances: raw.instances.into_iter().map(|(i, p, q)| (i, pose(p, q))).collect(),
        }
    })
}

/// The pose of every bone and animated box of an instance.
pub(crate) struct Posed {
    frame: Pose,
    bones: Vec<Pose>,
    boxes: Vec<Extents>,
}
impl Posed {
    fn new(instance: Instance, motions: &[Motion], boxes: Vec<Extents>) -> Self {
        let (rig, frame) = &data().instances[usize::from(instance)];
        let mut bones: Vec<Pose> = Vec::with_capacity(motions.len());
        let rig = &data().rigs[*rig];
        for ((parent, pivot), m) in rig.bones.iter().zip(motions) {
            let own = Pose::from_parts((pivot + m.offset).into(), m.turn) * Pose::translation(-pivot.x, -pivot.y, -pivot.z);
            bones.push(match parent {
                Some(p) if *p < bones.len() => bones[*p] * own,
                _ => own,
            });
        }
        Posed { frame: *frame, bones, boxes }
    }
    /// How a bone displaces root-relative resting poses.
    pub(crate) fn carry(&self, bone: Option<u8>) -> Pose {
        match bone.and_then(|b| self.bones.get(usize::from(b))) {
            Some(b) => self.frame * b * self.frame.inverse(),
            None => Pose::identity(),
        }
    }
    /// Root-relative center and half extents of an animated BoxCollider.
    pub(crate) fn extents(&self, index: u8) -> (Vector3<f32>, Vector3<f32>) {
        let [x, y, z, a, b, c] = self.boxes[usize::from(index)];
        let center = self.frame * rapier3d::na::Point3::new(x, y, z);
        (center.coords, Vector3::new(a, b, c))
    }
}

#[derive(Clone, Copy)]
struct Play {
    state: usize,
    /// Normalized time.
    time: f32,
}
#[derive(Clone, Copy)]
struct Fade {
    into: Play,
    elapsed: f32,
    duration: f32,
}

/// An Animator layer with the parameters its transitions read.
#[derive(Clone)]
pub(crate) struct Animator {
    instance: Instance,
    rig: &'static Rig,
    params: [i32; 2],
    play: Play,
    fade: Option<Fade>,
    /// Nothing moves until a parameter changes.
    idle: bool,
}
/// The PryGate trigger of the gate controllers.
pub(crate) const PRY: usize = 1;

impl Animator {
    pub(crate) fn new(instance: Instance) -> Self {
        let rig = &data().rigs[data().instances[usize::from(instance)].0];
        Animator {
            instance,
            rig,
            params: [0; 2],
            play: Play { state: rig.start, time: 0. },
            fade: None,
            idle: false,
        }
    }
    pub(crate) fn set(&mut self, param: usize, value: i32) {
        self.params[param] = value;
        self.idle = false;
    }
    fn length(&self, state: usize) -> f32 {
        let state = &self.rig.states[state];
        state.clip.map_or(1., |c| self.rig.clips[c].length) / state.speed.abs().max(1e-3)
    }
    fn next(&self) -> Option<&'static Transition> {
        let rig = self.rig;
        let met = |t: &&'static Transition| {
            t.exit.is_none_or(|exit| self.play.time >= exit)
                && t.conditions.iter().all(|&(param, mode, threshold)| {
                    let v = self.params[param] as f32;
                    match mode {
                        1 => v != 0.,
                        2 => v == 0.,
                        3 => v > threshold,
                        4 => v < threshold,
                        6 => v == threshold,
                        _ => v != threshold,
                    }
                })
        };
        rig.any
            .iter()
            .filter(|t| t.to != self.play.state)
            .find(met)
            .or_else(|| rig.states[self.play.state].transitions.iter().find(met))
    }
    /// One Animator update. Returns false while nothing can move.
    pub(crate) fn tick(&mut self, dt: f32) -> bool {
        if self.idle {
            return false;
        }
        if self.fade.is_none() {
            if let Some(t) = self.next() {
                if t.conditions.iter().any(|c| c.0 == PRY && c.1 == 1) {
                    self.params[PRY] = 0;
                }
                let duration = if t.fixed { t.duration } else { t.duration * self.length(self.play.state) };
                let into = Play { state: t.to, time: t.offset };
                self.fade = Some(Fade { into, elapsed: 0., duration });
            } else if self.settled() {
                self.idle = true;
                return false;
            }
        }
        self.play.time += dt / self.length(self.play.state);
        if let Some(mut fade) = self.fade {
            fade.into.time += dt / self.length(fade.into.state);
            fade.elapsed += dt;
            if fade.elapsed >= fade.duration {
                self.play = fade.into;
                self.fade = None;
            } else {
                self.fade = Some(fade);
            }
        }
        true
    }
    /// A finished or constant clip. One more update shows its last frame.
    fn settled(&self) -> bool {
        self.rig.states[self.play.state].clip.is_none_or(|c| {
            let clip = &self.rig.clips[c];
            (!clip.looped && self.play.time >= 1.)
                || (clip.bones.iter().all(|t| t.0.len() == 1) && clip.boxes.iter().all(|t| t.0.len() == 1))
        })
    }
    fn sample(&self, play: Play) -> (Vec<Motion>, Option<&'static Clip>, f32) {
        let state = &self.rig.states[play.state];
        let Some(clip) = state.clip.map(|c| &self.rig.clips[c]) else {
            let rest = Motion { offset: Vector3::zeros(), turn: UnitQuaternion::identity() };
            return (vec![rest; self.rig.bones.len()], None, 0.);
        };
        let mut t = if clip.looped { play.time.fract() } else { play.time.min(1.) };
        // A state with a negative speed plays its clip from the end.
        if state.speed < 0. {
            t = 1. - t;
        }
        (clip.bones.iter().map(|b| b.sample(t, Motion::blend)).collect(), Some(clip), t)
    }
    pub(crate) fn posed(&self) -> Posed {
        let (mut motions, clip, t) = self.sample(self.play);
        let extents = |clip: Option<&Clip>, t| {
            clip.map(|c| c.boxes.iter().map(|b| b.sample(t, mix)).collect::<Vec<_>>()).unwrap_or_default()
        };
        let mut boxes = extents(clip, t);
        if let Some(fade) = &self.fade {
            let weight = fade.elapsed / fade.duration.max(1e-6);
            let (into, clip, t) = self.sample(fade.into);
            for (a, b) in motions.iter_mut().zip(&into) {
                *a = a.blend(b, weight);
            }
            for (a, b) in boxes.iter_mut().zip(extents(clip, t)) {
                *a = mix(a, &b, weight);
            }
        }
        Posed::new(self.instance, &motions, boxes)
    }
    pub(crate) fn instance(&self) -> Instance {
        self.instance
    }
    pub(crate) fn idle(&self) -> bool {
        self.idle
    }
    /// BasicDoor.GetExactState: Mathf.InverseLerp over DistanceFromStator.
    pub(crate) fn exact(&self, root: &Pose) -> f32 {
        let Some(([moveable, stator], min, max)) = &self.rig.probe else {
            return 0.;
        };
        let posed = self.posed();
        let at = |(bone, p): &Probe| {
            bone.map_or(*p, |b| (posed.bones[b] * rapier3d::na::Point3::from(*p)).coords)
        };
        let offset = root.rotation * posed.frame.rotation * (at(moveable) - at(stator));
        let distance = offset.x.abs() + offset.y.abs() + offset.z.abs();
        ((distance - min) / (max - min)).clamp(0., 1.)
    }
}

/// RollerDoorDriver.
#[derive(Clone)]
pub(crate) struct Roller {
    instance: Instance,
    rig: &'static Rig,
    /// SmoothBoolean ToggleOnDuration, ToggleOffDuration and its progress.
    durations: [f32; 2],
    target: bool,
    /// CurrentState, which keeps the old state until a transition ends.
    current: bool,
    progress: f32,
    playing: bool,
    /// _remainingPryDuration.
    pry: f32,
}
impl Roller {
    pub(crate) fn new(instance: Instance, durations: [f32; 2]) -> Self {
        Roller {
            instance,
            rig: &data().rigs[data().instances[usize::from(instance)].0],
            durations,
            // SmoothBoolean.Reset with DefaultValue false.
            target: false,
            current: false,
            progress: durations[1],
            playing: false,
            pry: 0.,
        }
    }
    /// SetTargetState.
    pub(crate) fn set(&mut self, open: bool) {
        if self.target != open {
            self.progress = 0.;
            self.target = open;
        }
        self.playing = true;
    }
    fn pry_length(&self) -> f32 {
        self.curve(2).last().map_or(0., |k| k.0)
    }
    /// SetPryingTrigger(true).
    pub(crate) fn pry(&mut self) {
        self.pry = self.pry_length();
        self.playing = true;
    }
    fn curve(&self, i: usize) -> &'static Curve {
        &self.rig.curves.as_ref().unwrap()[i]
    }
    fn duration(&self) -> f32 {
        self.durations[usize::from(!self.target)]
    }
    /// SmoothBoolean.TargetStateNormalized, the GetExactStateOverride.
    pub(crate) fn exact(&self) -> f32 {
        let duration = self.duration();
        let t = if duration <= 0. { 1. } else { (self.progress / duration).clamp(0., 1.) };
        if self.target {
            t
        } else {
            1. - t
        }
    }
    pub(crate) fn tick(&mut self, dt: f32) -> bool {
        if !self.playing {
            return false;
        }
        let moving = self.progress < self.duration();
        self.progress += dt;
        if moving && self.progress >= self.duration() {
            self.current = self.target;
        }
        if self.pry > 0. {
            self.pry -= dt;
        } else if self.progress >= self.duration() {
            self.playing = false;
        }
        true
    }
    pub(crate) fn idle(&self) -> bool {
        !self.playing
    }
    /// EvaluateStateFromAnimations.
    fn state(&self) -> f32 {
        // The original picks the curve with CurrentState, so a door that opens
        // follows _closeAnimation and one that closes follows _openAnimation.
        let state = evaluate(self.curve(usize::from(!self.current)), self.exact());
        if self.pry <= 0. {
            return state;
        }
        let time = self.pry_length() - self.pry;
        let pried = evaluate(self.curve(2), time);
        let from = pried.max(state);
        from + (pried - from) * evaluate(self.curve(3), time).clamp(0., 1.)
    }
    pub(crate) fn posed(&self) -> Posed {
        let t = self.state();
        let motions: Vec<_> = self.rig.clips[0].bones.iter().map(|b| b.sample(t, Motion::blend)).collect();
        Posed::new(self.instance, &motions, Vec::new())
    }
    pub(crate) fn instance(&self) -> Instance {
        self.instance
    }
}

/// An Animator whose colliders belong to a placed prefab.
pub(crate) struct Mover {
    animator: Animator,
    root: Pose,
    posed: Option<Posed>,
}
impl Mover {
    pub(crate) fn new(instance: Instance, root: Pose) -> Self {
        Mover { animator: Animator::new(instance), root, posed: None }
    }
    /// SetBool of the first parameter.
    pub(crate) fn set(&mut self, value: bool) {
        self.animator.set(0, i32::from(value));
    }
    /// The Animator update. Returns the pose it replaced when anything moved.
    pub(crate) fn update(&mut self, scene: &mut super::geometry::Scene, dt: f32) -> Option<Option<Posed>> {
        if !self.animator.tick(dt) && self.posed.is_some() {
            return None;
        }
        let posed = self.animator.posed();
        scene.animate(&super::geometry::slot(self.animator.instance(), &self.root), &self.root, &posed);
        scene.settle();
        Some(self.posed.replace(posed))
    }
    /// Whether `update` does nothing until the next `set`.
    pub(crate) fn idle(&self) -> bool {
        self.animator.idle() && self.posed.is_some()
    }
    /// How `bone` moved since `before`, in world space.
    pub(crate) fn delta(&self, before: Option<&Posed>, bone: u8) -> Pose {
        let carry = |posed: Option<&Posed>| posed.map_or_else(Pose::identity, |p| p.carry(Some(bone)));
        self.root * carry(self.posed.as_ref()) * carry(before).inverse() * self.root.inverse()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_door_reaches_both_ends_of_its_exact_state() {
        let mut checked = 0;
        for instance in 0..data().instances.len() {
            let mut animator = Animator::new(instance as u16);
            let Some((probes, ..)) = &animator.rig.probe else {
                continue;
            };
            // The gate lifts of the surface measure two parts no clip moves.
            if probes.iter().all(|p| p.0.is_none()) {
                continue;
            }
            checked += 1;
            for open in [true, false, true] {
                animator.set(0, i32::from(open));
                for _ in 0..600 {
                    animator.tick(0.02);
                }
                let exact = animator.exact(&Pose::identity());
                // The Gate A leaf of EZ stops 0.15 short of its configured range.
                assert!((exact - f32::from(u8::from(open))).abs() < 0.16, "{instance} {open} {exact}");
                assert!(!animator.tick(0.02));
            }
        }
        assert!(checked > 100);
    }

    #[test]
    fn transitions_blend_and_wait_for_the_running_one() {
        let instance = (0..data().instances.len() as u16)
            .find(|&i| {
                let a = Animator::new(i);
                a.rig.probe.is_some() && a.rig.states.len() == 2 && a.rig.states[0].transitions[0].duration == 0.25
            })
            .unwrap();
        let mut a = Animator::new(instance);
        a.set(0, 1);
        a.tick(0.1);
        assert!(a.fade.is_some());
        // A reversal during the transition waits until it ends.
        a.set(0, 0);
        a.tick(0.1);
        assert_eq!(a.fade.unwrap().into.state, 1);
        a.tick(0.1);
        a.tick(0.1);
        assert_eq!(a.fade.unwrap().into.state, 0);
    }
}
