//! The Animator of a CharacterModel: state machines, blend trees and layers of
//! data/animators.json with the clips of data/animators.bin.
//!
//! Only what moves a hitbox is evaluated. Unity's native look-at and limb IK
//! solvers are not public, so `Look` and `Reach` are approximations of them.
use crate::HashMap;
use crate::templates::Curve;
use rapier3d::{
    na::{Quaternion, UnitQuaternion},
    prelude::*,
};
use serde::Deserialize;
use std::sync::OnceLock;

type Rotation = UnitQuaternion<f32>;
const BODY_MUSCLES: usize = 55;
/// The body transform before the muscles: position xyz and rotation xyzw.
const ROOT: usize = 7;
const HUMAN: usize = ROOT + BODY_MUSCLES;
// HumanBodyBones, in Avatar order.
const HIP_L: usize = 1;
const HIP_R: usize = 2;
const SPINE: [usize; 3] = [7, 8, 9];
const NECK: usize = 10;
const HEAD: usize = 11;
const ARM_L: usize = 14;
const ARM_R: usize = 15;
const HAND_R: usize = 19;
/// Upper arm, forearm and hand of each side.
const ARMS: [[usize; 3]; 2] = [[14, 16, 18], [15, 17, 19]];

// AnimatorConditionMode.
const IF: u8 = 1;
const IF_NOT: u8 = 2;

fn unset() -> i32 {
    -1
}
#[derive(Deserialize)]
struct Transition {
    to: usize,
    duration: f32,
    /// The duration is in seconds instead of source state lengths.
    fixed: bool,
    offset: f32,
    exit: Option<f32>,
    /// CanTransitionToSelf of Any State transitions.
    own: bool,
    when: Vec<(i32, u8, f32)>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Node {
    Clip { clip: usize, duration: f32, cycle: f32, mirror: bool },
    Tree {
        kids: Vec<usize>,
        kind: u8,
        x: i32,
        #[serde(default)]
        y: i32,
        at: Vec<[f32; 2]>,
        /// The index in `Library::bands` of a tree of two parameters that is not simple.
        #[serde(skip)]
        bands: usize,
    },
}
#[derive(Deserialize)]
struct State {
    speed: f32,
    rate: i32,
    time: i32,
    /// The parameter added to the time, or none.
    #[serde(default = "unset")]
    cycle: i32,
    flip: i32,
    mirror: bool,
    /// One blend tree per layer that shares this machine.
    trees: Vec<Vec<Node>>,
    exits: Vec<Transition>,
    /// ModelCurveProviderStateMachine.Curves.
    curves: Vec<Curve>,
}
#[derive(Deserialize)]
struct Machine {
    start: usize,
    any: Vec<Transition>,
    states: Vec<State>,
    /// The layers that decide how long a cycle takes.
    #[serde(skip)]
    timed: Vec<usize>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Muscles {
    None(#[allow(dead_code)] u8),
    Bits([u32; 2]),
}
#[derive(Deserialize)]
struct Layer {
    id: u32,
    machine: usize,
    sync: usize,
    additive: bool,
    weight: f32,
    /// SyncedLayerAffectsTiming.
    timing: bool,
    body: Muscles,
    bones: Option<HashMap<u32, f32>>,
}
impl Layer {
    /// HumanPoseMask: the body transform, then the muscles.
    fn allows(&self, channel: usize) -> bool {
        match self.body {
            Muscles::None(_) => false,
            Muscles::Bits([low, high]) => {
                let bit = if channel < ROOT { 0 } else { channel - ROOT + 1 };
                (u64::from(low) | u64::from(high) << 32) >> bit & 1 == 1
            }
        }
    }
}
#[derive(Deserialize)]
pub(super) struct Controller {
    params: Vec<(String, bool, f32)>,
    layers: Vec<Layer>,
    machines: Vec<Machine>,
    /// The index of every `Often`.
    #[serde(skip)]
    often: [Option<usize>; OFTEN.len()],
    /// The index of a layer by its id modulo the length, which no two share.
    #[serde(skip)]
    by_id: Vec<Option<(u32, usize)>>,
    /// Whether how long a cycle takes depends on a parameter.
    #[serde(skip)]
    paces: Vec<bool>,
}
/// The parameters that nearly every model sets in nearly every frame.
#[derive(Clone, Copy)]
pub(super) enum Often {
    Forward,
    Strafe,
    Speed,
    Grounded,
    IsGrounded,
    ItemBlend,
    FocusDirection,
}
const OFTEN: [&str; 7] = ["Forward", "Strafe", "Speed", "Grounded", "IsGrounded", "ItemOverrideBlend", "FocusDirection"];
impl Controller {
    /// What only depends on the data.
    fn index(&mut self, bands: &mut Vec<(Vec<[f32; 2]>, Bands)>) {
        self.often = OFTEN.map(|name| self.params.iter().position(|p| p.0 == name));
        for (i, layer) in self.layers.iter().enumerate() {
            if layer.sync == 0 || layer.timing {
                self.machines[layer.machine].timed.push(i);
            }
        }
        self.paces = vec![false; self.params.len()];
        for node in self.machines.iter().flat_map(|m| &m.states).flat_map(|s| &s.trees).flatten() {
            if let Node::Tree { x, y, .. } = node {
                for i in [*x, *y].into_iter().filter_map(|i| usize::try_from(i).ok()) {
                    self.paces[i] = true;
                }
            }
        }
        let ids: Vec<u32> = self.layers.iter().map(|l| l.id).collect();
        // The first layer with an id counts.
        let first = |i: usize| !ids[..i].contains(&ids[i]);
        for size in 16.. {
            let mut slots = vec![None; size];
            let free = (0..ids.len()).filter(|&i| first(i)).all(|i| {
                slots[ids[i] as usize % size].replace((ids[i], i)).is_none()
            });
            if free {
                self.by_id = slots;
                break;
            }
        }
        for tree in self.machines.iter_mut().flat_map(|m| &mut m.states).flat_map(|s| &mut s.trees).flatten() {
            if let Node::Tree { kind, at, bands: index, .. } = tree {
                if *kind > 1 {
                    *index = bands.iter().position(|b| b.0 == *at).unwrap_or_else(|| {
                        bands.push((at.clone(), Bands::new(at)));
                        bands.len() - 1
                    });
                }
            }
        }
    }
}
#[derive(Deserialize)]
struct Bone {
    node: usize,
    mass: f32,
    pre: [f32; 4],
    post: [f32; 4],
    sign: [f32; 3],
    low: [f32; 3],
    high: [f32; 3],
    length: f32,
    muscles: [i32; 3],
}
#[derive(Deserialize)]
struct Avatar {
    nodes: Vec<AvatarNode>,
    paths: Vec<u32>,
    bones: Vec<Option<Bone>>,
    scale: f32,
    center: [f32; 3],
}
/// Prefab fields of the AnimatedCharacterModel and its subcontrollers.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Settings {
    pub damp: f32,
    pub walk: Curve,
    #[serde(default)]
    pub focus_override_anim: Curve,
    #[serde(default)]
    pub focus_params_correction_curve: Curve,
    #[serde(default)]
    pub tilt_over_time: Curve,
    #[serde(default)]
    pub tilt: f32,
    /// FoxHuntTransitionAnimation: the exit and enter curves.
    #[serde(default)]
    pub hunt: Vec<[Curve; 3]>,
    #[serde(default)]
    pub tracking: f32,
    /// PounceAnimation.RootAttachmentPoint, or HandIKPose of the grapple.
    #[serde(default)]
    pub attach: usize,
    /// The nodes of the grapple that move a Rigidbody of the victim's ragdoll.
    #[serde(default)]
    pub bodies: HashMap<String, usize>,
}
#[derive(Deserialize)]
pub(super) enum Shape {
    Box([f32; 3]),
    Capsule(usize, f32, f32),
}
type RawBox = (u8, usize, Vec<([f32; 3], Shape)>);
#[derive(Deserialize)]
pub(super) struct Rig {
    /// The node of the Animator.
    pub animator: usize,
    /// Parent, path hash, local position and rotation, lossy scale.
    nodes: Vec<RigNode>,
    pub boxes: Vec<RawBox>,
    pub settings: Settings,
    pub head: i32,
    controller: usize,
    avatar: usize,
}
struct Track {
    /// Below HUMAN, a muscle channel; then a transform curve of `bone`.
    channel: usize,
    bone: u32,
    low: f32,
    range: f32,
    offset: Option<usize>,
    /// The additive reference pose.
    reference: f32,
}
struct Clip {
    length: f32,
    looping: bool,
    human: bool,
    frames: usize,
    mirror: bool,
    cycle: f32,
    tracks: Vec<Track>,
}
/// ThirdpersonItemBase settings.
#[derive(Deserialize)]
pub(super) struct Item {
    pub kind: String,
    /// Clips by AnimState3p or by the name of the swap.
    pub clips: HashMap<String, i32>,
    pub layers: Vec<Processor>,
    #[serde(default)]
    pub body: Vec<f32>,
    #[serde(default)]
    pub reload: Vec<f32>,
    #[serde(default)]
    pub wind: Vec<f32>,
    #[serde(default)]
    pub end: Vec<f32>,
    /// EventBasedEquipperModule.DisplayBaseEquipTime.
    #[serde(default)]
    pub equip: Vec<f32>,
    #[serde(default)]
    pub look: Curve,
    /// Left hand anchors with the attachments that enable them.
    #[serde(default)]
    pub left: Vec<Anchor>,
    /// RightHandIKHandler._handRotation.
    pub right: Option<[f32; 4]>,
    #[serde(default)]
    pub hip: Vec<Push>,
    #[serde(default)]
    pub ads: Vec<Push>,
}
#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Processor {
    Hybrid(#[allow(dead_code)] String),
    /// ConfigurableLayerProcessor fields.
    Fixed(bool, f32, f32, f32, f32, Vec<u8>),
}

struct Library {
    controllers: Vec<Controller>,
    avatars: Vec<Avatar>,
    models: HashMap<String, Rig>,
    clips: Vec<Clip>,
    names: HashMap<String, Vec<usize>>,
    items: HashMap<i32, Item>,
    overrides: HashMap<String, usize>,
    /// With the places they belong to.
    bands: Vec<(Vec<[f32; 2]>, Bands)>,
}

pub(super) fn prepare() {
    library();
}
fn library() -> &'static Library {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Channel {
        Human(usize),
        Bone(String),
    }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum RawTrack {
        Curve(Channel, f32, f32, usize),
        Constant(Channel, f32),
    }
    #[derive(Deserialize)]
    struct RawClip {
        name: String,
        length: f32,
        #[serde(rename = "loop")]
        looping: bool,
        human: bool,
        frames: usize,
        mirror: bool,
        cycle: f32,
        tracks: Vec<RawTrack>,
        reference: Vec<(Channel, f32)>,
    }
    #[derive(Deserialize)]
    struct Raw {
        controllers: Vec<Controller>,
        avatars: Vec<Avatar>,
        models: HashMap<String, Rig>,
        clips: Vec<RawClip>,
        items: HashMap<i32, Item>,
        overrides: HashMap<String, usize>,
    }
    /// Transform channels follow the human ones: position xyz, rotation xyzw.
    fn channel(raw: &Channel) -> (usize, u32) {
        match raw {
            Channel::Human(i) => (*i, 0),
            Channel::Bone(name) => {
                let axis = usize::from(name.as_bytes()[1] - b'0');
                let base = if name.starts_with('p') { 0 } else { 3 };
                (HUMAN + base + axis, name[2..].parse().unwrap())
            }
        }
    }
    static LIBRARY: OnceLock<Library> = OnceLock::new();
    LIBRARY.get_or_init(|| {
        let mut raw: Raw = serde_json::from_str(include_str!("../../../../data/animators.json")).unwrap();
        let mut bands = Vec::new();
        for controller in &mut raw.controllers {
            controller.index(&mut bands);
        }
        let mut names: HashMap<String, Vec<usize>> = HashMap::default();
        for (i, clip) in raw.clips.iter().enumerate() {
            names.entry(clip.name.clone()).or_default().push(i);
        }
        let clips = raw.clips.into_iter().map(|c| {
            let references: HashMap<_, _> = c.reference.iter().map(|(k, v)| (channel(k), *v)).collect();
            let tracks = c.tracks.iter().map(|t| {
                let (key, low, range, offset) = match t {
                    RawTrack::Constant(c, v) => (channel(c), *v, 0., None),
                    RawTrack::Curve(c, low, range, offset) => (channel(c), *low, *range, Some(*offset)),
                };
                let mut track = Track { channel: key.0, bone: key.1, low, range, offset, reference: 0. };
                track.reference = references.get(&key).copied().unwrap_or_else(|| track.sample(0., c.frames));
                track
            });
            Clip {
                tracks: tracks.collect(),
                length: c.length,
                looping: c.looping,
                human: c.human,
                frames: c.frames,
                mirror: c.mirror,
                cycle: c.cycle,
            }
        });
        Library {
            clips: clips.collect(),
            controllers: raw.controllers,
            avatars: raw.avatars,
            models: raw.models,
            names,
            items: raw.items,
            overrides: raw.overrides,
            bands,
        }
    })
}
pub(super) fn rig(model: &str) -> Option<&'static Rig> {
    library().models.get(model)
}
pub(super) fn item(kind: i32) -> Option<&'static Item> {
    library().items.get(&kind)
}
/// `_defaultAnimatorOverrides` and the overlay clips.
pub(super) fn default_clip(name: &str) -> usize {
    library().overrides[name]
}

impl Track {
    /// The curve at a fraction of the clip.
    fn sample(&self, at: f32, frames: usize) -> f32 {
        static CURVES: &[u8] = include_bytes!("../../../../data/animators.bin");
        let Some(offset) = self.offset else {
            return self.low;
        };
        let at = at.clamp(0., 1.) * frames as f32;
        let i = (at as usize).min(frames - 1);
        let value = |i: usize| {
            let i = 2 * (offset + i);
            f32::from(u16::from_le_bytes([CURVES[i], CURVES[i + 1]]))
        };
        let (a, b) = (value(i), value(i + 1));
        self.low + (a + (b - a) * (at - i as f32)) / 65535. * self.range
    }
}

/// Parent, position, rotation and scale.
type AvatarNode = (i32, [f32; 3], [f32; 4], [f32; 3]);
/// Parent, path hash, position, rotation and scale.
type RigNode = (i32, u32, [f32; 3], [f32; 4], [f32; 3]);
/// Attachment slots by index, and whether each must be enabled.
type When = Vec<(i32, u8)>;
/// Position and rotation of a hand anchor.
type Anchor = ([f32; 3], [f32; 4], When);
/// RightHandIKHandler settings: weight and offset.
pub(super) type Push = (f32, [f32; 3], When);
/// Value, additive reference, and whether it has a position and a rotation.
type Part = ([f32; 7], [f32; 7], [bool; 2]);

/// No blend tree of the game has more children.
const KIDS: usize = 32;

/// The weights of a SimpleDirectional2D tree.
fn weights_simple(at: &[[f32; 2]], p: [f32; 2]) -> [f32; KIDS] {
    let length = |v: [f32; 2]| v[0].hypot(v[1]);
    // The signed angle in radians from a to b.
    let turn = |a: [f32; 2], b: [f32; 2]| (a[0] * b[1] - a[1] * b[0]).atan2(a[0] * b[0] + a[1] * b[1]);
    let mut weights = [0.; KIDS];
    // The two directions around the input, and the center.
    let center = at.iter().position(|&v| length(v) == 0.);
    let around = |sign: f32| {
        let mut best: Option<(f32, usize)> = None;
        for (i, &v) in at.iter().enumerate().filter(|(_, &v)| length(v) > 0.) {
            let angle = (turn(p, v) * sign).rem_euclid(std::f32::consts::TAU);
            if best.is_none_or(|b| angle < b.0) {
                best = Some((angle, i));
            }
        }
        best.map(|b| b.1)
    };
    let mut rest = 1.;
    if length(p) > 0. {
        if let (Some(a), Some(b)) = (around(1.), around(-1.)) {
            let (u, v) = (at[a], at[b]);
            let det = u[0] * v[1] - u[1] * v[0];
            let (mut s, mut t) = if a == b || det.abs() < 1e-6 {
                (length(p) / length(u), 0.)
            } else {
                ((p[0] * v[1] - p[1] * v[0]) / det, (u[0] * p[1] - u[1] * p[0]) / det)
            };
            (s, t) = (s.max(0.), t.max(0.));
            let sum = s + t;
            if sum > 1. {
                (s, t) = (s / sum, t / sum);
            }
            weights[a] += s;
            weights[b] += t;
            rest = (1. - s - t).max(0.);
        }
    }
    match center {
        Some(i) => weights[i] += rest,
        None => weights[..at.len()].iter_mut().for_each(|w| *w += rest / at.len() as f32),
    }
    weights
}

/// The gradient bands in polar space of a FreeformDirectional2D tree.
struct Bands {
    /// Length and heading of each child.
    polar: Vec<[f32; 2]>,
    /// For each child and each four others: the inverse mean lengths, and the way to the other child over its squared
    /// length. The turn is zero unless both have a heading. A child is as far from itself as nothing else.
    pairs: Vec<[[f32; 4]; 3]>,
}
fn wrap(angle: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    if angle > PI {
        angle - TAU
    } else if angle < -PI {
        angle + TAU
    } else {
        angle
    }
}
impl Bands {
    fn new(at: &[[f32; 2]]) -> Self {
        let polar: Vec<[f32; 2]> = at.iter().map(|v| [v[0].hypot(v[1]), v[1].atan2(v[0])]).collect();
        let mut pairs = Vec::with_capacity(at.len() * at.len().div_ceil(4));
        for (i, a) in polar.iter().enumerate() {
            for (n, others) in polar.chunks(4).enumerate() {
                // Zeros make for the full weight, which changes nothing.
                let mut four = [[0.; 4]; 3];
                for (k, b) in others.iter().enumerate().filter(|(k, _)| n * 4 + k != i) {
                    let inverse = 2. / (a[0] + b[0]).max(1e-6);
                    let headed = a[0] > 0. && b[0] > 0.;
                    let span = [(b[0] - a[0]) * inverse, if headed { wrap(b[1] - a[1]) * 2. } else { 0. }];
                    let square = (span[0] * span[0] + span[1] * span[1]).max(1e-12);
                    for (lane, v) in four.iter_mut().zip([inverse, span[0] / square, span[1] / square]) {
                        lane[k] = v;
                    }
                }
                pairs.push(four);
            }
        }
        Self { polar, pairs }
    }
    fn weigh(&self, p: [f32; 2]) -> [f32; KIDS] {
        let (size, angle) = (p[0].hypot(p[1]), p[1].atan2(p[0]));
        let count = self.polar.len();
        let mut weights = [0.; KIDS];
        let groups = count.div_ceil(4);
        for (i, at) in self.polar.iter().enumerate() {
            let turn = if size > 0. { wrap(angle - at[1]) * 2. } else { 0. };
            let ahead = size - at[0];
            let mut least = [1_f32; 4];
            for [inverse, x, y] in &self.pairs[i * groups..][..groups] {
                for k in 0..4 {
                    let weight = 1. - (ahead * inverse[k] * x[k] + turn * y[k]);
                    least[k] = if weight < least[k] { weight } else { least[k] };
                }
            }
            weights[i] = least.into_iter().fold(1_f32, f32::min).max(0.);
        }
        let sum: f32 = weights.iter().sum();
        if sum > 0. {
            weights.iter_mut().for_each(|w| *w /= sum);
        }
        weights
    }
}
fn weights_1d(at: &[[f32; 2]], x: f32) -> [f32; KIDS] {
    let mut weights = [0.; KIDS];
    let next = at.partition_point(|v| v[0] <= x);
    if next == 0 || next == at.len() {
        weights[next.saturating_sub(1)] = 1.;
    } else {
        let t = (x - at[next - 1][0]) / (at[next][0] - at[next - 1][0]);
        (weights[next - 1], weights[next]) = (1. - t, t);
    }
    weights
}

/// A clip of a blend tree with its weight.
struct Leaf {
    weight: f32,
    clip: usize,
    duration: f32,
    cycle: f32,
    mirror: bool,
}
/// One state being played.
#[derive(Clone, Copy)]
struct Playing {
    state: usize,
    /// AnimatorStateInfo.normalizedTime.
    time: f32,
}
#[derive(Clone, Copy)]
struct Track2 {
    current: Playing,
    /// The state being entered, the transition's progress and its length in seconds.
    next: Option<(Playing, f32, f32)>,
}

/// Animator.SetLookAtPosition and SetLookAtWeight.
#[derive(Clone, Copy)]
pub(super) struct Look {
    /// The look direction in model space.
    pub dir: Vector<f32>,
    pub global: f32,
    pub body: f32,
    pub head: f32,
}
/// The hand goals of a held item, relative to the camera and the right hand.
#[derive(Clone, Copy, Default)]
pub(super) struct Reach {
    /// Goal rotation of the right hand in model space, and its weight.
    pub right: Option<(Rotation, f32)>,
    /// Goal offset of the right hand in model space, and its weight.
    pub push: Option<(Vector<f32>, f32)>,
    /// The pose of the right hand in model space, and its weight.
    pub grab: Option<(Isometry<f32>, f32)>,
    /// The left hand's anchor in the frame of the right hand, and its weight.
    pub left: Option<(Vector<f32>, f32)>,
}

pub(super) struct Animator {
    pub rig: &'static Rig,
    controller: &'static Controller,
    params: Vec<f32>,
    weights: Vec<f32>,
    machines: Vec<Track2>,
    /// AnimatorOverrideController, by the original clip.
    overrides: Vec<(usize, Option<usize>)>,
    /// The last weights by `Library::bands`: walking with and without an item goes by the same ones.
    weighed: std::cell::Cell<(usize, [u32; 2], [f32; KIDS])>,
    /// Counts what can change how long a cycle takes.
    changes: u64,
    /// For every machine the last state, the count and how long its cycle took.
    paced: Vec<std::cell::Cell<(usize, u64, f32)>>,
}

impl Rig {
    /// Human bones and the nodes they drive.
    fn human(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        let avatar = &library().avatars[self.avatar];
        avatar.bones.iter().enumerate().filter_map(|(i, b)| {
            let path = avatar.paths[b.as_ref()?.node];
            Some((i, self.nodes.iter().position(|n| n.1 == path && path != 0)?))
        })
    }
    /// HumanoidRigRemapper.Update: `frames` with the bones both rigs have moved
    /// to where `source` has them, along with everything below.
    pub fn remapped(&self, frames: &[Isometry<f32>], source: &Rig, moved: &[Isometry<f32>]) -> Vec<Isometry<f32>> {
        let bones: HashMap<usize, usize> = source.human().collect();
        let targets: HashMap<usize, usize> =
            self.human().filter_map(|(bone, node)| Some((node, *bones.get(&bone)?))).collect();
        let mut out: Vec<Isometry<f32>> = Vec::with_capacity(frames.len());
        for (i, node) in self.nodes.iter().enumerate() {
            let at = match (targets.get(&i), usize::try_from(node.0)) {
                (Some(&bone), _) => moved[bone],
                (None, Ok(parent)) => out[parent] * frames[parent].inv_mul(&frames[i]),
                (None, Err(_)) => frames[i],
            };
            out.push(at);
        }
        out
    }
}

impl Animator {
    /// An Animator that has just been instantiated.
    pub fn fresh(rig: &'static Rig) -> Self {
        let controller = &library().controllers[rig.controller];
        let mut animator = Self {
            rig,
            controller,
            params: controller.params.iter().map(|p| p.2).collect(),
            weights: controller.layers.iter().enumerate().map(|(i, l)| if i == 0 { 1. } else { l.weight }).collect(),
            machines: controller
                .machines
                .iter()
                .map(|m| Track2 { current: Playing { state: m.start, time: 0. }, next: None })
                .collect(),
            overrides: Vec::new(),
            weighed: std::cell::Cell::new((usize::MAX, [0; 2], [0.; KIDS])),
            changes: 0,
            paced: vec![std::cell::Cell::new((usize::MAX, 0, 0.)); controller.machines.len()],
        };
        animator.update(0.);
        animator
    }
    /// AnimatedCharacterModel.Setup: Animator.Rebind, then Animator.Update(10).
    pub fn new(rig: &'static Rig) -> Self {
        let mut animator = Self::fresh(rig);
        for name in ["RunForward", "SprintForward"] {
            animator.set_clip(name, Some(default_clip(name)));
        }
        for _ in 0..20 {
            animator.update(0.5);
        }
        animator
    }
    fn param(&self, name: &str) -> Option<usize> {
        self.controller.params.iter().position(|p| p.0 == name)
    }
    /// `get` of a parameter that is used all the time, if the controller has it.
    pub fn often(&self, name: Often) -> Option<f32> {
        self.controller.often[name as usize].map(|i| self.params[i])
    }
    /// `set` of a parameter that is used all the time.
    pub fn set_often(&mut self, name: Often, value: f32) {
        if let Some(i) = self.controller.often[name as usize] {
            self.put(i, value);
        }
    }
    fn put(&mut self, param: usize, value: f32) {
        self.changes += u64::from(self.controller.paces[param] && self.params[param].to_bits() != value.to_bits());
        self.params[param] = value;
    }
    pub fn has(&self, name: &str) -> bool {
        self.param(name).is_some()
    }
    pub fn get(&self, name: &str) -> f32 {
        self.param(name).map_or(0., |i| self.params[i])
    }
    /// SetFloat, SetInteger, SetBool and SetTrigger.
    pub fn set(&mut self, name: &str, value: f32) {
        if let Some(i) = self.param(name) {
            self.put(i, value);
        }
    }
    pub fn flag(&mut self, name: &str, value: bool) {
        self.set(name, f32::from(u8::from(value)));
    }
    pub fn trigger(&mut self, name: &str) {
        self.set(name, 1.);
    }
    /// SetFloat with a damp time.
    pub fn damp(&mut self, name: Often, value: f32, damp: f32, dt: f32) {
        let current = self.often(name).unwrap_or_default();
        self.set_often(name, current + (value - current) * dt / (damp + dt));
    }
    fn layer(&self, id: u32) -> Option<usize> {
        let slots = &self.controller.by_id;
        slots[id as usize % slots.len()].filter(|l| l.0 == id).map(|l| l.1)
    }
    pub fn weight(&self, id: u32) -> f32 {
        self.layer(id).map_or(0., |i| self.weights[i])
    }
    pub fn set_weight(&mut self, id: u32, weight: f32) {
        // The base layer always has full weight.
        if let Some(i) = self.layer(id).filter(|&i| i > 0) {
            self.set_layer(i, weight.clamp(0., 1.));
        }
    }
    /// The weight of a layer without a LayerRefId.
    pub fn set_layer(&mut self, index: usize, weight: f32) {
        self.changes += u64::from(self.weights[index].to_bits() != weight.to_bits());
        self.weights[index] = weight;
    }
    /// GetCurrentAnimatorStateInfo.normalizedTime by layer index.
    pub fn playing(&self, index: usize) -> (usize, f32) {
        let playing = self.machines[self.controller.layers[index].machine].current;
        (playing.state, playing.time)
    }
    /// AnimatorOverrideController[name]: None plays the placeholder.
    pub fn set_clip(&mut self, name: &str, clip: Option<usize>) {
        self.changes += 1;
        for &original in library().names.get(name).into_iter().flatten() {
            match self.overrides.iter_mut().find(|o| o.0 == original) {
                Some(entry) => entry.1 = clip,
                None => self.overrides.push((original, clip)),
            }
        }
    }
    /// GetCurrentAnimatorStateInfo.
    pub fn current(&self, id: u32) -> Option<(usize, f32)> {
        let machine = self.controller.layers[self.layer(id)?].machine;
        let playing = self.machines[machine].current;
        Some((playing.state, playing.time))
    }
    /// ModelCurveProviderStateMachine.TryEvaluate.
    pub fn curves(&self, id: u32) -> Option<[f32; 3]> {
        let machine = self.controller.layers[self.layer(id)?].machine;
        let track = self.machines[machine];
        let evaluate = |p: Playing| -> Option<[f32; 3]> {
            let curves = &self.controller.machines[machine].states[p.state].curves;
            (curves.len() == 3).then(|| std::array::from_fn(|i| crate::templates::evaluate(&curves[i], p.time)))
        };
        let mut result = evaluate(track.current)?;
        if let Some((next, progress, _)) = track.next {
            for (a, b) in result.iter_mut().zip(evaluate(next).into_iter().flatten()) {
                *a += (b - *a) * progress.min(1.);
            }
        }
        Some(result)
    }

    fn resolve(&self, clip: usize) -> Option<usize> {
        let clip = self.overrides.iter().find(|o| o.0 == clip).map_or(Some(clip), |o| o.1)?;
        // The placeholders of the controller have no curves.
        (!library().clips[clip].tracks.is_empty()).then_some(clip)
    }
    /// Visits the clips a state plays on a synced layer.
    fn leaves(&self, state: &State, tree: usize, out: &mut dyn FnMut(Leaf)) {
        if let Some(nodes) = state.trees.get(tree).filter(|n| !n.is_empty()) {
            self.collect(nodes, 0, 1., out);
        }
    }
    fn collect(&self, nodes: &[Node], index: usize, weight: f32, out: &mut dyn FnMut(Leaf)) {
        match &nodes[index] {
            Node::Clip { clip, duration, cycle, mirror } => {
                out(Leaf { weight, clip: *clip, duration: *duration, cycle: *cycle, mirror: *mirror });
            }
            Node::Tree { kids, kind, x, y, at, bands } if !kids.is_empty() => {
                let value = |i: i32| usize::try_from(i).map_or(0., |i| self.params[i]);
                let weights = match kind {
                    0 => weights_1d(at, value(*x)),
                    1 => weights_simple(at, [value(*x), value(*y)]),
                    _ => self.weigh(*bands, [value(*x), value(*y)]),
                };
                for (&kid, w) in kids.iter().zip(weights) {
                    if w > 1e-5 {
                        self.collect(nodes, kid, weight * w, out);
                    }
                }
            }
            Node::Tree { .. } => {}
        }
    }
    fn weigh(&self, bands: usize, p: [f32; 2]) -> [f32; KIDS] {
        let key = p.map(f32::to_bits);
        let last = self.weighed.get();
        if (last.0, last.1) == (bands, key) {
            return last.2;
        }
        let weights = library().bands[bands].1.weigh(p);
        self.weighed.set((bands, key, weights));
        weights
    }
    /// The seconds of one normalized cycle on every layer of a machine.
    fn duration(&self, machine: usize, state: &State) -> f32 {
        let mut result = 1.;
        for &i in &self.controller.machines[machine].timed {
            let layer = &self.controller.layers[i];
            // It would not change the result.
            if layer.sync > 0 && self.weights[i] == 0. {
                continue;
            }
            let mut value = None;
            self.leaves(state, layer.sync, &mut |l| {
                let length = library().clips[self.resolve(l.clip).unwrap_or(l.clip)].length;
                *value.get_or_insert(0.) += l.weight * length * l.duration.abs();
            });
            let Some(value) = value else {
                continue;
            };
            result = if layer.sync == 0 { value } else { result + (value - result) * self.weights[i] };
        }
        result.max(1e-4)
    }
    /// Returns the duration of the state if that mattered.
    fn advance(&self, machine: usize, playing: &mut Playing, dt: f32) -> Option<f32> {
        let state = &self.controller.machines[machine].states[playing.state];
        let value = |i: i32| usize::try_from(i).ok().map(|i| self.params[i]);
        if let Some(time) = value(state.time) {
            playing.time = time;
            return None;
        }
        let step = dt * state.speed * value(state.rate).unwrap_or(1.);
        if step == 0. {
            return None;
        }
        let (known, changes, mut duration) = self.paced[machine].get();
        if (known, changes) != (playing.state, self.changes) {
            duration = self.duration(machine, state);
            self.paced[machine].set((playing.state, self.changes, duration));
        }
        playing.time += step / duration;
        Some(duration)
    }
    fn met(&self, t: &Transition) -> bool {
        t.when.iter().all(|&(param, mode, threshold)| {
            let value = usize::try_from(param).map_or(0., |i| self.params[i]);
            match mode {
                IF => value != 0.,
                IF_NOT => value == 0.,
                3 => value > threshold,
                4 => value < threshold,
                6 => value == threshold,
                _ => value != threshold,
            }
        })
    }

    /// Animator.Update.
    pub fn update(&mut self, dt: f32) {
        for index in 0..self.machines.len() {
            let machine = &self.controller.machines[index];
            let mut track = self.machines[index];
            let mut used: &[(i32, u8, f32)] = &[];
            let before = track.current.time;
            let duration = self.advance(index, &mut track.current, dt);
            if let Some((mut next, progress, length)) = track.next {
                self.advance(index, &mut next, dt);
                let progress = if length > 0. { progress + dt / length } else { 1. };
                track = if progress >= 1. {
                    Track2 { current: next, next: None }
                } else {
                    Track2 { next: Some((next, progress, length)), ..track }
                };
            } else {
                let now = track.current.time;
                let state = track.current.state;
                let any = machine.any.iter().filter(|t| t.own || t.to != state);
                let exits = machine.states[state].exits.iter();
                let start = any.chain(exits).find(|t| {
                    // An exit time is tested once every cycle.
                    let crossed = t.exit.is_none_or(|e| (now - e).floor() > (before - e).floor());
                    crossed && t.to < machine.states.len() && self.met(t)
                });
                if let Some(t) = start {
                    used = &t.when;
                    let next = Playing { state: t.to, time: t.offset };
                    let length = if t.fixed {
                        t.duration
                    } else {
                        t.duration * duration.unwrap_or_else(|| self.duration(index, &machine.states[state]))
                    };
                    track = if length > 0. {
                        Track2 { next: Some((next, 0., length)), ..track }
                    } else {
                        Track2 { current: next, next: None }
                    };
                }
            }
            self.machines[index] = track;
            // A trigger is consumed by the transition it starts.
            for i in used.iter().filter_map(|c| usize::try_from(c.0).ok()) {
                if self.controller.params[i].1 {
                    self.put(i, 0.);
                }
            }
        }
    }

    /// Every bone of the rig relative to the CharacterModel's owner.
    pub fn pose(&self, look: Option<Look>, reach: Reach) -> Vec<Isometry<f32>> {
        let library = library();
        let rig = self.rig;
        let index: HashMap<u32, usize> =
            rig.nodes.iter().enumerate().filter(|(_, n)| n.1 != 0).map(|(i, n)| (n.1, i)).collect();
        let mut human = [0_f32; HUMAN];
        human[6] = 1.;
        let mut posed = false;
        let mut locals: Vec<(Vector<f32>, Quaternion<f32>)> =
            rig.nodes.iter().map(|n| (Vector::from(n.2), quaternion(n.3))).collect();
        for (layer, &weight) in self.controller.layers.iter().zip(&self.weights) {
            if weight <= 0. {
                continue;
            }
            let track = self.machines[layer.machine];
            let mut playing = vec![(track.current, weight)];
            if let Some((next, progress, _)) = track.next {
                playing[0].1 *= 1. - progress;
                playing.push((next, weight * progress));
            }
            let mut sum = [0_f32; HUMAN];
            let mut total = 0.;
            let mut bones: HashMap<usize, ([f32; 7], [f32; 2])> = HashMap::default();
            for (playing, weight) in playing {
                let state = &self.controller.machines[layer.machine].states[playing.state];
                let flip = usize::try_from(state.flip).map_or(state.mirror, |i| self.params[i] != 0.);
                let mut leaves = Vec::new();
                self.leaves(state, layer.sync, &mut |l| leaves.push(l));
                for leaf in leaves {
                    let Some(clip) = self.resolve(leaf.clip).map(|i| &library.clips[i]) else {
                        continue;
                    };
                    let weight = weight * leaf.weight;
                    let offset = usize::try_from(state.cycle).map_or(0., |i| self.params[i]);
                    let time = (playing.time + offset + leaf.cycle + clip.cycle) * leaf.duration.signum();
                    let time = if clip.looping { time.rem_euclid(1.) } else { time.clamp(0., 1.) };
                    let mirror = clip.mirror ^ leaf.mirror ^ flip;
                    let mut values = [0_f32; HUMAN];
                    let mut start = [0_f32; HUMAN];
                    (values[6], start[6]) = (1., 1.);
                    let mut parts: HashMap<usize, Part> = HashMap::default();
                    for t in &clip.tracks {
                        let value = t.sample(time, clip.frames);
                        if t.channel < HUMAN {
                            (values[t.channel], start[t.channel]) = (value, t.reference);
                        } else if let Some(&bone) = index.get(&t.bone) {
                            let part = parts.entry(bone).or_default();
                            let channel = t.channel - HUMAN;
                            (part.0[channel], part.1[channel]) = (value, t.reference);
                            part.2[usize::from(channel >= 3)] = true;
                        }
                    }
                    if clip.human {
                        total += weight;
                        if mirror {
                            values = mirrored(&values);
                            start = mirrored(&start);
                        }
                        if layer.additive {
                            let turn = rotation(&start[3..7]).inverse() * rotation(&values[3..7]);
                            for (i, s) in sum.iter_mut().enumerate().filter(|(i, _)| !(3..7).contains(i)) {
                                *s += (values[i] - start[i]) * weight;
                            }
                            accumulate(&mut sum[3..7], turn.quaternion(), weight);
                        } else {
                            for (i, s) in sum.iter_mut().enumerate().filter(|(i, _)| !(3..7).contains(i)) {
                                *s += values[i] * weight;
                            }
                            accumulate(&mut sum[3..7], rotation(&values[3..7]).quaternion(), weight);
                        }
                    }
                    for (bone, (value, start, has)) in parts {
                        let mask = layer.bones.as_ref().map_or(1., |m| m.get(&rig.nodes[bone].1).copied().unwrap_or(0.));
                        let weight = weight * mask;
                        if weight <= 0. {
                            continue;
                        }
                        let (out, weights) = bones.entry(bone).or_default();
                        if has[0] {
                            weights[0] += weight;
                            for i in 0..3 {
                                out[i] += (value[i] - if layer.additive { start[i] } else { 0. }) * weight;
                            }
                        }
                        if has[1] {
                            weights[1] += weight;
                            let mut q = rotation(&value[3..]);
                            if layer.additive {
                                q = rotation(&start[3..]).inverse() * q;
                            }
                            accumulate(&mut out[3..], q.quaternion(), weight);
                        }
                    }
                }
            }
            if total > 0. {
                posed = true;
                let rest = 1. - total.min(1.);
                if layer.additive {
                    for (i, h) in human.iter_mut().enumerate().filter(|(i, _)| !(3..7).contains(i)) {
                        *h += if layer.allows(i) { sum[i] } else { 0. };
                    }
                    if layer.allows(3) {
                        // What the weights leave out keeps the rotation.
                        accumulate(&mut sum[3..7], &Quaternion::identity(), rest);
                        let q = rotation(&human[3..7]) * rotation(&sum[3..7]);
                        human[3..7].copy_from_slice(q.coords.as_slice());
                    }
                } else {
                    for (i, h) in human.iter_mut().enumerate().filter(|(i, _)| !(3..7).contains(i)) {
                        if layer.allows(i) {
                            *h = *h * rest + sum[i];
                        }
                    }
                    if layer.allows(3) {
                        accumulate(&mut sum[3..7], rotation(&human[3..7]).quaternion(), rest);
                        let q = rotation(&sum[3..7]);
                        human[3..7].copy_from_slice(q.coords.as_slice());
                    }
                }
            }
            for (bone, (mut value, [p, q])) in bones {
                let local = &mut locals[bone];
                let part = Vector::new(value[0], value[1], value[2]);
                if p > 0. {
                    local.0 = if layer.additive { local.0 + part } else { local.0 * (1. - p.min(1.)) + part };
                }
                if q > 0. && layer.additive {
                    accumulate(&mut value[3..], &Quaternion::identity(), 1. - q.min(1.));
                    local.1 *= *rotation(&value[3..]).quaternion();
                } else if q > 0. {
                    accumulate(&mut value[3..], &local.1, 1. - q.min(1.));
                    local.1 = *rotation(&value[3..]).quaternion();
                }
            }
        }

        let scale = |i: usize| Vector::from(rig.nodes[i].4);
        let mut frames: Vec<Isometry<f32>> = Vec::with_capacity(rig.nodes.len());
        let mut skeleton: HashMap<u32, Isometry<f32>> = HashMap::default();
        for (i, node) in rig.nodes.iter().enumerate() {
            let (p, q) = locals[i];
            let q = Rotation::new_normalize(q);
            let mut frame = match usize::try_from(node.0) {
                Ok(parent) => {
                    let up: Isometry<f32> = frames[parent];
                    Isometry::from_parts(
                        (up.translation.vector + up.rotation * p.component_mul(&scale(parent))).into(),
                        up.rotation * q,
                    )
                }
                Err(_) => Isometry::from_parts(p.into(), q),
            };
            if let Some(bone) = skeleton.get(&node.1).filter(|_| node.1 != 0) {
                let root = frames[rig.animator];
                let at = bone.translation.vector.component_mul(&scale(rig.animator));
                frame = Isometry::from_parts(
                    (root.translation.vector + root.rotation * at).into(),
                    root.rotation * bone.rotation,
                );
            }
            frames.push(frame);
            if i == rig.animator && posed {
                let unit = 1. / rig.nodes[i].4[1];
                let mut reach = reach;
                if let Some((goal, _)) = &mut reach.grab {
                    goal.translation.vector = frame.inverse_transform_vector(&(goal.translation.vector - frame.translation.vector));
                }
                skeleton = library.avatars[rig.avatar].solve(&human, look, reach, frame.rotation, unit);
            }
        }
        frames
    }
}

fn quaternion([x, y, z, w]: [f32; 4]) -> Quaternion<f32> {
    Quaternion::new(w, x, y, z)
}
fn unit(q: [f32; 4]) -> Rotation {
    Rotation::new_normalize(quaternion(q))
}
fn rotation(v: &[f32]) -> Rotation {
    let q = Quaternion::new(v[3], v[0], v[1], v[2]);
    Rotation::try_new(q, 1e-6).unwrap_or_default()
}
/// Adds a weighted rotation in the hemisphere of the sum.
fn accumulate(sum: &mut [f32], q: &Quaternion<f32>, weight: f32) {
    let dot: f32 = sum.iter().zip(q.coords.iter()).map(|(a, b)| a * b).sum();
    let weight = if dot < 0. { -weight } else { weight };
    sum.iter_mut().zip(q.coords.iter()).for_each(|(s, v)| *s += v * weight);
}
/// A human pose with its sides swapped.
fn mirrored(v: &[f32; HUMAN]) -> [f32; HUMAN] {
    let mut out = *v;
    out[0] = -v[0];
    (out[4], out[5]) = (-v[4], -v[5]);
    let muscle = |i: usize| v[ROOT + i];
    for i in 0..15 {
        // Spine, chest, upper chest, neck and head: bend, tilt and twist.
        if i % 3 != 0 {
            out[ROOT + i] = -muscle(i);
        }
    }
    for (left, right, count) in [(21, 29, 8), (37, 46, 9)] {
        for i in 0..count {
            out[ROOT + left + i] = muscle(right + i);
            out[ROOT + right + i] = muscle(left + i);
        }
    }
    out
}

/// The rotation whose Y axis is `up` and whose X axis is closest to `right`.
fn frame(right: Vector<f32>, up: Vector<f32>) -> Rotation {
    let y = up.normalize();
    let z = right.cross(&y).normalize();
    let x = y.cross(&z);
    let m = rapier3d::na::Matrix3::from_columns(&[x, y, z]);
    // The columns are orthonormal; Rotation::from_matrix iterates and may never settle.
    Rotation::from_rotation_matrix(&rapier3d::na::Rotation3::from_matrix_unchecked(m))
}

struct Skeleton<'a> {
    avatar: &'a Avatar,
    at: Vec<Isometry<f32>>,
}
impl Skeleton<'_> {
    fn node(&self, bone: usize) -> Option<usize> {
        self.avatar.bones[bone].as_ref().map(|b| b.node)
    }
    /// Turns a bone and everything below it around itself.
    fn turn(&mut self, node: usize, q: Rotation) {
        let pivot = self.at[node].translation.vector;
        let mut below = vec![false; self.at.len()];
        below[node] = true;
        for i in node..self.at.len() {
            let parent = self.avatar.nodes[i].0;
            below[i] |= parent >= 0 && below[parent as usize];
            if below[i] {
                let p = pivot + q * (self.at[i].translation.vector - pivot);
                self.at[i] = Isometry::from_parts(p.into(), q * self.at[i].rotation);
            }
        }
    }
    /// Two-bone IK that keeps the plane of the elbow.
    fn reach(&mut self, arm: [usize; 3], target: Vector<f32>) {
        let [Some(a), Some(b), Some(c)] = arm.map(|b| self.node(b)) else {
            return;
        };
        let p = |s: &Self, i: usize| s.at[i].translation.vector;
        let (upper, lower) = ((p(self, b) - p(self, a)).norm(), (p(self, c) - p(self, b)).norm());
        let reach = (target - p(self, a)).norm().clamp((upper - lower).abs() + 1e-3, upper + lower - 1e-3);
        let (u, v) = ((p(self, a) - p(self, b)) / upper, (p(self, c) - p(self, b)) / lower);
        let inside = ((upper * upper + lower * lower - reach * reach) / (2. * upper * lower)).clamp(-1., 1.).acos();
        let axis = u.cross(&v);
        if axis.norm() > 1e-4 {
            let bend = inside - u.dot(&v).clamp(-1., 1.).acos();
            self.turn(b, Rotation::from_axis_angle(&rapier3d::na::Unit::new_normalize(axis), bend));
        }
        let (now, want) = (p(self, c) - p(self, a), target - p(self, a));
        if let Some(q) = Rotation::rotation_between(&now, &want) {
            self.turn(a, q);
        }
    }
}

impl Avatar {
    fn forward(&self, rotations: &[Option<Rotation>]) -> Vec<Isometry<f32>> {
        let mut out: Vec<Isometry<f32>> = Vec::with_capacity(self.nodes.len());
        let mut scales: Vec<Vector<f32>> = Vec::with_capacity(self.nodes.len());
        for (i, &(parent, p, q, s)) in self.nodes.iter().enumerate() {
            let q = rotations[i].unwrap_or_else(|| unit(q));
            let (mut p, mut s, mut r) = (Vector::from(p), Vector::from(s), q);
            if let Ok(parent) = usize::try_from(parent) {
                let up = &out[parent];
                p = up.translation.vector + up.rotation * p.component_mul(&scales[parent]);
                r = up.rotation * q;
                s.component_mul_assign(&scales[parent]);
            }
            out.push(Isometry::from_parts(p.into(), r));
            scales.push(s);
        }
        out
    }
    /// The center of mass and orientation Unity stores as the body transform.
    fn body(&self, pose: &[Isometry<f32>]) -> (Vector<f32>, Rotation) {
        let (mut mass, mut center) = (0., Vector::zeros());
        for bone in self.bones.iter().flatten().filter(|b| b.mass != 0.) {
            let at = pose[bone.node];
            // Bone axes point along X of the post-rotated frame.
            let tip = at.translation.vector + at.rotation * unit(bone.post) * (Vector::x() * bone.length);
            center += (at.translation.vector + tip) * 0.5 * bone.mass;
            mass += bone.mass;
        }
        let at = |b: usize| self.bones[b].as_ref().map_or_else(Vector::zeros, |b| pose[b.node].translation.vector);
        let right = at(HIP_R) - at(HIP_L) + at(ARM_R) - at(ARM_L);
        let up = (at(ARM_L) + at(ARM_R) - at(HIP_L) - at(HIP_R)) * 0.5;
        (center / mass, frame(right, up))
    }
    /// The human bones relative to the Animator, by transform path.
    fn solve(
        &self,
        human: &[f32; HUMAN],
        look: Option<Look>,
        reach: Reach,
        animator: Rotation,
        size: f32,
    ) -> HashMap<u32, Isometry<f32>> {
        let rest = self.forward(&vec![None; self.nodes.len()]);
        let reference = self.body(&rest);
        let mut rotations = vec![None; self.nodes.len()];
        for bone in self.bones.iter().flatten() {
            if bone.muscles == [-1; 3] {
                continue;
            }
            let angle: [f32; 3] = std::array::from_fn(|axis| {
                let v = usize::try_from(bone.muscles[axis]).map_or(0., |i| human[ROOT + i]);
                v * if v >= 0. { bone.high[axis] } else { -bone.low[axis] } * bone.sign[axis]
            });
            let swing = angle[1].hypot(angle[2]);
            let k = if swing > 0. { (swing / 2.).sin() / swing } else { 0. };
            let swing = Quaternion::new((swing / 2.).cos(), 0., angle[1] * k, angle[2] * k);
            let twist = Quaternion::new((angle[0] / 2.).cos(), (angle[0] / 2.).sin(), 0., 0.);
            let q = Rotation::new_normalize(swing * twist);
            rotations[bone.node] = Some(unit(bone.pre) * q * unit(bone.post).inverse());
        }
        let pose = self.forward(&rotations);
        let (center, orientation) = self.body(&pose);
        let turn = rotation(&human[3..7]) * orientation.inverse();
        // The avatar's own rest center corrects the per-bone mass approximation.
        let bias = reference.1.inverse() * (Vector::from(self.center) - reference.0);
        let root = Vector::new(human[0], human[1], human[2]) * self.scale;
        let shift = Isometry::from_parts((root - turn * (center + orientation * bias)).into(), turn);
        let mut s = Skeleton { avatar: self, at: pose.iter().map(|p| shift * p).collect() };
        if let Some(look) = look {
            s.look(&rest, look, animator);
        }
        s.hands(reach, animator, size);
        let mut out = HashMap::default();
        for (i, &path) in self.paths.iter().enumerate().skip(1) {
            out.insert(path, s.at[i]);
        }
        out
    }
}
impl Skeleton<'_> {
    /// The look-at pass: the spine takes the body weight, the neck and the
    /// head what is left of the head weight.
    fn look(&mut self, rest: &[Isometry<f32>], look: Look, animator: Rotation) {
        let dir = animator.inverse() * look.dir;
        let ahead = |s: &Self, node: usize| s.at[node].rotation * rest[node].rotation.inverse() * Vector::z();
        let mut aim = |chain: &[usize], weight: f32| {
            let nodes: Vec<usize> = chain.iter().filter_map(|&b| self.node(b)).collect();
            let Some(&last) = nodes.last().filter(|_| weight > 0.) else {
                return;
            };
            for (i, &node) in nodes.iter().enumerate() {
                let from = ahead(self, last);
                let share = weight / (nodes.len() as f32 - i as f32 * weight);
                if let Some(q) = Rotation::scaled_rotation_between(&from, &dir, share.min(1.)) {
                    self.turn(node, q);
                }
            }
        };
        aim(&SPINE, look.global * look.body);
        aim(&[NECK, HEAD], look.global * look.head);
    }
    fn hands(&mut self, reach: Reach, animator: Rotation, size: f32) {
        let inverse = animator.inverse();
        let Some(hand) = self.node(HAND_R) else {
            return;
        };
        if let Some((offset, weight)) = reach.push.filter(|p| p.1 > 0.) {
            let target = self.at[hand].translation.vector + inverse * offset * size * weight;
            self.reach(ARMS[1], target);
        }
        let grab = reach.grab.filter(|g| g.1 > 0.);
        if let Some((goal, weight)) = grab {
            let from = self.at[hand].translation.vector;
            self.reach(ARMS[1], from + (goal.translation.vector * size - from) * weight);
        }
        if let Some((goal, weight)) = grab.map(|g| (g.0.rotation, g.1)).or(reach.right).filter(|r| r.1 > 0.) {
            // An IK goal is the bone rotated by its post rotation.
            let post = unit(self.avatar.bones[HAND_R].as_ref().unwrap().post);
            let goal = inverse * goal * post.inverse();
            let now = self.at[hand].rotation;
            let q = now.try_slerp(&goal, weight, 1e-6).unwrap_or(goal);
            self.at[hand].rotation = q;
        }
        if let Some((anchor, weight)) = reach.left.filter(|l| l.1 > 0.) {
            let Some(left) = self.node(ARMS[0][2]) else {
                return;
            };
            let target = self.at[hand] * Point::from(anchor * size);
            let from = self.at[left].translation.vector;
            self.reach(ARMS[0], from + (target.coords - from) * weight);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directional_trees_interpolate_and_hit_their_children() {
        let ring = [[0., 0.], [0., 0.35], [0., -0.35], [-0.35, 0.], [0.35, 0.], [0., 1.], [1., 0.]];
        for (i, &p) in ring.iter().enumerate() {
            let w = Bands::new(&ring).weigh(p);
            assert!((w[i] - 1.).abs() < 1e-4, "{i} {w:?}");
        }
        let w = Bands::new(&ring).weigh([0., 0.675]);
        assert!((w[1] - 0.5).abs() < 0.05 && (w[5] - 0.5).abs() < 0.05, "{w:?}");
        let square = [[0., -1.], [-1., -1.], [1., -1.], [0., 1.], [-1., 1.], [1., 1.], [0., 0.], [-1., 0.], [1., 0.]];
        let w = weights_simple(&square, [0., 0.25]);
        assert!((w[3] - 0.25).abs() < 1e-4 && (w[6] - 0.75).abs() < 1e-4, "{w:?}");
        let w = weights_simple(&square, [2., 2.]);
        assert!((w[5] - 1.).abs() < 1e-4, "{w:?}");
        assert_eq!(weights_1d(&[[0., 0.], [1., 0.], [2., 0.]], 1.5)[..4], [0., 0.5, 0.5, 0.]);
    }

    #[test]
    fn mirroring_twice_restores_the_pose() {
        let pose = std::array::from_fn(|i| i as f32 * 0.01);
        assert_ne!(mirrored(&pose), pose);
        assert_eq!(mirrored(&mirrored(&pose)), pose);
    }

    #[test]
    fn every_model_rests_in_its_idle_pose() {
        // hitboxes.json samples the first idle frame, the Animator the breathing
        // and the additive layers over it.
        let raw: serde_json::Value = serde_json::from_str(include_str!("../../../../data/hitboxes.json")).unwrap();
        for (name, rig) in library().models.iter().filter(|m| !m.1.boxes.is_empty()) {
            let mut animator = Animator::new(rig);
            // ZombieModel.Update weighs its strafe layer.
            animator.set_weight(94631, 0.);
            // IdlePoseRetainerSubcontroller weighs the walk layer.
            animator.set_weight(60836, 0.);
            animator.machines[0].current.time = 0.;
            let frames = animator.pose(None, Reach::default());
            let boxes = raw["models"][name].as_array().unwrap();
            assert_eq!(boxes.len(), rig.boxes.len(), "{name}");
            let mut worst = 0_f32;
            for (fixed, posed) in boxes.iter().zip(&rig.boxes) {
                let at: [f32; 3] = serde_json::from_value(fixed[1].clone()).unwrap();
                worst = worst.max((frames[posed.1].translation.vector - Vector::from(at)).norm());
            }
            // SCP-106 is centered by its clip's root settings; humans breathe.
            assert!(worst < 0.15, "{name} moved {worst}");
        }
    }
}
