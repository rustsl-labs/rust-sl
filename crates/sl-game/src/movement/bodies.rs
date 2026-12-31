//! What drives the Animator of each hub's CharacterModel: AnimatedCharacterModel,
//! its subclasses and subcontrollers, and the held ThirdpersonItemBase.
use super::{
    animator::{self, Animator, Item, Look, Often, Processor, Reach, Rig},
    hitboxes::Model,
    Scp096State, World,
};
use crate::{
    roles::{RoleTypeId as Role, SpawnPoint},
    templates::evaluate,
};
use rapier3d::{na::UnitQuaternion, prelude::*};
use sl_core::Server;
use std::sync::{Arc, OnceLock};

type Rotation = UnitQuaternion<f32>;

/// LayerRefId values of the controllers.
mod layer {
    /// AnimItemLayer3p order: Left, Right, Middle, Additive, PreMovement.
    pub const ITEM: [u32; 5] = [91757, 53021, 90598, 62332, 97833];
    pub const WALK: u32 = 60836;
    pub const ITEM_WALK: u32 = 81248;
    pub const ITEM_IDLE: u32 = 69419;
    pub const REGULAR_IDLE: u32 = 25856;
    pub const CUFFED: u32 = 18143;
    /// OverlayAnimationsSubcontroller._layers: Left, Right, Middle.
    pub const OVERLAY: [u32; 3] = [91478, 78973, 47399];
    pub const ZOMBIE_STRAFE: u32 = 94631;
    pub const ZOMBIE_CONSUME: u32 = 77742;
    pub const STRANGLE: u32 = 85550;
    pub const DANCE: u32 = 38301;
    pub const FOCUS: u32 = 13948;
    pub const HUNT_TRANSITION: u32 = 73984;
    pub const HUNT_WALK: u32 = 56520;
    pub const POUNCE: u32 = 67091;
    pub const GRAPPLE: u32 = 44361;
}
const LEFT: usize = 0;
const RIGHT: usize = 1;
const MIDDLE: usize = 2;

const REPLAY_INSTANT: &str = "ItemOverrideTriggerInstant";
const REPLAY_SOFT: &str = "ItemOverrideTriggerSoft";

/// AnimatedCharacterModel.SpawnGroundedSuppression.
const SPAWN_GROUNDED: f32 = 0.3;
/// InventorySubcontroller.DefaultTransitionTime and _cuffedAdjustSpeed.
const TRANSITION_TIME: f32 = 0.5;
const CUFF_SPEED: f32 = 4.;
// IdlePoseRetainerSubcontroller.
const TURN_ANGLE: f32 = 66.;
const TURN_TIME: f32 = 0.7;
const FAST_TURN_TIME: f32 = 0.45;
const TURN_COOLDOWN: f32 = 0.3;
const UNCOMFORTABLE: f32 = 35.;
const UNCOMFORTABLE_DELAY: f32 = 2.5;
const MAX_DESYNC: f32 = 95.;
const LAYER_SPEED: f32 = 9.;
// OverlayAnimationsSubcontroller, FlashedAnimation and SearchCompleteAnimation.
const OVERLAY_SPEED: f32 = 6.5;
const OVERLAY_DISABLE_SPEED: f32 = 11.5;
const FLASHED_DECAY: f32 = 1.7;
const SEARCH_LENGTH: f32 = 1.111;
/// Scp106Model.DefaultSubmergeAnimTime and DefaultEmergeAnimTime.
const SUBMERGE_TIME: [f32; 2] = [3.908, 3.333];
/// Scp3114Model._layerWeightAdjustSpeed and ZombieModel.ConsumeTransitionSpeed.
const SKELETON_SPEED: f32 = 3.;
const CONSUME_SPEED: f32 = 10.;
/// Scp939Model.LungeRotateSpeed.
const LUNGE_ROTATE: f32 = 7.5;
/// PounceAnimation._pounceChargeLerpTime and _grappleOverrideWeight.
/// PounceAnimation: _ikIncreaseSpeed and _ikDecreaseSpeed.
const GRAB_SPEED: f32 = 0.85;
const LET_GO_SPEED: f32 = 10.;
const CHARGE_LERP: f32 = 5.;
const GRAPPLE_WEIGHT: f32 = 0.5;
/// FoxHuntTransitionAnimation._foxHuntOffset.
const HUNT_OFFSET: f32 = 0.13;
/// Scp939LungeState.Triggered.
const LUNGE_TRIGGERED: u8 = 1;

/// The one-shot messages that the thirdperson models listen to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Cue {
    /// ThrowableItemAudioMessage: 0 begins, 3 cancels, 1 and 2 throw.
    Throw(u16, u8),
    /// JailbirdItem.OnRpcReceived.
    Jailbird(u16, u8),
    /// Scp1509Item.OnRpcReceived.
    Scp1509(u16, u8),
    /// KeycardItem.OnKeycardUsed.
    Keycard(u16),
    /// Coin.OnFlipped.
    Coin(u16),
    /// An Animator trigger of one hub's own model.
    Trigger(u32, &'static str),
    /// SubcontrollerRpcMessage, by class with the first byte.
    Subcontroller(u32, &'static str, u8),
    /// Scp953GrappleHandler.OnDecisionMade, or the grapple itself with zero.
    Grapple(u32, u8),
}

/// ThirdpersonItemBase and the state of its subclasses.
struct Held {
    serial: u16,
    item: &'static Item,
    /// UsableItemThirdperson.IsUsing, FirearmThirdpersonItem._isReloading.
    active: bool,
    /// The second AnimState3p is the target (jailbird), or an ADS is.
    target: bool,
    /// CurWeight, _lastWeight, _lastReloadBlend or _lastWindupProgress.
    weight: f32,
    elapsed: f32,
    /// Scp1576Thirdperson._ikBlend.
    ik: f32,
    phase: u8,
    /// Scp1509Thirdperson._swung.
    swung: bool,
}

#[derive(Clone, Copy, PartialEq, Default)]
enum Stage {
    Retracting,
    Equipping,
    #[default]
    Done,
}

#[derive(Clone, Copy, PartialEq)]
enum Overlay {
    Flashed,
    Search,
}

pub(super) struct Body {
    name: &'static str,
    role: Role,
    age: f32,
    animator: Animator,
    /// WalkLayerWeight and the model rotation relative to a waypoint.
    walk: f32,
    yaw: SpawnPoint,
    retains: bool,
    delta: f32,
    uncomfortable: f32,
    /// Start and target of the turn, and its elapsed time.
    turn: Option<(f32, f32, f32)>,
    turn_cooldown: f32,
    /// Extra pitch of the model, by Scp939Model._curTilt.
    tilt: f32,
    // InventorySubcontroller.
    item: (i32, u16),
    stage: Stage,
    transition: f32,
    speed: f32,
    held: Option<Held>,
    cuffed: f32,
    // OverlayAnimationsSubcontroller.
    overlay: Option<Overlay>,
    sustain: f32,
    /// Seconds since the search animation was requested and started.
    search: Option<Option<f32>>,
    /// ZombieModel._prevConsume or PounceAnimation._pounceChargeLerped.
    progress: f32,
    /// Seconds since the lunge started, while Scp939Model._isLunging.
    lunge: Option<f32>,
    lunge_state: u8,
    /// FoxHuntTransitionAnimation: tracking, its time, walking magnitude and offset.
    hunting: bool,
    tracking: Option<f32>,
    walking: f32,
    offset: f32,
    offset_speed: f32,
    look_weight: f32,
    /// Scp3114Model._hadIdentity.
    disguised: bool,
    pounce: u8,

    /// PounceAnimation._ikCurrentWeight.
    grab: f32,
    look: Option<Look>,
    reach: Reach,
    posed: OnceLock<Arc<Model>>,
}

fn move_towards(from: f32, to: f32, step: f32) -> f32 {
    from + (to - from).clamp(-step, step)
}
/// Mathf.DeltaAngle.
fn delta_angle(from: f32, to: f32) -> f32 {
    let d = (to - from).rem_euclid(360.);
    if d > 180. { d - 360. } else { d }
}
fn heading(yaw: f32) -> Rotation {
    Rotation::from_axis_angle(&Vector::y_axis(), yaw.to_radians())
}
/// IdlePoseRetainerSubcontroller.TurningCurve.
fn turning(t: f32) -> f32 {
    let keys = [(0., 0., 0.), (0.114, 4.725, 123.39), (0.4377, 65.381, 65.75), (0.557, 68.14, -2.257), (0.7, 66., 0.)]
        .map(|(t, v, s)| (t, v, Some(s), Some(s)));
    evaluate(&keys, t) / TURN_ANGLE
}
/// LookatSubcontroller._bodyWeightOverDot.
fn body_weight(dot: f32) -> f32 {
    evaluate(&[(0., 0.501_53, 0.008_36), (1., 0., -0.501_53)].map(|(t, v, s)| (t, v, Some(s), Some(s))), dot)
}

/// LookatSubcontroller.IKLookatPass with the model facing +Z.
fn look_direction(camera: Vector<f32>) -> Vector<f32> {
    let flat = camera.x.hypot(camera.z).max(1e-6);
    let (mut x, mut z) = (camera.x / flat, camera.z / flat);
    if z < 0.03 {
        x = (1. - 0.03_f32 * 0.03).sqrt().copysign(x);
        z = 0.03;
    }
    let y = camera.y * if camera.y > 0. { 0.65 } else { 0.85 };
    let look = Vector::new(x * flat, y, z * flat).normalize();
    let ahead = Vector::new(0., look.y, 1.).normalize();
    look.slerp(&ahead, look.y.abs())
}

impl Held {
    fn new(serial: u16, item: &'static Item, animator: &mut Animator) -> Self {
        let firearm = item.kind.starts_with("Firearm");
        animator.set_often(Often::ItemBlend, if firearm { 1. } else { 0. });
        for (state, name) in [("0", "Override0"), ("1", "Override1"), ("2", "Override2"), ("run", "RunForward"), ("sprint", "SprintForward")] {
            if let Some(clip) = item.clips.get(state) {
                animator.set_clip(name, usize::try_from(*clip).ok());
            }
        }
        Self { serial, item, active: false, target: false, weight: 0., elapsed: 0., ik: 0., phase: 0, swung: false }
    }
    fn clip(&self, name: &str) -> Option<usize> {
        self.item.clips.get(name).and_then(|&c| usize::try_from(c).ok())
    }
    fn is(&self, kind: &str) -> bool {
        self.item.kind == kind
    }
    fn usable(&self) -> bool {
        self.item.kind.contains("Usable") || self.is("Scp1576Thirdperson")
    }
    fn melee(&self) -> bool {
        self.is("JailbirdThirdperson") || self.is("Scp1509Thirdperson")
    }
    /// ThirdpersonItemBase.GetWeightForLayer: ThirdpersonLayerWeight by AnimItemLayer3p.
    fn weight(&self, layer: usize, walk: f32) -> (f32, bool) {
        if self.melee() {
            return (1., layer != RIGHT && !self.target);
        }
        let lerp = |a: f32, b: f32| a + (b - a) * walk;
        let fixed = |right_only: bool, hand: [f32; 2], chest: [f32; 2]| match layer {
            4 => 1.,
            LEFT if right_only => 0.,
            LEFT | RIGHT => lerp(hand[0], hand[1]),
            MIDDLE => lerp(chest[0], chest[1]),
            _ => 0.,
        };
        let of = |p: &Processor| match p {
            Processor::Hybrid(_) => {
                let one = (fixed(true, [1., 0.75], [1., 0.]), layer != RIGHT);
                blend(one, (fixed(false, [1., 1.], [1., 0.3]), false), self.weight)
            }
            Processor::Fixed(right, a, b, c, d, blocked) => {
                (fixed(*right, [*a, *b], [*c, *d]), !blocked.contains(&(layer as u8)))
            }
        };
        let (weight, other) = match &self.item.layers[..] {
            [] => (0., true),
            [one] => of(one),
            [first, second, ..] => blend(of(first), of(second), self.weight),
        };
        if self.usable() {
            // UsableWearableThirdperson scales it over the use.
            let scale = if self.item.look.is_empty() { 1. } else { evaluate(&self.item.look, self.elapsed) };
            return (weight * scale, other && !self.active);
        }
        (weight, other)
    }
}
/// ThirdpersonLayerWeight.Lerp.
fn blend(a: (f32, bool), b: (f32, bool), t: f32) -> (f32, bool) {
    if t <= 0. {
        a
    } else if t >= 1. {
        b
    } else {
        (a.0 + (b.0 - a.0) * t, a.1 && b.1)
    }
}

/// What a frame of the world tells the model.
struct Frame {
    dt: f32,
    /// Velocity in world space and WalkSpeed.
    velocity: Vector<f32>,
    walk: f32,
    grounded: bool,
    noclip: bool,
    yaw: f32,
    camera: Rotation,
}

impl Body {
    fn new(name: &'static str, rig: &'static animator::Rig, role: Role, yaw: SpawnPoint) -> Self {
        let animator = Animator::new(rig);
        Self {
            name,
            role,
            age: 0.,
            retains: animator.has("StartTurn"),
            animator,
            walk: 0.,
            yaw,
            delta: 0.,
            uncomfortable: 0.,
            turn: None,
            turn_cooldown: 0.,
            tilt: 0.,
            item: (-1, 0),
            stage: Stage::Done,
            transition: 0.,
            speed: 1.,
            held: None,
            cuffed: 0.,
            overlay: None,
            sustain: 0.,
            search: None,
            progress: 0.,
            lunge: None,
            lunge_state: 0,
            hunting: false,
            tracking: None,
            walking: 0.,
            offset: 0.,
            offset_speed: 0.,
            look_weight: 1.,
            disguised: false,
            pounce: 0,
            look: None,
            reach: Reach::default(),
            grab: 0.,
            posed: OnceLock::new(),
        }
    }

    /// The hitboxes of the current pose.
    pub(super) fn model(&self) -> Arc<Model> {
        self.posed.get_or_init(|| Arc::new(Model::posed(self.animator.rig, &self.animator.pose(self.look, self.reach)))).clone()
    }
    /// Replaces the pose of a hub whose model is dragged by an SCP-953.
    pub(super) fn drag(&mut self, source: &Rig, moved: &[Isometry<f32>]) {
        let frames = self.animator.pose(None, Reach::default());
        let posed = Model::posed(self.animator.rig, &self.animator.rig.remapped(&frames, source, moved));
        self.posed = OnceLock::from(Arc::new(posed));
    }
    /// PounceAnimation.RootAttachmentPoint relative to the model.
    pub(super) fn attachment(&self) -> Isometry<f32> {
        self.animator.pose(self.look, self.reach)[self.animator.rig.settings.attach]
    }
    pub(super) fn animator(&self) -> &Animator {
        &self.animator
    }
    pub(super) fn is_fox(&self) -> bool {
        self.animator.has("PounceCharge")
    }
    /// GetCurrentAnimatorStateInfo(PounceLayerIndex).normalizedTime.
    pub(super) fn pounce_time(&self) -> f32 {
        self.animator.current(layer::POUNCE).map_or(0., |s| s.1)
    }
    pub(super) fn walk_weight(&self) -> f32 {
        self.walk
    }
    pub(super) fn shows(&self, name: &str) -> bool {
        self.name == name
    }
    /// FoxHuntTransitionAnimation.PositionOffset.
    pub(super) fn hunt_offset(&self) -> f32 {
        self.offset
    }

    /// AnimatedCharacterModel.Update and UpdateAnimatorParameters.
    fn walk(&mut self, f: &Frame, yaw: f32, scale: impl Fn([f32; 2]) -> f32) -> [f32; 2] {
        let still = !(f.grounded || self.age < SPAWN_GROUNDED) || f.noclip;
        let (mut direction, mut speed) = ([0.; 2], 0.);
        if !still {
            let v = heading(yaw).inverse() * f.velocity;
            let v = [v.x, v.z + self.offset_speed];
            let size = v[0].hypot(v[1]);
            if size > f32::EPSILON {
                direction = v.map(|x| x / size);
            }
            speed = if f.walk == 0. { 1. } else { size / f.walk };
        }
        speed *= scale(direction);
        let settings = &self.animator.rig.settings;
        let target = direction.map(|d| d * speed);
        let (damp, rate) = (settings.damp, evaluate(&settings.walk, speed));
        self.animator.damp(Often::Forward, target[1], damp, f.dt);
        self.animator.damp(Often::Strafe, target[0], damp, f.dt);
        self.animator.damp(Often::Speed, rate, damp, f.dt);
        self.animator.set_often(Often::Grounded, f32::from(u8::from(f.grounded || f.noclip || self.age < SPAWN_GROUNDED)));
        self.animator.set_often(Often::IsGrounded, f32::from(u8::from(f.grounded)));
        target
    }

    /// IdlePoseRetainerSubcontroller. Takes and returns the world rotation.
    fn turn(&mut self, f: &Frame, mut yaw: f32, target: [f32; 2]) -> f32 {
        let size = target[0].hypot(target[1]);
        self.walk = move_towards(self.walk, ((size - 0.12) / 0.18).clamp(0., 1.), f.dt * LAYER_SPEED);
        self.animator.set_weight(layer::WALK, self.walk);
        yaw += delta_angle(yaw, f.yaw) * self.walk;

        let previous = std::mem::replace(&mut self.delta, delta_angle(yaw, f.yaw));
        let excess = self.delta.abs() - MAX_DESYNC;
        if excess > 0. {
            yaw += excess.copysign(self.delta);
            self.delta = delta_angle(yaw, f.yaw);
            self.start_turn(yaw, f.yaw);
        }
        if self.turn.is_none_or(|t| t.2 > FAST_TURN_TIME) {
            if self.delta.abs() < UNCOMFORTABLE || self.delta * previous < 0. {
                self.uncomfortable = 0.;
            } else {
                if self.turn.is_none() {
                    self.uncomfortable += f.dt;
                }
                let t = (self.delta.abs() - UNCOMFORTABLE) / (TURN_ANGLE - UNCOMFORTABLE);
                if self.uncomfortable > UNCOMFORTABLE_DELAY * (1. - t.clamp(0., 1.)) {
                    self.uncomfortable = 0.;
                    self.start_turn(yaw, f.yaw);
                }
            }
        }
        if let Some((start, turn, elapsed)) = &mut self.turn {
            if self.walk > 0. {
                self.turn = None;
                return yaw;
            }
            self.animator.set("TurnDirection", *turn / TURN_ANGLE);
            *elapsed += f.dt;
            self.turn_cooldown -= f.dt;
            yaw = *start + *turn * turning(*elapsed);
            if *elapsed > TURN_TIME {
                self.turn = None;
            }
        }
        yaw
    }
    fn start_turn(&mut self, yaw: f32, target: f32) {
        if self.turn.is_none() || self.turn_cooldown <= 0. {
            self.turn_cooldown = TURN_COOLDOWN;
            self.animator.trigger("StartTurn");
        }
        self.turn = Some((yaw, delta_angle(yaw, target), 0.));
    }

    /// InventorySubcontroller.UpdateHeldItem.
    fn update_item(&mut self, dt: f32, current: (i32, u16)) {
        if self.item != current {
            self.item = current;
            self.stage = Stage::Retracting;
            let equip = animator::item(current.0).and_then(|i| i.equip.first().copied());
            self.speed = 2. / equip.unwrap_or(TRANSITION_TIME).min(TRANSITION_TIME).max(dt);
        }
        match self.stage {
            Stage::Retracting => {
                self.transition = (self.transition - dt * self.speed).max(0.);
                if self.transition <= 0. {
                    for name in ["Override0", "Override1", "Override2"] {
                        self.animator.set_clip(name, None);
                    }
                    for name in ["RunForward", "SprintForward"] {
                        self.animator.set_clip(name, Some(animator::default_clip(name)));
                    }
                    self.stage = Stage::Equipping;
                    self.held = animator::item(current.0).map(|item| Held::new(current.1, item, &mut self.animator));
                }
            }
            Stage::Equipping => {
                self.transition = (self.transition + dt * self.speed).min(1.);
                if self.transition >= 1. {
                    self.stage = Stage::Done;
                }
            }
            Stage::Done => {}
        }
        let t = self.transition;
        let smooth = t * t * (3. - 2. * t);
        let shown = if self.held.is_some() { smooth } else { 0. };
        for (i, id) in layer::ITEM.into_iter().enumerate() {
            let weight = self.held.as_ref().map_or(1., |h| h.weight(i, self.walk).0);
            self.animator.set_weight(id, smooth * weight);
        }
        self.animator.set_weight(layer::ITEM_WALK, self.walk * shown);
        self.animator.set_weight(layer::ITEM_IDLE, shown);
        self.animator.set_weight(layer::REGULAR_IDLE, 1. - shown);
    }

    /// OverlayAnimationsSubcontroller.UpdateAll.
    fn update_overlays(&mut self, dt: f32, flashed: bool, cuffed: bool) {
        if let Some(Some(time)) = &mut self.search {
            *time += dt;
        }
        let searching = self.search.is_some_and(|s| s.is_none_or(|t| t < SEARCH_LENGTH));
        // Neither blocks the other unless the hub is blind right now.
        let next = if flashed || self.sustain > 0. {
            Some(Overlay::Flashed)
        } else {
            searching.then_some(Overlay::Search)
        };
        let mut update = next == self.overlay;
        if !update {
            let speed = if next.is_none() { OVERLAY_SPEED } else { OVERLAY_DISABLE_SPEED };
            let mut visible = false;
            for id in layer::OVERLAY {
                let weight = move_towards(self.animator.weight(id), 0., speed * dt);
                self.animator.set_weight(id, weight);
                visible |= weight > 0.;
            }
            if !visible {
                let last = std::mem::replace(&mut self.overlay, next);
                match last {
                    Some(Overlay::Flashed) => self.sustain = 0.,
                    Some(Overlay::Search) => self.search = None,
                    None => {}
                }
                if next == Some(Overlay::Search) {
                    self.animator.trigger("FlavorOverlayTriggerInstant");
                    self.search = Some(Some(0.));
                }
                update = last.is_some();
            }
        }
        if update {
            if self.overlay == Some(Overlay::Flashed) {
                self.sustain = match (cuffed, flashed) {
                    (true, _) => 0.,
                    (_, true) => FLASHED_DECAY,
                    _ => self.sustain - dt,
                };
            }
            for (i, id) in layer::OVERLAY.into_iter().enumerate() {
                let mut target = match self.overlay {
                    Some(Overlay::Flashed) => (self.sustain / FLASHED_DECAY).clamp(0., 1.),
                    Some(Overlay::Search) => 1.,
                    None => 0.,
                };
                if let Some((weight, false)) = self.held.as_ref().filter(|_| target > 0.).map(|h| h.weight(i, self.walk)) {
                    target -= weight;
                }
                let weight = move_towards(self.animator.weight(id), target, OVERLAY_SPEED * dt);
                self.animator.set_weight(id, weight);
            }
        }
        match self.overlay {
            Some(Overlay::Flashed) => self.animator.set_clip("FlavorOverlay", Some(animator::default_clip("flashed"))),
            Some(Overlay::Search) => self.animator.set_clip("FlavorOverlay", Some(animator::default_clip("search"))),
            None => {}
        }
    }

    /// The listeners of the held item and of the model.
    fn hear(&mut self, id: u32, cue: Cue) {
        let animator = &mut self.animator;
        match cue {
            Cue::Trigger(hub, name) if hub == id => {
                if name == "SlapTrigger" {
                    let mirror = animator.get("MirrorSlap") != 0.;
                    animator.flag("MirrorSlap", !mirror);
                }
                animator.trigger(name);
            }
            Cue::Subcontroller(hub, class, value) if hub == id => match class {
                "OverlayAnimationsSubcontroller" => {
                    if self.overlay == Some(Overlay::Search) {
                        animator.trigger("FlavorOverlayTriggerSoft");
                    }
                    self.search.get_or_insert(None);
                }
                "SlashAnimation" => animator.trigger(if value != 0 { "SlashRight" } else { "SlashLeft" }),
                "DamagedAnimation" | "DamagedEffectSubcontroller" => {
                    animator.set("DamagedVariant", f32::from(value % 3));
                    animator.trigger("DamagedTrigger");
                }
                _ => {}
            },
            Cue::Grapple(hub, decision) if hub == id => {
                animator.set("GrappleDecision", f32::from(decision));
                animator.trigger("OnGrapple");
            }
            _ => {
                if let Some(held) = &mut self.held {
                    held.hear(animator, cue);
                }
            }
        }
    }

    /// LookatSubcontroller for the models that have it.
    fn look(&mut self, f: &Frame, yaw: f32, body: f32) {
        self.look = None;
        if !self.retains {
            return;
        }
        let dir = look_direction(heading(yaw).inverse() * (f.camera * Vector::z()));
        let mut look = Look { dir, global: self.look_weight, body: body_weight(dir.z) * body, head: 1. };
        if let Some(held) = &self.held {
            let t = self.transition;
            let (mut global, mut body) = (look.global, look.body);
            held.look(&mut global, &mut body, dir.y);
            look.global += (global - look.global) * t;
            look.body += (body - look.body) * t;
        }
        self.look = Some(look);
    }

    /// ThirdpersonItemBase.OnAnimIK and OverlayAnimationsSubcontroller.ScaleIk.
    fn reach(&mut self, f: &Frame, yaw: f32, code: u32) {
        self.reach = Reach::default();
        let Some(held) = &self.held else {
            return;
        };
        let free = |i: usize| 1. - self.animator.weight(layer::OVERLAY[i]);
        let holds = |when: &[(i32, u8)]| when.iter().all(|&(i, status)| (code >> i & 1 != 0) == (status != 0));
        let left = held.item.left.iter().find(|(_, _, when)| holds(when)).map(|a| Vector::from(a.0));
        if !held.item.kind.starts_with("Firearm") {
            let weight = if held.is("Scp1576Thirdperson") { held.ik } else { 1. };
            self.reach.left = left.map(|at| (at, weight * free(LEFT)));
            return;
        }
        let scale = (self.transition - held.weight.max(0.)).clamp(0., 1.);
        self.reach.left = left.map(|at| (at, scale * free(LEFT)));
        let camera = heading(yaw).inverse() * f.camera;
        if let Some([x, y, z, w]) = held.item.right {
            let hand = Rotation::new_normalize(rapier3d::na::Quaternion::new(w, x, y, z));
            self.reach.right = Some((camera * hand, scale * free(RIGHT)));
        }
        // RightHandIKHandler.GetCurSettings.
        let first = |list: &[animator::Push]| {
            list.iter().find(|s| holds(&s.2)).map_or((0., Vector::zeros()), |s| (s.0, Vector::from(s.1)))
        };
        let ads = (1. - self.animator.often(Often::ItemBlend).unwrap_or_default()).clamp(0., 1.);
        let (hip, aim) = (first(&held.item.hip), first(&held.item.ads));
        let weight = hip.0 + (aim.0 - hip.0) * ads;
        if weight > 0. {
            self.reach.push = Some((camera * hip.1.lerp(&aim.1, ads), weight * scale * free(RIGHT)));
        }
    }

    /// FoxHuntTransitionAnimation.Update.
    fn hunt(&mut self, dt: f32, hunting: bool, strafe: f32) {
        self.offset_speed = 0.;
        if hunting != self.hunting {
            self.hunting = hunting;
            self.tracking = Some(0.);
            self.walking = 0.;
            self.animator.flag("FoxHuntState", hunting);
        }
        let rig = self.animator.rig;
        let (Some(tracked), Some(curves)) = (self.tracking, rig.settings.hunt.get(usize::from(hunting))) else {
            return;
        };
        // States of the transition layer: idle, enter and exit.
        let Some((state, time)) = self.animator.current(layer::HUNT_TRANSITION) else {
            return;
        };
        if state != if hunting { 1 } else { 2 } {
            return;
        }
        let t = time.clamp(0., 1.);
        self.offset = evaluate(&curves[2], t) * HUNT_OFFSET;
        self.tracking = if t >= 1. && tracked > rig.settings.tracking { None } else { Some(tracked + dt) };
        self.walking = self.walking.max(self.animator.get("Forward").hypot(strafe));
        let (still, moving) = (evaluate(&curves[0], t), evaluate(&curves[1], t));
        self.animator.set_weight(layer::HUNT_WALK, still + (moving - still) * self.walking.clamp(0., 1.));
    }
}

impl Held {
    /// ILookatModifier.ProcessLookat of each item.
    fn look(&self, global: &mut f32, body: &mut f32, up: f32) {
        if self.item.kind.starts_with("Firearm") {
            *body = (*body * self.item.body[0] + self.item.body[1]).clamp(0., 1.);
            if self.weight > 0. {
                let a = (1. - self.weight).clamp(0., 1.);
                *global *= a + (1. - a) * (up / 2.).abs().min(1.);
            }
        } else if self.is("ThrowableItemThirdperson") {
            *body = (*body + self.weight).clamp(0., 1.);
        } else if self.is("MicroHIDThirdperson") {
            let rest = (1. - (self.weight * 3.).clamp(0., 1.)).powi(3);
            *body += 0.5;
            *body += (1. - *body) * (1. - rest);
        } else if self.is("CoinThirdperson") {
            // The time of the last flip starts at the beginning of the round.
            if self.active {
                *global *= evaluate(&self.item.look, self.elapsed);
            }
        } else if self.usable() {
            let target = *global * (1. - self.weight).clamp(0., 1.);
            let t = if self.item.look.is_empty() { 1. } else { evaluate(&self.item.look, self.elapsed) };
            *global += (target - *global) * t.clamp(0., 1.);
        }
    }

    fn hear(&mut self, animator: &mut Animator, cue: Cue) {
        use crate::inventory::{jailbird::msg as jailbird, scp1509::msg as machete};
        let mut swing = |held: &mut Self, clip: &str| {
            held.target = false;
            animator.set_clip("Override0", held.clip(clip));
            animator.trigger(REPLAY_INSTANT);
        };
        match cue {
            Cue::Throw(serial, kind) if serial == self.serial => {
                let clip = match kind {
                    3 => {
                        self.target = false;
                        return;
                    }
                    0 => "begin",
                    _ => "throw",
                };
                self.target = true;
                animator.set_clip("Override1", self.clip(clip));
                animator.trigger(REPLAY_INSTANT);
            }
            Cue::Jailbird(serial, rpc) if serial == self.serial => match rpc {
                jailbird::ATTACK_PERFORMED if self.target => swing(self, "hit"),
                jailbird::ATTACK_TRIGGERED => swing(self, "swing"),
                jailbird::CHARGE_FAILED => self.target = false,
                jailbird::CHARGE_LOAD_TRIGGERED | jailbird::CHARGE_STARTED => self.target = true,
                _ => {}
            },
            Cue::Scp1509(serial, machete::ATTACK_TRIGGERED) if serial == self.serial => {
                swing(self, if self.swung { "swing2" } else { "swing" });
                self.swung = !self.swung;
            }
            Cue::Keycard(serial) if serial == self.serial && self.is("KeycardThirdpersonItem") => {
                animator.set_often(Often::ItemBlend, 1.);
                animator.trigger(REPLAY_SOFT);
            }
            Cue::Coin(serial) if serial == self.serial => {
                (self.active, self.elapsed) = (true, 0.);
                animator.set_clip("Override0", self.clip("throw"));
                animator.trigger(REPLAY_SOFT);
            }
            _ => {}
        }
    }

    /// ThirdpersonItemBase.Update.
    fn update(&mut self, animator: &mut Animator, dt: f32, world: &World, id: u32) {
        let blend = animator.often(Often::ItemBlend).unwrap_or_default();
        if self.item.kind.starts_with("Firearm") {
            self.elapsed += dt;
            let reloading = self.active && self.elapsed < self.item.reload[0];
            let target = if reloading { 2. } else { f32::from(u8::from(!self.target)) };
            let blend = move_towards(blend, target, dt * 4.);
            animator.set_often(Often::ItemBlend, blend);
            self.weight = blend - 1.;
            let (ads, reloading) = world.firearm_display(self.serial);
            self.target = ads;
            if reloading && !std::mem::replace(&mut self.active, reloading) {
                self.elapsed = 0.;
                animator.trigger(REPLAY_SOFT);
            }
            self.active = reloading;
        } else if self.usable() {
            let gramophone = self.is("Scp1576Thirdperson");
            let mut using = world.using_item(id) == Some(self.serial);
            if gramophone && self.elapsed > self.item.end[0] {
                // Scp1576Thirdperson leaves the pose before the use ends.
                using = false;
            }
            if using && !self.active {
                self.elapsed = 0.;
                animator.trigger(REPLAY_SOFT);
            }
            if self.active != using && !gramophone {
                self.elapsed = 0.;
            }
            self.active = using;
            self.weight = (self.weight + dt * if using { 8. } else { -5. }).clamp(0., 1.);
            animator.set_often(Often::ItemBlend, self.weight);
            if using {
                self.elapsed += dt;
            } else if gramophone && world.using_item(id).is_none() {
                self.elapsed = 0.;
            }
            self.ik = move_towards(self.ik, f32::from(u8::from(!using)), dt * 4.);
        } else if self.is("ThrowableItemThirdperson") {
            let target = f32::from(u8::from(self.target));
            if self.weight != target {
                self.weight = move_towards(self.weight, target, dt * if target > self.weight { 8.5 } else { 3.5 });
                animator.set_often(Often::ItemBlend, self.weight);
            }
        } else if self.melee() {
            animator.set_often(Often::ItemBlend, move_towards(blend, f32::from(u8::from(self.target)), dt * 5.));
        } else if self.is("MicroHIDThirdperson") {
            use crate::inventory::micro_hid::phase;
            let (now, windup) = world.micro_display(self.serial);
            self.weight = windup;
            let mut blend = blend - blend * (dt * self.item.wind[1]).min(1.);
            let previous = std::mem::replace(&mut self.phase, now);
            match now {
                phase::WINDING_UP => {
                    if previous != now {
                        self.elapsed = 0.;
                        animator.trigger(REPLAY_INSTANT);
                        animator.set_clip("Override0", self.clip("0"));
                    }
                    blend = 1.;
                    self.elapsed += dt;
                }
                phase::WINDING_DOWN if self.elapsed >= self.item.wind[0] => {
                    blend = 0.;
                    if previous != now {
                        animator.set_clip("Override0", self.clip("down"));
                        animator.trigger(REPLAY_INSTANT);
                    }
                }
                phase::WOUND_UP => blend = 1.,
                phase::FIRING => blend = 2.,
                _ => {}
            }
            animator.set_often(Often::ItemBlend, blend);
        } else {
            self.elapsed += dt;
        }
    }
}

impl World {
    /// Queues what the models of every hub react to.
    pub(crate) fn animation_cue(&self, cue: Cue) {
        self.movement.cues.lock().unwrap().push(cue);
    }

    /// The Update, Animator and IK passes of every character model.
    pub(super) fn update_bodies(&mut self, srv: &Server, ids: &[u32], dt: f32) {
        let cues = std::mem::take(&mut *self.movement.cues.lock().unwrap());
        for &id in ids {
            let old = self.movement.bodies.remove(&id);
            if let Some(body) = self.advance_body(srv, id, old, &cues, dt) {
                self.movement.bodies.insert(id, body);
            }
        }
    }

    fn advance_body(&self, srv: &Server, id: u32, old: Option<Box<Body>>, cues: &[Cue], dt: f32) -> Option<Box<Body>> {
        let motor = self.movement.motors.get(&id)?;
        let name = self.shown_model(id)?;
        let rig = animator::rig(name)?;
        let role = self.current_role(id)?.role;
        let position = srv.identity(id)?.position;
        let hub_yaw = motor.yaw(&self.layout);
        let point = |yaw: f32| {
            let at = self.layout.relative(position, yaw).unwrap_or_default();
            SpawnPoint { yaw: self.layout.relative_yaw(at.waypoint, yaw), ..at }
        };
        // Setup rebinds the Animator for every new owner.
        let mut b = old
            .filter(|b| b.shows(name) && b.role == role && b.age <= motor.active_time())
            .unwrap_or_else(|| Box::new(Body::new(name, rig, role, point(hub_yaw))));
        b.age = motor.active_time();
        b.posed = OnceLock::new();
        for &cue in cues {
            b.hear(id, cue);
        }
        let f = Frame {
            dt,
            velocity: Vector::from(motor.velocity),
            walk: motor.speeds[2],
            grounded: motor.grounded,
            noclip: motor.noclip,
            yaw: hub_yaw,
            camera: self.camera_pose(srv, id)?.1,
        };
        let own = crate::movement::hitboxes::model_name(role, self.holiday) == Some(name);
        let mut yaw = if b.retains { self.layout.world_yaw(b.yaw.waypoint, b.yaw.yaw) } else { hub_yaw };
        let focus = if own && role == Role::Scp939 { motor.effects.focus } else { 0. };
        let shown_yaw = if focus > 0. { self.dog_model_yaw(id).map_or(yaw, f32::to_degrees) } else { yaw };
        let fox_walk = crate::layout::settings(Role::Scp953).map_or(1., |s| s.speeds[2]);
        let settings = &rig.settings;
        let target = b.walk(&f, shown_yaw, |d| {
            if focus > 0. {
                1. + (evaluate(&settings.focus_params_correction_curve, focus) - 1.) * d[1].abs()
            } else if own && role == Role::Scp953 && fox_walk > 0. {
                f.walk / fox_walk
            } else {
                1.
            }
        });
        if b.retains {
            yaw = b.turn(&f, yaw, target);
            b.yaw = point(yaw);
        }
        let mut shown_yaw = yaw;
        let mut body = 1.;
        if own {
            self.pose_scp(id, role, &mut b, &f, target, &mut shown_yaw, &mut body);
        }

        let current = self.held_item(id).map_or((-1, 0), |(kind, serial)| (kind as i32, serial));
        let cuffed = self.is_disarmed(id);
        if b.animator.often(Often::ItemBlend).is_some() {
            if let Some(held) = &mut b.held {
                held.update(&mut b.animator, dt, self, id);
            }
            b.update_item(dt, current);
            b.cuffed = move_towards(b.cuffed, f32::from(u8::from(cuffed)), dt * CUFF_SPEED);
            b.animator.set_weight(layer::CUFFED, b.cuffed);
            b.update_overlays(dt, self.effect(id, crate::inventory::effects::index::FLASHED) != 0, cuffed);
        }
        b.animator.update(dt);
        b.look(&f, shown_yaw, body);
        let code = b.held.as_ref().map_or(0, |h| self.firearm_code(h.serial));
        b.reach(&f, shown_yaw, code);
        if own && b.grab > 0. {
            let turn = heading(shown_yaw);
            let root = Isometry::from_parts((Vector::from(position) + Vector::y() * b.offset).into(), turn);
            b.reach.grab = self.grapple_hand(id).map(|hand| (root.inv_mul(&hand), b.grab));
        }
        Some(b)
    }

    /// The Update of the SCP subclasses of AnimatedCharacterModel.
    #[allow(clippy::too_many_arguments)]
    fn pose_scp(&self, id: u32, role: Role, b: &mut Body, f: &Frame, target: [f32; 2], yaw: &mut f32, body: &mut f32) {
        let motor = &self.movement.motors[&id];
        let dt = f.dt;
        match role {
            Role::Scp096 => {
                let state = motor.effects.scp096;
                let enraged = matches!(state, Scp096State::Enraged | Scp096State::Charging | Scp096State::PryingGate);
                let (attacking, left) = motor.rage.swing();
                for (name, value) in [
                    ("Enraged", enraged),
                    ("Enraging", state == Scp096State::Distressed),
                    ("Charging", state == Scp096State::Charging),
                    ("TryNotToCry", state == Scp096State::TryingNotToCry),
                    ("Attack", attacking),
                    ("LeftAttack", left),
                    ("PryGate", state == Scp096State::PryingGate),
                    ("Calming", state == Scp096State::Calming),
                ] {
                    b.animator.flag(name, value);
                }
            }
            Role::Scp106 => {
                let submerged = motor.sinkhole.submerged;
                let duration = motor.sinkhole.transition_time();
                if duration > 0. {
                    b.animator.set("TransitionSpeed", SUBMERGE_TIME[usize::from(submerged)] / duration);
                }
                b.animator.flag("IsSubmerged", submerged);
            }
            Role::Scp0492 => {
                b.animator.set_weight(layer::ZOMBIE_STRAFE, b.animator.get("Strafe").abs());
                let step = if motor.corpse.active() { dt } else { -dt };
                let consume = (b.progress + step * CONSUME_SPEED).clamp(0., 1.);
                if consume != b.progress {
                    if b.progress == 0. {
                        b.animator.trigger("Eat");
                    }
                    b.animator.set_weight(layer::ZOMBIE_CONSUME, consume);
                    b.progress = consume;
                }
            }
            Role::Scp3114 => {
                let Some((strangling, dancing, variant, status)) = self.skeleton_pose(id) else {
                    return;
                };
                b.animator.flag("Strangling", strangling);
                b.animator.set("DanceVariant", f32::from(variant));
                b.animator.flag("Stealing", status == 1);
                for (id, active) in [(layer::STRANGLE, strangling), (layer::DANCE, dancing)] {
                    let weight = move_towards(b.animator.weight(id), f32::from(u8::from(active)), dt * SKELETON_SPEED);
                    b.animator.set_weight(id, weight);
                }
                if status == 0 && std::mem::take(&mut b.disguised) {
                    b.animator.trigger("Reveal");
                }
                b.disguised |= status == 2;
            }
            Role::Scp939 => {
                let Some(dog) = self.movement.dogs.get(&id) else {
                    return;
                };
                if let Some(time) = &mut b.lunge {
                    *time += dt;
                }
                if b.lunge_state != dog.lunge {
                    b.lunge_state = dog.lunge;
                    match dog.lunge {
                        0 => b.lunge = None,
                        state => {
                            if state == LUNGE_TRIGGERED || b.lunge.is_none() {
                                b.lunge = Some(0.);
                            }
                            b.animator.set("LungeState", f32::from(state));
                            b.animator.trigger("LungeTrigger");
                        }
                    }
                }
                let settings = &b.animator.rig.settings;
                let tilt = match b.lunge {
                    Some(t) if dog.lunge == LUNGE_TRIGGERED => evaluate(&settings.tilt_over_time, t),
                    _ => 0.,
                };
                b.tilt += (tilt - b.tilt) * (dt * settings.tilt).min(1.);
                let focus = motor.effects.focus;
                b.animator.flag("AmnesticCharging", dog.cloud_target);
                b.animator.set("Focus", focus);
                let weight = if b.lunge.is_some() { 1. } else { evaluate(&settings.focus_override_anim, focus) };
                b.animator.set_weight(layer::FOCUS, weight);
                *body = 1. - focus;
                if focus > 0. {
                    let frozen = self.frozen_rotation(dog);
                    let t = b.lunge.map_or(focus * 3., |t| 1. - t * LUNGE_ROTATE).clamp(0., 1.);
                    let turn = delta_angle(f.yaw, frozen) * t;
                    *yaw = f.yaw + turn;
                    b.animator.damp(Often::FocusDirection, turn, 0.4, dt);
                }
            }
            Role::Scp953 => {
                let Some((hunting, blend, state, charge)) = self.fox_pose(id) else {
                    return;
                };
                b.hunt(dt, hunting, target[0]);
                *body = 1. - blend;
                if b.pounce != state {
                    b.pounce = state;
                    match state {
                        2 => b.animator.trigger("OnPounceStarted"),
                        3 | 4 => b.animator.trigger("OnPounceEnd"),
                        _ => {}
                    }
                }
                let held = state == 5 && self.grapple_undecided(id);
                b.grab = (b.grab + dt * if held { GRAB_SPEED } else { -LET_GO_SPEED }).clamp(0., 1.);
                let charge = if state == 2 { 1. } else { charge };
                b.progress += (charge - b.progress) * (dt * CHARGE_LERP).min(1.);
                b.animator.set("PounceCharge", b.progress);
                if let Some([weight, walk, look]) = b.animator.curves(layer::POUNCE) {
                    let walk = walk * b.walk;
                    b.animator.set_weight(layer::POUNCE, (1. - walk) * weight);
                    b.animator.set_weight(layer::GRAPPLE, GRAPPLE_WEIGHT * walk * weight);
                    b.look_weight = look.min(1.);
                }
            }
            _ => {}
        }
    }

    /// The rotation of a hub's model, once its Animator runs.
    pub(super) fn body_rotation(&self, id: u32) -> Option<Rotation> {
        let b = self.movement.bodies.get(&id)?;
        let motor = self.movement.motors.get(&id)?;
        let (hub, focus) = (motor.yaw(&self.layout), motor.effects.focus);
        if let Some(dog) = self.movement.dogs.get(&id).filter(|_| focus > 0.) {
            let t = b.lunge.map_or(focus * 3., |t| 1. - t * LUNGE_ROTATE).clamp(0., 1.);
            let yaw = hub + delta_angle(hub, self.frozen_rotation(dog)) * t;
            return Some(heading(yaw) * Rotation::from_axis_angle(&Vector::x_axis(), b.tilt.to_radians()));
        }
        Some(heading(if b.retains { self.layout.world_yaw(b.yaw.waypoint, b.yaw.yaw) } else { hub }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{inventory::ItemType, test_support::Lobby};

    const DT: f32 = 1. / 60.;

    async fn player(role: Role) -> (Lobby, u32) {
        let mut l = Lobby::new(1, Default::default()).await;
        let id = l.players[0];
        l.set_role(id, role);
        let m = l.world.movement.motors.get_mut(&id).unwrap();
        (m.look, m.grounded) = ([0, 32768], true);
        (l, id)
    }
    fn run(l: &mut Lobby, id: u32, seconds: f32) {
        for _ in 0..(seconds / DT).round() as usize {
            l.world.movement.motors.get_mut(&id).unwrap().grounded = true;
            l.world.update_bodies(&l.server, &[id], DT);
        }
    }
    /// Every hitbox center relative to the hub, in the frame of the hub's look.
    fn centers(l: &Lobby, id: u32) -> Vec<Vector<f32>> {
        let posed = l.world.hitboxes(id, Vector::zeros()).unwrap();
        let hub = heading(l.world.movement.motors[&id].yaw(&l.world.layout));
        (0..posed.count()).map(|i| hub.inverse() * posed.center(i)).collect()
    }
    /// The largest move of a hitbox between two poses.
    fn moved(a: &[Vector<f32>], b: &[Vector<f32>]) -> f32 {
        a.iter().zip(b).map(|(a, b)| (a - b).norm()).fold(0., f32::max)
    }

    fn walk(l: &mut Lobby, id: u32, speed: f32) {
        let yaw = l.world.movement.motors[&id].yaw(&l.world.layout);
        l.world.movement.motors.get_mut(&id).unwrap().velocity = (heading(yaw) * Vector::z() * speed).into();
    }
    fn hold(l: &mut Lobby, id: u32, item: ItemType) -> u16 {
        for old in l.world.inventory(id).unwrap().items.iter().map(|i| i.0).collect::<Vec<_>>() {
            l.world.server_remove_item(&mut l.server, id, old);
        }
        let serial = l.world.server_add_item(&mut l.server, id, item).unwrap();
        l.world.server_select_item(&mut l.server, id, serial);
        serial
    }
    /// A Class-D right in front of a Scientist, from all sides, standing and running.
    #[tokio::test]
    async fn shots_from_close_up_land() {
        use crate::{movement::ballistics::Bullet, stats::StatId};
        let config = sl_config::GameConfig { spawn_protect_enabled: false, ..Default::default() };
        let mut l = Lobby::new(2, config).await;
        let (a, b) = (l.players[0], l.players[1]);
        l.set_role(a, Role::Scientist);
        l.set_role(b, Role::ClassD);
        hold(&mut l, a, ItemType::GunCOM15);
        let eyes = l.world.camera_pose(&l.server, a).unwrap().0;
        let (mut shots, mut missed) = (0, Vec::new());
        for turn in 0..12 {
            for speed in [0., 2.8, 5.4] {
                for facing in [0., 90., 180., 270.] {
                    let toward = heading(turn as f32 * 30.) * Vector::z();
                    l.look_along(b, eyes + toward * 2., heading(turn as f32 * 30. + facing) * Vector::z());
                    walk(&mut l, b, speed);
                    run(&mut l, b, 0.4);
                    for distance in [0.3, 0.5, 0.7, 0.9, 1.2, 2.] {
                        l.look_along(a, eyes, toward);
                        l.look_along(b, eyes + toward * distance, heading(turn as f32 * 30. + facing) * Vector::z());
                        // The head, the chest and the hips.
                        for below in [0., 0.45, 0.8] {
                            let rotation = Rotation::face_towards(&(toward * distance - Vector::y() * below), &Vector::y());
                            let mut shot = l.world.current_shot(&l.server, a).unwrap();
                            shot.rotation = l.world.layout.anchor_rotation(shot.owner.waypoint).inverse() * rotation;
                            let bullet = Bullet {
                                beam: None, buckshot: None, impact: None, reason: None, weapon: 0, ammo: 0, damage: 1.,
                                penetration: 1., full: 50., falloff: 10., inaccuracy: 0., running: 0., count: 1, barrels: &[],
                            };
                            let before = l.world.stats(b).unwrap().cur(StatId::Health);
                            l.world.hitscan(&mut l.server, a, &shot, bullet);
                            let after = l.world.stats(b).unwrap().cur(StatId::Health);
                            shots += 1;
                            if after >= before {
                                missed.push((distance, below, speed, facing, turn * 30));
                            }
                            if after < 50. {
                                l.set_role(b, Role::ClassD);
                                walk(&mut l, b, speed);
                                run(&mut l, b, 0.4);
                                l.look_along(b, eyes + toward * distance, heading(turn as f32 * 30. + facing) * Vector::z());
                            }
                        }
                    }
                }
            }
        }
        for distance in [0.3, 0.5, 0.7, 0.9, 1.2, 2.] {
            for below in [0., 0.45, 0.8] {
                let n = missed.iter().filter(|m| (m.0, m.1) == (distance, below)).count();
                println!("close up: {distance} m away, {below} m below the eyes: {n} of {} missed", shots / 18);
            }
        }
        println!("close up: {:?}", &missed[..missed.len().min(40)]);
        assert!(missed.iter().all(|m| m.0 < 0.9), "{} of {shots}", missed.len());
    }

    // Hitbox indices of the human models.
    const HEAD: usize = 4;
    const LEFT_FOREARM: usize = 6;
    const LEFT_SHIN: usize = 11;
    const RIGHT_FOREARM: usize = 8;
    const RIGHT_SHIN: usize = 14;

    #[tokio::test]
    async fn legs_swing_while_walking_and_rest_when_stopped() {
        let (mut l, id) = player(Role::NtfCaptain).await;
        run(&mut l, id, 1.);
        let idle = centers(&l, id);
        assert!(l.world.movement.bodies[&id].walk == 0.);
        walk(&mut l, id, 3.9);
        run(&mut l, id, 1.);
        let mut apart = 0_f32;
        for _ in 0..40 {
            run(&mut l, id, DT);
            let c = centers(&l, id);
            apart = apart.max((c[LEFT_SHIN].z - c[RIGHT_SHIN].z).abs());
        }
        assert!(apart > 0.4, "{apart}");
        // Animator time stops in the air, and the walk layer fades out.
        walk(&mut l, id, 0.);
        run(&mut l, id, 1.5);
        let far = moved(&idle, &centers(&l, id));
        // Only the breathing differs.
        assert!(far < 0.08, "{far}");
    }

    #[tokio::test]
    async fn the_upper_body_follows_the_camera_and_the_held_item() {
        let (mut l, id) = player(Role::NtfCaptain).await;
        run(&mut l, id, 1.);
        let idle = centers(&l, id);
        let look = |l: &mut Lobby, pitch: u16| {
            l.world.movement.motors.get_mut(&id).unwrap().look = [0, pitch];
            run(l, id, 0.1);
            centers(l, id)
        };
        let (up, down) = (look(&mut l, 60000), look(&mut l, 5000));
        assert!(down[HEAD].z > up[HEAD].z + 0.1, "{:?} {:?}", up[HEAD], down[HEAD]);
        look(&mut l, 32768);
        // Both hands go to a rifle, only the right one to a keycard.
        hold(&mut l, id, ItemType::GunE11SR);
        run(&mut l, id, 1.5);
        let rifle = centers(&l, id);
        assert!(rifle[LEFT_FOREARM].z > idle[LEFT_FOREARM].z + 0.1);
        // Looking down leans over the sights.
        assert!(look(&mut l, 5000)[HEAD].z > down[HEAD].z + 0.05);
        look(&mut l, 32768);
        hold(&mut l, id, ItemType::KeycardJanitor);
        run(&mut l, id, 1.5);
        let card = centers(&l, id);
        assert!(card[LEFT_FOREARM].z < rifle[LEFT_FOREARM].z - 0.08);
        assert!(l.world.movement.bodies[&id].reach.left.is_none());
        assert!(l.world.movement.bodies[&id].reach.right.is_none());
    }

    #[tokio::test]
    async fn swings_and_throws_play_once() {
        let (mut l, id) = player(Role::Tutorial).await;
        let bird = hold(&mut l, id, ItemType::Jailbird);
        run(&mut l, id, 1.5);
        let rest = centers(&l, id);
        l.world.animation_cue(Cue::Jailbird(bird, crate::inventory::jailbird::msg::ATTACK_TRIGGERED));
        let mut peak = 0_f32;
        for _ in 0..40 {
            run(&mut l, id, DT);
            peak = peak.max((centers(&l, id)[RIGHT_FOREARM] - rest[RIGHT_FOREARM]).norm());
        }
        assert!(peak > 0.15, "{peak}");
        // A cue for another serial changes nothing.
        let grenade = hold(&mut l, id, ItemType::GrenadeHE);
        run(&mut l, id, 1.5);
        l.world.animation_cue(Cue::Throw(grenade + 1, 0));
        run(&mut l, id, 0.2);
        let weight = |l: &Lobby| l.world.movement.bodies[&id].held.as_ref().unwrap().weight;
        assert_eq!(weight(&l), 0.);
        l.world.animation_cue(Cue::Throw(grenade, 0));
        run(&mut l, id, 0.2);
        assert_eq!(weight(&l), 1.);
        l.world.animation_cue(Cue::Throw(grenade, 3));
        run(&mut l, id, 0.4);
        assert_eq!(weight(&l), 0.);
    }

    #[tokio::test]
    async fn a_standing_model_turns_late_after_its_hub() {
        let (mut l, id) = player(Role::ClassD).await;
        run(&mut l, id, 0.5);
        let lag = |l: &Lobby| {
            let hub = heading(l.world.movement.motors[&id].yaw(&l.world.layout));
            hub.angle_to(&l.world.body_rotation(id).unwrap()).to_degrees()
        };
        assert!(lag(&l) < 0.1);
        let turn = |l: &mut Lobby, degrees: f32| {
            let m = l.world.movement.motors.get_mut(&id).unwrap();
            m.look[0] = m.look[0].wrapping_add((degrees / 360. * 65536.) as u16);
        };
        // A comfortable angle is kept.
        turn(&mut l, 30.);
        run(&mut l, id, 4.);
        assert!((lag(&l) - 30.).abs() < 0.1);
        // An uncomfortable one only for a while.
        turn(&mut l, 25.);
        run(&mut l, id, 0.5);
        assert!((lag(&l) - 55.).abs() < 0.1);
        run(&mut l, id, 2.5);
        assert!(lag(&l) < 0.5, "{}", lag(&l));
        // Never past the limit.
        turn(&mut l, 150.);
        run(&mut l, id, DT);
        assert!(lag(&l) < 95.1);
        // Walking aligns both.
        turn(&mut l, 30.);
        walk(&mut l, id, 3.9);
        run(&mut l, id, 0.5);
        assert!(lag(&l) < 0.1);
    }

    #[tokio::test]
    async fn scp_models_follow_their_state() {
        let (mut l, id) = player(Role::Scp096).await;
        run(&mut l, id, 0.5);
        let calm = centers(&l, id);
        // Enraged is only reached through the distress.
        l.world.movement.motors.get_mut(&id).unwrap().effects.scp096 = Scp096State::Distressed;
        run(&mut l, id, 1.);
        l.world.movement.motors.get_mut(&id).unwrap().effects.scp096 = Scp096State::Enraged;
        run(&mut l, id, 2.);
        let far = moved(&calm, &centers(&l, id));
        assert!(far > 0.1, "{far}");
        let head = l.world.hitboxes(id, Vector::zeros()).unwrap().head();
        assert!(head.is_some_and(|h| h.y > 0.));

        l.set_role(id, Role::Scp939);
        run(&mut l, id, 0.5);
        let top = |l: &Lobby| centers(l, id).iter().map(|c| c.y).fold(f32::MIN, f32::max);
        let standing = top(&l);
        l.world.movement.motors.get_mut(&id).unwrap().effects.focus = 1.;
        run(&mut l, id, 0.5);
        assert!(top(&l) < standing - 0.1);

        l.set_role(id, Role::Scp0492);
        run(&mut l, id, 0.5);
        let rest = centers(&l, id);
        l.world.animation_cue(Cue::Trigger(id, "Attack"));
        run(&mut l, id, 0.6);
        assert!(moved(&rest, &centers(&l, id)) > 0.15);
    }

    #[tokio::test]
    async fn every_animated_role_poses_near_its_capsule() {
        for role in (0..=30).filter_map(Role::from_i8) {
            let Some(name) = crate::movement::hitboxes::model_name(role, Default::default()) else {
                continue;
            };
            if animator::rig(name).is_none() {
                continue;
            }
            let (mut l, id) = player(role).await;
            for speed in [0., 4., 8.] {
                walk(&mut l, id, speed);
                run(&mut l, id, 0.5);
                for c in centers(&l, id) {
                    assert!(c.norm() < 1.8 && c.iter().all(|x| x.is_finite()), "{role:?} {speed} {c:?}");
                }
            }
        }
    }
}
