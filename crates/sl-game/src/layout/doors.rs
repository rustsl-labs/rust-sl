//! DoorVariant with BasicDoor, BreakableDoor, CheckpointDoor (sub-doors and
//! CheckpointSequenceController), PryableDoor, BasicNonInteractableDoor and
//! DummyDoor, plus AirlockController, EmergencyDoorRelease and the door
//! extensions (DoorNametagExtension, PermanentDoorLocker,
//! DoorRandomInitialStateExtension, DoorEventOpenerExtension). #11
//!
//! A door object can be listed by several NetworkIdentities: a checkpoint
//! identity enumerates its sub-doors, which also own an identity. Each
//! (netId, component) pair is a [`DoorView`] of one logical [`Door`].
use crate::sleepers::{Sleeper, Sleepers};
use crate::{HashMap, HashSet};
use super::{
    geometry::{pose, slot, Pose},
    rigs::{self, Animator, Roller},
    Layout, Part, Spawn, Vec3,
};
use crate::{roles::Team, world::Behaviour, World};
use rapier3d::prelude::{Point, Vector};
use serde::Deserialize;
use sl_core::{Server, RELIABLE};
use sl_mirror::{rpc::function_hash, NetworkWriter, Result};
use sl_plugin::api::{self, Player};

mod commands;
pub(crate) mod permissions;
#[allow(unused_imports)] // Used by SCP role providers and tests.
pub(crate) use permissions::flags;
use permissions::Requester;
#[cfg(test)]
mod tests;

/// DoorLockReason.
pub(crate) mod lock {
    pub const REGULAR_079: u16 = 1;
    pub const LOCKDOWN_079: u16 = 2;
    pub const WARHEAD: u16 = 4;
    pub const ADMIN_COMMAND: u16 = 8;
    pub const DECONT_LOCKDOWN: u16 = 0x10;
    pub const DECONT_EVACUATE: u16 = 0x20;
    pub const SPECIAL_DOOR_FEATURE: u16 = 0x40;
    pub const NO_POWER: u16 = 0x80;
    pub const ISOLATION: u16 = 0x100;
    pub const LOCKDOWN_2176: u16 = 0x200;
}
/// DoorLockMode.
pub(crate) mod mode {
    pub const FULL_LOCK: u8 = 0;
    pub const CAN_OPEN: u8 = 1;
    pub const CAN_CLOSE: u8 = 2;
    pub const SCP_OVERRIDE: u8 = 4;
}
/// DoorDamageType.
#[allow(dead_code)] // Hook for the Warhead, Decontamination and SCP owners.
pub(crate) mod damage {
    pub const NONE: u8 = 1;
    pub const SERVER_COMMAND: u8 = 2;
    pub const GRENADE: u8 = 4;
    pub const WEAPON: u8 = 8;
    pub const SCP_096: u8 = 0x10;
    pub const PARTICLE_DISRUPTOR: u8 = 0x20;
}

/// DoorLockUtils.GetMode.
pub(crate) fn lock_mode(reason: u16) -> u8 {
    use lock::*;
    if reason == 0 {
        mode::CAN_OPEN | mode::CAN_CLOSE
    } else if reason
        & (ADMIN_COMMAND | DECONT_LOCKDOWN | SPECIAL_DOOR_FEATURE | NO_POWER | LOCKDOWN_2176)
        != 0
    {
        mode::FULL_LOCK
    } else if reason & (REGULAR_079 | LOCKDOWN_079) != 0 {
        mode::SCP_OVERRIDE
    } else if reason & (WARHEAD | DECONT_EVACUATE) != 0 {
        mode::CAN_OPEN
    } else if reason & ISOLATION != 0 {
        mode::CAN_CLOSE
    } else {
        mode::CAN_OPEN | mode::CAN_CLOSE
    }
}
fn has(mode: u8, flag: u8) -> bool {
    mode & flag == flag
}

/// DoorAction, raised through DoorEvents.OnDoorAction.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum DoorAction {
    Opened,
    Closed,
    AccessDenied,
    Locked,
    Unlocked,
    Destroyed,
}
/// DoorEventOpenerExtension.OpenerEventType. Warhead and decontamination
/// call [`World::trigger_door_event`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[allow(dead_code)] // Hook for the Warhead, Decontamination and SCP owners.
pub(crate) enum OpenerEvent {
    WarheadStart,
    WarheadCancel,
    DeconEvac,
    DeconFinish,
    DeconReset,
}

pub(crate) const BEEP: &str =
    "System.Void Interactables.Interobjects.BasicDoor::RpcPlayBeepSound()";
pub(crate) const DENIED_ANIMS: &str = "System.Void Interactables.Interobjects.BasicDoor::PlayDeniedButtonAnims(Interactables.Interobjects.DoorUtils.DoorPermissionFlags)";
pub(crate) const CHECKPOINT_BEEP: &str =
    "System.Void Interactables.Interobjects.CheckpointDoor::RpcPlayDeniedBeep()";
pub(crate) const CHECKPOINT_ANIMS: &str = "System.Void Interactables.Interobjects.CheckpointDoor::PlayDeniedButtonAnims(Interactables.Interobjects.DoorUtils.DoorPermissionFlags)";
#[allow(dead_code)] // Hook for the Warhead, Decontamination and SCP owners.
pub(crate) const PRY: &str = "System.Void Interactables.Interobjects.PryableDoor::RpcPryGate()";
pub(crate) const ALARM: &str =
    "System.Void Interactables.Interobjects.AirlockController::RpcAlarm()";
pub(crate) const CLICK: &str =
    "System.Void Interactables.Interobjects.EmergencyDoorRelease::RpcTriggerClick()";

/// StandardDistanceVerification.DefaultMaxDistance * InteractLagCompensation.
const MAX_DISTANCE: f32 = 2.42 * 1.4;
/// DoorVariant._existenceCooldown: frames before Update reacts to SyncVars.
const EXISTENCE_FRAMES: u8 = 255;
/// DoorVariant.DeniedCooldown.
const DENIED_COOLDOWN: f32 = 1.;

/// Door component key and spawn root translation bits. Both views of a
/// nested door, and its geometry leaves, share this key.
pub(crate) type ObjectKey = (u32, [u32; 3]);
fn spawn_root(spawn: &Spawn) -> Pose {
    if spawn.asset >= 100000 {
        pose(spawn.position, spawn.rotation)
    } else {
        spawn.room_pose
    }
}
fn root_bits(root: &Pose) -> [u32; 3] {
    root.translation.vector.map(f32::to_bits).into()
}
pub(super) fn object_key(part: &Part, spawn: &Spawn) -> ObjectKey {
    (part.leaves.unwrap_or(0), root_bits(&spawn_root(spawn)))
}

/// Key of a door referenced by another component of the same spawn.
pub(super) fn sibling_key(door: u32, spawn: &Spawn) -> ObjectKey {
    (door, root_bits(&spawn_root(spawn)))
}

/// DoorCrusherExtension: MinCrushThreshold, MaxCrushThreshold, ScpCrushDamage,
/// IgnoreScps and the DeathCollider box as root-relative center, rotation and
/// half size.
#[derive(Deserialize, Clone, Copy)]
pub(crate) struct Crusher(pub f32, pub f32, pub f32, pub u8, pub (Vec3, [f32; 4], Vec3));

/// Per-prefab door data extracted by tools/asset-dump/layout.py.
#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct Config {
    /// DoorPermissionsPolicy: flags, RequireAll, Bypass2176.
    perms: (u16, u8, u8),
    /// DoorNametagExtension._nametag.
    name: Option<String>,
    /// The parent transform has a DoorNametagExtension (BaseDoorCommand "!*").
    tagged_parent: bool,
    /// Door transform relative to the room or connector root.
    pose: (Vec3, [f32; 4]),
    /// InteractableCollider ids and root-relative verification points.
    colliders: Vec<(u8, Vec3)>,
    /// DoorRandomInitialStateExtension.OpenChance.
    random: Option<f32>,
    /// PermanentDoorLocker: lock on open, lock on close, reason.
    locker: Option<(u8, u8, u16)>,
    /// DoorEventOpenerExtension is attached.
    opener: bool,
    crusher: Option<Crusher>,
    /// BasicDoor._cooldownDuration, _consideredOpenThreshold, _anticheatPassableThreshold.
    cooldown: f32,
    open: f32,
    passable: f32,
    /// BasicDoor.MainSource.maxDistance (DoorRippleTrigger).
    #[serde(default)]
    audio: f32,
    /// The AnimatorDoorDriver or RollerDoorDriver of the main driver.
    rig: Option<rigs::Instance>,
    /// RollerDoorDriver SmoothBoolean ToggleOn and ToggleOff durations.
    roller: Option<[f32; 2]>,
    /// BreakableDoor._maxHealth, _ignoredDamageSources and whether both
    /// _brokenPrefab and _objectToReplace are set.
    health: f32,
    ignored: u8,
    breakable: bool,
    /// INonInteractableDoor IgnoreLockdowns, IgnoreRemoteAdmin.
    inert: (u8, u8),
    /// CheckpointDoor.SubDoors (component keys) and OpenLoopTime, WarningTime.
    subs: Vec<u32>,
    sequence: (f32, f32),
    /// PryableDoor _pryAnimDuration, _openOnPrying, _blockPryingMask, _preventedRoles.
    pry: Option<(f32, u8, u16, Vec<i8>)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Breakable,
    Checkpoint,
    Pryable,
    NonInteractable,
    Dummy,
}
impl Kind {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "BreakableDoor" => Kind::Breakable,
            "CheckpointDoor" => Kind::Checkpoint,
            "PryableDoor" => Kind::Pryable,
            "BasicNonInteractableDoor" => Kind::NonInteractable,
            "DummyDoor" => Kind::Dummy,
            _ => return None,
        })
    }
    /// Subclasses of BasicDoor.
    fn basic(self) -> bool {
        matches!(
            self,
            Kind::Breakable | Kind::Pryable | Kind::NonInteractable
        )
    }
}

/// DoorPermissionsPolicy.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct Policy {
    pub required: u16,
    pub require_all: bool,
    pub bypass_2176: bool,
}
impl Policy {
    /// DoorPermissionsPolicy.CheckPermissions(DoorPermissionFlags).
    pub fn check(&self, flags: u16) -> bool {
        let ok = if self.require_all {
            flags & self.required == self.required
        } else {
            flags & self.required != 0
        };
        ok || self.required == 0
    }
}

/// Generated SyncVars, base to derived. `extra` holds BreakableDoor
/// _destroyed and _restrict106WhileLocked, PryableDoor
/// _restrict106WhileLocked or BasicNonInteractableDoor _blockScp106.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct SyncVars {
    pub target: bool,
    pub locks: u16,
    pub id: u8,
    pub extra: [bool; 2],
    pub sequence: u8,
}
impl SyncVars {
    fn parse(kind: Kind, b: &[u8]) -> Self {
        let mut v = SyncVars {
            target: b[0] != 0,
            locks: u16::from_le_bytes([b[1], b[2]]),
            id: b[3],
            ..Default::default()
        };
        match kind {
            Kind::Breakable => v.extra = [b[4] != 0, b[5] != 0],
            Kind::Checkpoint => v.sequence = b[4],
            Kind::Pryable | Kind::NonInteractable => v.extra[0] = b[4] != 0,
            Kind::Dummy => {}
        }
        v
    }
    /// Dirty bits that differ: 1 TargetState, 2 ActiveLocks, 4 DoorId, then
    /// 8 and 16 for the derived class.
    fn diff(&self, other: &Self) -> u64 {
        u64::from(self.target != other.target)
            | u64::from(self.locks != other.locks) << 1
            | u64::from(self.id != other.id) << 2
            | u64::from(self.extra[0] != other.extra[0] || self.sequence != other.sequence) << 3
            | u64::from(self.extra[1] != other.extra[1]) << 4
    }
}

/// One Mirror component of a door.
pub(crate) struct DoorView {
    kind: Kind,
    pub(crate) vars: SyncVars,
}
impl DoorView {
    pub(super) fn new(part: &Part, bytes: &[u8]) -> Option<Self> {
        part.cfg.as_ref()?;
        let kind = Kind::parse(&part.kind)?;
        Some(Self {
            kind,
            vars: SyncVars::parse(kind, bytes),
        })
    }
}
impl Behaviour for DoorView {
    // Each generated SerializeSyncVars level writes the whole syncVarDirtyBits.
    fn serialize(&self, w: &mut NetworkWriter, initial: bool, dirty: u64) -> Result<()> {
        let v = &self.vars;
        if initial {
            w.write_bool(v.target);
            w.write_u16(v.locks);
            w.write_u8(v.id);
        } else {
            w.write_u64(dirty);
            if dirty & 1 != 0 {
                w.write_bool(v.target);
            }
            if dirty & 2 != 0 {
                w.write_u16(v.locks);
            }
            if dirty & 4 != 0 {
                w.write_u8(v.id);
            }
        }
        if self.kind == Kind::Dummy {
            return Ok(());
        }
        if !initial {
            w.write_u64(dirty);
        }
        match self.kind {
            Kind::Checkpoint => {
                if initial || dirty & 8 != 0 {
                    w.write_u8(v.sequence);
                }
            }
            _ => {
                if initial || dirty & 8 != 0 {
                    w.write_bool(v.extra[0]);
                }
                if self.kind == Kind::Breakable && (initial || dirty & 16 != 0) {
                    w.write_bool(v.extra[1]);
                }
            }
        }
        Ok(())
    }
}

impl Sleeper for Door {
    fn rests(&self) -> bool {
        let v = &self.vars;
        let own = match self.kind {
            Kind::Breakable => self.prev_destroyed == v.extra[0],
            Kind::Pryable => self.pry_cooldown <= 0.,
            Kind::Checkpoint => v.sequence == 0,
            _ => true,
        };
        // An open part of a checkpoint is what its sequence waits for.
        let part = self.kind == Kind::Checkpoint || self.parent.is_some();
        own && !(part && v.target)
            && self.existence == 0
            && self.prev_lock == v.locks
            && self.prev_state == v.target
            && self.denied <= 0.
            && !self.pending
            && (!self.kind.basic() || !self.refresh && self.anim_cooldown <= 0.)
            && (self.cfg.locker.is_none() || !self.locker_dirty)
            && self.posed
            && self.driver.idle()
    }
    /// The other parts of the same checkpoint.
    fn kin(all: &[Self], i: usize) -> impl Iterator<Item = usize> + '_ {
        let top = all[i].parent.unwrap_or(i);
        std::iter::once(top).chain(all[top].subs.iter().copied()).filter(move |&k| k != i)
    }
}

/// IDoorDriver on the server.
enum Driver {
    /// AnimatorDoorDriver.
    Animator(Animator),
    /// RollerDoorDriver.
    Roller(Roller),
    /// DelegatedDoorDriver.
    Delegated(bool),
}
impl Driver {
    fn new(cfg: &Config) -> Self {
        match (cfg.rig, cfg.roller) {
            (Some(rig), Some(durations)) => Driver::Roller(Roller::new(rig, durations)),
            (Some(rig), None) => Driver::Animator(Animator::new(rig)),
            _ => Driver::Delegated(false),
        }
    }
    /// SetTargetState.
    fn set_target(&mut self, open: bool) {
        match self {
            Driver::Animator(animator) => animator.set(0, i32::from(open)),
            Driver::Roller(roller) => roller.set(open),
            Driver::Delegated(state) => *state = open,
        }
    }
    /// SetPryingTrigger.
    fn pry(&mut self, prying: bool) {
        match self {
            Driver::Animator(animator) => animator.set(rigs::PRY, i32::from(prying)),
            Driver::Roller(roller) if prying => roller.pry(),
            _ => {}
        }
    }
    /// Advances the animation. True when the leaves may have moved.
    fn tick(&mut self, dt: f32) -> bool {
        match self {
            Driver::Animator(animator) => animator.tick(dt),
            Driver::Roller(roller) => roller.tick(dt),
            Driver::Delegated(_) => false,
        }
    }
    /// Whether `tick` changes nothing until the next command.
    fn idle(&self) -> bool {
        match self {
            Driver::Animator(animator) => animator.idle(),
            Driver::Roller(roller) => roller.idle(),
            Driver::Delegated(_) => true,
        }
    }
    fn posed(&self) -> Option<(rigs::Instance, rigs::Posed)> {
        match self {
            Driver::Animator(animator) => Some((animator.instance(), animator.posed())),
            Driver::Roller(roller) => Some((roller.instance(), roller.posed())),
            Driver::Delegated(_) => None,
        }
    }
}

pub(crate) struct Door {
    pub kind: Kind,
    cfg: &'static Config,
    key: ObjectKey,
    pub views: Vec<(u32, usize)>,
    pub vars: SyncVars,
    pub policy: Policy,
    pub health: f32,
    prev_state: bool,
    prev_lock: u16,
    prev_destroyed: bool,
    existence: u8,
    trigger: Option<u32>,
    /// CollisionsDisablingReasons.DoorClosing and the pending reactivation.
    closing: bool,
    pending: bool,
    denied: f32,
    /// Transform of the room or connector the leaves were placed with.
    root: Pose,
    driver: Driver,
    /// Whether the leaves follow the driver yet, and the exact state its last
    /// Animator update left in the transforms.
    posed: bool,
    distance: f32,
    anim_cooldown: f32,
    refresh: bool,
    applied: Option<bool>,
    pry_cooldown: f32,
    pub pried: bool,
    pub subs: Vec<usize>,
    parent: Option<usize>,
    remaining: f32,
    pub position: Point<f32>,
    pub forward: Vector<f32>,
    colliders: Vec<(u8, Point<f32>)>,
    /// FacilityZone of each RoomIdentifier in Rooms.
    pub zones: Vec<u8>,
    /// DoorVariant.Rooms as indices into Layout.rooms.
    pub rooms: Vec<usize>,
    /// FacilityZone at the door position (DoorEventOpenerExtension).
    pub zone: u8,
    locker_dirty: bool,
    /// DoorVariant._collidersStatus and the destroyed leaves last applied.
    colliding: Option<(bool, bool)>,
    /// The slowdown of SCP-106 last written to its leaves.
    slowing: Option<(f32, bool)>,
}
impl Door {
    pub fn name(&self) -> Option<&'static str> {
        self.cfg.name.as_deref()
    }
    /// The (netId, component) a door RPC uses: its own identity.
    pub fn primary(&self) -> (u32, usize) {
        self.views
            .iter()
            .copied()
            .find(|v| v.1 == 0)
            .unwrap_or(self.views[0])
    }
    /// Points of the InteractableColliders of this door.
    pub fn buttons(&self) -> impl Iterator<Item = [f32; 3]> + '_ {
        self.colliders.iter().map(|(_, p)| p.coords.into())
    }
    /// INonInteractableDoor.IgnoreRemoteAdmin.
    pub fn ignore_remote_admin(&self) -> bool {
        matches!(
            self.kind,
            Kind::Breakable | Kind::NonInteractable | Kind::Dummy
        ) && self.cfg.inert.1 != 0
    }
    #[allow(dead_code)] // Hook for the Warhead, Decontamination and SCP owners.
    /// INonInteractableDoor.IgnoreLockdowns.
    pub fn ignore_lockdowns(&self) -> bool {
        matches!(
            self.kind,
            Kind::Breakable | Kind::NonInteractable | Kind::Dummy
        ) && self.cfg.inert.0 != 0
    }
    /// InteractableCollider.AllInstances entry count of this door.
    pub fn interactable_colliders(&self) -> usize {
        self.colliders.len()
    }
    pub fn damageable(&self) -> bool {
        matches!(self.kind, Kind::Breakable | Kind::Checkpoint | Kind::Dummy)
    }
    #[allow(dead_code)] // Hook for the Warhead, Decontamination and SCP owners.
    pub fn in_zone(&self, zone: u8) -> bool {
        self.zones.contains(&zone)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Door(usize),
    Airlock(usize),
    Release(usize),
}

struct Airlock {
    net: u32,
    component: usize,
    keys: [ObjectKey; 2],
    a: usize,
    b: usize,
    duration: f32,
    cooldown: f32,
    colliders: Vec<(u8, Point<f32>)>,
    disabled: bool,
    timer: f32,
    frames: u8,
    target_a: bool,
    locked: bool,
    warhead: bool,
    ready: bool,
}

struct Release {
    net: u32,
    component: usize,
    key: ObjectKey,
    door: usize,
    initial: f32,
    timer: f32,
    ready: bool,
    colliders: Vec<(u8, Point<f32>)>,
}

#[derive(Default)]
pub(crate) struct Doors {
    pub(crate) list: Sleepers<Door>,
    objects: HashMap<ObjectKey, usize>,
    views: HashMap<(u32, usize), usize>,
    targets: HashMap<u32, Target>,
    airlocks: Vec<Airlock>,
    releases: Vec<Release>,
    named: HashMap<&'static str, usize>,
    /// DoorVariant._serverDoorIdClock, static for the process lifetime.
    pub(crate) clock: u8,
    /// ServerRoles.BypassMode.
    pub(crate) bypass: HashSet<u32>,
    /// LockdownCommand._lockdownHandle: seconds left and the zone filter.
    pub(crate) lockdown: Option<(f32, u8)>,
}
impl Doors {
    pub(super) fn reset(&mut self) {
        let clock = self.clock;
        let bypass = std::mem::take(&mut self.bypass);
        *self = Self {
            clock,
            bypass,
            ..Default::default()
        };
    }
    pub fn find_view(&self, net: u32, component: usize) -> Option<usize> {
        self.views.get(&(net, component)).copied()
    }
    pub(crate) fn find_object(&self, key: &ObjectKey) -> Option<usize> {
        self.objects.get(key).copied()
    }
    /// DoorVariant.DoorName.
    pub(crate) fn name(&self, door: usize) -> Option<&'static str> {
        self.named.iter().find(|(_, &i)| i == door).map(|(name, _)| *name)
    }
    /// DoorNametagExtension.NamedDoors.
    pub fn named(&self, name: &str) -> Option<usize> {
        self.named.get(name).copied()
    }
    pub fn len(&self) -> usize {
        self.list.len()
    }
    /// DoorVariant.GetExactState.
    pub fn exact(&self, i: usize) -> f32 {
        let d = &self.list[i];
        match d.kind {
            Kind::Breakable if d.vars.extra[0] => 1.,
            Kind::Checkpoint => d.subs.iter().map(|&s| self.exact(s)).fold(0., f32::max),
            Kind::Dummy => f32::from(u8::from(d.vars.target)),
            _ => match &d.driver {
                Driver::Animator(_) => d.distance,
                Driver::Roller(roller) => roller.exact(),
                Driver::Delegated(open) => f32::from(u8::from(*open)),
            },
        }
    }
    /// DoorCrusherExtension.IsColliderEnabled.
    pub fn crushing(&self, i: usize) -> bool {
        let d = &self.list[i];
        let Some(Crusher(min, max, ..)) = d.cfg.crusher else {
            return false;
        };
        if d.vars.target || d.pried {
            return false;
        }
        let exact = self.exact(i);
        exact < max && exact > min
    }
    /// DoorVariant.IsConsideredOpen.
    pub fn considered_open(&self, i: usize) -> bool {
        let d = &self.list[i];
        match d.kind {
            Kind::Checkpoint => d.subs.iter().any(|&s| self.considered_open(s)),
            Kind::Dummy => d.vars.target,
            _ => self.exact(i) > d.cfg.open,
        }
    }
    /// DoorVariant.AnticheatPassageApproved.
    pub fn anticheat_passage(&self, i: usize) -> bool {
        let d = &self.list[i];
        match d.kind {
            Kind::Checkpoint => d.subs.iter().any(|&s| self.anticheat_passage(s)),
            Kind::Dummy => false,
            _ => self.considered_open(i) || (!d.vars.target && self.exact(i) > d.cfg.passable),
        }
    }
    /// DoorVariant.AllowInteracting. No override reads the player.
    pub fn allow_interacting(&self, i: usize) -> bool {
        let d = &self.list[i];
        let basic = d.anim_cooldown <= 0. && !d.refresh;
        match d.kind {
            Kind::Breakable => !d.vars.extra[0] && basic,
            Kind::Pryable => d.pry_cooldown <= 0. && basic,
            Kind::NonInteractable => basic,
            Kind::Checkpoint => {
                !self.is_destroyed(i)
                    && d.vars.sequence == 0
                    && d.subs.iter().all(|&s| self.allow_interacting(s))
            }
            Kind::Dummy => false,
        }
    }
    /// DoorVariant.IsMoving.
    pub fn is_moving(&self, i: usize) -> bool {
        let exact = self.exact(i);
        let target = self.list[i].vars.target;
        if exact > 0. && !target {
            return true;
        }
        exact < 1. && target
    }
    /// IDamageableDoor.IsDestroyed.
    pub fn is_destroyed(&self, i: usize) -> bool {
        let d = &self.list[i];
        match d.kind {
            Kind::Breakable => d.vars.extra[0],
            Kind::Dummy => true,
            Kind::Checkpoint => d.subs.iter().all(|&s| {
                matches!(
                    self.list[s].kind,
                    Kind::Breakable | Kind::Checkpoint | Kind::Dummy
                ) && self.is_destroyed(s)
            }),
            _ => false,
        }
    }
    /// IScp106PassableDoor.IsScp106Passable.
    pub fn scp106_passable(&self, i: usize) -> bool {
        let d = &self.list[i];
        match d.kind {
            Kind::Breakable | Kind::Pryable => {
                !(d.vars.extra[usize::from(d.kind == Kind::Breakable)] && d.vars.locks != 0)
                    || d.vars.target
            }
            Kind::NonInteractable => !d.vars.extra[0],
            _ => false,
        }
    }
    fn locks_with_subs(&self, i: usize) -> u16 {
        let d = &self.list[i];
        d.subs
            .iter()
            .fold(d.vars.locks, |acc, &s| acc | self.list[s].vars.locks)
    }
}

impl Layout {
    /// DoorRandomInitialStateExtension.Start: one Random.value per door, in
    /// instantiation order (rooms, then connectors).
    pub(super) fn roll_door_states(&mut self) {
        for spawn in &self.stream {
            for part in &spawn.template.parts {
                let Some(chance) = part.cfg.as_ref().and_then(|c| c.random) else {
                    continue;
                };
                let key = object_key(part, spawn);
                self.opened
                    .entry(key)
                    .or_insert_with(|| crate::unity_random::stream().value() < chance);
            }
        }
    }
    /// RoomIdentifier zones at RoomUtils.PositionToCoords.
    fn zone_at(&self, p: Point<f32>) -> Option<u8> {
        let coords = |v: [f32; 3]| {
            [
                (v[0] / 15.).round_ties_even() as i32,
                (v[1] / 100.).round_ties_even() as i32,
                (v[2] / 15.).round_ties_even() as i32,
            ]
        };
        let target = coords([p.x, p.y, p.z]);
        self.rooms
            .iter()
            .find(|r| coords(r.position) == target)
            .map(|r| r.zone)
    }
}

impl World {
    /// Register the door components of a freshly spawned identity.
    pub(super) fn bind_door_views(&mut self, net: u32, spawn: &Spawn) {
        let root = spawn_root(spawn);
        let bits = root_bits(&root);
        let local = |colliders: &[(u8, Vec3)]| {
            colliders
                .iter()
                .map(|&(id, p)| (id, root * Point::from(p)))
                .collect::<Vec<_>>()
        };
        for (index, part) in spawn.template.parts.iter().enumerate() {
            if let Some(cfg) = &part.cfg {
                let Some(kind) = Kind::parse(&part.kind) else {
                    continue;
                };
                let key = (part.leaves.unwrap_or(0), bits);
                let Some(view) = self.get::<DoorView>(net, index) else {
                    continue;
                };
                let initial = view.vars;
                let door = match self.doors.objects.get(&key) {
                    Some(&door) => door,
                    None => {
                        let world = root * pose(cfg.pose.0, cfg.pose.1);
                        let mut driver = Driver::new(cfg);
                        // BasicDoor.Start applies the serialized TargetState.
                        driver.set_target(initial.target);
                        let mut vars = initial;
                        if let Some(&open) = self.layout.opened.get(&key) {
                            vars.target = open;
                        }
                        self.doors.list.push(Door {
                            kind,
                            cfg,
                            key,
                            views: Vec::new(),
                            vars,
                            policy: Policy {
                                required: cfg.perms.0,
                                require_all: cfg.perms.1 != 0,
                                bypass_2176: cfg.perms.2 != 0,
                            },
                            health: cfg.health,
                            prev_state: false,
                            prev_lock: 0,
                            prev_destroyed: false,
                            existence: EXISTENCE_FRAMES,
                            trigger: None,
                            closing: false,
                            pending: false,
                            denied: 0.,
                            root,
                            driver,
                            posed: false,
                            distance: 0.,
                            anim_cooldown: 0.,
                            refresh: false,
                            applied: None,
                            pry_cooldown: 0.,
                            pried: false,
                            subs: Vec::new(),
                            parent: None,
                            remaining: 0.,
                            position: world.translation.vector.into(),
                            forward: world.rotation * Vector::z(),
                            colliders: local(&cfg.colliders),
                            zones: Vec::new(),
                            rooms: Vec::new(),
                            zone: 0,
                            locker_dirty: false,
                            colliding: None,
                            slowing: None,
                        });
                        // DoorCrusherExtension.Start destroys itself without crush_players.
                        if let Some(crusher) = cfg.crusher.filter(|_| self.auth.config.crush_players) {
                            self.hazards.triggers.add_crusher(self.doors.list.len() - 1, &root, crusher);
                        }
                        self.doors.objects.insert(key, self.doors.list.len() - 1);
                        self.doors.list.len() - 1
                    }
                };
                self.doors.list[door].views.push((net, index));
                self.doors.views.insert((net, index), door);
                let vars = self.doors.list[door].vars;
                self.edit::<DoorView>(net, index, vars.diff(&initial)).vars = vars;
                if index == 0 {
                    self.doors.targets.insert(net, Target::Door(door));
                }
            } else if let Some((a, b, duration, cooldown)) = part.airlock {
                self.doors.airlocks.push(Airlock {
                    net,
                    component: index,
                    keys: [(a, bits), (b, bits)],
                    a: usize::MAX,
                    b: usize::MAX,
                    duration,
                    cooldown,
                    colliders: local(&part.colliders),
                    disabled: false,
                    timer: 0.,
                    frames: 0,
                    target_a: false,
                    locked: false,
                    warhead: false,
                    ready: false,
                });
                if index == 0 {
                    let i = self.doors.airlocks.len() - 1;
                    self.doors.targets.insert(net, Target::Airlock(i));
                }
            } else if let Some((door, initial)) = part.release {
                self.doors.releases.push(Release {
                    net,
                    component: index,
                    key: (door, bits),
                    door: usize::MAX,
                    initial,
                    timer: initial,
                    ready: false,
                    colliders: local(&part.colliders),
                });
                if index == 0 {
                    let i = self.doors.releases.len() - 1;
                    self.doors.targets.insert(net, Target::Release(i));
                }
            }
        }
    }

    /// Resolve serialized references once every identity exists.
    pub(super) fn finish_doors(&mut self) {
        let doors = &mut self.doors;
        for i in 0..doors.list.len() {
            let (cfg, bits) = (doors.list[i].cfg, doors.list[i].key.1);
            let subs: Vec<_> = cfg
                .subs
                .iter()
                .filter_map(|&k| doors.objects.get(&(k, bits)).copied())
                .collect();
            for &s in &subs {
                doors.list[s].parent = Some(i);
            }
            doors.list[i].subs = subs;
            let position = doors.list[i].position;
            // DoorVariant.RegisterRooms probes one metre in each world direction.
            let mut zones = Vec::new();
            let mut rooms = Vec::new();
            for dir in [Vector::z(), -Vector::z(), -Vector::x(), Vector::x()] {
                if let Some(zone) = self.layout.zone_at(position + dir) {
                    zones.push(zone);
                }
                if let Some(room) = self.layout.room_at((position + dir).coords.into()) {
                    if !rooms.contains(&room) {
                        rooms.push(room);
                    }
                }
            }
            doors.list[i].zones = zones;
            doors.list[i].rooms = rooms;
            doors.list[i].zone = self.layout.zone_at(position).unwrap_or(0);
            if let Some(name) = cfg.name.as_deref() {
                doors.named.insert(name, i);
            }
        }
        for airlock in &mut doors.airlocks {
            let [a, b] = airlock.keys.map(|k| doors.objects.get(&k).copied());
            airlock.a = a.unwrap_or(usize::MAX);
            airlock.b = b.unwrap_or(usize::MAX);
        }
        doors
            .airlocks
            .retain(|a| a.a != usize::MAX && a.b != usize::MAX);
        for release in &mut doors.releases {
            release.door = doors
                .objects
                .get(&release.key)
                .copied()
                .unwrap_or(usize::MAX);
        }
        doors.releases.retain(|r| r.door != usize::MAX);
        // Indices into airlocks and releases changed after retain.
        doors.targets.retain(|_, t| matches!(t, Target::Door(_)));
        for (i, a) in doors.airlocks.iter().enumerate() {
            if a.component == 0 {
                doors.targets.insert(a.net, Target::Airlock(i));
            }
        }
        for (i, r) in doors.releases.iter().enumerate() {
            if r.component == 0 {
                doors.targets.insert(r.net, Target::Release(i));
            }
        }
    }

    fn sync_door(&mut self, i: usize, bits: u64) {
        let vars = self.doors.list[i].vars;
        for k in 0..self.doors.list[i].views.len() {
            let (net, c) = self.doors.list[i].views[k];
            self.edit::<DoorView>(net, c, bits).vars = vars;
        }
    }
    /// DoorVariant.NetworkTargetState.
    pub(crate) fn door_set_target(&mut self, i: usize, open: bool) {
        if self.doors.list[i].vars.target != open {
            self.doors.list[i].vars.target = open;
            self.sync_door(i, 1);
        }
    }
    /// DoorVariant.NetworkActiveLocks.
    fn door_set_locks(&mut self, i: usize, locks: u16) {
        if self.doors.list[i].vars.locks != locks {
            self.doors.list[i].vars.locks = locks;
            self.sync_door(i, 2);
        }
    }
    fn door_set_extra(&mut self, i: usize, slot: usize, value: bool) {
        if self.doors.list[i].vars.extra[slot] != value {
            self.doors.list[i].vars.extra[slot] = value;
            self.sync_door(i, 8 << slot);
        }
    }
    /// IScp106PassableDoor.IsScp106Passable setter.
    pub(crate) fn door_set_scp106_passable(&mut self, i: usize, passable: bool) {
        match self.doors.list[i].kind {
            Kind::Breakable => self.door_set_extra(i, 1, !passable),
            Kind::Pryable | Kind::NonInteractable => self.door_set_extra(i, 0, !passable),
            _ => {}
        }
    }
    /// CheckpointDoor.CurSequence setter.
    fn door_set_sequence(&mut self, i: usize, sequence: u8) {
        if self.doors.list[i].vars.sequence != sequence {
            self.doors.list[i].vars.sequence = sequence;
            self.sync_door(i, 8);
            // OnSequenceChanged only plays the warning sound locally.
        }
    }

    /// DoorVariant.ServerChangeLock.
    pub(crate) fn door_change_lock(&mut self, i: usize, reason: u16, state: bool) {
        let old = self.doors.list[i].vars.locks;
        let new = if state { old | reason } else { old & !reason };
        if old != new {
            if state {
                if old == 0 {
                    self.door_action(i, DoorAction::Locked, None);
                }
            } else if old != 0 {
                self.door_action(i, DoorAction::Unlocked, None);
            }
        }
        self.door_set_locks(i, new);
    }

    /// LockdownCommand: AdminCommand locks of every door, or of a zone.
    pub(crate) fn lock_zone(&mut self, zone: u8, state: bool) {
        for i in 0..self.doors.len() {
            if zone == 0 || self.doors.list[i].in_zone(zone) {
                self.door_change_lock(i, lock::ADMIN_COMMAND, state);
            }
        }
    }

    /// DoorVariant.DoorsByRoom.
    pub(crate) fn doors_in_room(&self, room: usize) -> Vec<usize> {
        (0..self.doors.list.len())
            .filter(|&i| self.doors.list[i].rooms.contains(&room))
            .collect()
    }
    pub(crate) fn door_position(&self, i: usize) -> [f32; 3] {
        self.doors.list[i].position.into()
    }
    /// DoorPermissionsPolicy.Bypass2176.
    pub(crate) fn door_bypass_2176(&self, i: usize) -> bool {
        self.doors.list[i].policy.bypass_2176
    }
    /// The damageable InteractableCollider.Target doors of a
    /// Physics.OverlapSphere.
    pub(crate) fn doors_in_sphere(&self, center: [f32; 3], radius: f32) -> Vec<usize> {
        use super::geometry::INTERACTABLE;
        let ball = rapier3d::parry::shape::Ball::new(radius);
        let at = Pose::translation(center[0], center[1], center[2]);
        let mut hit = Vec::new();
        for (net, component) in self.layout.scene.doors_touching(&at, &ball, INTERACTABLE) {
            if let Some(i) = self.interactable_target(net, component) {
                if self.doors.list[i].damageable() && !hit.contains(&i) {
                    hit.push(i);
                }
            }
        }
        hit
    }
    /// InteractableCollider.Target: a checkpoint owns the colliders of its sub doors.
    fn interactable_target(&self, net: u32, component: usize) -> Option<usize> {
        let i = self.doors.find_view(net, component)?;
        Some(self.doors.list[i].parent.unwrap_or(i))
    }
    /// The KeycardButton.Target door of a collider a card flew into. Buttons
    /// outside the door's own colliders are found by their verification point.
    pub(crate) fn card_button_door(&self, collider: rapier3d::prelude::ColliderHandle) -> Option<usize> {
        let reader = self.layout.scene.flagged(collider, super::geometry::CARD_BUTTON);
        reader.then(|| self.button_door(collider)).flatten()
    }
    /// The BasicDoorButton.Target door of a collider on the layer of buttons.
    pub(crate) fn button_door(&self, collider: rapier3d::prelude::ColliderHandle) -> Option<usize> {
        use rapier3d::parry::bounding_volume::BoundingVolume;
        let scene = &self.layout.scene;
        self.door_of(collider).or_else(|| {
            let bounds = scene.colliders[collider].compute_aabb().loosened(0.05);
            let owns = |d: &Door| d.colliders.iter().any(|(_, p)| bounds.contains_local_point(p));
            let i = self.doors.list.iter().position(owns)?;
            Some(self.doors.list[i].parent.unwrap_or(i))
        })
    }
    /// The InteractableCollider.Target door of a raycast hit.
    pub(crate) fn door_of(&self, collider: rapier3d::prelude::ColliderHandle) -> Option<usize> {
        let interactable = self.layout.scene.flagged(collider, super::geometry::INTERACTABLE);
        interactable.then(|| self.door_with(collider)).flatten()
    }
    /// The door a collider is part of.
    pub(crate) fn door_with(&self, collider: rapier3d::prelude::ColliderHandle) -> Option<usize> {
        let (net, component) = self.layout.scene.door_view(collider)?;
        self.interactable_target(net, component)
    }

    /// A closed breakable door with a clear meter on both sides: its index, a
    /// point one meter in front at chest height and the direction through it.
    #[cfg(test)]
    pub(crate) fn breakable_door(&self) -> (usize, Vector<f32>, Vector<f32>) {
        use crate::layout::geometry::HITREG;
        let scene = &self.layout.scene;
        let mut doors = self.doors.list.iter().enumerate().filter_map(|(i, d)| {
            let middle = d.position.coords + Vector::y() * 1.3;
            let clear = |side: f32| {
                let (a, b) = (middle + d.forward * side, middle + d.forward * side * 2.);
                !scene.obstructed(a.into(), b.into(), HITREG)
            };
            let from = middle - d.forward;
            let hits = scene.sphere_cast_all(from.into(), 0.3, d.forward * 2., HITREG as u32);
            let only = !hits.is_empty() && hits.iter().all(|t| self.hit_door(t) == Some(i));
            (d.kind == Kind::Breakable && !d.vars.target && d.cfg.breakable && clear(1.) && clear(-1.) && only)
                .then_some((i, from, d.forward))
        });
        doors.next().unwrap()
    }
    #[cfg(test)]
    pub(crate) fn door_health(&mut self, door: usize) -> &mut f32 {
        &mut self.doors.list[door].health
    }

    /// DisruptorHitregModule.TryGetDoor: the intact IDamageableDoor that owns a
    /// struck collider.
    pub(crate) fn hit_door(&self, touch: &sl_physics::Touch) -> Option<usize> {
        let scene = &self.layout.scene;
        let (net, component) = scene.door_view(touch.collider)?;
        let door = self.doors.find_view(net, component)?;
        let destroyed = |i: usize| self.doors.list[i].vars.extra[0];
        let d = &self.doors.list[door];
        let intact = match d.kind {
            Kind::Breakable => !destroyed(door),
            Kind::Checkpoint => d.subs.iter().any(|&s| !destroyed(s)),
            _ => false,
        };
        intact.then_some(door)
    }

    /// GetComponentInParent<IDamageableDoor> of the Door layer colliders in a
    /// sphere, one door per NetworkIdentity.
    pub(crate) fn leaves_in_sphere(&self, center: [f32; 3], radius: f32) -> Vec<usize> {
        let at = Pose::translation(center[0], center[1], center[2]);
        self.leaves_touching(&at, &rapier3d::parry::shape::Ball::new(radius))
    }
    /// The same for an oriented box.
    pub(crate) fn leaves_in_box(
        &self,
        center: [f32; 3],
        half: [f32; 3],
        rotation: rapier3d::na::UnitQuaternion<f32>,
    ) -> Vec<usize> {
        let at = Pose::from_parts(center.into(), rotation);
        self.leaves_touching(&at, &rapier3d::parry::shape::Cuboid::new(Vector::from(half)))
    }
    fn leaves_touching(&self, at: &Pose, shape: &dyn rapier3d::parry::shape::Shape) -> Vec<usize> {
        let mut nets = Vec::new();
        let mut hit = Vec::new();
        for (net, component) in self.layout.scene.doors_touching(at, shape, super::geometry::DOOR) {
            let door = self.doors.find_view(net, component).filter(|&i| self.doors.list[i].damageable());
            if let Some(i) = door.filter(|_| !nets.contains(&net)) {
                nets.push(net);
                hit.push(i);
            }
        }
        hit
    }

    /// BreakableDoor.ServerDamage and CheckpointDoor.ServerDamage.
    pub(crate) fn damage_door(
        &mut self,
        srv: &mut Server,
        i: usize,
        hp: f32,
        kind: u8,
        attacker: Option<u32>,
    ) -> bool {
        match self.doors.list[i].kind {
            Kind::Checkpoint => {
                let subs = self.doors.list[i].subs.clone();
                subs.into_iter().fold(false, |hit, s| {
                    self.damage_door(srv, s, hp, kind, attacker) | hit
                })
            }
            Kind::Breakable => {
                let d = &self.doors.list[i];
                if d.vars.extra[0] || d.cfg.ignored & kind == kind || !d.cfg.breakable {
                    return false;
                }
                let door = api::Door(i as u32);
                let Some(asked) = ask!(self, srv, DoorDamaging { door, amount: hp }) else { return false };
                let d = &mut self.doors.list[i];
                d.health -= asked.amount;
                if d.health <= 0. {
                    self.door_set_extra(i, 0, true);
                    self.door_action(i, DoorAction::Destroyed, None);
                    let kind = match kind {
                        damage::SERVER_COMMAND => "ServerCommand",
                        damage::GRENADE => "Grenade",
                        damage::WEAPON => "Weapon",
                        damage::SCP_096 => "Scp096",
                        damage::PARTICLE_DISRUPTOR => "ParticleDisruptor",
                        _ => "None",
                    };
                    let attacker = attacker.map_or(" ()".into(), |id| self.logged_name(id));
                    let name = self.doors.name(i).unwrap_or("unnamed");
                    let text = format!("{attacker} destroyed {name} door using {kind}.");
                    self.log(crate::server_logs::Module::Door, crate::server_logs::Type::GameEvent, &text);
                }
                tell!(self, srv, DoorDamaged { door, amount: asked.amount });
                true
            }
            _ => false,
        }
    }
    /// BreakableDoor.ServerRepair and CheckpointDoor.ServerRepair.
    pub(crate) fn repair_door(&mut self, srv: &mut Server, i: usize) -> bool {
        match self.doors.list[i].kind {
            Kind::Checkpoint => {
                let subs = self.doors.list[i].subs.clone();
                subs.into_iter()
                    .fold(false, |hit, s| self.repair_door(srv, s) | hit)
            }
            Kind::Breakable if self.doors.list[i].vars.extra[0] => {
                let door = api::Door(i as u32);
                if !allowed!(self, srv, DoorRepairing { door }) {
                    return false;
                }
                self.door_set_extra(i, 0, false);
                self.doors.list[i].health = self.doors.list[i].cfg.health;
                tell!(self, srv, DoorRepaired { door });
                true
            }
            _ => false,
        }
    }

    /// PryableDoor.TryPryGate, called by SCP-096.
    pub(crate) fn try_pry_gate(&mut self, srv: &mut Server, i: usize, player: u32) -> bool {
        let d = &self.doors.list[i];
        let Some((duration, open, block, prevented)) = d.cfg.pry.as_ref() else {
            return false;
        };
        let role = self.current_role(player).map(|r| r.role as i8);
        if role.is_some_and(|r| prevented.contains(&r)) {
            return false;
        }
        if *block != 0 && d.vars.locks & block == *block {
            return false;
        }
        if !self.doors.allow_interacting(i) {
            return false;
        }
        let (duration, open) = (*duration, *open != 0);
        let text = format!("{} pried {}.", self.logged_name(player), self.doors.name(i).unwrap_or_default());
        self.log(crate::server_logs::Module::Door, crate::server_logs::Type::GameEvent, &text);
        self.door_rpc(srv, i, PRY, &[]);
        let d = &mut self.doors.list[i];
        d.pry_cooldown = duration;
        d.pried = true;
        d.driver.pry(true);
        if open {
            self.door_set_target(i, true);
        }
        true
    }

    fn door_rpc(&self, srv: &mut Server, i: usize, name: &str, payload: &[u8]) {
        let (net, c) = self.doors.list[i].primary();
        srv.send_rpc(net, c as u8, function_hash(name), payload, RELIABLE, true);
    }

    /// DoorEvents.TriggerAction: PermanentDoorLocker and AirlockController listen.
    fn door_action(&mut self, i: usize, action: DoorAction, player: Option<u32>) {
        if matches!(action, DoorAction::Opened | DoorAction::Destroyed) {
            // SpawnablesDistributorBase.OnDoorAction.
            self.inventory.distributor.opened.push(i);
        }
        if matches!(action, DoorAction::Opened | DoorAction::Closed) {
            if let Some(player) = player.filter(|_| self.doors.list[i].cfg.audio > 0.) {
                let d = &self.doors.list[i];
                let (position, range) = (d.position.coords.into(), d.cfg.audio);
                self.queue_door_ripple(position, range, player);
            }
            if let Some((_, _, reason)) = self.doors.list[i].cfg.locker {
                let locks = self.doors.list[i].vars.locks & !reason;
                self.door_set_locks(i, locks);
                if player.is_some() {
                    self.doors.list[i].locker_dirty = true;
                }
            }
        }
        for a in 0..self.doors.airlocks.len() {
            let airlock = &self.doors.airlocks[a];
            if self.doors.list[i].vars.locks != 0
                || (airlock.a != i && airlock.b != i)
                || airlock.disabled
                || airlock.warhead
                || !airlock.ready
            {
                continue;
            }
            if action == DoorAction::Destroyed {
                self.doors.airlocks[a].disabled = true;
            } else if (self.doors.allow_interacting(airlock.a)
                || self.doors.allow_interacting(airlock.b))
                && airlock.frames == 0
                && matches!(action, DoorAction::Opened | DoorAction::Closed)
            {
                self.toggle_airlock(a);
            }
        }
    }
    fn toggle_airlock(&mut self, a: usize) {
        let airlock = &mut self.doors.airlocks[a];
        airlock.target_a = !airlock.target_a;
        airlock.frames = 5;
        let (da, db, t) = (airlock.a, airlock.b, airlock.target_a);
        self.door_set_target(db, t);
        self.door_set_target(da, !t);
    }

    #[allow(dead_code)] // Hook for the Warhead, Decontamination and SCP owners.
    /// DoorEventOpenerExtension.OnDoorsTriggerred, raised by the warhead and
    /// LCZ decontamination. AirlockController subscribes as well.
    pub(crate) fn trigger_door_event(&mut self, event: OpenerEvent) {
        let isolate = self.auth.config.isolate_zones_on_countdown;
        let lock_gates = self.auth.config.lock_gates_on_countdown;
        for i in 0..self.doors.len() {
            let d = &self.doors.list[i];
            if !d.cfg.opener || d.vars.locks & lock::SPECIAL_DOOR_FEATURE != 0 {
                continue;
            }
            let (kind, lcz, surface) = (d.kind, d.zone == 1, d.in_zone(4));
            let gate = d.name().is_some_and(|n| n.contains("GATE"));
            match event {
                OpenerEvent::WarheadStart => {
                    if surface {
                        continue;
                    }
                    if isolate && kind == Kind::Checkpoint {
                        self.door_change_lock(i, lock::ISOLATION, true);
                    } else if lock_gates || kind != Kind::Pryable || !gate {
                        self.door_set_target(i, true);
                        self.door_change_lock(i, lock::WARHEAD, true);
                    }
                }
                OpenerEvent::WarheadCancel => {
                    self.door_change_lock(i, lock::WARHEAD, false);
                    self.door_change_lock(i, lock::ISOLATION, false);
                }
                OpenerEvent::DeconEvac if lcz => {
                    self.door_set_target(i, true);
                    if kind == Kind::Checkpoint {
                        self.door_change_lock(i, lock::DECONT_EVACUATE, true);
                    }
                }
                OpenerEvent::DeconFinish if lcz => {
                    self.door_set_target(i, false);
                    self.door_change_lock(i, lock::DECONT_EVACUATE, false);
                    self.door_change_lock(i, lock::DECONT_LOCKDOWN, true);
                }
                OpenerEvent::DeconReset if lcz => {
                    self.door_change_lock(i, lock::DECONT_EVACUATE, false);
                    self.door_change_lock(i, lock::DECONT_LOCKDOWN, false);
                }
                _ => {}
            }
        }
        for a in 0..self.doors.airlocks.len() {
            let (da, db) = (self.doors.airlocks[a].a, self.doors.airlocks[a].b);
            match event {
                OpenerEvent::WarheadStart | OpenerEvent::WarheadCancel => {
                    let warhead = event == OpenerEvent::WarheadStart;
                    self.doors.airlocks[a].warhead = warhead;
                    self.door_change_lock(da, lock::WARHEAD, warhead);
                    self.door_change_lock(db, lock::WARHEAD, warhead);
                    if warhead {
                        self.door_set_target(db, true);
                        self.door_set_target(da, true);
                        self.doors.airlocks[a].frames = 5;
                    } else {
                        self.toggle_airlock(a);
                    }
                }
                OpenerEvent::DeconFinish => {
                    self.doors.airlocks[a].locked = true;
                    self.door_change_lock(da, lock::DECONT_LOCKDOWN, true);
                    self.door_change_lock(db, lock::DECONT_LOCKDOWN, true);
                    self.door_set_target(db, false);
                    self.door_set_target(da, false);
                    self.doors.airlocks[a].timer = 65535.;
                }
                _ => {}
            }
        }
    }

    /// InteractionCoordinator.UserCode_CmdServerInteract.
    pub(crate) fn interact(&mut self, srv: &mut Server, player: u32, target: u32, collider: u8) {
        let Some(&found) = self.doors.targets.get(&target) else {
            if self.inventory.lockers.contains(target) {
                if self.current_role(player).is_some_and(|r| r.role.is_alive()) {
                    self.interact_locker(srv, player, target, collider);
                }
                return;
            }
            self.interact_elevator(srv, player, target, collider);
            return;
        };
        if !self.current_role(player).is_some_and(|r| r.role.is_alive()) {
            return;
        }
        let colliders = match found {
            Target::Door(i) => &self.doors.list[i].colliders,
            Target::Airlock(i) => &self.doors.airlocks[i].colliders,
            Target::Release(i) => &self.doors.releases[i].colliders,
        };
        // InteractableCollider.AllInstances keeps the last collider per id.
        let Some(&(_, point)) = colliders.iter().rev().find(|c| c.0 == collider) else {
            return;
        };
        if !self.can_interact(srv, player, point) {
            return;
        }
        // EmergencyDoorRelease uses RaycastDistanceVerification.
        if let Target::Release(i) = found {
            let points = &self.doors.releases[i].colliders;
            let own = |_, bounds: &rapier3d::prelude::Aabb| {
                let bounds = rapier3d::parry::bounding_volume::BoundingVolume::loosened(bounds, 0.05);
                points.iter().any(|(_, p)| bounds.contains_local_point(p))
            };
            let camera = self.camera_pose(srv, player);
            if !camera.is_some_and(|(c, _)| self.layout.scene.interactable_visible(c.into(), point.into(), own)) {
                return;
            }
        }
        // ServerCanInteract also disables Invisible.
        self.set_movement_effect(player, crate::MovementEffect::Invisible, 0);
        match found {
            Target::Door(i) => self.server_interact_door(srv, i, player, collider),
            Target::Airlock(i) => self.interact_airlock(srv, i),
            Target::Release(i) => self.interact_release(srv, i, player),
        }
    }

    /// StandardDistanceVerification for interactables outside the door module.
    pub(crate) fn can_interact_at(&self, srv: &Server, player: u32, point: [f32; 3]) -> bool {
        self.can_interact(srv, player, Point::from(point))
    }
    /// StandardDistanceVerification.ServerCanInteract.
    fn can_interact(&self, srv: &Server, player: u32, point: Point<f32>) -> bool {
        if self.cuffs_block_interaction(player) || !self.movement.active(player) || self.has_block(player, crate::blockers::blocked::GENERAL) {
            return false;
        }
        let Some(id) = srv.identity(player) else {
            return false;
        };
        (Point::from(id.position) - point).norm() <= MAX_DISTANCE
    }

    /// DoorVariant.ServerInteract.
    pub(crate) fn server_interact_door(
        &mut self,
        srv: &mut Server,
        i: usize,
        player: u32,
        collider: u8,
    ) {
        let (permitted, callback) = self.door_permissions(player, i);
        let _ = collider;
        let locked = self.doors.list[i].vars.locks > 0 && !self.try_resolve_lock(player, i);
        if !locked && !self.doors.allow_interacting(i) {
            return;
        }
        let (by, door) = (Player(player), api::Door(i as u32));
        let asked = ask!(self, srv, PlayerInteractingDoor { player: by, door, can_open: permitted && !locked });
        // A door that is locked says so, even if a plugin refused.
        let refused = asked.is_none();
        let Some(can_open) = asked.map(|e| e.can_open).or(locked.then_some(false)) else { return };
        if locked && !can_open {
            if self.doors.list[i].denied <= 0. {
                self.doors.list[i].denied = DENIED_COOLDOWN;
                self.lock_bypass_denied(srv, i);
                self.permission_used(srv, callback, false, &self.door_requester(i));
            }
            if !refused {
                tell!(self, srv, PlayerInteractedDoor { player: by, door, can_open });
            }
            return;
        }
        if !self.doors.allow_interacting(i) {
            return;
        }
        if can_open {
            let target = !self.doors.list[i].vars.target;
            self.door_set_target(i, target);
            self.doors.list[i].trigger = Some(player);
            let name = self.doors.name(i).unwrap_or_default();
            let text = format!("{} {} {name}.", self.logged_name(player), if target { "opened" } else { "closed" });
            self.log(crate::server_logs::Module::Door, crate::server_logs::Type::GameEvent, &text);
            self.permission_used(srv, callback, true, &self.door_requester(i));
        } else if self.doors.list[i].denied <= 0. {
            self.doors.list[i].denied = DENIED_COOLDOWN;
            self.permissions_denied(srv, i, player);
            self.door_action(i, DoorAction::AccessDenied, Some(player));
            self.permission_used(srv, callback, false, &self.door_requester(i));
        }
        tell!(self, srv, PlayerInteractedDoor { player: by, door, can_open });
    }

    /// DoorVariant.PermissionsPolicy and RequesterLogSignature.
    fn door_requester(&self, i: usize) -> Requester {
        let door = &self.doors.list[i];
        let name = self.doors.name(i).or_else(|| Some(super::rooms::ROOMS[self.layout.room_name(*door.rooms.first()?) as usize]));
        Requester { required: door.policy.required, signature: format!("Door_{}", name.unwrap_or("UNKNOWN")) }
    }

    /// DoorVariant.TryResolveLock. Without plugins the request is refused.
    fn try_resolve_lock(&self, player: u32, i: usize) -> bool {
        if self.doors.bypass.contains(&player) {
            return true;
        }
        let d = &self.doors.list[i];
        let mode = lock_mode(d.vars.locks);
        (has(mode, mode::CAN_CLOSE) && d.vars.target)
            || (has(mode, mode::CAN_OPEN) && !d.vars.target)
            || (has(mode, mode::SCP_OVERRIDE) && self.is_scp(player))
    }
    fn is_scp(&self, player: u32) -> bool {
        self.current_role(player)
            .is_some_and(|r| r.role.team() == Team::Scps)
    }

    /// LockBypassDenied.
    fn lock_bypass_denied(&self, srv: &mut Server, i: usize) {
        match self.doors.list[i].kind {
            Kind::Checkpoint => self.door_rpc(srv, i, CHECKPOINT_BEEP, &[]),
            Kind::Dummy => {}
            _ => self.door_rpc(srv, i, BEEP, &[]),
        }
    }
    /// PermissionsDenied: the beep, then PlayDeniedButtonAnims(GetCombinedPermissions).
    pub(crate) fn permissions_denied(&self, srv: &mut Server, i: usize, player: u32) {
        let perms = self.combined_permissions(player, i).to_le_bytes();
        match self.doors.list[i].kind {
            Kind::Checkpoint => {
                self.door_rpc(srv, i, CHECKPOINT_BEEP, &[]);
                self.door_rpc(srv, i, CHECKPOINT_ANIMS, &perms);
            }
            Kind::Dummy => {}
            _ => {
                self.door_rpc(srv, i, BEEP, &[]);
                self.door_rpc(srv, i, DENIED_ANIMS, &perms);
            }
        }
    }

    /// AirlockController.ServerInteract.
    fn interact_airlock(&mut self, srv: &mut Server, a: usize) {
        let airlock = &self.doors.airlocks[a];
        if airlock.disabled || airlock.timer > -airlock.cooldown.abs() {
            return;
        }
        let (da, db, net, c) = (airlock.a, airlock.b, airlock.net, airlock.component);
        let airlock = &mut self.doors.airlocks[a];
        airlock.timer = airlock.duration.abs();
        airlock.locked = true;
        self.door_change_lock(da, lock::SPECIAL_DOOR_FEATURE, true);
        self.door_change_lock(db, lock::SPECIAL_DOOR_FEATURE, true);
        self.door_set_target(db, false);
        self.door_set_target(da, false);
        srv.send_rpc(net, c as u8, function_hash(ALARM), &[], RELIABLE, true);
    }

    /// Scp106MovementModule.GetSlowdownFromCollider: whoever walks into a shut
    /// passable door has its items and structures spawned.
    pub(crate) fn spawn_behind_phased_doors(&mut self, ids: &[u32]) {
        for &id in ids {
            let Some(leaf) = self.motor_shut_leaf(id) else {
                continue;
            };
            let view = self.layout.scene.leaf_view(leaf);
            if let Some(&door) = view.and_then(|v| self.doors.views.get(&v)) {
                self.inventory.distributor.opened.push(door);
            }
        }
    }

    /// EmergencyDoorRelease.ServerInteract.
    fn interact_release(&mut self, srv: &mut Server, r: usize, player: u32) {
        let release = &self.doors.releases[r];
        let door = release.door;
        if !release.ready || self.doors.list[door].vars.target {
            return;
        }
        let locks = if self.doors.bypass.contains(&player) {
            0
        } else {
            self.doors.list[door].vars.locks
        };
        let mode = lock_mode(locks);
        if (has(mode, mode::CAN_OPEN) || (self.is_scp(player) && has(mode, mode::SCP_OVERRIDE)))
            && self.doors.allow_interacting(door)
        {
            let (net, c) = (release.net, release.component);
            srv.send_rpc(net, c as u8, function_hash(CLICK), &[], RELIABLE, true);
            self.door_set_target(door, true);
        }
    }

    /// Unity Update for every door, then the airlocks, releases and lockers.
    pub(crate) fn update_doors(&mut self, dt: f32) {
        if let Some((left, zone)) = &mut self.doors.lockdown {
            *left -= dt;
            if *left <= 0. {
                let zone = *zone;
                self.doors.lockdown = None;
                if !self.round.summary.as_ref().is_some_and(|s| s.is_round_ended) {
                    self.lock_zone(zone, false);
                }
            }
        }
        // Who was at rest may be woken by another door along the way.
        for i in 0..self.doors.len() {
            if self.doors.list.awake(i) {
                self.update_door(i, dt);
            }
        }
        for i in 0..self.doors.len() {
            if self.doors.list.awake(i) {
                self.update_locker(i);
            }
        }
        for a in 0..self.doors.airlocks.len() {
            self.update_airlock(a, dt);
        }
        for r in 0..self.doors.releases.len() {
            let door = self.doors.releases[r].door;
            let open = self.doors.list[door].vars.target;
            let release = &mut self.doors.releases[r];
            // EmergencyDoorRelease.ButtonIdle.
            if open {
                release.ready = false;
                release.timer = release.initial;
            } else if !release.ready {
                release.timer -= dt;
                if release.timer <= 0. {
                    release.ready = true;
                }
            }
        }
        for i in 0..self.doors.len() {
            if self.doors.list.awake(i) {
                self.animate_door(i, dt);
            }
        }
        self.layout.scene.settle();
        for i in 0..self.doors.len() {
            if self.doors.list.awake(i) {
                self.refresh_door_collision(i);
            }
        }
        self.doors.list.sleep();
    }

    fn update_door(&mut self, i: usize, dt: f32) {
        // DoorVariant.Update
        let d = self.doors.list.quiet(i);
        if d.existence == 0 {
            if d.prev_lock != d.vars.locks {
                // LockChanged and OnLockChanged have no server listeners.
                d.prev_lock = d.vars.locks;
            }
            if d.prev_state != d.vars.target {
                // TargetStateChanged
                match d.kind {
                    Kind::Breakable if d.vars.extra[0] => {}
                    Kind::Breakable | Kind::Pryable | Kind::NonInteractable => d.refresh = true,
                    Kind::Checkpoint | Kind::Dummy => {}
                }
                let action = if d.vars.target {
                    DoorAction::Opened
                } else {
                    DoorAction::Closed
                };
                let trigger = d.trigger.take();
                self.door_action(i, action, trigger);
                // A listener may already have changed TargetState.
                let d = self.doors.list.quiet(i);
                if d.vars.target {
                    d.closing = false;
                } else {
                    d.closing = true;
                    d.pending = true;
                }
                d.prev_state = d.vars.target;
            }
        } else {
            d.existence -= 1;
        }
        let d = self.doors.list.quiet(i);
        if d.denied > 0. {
            d.denied -= dt;
        }
        if d.pending && !self.doors.anticheat_passage(i) {
            let d = self.doors.list.quiet(i);
            d.pending = false;
            d.closing = false;
        }
        let kind = self.doors.list[i].kind;
        if kind.basic() {
            // BasicDoor.Update
            if self.doors.list[i].refresh {
                let applied = self.try_apply_animation(i);
                self.doors.list.quiet(i).refresh = !applied;
            }
            let d = self.doors.list.quiet(i);
            if d.anim_cooldown > 0. {
                d.anim_cooldown -= dt;
            }
        }
        let d = self.doors.list.quiet(i);
        match kind {
            Kind::Breakable => {
                // ClientDestroyEffects also run on the server: the leaves deactivate.
                d.prev_destroyed = d.vars.extra[0];
            }
            Kind::Pryable if d.pry_cooldown > 0. => {
                d.pry_cooldown -= dt;
                if d.pry_cooldown <= 0. {
                    d.driver.pry(false);
                    d.pried = false;
                }
            }
            Kind::Checkpoint => {
                let sequence = self.update_sequence(i, dt);
                self.door_set_sequence(i, sequence);
            }
            _ => {}
        }
    }

    /// BasicDoor.TryApplyNewStateAnimation.
    fn try_apply_animation(&mut self, i: usize) -> bool {
        let interrupt = if self.doors.list[i].kind == Kind::Pryable {
            0.98
        } else {
            0.85
        };
        let exact = self.doors.exact(i);
        let d = self.doors.list.quiet(i);
        let target = d.vars.target;
        if let Some(last) = d.applied {
            if last == target {
                return true;
            }
            if target {
                if exact > 1. - interrupt {
                    return false;
                }
            } else if exact < interrupt {
                return false;
            }
        }
        d.driver.set_target(target);
        d.applied = Some(target);
        d.anim_cooldown = d.cfg.cooldown;
        true
    }

    /// CheckpointSequenceController.UpdateSequence.
    fn update_sequence(&mut self, i: usize, dt: f32) -> u8 {
        const IDLE: u8 = 0;
        const GRANTED: u8 = 1;
        const OPEN_LOOP: u8 = 2;
        const WARNING: u8 = 3;
        let d = &self.doors.list[i];
        let subs = d.subs.clone();
        let (loop_time, warning) = d.cfg.sequence;
        let any_open = subs.iter().any(|&s| self.doors.list[s].vars.target) || d.vars.target;
        let any_closed = subs.iter().any(|&s| !self.doors.list[s].vars.target) || !d.vars.target;
        let can_close = has(lock_mode(self.doors.locks_with_subs(i)), mode::CAN_CLOSE);
        let set_all = |world: &mut World, open: bool| {
            for &s in &subs {
                world.door_set_target(s, open);
            }
            world.door_set_target(i, open);
        };
        let current = d.vars.sequence;
        if current == IDLE {
            if !any_open {
                return IDLE;
            }
            set_all(self, true);
            return GRANTED;
        }
        if any_closed {
            set_all(self, false);
            return IDLE;
        }
        match current {
            GRANTED => {
                if subs.iter().all(|&s| self.doors.considered_open(s)) {
                    self.doors.list.quiet(i).remaining = loop_time;
                    OPEN_LOOP
                } else {
                    GRANTED
                }
            }
            OPEN_LOOP => {
                let d = self.doors.list.quiet(i);
                d.remaining -= dt;
                if d.remaining > 0. || !can_close {
                    return OPEN_LOOP;
                }
                d.remaining = warning;
                WARNING
            }
            WARNING => {
                if !can_close {
                    return OPEN_LOOP;
                }
                let d = self.doors.list.quiet(i);
                d.remaining -= dt;
                if d.remaining > 0. {
                    return WARNING;
                }
                set_all(self, false);
                IDLE
            }
            // C# throws on an invalid sequence; keep it.
            other => other,
        }
    }

    /// PermanentDoorLocker.Update.
    fn update_locker(&mut self, i: usize) {
        let Some((on_open, on_close, reason)) = self.doors.list[i].cfg.locker else {
            return;
        };
        if !self.doors.list[i].locker_dirty || self.doors.is_moving(i) {
            return;
        }
        let d = &self.doors.list[i];
        if (d.vars.target && on_open != 0) || (!d.vars.target && on_close != 0) {
            let locks = d.vars.locks | reason;
            self.door_set_locks(i, locks);
        }
        self.doors.list.quiet(i).locker_dirty = false;
    }

    /// AirlockController.Update.
    fn update_airlock(&mut self, a: usize, dt: f32) {
        let airlock = &mut self.doors.airlocks[a];
        if airlock.frames > 0 {
            airlock.frames -= 1;
        }
        let (da, db) = (airlock.a, airlock.b);
        if airlock.ready {
            if airlock.timer > -airlock.cooldown.abs() {
                airlock.timer -= dt;
                if airlock.locked && airlock.timer <= 0. {
                    airlock.locked = false;
                    let t = airlock.target_a;
                    self.door_change_lock(da, lock::SPECIAL_DOOR_FEATURE, false);
                    self.door_change_lock(db, lock::SPECIAL_DOOR_FEATURE, false);
                    self.door_set_target(da, t);
                    self.door_set_target(db, !t);
                }
            }
        } else if airlock.frames == 0 {
            let round = |v: f32| v.round_ties_even() as i32;
            if round(self.doors.exact(da)) == round(self.doors.exact(db)) {
                let t = self.doors.airlocks[a].target_a;
                self.door_set_target(db, t);
                self.door_set_target(da, !t);
                self.doors.airlocks[a].frames = 200;
            } else {
                self.doors.airlocks[a].ready = true;
                self.doors.airlocks[a].frames = 10;
            }
        }
    }

    /// The Animator or RollerDoorDriver update of the leaves.
    fn animate_door(&mut self, i: usize, dt: f32) {
        let d = self.doors.list.quiet(i);
        if !d.driver.tick(dt) && d.posed {
            return;
        }
        d.posed = true;
        if let Some((instance, posed)) = d.driver.posed() {
            self.layout.scene.animate(&slot(instance, &d.root), &d.root, &posed);
        }
        if let Driver::Animator(animator) = &d.driver {
            d.distance = animator.exact(&d.root);
        }
    }

    /// DoorVariant.SetColliders: the solid leaves move with the animation, but
    /// closing doors are triggers until AnticheatPassageApproved clears. A
    /// checkpoint also toggles its sub-door boxes, and destroyed doors
    /// deactivate their leaves.
    fn refresh_door_collision(&mut self, i: usize) {
        let d = &self.doors.list[i];
        let parent = d.parent.is_some_and(|p| self.doors.list[p].closing);
        let destroyed = d.kind == Kind::Breakable && d.vars.extra[0];
        let state = (d.closing || parent, destroyed);
        if d.colliding != Some(state) {
            for &(net, c) in &self.doors.list[i].views {
                self.layout.scene.set_leaves(net, c, state.0, state.1);
            }
            self.doors.list.quiet(i).colliding = Some(state);
        }
        // Scp106MovementModule.GetSlowdownFromCollider.
        let passable = self.doors.scp106_passable(i);
        let slowing = (if passable { 1. - self.doors.exact(i) } else { 0. }, passable);
        if self.doors.list[i].slowing != Some(slowing) {
            for &(net, c) in &self.doors.list[i].views {
                self.layout.scene.set_slowdown(net, c, slowing);
            }
            self.doors.list.quiet(i).slowing = Some(slowing);
        }
    }
}
