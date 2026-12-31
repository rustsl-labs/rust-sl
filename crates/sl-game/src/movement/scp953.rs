//! SCP-953: disguises, essence, the fox hunt, the slash, bewitch, the pounce
//! and the grapple with its simulators.
use super::{Motor, World};
use crate::{
    damage::{translations, DamageHandler, Footprint, Kind, KILL},
    inventory::effects::index::{CONCUSSED, FLASHED, HEXED},
    layout::geometry::{self, ATTACK, VISION},
    roles::{is_enemy, PlayerRoleManager, RoleTypeId as Role, Team, MANAGER},
    stats::StatId,
    subroutines::{AbilityCooldown, Recipients, TolerantAbilityCooldown},
};
use rapier3d::prelude::Vector;
use sl_core::{ConnId, Server, RELIABLE};
use sl_mirror::{message_id, NetworkReader, NetworkWriter, WireWrite};

const SLASH: &str = "Scp953SlashAbility";
const HUNT: &str = "Scp953FoxHuntAbility";
const BEWITCH: &str = "Scp953BewitchAbility";
const POUNCE: &str = "Scp953PounceAbility";
const GRAPPLE: &str = "Scp953GrappleHandler";
const POLYMORPHIC: &str = "Scp953PolymorphicAbility";
const ESSENCE: &str = "Scp953EssenceController";
const DISGUISE: &str = "Scp953DisguiseController";
const REGISTRY: &str = "Scp953DisguiseRegistry";
const MENU: &str = "Scp953DisguiseMenuSynchronizer";

/// Scp953DisguiseRegistry.All by index: every entry is an Scp953RoleDisguise.
const FORMS: [Role; 16] = [
    Role::ChaosMarauder,
    Role::ChaosRepressor,
    Role::ChaosRifleman,
    Role::ClassD,
    Role::FacilityGuard,
    Role::NtfCaptain,
    Role::NtfPrivate,
    Role::NtfSergeant,
    Role::Scientist,
    Role::Scp049,
    Role::Scp096,
    Role::Scp106,
    Role::Scp173,
    Role::Scp939,
    Role::Scp953,
    Role::Scp0492,
];
/// Scp953RevealForm.
pub(crate) mod dummy;
mod voice;

const REVEAL: usize = 14;
/// Scp953MilitaryDisguise (IUnlockableDisguise) indices in registry order.
const MILITARY: [usize; 6] = [0, 1, 2, 5, 6, 7];

/// Scp953DisguiseController prefab values.
const DISGUISE_TIME: f32 = 2.;
const REVEAL_TIME: f32 = 0.8;
const TRANSITION_LIMIT: f32 = 4.2;
/// Scp953PolymorphicAbility._onDisguiseCooldown.
const DISGUISE_COOLDOWN: f64 = 5.;
/// Scp953FoxHuntAbility.
const HUNT_ON: f32 = 1.;
const HUNT_OFF: f32 = 0.5;
const HUNT_SPEED: f32 = 1.3077;
const HUNT_HEX: f32 = 12.;
const HUNT_HEX_RANGE_SQR: f32 = 225.;
const HUNT_GRAPPLE_COOLDOWN: f64 = 8.;
const HUNT_EXIT_COOLDOWN: f64 = 10.;
/// Scp953SlashAbility.
const SLASH_DAMAGE: f32 = 30.;
const SLASH_HEXED_DAMAGE: f32 = 40.;
const SLASH_ESSENCE: f32 = 5.;
/// Offset, radius and cooldown of the slash and of the ZombieDisguise attack.
const SLASH_STATS: (f32, f32, f64) = (0.8, 1., 0.6f32 as f64);
const ZOMBIE_STATS: (f32, f32, f64) = (0.5, 0.7, 1.3f32 as f64);
const ZOMBIE_DAMAGE: f32 = 40.;
/// KeySyncSubroutine ServerToleranceMs.
const TOLERANCE: f32 = 0.1;
/// Scp953BewitchAbility.
const BEWITCH_TIME: f32 = 2.;
const BEWITCH_COOLDOWN: f64 = 20.;
const BEWITCH_RANGE_SQR: f32 = 56.25;
const BEWITCH_REQUIREMENT: f32 = 75.;
const BEWITCH_COST: f32 = 25.;
const BEWITCH_LIMIT: f32 = 4.2;
const BEWITCH_EFFECTS: [(usize, f32); 3] = [(FLASHED, 0.7), (CONCUSSED, 4.), (HEXED, 23.)];
/// Scp953PounceAbility.
const CHARGE_TIME: f32 = 1.5;
const CHARGING_SPEED: f32 = 0.7;
const RECOVERY_SPEED: f32 = 0.3;
const RECOVERY_TIME: f64 = 0.8f32 as f64;
/// Scp953GrappleHandler.
const POUNCE_DAMAGE: f32 = 60.;
const DECIDE_TIME: f32 = 6.;
const DECIDE_TOLERANCE: f32 = 0.5;
const KILL_DELAY: f32 = 1.5;
const DISGUISE_DELAY: f32 = 2.;
const KILL_BOOST: f32 = 1.175;
const KILL_BOOST_TIME: f64 = 8.;
const KILL_ESSENCE: f32 = 40.;
const KILL_HUME: f32 = 400.;
const POUNCE_HUME: f32 = 250.;
const POUNCE_KILL_ESSENCE: f32 = 25.;
const HIT_TOLERANCE: f32 = 0.8;
const HIT_BOTTOM_TOLERANCE: f32 = 1.7;
/// Scp953KillAssistTracker.
const ASSIST_DURATION: f64 = 5.;
const ASSIST_ESSENCE: f32 = 15.;
const ASSIST_HUME: f32 = 150.;
/// Scp953DisguiseMenuSynchronizer.
const MENU_RATE: f64 = 1.;
const MENU_RESYNC: f64 = 15.;
/// Scp106Disguise.
const SCP106_SLOWDOWN: f32 = 0.43479;
const SLOWDOWN_TRANSITION: f32 = 5.5;
/// Scp953EssenceController.
const DECAY_COOLDOWN: f64 = 10.;
const REVEALED_DECAY: f32 = 3.;
const HUNTING_DECAY: f32 = 5.;
const IDLE_DECAY: f32 = 1.;
const IDLE_THRESHOLD: f32 = 25.;
const LAST_STANDING_CAP: f32 = 0.1;
const DETECTION_SQR: f32 = 56.25;
struct Regeneration {
    cap: f32,
    passive: f32,
    armed: f32,
    unarmed: f32,
    max: f32,
}
const NORMAL_REGEN: Regeneration = Regeneration { cap: 50., passive: 1., armed: 1., unarmed: 0.5, max: 5. };
const ALONE_REGEN: Regeneration = Regeneration { cap: 100., passive: 5., armed: 2., unarmed: 1., max: 100. };
const DAMAGE_CONVERSION: f32 = 0.3;

const SPAWN_MESSAGE: &str = "PlayerRoles.PlayableScps.Scp953.Scp953GrapplePhysicsSynchronizer+SimulatorSpawnMessage";
const FATE_MESSAGE: &str = "PlayerRoles.PlayableScps.Scp953.Scp953GrapplePhysicsSynchronizer+FateChangedMessage";
const JOIN_MESSAGE: &str =
    "PlayerRoles.PlayableScps.Scp953.Scp953GrapplePhysicsSynchronizer+NewConnectionSpawnMessage";

/// EssenceCost and MinEssenceRequirement; EssenceRequirement is the larger one.
fn essence_cost(form: usize) -> (f32, f32) {
    match form {
        REVEAL => (0., 50.),
        0..=8 => (5., 5.),
        _ => (10., 10.),
    }
}
/// Scp953RoleDisguise.InventoryEnabled.
fn has_inventory(form: usize) -> bool {
    FORMS[form].is_human()
}
/// HumanRole.UsesUnitNames.
fn uses_units(form: usize) -> bool {
    (4..=7).contains(&form)
}
/// Scp953MovementOverride: sneak, walk and sprint speeds and the stamina multiplier.
fn movement_package(form: usize) -> ([f32; 3], f32) {
    match FORMS[form] {
        Role::Scp049 | Role::Scp106 => ([0., 4.6, 0.], 0.),
        Role::Scp096 => ([0., 4.2, 0.], 0.),
        Role::Scp173 => ([0., 6., 0.], 0.),
        // StaminaUsageOverride 0.125 over FpcStateProcessor.DefaultUseRate.
        Role::Scp939 => ([0., 4.6, 6.2], 2.5),
        Role::Scp0492 => ([0., 4.9, 0.], 0.),
        Role::Scp953 => ([0., 5.2, 0.], 0.),
        role => {
            let speeds = crate::layout::settings(role).map_or([0., 0., 5.2, 0., 0.], |s| s.speeds);
            ([speeds[1], speeds[2], speeds[3]], 0.)
        }
    }
}
/// `_forwardSpeedOverPitch` and `_jumpSpeedOverPitch`.
fn pounce_speeds(pitch: f32) -> (f32, f32) {
    use std::sync::OnceLock;
    static CURVES: OnceLock<[crate::templates::Curve; 2]> = OnceLock::new();
    let key = |t, v, s| (t, v, Some(s), Some(s));
    let [forward, jump] = CURVES.get_or_init(|| {
        [
            vec![key(-13., 15., -0.003_767_85), key(10., 18., 0.014_176_318)],
            vec![key(-13., 4.5, 0.065_217_39), key(10., 6., 0.065_217_39)],
        ]
    });
    (
        crate::templates::evaluate(forward, pitch),
        crate::templates::evaluate(jump, pitch),
    )
}

/// SmoothBoolean of the hunt.
#[derive(Clone, Copy)]
struct Hunting {
    target: bool,
    current: bool,
    progress: f32,
}
impl Default for Hunting {
    fn default() -> Self {
        Self { target: false, current: false, progress: HUNT_OFF }
    }
}
impl Hunting {
    fn in_progress(&self) -> bool {
        self.progress < if self.target { HUNT_ON } else { HUNT_OFF }
    }
    fn fully(&self, state: bool) -> bool {
        self.target == state && !self.in_progress()
    }
    fn set(&mut self, state: bool) {
        if self.target != state {
            self.target = state;
            self.progress = 0.;
        }
    }
    /// UpdateValue; true on OnTransitionEnd.
    fn update(&mut self, dt: f32) -> bool {
        let running = self.in_progress();
        self.progress += dt;
        let ended = running && !self.in_progress();
        if ended {
            self.current = self.target;
        }
        ended
    }
}

/// Scp953PounceState.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
#[repr(u8)]
enum PounceState {
    #[default]
    None,
    Charging,
    Triggered,
    LandMiss,
    LandHitRegular,
    LandGrapple,
}

/// Scp953GrappleHandler.RequestType.
mod request {
    pub const DECISION: u8 = 0;
    pub const FINALIZED: u8 = 1;
    pub const HIT_REGULAR: u8 = 2;
    pub const HIT_GRAPPLE: u8 = 3;
    pub const FAIL: u8 = 4;
    pub const NEXT_SERIAL: u8 = 5;
}
/// Scp953GrappleHandler.GrappleDecision.
const DECISION_KILL: u8 = 1;
const DECISION_DISGUISE: u8 = 2;

/// ClientDisguiseRequestType.
const REQUEST_OTHER: u8 = 1;
const REQUEST_SELF: u8 = 2;

/// The subroutine state of one SCP-953.
pub(super) struct Fox {
    /// Scp953DisguiseProcess.Target and the time left until CompleteTime.
    form: usize,
    transition: f32,
    /// Scp953DisguiseExpirationModule._prevDisguise.
    previous: Option<usize>,
    queued: Option<usize>,
    request: Option<u8>,
    prevent: bool,
    identity: Option<Footprint>,
    nickname: Option<String>,
    unit: Option<u8>,

    hunt: Hunting,
    hunt_cooldown: AbilityCooldown,
    /// AntiWallclipSubcontroller.Offset.
    wall_offset: f32,

    bewitch_key: bool,
    bewitch_held: f32,
    bewitch_cooldown: AbilityCooldown,

    pounce_key: bool,
    pounce_held: f32,
    pounce_requested: bool,
    state: PounceState,
    recovery: AbilityCooldown,

    slash: TolerantAbilityCooldown,
    slash_triggered: bool,
    voice: voice::Voice,
    slash_result: u8,

    polymorphic: AbilityCooldown,
    polymorphic_dirty: bool,

    /// Scp953EssenceController.
    reveal_seen: bool,
    alone: bool,
    check: f32,
    drain_until: f64,
    bonus: f32,

    last_damaged: Option<Role>,
    unlocks_dirty: bool,

    menu_open: bool,
    menu_rate: AbilityCooldown,
    menu_stale: AbilityCooldown,
    menu: [Option<u32>; 16],

    grapple_message: u8,
    decision: u8,
    elapsed: f32,
    delay: f32,
    victim: Option<Footprint>,
    dropped: Vec<u32>,
    next_serial: Option<u16>,
    boost_end: f64,

    recent: Vec<(u32, f64)>,
    slowdown: f32,
}
impl Fox {
    fn new(form: usize) -> Self {
        Self {
            form,
            transition: 0.,
            previous: None,
            queued: None,
            request: None,
            prevent: false,
            identity: None,
            nickname: None,
            unit: None,
            hunt: Default::default(),
            hunt_cooldown: Default::default(),
            wall_offset: 0.,
            bewitch_key: false,
            bewitch_held: 0.,
            bewitch_cooldown: Default::default(),
            pounce_key: false,
            pounce_held: 0.,
            pounce_requested: false,
            state: PounceState::None,
            recovery: Default::default(),
            slash: Default::default(),
            slash_triggered: false,
            slash_result: 0,
            voice: voice::Voice::new(),
            polymorphic: Default::default(),
            polymorphic_dirty: true,
            reveal_seen: false,
            alone: false,
            check: 0.,
            drain_until: 0.,
            bonus: 0.,
            last_damaged: None,
            unlocks_dirty: true,
            menu_open: false,
            menu_rate: Default::default(),
            menu_stale: Default::default(),
            menu: [None; 16],
            grapple_message: request::DECISION,
            decision: 0,
            elapsed: 0.,
            delay: 0.,
            victim: None,
            dropped: Vec::new(),
            next_serial: None,
            boost_end: 0.,
            recent: Vec::new(),
            slowdown: 0.,
        }
    }
    fn target_disguised(&self) -> bool {
        self.form != REVEAL
    }
    fn fully_revealed(&self) -> bool {
        !self.target_disguised() && self.transition <= 0.
    }
    fn fully_disguised(&self) -> bool {
        self.target_disguised() && self.transition <= 0.
    }
    /// Scp953PounceAbility.ValidateDisguiseChange.
    fn pounce_idle(&self) -> bool {
        matches!(self.state, PounceState::None | PounceState::Charging)
    }
    /// Scp953SlashAbility.UsingDisguiseAttack.
    fn zombie_attack(&self) -> bool {
        self.fully_disguised() && FORMS[self.form] == Role::Scp0492
    }
    fn charge(&self) -> f32 {
        (self.pounce_held / CHARGE_TIME).clamp(0., 1.)
    }
}

/// Scp953GrapplePhysicsSimulator.Fate.
mod fate {
    pub const DRAGGED_ALIVE: u8 = 1;
    pub const DRAGGED_DEAD: u8 = 2;
    pub const DISGUISED: u8 = 3;
    pub const ABANDONED: u8 = 4;
}
/// The networked part of Scp953GrapplePhysicsSimulator.
pub(super) struct Simulator {
    pub(super) attacker: u32,
    pub(super) victim: u32,
    serial: u16,
    fate: u8,
    ragdoll: u16,
    /// `_serverAttackerFootprint`.
    footprint: Footprint,
    /// The Animator and Scp953GrapplePhysicsDragger until DestroyPhysics.
    pub(super) physics: Option<Box<super::grapple::Physics>>,
}
impl Simulator {
    pub(super) fn alive(&self) -> bool {
        self.fate == fate::DRAGGED_ALIVE
    }
    pub(super) fn dragged(&self) -> bool {
        matches!(self.fate, fate::DRAGGED_ALIVE | fate::DRAGGED_DEAD)
    }
}

/// State shared by every SCP-953: static members in C#.
#[derive(Default)]
pub(crate) struct Den {
    pub(super) simulators: Vec<Simulator>,
    serial_clock: u16,
    /// Scp953MilitaryDisguise.IsUnlocked.
    unlocked: [bool; 6],
    /// PlayerRoleManager.PreviousRoleFootprint.
    previous: crate::HashMap<u32, Footprint>,
    /// InfiniteEssenceCommand.IsActive.
    infinite_essence: bool,
    lines: voice::Lines,
    /// LongerGrappleCommand.ExtraDecisionTime.
    extra_time: f32,
}
impl Den {
    pub(super) fn forget(&mut self, id: u32) {
        self.previous.remove(&id);
    }
}

/// What Scp953MovementModule, Scp953PounceAbility and Scp953Motor feed the motor.
#[derive(Default, Clone, Copy)]
pub(super) struct Drive {
    /// StaminaUsageMultiplier; inactive at zero.
    pub usage: f32,
    /// Scp106Disguise passes through the doors SCP-106 passes.
    pub phase: bool,
    /// PounceChargeNormalized.
    pub charge: f32,
    /// JumpStrengthMultplier is zero.
    pub no_jump: bool,
    pub ready: bool,
    pub requested: bool,
    pub triggered: bool,
    /// Set by the motor when WantsToPounce triggered this frame.
    pub fired: bool,
    pub forward: f32,
    pub jump: f32,
}

impl Motor {
    /// FpcMouseLook.CurrentVertical.
    fn pitch(&self) -> f32 {
        f32::from(self.look[1]) / 65535. * 176. - 88.
    }
    pub(super) fn aim_pounce(&mut self) {
        (self.drive.forward, self.drive.jump) = pounce_speeds(self.pitch());
    }
}

impl World {
    /// PlayerRoleManager.InitializeNewRole keeps a footprint of the replaced role.
    pub(crate) fn remember_role(&mut self, id: u32) {
        let footprint = self.footprint(id);
        self.movement.den.previous.insert(id, footprint);
    }
    /// SeedSynchronizer.OnBeforeGenerated relocks the military disguises.
    pub(crate) fn relock_disguises(&mut self) {
        self.movement.den.unlocked = Default::default();
        self.movement.den.simulators.clear();
    }
    /// Scp953MilitaryDisguise.OnWaveSpawned.
    pub(crate) fn unlock_disguises(&mut self, spawned: &[u32]) {
        for (slot, &form) in MILITARY.iter().enumerate() {
            if self.movement.den.unlocked[slot]
                || !spawned.iter().any(|&id| self.current_role(id).is_some_and(|r| r.role == FORMS[form]))
            {
                continue;
            }
            self.movement.den.unlocked[slot] = true;
            for fox in self.movement.foxes.values_mut() {
                fox.unlocks_dirty = true;
            }
        }
    }
    /// Scp953DisguiseRegistry.IsDisguiseAvailable.
    fn disguise_available(&self, form: usize) -> bool {
        MILITARY
            .iter()
            .position(|&m| m == form)
            .is_none_or(|slot| self.movement.den.unlocked[slot])
    }

    /// Scp953Role.FullyDisguised.
    pub(crate) fn fox_disguised(&self, id: u32) -> bool {
        self.movement.foxes.get(&id).is_some_and(Fox::fully_disguised)
    }
    /// Scp953Role.FullyRevealed.
    pub(crate) fn fox_revealed(&self, id: u32) -> bool {
        self.movement.foxes.get(&id).is_none_or(Fox::fully_revealed)
    }
    /// Scp953EssenceController.IsEssenceRegenerationAllowed.
    pub(crate) fn essence_regen_allowed(&self, id: u32) -> bool {
        self.movement.foxes.get(&id).is_some_and(|f| {
            let countdown = match crate::templates::template(Role::Scp953, self.holiday)
                .and_then(|t| t.damage.as_ref())
            {
                Some(crate::templates::DamageSettings::Fox { regen_delay, .. }) => *regen_delay,
                _ => 90.,
            };
            f.fully_disguised() && (f.reveal_seen || self.round_seconds() >= countdown)
        })
    }

    /// Scp953RoleDisguise.TryGetDisguiseMatch. `new` replaces the role of a hub
    /// that is still being assigned.
    fn disguise_match(&self, target: Role, new: Option<(u32, Role)>) -> Option<u32> {
        let mut rng = crate::unity_random::stream();
        let mut best = f32::MIN;
        let mut chosen = None;
        for hub in self.hub_ids() {
            // IsExcludedFromGameplay.
            if !self.sessions.get(&hub).is_some_and(|s| s.user.is_some()) {
                continue;
            }
            let jitter = rng.float(0., 0.25);
            let role = match new {
                Some((id, role)) if id == hub => role,
                _ => self.current_role(hub).map_or(Role::None, |r| r.role),
            };
            let previous = self.movement.den.previous.get(&hub).map(|f| f.role).filter(|_| !role.is_alive());
            let rank = if previous == Some(target) {
                4.
            } else if previous.is_some_and(|p| p.team() != target.team()) {
                3.
            } else if role == target {
                2.
            } else if role.team() != target.team() {
                1.
            } else {
                0.
            };
            if rank + jitter >= best {
                best = rank + jitter;
                chosen = Some(hub);
            }
        }
        chosen
    }
    /// The identity a disguise copies: Scp953DisguiseController.ServerSaveCustomDisguiseData.
    fn disguise_identity(&self, id: u32, form: usize, new: Option<(u32, Role)>) -> Footprint {
        let alive = |hub: u32| match new {
            Some((id, role)) if id == hub => role.is_alive(),
            _ => self.current_role(hub).is_some_and(|r| r.role.is_alive()),
        };
        match self.disguise_match(FORMS[form], new) {
            Some(hub) if alive(hub) => self.footprint(hub),
            Some(hub) => self.movement.den.previous.get(&hub).cloned().unwrap_or_else(|| self.footprint(id)),
            None => self.footprint(id),
        }
    }
    /// Footprint.DisplayName.
    fn display_footprint(&self, footprint: &Footprint) -> String {
        footprint
            .hub
            .and_then(|hub| self.get::<crate::state::NicknameSync>(hub, 3))
            .map(|n| n.shown())
            .or_else(|| footprint.nickname.clone())
            .unwrap_or_default()
    }

    /// Resets the subroutines on a role change and applies the start disguise.
    pub(crate) fn fox_role_change(&mut self, id: u32, role: &mut PlayerRoleManager) {
        self.movement.foxes.remove(&id);
        if role.role != Role::Scp953 {
            return;
        }
        let form = role
            .disguise
            .and_then(|d| FORMS.iter().position(|&f| f == d))
            .unwrap_or(REVEAL);
        let mut fox = Fox::new(form);
        if form != REVEAL {
            let identity = self.disguise_identity(id, form, Some((id, role.role)));
            // The first disguise never steals a nickname.
            if uses_units(form) {
                role.unit = identity.unit;
                fox.unit = Some(identity.unit);
            }
        }
        self.movement.foxes.insert(id, fox);
    }
    /// The first disguise's OnDisguiseChanged and ServerGrantLoadout.
    pub(crate) fn fox_spawned(&mut self, srv: &mut Server, id: u32) {
        let now = srv.local_time();
        let Some(f) = self.movement.foxes.get_mut(&id) else {
            return;
        };
        f.polymorphic.trigger(now, DISGUISE_COOLDOWN);
        let role = FORMS[f.form];
        self.stats_mut(id).set(StatId::Essence, 0., now);
        if role.is_human() {
            self.server_grant_loadout(srv, id, role, true);
        }
    }

    /// Scp953DisguiseController.QueueDisguise.
    fn queue_disguise(&mut self, id: u32, form: usize, request: Option<u8>) {
        let Some(f) = self.movement.foxes.get_mut(&id) else {
            return;
        };
        if f.queued == Some(form) {
            return;
        }
        f.queued = Some(form);
        f.request = request;
        f.prevent = true;
        if let Some(hub) = f.menu[form].filter(|_| request == Some(REQUEST_OTHER)) {
            let identity = self.footprint(hub);
            self.movement.foxes.get_mut(&id).unwrap().identity = Some(identity);
        }
    }
    /// ApplyDisguise(Scp953DisguiseBase, ClientDisguiseRequestType?).
    fn apply_disguise(&mut self, id: u32, form: usize, request: Option<u8>) {
        if let Some(f) = self.movement.foxes.get_mut(&id) {
            f.identity = None;
            self.queue_disguise(id, form, request);
        }
    }
    /// ApplyDisguise(Footprint).
    fn apply_identity(&mut self, id: u32, identity: Footprint) {
        let form = FORMS
            .iter()
            .position(|&f| f == identity.role)
            .or_else(|| FORMS.iter().rposition(|f| f.team() == identity.role.team()))
            .unwrap_or_else(|| random_form(|_| true));
        if let Some(f) = self.movement.foxes.get_mut(&id) {
            f.identity = Some(identity);
            self.queue_disguise(id, form, None);
        }
    }
    /// Scp953Role.ValidateDisguiseChange: the preventers in subroutine order.
    fn validate_disguise(&mut self, srv: &mut Server, id: u32, important: bool) -> bool {
        let now = srv.local_time();
        let Some(f) = self.movement.foxes.get_mut(&id) else {
            return false;
        };
        if !f.hunt.fully(false) {
            if important && f.pounce_idle() && f.hunt.fully(true) {
                f.hunt.set(false);
                f.hunt_cooldown.trigger(now, HUNT_EXIT_COOLDOWN);
                self.sync_953(srv, id, HUNT, Recipients::Ready);
            }
            return false;
        }
        f.pounce_idle() && !f.prevent
    }
    /// The Scp953DisguiseController.CurrentDisguise setter.
    fn set_disguise(&mut self, srv: &mut Server, id: u32, form: usize) {
        let now = srv.local_time();
        let Some(f) = self.movement.foxes.get_mut(&id) else {
            return;
        };
        if f.form == form {
            return;
        }
        f.previous = Some(f.form);
        f.form = form;
        f.transition = if form == REVEAL { REVEAL_TIME } else { DISGUISE_TIME };
        f.slowdown = 0.;
        f.nickname = None;
        f.unit = None;
        let (identity, own) = (f.identity.take(), f.request == Some(REQUEST_SELF));
        if !has_inventory(form) {
            self.server_drop_everything(srv, id);
        }
        if form != REVEAL {
            let identity = identity.unwrap_or_else(|| self.disguise_identity(id, form, None));
            let name = (!own).then(|| self.display_footprint(&identity));
            let f = self.movement.foxes.get_mut(&id).unwrap();
            f.nickname = name;
            f.unit = uses_units(form).then_some(identity.unit);
        }
        let f = self.movement.foxes.get_mut(&id).unwrap();
        f.polymorphic.trigger(now, DISGUISE_COOLDOWN);
        f.reveal_seen |= form == REVEAL;
        let unit = f.unit.unwrap_or(0);
        let dropped = std::mem::take(&mut f.dropped);
        let role = self.edit::<PlayerRoleManager>(id, MANAGER, 0);
        role.disguise = (form != REVEAL).then_some(FORMS[form]);
        role.unit = unit;
        self.model_reassigned(id, now);
        self.sync_polymorphic(srv, id, 0);
        // Scp953GrappleHandler.OnDisguiseChanged picks up the victim's items.
        for net in dropped {
            if self.pickup(net).is_some_and(|p| fox_item(p.info.kind)) {
                self.complete_pickup(srv, id, net);
            }
        }
        self.sync_953(srv, id, DISGUISE, Recipients::Ready);
    }

    /// Scp953PolymorphicAbility.ServerSendRpcToView.
    fn sync_polymorphic(&self, srv: &mut Server, id: u32, error: u8) {
        let cooldown = self.movement.foxes[&id].polymorphic;
        let spectating = &self.deaths.spectating;
        let view = |hub: u32| hub == id || spectating.get(&hub) == Some(&id);
        self.server_send_rpc_where(srv, id, POLYMORPHIC, view, |w| {
            w.write_u8(error);
            cooldown.write(w);
        });
    }
    fn set_alone(&mut self, srv: &mut Server, id: u32, alone: bool) {
        let f = self.movement.foxes.get_mut(&id).unwrap();
        if f.alone != alone {
            f.alone = alone;
            let spectating = &self.deaths.spectating;
            let view = |hub: u32| hub == id || spectating.get(&hub) == Some(&id);
            self.server_send_rpc_where(srv, id, ESSENCE, view, |w| w.write_bool(alone));
        }
    }

    pub(crate) fn sync_953(&self, srv: &mut Server, id: u32, class: &str, to: Recipients) {
        let Some(f) = self.movement.foxes.get(&id) else {
            return;
        };
        let extra = self.movement.den.extra_time;
        self.server_send_rpc(srv, id, class, to, |w| match class {
            DISGUISE => {
                w.write_i32(f.form as i32);
                w.write_bool(f.nickname.is_some());
                w.write_bool(f.unit.is_some());
                if let Some(name) = &f.nickname {
                    w.write_string(Some(name)).unwrap();
                }
                if let Some(unit) = f.unit {
                    w.write_u8(unit);
                }
            }
            SLASH if !f.slash_triggered => w.write_u8(f.slash_result),
            HUNT => {
                w.write_bool(f.hunt.target);
                f.hunt_cooldown.write(w);
            }
            BEWITCH => {
                w.write_u8(0);
                f.bewitch_cooldown.write(w);
            }
            POUNCE => {
                f.recovery.write(w);
                w.write_bool(f.pounce_key);
                w.write_u8(f.state as u8);
            }
            GRAPPLE => {
                w.write_u8(f.grapple_message);
                match f.grapple_message {
                    request::DECISION => w.write_u8(f.decision),
                    request::HIT_GRAPPLE => {
                        w.write_u16(f.next_serial.unwrap_or(0));
                        w.write_f32(DECIDE_TIME + extra);
                    }
                    request::NEXT_SERIAL => w.write_u16(f.next_serial.unwrap_or(0)),
                    request::FINALIZED => w.write_f64(f.boost_end),
                    _ => {}
                }
            }
            POLYMORPHIC => {
                w.write_u8(0);
                f.polymorphic.write(w);
            }
            ESSENCE => w.write_bool(f.alone),
            REGISTRY => crate::scp079::write_bools(w, &self.movement.den.unlocked),
            _ => {}
        });
    }
    /// ServerSendRpc(receiver) after disclosing the role.
    pub(super) fn disclose_953(&self, srv: &mut Server, id: u32, class: &str, to: Recipients) {
        // The menu candidates only matter to the owner and draw random numbers.
        if matches!(
            class,
            DISGUISE | SLASH | HUNT | BEWITCH | POUNCE | GRAPPLE | POLYMORPHIC | ESSENCE | REGISTRY
        ) {
            self.sync_953(srv, id, class, to);
        }
    }

    pub(crate) fn scp953_input(&mut self, srv: &mut Server, id: u32, class: &str, r: &mut NetworkReader<'_>) {
        if !self.movement.foxes.contains_key(&id) {
            return;
        }
        match class {
            SLASH => self.fox_slash(srv, id, r),
            HUNT => self.toggle_hunt(srv, id),
            BEWITCH => {
                if let Ok(held) = r.read_bool() {
                    self.movement.foxes.get_mut(&id).unwrap().bewitch_key = held;
                }
            }
            POUNCE => {
                let (Ok(held), Ok(requested)) = (r.read_bool(), r.read_bool()) else {
                    return;
                };
                let now = srv.local_time();
                let f = self.movement.foxes.get_mut(&id).unwrap();
                f.pounce_key = held;
                f.pounce_requested |= requested && f.recovery.is_ready(now);
                self.sync_953(srv, id, POUNCE, Recipients::Ready);
            }
            GRAPPLE => self.grapple_input(srv, id, r),
            POLYMORPHIC => self.request_disguise(srv, id, r),
            MENU => {
                let Ok(open) = r.read_bool() else { return };
                let now = srv.local_time();
                let f = self.movement.foxes.get_mut(&id).unwrap();
                f.menu_open = open;
                if open && f.menu_rate.is_ready(now) {
                    self.sync_fox_menu(srv, id);
                }
            }
            _ => {}
        }
    }

    /// Scp953PolymorphicAbility.ServerProcessCmd.
    fn request_disguise(&mut self, srv: &mut Server, id: u32, r: &mut NetworkReader<'_>) {
        let (Ok(index), Ok(kind)) = (r.read_i32(), r.read_u8()) else {
            return;
        };
        let Some(form) = usize::try_from(index).ok().filter(|&i| i < FORMS.len()) else {
            return;
        };
        let now = srv.local_time();
        let f = &self.movement.foxes[&id];
        let (cost, min) = essence_cost(form);
        // DisguiseChangeErrorCode in the order of CanChangeDisguise.
        let error = if !self.disguise_available(form) {
            4
        } else if f.form == form {
            5
        } else if self.stats(id).is_none_or(|s| s.cur(StatId::Essence) < cost.max(min)) {
            1
        } else if !f.polymorphic.is_ready(now) {
            2
        } else if !self.validate_disguise(srv, id, false) {
            3
        } else {
            0
        };
        if error != 0 {
            self.sync_polymorphic(srv, id, error);
            return;
        }
        self.stats_mut(id).add(StatId::Essence, -cost, now);
        self.apply_disguise(id, form, Some(kind));
    }

    /// Scp953DisguiseMenuSynchronizer.ServerWriteRpc.
    fn sync_fox_menu(&mut self, srv: &mut Server, id: u32) {
        let now = srv.local_time();
        let menu = FORMS.map(|role| self.disguise_match(role, None));
        let f = self.movement.foxes.get_mut(&id).unwrap();
        f.menu = menu;
        f.menu_rate.trigger(now, MENU_RATE);
        f.menu_stale.trigger(now, MENU_RESYNC);
        self.server_send_rpc(srv, id, MENU, Recipients::Owner, |w| {
            for hub in menu {
                crate::state::PlayerId(hub.and_then(|h| self.player_id(h)).unwrap_or(0))
                    .write_to(w)
                    .unwrap();
            }
        });
    }
    /// Scp953DisguiseMenuSynchronizer.OnRoleChanged keeps the cooldowns.
    pub(crate) fn fox_menus_role_changed(&mut self, srv: &mut Server) {
        if !self.movement.foxes.values().any(|f| f.menu_open) {
            return;
        }
        let open: Vec<u32> = self.movement.foxes.iter().filter(|(_, f)| f.menu_open).map(|(&id, _)| id).collect();
        for id in open {
            let f = &self.movement.foxes[&id];
            let cooldowns = (f.menu_rate, f.menu_stale);
            self.sync_fox_menu(srv, id);
            let f = self.movement.foxes.get_mut(&id).unwrap();
            (f.menu_rate, f.menu_stale) = cooldowns;
        }
    }

    /// Scp953FoxHuntAbility.ServerProcessCmd.
    fn toggle_hunt(&mut self, srv: &mut Server, id: u32) {
        let now = srv.local_time();
        let f = self.movement.foxes.get_mut(&id).unwrap();
        // ValidateToggleState.
        if !f.fully_revealed() || !f.hunt_cooldown.is_ready(now) || !f.pounce_idle() || f.hunt.in_progress() {
            return;
        }
        let state = !f.hunt.target;
        if !state {
            f.hunt_cooldown.trigger(now, HUNT_EXIT_COOLDOWN);
        }
        f.hunt.set(state);
        self.sync_953(srv, id, HUNT, Recipients::Ready);
    }
    /// Living enemies within a squared distance.
    fn fox_enemies(&self, srv: &Server, id: u32, range_sqr: f32) -> Vec<(u32, [f32; 3])> {
        let Some(at) = srv.identity(id).map(|i| Vector::from(i.position)) else {
            return Vec::new();
        };
        self.hub_ids()
            .into_iter()
            .filter(|&hub| {
                hub != id
                    && self.movement.active(hub)
                    && self.current_role(hub).is_some_and(|r| is_enemy(Team::Scps, r.role.team()))
            })
            .filter_map(|hub| srv.identity(hub).map(|i| (hub, i.position)))
            .filter(|(_, p)| (Vector::from(*p) - at).norm_squared() <= range_sqr)
            .collect()
    }
    /// Scp953FoxHuntAbility.ServerTriggerEffects.
    fn hunt_effects(&mut self, srv: &Server, id: u32) {
        let Some(at) = srv.identity(id).map(|i| i.position) else {
            return;
        };
        for (hub, position) in self.fox_enemies(srv, id, HUNT_HEX_RANGE_SQR) {
            if !self.layout.scene.obstructed(position, at, VISION) {
                self.set_timed_effect(hub, HEXED, 1, HUNT_HEX);
            }
        }
    }

    pub(crate) fn pouncing(&self, id: u32) -> bool {
        self.movement.foxes.get(&id).is_some_and(|f| f.state == PounceState::Triggered)
    }

    /// Scp953SlashAbility through ScpAttackAbilityBase.ServerProcessCmd.
    fn fox_slash(&mut self, srv: &mut Server, id: u32, r: &mut NetworkReader<'_>) {
        let Ok(wp) = r.read_u8() else { return };
        let now = srv.local_time();
        let f = self.movement.foxes.get_mut(&id).unwrap();
        if wp == 0 {
            f.slash_triggered = true;
            self.slash_animation(srv, id);
            self.sync_953(srv, id, SLASH, Recipients::Ready);
            return;
        }
        if !f.slash.tolerant_is_ready(now) {
            return;
        }
        let (zombie, hunting) = (f.zombie_attack(), f.hunt.target);
        let (offset, radius, cooldown) = if zombie { ZOMBIE_STATS } else { SLASH_STATS };
        let Some(attack) = self.read_melee(srv, id, r, wp, true) else {
            return;
        };
        let mut best = None;
        for other in self.hub_ids() {
            if other == id || !self.current_role(other).is_some_and(|r| is_enemy(Team::Scps, r.role.team())) {
                continue;
            }
            let Some(score) = attack.score(self, srv, other, offset, radius) else {
                continue;
            };
            if best.is_none_or(|(prev, _)| score >= prev) {
                best = Some((score, other));
            }
        }
        let amount = if zombie { ZOMBIE_DAMAGE } else { SLASH_DAMAGE };
        let mut result = attack.strike_windows(self, srv, id, offset, radius, amount);
        if let Some((_, target)) = best.filter(|_| !hunting) {
            let damage = if self.effect(target, HEXED) != 0 {
                SLASH_HEXED_DAMAGE
            } else if zombie {
                ZOMBIE_DAMAGE
            } else {
                SLASH_DAMAGE
            };
            let h = DamageHandler::new(Kind::Scp953 { kind: 1, rotation: 0 }, damage, self.footprint(id));
            result |= if !self.deal_damage(srv, target, h) {
                8
            } else if self.is_dead(target) {
                6
            } else {
                2
            };
            if result & 8 == 0 && !zombie {
                self.stats_mut(id).add(StatId::Essence, SLASH_ESSENCE, now);
            }
        }
        let Some(f) = self.movement.foxes.get_mut(&id) else {
            return;
        };
        f.slash_triggered = false;
        f.slash_result = result;
        f.slash.trigger(now, cooldown);
        self.sync_953(srv, id, SLASH, Recipients::Ready);
    }

    /// Scp953BewitchAbility.ServerActivateAbility.
    fn activate_bewitch(&mut self, srv: &mut Server, id: u32) {
        let now = srv.local_time();
        self.stats_mut(id).add(StatId::Essence, -BEWITCH_COST, now);
        self.apply_disguise(id, REVEAL, None);
        let f = self.movement.foxes.get_mut(&id).unwrap();
        f.bewitch_held = 0.;
        f.bewitch_cooldown.trigger(now, BEWITCH_COOLDOWN);
        self.sync_953(srv, id, BEWITCH, Recipients::Ready);
        let targets = self.fox_enemies(srv, id, BEWITCH_RANGE_SQR);
        for &(hub, _) in &targets {
            for (effect, duration) in BEWITCH_EFFECTS {
                self.set_timed_effect(hub, effect, 1, duration);
            }
        }
        let heard = |hub: u32| hub == id || targets.iter().any(|t| t.0 == hub);
        self.server_send_rpc_where(srv, id, BEWITCH, heard, |w| w.write_u8(1));
    }

    /// The Scp953PounceAbility.State setter.
    fn set_pounce(&mut self, srv: &mut Server, id: u32, state: PounceState) {
        let f = self.movement.foxes.get_mut(&id).unwrap();
        if f.state == state {
            return;
        }
        f.state = state;
        if let Some(m) = self.movement.motors.get_mut(&id) {
            m.drive.triggered = state == PounceState::Triggered;
            m.aim_pounce();
        }
        self.sync_953(srv, id, POUNCE, Recipients::Ready);
        if state == PounceState::LandGrapple {
            self.animation_cue(super::bodies::Cue::Grapple(id, 0));
            self.fox_grappled(srv, id);
        }
    }
    /// The Scp953Motor results of this frame: WantsToPounce and OnGrounded.
    pub(super) fn fox_moved(&mut self, srv: &mut Server, id: u32) {
        let Some(m) = self.movement.motors.get_mut(&id) else {
            return;
        };
        let (fired, grounded) = (std::mem::take(&mut m.drive.fired), m.grounded);
        let Some(f) = self.movement.foxes.get_mut(&id) else {
            return;
        };
        if fired {
            f.pounce_requested = false;
            self.set_pounce(srv, id, PounceState::Triggered);
        } else if grounded && f.state == PounceState::Triggered {
            self.set_pounce(srv, id, PounceState::LandMiss);
        }
    }

    /// Scp953GrappleHandler.ServerProcessCmd.
    fn grapple_input(&mut self, srv: &mut Server, id: u32, r: &mut NetworkReader<'_>) {
        match r.read_u8() {
            Ok(request::HIT_REGULAR) => {
                self.pounce_hit(srv, id, r, false);
            }
            Ok(request::HIT_GRAPPLE) => {
                let hit = self.pounce_hit(srv, id, r, true);
                let message = if hit { request::HIT_GRAPPLE } else { request::FAIL };
                self.movement.foxes.get_mut(&id).unwrap().grapple_message = message;
                self.sync_953(srv, id, GRAPPLE, Recipients::Owner);
            }
            Ok(request::DECISION) => {
                if let Ok(decision @ (DECISION_KILL | DECISION_DISGUISE)) = r.read_u8() {
                    self.decide_grapple(srv, id, decision);
                }
            }
            _ => {}
        }
    }
    /// Scp953GrappleHandler.ServerProcessHit; false when the pounce or grapple failed.
    fn pounce_hit(&mut self, srv: &mut Server, id: u32, r: &mut NetworkReader<'_>, grapple: bool) -> bool {
        if self.movement.foxes[&id].state != PounceState::Triggered {
            return false;
        }
        let Some(own) = self.read_position(r) else {
            return false;
        };
        let (Ok(target), Some(claim)) = (self.read_hub(r), self.read_position(r)) else {
            return false;
        };
        let Some(target) = target.filter(|&t| {
            self.current_role(t).is_some_and(|r| is_enemy(Team::Scps, r.role.team()))
        }) else {
            return false;
        };
        let Some(there) = self.backtracked_position(srv, target, claim, 0.4, 0., true) else {
            return false;
        };
        let Some(reach) = self.backtracked_position(srv, id, there, 0.1, 0.15, true) else {
            return false;
        };
        let v = Vector::from(there) - Vector::from(reach);
        if v.x.hypot(v.z) > HIT_TOLERANCE || v.y > HIT_TOLERANCE || v.y < -HIT_BOTTOM_TOLERANCE {
            return false;
        }
        let Some(own) = self.backtracked_position(srv, id, own, 0.1, 0.15, true) else {
            return false;
        };
        // ServerApplyDamage.
        if self.layout.scene.obstructed(own, there, ATTACK) {
            return false;
        }
        if grapple && self.can_grapple(target) {
            self.start_grapple(srv, id, target);
            return true;
        }
        let now = srv.local_time();
        self.stats_mut(id).add(StatId::HumeShield, POUNCE_HUME, now);
        let rotation = self.movement.motors.get(&id).map_or(0, |m| {
            (255. * m.yaw(&self.layout).rem_euclid(360.) / 360.) as u8
        });
        let h = DamageHandler::new(Kind::Scp953 { kind: 2, rotation }, POUNCE_DAMAGE, self.footprint(id));
        let hit = self.deal_damage(srv, target, h);
        self.sized_hitmarker(srv, id, 1., true);
        self.set_pounce(srv, id, PounceState::LandHitRegular);
        if hit && self.is_dead(target) {
            self.stats_mut(id).add(StatId::Essence, POUNCE_KILL_ESSENCE, now);
        }
        !grapple
    }
    /// Scp953GrappleHandler.ValidateGrappling: only human models receive grapples.
    fn can_grapple(&self, target: u32) -> bool {
        !self.stats(target).is_some_and(|s| s.has_flag(crate::stats::admin::GOD_MODE))
            && self.effect(target, HEXED) != 0
            && self.grapple_receiver(target)
    }
    /// The target's role has a Scp953GrappleReceiverSubcontroller.
    pub(crate) fn grapple_receiver(&self, target: u32) -> bool {
        self.current_role(target).is_some_and(|r| r.role.is_human() && r.role != Role::DrivableChaosCar)
    }
    /// GrappleCommand: the nearest dummy charging a pounce during its fox hunt.
    pub(crate) fn grapple_with_nearest_dummy(&mut self, srv: &mut Server, target: u32) -> bool {
        let Some(there) = srv.identity(target).map(|i| Vector::from(i.position)) else {
            return false;
        };
        let mut nearest = None;
        for (&id, fox) in &self.movement.foxes {
            if fox.state != PounceState::Charging || !fox.hunt.fully(true) || !self.is_dummy(id) {
                continue;
            }
            let Some(position) = srv.identity(id).map(|i| Vector::from(i.position)) else {
                continue;
            };
            let distance = (position - there).norm_squared();
            if nearest.is_none_or(|(d, n)| (distance, id) < (d, n)) {
                nearest = Some((distance, id));
            }
        }
        let Some((_, id)) = nearest else {
            return false;
        };
        self.start_grapple(srv, id, target);
        true
    }
    fn allocate_simulator(&mut self) -> u16 {
        self.movement.den.serial_clock = self.movement.den.serial_clock.wrapping_add(1);
        self.movement.den.serial_clock
    }
    /// Scp953GrappleHandler.ServerInitializeGrapple.
    fn start_grapple(&mut self, srv: &mut Server, id: u32, target: u32) {
        let footprint = self.footprint(target);
        let dropped = self.server_drop_everything(srv, target);
        self.server_set_effect(target, super::MovementEffect::Grappled as usize, 1);
        let next = self.movement.foxes[&id].next_serial;
        let serial = next.unwrap_or_else(|| self.allocate_simulator());
        self.spawn_simulator(srv, id, target, serial);
        let next = self.allocate_simulator();
        let f = self.movement.foxes.get_mut(&id).unwrap();
        f.next_serial = Some(next);
        f.elapsed = 0.;
        f.decision = 0;
        f.victim = Some(footprint);
        f.dropped.extend(dropped);
        self.set_pounce(srv, id, PounceState::LandGrapple);
    }
    /// Scp953GrappleHandler.ServerProcessDecision and its OnDecisionMade listeners.
    fn decide_grapple(&mut self, srv: &mut Server, id: u32, decision: u8) {
        let now = srv.local_time();
        let f = self.movement.foxes.get_mut(&id).unwrap();
        if f.state != PounceState::LandGrapple || f.decision != 0 {
            return;
        }
        f.decision = decision;
        f.grapple_message = request::DECISION;
        self.animation_cue(super::bodies::Cue::Grapple(id, decision));
        let f = self.movement.foxes.get_mut(&id).unwrap();
        if decision == DECISION_DISGUISE {
            f.delay = DISGUISE_DELAY;
            if let Some(victim) = f.victim.clone() {
                self.apply_identity(id, victim);
            }
        } else {
            f.delay = KILL_DELAY;
            f.dropped.clear();
            let stats = self.stats_mut(id);
            stats.add(StatId::HumeShield, KILL_HUME, now);
            stats.add(StatId::Essence, KILL_ESSENCE, now);
        }
        self.sync_953(srv, id, GRAPPLE, Recipients::Ready);
        let f = self.movement.foxes.get_mut(&id).unwrap();
        f.hunt_cooldown.trigger(now, HUNT_GRAPPLE_COOLDOWN);
        f.hunt.set(false);
        self.sync_953(srv, id, HUNT, Recipients::Ready);
    }
    /// Scp953GrappleHandler.Update.
    fn tick_grapple(&mut self, srv: &mut Server, id: u32, dt: f32) {
        let extra = self.movement.den.extra_time;
        let f = self.movement.foxes.get_mut(&id).unwrap();
        match f.state {
            PounceState::Charging if f.next_serial.is_none() => {
                let serial = self.allocate_simulator();
                let f = self.movement.foxes.get_mut(&id).unwrap();
                f.next_serial = Some(serial);
                f.grapple_message = request::NEXT_SERIAL;
                self.sync_953(srv, id, GRAPPLE, Recipients::Owner);
            }
            PounceState::LandGrapple if f.decision == 0 => {
                f.elapsed += dt;
                if f.elapsed >= DECIDE_TIME + DECIDE_TOLERANCE + extra {
                    self.decide_grapple(srv, id, DECISION_KILL);
                }
            }
            PounceState::LandGrapple => {
                // UpdateDecisionDelay.
                let dragged = |w: &Self| w.movement.den.simulators.iter().position(|s| s.dragged() && s.attacker == id);
                if dragged(self).is_none() {
                    self.movement.foxes.get_mut(&id).unwrap().grapple_message = request::FAIL;
                    self.set_pounce(srv, id, PounceState::None);
                    self.sync_953(srv, id, GRAPPLE, Recipients::Owner);
                    return;
                }
                let f = self.movement.foxes.get_mut(&id).unwrap();
                f.delay -= dt;
                if f.delay > 0. {
                    return;
                }
                let decision = f.decision;
                if let Some(victim) = f.victim.take().and_then(|v| v.hub) {
                    if self.current_role(victim).is_some_and(|r| r.role.is_alive()) {
                        let kind = Kind::Scp953 { kind: 3, rotation: 0 };
                        let h = DamageHandler::new(kind, KILL, self.footprint(id));
                        self.deal_damage(srv, victim, h);
                    }
                }
                let next = if decision == DECISION_DISGUISE { fate::DISGUISED } else { fate::ABANDONED };
                if let Some(sim) = dragged(self) {
                    self.set_fate(srv, sim, next);
                }
                if decision == DECISION_KILL {
                    let end = srv.local_time() + KILL_BOOST_TIME;
                    self.movement.foxes.get_mut(&id).unwrap().boost_end = end;
                }
                self.set_pounce(srv, id, PounceState::None);
                self.movement.foxes.get_mut(&id).unwrap().grapple_message = request::FINALIZED;
                self.sync_953(srv, id, GRAPPLE, Recipients::Ready);
            }
            _ => {}
        }
    }

    /// Scp953GrapplePhysicsSimulator.SpawnNew(ReferenceHub, ReferenceHub, ushort).
    fn spawn_simulator(&mut self, srv: &mut Server, attacker: u32, victim: u32, serial: u16) {
        let footprint = self.footprint(attacker);
        self.movement.den.simulators.push(Simulator { attacker, victim, serial, fate: 0, ragdoll: 0, footprint, physics: Some(Default::default()) });
        self.set_fate(srv, self.movement.den.simulators.len() - 1, fate::DRAGGED_ALIVE);
        let mut w = NetworkWriter::new();
        w.write_u16(const { message_id(SPAWN_MESSAGE) });
        w.write_u32(attacker);
        w.write_u32(victim);
        w.write_u16(serial);
        self.send_to_ready(srv, w.as_slice());
    }
    /// The Scp953GrapplePhysicsSimulator.VictimsFate setter.
    fn set_fate(&mut self, srv: &mut Server, index: usize, fate: u8) {
        let sim = &mut self.movement.den.simulators[index];
        if sim.fate == fate {
            return;
        }
        sim.fate = fate;
        let mut w = NetworkWriter::new();
        w.write_u16(const { message_id(FATE_MESSAGE) });
        w.write_u16(sim.serial);
        w.write_u8(fate);
        if fate >= fate::DRAGGED_DEAD {
            w.write_u16(sim.ragdoll);
        }
        self.send_to_ready(srv, w.as_slice());
    }
    /// Scp953GrapplePhysicsSimulator.ServerHandleScp953Death.
    fn fox_died(&mut self, srv: &mut Server, index: usize) {
        let sim = &self.movement.den.simulators[index];
        let (serial, victim) = (sim.serial, sim.victim);
        if sim.fate == fate::DRAGGED_ALIVE {
            let h = DamageHandler::new(Kind::Scp953 { kind: 2, rotation: 0 }, KILL, sim.footprint.clone());
            self.deal_damage(srv, victim, h);
        }
        if let Some(i) = self.movement.den.simulators.iter().position(|s| s.serial == serial) {
            self.set_fate(srv, i, fate::ABANDONED);
        }
    }
    /// Scp953GrapplePhysicsSimulator.ServerOnRagdollCreated.
    pub(crate) fn fox_ragdoll(&mut self, srv: &mut Server, id: u32, human: bool, serial: u16) {
        for i in 0..self.movement.den.simulators.len() {
            let sim = &mut self.movement.den.simulators[i];
            if !sim.dragged() {
                continue;
            }
            if sim.attacker == id {
                self.fox_died(srv, i);
                break;
            }
            if sim.fate == fate::DRAGGED_ALIVE && sim.victim == id {
                if human {
                    sim.ragdoll = serial;
                    self.set_fate(srv, i, fate::DRAGGED_DEAD);
                }
                break;
            }
        }
    }
    /// Whether a landed grapple still waits for Scp953GrappleHandler.OnDecisionMade.
    pub(super) fn grapple_undecided(&self, id: u32) -> bool {
        self.movement.foxes.get(&id).is_some_and(|f| f.decision == 0)
    }
    /// The Decision parameter of the victim's Animator.
    pub(super) fn grapple_decision(&self, id: u32) -> u8 {
        self.movement.foxes.get(&id).map_or(0, |f| f.decision)
    }
    /// The simulators that hold or held a body, with its ragdoll serial.
    pub(crate) fn grapples(&self) -> Vec<(usize, u16, crate::death::ragdolls::Grapple)> {
        use crate::death::ragdolls::Grapple;
        let sims = self.movement.den.simulators.iter().enumerate();
        sims.filter(|(_, s)| s.ragdoll != 0 && s.physics.is_some())
            .map(|(i, s)| match s.fate {
                fate::DISGUISED => (i, s.ragdoll, Grapple::Disguised),
                fate::ABANDONED => (i, s.ragdoll, Grapple::Abandoned),
                _ => (i, s.ragdoll, Grapple::Dragged),
            })
        .collect()
    }
    /// UpdateDragging and ServerTrackPosition of every simulator.
    pub(super) fn update_simulators(&mut self, srv: &mut Server) {
        for i in 0..self.movement.den.simulators.len() {
            let sim = &self.movement.den.simulators[i];
            if !sim.dragged() {
                continue;
            }
            let (attacker, victim) = (sim.attacker, sim.victim);
            if !self.current_role(attacker).is_some_and(|r| r.role == Role::Scp953) {
                self.fox_died(srv, i);
                continue;
            }
            let alive = sim.fate == fate::DRAGGED_ALIVE;
            let (Some(position), true) = (srv.identity(attacker).map(|i| i.position), alive) else {
                continue;
            };
            if let (Some(m), Some(identity)) = (self.movement.motors.get_mut(&victim), srv.identity_mut(victim)) {
                identity.position = position;
                let yaw = m.yaw(&self.layout);
                if let Some(point) = self.layout.relative(position, yaw) {
                    m.reported = point;
                }
            }
        }
    }
    /// Scp953GrapplePhysicsSynchronizer.OnPlayerAdded.
    pub(crate) fn sync_simulators(&self, srv: &mut Server, conn: ConnId) {
        let sims = &self.movement.den.simulators;
        let mut w = NetworkWriter::new();
        w.write_u16(const { message_id(JOIN_MESSAGE) });
        w.write_u16(sims.len() as u16);
        for sim in sims {
            w.write_u16(sim.serial);
            w.write_u8(sim.fate);
            // SpawnData stores SyncSerial as the ragdoll serial.
            match sim.fate {
                fate::DISGUISED | fate::ABANDONED => w.write_u16(sim.serial),
                fate::DRAGGED_DEAD => {
                    w.write_u32(sim.attacker);
                    w.write_u16(sim.serial);
                }
                _ => {
                    w.write_u32(sim.attacker);
                    w.write_u32(sim.victim);
                }
            }
        }
        srv.send_bytes(conn, w.as_slice(), RELIABLE);
    }

    /// OnAnyPlayerDamaged of Scp953EssenceController (own damage),
    /// Scp953DisguiseExpirationModule and Scp953KillAssistTracker.
    pub(crate) fn foxes_damaged(&mut self, srv: &mut Server, victim: u32, h: &DamageHandler) {
        if self.movement.foxes.is_empty() {
            return;
        }
        let now = srv.local_time();
        if let Some(f) = self.movement.foxes.get_mut(&victim) {
            if !f.target_disguised() {
                f.drain_until = now + DECAY_COOLDOWN;
            } else if !matches!(h.kind, Kind::Universal(_)) {
                self.stats_mut(victim).add(StatId::Essence, h.damage * DAMAGE_CONVERSION, now);
            }
        }
        let pocket = matches!(&h.kind, Kind::Universal(t) if *t == translations::POCKET_DECAY);
        for (&id, f) in &mut self.movement.foxes {
            f.recent.retain(|(_, t)| now - t <= ASSIST_DURATION);
            let recent = f.recent.iter().any(|(v, _)| *v == victim);
            let slash = matches!(h.kind, Kind::Scp953 { kind: 1, .. })
                && h.attacker.hub == Some(id)
                && !h.friendly_fire;
            if slash || (recent && pocket) {
                f.recent.retain(|(v, _)| *v != victim);
                f.recent.push((victim, now));
            }
        }
        self.foxes_track(victim, h);
        self.fox_voice_damaged(srv, victim, h);
    }
    /// Scp953DisguiseExpirationModule.OnAnyDamaged.
    fn foxes_track(&mut self, victim: u32, h: &DamageHandler) {
        let Some(attacker) = h.attacker.hub.filter(|_| h.kind.has_attacker()) else {
            return;
        };
        let role = |w: &Self, hub: u32| w.current_role(hub).map(|r| r.role);
        let (attacker_role, victim_role) = (role(self, attacker), role(self, victim));
        if let Some(f) = self.movement.foxes.get_mut(&victim).filter(|f| f.last_damaged.is_none()) {
            f.last_damaged = attacker_role;
        } else if let Some(f) = self.movement.foxes.get_mut(&attacker) {
            f.last_damaged = victim_role;
        }
    }
    /// OnAnyPlayerDied of the expiration module and the kill assist tracker.
    pub(crate) fn foxes_player_died(&mut self, srv: &mut Server, victim: u32, h: &DamageHandler) {
        if self.movement.foxes.is_empty() {
            return;
        }
        self.foxes_track(victim, h);
        self.foxes_kill_line(srv, victim, h);
        let now = srv.local_time();
        if !self.killed_by_scp(srv, victim, h) || self.effect(victim, HEXED) == 0 {
            return;
        }
        let foxes: Vec<u32> = self
            .movement
            .foxes
            .iter()
            .filter(|(_, f)| f.recent.iter().any(|&(v, t)| v == victim && now - t <= ASSIST_DURATION))
            .map(|(&id, _)| id)
            .collect();
        for id in foxes {
            let stats = self.stats_mut(id);
            stats.add(StatId::Essence, ASSIST_ESSENCE, now);
            stats.add(StatId::HumeShield, ASSIST_HUME, now);
        }
    }

    /// IsHunting.TargetState and TargetStateNormalized, then the pounce state
    /// and charge.
    pub(super) fn fox_pose(&self, id: u32) -> Option<(bool, f32, u8, f32)> {
        let f = self.movement.foxes.get(&id)?;
        let time = if f.hunt.target { HUNT_ON } else { HUNT_OFF };
        let progress = (f.hunt.progress / time).clamp(0., 1.);
        let blend = if f.hunt.target { progress } else { 1. - progress };
        Some((f.hunt.target, blend, f.state as u8, (f.pounce_held / CHARGE_TIME).clamp(0., 1.)))
    }
    /// Whether the fox model hunts, and how far walls push it along its facing.
    pub(super) fn fox_model(&self, id: u32) -> (bool, f32) {
        let fox = self.movement.foxes.get(&id);
        fox.map_or((false, 0.), |f| (f.hunt.target, f.wall_offset))
    }

    /// AntiWallclipSubcontroller.RecalculateOffsets, only on the fox model.
    pub(super) fn update_fox_model(&mut self, srv: &Server, id: u32, dt: f32) {
        const RADIUS: f32 = 0.22;
        const FORWARD: f32 = 0.4;
        const BACK: f32 = 0.75;
        let disguised = self.current_role(id).is_none_or(|r| r.disguise.is_some());
        let (Some(motor), Some(at)) = (self.movement.motors.get(&id), srv.identity(id).map(|i| i.position)) else {
            return;
        };
        let yaw = motor.yaw(&self.layout).to_radians();
        let facing = Vector::new(yaw.sin(), 0., yaw.cos());
        let clipping = |direction: Vector<f32>, max: f32| {
            let motion = direction * (FORWARD + BACK);
            let hit = self.layout.scene.sphere_cast(at, RADIUS, motion, geometry::MOVEMENT as u32);
            // Physics.SphereCast skips colliders that overlap the start.
            hit.filter(|h| h.distance > 0.).map_or(-(FORWARD + BACK), |h| max - h.distance)
        };
        let target = if disguised {
            0.
        } else {
            let (front, back) = (clipping(facing, FORWARD), clipping(-facing, BACK));
            // Mathf.Clamp tests the minimum first.
            if front + back >= 0. {
                (back - front) * 0.5
            } else if back > 0. {
                back
            } else {
                0_f32.min(-front)
            }
        };
        let step = motor.speed() * dt;
        if let Some(f) = self.movement.foxes.get_mut(&id) {
            f.wall_offset += (target - f.wall_offset).clamp(-step, step);
        }
    }

    /// Every subroutine's Update, in prefab order, and Scp953MovementModule.Update.
    pub(super) fn tick_953(&mut self, srv: &mut Server, id: u32, dt: f32, ids: &[u32]) {
        let now = srv.local_time();
        let grounded = self.movement.motors.get(&id).is_some_and(|m| m.grounded);
        let Some(f) = self.movement.foxes.get_mut(&id) else {
            return;
        };
        f.transition = (f.transition - dt).max(0.);
        let hexes = f.hunt.update(dt) && f.hunt.target;
        if hexes {
            self.hunt_effects(srv, id);
        }
        self.tick_bewitch(srv, id, dt);

        // Scp953PounceAbility.Update.
        let f = self.movement.foxes.get_mut(&id).unwrap();
        // Scp953PounceAbility.ClientWriteCmd can be followed by a key
        // release in the same server tick as the predicted launch. Preserve
        // an already charged request for this motor step only.
        if f.pounce_key {
            f.pounce_held += dt;
        } else if !(f.pounce_requested && grounded && f.state == PounceState::Charging
            && f.pounce_held >= CHARGE_TIME - TOLERANCE)
        {
            f.pounce_held = 0.;
        }
        let ready = f.state == PounceState::Charging && f.pounce_held >= CHARGE_TIME - TOLERANCE;
        if !ready || !grounded {
            f.pounce_requested = false;
        }
        match f.state {
            PounceState::None if f.pounce_held > 0. => self.set_pounce(srv, id, PounceState::Charging),
            PounceState::Charging if f.pounce_held <= 0. => self.set_pounce(srv, id, PounceState::None),
            PounceState::LandMiss | PounceState::LandHitRegular => {
                f.recovery.trigger(now, RECOVERY_TIME);
                self.set_pounce(srv, id, PounceState::None);
            }
            _ => {}
        }
        self.tick_grapple(srv, id, dt);
        self.tick_essence(srv, id, dt, ids);

        // Scp953DisguiseController.Update.
        if let Some(form) = self.movement.foxes[&id].queued {
            if self.validate_disguise(srv, id, true) {
                self.set_disguise(srv, id, form);
                let f = self.movement.foxes.get_mut(&id).unwrap();
                f.queued = None;
                f.identity = None;
            }
            self.movement.foxes.get_mut(&id).unwrap().prevent = false;
        }
        let f = self.movement.foxes.get_mut(&id).unwrap();
        if std::mem::take(&mut f.polymorphic_dirty) {
            self.sync_polymorphic(srv, id, 0);
        }
        if std::mem::take(&mut self.movement.foxes.get_mut(&id).unwrap().unlocks_dirty) {
            self.sync_953(srv, id, REGISTRY, Recipients::Owner);
        }
        self.expire_essence(srv, id);
        let f = &self.movement.foxes[&id];
        if f.menu_open && f.menu_stale.is_ready(now) {
            self.sync_fox_menu(srv, id);
        }
        self.drive_fox(id, now, dt);
        self.tick_fox_voice(srv, id, dt, ids);
    }

    /// Scp953BewitchAbility.CurErrorCode == None.
    fn can_bewitch(&self, id: u32, now: f64) -> bool {
        let f = &self.movement.foxes[&id];
        f.bewitch_cooldown.is_ready(now)
            && f.fully_disguised()
            && self.stats(id).is_some_and(|s| s.cur(StatId::Essence) >= BEWITCH_REQUIREMENT)
    }
    fn tick_bewitch(&mut self, srv: &mut Server, id: u32, dt: f32) {
        let can = self.can_bewitch(id, srv.local_time());
        let f = self.movement.foxes.get_mut(&id).unwrap();
        f.bewitch_held = if can && f.bewitch_key { f.bewitch_held + dt } else { 0. };
        if can && f.bewitch_held >= BEWITCH_TIME - TOLERANCE {
            self.activate_bewitch(srv, id);
        }
    }

    /// Scp953EssenceController.Update.
    fn tick_essence(&mut self, srv: &mut Server, id: u32, dt: f32, ids: &[u32]) {
        let now = srv.local_time();
        if self.movement.den.infinite_essence {
            let stats = self.stats_mut(id);
            let max = stats.max(StatId::Essence);
            stats.set(StatId::Essence, max, now);
            return;
        }
        let f = self.movement.foxes.get_mut(&id).unwrap();
        if f.check > 0. {
            f.check -= dt;
        } else {
            f.check = 1.;
            self.fox_surroundings(srv, id, ids);
        }
        let allowed = self.essence_regen_allowed(id);
        let f = &self.movement.foxes[&id];
        let settings = if f.alone { &ALONE_REGEN } else { &NORMAL_REGEN };
        let Some(stats) = self.stats(id) else {
            return;
        };
        let (mut cur, max) = (stats.cur(StatId::Essence), stats.max(StatId::Essence));
        let mut idle = stats.essence_time_since_regen(now);
        if allowed {
            let mut amount = f.bonus * dt;
            if settings.cap > cur {
                amount += (settings.cap - cur).min(settings.passive * dt);
            }
            let amount = amount.min(settings.max * dt);
            if amount > 0. {
                idle = 0.;
            }
            let stats = self.stats_mut(id);
            stats.add(StatId::Essence, amount, now);
            cur = stats.cur(StatId::Essence);
        }
        let f = &self.movement.foxes[&id];
        if f.drain_until > now {
            return;
        }
        let decay = if f.target_disguised() {
            if idle < IDLE_THRESHOLD {
                return;
            }
            (cur - settings.cap).min(IDLE_DECAY * dt)
        } else {
            if f.state == PounceState::LandGrapple || f.hunt.in_progress() {
                return;
            }
            let mut rate = if f.hunt.current { HUNTING_DECAY } else { REVEALED_DECAY };
            if f.alone && (cur - rate) / max < LAST_STANDING_CAP {
                rate = cur - max * LAST_STANDING_CAP;
            }
            rate * dt
        };
        if decay > 0. {
            self.stats_mut(id).add(StatId::Essence, -decay, now);
        }
    }
    /// Scp953EssenceController.UpdateRangeCalculations.
    fn fox_surroundings(&mut self, srv: &mut Server, id: u32, ids: &[u32]) {
        let Some(at) = srv.identity(id).map(|i| Vector::from(i.position)) else {
            return;
        };
        let (mut alone, mut armed, mut unarmed) = (true, 0., 0.);
        for &hub in ids {
            let Some(role) = self.current_role(hub).map(|r| r.role).filter(|_| hub != id) else {
                continue;
            };
            alone &= role.team() != Team::Scps;
            let near = srv
                .identity(hub)
                .is_some_and(|i| (Vector::from(i.position) - at).norm_squared() <= DETECTION_SQR);
            if role.is_human() && near && self.movement.active(hub) {
                // ItemFlags.Lethal.
                let lethal = self.inventory(hub).is_some_and(|inv| {
                    inv.items
                        .iter()
                        .any(|(_, i)| crate::inventory::template(i.kind).is_some_and(|t| t.flags & 1 != 0))
                });
                if lethal {
                    armed += 1.;
                } else {
                    unarmed += 1.;
                }
            }
        }
        self.set_alone(srv, id, alone);
        let settings = if alone { &ALONE_REGEN } else { &NORMAL_REGEN };
        self.movement.foxes.get_mut(&id).unwrap().bonus = settings.unarmed * unarmed + settings.armed * armed;
    }
    /// Scp953DisguiseExpirationModule.Update.
    fn expire_essence(&mut self, srv: &mut Server, id: u32) {
        let f = &self.movement.foxes[&id];
        if f.alone
            || f.target_disguised()
            || self.stats(id).is_none_or(|s| s.cur(StatId::Essence) > 0.)
            || !self.validate_disguise(srv, id, true)
        {
            return;
        }
        let f = &self.movement.foxes[&id];
        // Once queued, the next Update applies it.
        if f.queued.is_some() {
            return;
        }
        let form = f
            .last_damaged
            .and_then(|role| FORMS.iter().position(|&x| x == role))
            .filter(|&form| self.disguise_available(form))
            .or(f.previous)
            .unwrap_or_else(|| random_form(|i| i != REVEAL && self.disguise_available(i)));
        self.apply_disguise(id, form, None);
    }

    /// Scp953MovementModule.Update and the inputs of Scp953Motor.
    fn drive_fox(&mut self, id: u32, now: f64, dt: f32) {
        let bewitching = self.can_bewitch(id, now);
        let Some(m) = self.movement.motors.get_mut(&id) else {
            return;
        };
        let f = self.movement.foxes.get_mut(&id).unwrap();
        let phase = f.fully_disguised() && FORMS[f.form] == Role::Scp106;
        let mut multiplier = 1.;
        let mut limit = f32::MAX;
        if f.transition > 0. {
            limit = TRANSITION_LIMIT;
        }
        if f.hunt.fully(true) {
            multiplier *= HUNT_SPEED;
        }
        if f.bewitch_key && bewitching {
            limit = limit.min(BEWITCH_LIMIT);
        }
        if !f.recovery.is_ready(now) {
            multiplier *= RECOVERY_SPEED;
        } else if f.pounce_key {
            multiplier *= 1. + (CHARGING_SPEED - 1.) * f.charge();
        }
        if f.boost_end > now {
            multiplier *= KILL_BOOST;
        }
        if phase {
            let step = SLOWDOWN_TRANSITION * dt;
            f.slowdown += (m.sinkhole.obstacle - f.slowdown).clamp(-step, step);
            multiplier *= 1. + (SCP106_SLOWDOWN - 1.) * f.slowdown;
        }
        let (speeds, usage) = movement_package(f.form);
        for (slot, speed) in m.speeds[1..4].iter_mut().zip(speeds) {
            *slot = (speed * multiplier).min(limit);
        }
        m.drive.usage = usage;
        m.drive.phase = phase;
        m.drive.charge = f.charge();
        m.drive.no_jump = !matches!(f.state, PounceState::None | PounceState::Triggered);
        m.drive.ready = f.state == PounceState::Charging && f.pounce_held >= CHARGE_TIME - TOLERANCE;
        m.drive.requested = f.pounce_requested;
        m.drive.triggered = f.state == PounceState::Triggered;
    }

    /// InfiniteEssenceCommand and LongerGrappleCommand.
    pub(crate) fn fox_command(&mut self, name: &str, args: &[&str]) -> Result<String, String> {
        let den = &mut self.movement.den;
        if name == "infiniteessence" {
            den.infinite_essence = !den.infinite_essence;
            let state = if den.infinite_essence { "enabled" } else { "disabled" };
            return Ok(format!("Infinite essence {state}."));
        }
        const DEFAULT: &str = "Grapple decision time restored to defaults.";
        let Some(arg) = args.first() else {
            let infinite = den.extra_time == 0.;
            den.extra_time = if infinite { 999_999. } else { 0. };
            return Ok(if infinite { "Grapple decision time is now infinite." } else { DEFAULT }.into());
        };
        let time: f32 = arg.parse().map_err(|_| "Unable to cast time argument.".to_owned())?;
        den.extra_time = time;
        Ok(if time > 0. {
            format!("Default grapple decision time is now longer by {time} seconds.")
        } else if time < 0. {
            format!("Default grapple decision time is now shorter by {} seconds.", -time)
        } else {
            DEFAULT.into()
        })
    }
}

/// RandomElement.RandomItem(predicate) over the registry.
fn random_form(eligible: impl Fn(usize) -> bool) -> usize {
    let mut rng = crate::unity_random::stream();
    let mut chosen = REVEAL;
    for (count, form) in (0..FORMS.len()).filter(|&i| eligible(i)).enumerate() {
        if rng.index(count + 1) == 0 {
            chosen = form;
        }
    }
    chosen
}

/// Scp953Utils.ValidateItemTypeForPickup: no unique, special, throwable or SCP items.
pub(crate) fn fox_item(kind: crate::inventory::ItemType) -> bool {
    crate::inventory::template(kind).is_some_and(|t| t.rarity < 2 && t.flags & 0x70 == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        damage::SPAWN_PROTECTED,
        inventory::ItemType,
        subroutines::{Received, MESSAGE},
        test_support::Lobby,
    };

    const CLASS_D: usize = 3;

    /// A revealed fox one metre in front of a human.
    pub(in crate::movement) async fn hunt(roles: &[Role]) -> (Lobby, u32, u32) {
        let mut l = Lobby::new(roles.len(), Default::default()).await;
        for (i, &role) in roles.iter().enumerate() {
            let id = l.players[i];
            l.set_role(id, role);
            l.world.server_set_effect(id, SPAWN_PROTECTED, 0);
        }
        let (a, b) = (l.players[0], l.players[1]);
        let mut at = l.server.identity(a).unwrap().position;
        for &id in &l.players.clone()[1..] {
            at[2] += 0.5;
            l.server.identity_mut(id).unwrap().position = at;
        }
        (l, a, b)
    }
    fn fox(l: &mut Lobby, id: u32) -> &mut Fox {
        l.world.movement.foxes.get_mut(&id).unwrap()
    }
    pub(in crate::movement) fn reveal(l: &mut Lobby, id: u32) {
        l.world.stats_mut(id).set(StatId::Essence, 50., 0.);
        l.world.apply_disguise(id, REVEAL, None);
        for _ in 0..2 {
            tick(l, id, 0.);
        }
        tick(l, id, 1.);
        assert!(l.world.fox_revealed(id));
    }
    pub(in crate::movement) fn tick(l: &mut Lobby, id: u32, dt: f32) {
        let ids = l.players.clone();
        l.world.tick_953(&mut l.server, id, dt, &ids);
    }
    fn command(l: &mut Lobby, id: u32, class: &str, payload: Vec<u8>) {
        let index = l.world.subroutine_index(Role::Scp953, class).unwrap();
        let msg = Received { index, target: 0, role: Role::Scp953 as i8, payload };
        l.world.process_subroutine(&mut l.server, id, msg);
    }
    pub(in crate::movement) fn frames(l: &mut Lobby, viewer: u32, class: &str) -> Vec<Vec<u8>> {
        let index = l.world.subroutine_index(Role::Scp953, class).unwrap();
        l.outgoing(viewer, MESSAGE)
            .into_iter()
            .filter(|f| f[2] == index)
            .map(|f| f[6..6 + usize::from(f[5])].to_vec())
            .collect()
    }
    fn hit(l: &Lobby, fox: u32, target: u32, kind: u8) -> Vec<u8> {
        let mut w = NetworkWriter::new();
        w.write_u8(kind);
        let at = |id| l.server.identity(id).unwrap().position;
        l.world.write_relative_position(&mut w, at(fox));
        crate::state::PlayerId(l.world.player_id(target).unwrap()).write_to(&mut w).unwrap();
        l.world.write_relative_position(&mut w, at(target));
        w.as_slice().to_vec()
    }

    #[tokio::test]
    async fn spawns_disguised_and_changes_form_for_essence() {
        let (mut l, a, b) = hunt(&[Role::Scp953, Role::ClassD]).await;
        assert!(l.world.fox_disguised(a));
        assert_eq!(l.world.stats(a).unwrap().cur(StatId::Essence), 0.);
        fox(&mut l, a).polymorphic = Default::default();
        fox(&mut l, a).form = CLASS_D;
        l.drain();
        let request = |form: i32, kind: u8| [form.to_le_bytes().as_slice(), &[kind]].concat();
        // Locked, already active, too expensive.
        for (form, error) in [(0, 4), (3, 5), (8, 1)] {
            command(&mut l, a, POLYMORPHIC, request(form, 0));
            assert_eq!(frames(&mut l, a, POLYMORPHIC)[0][0], error);
        }
        l.world.stats_mut(a).set(StatId::Essence, 60., 0.);
        command(&mut l, a, POLYMORPHIC, request(8, 0));
        assert_eq!(l.world.stats(a).unwrap().cur(StatId::Essence), 55.);
        tick(&mut l, a, 0.);
        assert_eq!(fox(&mut l, a).form, CLASS_D);
        tick(&mut l, a, 0.);
        assert_eq!(fox(&mut l, a).form, 8);
        assert_eq!(l.world.current_role(a).unwrap().disguise, Some(Role::Scientist));
        assert!(!l.world.fox_disguised(a) && !l.world.fox_revealed(a));
        // Everyone learns the form and the stolen nickname.
        let rpc = &frames(&mut l, b, DISGUISE)[0];
        assert_eq!(rpc[..6], [8, 0, 0, 0, 1, 0]);
        assert!(l.world.movement.motors[&a].speeds[2] <= TRANSITION_LIMIT);
        tick(&mut l, a, 2.);
        assert!(l.world.fox_disguised(a));
    }

    #[tokio::test]
    async fn reveals_drop_items_and_empty_essence_restores_a_disguise() {
        let (mut l, a, _) = hunt(&[Role::Scp953, Role::ClassD, Role::Scp049]).await;
        l.world.server_add_item(&mut l.server, a, ItemType::Medkit);
        reveal(&mut l, a);
        assert!(l.world.inventory(a).unwrap().items.len() == 0);
        assert_eq!(l.world.current_role(a).unwrap().disguise, None);
        assert_eq!(l.world.movement.motors[&a].speeds[1..4], [0., 5.2, 0.]);
        l.world.stats_mut(a).set(StatId::Essence, 3., 0.);
        tick(&mut l, a, 0.5);
        assert_eq!(l.world.stats(a).unwrap().cur(StatId::Essence), 1.5);
        fox(&mut l, a).last_damaged = Some(Role::ClassD);
        for _ in 0..4 {
            tick(&mut l, a, 0.5);
        }
        assert_eq!(fox(&mut l, a).form, CLASS_D);
        // Regeneration starts right away after a reveal.
        tick(&mut l, a, 2.);
        assert!(l.world.essence_regen_allowed(a));
        let before = l.world.stats(a).unwrap().cur(StatId::Essence);
        tick(&mut l, a, 1.);
        assert!(l.world.stats(a).unwrap().cur(StatId::Essence) >= before + 1.);
    }

    #[tokio::test]
    async fn hunting_hexes_and_slashes_feed_essence() {
        let (mut l, a, b) = hunt(&[Role::Scp953, Role::ClassD]).await;
        reveal(&mut l, a);
        command(&mut l, a, HUNT, vec![]);
        assert_eq!(frames(&mut l, b, HUNT)[0][0], 1);
        tick(&mut l, a, 1.1);
        assert_ne!(l.world.effect(b, HEXED), 0);
        assert!((l.world.movement.motors[&a].speeds[2] - 5.2 * HUNT_SPEED).abs() < 1e-4);
        let mut w = NetworkWriter::new();
        l.world.write_relative_position(&mut w, l.server.identity(a).unwrap().position);
        w.write_bytes(&[0, 0, 0, 127]);
        let attack = w.as_slice().to_vec();
        // No damage during the hunt.
        command(&mut l, a, SLASH, attack.clone());
        assert_eq!(l.world.stats(b).unwrap().cur(StatId::Health), 100.);
        command(&mut l, a, HUNT, vec![]);
        tick(&mut l, a, 0.6);
        fox(&mut l, a).slash = Default::default();
        l.world.stats_mut(a).set(StatId::Essence, 10., 0.);
        command(&mut l, a, SLASH, attack);
        assert_eq!(l.world.stats(b).unwrap().cur(StatId::Health), 60.);
        assert_eq!(l.world.stats(a).unwrap().cur(StatId::Essence), 15.);
        assert_eq!(fox(&mut l, a).last_damaged, Some(Role::ClassD));
        // An SCP killing the hexed victim is an assist.
        let h = DamageHandler::new(Kind::Scp1507, KILL, l.world.footprint(a));
        l.world.deal_damage(&mut l.server, b, h);
        assert_eq!(l.world.stats(a).unwrap().cur(StatId::Essence), 30.);
    }

    #[tokio::test]
    async fn a_wall_pushes_the_fox_model_backwards() {
        let (mut l, a, _) = hunt(&[Role::Scp953, Role::ClassD]).await;
        reveal(&mut l, a);
        let at = Vector::new(0., 500., 0.);
        l.server.identity_mut(a).unwrap().position = at.into();
        let offset = |l: &mut Lobby| {
            (0..40).for_each(|_| l.world.update_fox_model(&l.server, a, 0.05));
            l.world.fox_model(a).1
        };
        // In the open, both casts miss.
        assert_eq!(offset(&mut l), 0.);
        let yaw = l.world.movement.motors[&a].yaw(&l.world.layout).to_radians();
        let wall = at + Vector::new(yaw.sin(), 0., yaw.cos()) * 0.5;
        let scene = &mut l.world.layout.scene;
        scene.colliders.insert(
            rapier3d::prelude::ColliderBuilder::cuboid(2., 2., 0.1)
                .position(rapier3d::prelude::Isometry::new(wall, Vector::y() * yaw))
                .user_data(geometry::MOVEMENT),
        );
        scene.queries.update(&scene.colliders);
        // The wall face is 0.4 m away, so the 0.22 m sphere travels 0.18 m.
        assert!((offset(&mut l) + 0.22).abs() < 0.02, "{}", l.world.fox_model(a).1);
    }

    #[tokio::test]
    async fn bewitch_reveals_and_marks_nearby_enemies() {
        let (mut l, a, b) = hunt(&[Role::Scp953, Role::ClassD]).await;
        command(&mut l, a, BEWITCH, vec![1]);
        tick(&mut l, a, 3.);
        assert_eq!(l.world.effect(b, HEXED), 0);
        l.world.stats_mut(a).set(StatId::Essence, 80., 0.);
        l.drain();
        tick(&mut l, a, 1.);
        assert!((l.world.movement.motors[&a].speeds[2] - 3.9f32.min(BEWITCH_LIMIT)).abs() < 1e-4);
        tick(&mut l, a, 0.95);
        assert_ne!(l.world.effect(b, HEXED), 0);
        assert_ne!(l.world.effect(b, FLASHED), 0);
        let sent = frames(&mut l, b, BEWITCH);
        assert_eq!((sent[0][0], &sent[1][..]), (0, &[1][..]));
        tick(&mut l, a, 0.);
        assert_eq!(fox(&mut l, a).form, REVEAL);
    }

    #[tokio::test]
    async fn charged_pounce_survives_release_before_motor_tick() {
        let (mut l, a, _) = hunt(&[Role::Scp953, Role::ClassD]).await;
        reveal(&mut l, a);
        command(&mut l, a, POUNCE, vec![1, 0]);
        tick(&mut l, a, CHARGE_TIME);
        command(&mut l, a, POUNCE, vec![1, 1]);
        command(&mut l, a, POUNCE, vec![0, 0]);
        let start = l.server.identity(a).unwrap().position;
        l.world.update_movement(&mut l.server, 1. / 60.);
        assert_eq!(fox(&mut l, a).state, PounceState::Triggered);
        assert!(l.server.identity(a).unwrap().position[1] > start[1]);
        assert!(!l.world.movement.motors[&a].grounded);
        assert!(!fox(&mut l, a).pounce_requested);
    }

    #[tokio::test]
    async fn pounces_damage_or_grapple_hexed_humans() {
        let (mut l, a, b) = hunt(&[Role::Scp953, Role::ClassD]).await;
        reveal(&mut l, a);
        l.world.stats_mut(a).set(StatId::Essence, 50., 0.);
        command(&mut l, a, POUNCE, vec![1, 0]);
        tick(&mut l, a, 1.45);
        // The serial for the predicted simulator precedes the jump.
        assert_eq!(fox(&mut l, a).state, PounceState::Charging);
        assert_eq!(frames(&mut l, a, GRAPPLE), [vec![request::NEXT_SERIAL, 1, 0]]);
        assert!(l.world.movement.motors[&a].drive.ready);
        l.world.movement.motors.get_mut(&a).unwrap().drive.fired = true;
        l.world.fox_moved(&mut l.server, a);
        assert_eq!(fox(&mut l, a).state, PounceState::Triggered);
        // Without the hex the grapple falls back to a regular hit.
        let msg = hit(&l, a, b, request::HIT_GRAPPLE);
        command(&mut l, a, GRAPPLE, msg.clone());
        assert_eq!(frames(&mut l, a, GRAPPLE), [vec![request::FAIL]]);
        assert_eq!(l.world.stats(b).unwrap().cur(StatId::Health), 40.);
        assert_eq!(fox(&mut l, a).state, PounceState::LandHitRegular);

        l.world.set_timed_effect(b, HEXED, 1, 12.);
        l.world.server_add_item(&mut l.server, b, ItemType::Medkit);
        fox(&mut l, a).state = PounceState::Triggered;
        l.drain();
        command(&mut l, a, GRAPPLE, msg);
        let reply = &frames(&mut l, a, GRAPPLE)[0];
        assert_eq!((reply[0], reply[1]), (request::HIT_GRAPPLE, 2));
        assert_eq!(fox(&mut l, a).state, PounceState::LandGrapple);
        assert!(l.world.inventory(b).unwrap().items.len() == 0);
        assert_ne!(l.world.effect(b, super::super::MovementEffect::Grappled as usize), 0);
        // The victim follows the fox.
        l.server.identity_mut(a).unwrap().position[0] += 1.;
        l.world.update_simulators(&mut l.server);
        let at = l.server.identity(a).unwrap().position;
        assert_eq!(l.server.identity(b).unwrap().position, at);

        command(&mut l, a, GRAPPLE, vec![request::DECISION, DECISION_DISGUISE]);
        for dt in [0., 0., 1.9] {
            tick(&mut l, a, dt);
        }
        // The pounce state holds the disguise back until the animation ends.
        assert_eq!(fox(&mut l, a).form, REVEAL);
        assert!(!l.world.is_dead(b));
        l.drain();
        tick(&mut l, a, 0.2);
        assert!(l.world.is_dead(b));
        let fates: Vec<u8> = l.outgoing(a, FATE_MESSAGE).iter().map(|f| f[4]).collect();
        assert_eq!(fates, [fate::DRAGGED_DEAD, fate::DISGUISED]);
        tick(&mut l, a, 0.);
        assert_eq!(fox(&mut l, a).form, CLASS_D);
        assert!(l.world.inventory(a).unwrap().items.iter().any(|(_, i)| i.kind == ItemType::Medkit));
    }

    #[tokio::test]
    async fn a_grappled_body_follows_the_fox_until_its_fate() {
        for (fate, left) in [(fate::ABANDONED, true), (fate::DISGUISED, false)] {
            let (mut l, a, b) = hunt(&[Role::Scp953, Role::ClassD]).await;
            reveal(&mut l, a);
            l.world.start_grapple(&mut l.server, a, b);
            let h = DamageHandler::new(Kind::Scp953 { kind: 3, rotation: 0 }, KILL, Default::default());
            l.world.deal_damage(&mut l.server, b, h);
            let net = *l.world.deaths.ragdolls.iter().find(|(_, r)| r.hub == b).unwrap().0;
            let spread = |l: &Lobby| {
                let fox = Vector::from(l.server.identity(a).unwrap().position);
                let parts = (0..11).map(|i| l.world.deaths.rigs.part(net, i).unwrap());
                parts.map(|p| (p - fox).norm()).fold(0., f32::max)
            };
            l.server.identity_mut(a).unwrap().position[0] += 5.;
            drag(&mut l, a, b, 1.);
            let before = l.world.deaths.rigs.part(net, 2).unwrap();
            assert!(spread(&l) < 2.5, "{}", spread(&l));
            // Kinematic, and every part where the victim's Animator has it.
            l.world.update_pickups(&mut l.server, 0.5);
            assert_eq!(l.world.deaths.rigs.part(net, 2).unwrap(), before);
            let sim = l.world.grapples()[0].0;
            let head = l.world.grappled_piece(sim, "head").unwrap();
            assert_eq!(head.translation.vector, before);
            l.world.set_fate(&mut l.server, 0, fate);
            l.world.update_grappled_bodies(&mut l.server);
            l.world.deaths.rigs.expire(net);
            l.world.update_grappled_bodies(&mut l.server);
            assert_eq!(l.world.deaths.ragdolls.contains_key(&net), left);
            assert!(l.world.grapples().is_empty());
            if left {
                l.world.update_pickups(&mut l.server, 0.5);
                let after = l.world.deaths.rigs.part(net, 2).unwrap();
                assert!((after - before).norm() > 0.1, "released by its kinematic pose");
            }
        }
    }
    fn drag(l: &mut Lobby, fox: u32, victim: u32, seconds: f32) {
        for _ in 0..(seconds * 60.) as usize {
            l.world.update_simulators(&mut l.server);
            l.world.update_bodies(&l.server, &[fox, victim], 1. / 60.);
            l.world.update_grapples(&l.server, 1. / 60.);
            l.world.update_grappled_bodies(&mut l.server);
        }
    }

    #[tokio::test]
    async fn a_living_victim_takes_the_grappled_pose() {
        let (mut l, a, b) = hunt(&[Role::Scp953, Role::ClassD]).await;
        reveal(&mut l, a);
        drag(&mut l, a, b, 0.2);
        let centers = |l: &Lobby| {
            let at = Vector::from(l.server.identity(b).unwrap().position);
            let posed = l.world.hitboxes(b, at).unwrap();
            (0..posed.count()).map(|i| posed.center(i)).collect::<Vec<_>>()
        };
        let standing = centers(&l);
        l.world.start_grapple(&mut l.server, a, b);
        drag(&mut l, a, b, 1.);
        let held = centers(&l);
        assert!((held[4] - standing[4]).norm() > 0.2);
        let head = l.world.grappled_piece(0, "head").unwrap().translation.vector;
        assert!((held[4] - head).norm() < 0.02, "{:?} {head:?}", held[4]);
        // The fox carries its victim in front, and holds it by the hand.
        let fox = Vector::from(l.server.identity(a).unwrap().position);
        assert!(held.iter().all(|c| (c - fox).norm() < 2.5));
        let hand = l.world.grapple_hand(a).unwrap().translation.vector;
        let own = l.world.hitboxes(a, fox).unwrap();
        let reach = (0..own.count()).map(|i| (own.center(i) - hand).norm()).fold(f32::MAX, f32::min);
        assert!(reach < 0.6, "{reach}");
    }

    #[tokio::test]
    async fn grappled_victims_die_with_the_fox() {
        let (mut l, a, b) = hunt(&[Role::Scp953, Role::ClassD]).await;
        l.world.start_grapple(&mut l.server, a, b);
        l.set_role(a, Role::Spectator);
        l.world.update_simulators(&mut l.server);
        assert!(l.world.is_dead(b));
        assert_eq!(l.world.movement.den.simulators[0].fate, fate::ABANDONED);
    }

    #[tokio::test]
    async fn waves_unlock_military_disguises() {
        let (mut l, a, b) = hunt(&[Role::Scp953, Role::NtfSergeant]).await;
        tick(&mut l, a, 0.);
        assert_eq!(frames(&mut l, a, REGISTRY), [vec![0]]);
        l.world.unlock_disguises(&[b]);
        tick(&mut l, a, 0.);
        assert_eq!(frames(&mut l, a, REGISTRY), [vec![0b10_0000]]);
        assert!(l.world.disguise_available(7) && !l.world.disguise_available(5));
        command(&mut l, a, MENU, vec![1]);
        let menu = &frames(&mut l, a, MENU)[0];
        assert_eq!(menu.len(), 16);
        assert_eq!(i32::from(menu[7]), l.world.player_id(b).unwrap());
    }

    #[test]
    fn pounce_curves_match_the_prefab() {
        assert_eq!(pounce_speeds(-40.), (15., 4.5));
        assert_eq!(pounce_speeds(88.), (18., 6.));
        assert!((pounce_speeds(-1.5).1 - 5.25).abs() < 0.01);
    }

    #[tokio::test]
    async fn commands_change_the_decision_time() {
        let (mut l, a, _) = hunt(&[Role::Scp953, Role::ClassD]).await;
        let w = &mut l.world;
        assert_eq!(w.fox_command("longergrapple", &[]).unwrap(), "Grapple decision time is now infinite.");
        assert_eq!(w.fox_command("longergrapple", &["-2.5"]).unwrap(),
            "Default grapple decision time is now shorter by 2.5 seconds.");
        assert!(w.fox_command("longergrapple", &["x"]).is_err());
        assert_eq!(w.fox_command("infiniteessence", &[]).unwrap(), "Infinite essence enabled.");
        tick(&mut l, a, 0.);
        let stats = l.world.stats(a).unwrap();
        assert_eq!(stats.cur(StatId::Essence), stats.max(StatId::Essence));
    }
}
