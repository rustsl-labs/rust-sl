//! Server behaviour of the status effects SCP items apply: SCP-207 and
//! Anti-SCP-207 (CokeBase), SCP-1853 with its danger stacks, Poisoned and
//! Severed Hands. Effect state lives in the PlayerEffectsController SyncList;
//! Enabled/Disabled hooks run when the next update sees the intensity change.
use crate::HashMap;
use super::World;
use crate::{
    damage::{translations, DamageHandler, Kind},
    roles::{RoleTypeId as Role, Team},
    state::PlayerEffectsController,
    stats::StatId,
};
use rapier3d::prelude::Vector;
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, rpc::function_hash, NetworkWriter};

/// PlayerEffectsController indices (player prefab 6898, holiday effects excluded).
#[allow(dead_code)]
pub(crate) mod index {
    pub const SCP1853: usize = 0;
    pub const AMNESIA_VISION: usize = 1;
    pub const AMNESIA_ITEMS: usize = 2;
    pub const ASPHYXIATED: usize = 3;
    pub const SCP1344: usize = 4;
    pub const SCP1344_DETECTED: usize = 5;
    pub const BLEEDING: usize = 6;
    pub const BLURRED: usize = 7;
    pub const BURNED: usize = 8;
    pub const CONCUSSED: usize = 9;
    pub const CORRODING: usize = 10;
    pub const POCKET_CORRODING: usize = 11;
    pub const DEAFENED: usize = 12;
    pub const DECONTAMINATING: usize = 13;
    pub const DISABLED: usize = 14;
    pub const EXHAUSTED: usize = 16;
    pub const FLASHED: usize = 17;
    pub const HEMORRHAGE: usize = 18;
    pub const HYPOTHERMIA: usize = 19;
    pub const INVIGORATED: usize = 20;
    pub const POISONED: usize = 21;
    pub const SCP207: usize = 22;
    pub const INVISIBLE: usize = 23;
    pub const SEVERED_HANDS: usize = 26;
    pub const RAINBOW_TASTE: usize = 27;
    pub const BODYSHOT_REDUCTION: usize = 28;
    pub const DAMAGE_REDUCTION: usize = 29;
    pub const MOVEMENT_BOOST: usize = 30;
    pub const VITALITY: usize = 31;
    pub const TRAUMATIZED: usize = 32;
    pub const CARDIAC_ARREST: usize = 33;
    pub const SPAWN_PROTECTED: usize = 35;
    pub const GHOSTLY: usize = 39;
    pub const SLOWNESS: usize = 42;
    pub const BLINDNESS: usize = 43;
    pub const SEVERED_EYES: usize = 44;
    pub const PIT_DEATH: usize = 45;
    pub const SCP1576: usize = 46;
    pub const LIGHTWEIGHT: usize = 48;
    pub const SCP1509_RESURRECTED: usize = 50;
    pub const NIGHT_VISION: usize = 51;
    pub const FOCUSED_VISION: usize = 52;
    pub const ANOMALOUS_REGENERATION: usize = 53;
    pub const ANOMALOUS_TARGET: usize = 54;
    pub const HEXED: usize = 56;
    pub const BARBED_WIRE: usize = 58;
    pub const ANTI_SCP207: usize = 59;
    // IHolidayEffect components (state.rs HOLIDAY_EFFECTS).
    pub const MARSHMALLOW: usize = 61;
    pub const BECOMING_FLAMINGO: usize = 62;
    pub const SCP559: usize = 63;
    pub const SCP956_TARGET: usize = 64;
    pub const SNOWED: usize = 65;
    pub const SUGAR_RUSH: usize = 66;
    pub const SPICY: usize = 67;
    pub const PRISMATIC: usize = 68;
    pub const METAL: usize = 69;
    pub const SUGAR_HIGH: usize = 70;
    pub const SUGAR_CRAVE: usize = 71;
    pub const ORANGE_CANDY: usize = 72;
    pub const ORANGE_WITNESS: usize = 73;
    pub const TRAUMATIZED_BY_EVIL: usize = 74;
    pub const WHITE_CANDY: usize = 75;
    pub const SLOW_METABOLISM: usize = 76;
    pub const TEMPORARY_BYPASS: usize = 77;
}
use index::*;

const PULSE_RPC: &str =
    "System.Void PlayerEffectsController::TargetRpcReceivePulse(Mirror.NetworkConnection,System.Byte)";
const BREAK: &str = "CustomPlayerEffects.AntiScp207+BreakMessage";
/// AmnesiaItems prefab (player 6898): _blockedUsableItems and _blockDelay.
const AMNESIA_BLOCKED: [super::ItemType; 5] = {
    use super::ItemType::*;
    [Medkit, SCP500, SCP207, Adrenaline, Painkillers]
};
const AMNESIA_BLOCK_DELAY: f64 = 3.;
/// ExplosionType.Cola.
const COLA: u8 = 3;
/// CokeBase.ConflictExplosionDelay.
const EXPLOSION_DELAY: f32 = 0.3;
/// TickingEffectBase.TimeBetweenTicks from the player prefab.
const TICKING: [(usize, f32); 15] = [
    (SCP1853, 1.),
    (ASPHYXIATED, 0.5),
    (BLEEDING, 5.),
    (DECONTAMINATING, 1.),
    (HEMORRHAGE, 0.5),
    (POISONED, 5.),
    (SCP207, 1.),
    (SEVERED_HANDS, 1.),
    (SEVERED_EYES, 1.),
    (BARBED_WIRE, 1.),
    (ANTI_SCP207, 1.),
    (SPICY, 0.25),
    (PRISMATIC, 1.),
    (SUGAR_HIGH, 1.),
    (SLOW_METABOLISM, 0.1),
];
/// The effects with Enabled/Disabled hooks, in PlayerEffectsController order.
const HOOKED: [usize; 32] = [
    SCP1853, AMNESIA_ITEMS, ASPHYXIATED, SCP1344, BLEEDING, CORRODING, DECONTAMINATING, EXHAUSTED, HEMORRHAGE, POISONED,
    SCP207, INVISIBLE, SEVERED_HANDS, TRAUMATIZED, CARDIAC_ARREST, SEVERED_EYES, SCP1509_RESURRECTED,
    ANOMALOUS_REGENERATION, HEXED, BARBED_WIRE, ANTI_SCP207, MARSHMALLOW, SCP956_TARGET, SUGAR_RUSH, SPICY, PRISMATIC,
    METAL, SUGAR_HIGH, SUGAR_CRAVE, ORANGE_CANDY, WHITE_CANDY, SLOW_METABOLISM,
];
/// Scp1509Resurrected.DamageImmunityTime.
const RESURRECTED_IMMUNITY: f64 = 3.;
/// Scp207Stack.DamageAmount and AntiScp207Stack.HealAmount (player prefab).
const SCP207_DAMAGE: [f32; 4] = [1., 1.5, 2.5, 4.];
const ANTI_HEAL: [f32; 3] = [1., 2.5, 5.];
/// SeveredHands._tickDamage.
const SEVERED_DAMAGE: f32 = 10.;
/// SeveredEyes._damagePerTick.
const SEVERED_EYES_DAMAGE: f32 = 10.;
/// Bleeding.minDamage, maxDamage and multPerTick.
const BLEEDING_DAMAGE: (f32, f32, f32) = (2., 20., 0.5);
/// Hemorrhage.damagePerTick, while sprinting.
const HEMORRHAGE_DAMAGE: f32 = 1.;
/// Asphyxiated.staminaDrainPerTick, in percent, and healthDrainPerTick.
const ASPHYXIATED_DRAIN: (f32, f32) = (5., 2.);
/// ItemFlags.Lethal.
const ITEM_LETHAL: u64 = 1;
/// DangerStackBase.Duration: an inactive danger keeps counting this long.
const DANGER_LINGER: f64 = 20.;

/// EncounterDangerBase of ScpEncounter, ZombieEncounter and ArmedEnemy:
/// DangerPerEncounter and DangerPerAdditionalEncounter.
const ENCOUNTERS: [(&str, f32, f32); 3] =
    [("ScpEncounterDanger", 1., 0.5), ("ZombieEncounterDanger", 0.25, 0.25), ("ArmedEnemyDanger", 1., 0.25)];
/// The DangerValue of Warhead, CardiacArrest, RageTarget and Corroding.
const SIMPLE_DANGERS: [(&str, f32); 4] =
    [("WarheadDanger", 1.), ("CardiacArrestDanger", 2.), ("RageTargetDanger", 2.), ("CorrodingDanger", 1.)];

/// DangerStackBase: active, or deactivated less than Duration seconds ago.
#[derive(Default, Clone, Copy)]
struct Danger {
    active: bool,
    since: Option<f64>,
}
impl Danger {
    fn set(&mut self, active: bool, now: f64) {
        if active != self.active {
            self.active = active;
            if !active {
                self.since = Some(now);
            }
        }
    }
    fn is_active(&self, now: f64) -> bool {
        self.active || self.since.is_some_and(|t| now - t <= DANGER_LINGER)
    }
}

/// Scp1853.Dangers.
#[derive(Default)]
struct Dangers {
    simple: [Danger; 4],
    /// PlayerDamagedDanger.ChildDangers: value and start.
    damaged: Vec<(f32, f64)>,
    leftover: f32,
    /// EncounterDangerBase.ChildDangers: hub, value and last sighting.
    encounters: [Vec<(u32, f32, f64)>; 3],
}
impl Dangers {
    /// PlayerDamagedDanger.UpdateState.
    fn damage(&mut self, dealt: f32, now: f64) {
        let stacks = ((dealt + self.leftover) / 10.).floor() * 0.25;
        let rest = dealt % 10.;
        if rest + self.leftover >= 10. {
            self.leftover = 0.;
        }
        self.leftover += rest;
        if stacks >= 0.25 {
            self.damaged.push((stacks, now));
        }
    }
    /// EncounterDangerBase: restart a known encounter or register a new one.
    fn encounter(&mut self, kind: usize, hub: u32, now: f64) {
        let children = &mut self.encounters[kind];
        if let Some(known) = children.iter_mut().find(|c| c.0 == hub) {
            known.2 = now;
        } else {
            let (_, first, next) = ENCOUNTERS[kind];
            children.push((hub, if children.is_empty() { first } else { next }, now));
        }
    }
    fn expire(&mut self, now: f64) {
        self.damaged.retain(|c| now - c.1 <= DANGER_LINGER);
        for children in &mut self.encounters {
            children.retain(|c| now - c.2 <= DANGER_LINGER);
        }
    }
    /// The active dangers: type name, DangerValue and seconds left.
    fn active(&self, now: f64) -> impl Iterator<Item = (&'static str, f32, i32)> + '_ {
        let full = DANGER_LINGER as i32;
        let simple = self.simple.iter().zip(SIMPLE_DANGERS).filter(move |(d, _)| d.is_active(now));
        let simple = simple.map(move |(d, (name, value))| {
            (name, value, d.since.map_or(full, |t| (DANGER_LINGER - (now - t)) as i32))
        });
        let damaged = (!self.damaged.is_empty())
            .then(|| ("PlayerDamagedDanger", self.damaged.iter().map(|c| c.0).sum(), full));
        let encounters = self.encounters.iter().zip(ENCOUNTERS).filter(|(c, _)| !c.is_empty());
        let encounters = encounters.map(move |(c, (name, ..))| (name, c.iter().map(|c| c.1).sum(), full));
        simple.chain(damaged).chain(encounters)
    }
}

#[derive(Default)]
pub(super) struct PlayerEffects {
    prev: Vec<u8>,
    ticks: HashMap<usize, f32>,
    /// CokeBase.GoingToExplode with its timer.
    explode: HashMap<usize, f32>,
    /// Poisoned.damagePerTick.
    poison: f32,
    /// Bleeding.damagePerTick.
    bleeding: f32,
    /// Decontaminating.numberOfTicks, where nothing is being decontaminated.
    decontaminated: u32,
    /// AntiScp207._ahpProcess kill code.
    anti_ahp: Option<i32>,
    anti_last_save: Option<f64>,
    anti_modifier: bool,
    dangers: Dangers,
    /// AmnesiaItems.Enabled time (its _activeTime counts from here).
    amnesia_since: Option<f64>,
    /// Scp1509Resurrected._lastSaveTime.
    resurrected: Option<f64>,
    pub(super) holiday: super::holiday_effects::State,
}

#[derive(Default)]
pub(crate) struct ItemEffects {
    pub(super) players: HashMap<u32, PlayerEffects>,
    pub(super) ids: Vec<u32>,
    cur: Vec<u8>,
}

fn coke(index: usize) -> bool {
    matches!(index, SCP207 | ANTI_SCP207)
}

impl World {
    /// StatusEffectBase.ServerSetState without a duration.
    /// Copies spawn_protect_enabled to every PlayerEffectsController.
    pub(crate) fn refresh_protection(&mut self) {
        let protection = self.auth.config.spawn_protect_enabled;
        for id in self.hub_ids() {
            if self.get::<PlayerEffectsController>(id, 2).is_some() {
                self.edit::<PlayerEffectsController>(id, 2, 0).protection = protection;
            }
        }
    }

    pub(crate) fn server_set_effect(&mut self, id: u32, index: usize, intensity: u8) {
        if self.effect(id, index) != intensity && self.get::<PlayerEffectsController>(id, 2).is_some() {
            self.edit::<PlayerEffectsController>(id, 2, 1).change(index, intensity);
        }
    }

    /// PlayerEffectsController.ServerSendPulse: the owner and its spectators.
    pub(crate) fn send_effect_pulse(&self, srv: &mut Server, id: u32, index: usize) {
        let hash = function_hash(PULSE_RPC);
        let payload = [crate::state::effect_position(index, self.holiday) as u8];
        srv.send_target_rpc(None, id, 2, hash, &payload, RELIABLE);
        let mut spectators: Vec<u32> = self
            .deaths
            .spectating
            .iter()
            .filter(|&(_, &t)| t == id)
            .map(|(&s, _)| s)
            .collect();
        spectators.sort_unstable();
        for s in spectators {
            if let Some(session) = self.sessions.get(&s) {
                srv.send_target_rpc(Some(session.conn), id, 2, hash, &payload, RELIABLE);
            }
        }
    }

    /// CokeBase.GetMovementStateMultiplier.
    fn coke_state_multiplier(&self, id: u32, index: usize) -> f32 {
        let Some(mut state) = self.motor_state(id) else {
            return 1.;
        };
        let v = self.motor_velocity(id);
        if state == 2 && v[0] * v[0] + v[2] * v[2] == 0. {
            state = 0;
        }
        // Crouching, Sneaking, Walking, Sprinting.
        let table = if index == SCP207 { [0.1, 0.15, 0.6, 1.] } else { [1., 0.7, 0.6, 0.1] };
        table.get(usize::from(state)).copied().unwrap_or(1.)
    }

    /// UsableItemModifierEffectExtensions.GetSpeedMultiplier.
    pub(crate) fn item_speed_multiplier(&self, id: u32, kind: super::ItemType) -> f32 {
        use super::ItemType::{Adrenaline, GrenadeFlash, GrenadeHE, Medkit, Painkillers, SCP018, SCP330, SCP500};
        let mut m = 1.;
        let scp1853 = self.effect(id, SCP1853);
        if scp1853 != 0 && matches!(kind, SCP018 | SCP500 | SCP330 | GrenadeFlash | GrenadeHE | Medkit | Painkillers | Adrenaline) {
            m *= scp1853_usage_multiplier(scp1853);
        }
        if self.effect(id, ANTI_SCP207) != 0 && matches!(kind, SCP500 | SCP330 | Medkit | Painkillers | Adrenaline) {
            m *= 0.75;
        }
        if self.effect(id, METAL) != 0 && super::template(kind).is_some_and(|t| t.category == super::CATEGORY_MEDICAL) {
            m *= 0.5;
        }
        if self.effect(id, SLOW_METABOLISM) != 0 && kind == SCP330 {
            m *= 3.;
        }
        if self.amnesia_items_active(id) && AMNESIA_BLOCKED.contains(&kind) {
            m = 0.;
        }
        m
    }

    /// AmnesiaItems.ParamsActive: enabled for at least _blockDelay seconds.
    fn amnesia_items_active(&self, id: u32) -> bool {
        let now = self.inventory.usables.time;
        self.effect(id, AMNESIA_ITEMS) != 0
            && self
                .inventory
                .effects
                .players
                .get(&id)
                .and_then(|s| s.amnesia_since)
                .is_some_and(|t| now - t >= AMNESIA_BLOCK_DELAY)
    }

    /// AmnesiaItems.TryGetSpeed for a blocked usable: the server pulses the effect.
    pub(crate) fn amnesia_blocks_usable(&self, srv: &mut Server, id: u32, kind: super::ItemType) -> bool {
        let blocked = self.amnesia_items_active(id) && AMNESIA_BLOCKED.contains(&kind);
        if blocked {
            self.send_effect_pulse(srv, id, AMNESIA_ITEMS);
        }
        blocked
    }

    /// AttachmentParam.PreventReload of BarbedWire and AmnesiaItems, which pulses.
    pub(crate) fn effects_prevent_reload(&self, srv: &mut Server, id: u32) -> bool {
        let amnesia = self.amnesia_items_active(id);
        if amnesia {
            self.send_effect_pulse(srv, id, AMNESIA_ITEMS);
        }
        amnesia || self.effect(id, BARBED_WIRE) != 0
    }

    /// The IWeaponModifierPlayerEffect part of AttachmentsUtils.AttachmentsValue
    /// for ParameterMixingMode.Percent: the summed `value - 1` of every effect.
    pub(crate) fn weapon_effects(&self, id: u32, param: u8) -> f32 {
        let mut sum = 0.;
        let scp1853 = self.effect(id, SCP1853);
        if scp1853 != 0 {
            let m = scp1853_stat_multiplier(scp1853);
            // Scp1853.BaseWeaponModifiers.
            sum += match param {
                16 => (0.2 * m).min(0.4),
                5 | 8 | 9 => -0.2 * m,
                20 => 0.35 * m,
                10 => 0.2 * m,
                _ => 0.,
            };
        }
        if let Some(value) = self.hypothermia_weapon_param(id, param) {
            sum += value - 1.;
        }
        // BarbedWire.AttachmentParamToValue.
        if self.effect(id, BARBED_WIRE) != 0 && matches!(param, 7..=9) {
            sum += 1.;
        }
        // AntiScp207._weaponStatsDictionarized.
        if self.effect(id, ANTI_SCP207) != 0 {
            sum += match param {
                16 | 10 => -0.2,
                20 => -0.3,
                _ => 0.,
            };
        }
        // Scp559Effect.TryGetWeaponParam.
        if self.effect(id, SCP559) != 0 {
            sum += match param {
                20 => -0.2,
                10 => -0.3,
                5 => 0.1,
                _ => 0.,
            };
        }
        sum
    }

    /// Scp1509Resurrected.OnEffectUpdate: RevivedPlayerMaxHP and RevivedPlayerMaxAHP.
    fn resurrected_limits(&mut self, id: u32, now: f64) {
        for (stat, max) in [(StatId::Health, 100.), (StatId::Ahp, 25.)] {
            if self.stats(id).is_some_and(|s| s.max(stat) != max) {
                self.stats_mut(id).set_max(stat, max, now);
            }
        }
    }
    /// Scp1509Resurrected.IsImmunityActive.
    pub(crate) fn resurrected_immune(&self, id: u32) -> bool {
        let since = self.inventory.effects.players.get(&id).and_then(|p| p.resurrected);
        since.is_some_and(|t| t + RESURRECTED_IMMUNITY >= self.inventory.usables.time)
    }

    /// StatusEffectBase.Enabled overrides and the IConflictableEffect OnEnabled hook.
    fn effect_enabled(&mut self, srv: &mut Server, id: u32, index: usize, now: f64) {
        let state = self.inventory.effects.players.entry(id).or_default();
        if let Some(&(_, period)) = TICKING.iter().find(|t| t.0 == index) {
            state.ticks.insert(index, period);
        }
        match index {
            SCP207 => {
                state.explode.remove(&index);
                if let Some(stats) = self.stats(id) {
                    let max = stats.max(StatId::Stamina);
                    self.stats_mut(id).set(StatId::Stamina, max, now);
                }
            }
            ANTI_SCP207 => {
                state.explode.remove(&index);
                state.anti_modifier = true;
                state.anti_ahp = None;
            }
            POISONED => state.poison = 2.,
            BLEEDING => state.bleeding = BLEEDING_DAMAGE.1,
            DECONTAMINATING => state.decontaminated = 0,
            // Exhausted.Enabled.
            EXHAUSTED => {
                if let Some(stamina) = self.stats(id).map(|s| s.cur(StatId::Stamina)) {
                    self.stats_mut(id).set(StatId::Stamina, stamina.min(0.5), now);
                }
            }
            // AnomalousRegeneration.Enabled.
            ANOMALOUS_REGENERATION => {
                if let Some((max, _)) = self.role_shield(srv, id) {
                    self.set_hume(srv, id, max);
                }
            }
            // Traumatized.Enabled: nobody left to be traumatized by.
            TRAUMATIZED => {
                if !self.any_scp106(None) {
                    self.server_set_effect(id, TRAUMATIZED, 0);
                }
            }
            SEVERED_HANDS => {
                let cur = self.held_serial(id);
                if cur != 0 {
                    self.server_drop_item(srv, id, cur);
                }
            }
            SCP1853 => self.update_dangers(srv, id, now),
            AMNESIA_ITEMS => state.amnesia_since = Some(now),
            SCP1509_RESURRECTED => {
                state.resurrected = Some(self.inventory.usables.time);
                if self.stats(id).is_some() {
                    self.resurrected_limits(id, now);
                    self.stats_mut(id).add_ahp_process(25., 25., 0., 0.7, 0., false);
                }
            }
            // Scp1344.Enabled.
            SCP1344 => self.enable_wearables(srv, id, super::scp1344::GOGGLES),
            _ => self.holiday_effect_enabled(srv, id, index),
        }
        for other in [SCP1853, SCP207, ANTI_SCP207] {
            if other == index || self.effect(id, other) == 0 {
                continue;
            }
            let conflict = if coke(other) {
                if index == SCP1853 {
                    self.force_poisoned(id);
                    true
                } else if coke(index) {
                    let state = self.inventory.effects.players.entry(id).or_default();
                    state.explode.insert(other, 0.);
                    self.server_set_effect(id, index, 0);
                    true
                } else {
                    false
                }
            } else {
                if coke(index) {
                    self.force_poisoned(id);
                }
                false
            };
            if other == ANTI_SCP207 {
                self.inventory.effects.players.entry(id).or_default().anti_modifier = !conflict;
            }
        }
    }

    fn force_poisoned(&mut self, id: u32) {
        if self.effect(id, POISONED) == 0 {
            self.server_set_effect(id, POISONED, 1);
        }
    }

    fn effect_disabled(&mut self, srv: &mut Server, id: u32, index: usize) {
        let Some(state) = self.inventory.effects.players.get_mut(&id) else {
            return;
        };
        state.ticks.remove(&index);
        state.explode.remove(&index);
        match index {
            INVISIBLE => self.achievements_visible(id, srv.local_time()),
            ANTI_SCP207 => {
                if let Some(code) = state.anti_ahp {
                    if let Some(p) = self.stats_mut(id).ahp_process_mut(code) {
                        p.decay = 1.;
                    }
                }
            }
            SCP1853 => {
                // Dispose clears the parent dangers only.
                state.dangers.encounters = Default::default();
                state.dangers.damaged.clear();
                state.dangers.leftover = 0.;
            }
            AMNESIA_ITEMS => state.amnesia_since = None,
            // Scp1344.Disabled.
            SCP1344 => self.disable_wearables(srv, id, super::scp1344::GOGGLES),
            _ => self.holiday_effect_disabled(srv, id, index),
        }
    }

    fn update_dangers(&mut self, srv: &Server, id: u32, now: f64) {
        let simple = [
            self.warhead_in_progress(),
            self.effect(id, CARDIAC_ARREST) != 0,
            self.movement.targeted_by_scp096(id),
            self.effect(id, CORRODING) != 0 || self.effect(id, POCKET_CORRODING) != 0,
        ];
        let mut seen = Vec::new();
        for hub in self.hub_ids() {
            let Some(role) = self.current_role(hub).map(|r| r.role) else {
                continue;
            };
            if hub != id && role.team() == Team::Scps && self.in_view(srv, id, hub) {
                seen.push((usize::from(role == Role::Scp0492), hub));
            }
        }
        let team = self.current_role(id).map_or(Team::Dead, |r| r.role.team());
        for hub in self.hub_ids() {
            let Some(role) = self.current_role(hub).map(|r| r.role).filter(|r| hub != id && r.is_human()) else {
                continue;
            };
            // ArmedEnemyDanger stops at the first human ally.
            if !crate::roles::is_enemy(team, role.team()) {
                break;
            }
            let armed = self.inventory(hub).is_some_and(|inv| {
                inv.items.iter().any(|(_, i)| super::template(i.kind).is_some_and(|t| t.flags & ITEM_LETHAL != 0))
            });
            if armed && self.in_view(srv, id, hub) {
                seen.push((2, hub));
            }
        }
        let dangers = &mut self.inventory.effects.players.entry(id).or_default().dangers;
        for (danger, active) in dangers.simple.iter_mut().zip(simple) {
            danger.set(active, now);
        }
        for (kind, hub) in seen {
            dangers.encounter(kind, hub, now);
        }
        dangers.expire(now);
    }

    /// Scp1853.Update: the intensity follows the summed danger values.
    fn update_scp1853(&mut self, srv: &Server, id: u32, now: f64) {
        self.update_dangers(srv, id, now);
        let dangers = &self.inventory.effects.players[&id].dangers;
        let danger = 1. + dangers.active(now).map(|d| d.1).sum::<f32>();
        let intensity = (danger.clamp(1., 5.) / 0.25) as u8;
        if intensity != self.effect(id, SCP1853) {
            // Whoever has it for a while keeps it for no longer.
            self.set_effect_intensity(id, SCP1853, intensity);
        }
    }

    /// PlayerDamagedDanger listening to PlayerStats.OnAnyPlayerDamaged.
    pub(crate) fn danger_damaged(&mut self, id: u32, handler: &DamageHandler) {
use crate::damage::Kind;
        let ignored = match &handler.kind {
            Kind::Scp049(_) => true,
            Kind::Universal(t) => t.id == translations::POCKET_DECAY.id,
            _ => {
                let attacker = handler.attacker.hub.filter(|_| handler.kind.has_attacker());
                attacker.and_then(|hub| self.current_role(hub)).is_some_and(|r| r.role == Role::Scp106)
            }
        };
        if ignored || self.effect(id, SCP1853) == 0 {
            return;
        }
        let now = self.inventory.usables.time;
        if let Some(state) = self.inventory.effects.players.get_mut(&id) {
            state.dangers.damage(handler.dealt_health, now);
        }
    }

    /// Scp1853.CurrentDanger, StatMultiplier and the active dangers.
    #[allow(clippy::type_complexity)]
    pub(crate) fn active_dangers(&self, id: u32) -> Option<(f32, f32, Vec<(&'static str, f32, i32)>)> {
        let intensity = self.effect(id, SCP1853);
        let state = self.inventory.effects.players.get(&id).filter(|_| intensity != 0)?;
        let active = state.dangers.active(self.inventory.usables.time).collect();
        Some((f32::from(intensity) * 0.25, scp1853_stat_multiplier(intensity), active))
    }

    fn effect_tick(&mut self, srv: &mut Server, id: u32, index: usize) {
        let intensity = usize::from(self.effect(id, index));
        match index {
            SCP207 => {
                if self.effect(id, VITALITY) == 0 {
                    let damage = SCP207_DAMAGE[intensity.min(3)] * self.coke_state_multiplier(id, index);
                    self.deal_damage(srv, id, DamageHandler::universal(damage, translations::SCP207));
                }
            }
            ANTI_SCP207 => {
                let heal = ANTI_HEAL[intensity.min(2)] * self.coke_state_multiplier(id, index);
                let Some(stats) = self.stats(id) else {
                    return;
                };
                let full = stats.cur(StatId::Health) >= stats.max(StatId::Health);
                let code = self.inventory.effects.players.get(&id).and_then(|s| s.anti_ahp);
                if !full {
                    if let Some(p) = code.and_then(|c| self.stats_mut(id).ahp_process_mut(c)) {
                        p.decay = 0.;
                    }
                    self.stats_mut(id).heal(heal);
                } else {
                    let code = match code.filter(|&c| self.stats(id).is_some_and(|s| s.has_ahp_process(c))) {
                        Some(c) => c,
                        None => {
                            let c = self.stats_mut(id).add_ahp_process(0., 50., -heal, 0.7, 0., true);
                            self.inventory.effects.players.entry(id).or_default().anti_ahp = Some(c);
                            c
                        }
                    };
                    if let Some(p) = self.stats_mut(id).ahp_process_mut(code) {
                        p.decay = -heal;
                    }
                }
            }
            POISONED => {
                let damage = self.inventory.effects.players.get(&id).map_or(2., |s| s.poison);
                self.deal_damage(srv, id, DamageHandler::universal(damage, translations::POISONED));
                self.send_effect_pulse(srv, id, POISONED);
                if let Some(s) = self.inventory.effects.players.get_mut(&id) {
                    s.poison = (s.poison * 2.).clamp(2., 20.);
                }
            }
            BLEEDING => {
                let damage = self.inventory.effects.players.get(&id).map_or(0., |s| s.bleeding) * self.rainbow_multiplier(id);
                self.deal_damage(srv, id, DamageHandler::universal(damage, translations::BLEEDING));
                self.send_effect_pulse(srv, id, BLEEDING);
                if let Some(s) = self.inventory.effects.players.get_mut(&id) {
                    let (min, max, times) = BLEEDING_DAMAGE;
                    s.bleeding = (s.bleeding * times).clamp(min, max);
                }
            }
            HEMORRHAGE => {
                if self.motor_state(id) == Some(3) {
                    let damage = HEMORRHAGE_DAMAGE * self.rainbow_multiplier(id);
                    self.deal_damage(srv, id, DamageHandler::universal(damage, translations::BLEEDING));
                }
            }
            ASPHYXIATED => {
                let Some(stamina) = self.stats(id).map(|s| s.cur(StatId::Stamina)) else {
                    return;
                };
                let (drain, damage) = ASPHYXIATED_DRAIN;
                let left = (stamina - drain * 0.01).clamp(0., 1.);
                let now = srv.local_time();
                self.stats_mut(id).set(StatId::Stamina, left, now);
                if left <= 0. {
                    let damage = damage * self.rainbow_multiplier(id);
                    self.deal_damage(srv, id, DamageHandler::universal(damage, translations::ASPHYXIATED));
                }
            }
            BARBED_WIRE => {
                let max = self.current_role(id).map_or(0., |role| self.max_health(role));
                if max > 0. {
                    self.send_effect_pulse(srv, id, BARBED_WIRE);
                    self.deal_damage(srv, id, DamageHandler::universal(max / 10., translations::BLEEDING));
                }
            }
            DECONTAMINATING => self.decontaminate(srv, id),
            SEVERED_HANDS => {
                let cur = self.held_serial(id);
                if cur != 0 {
                    self.server_drop_item(srv, id, cur);
                }
                self.deal_damage(srv, id, DamageHandler::universal(SEVERED_DAMAGE, translations::SEVERED_HANDS));
            }
            SEVERED_EYES => {
                self.deal_damage(srv, id, DamageHandler::universal(SEVERED_EYES_DAMAGE, translations::SCP1344));
            }
            _ => self.holiday_effect_tick(srv, id, index),
        }
    }

    /// It begins with little again.
    pub(super) fn calm_bleeding(&mut self, id: u32) {
        if let Some(s) = self.inventory.effects.players.get_mut(&id) {
            s.bleeding = BLEEDING_DAMAGE.0;
        }
    }

    /// Decontaminating.OnTick for whoever got the effect from an administrator or a plugin.
    fn decontaminate(&mut self, srv: &mut Server, id: u32) {
        let max = self.current_role(id).map_or(0., |role| self.max_health(role));
        if max <= 0. || self.decon_status() == crate::decontamination::ACTIVE {
            return;
        }
        let ticks = &mut self.inventory.effects.players.entry(id).or_default().decontaminated;
        let damage = max / 10. + 5. * *ticks as f32;
        *ticks += 1;
        self.deal_damage(srv, id, DamageHandler::universal(damage, translations::DECONTAMINATION));
    }

    /// StatusEffectBase.Update for the item effects of every player.
    pub(crate) fn update_item_effects(&mut self, srv: &mut Server, dt: f32) {
        let now = self.inventory.usables.time;
        // Reused buffers keep the steady-state tick allocation free.
        let mut ids = std::mem::take(&mut self.inventory.effects.ids);
        let mut cur = std::mem::take(&mut self.inventory.effects.cur);
        self.fill_hub_ids(&mut ids);
        self.inventory.effects.players.retain(|id, _| ids.contains(id));
        for &id in &ids {
            cur.clear();
            match self.get::<PlayerEffectsController>(id, 2) {
                Some(e) => cur.extend_from_slice(&e.values),
                None => {
                    self.inventory.effects.players.remove(&id);
                    continue;
                }
            }
            let state = self.inventory.effects.players.entry(id).or_default();
            state.prev.resize(cur.len(), 0);
            let mut transitions = [(0, false); HOOKED.len()];
            let mut count = 0;
            for index in HOOKED {
                if (state.prev[index] == 0) != (cur[index] == 0) {
                    transitions[count] = (index, cur[index] != 0);
                    count += 1;
                }
            }
            state.prev.copy_from_slice(&cur);
            for &(index, enabled) in &transitions[..count] {
                self.effect_outline(srv, id, index, enabled);
                if enabled {
                    self.effect_enabled(srv, id, index, now);
                } else {
                    self.effect_disabled(srv, id, index);
                }
            }
            if let Some(state) = self.inventory.effects.players.get_mut(&id) {
                state.holiday.reset = false;
            }
            if self.current_role(id).is_none() {
                continue;
            }
            // CokeBase.OnEffectUpdate.
            for index in [SCP207, ANTI_SCP207] {
                if self.effect(id, index) == 0 {
                    continue;
                }
                let Some(state) = self.inventory.effects.players.get_mut(&id) else {
                    break;
                };
                let Some(timer) = state.explode.get_mut(&index) else {
                    continue;
                };
                *timer += dt;
                if *timer >= EXPLOSION_DELAY {
                    state.explode.remove(&index);
                    if let Some(position) = srv.identity(id).map(|i| Vector::from(i.position)) {
                        let attacker = self.footprint(id);
                        self.server_explode(srv, position, &attacker, COLA);
                    }
                }
            }
            self.update_holiday_effects(srv, id, dt);
            if self.effect(id, SCP1853) != 0 {
                self.update_scp1853(srv, id, now);
            }
            if self.effect(id, SCP1509_RESURRECTED) != 0 {
                self.resurrected_limits(id, now);
            }
            for (index, period) in TICKING {
                // One of this frame starts to count in the next.
                if cur.get(index).is_none_or(|&v| v == 0) || self.effect(id, index) == 0 {
                    continue;
                }
                let Some(left) = self
                    .inventory
                    .effects
                    .players
                    .get_mut(&id)
                    .and_then(|s| s.ticks.get_mut(&index))
                else {
                    continue;
                };
                *left -= dt;
                if *left > 0. {
                    continue;
                }
                *left += period;
                self.effect_tick(srv, id, index);
            }
        }
        self.inventory.effects.ids = ids;
        self.inventory.effects.cur = cur;
    }

    /// AntiScp207.GetDamageModifier, applied after the other modifiers. Returns
    /// true when the damage is cancelled.
    pub(crate) fn anti_scp207_save(&mut self, srv: &mut Server, id: u32, h: &DamageHandler) -> bool {
        let now = self.inventory.usables.time;
        let Some(state) = self.inventory.effects.players.get(&id) else {
            return false;
        };
        let enabled = self.effect(id, ANTI_SCP207) != 0;
        let since = state.anti_last_save.map_or(f64::INFINITY, |t| now - t);
        let tesla_immune = since <= 2.;
        if !state.anti_modifier || !(enabled || tesla_immune) {
            return false;
        }
        if since <= 0.75 || (tesla_immune && matches!(h.kind, Kind::Tesla { .. })) {
            return true;
        }
        if !enabled {
            return false;
        }
        let exempt = [translations::SCP207, translations::POCKET_DECAY, translations::SCP1509];
        if matches!(&h.kind, Kind::Universal(t) if exempt.contains(t)) || matches!(h.kind, Kind::Scp1509 { .. }) {
            return false;
        }
        let Some(stats) = self.stats(id) else {
            return false;
        };
        let remaining = stats.simulate_ahp_damage(h.damage);
        let to_health = (remaining - stats.cur(StatId::HumeShield)).max(0.);
        if stats.cur(StatId::Health) - to_health > 0. {
            return false;
        }
        let local = srv.local_time();
        self.stats_mut(id).set(StatId::Health, 1., local);
        self.set_hume(srv, id, 0.);
        self.stats_mut(id).kill_all_ahp();
        self.server_set_effect(id, ANTI_SCP207, 0);
        let mut w = NetworkWriter::with_capacity(14);
        w.write_u16(const { message_id(BREAK) });
        let p = srv.identity(id).map_or([0.; 3], |i| i.position);
        for c in p {
            w.write_f32(c);
        }
        self.send_to_ready(srv, w.as_slice());
        if let Some(s) = self.inventory.effects.players.get_mut(&id) {
            s.anti_last_save = Some(now);
        }
        true
    }
}

/// Scp1853.ItemUsageSpeedMultiplier: CalculateStat(0.2 * StatMultiplier, 0.4).
pub(crate) fn scp1853_usage_multiplier(intensity: u8) -> f32 {
    1. + (0.2 * scp1853_stat_multiplier(intensity)).clamp(0., 0.4)
}
/// Scp1853.StatMultiplier.
fn scp1853_stat_multiplier(intensity: u8) -> f32 {
    let danger = f32::from(intensity) * 0.25;
    1. + (danger - 1.).floor().max(0.) * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{roles::RoleTypeId, test_support::Lobby};

    fn run(l: &mut Lobby, seconds: f32) {
        for _ in 0..(seconds / 0.05).round() as usize {
            l.world.update_usables(&mut l.server, 0.05);
        }
    }

    #[test]
    fn scp1853_usage_speed_grows_with_danger() {
        assert_eq!(scp1853_usage_multiplier(4), 1.2);
        assert_eq!(scp1853_usage_multiplier(8), 1.3);
        assert_eq!(scp1853_usage_multiplier(20), 1.4);
    }

    #[tokio::test]
    async fn scp207_damages_each_second_and_vitality_blocks_it() {
        let mut l = Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.set_role(a, RoleTypeId::ClassD);
        l.world.server_set_effect(a, SCP207, 1);
        run(&mut l, 2.04);
        // A standing player counts as crouching: 1.5 * 0.1 per tick.
        let hp = l.world.stats(a).unwrap().cur(StatId::Health);
        assert!((hp - 99.7).abs() < 1e-3, "{hp}");
        l.world.server_set_effect(a, VITALITY, 1);
        run(&mut l, 2.);
        assert!((l.world.stats(a).unwrap().cur(StatId::Health) - hp).abs() < 1e-3);
    }

    #[tokio::test]
    async fn effects_hurt_like_in_the_game() {
        let mut l = Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.set_role(a, RoleTypeId::ClassD);
        let health = |l: &Lobby| l.world.stats(a).unwrap().cur(StatId::Health);
        let lost = |l: &mut Lobby, seconds| {
            let before = health(l);
            run(l, seconds);
            ((before - health(l)) * 1000.).round() / 1000.
        };
        // 20, 10, 5 after five seconds each.
        l.world.server_set_effect(a, BLEEDING, 1);
        assert_eq!([4.9, 0.2, 5., 5.].map(|t| lost(&mut l, t)), [0., 20., 10., 5.]);
        l.world.server_set_effect(a, RAINBOW_TASTE, 1);
        assert_eq!(lost(&mut l, 5.), 1.5);
        l.world.server_set_effect(a, RAINBOW_TASTE, 0);
        // SCP-500 lets it begin with little again.
        l.world.server_set_effect(a, BLEEDING, 0);
        run(&mut l, 0.1);
        l.world.server_set_effect(a, BLEEDING, 1);
        run(&mut l, 0.1);
        l.world.use_medical_item(a, crate::inventory::ItemType::SCP500);
        assert_eq!((l.world.effect(a, BLEEDING), lost(&mut l, 5.)), (1, 2.));
        l.world.use_medical_item(a, crate::inventory::ItemType::Medkit);
        assert_eq!(l.world.effect(a, BLEEDING), 0);

        l.world.stats_mut(a).heal(100.);
        l.world.server_set_effect(a, HEMORRHAGE, 1);
        assert_eq!(lost(&mut l, 1.1), 0.);
        l.world.set_motor_state(a, 3);
        assert_eq!(lost(&mut l, 1.), 2.);
        l.world.server_set_effect(a, HEMORRHAGE, 0);

        l.world.server_set_effect(a, BARBED_WIRE, 1);
        assert_eq!(lost(&mut l, 2.1), 20.);
        l.world.server_set_effect(a, BARBED_WIRE, 0);

        l.world.stats_mut(a).heal(100.);
        l.world.server_set_effect(a, DECONTAMINATING, 1);
        assert_eq!(lost(&mut l, 2.1), 10. + 15.);
        l.world.server_set_effect(a, DECONTAMINATING, 0);

        l.world.stats_mut(a).heal(100.);
        l.world.server_set_effect(a, ASPHYXIATED, 1);
        assert_eq!(lost(&mut l, 5.1), 0.);
        let stamina = l.world.stats(a).unwrap().cur(StatId::Stamina);
        assert!((stamina - 0.5).abs() < 1e-3, "{stamina}");
        assert_eq!(lost(&mut l, 6.), 6.);
    }

    #[tokio::test]
    async fn mixing_colas_explodes_and_disables_the_new_one() {
        let mut l = Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.set_role(a, RoleTypeId::ClassD);
        l.world.server_set_effect(a, SCP207, 1);
        run(&mut l, 0.1);
        l.world.server_set_effect(a, ANTI_SCP207, 1);
        run(&mut l, 0.1);
        assert_eq!(l.world.effect(a, ANTI_SCP207), 0);
        assert!(l.world.inventory.effects.players[&a].explode.contains_key(&SCP207));
        run(&mut l, 0.5);
        assert!(!l.world.inventory.effects.players.get(&a).is_some_and(|s| s.explode.contains_key(&SCP207)));
    }

    #[tokio::test]
    async fn scp1853_with_cola_poisons_and_danger_sets_intensity() {
        let mut l = Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.set_role(a, RoleTypeId::ClassD);
        l.world.server_set_effect(a, SCP1853, 1);
        run(&mut l, 0.1);
        assert_eq!(l.world.effect(a, SCP1853), 4);
        l.world.server_set_effect(a, SCP207, 1);
        run(&mut l, 0.1);
        assert_eq!(l.world.effect(a, POISONED), 1);
        assert_eq!(l.world.effect(a, SCP207), 1);
    }

    #[tokio::test]
    async fn anti_scp207_saves_from_lethal_damage_once() {
        let mut l = Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.set_role(a, RoleTypeId::ClassD);
        l.world.server_set_effect(a, ANTI_SCP207, 1);
        run(&mut l, 0.1);
        let h = DamageHandler::universal(500., translations::FALLDOWN);
        assert!(!l.world.deal_damage(&mut l.server, a, h.clone()));
        assert_eq!(l.world.stats(a).unwrap().cur(StatId::Health), 1.);
        assert_eq!(l.world.effect(a, ANTI_SCP207), 0);
        // Immune for 0.75 s, then lethal damage kills.
        assert!(!l.world.deal_damage(&mut l.server, a, h.clone()));
        run(&mut l, 1.);
        assert!(l.world.deal_damage(&mut l.server, a, h));
    }
}
