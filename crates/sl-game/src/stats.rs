//! PlayerStatsSystem: the seven stat modules of PlayerStats.DefinedModules,
//! SyncedStatBase dirty tracking and SyncedStatMessages delivery.
use crate::{
    roles::{PlayerRoleManager, RoleTypeId as Role},
    templates::{self, Hume},
    world::Behaviour,
    World,
};
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, NetworkWriter};

pub(crate) const STATS: usize = 22;
pub(crate) const STAT_MESSAGE: &str = "PlayerStatsSystem.SyncedStatMessages+StatMessage";
const SHIELD_BREAK: &str =
    "PlayerRoles.PlayableScps.HumeShield.DynamicHumeShieldController+ShieldBreakMessage";

/// SyncId follows DefinedModules order. Every module is a SyncedStatBase.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatId {
    Health,
    Ahp,
    Stamina,
    AdminFlags,
    HumeShield,
    Vigor,
    Essence,
}
const ALL: [StatId; 7] = [
    StatId::Health,
    StatId::Ahp,
    StatId::Stamina,
    StatId::AdminFlags,
    StatId::HumeShield,
    StatId::Vigor,
    StatId::Essence,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncMode {
    Private,
    PrivateAndSpectators,
    Public,
}

/// SyncedStatMessages.StatMessageType.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageType {
    CurrentValue,
    MaxValue,
}

/// AdminFlags bits.
pub mod admin {
    pub const NOCLIP: u8 = 1;
    pub const GOD_MODE: u8 = 2;
    pub const BYPASS_MODE: u8 = 4;
}

fn ceil_u16(v: f32) -> u16 {
    (v.ceil() as i32).clamp(0, 65535) as u16
}
fn floor_u16(v: f32) -> u16 {
    (v.floor() as i32).clamp(0, 65535) as u16
}
/// StaminaStat.ToByte: Mathf.RoundToInt rounds half to even.
fn stamina_byte(v: f32) -> u8 {
    (v.clamp(0., 1.) * 255.).round_ties_even() as u8
}
/// VigorStat.ToByte truncates CeilToInt(v * 255) into a byte.
fn vigor_byte(v: f32) -> u8 {
    (v * 255.).ceil() as i32 as u8
}

impl StatId {
    pub fn check_dirty(self, prev: f32, new: f32) -> bool {
        match self {
            StatId::Health | StatId::Ahp | StatId::HumeShield => prev.ceil() != new.ceil(),
            StatId::Stamina => stamina_byte(prev) != stamina_byte(new),
            StatId::AdminFlags => prev as i32 != new as i32,
            StatId::Vigor => vigor_byte(prev) != vigor_byte(new),
            StatId::Essence => prev.floor() != new.floor(),
        }
    }
    /// WriteValue for the current or maximum value.
    pub fn write_value(self, kind: MessageType, value: f32, w: &mut NetworkWriter) {
        match (self, kind) {
            (StatId::Health | StatId::Ahp, _) | (StatId::HumeShield, MessageType::CurrentValue) => {
                w.write_u16(ceil_u16(value))
            }
            (StatId::HumeShield, MessageType::MaxValue) => w.write_f32(value),
            (StatId::Stamina, _) => w.write_u8(stamina_byte(value)),
            // Flags use RoundToInt, MaxValue a plain cast.
            (StatId::AdminFlags, MessageType::CurrentValue) => {
                w.write_u8(value.round_ties_even() as i32 as u8)
            }
            (StatId::AdminFlags, MessageType::MaxValue) => w.write_u8(value as u8),
            (StatId::Vigor, _) => w.write_u8(vigor_byte(value)),
            (StatId::Essence, _) => w.write_u16(floor_u16(value)),
        }
    }
    fn min(self) -> f32 {
        0.
    }
}

/// StatMessage body: netId, SyncId, StatMessageType and the encoded value.
pub(crate) fn write_message(
    w: &mut NetworkWriter,
    net_id: u32,
    stat: StatId,
    kind: MessageType,
    value: f32,
) {
    w.write_u16(const { message_id(STAT_MESSAGE) });
    w.write_u32(net_id);
    w.write_u8(stat as u8);
    w.write_u8(kind as u8);
    stat.write_value(kind, value, w);
}

#[derive(Default, Clone, Copy, Debug)]
pub(crate) struct Synced {
    pub cur: f32,
    pub max: f32,
    last_sent: f32,
    value_dirty: bool,
    max_dirty: bool,
}

/// AhpStat.AhpProcess.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AhpProcess {
    pub amount: f32,
    pub limit: f32,
    pub decay: f32,
    pub efficacy: f32,
    pub sustain: f32,
    pub persistent: bool,
    pub kill_code: i32,
}

pub(crate) struct PlayerStats {
    stats: [Synced; 7],
    ahp: Vec<AhpProcess>,
    next_kill_code: i32,
    stamina_mode: SyncMode,
    stamina_override: Role,
    hume_override: bool,
    essence_full: Option<f64>,
    essence_regen: Option<f64>,
    pub(crate) hume_next_regen: f64,
    pub(crate) hurt_timestamp: f64,
}
impl Default for PlayerStats {
    fn default() -> Self {
        Self {
            stats: Default::default(),
            ahp: Vec::new(),
            next_kill_code: 0,
            stamina_mode: SyncMode::PrivateAndSpectators,
            stamina_override: Role::None,
            hume_override: false,
            essence_full: None,
            essence_regen: None,
            hume_next_regen: 0.,
            hurt_timestamp: 0.,
        }
    }
}
impl Behaviour for PlayerStats {}

impl PlayerStats {
    pub fn cur(&self, id: StatId) -> f32 {
        self.stats[id as usize].cur
    }
    pub fn max(&self, id: StatId) -> f32 {
        self.stats[id as usize].max
    }
    pub fn mode(&self, id: StatId) -> SyncMode {
        match id {
            StatId::AdminFlags => SyncMode::Public,
            StatId::Stamina => self.stamina_mode,
            _ => SyncMode::PrivateAndSpectators,
        }
    }
    pub fn normalized(&self, id: StatId) -> f32 {
        let (min, max) = (id.min(), self.max(id));
        if min != max {
            (self.cur(id) - min) / (max - min)
        } else {
            0.
        }
    }
    /// SyncedStatBase.CurValue setter. Returns the change for OnValueChanged.
    pub fn set(&mut self, id: StatId, mut value: f32, now: f64) -> Option<(f32, f32)> {
        if id == StatId::HumeShield {
            value = value.max(0.);
        }
        let s = &mut self.stats[id as usize];
        let last = s.cur;
        s.cur = value;
        if id.check_dirty(s.last_sent, value) {
            s.value_dirty = true;
        }
        if last == value {
            return None;
        }
        if id == StatId::Essence {
            self.essence_full = (value >= s.max).then_some(now);
        }
        Some((last, value))
    }
    /// The MaxValue setters differ per module.
    pub fn set_max(&mut self, id: StatId, value: f32, now: f64) -> Option<(f32, f32)> {
        let s = &mut self.stats[id as usize];
        match id {
            StatId::Health | StatId::Essence => {
                if value != s.max {
                    s.max = value;
                    s.max_dirty = true;
                    let cur = s.cur.min(value);
                    return self.set(id, cur, now);
                }
            }
            StatId::Ahp => {
                if value != s.max {
                    s.max = value;
                    s.max_dirty = true;
                }
            }
            StatId::Stamina => {
                s.max = value;
                s.max_dirty = true;
            }
            StatId::HumeShield => {
                s.max = value;
                self.hume_override = value >= 0.;
                s.max_dirty = true;
            }
            StatId::AdminFlags | StatId::Vigor => s.max = value,
        }
        None
    }
    /// StatBase.AddAmount clamps between MinValue and MaxValue.
    pub fn add(&mut self, id: StatId, amount: f32, now: f64) -> Option<(f32, f32)> {
        if id == StatId::Essence && amount > 0. {
            self.essence_regen = Some(now);
        }
        let value = crate::clamp(self.cur(id) + amount, id.min(), self.max(id));
        self.set(id, value, now)
    }
    pub fn flags(&self) -> u8 {
        self.cur(StatId::AdminFlags).round_ties_even() as i32 as u8
    }
    pub fn has_flag(&self, flag: u8) -> bool {
        self.flags() & flag == flag
    }
    pub fn set_flag(&mut self, flag: u8, status: bool) {
        let flags = if status {
            self.flags() | flag
        } else {
            self.flags() & !flag
        };
        self.set(StatId::AdminFlags, f32::from(flags), 0.);
    }
    /// StaminaStat.ChangeSyncMode lasts until the role changes.
    pub fn change_stamina_mode(&mut self, mode: SyncMode, role: Role) {
        self.stamina_mode = mode;
        self.stamina_override = role;
    }
    /// HealthStat.ServerHeal.
    pub fn heal(&mut self, amount: f32) {
        let value = (self.cur(StatId::Health) + amount.abs()).min(self.max(StatId::Health));
        self.set(StatId::Health, value, 0.);
    }
    pub fn essence_time_since_full(&self, now: f64) -> f32 {
        (now - self.essence_full.unwrap_or(now)) as f32
    }
    pub fn essence_time_since_regen(&self, now: f64) -> f32 {
        (now - self.essence_regen.unwrap_or(now)) as f32
    }

    pub fn ahp_processes(&self) -> &[AhpProcess] {
        &self.ahp
    }
    /// AhpStat.ServerAddProcess.
    #[allow(clippy::too_many_arguments)]
    pub fn add_ahp_process(
        &mut self,
        mut amount: f32,
        limit: f32,
        decay: f32,
        efficacy: f32,
        sustain: f32,
        persistent: bool,
    ) -> i32 {
        let total: f32 = self.ahp.iter().map(|p| p.amount).sum();
        let cap = self.ahp.iter().fold(limit, |m, p| m.max(p.limit));
        let excess = total + amount - cap;
        if excess > 0. {
            amount = (amount - excess).max(0.);
        }
        self.next_kill_code += 1;
        let process = AhpProcess {
            amount,
            limit,
            decay,
            efficacy,
            sustain,
            persistent,
            kill_code: self.next_kill_code,
        };
        let at = self
            .ahp
            .iter()
            .position(|p| efficacy >= p.efficacy)
            .unwrap_or(self.ahp.len());
        self.ahp.insert(at, process);
        self.update_ahp(0., false);
        process.kill_code
    }
    /// ServerAddProcess(amount) uses MaxValue and the default decay and efficacy.
    pub fn add_ahp(&mut self, amount: f32) -> i32 {
        let max = self.max(StatId::Ahp);
        self.add_ahp_process(amount, max, 1.2, 0.7, 0., false)
    }
    pub fn kill_ahp_process(&mut self, kill_code: i32) -> bool {
        let before = self.ahp.len();
        self.ahp.retain(|p| p.kill_code != kill_code);
        before != self.ahp.len()
    }
    pub fn ahp_process_mut(&mut self, kill_code: i32) -> Option<&mut AhpProcess> {
        self.ahp.iter_mut().find(|p| p.kill_code == kill_code)
    }
    pub fn has_ahp_process(&self, kill_code: i32) -> bool {
        self.ahp.iter().any(|p| p.kill_code == kill_code)
    }
    /// ServerProcessDamage on a snapshot: the damage that would reach health.
    pub fn simulate_ahp_damage(&self, mut damage: f32) -> f32 {
        if damage <= 0. {
            return damage;
        }
        for p in &self.ahp {
            let absorbed = damage * p.efficacy;
            if absorbed >= p.amount {
                damage -= p.amount;
                continue;
            }
            return damage - absorbed;
        }
        damage
    }
    pub fn kill_all_ahp(&mut self) {
        self.ahp.clear();
    }
    /// AhpStat.ServerProcessDamage returns the damage left for health.
    pub fn process_ahp_damage(&mut self, mut damage: f32) -> f32 {
        if damage <= 0. {
            return damage;
        }
        for p in &mut self.ahp {
            let absorbed = damage * p.efficacy;
            if absorbed >= p.amount {
                damage -= p.amount;
                p.amount = 0.;
                continue;
            }
            p.amount -= absorbed;
            return damage - absorbed;
        }
        self.update_ahp(0., false);
        damage
    }
    /// AhpStat.ServerAddProcessValue.
    pub fn add_ahp_value(&mut self, mut value: f32) {
        if value <= 0. {
            return;
        }
        for p in &mut self.ahp {
            if value <= 0. {
                break;
            }
            let add = value.min(p.limit - p.amount);
            value -= add;
            p.amount += add;
        }
        self.update_ahp(0., false);
    }
    /// AhpStat.ServerUpdateProcesses. Sustaining processes still count toward the total.
    fn update_ahp(&mut self, dt: f32, remove_inactive: bool) {
        let mut max = self.max(StatId::Ahp);
        let mut total = 0.;
        self.ahp.retain_mut(|p| {
            total += p.amount;
            max = max.max(p.limit);
            if p.sustain > 0. {
                p.sustain -= dt;
                return true;
            }
            p.amount = crate::clamp(p.amount - p.decay * dt, 0., p.limit);
            !(remove_inactive && p.amount == 0. && !p.persistent)
        });
        self.set(StatId::Ahp, crate::clamp(total, 0., max), 0.);
    }

    /// PlayerStats.OnClassChanged in DefinedModules order.
    fn class_changed(&mut self, role: Role, max_health: f32, hume_role: bool, now: f64) {
        let dirty = |s: &mut Synced| {
            s.value_dirty = true;
            s.max_dirty = true;
        };
        // HealthStat
        dirty(&mut self.stats[StatId::Health as usize]);
        self.set_max(StatId::Health, max_health, now);
        self.set(StatId::Health, max_health, now);
        // AhpStat does not call the base ClassChanged.
        self.stats[StatId::Ahp as usize].max = 75.;
        self.ahp.clear();
        // StaminaStat
        self.stats[StatId::Stamina as usize].max = 1.;
        self.set(StatId::Stamina, 1., now);
        if self.stamina_override != Role::None && role != self.stamina_override {
            self.stamina_mode = SyncMode::PrivateAndSpectators;
            self.stamina_override = Role::None;
        }
        dirty(&mut self.stats[StatId::Stamina as usize]);
        // AdminFlagsStat keeps its flags across roles.
        dirty(&mut self.stats[StatId::AdminFlags as usize]);
        // HumeShieldStat
        dirty(&mut self.stats[StatId::HumeShield as usize]);
        if !hume_role {
            self.set_max(StatId::HumeShield, f32::MIN, now);
            self.set(StatId::HumeShield, 0., now);
        }
        // VigorStat
        dirty(&mut self.stats[StatId::Vigor as usize]);
        self.stats[StatId::Vigor as usize].max = 1.;
        self.set(StatId::Vigor, 0., now);
        // EssenceStat
        dirty(&mut self.stats[StatId::Essence as usize]);
        self.stats[StatId::Essence as usize].max = 100.;
        self.set(StatId::Essence, 0., now);
    }
}

/// Delivery for one StatMessage according to SyncedStatBase.CanReceive.
#[derive(Clone, Copy)]
enum Delivery {
    /// From PlayerStats.Update: Team.Dead receivers share one coalesced group.
    Frame,
    /// A direct send, as from SendAllStats or a handler outside Update.
    Direct,
}

impl World {
    pub(crate) fn stats(&self, id: u32) -> Option<&PlayerStats> {
        self.get(id, STATS)
    }
    pub(crate) fn stats_mut(&mut self, id: u32) -> &mut PlayerStats {
        self.edit(id, STATS, 0)
    }
    pub(crate) fn is_dead(&self, id: u32) -> bool {
        self.current_role(id).is_none_or(|r| !r.role.is_alive())
    }
    /// IHealthbarRole.MaxHealth for the new role.
    pub(crate) fn max_health(&self, role: &PlayerRoleManager) -> f32 {
        if role.role == Role::Scp0492 {
            return f32::from(role.zombie_health);
        }
        let Some(template) = templates::template(role.role, self.holiday) else {
            return 0.;
        };
        match (template.cls.as_str(), template.health) {
            ("HumanRole", _) => 100.,
            ("Scp1507Role", Some(health)) if role.reason == crate::roles::RoleChangeReason::Revived => {
                let overflow = if self.scp_overflow.is_some() { 1.1 } else { 1. };
                // ResurrectHealthMultiplier.
                health * overflow * 0.5
            }
            (_, Some(health)) if role.role.team() == crate::roles::Team::Scps => {
                if self.scp_overflow.is_some() {
                    health * 1.1
                } else {
                    health
                }
            }
            (_, Some(health)) => health,
            _ => 0.,
        }
    }
    pub(crate) fn hume_module(&self, id: u32) -> Option<&'static Hume> {
        let role = self.current_role(id)?.role;
        templates::template(role, self.holiday)?.hume.as_ref()
    }
    pub(crate) fn has_hume_module(&self, id: u32) -> bool {
        self.hume_module(id).is_some()
    }
    /// IHumeShieldProvider.GetForHub: the role's controller plus the items.
    pub(crate) fn hume_provider(&self, srv: &Server, id: u32) -> (f32, f32) {
        let (role, item, gun) = (self.role_hume(srv, id), self.item_hume(id), self.scp127_hume(id));
        (role.0 + item.0 + gun.0, role.1 + item.1 + gun.1)
    }
    /// HumeShieldModuleBase.HsMax and HsRegeneration of a role that has a shield.
    pub(crate) fn role_shield(&self, srv: &Server, id: u32) -> Option<(f32, f32)> {
        self.hume_module(id)?;
        Some(self.role_hume(srv, id))
    }
    fn role_hume(&self, srv: &Server, id: u32) -> (f32, f32) {
        let (Some(hume), Some(stats)) = (self.hume_module(id), self.stats(id)) else {
            return (0., 0.);
        };
        let now = srv.local_time();
        let mut max = templates::evaluate(&hume.curve, stats.normalized(StatId::Health));
        // Every controller derives from DynamicHumeShieldController.HsMax.
        if let Some(multiplier) = self.scp_overflow {
            max *= multiplier;
        }
        let blocked = self.rage_blocks_shield(id) || self.hypothermia_blocks_shield(id);
        let dynamic = if stats.hume_next_regen < now && !blocked {
            // Scp096TryNotToCryAbility.HumeRegenerationMultiplier.
            hume.regen * if self.trying_not_to_cry(id) { 2. } else { 1. }
        } else {
            0.
        };
        let regen = match hume.cls.as_str() {
            "PercentageHumeShieldController" => max * dynamic * 0.01,
            "ZombieShieldController" => {
                max = 100.;
                if self.near_doctor_call(srv, id) {
                    dynamic
                } else {
                    0.
                }
            }
            // This controller intentionally bypasses the normal damage cooldown.
            "Scp106HumeShieldController" if self.motor_stalking(id) && self.sinkhole_hidden(id) => {
                hume.regen * max
            }
            "Scp106HumeShieldController" => 0.,
            "Scp953HumeShieldController" => {
                let disguised = self.fox_disguised(id);
                if stats.essence_time_since_full(now) > hume.penalty_threshold_time && disguised {
                    -hume.hume_penalty_drain_rate_percent * max
                } else {
                    dynamic * max
                }
            }
            _ => dynamic,
        };
        (max, regen)
    }
    /// HumeShieldModuleBase.HsCurrent assignments and HumeShieldStat.OnValueChanged.
    pub(crate) fn set_hume(&mut self, srv: &mut Server, id: u32, value: f32) {
        let now = srv.local_time();
        if let Some((prev, new)) = self.stats_mut(id).set(StatId::HumeShield, value, now) {
            self.hume_changed(srv, id, prev, new);
        }
    }
    fn hume_changed(&mut self, srv: &mut Server, id: u32, prev: f32, new: f32) {
        let Some(hume) = self.hume_module(id) else {
            return;
        };
        let role = self.current_role(id).unwrap().role;
        if hume.cls == "ZombieShieldController" && prev == 100. && new == 0. {
            return;
        }
        // Scp3114HumeShieldController hides the sound while disguised.
        let sound = hume.break_sound
            && !(role == Role::Scp3114 && self.current_role(id).unwrap().disguise.is_some());
        if new <= 0. && prev > 0. && role.team() == crate::roles::Team::Scps && sound {
            let mut w = NetworkWriter::new();
            w.write_u16(const { message_id(SHIELD_BREAK) });
            w.write_u32(id);
            self.send_to_ready(srv, w.as_slice());
        }
        if new <= 0. && prev > 0. && role.team() == crate::roles::Team::Scps {
            tell!(self, srv, HumeShieldBroken { player: sl_plugin::api::Player(id) });
        }
    }
    /// NetworkServer.SendToReady for every ready, observed connection.
    pub(crate) fn send_to_ready(&self, srv: &mut Server, bytes: &[u8]) {
        for session in self.sessions.values() {
            if srv.connection(session.conn).is_some_and(|c| c.is_ready) {
                srv.send_bytes(session.conn, bytes, RELIABLE);
            }
        }
    }

    /// OnRoleChanged subscribers that live in PlayerStatsSystem.
    pub(crate) fn stats_role_changed(
        &mut self,
        srv: &mut Server,
        id: u32,
        role: &PlayerRoleManager,
    ) {
        let now = srv.local_time();
        let max = self.max_health(role);
        let hume_role =
            templates::template(role.role, self.holiday).is_some_and(|t| t.hume.is_some());
        self.stats_mut(id)
            .class_changed(role.role, max, hume_role, now);
        self.holiday_effects_role_changed(id);
        // SyncedStatMessages.OnRoleChanged sends every alive hub's shared stats to a new spectator.
        if role.role == Role::Spectator {
            if let Some(conn) = self.sessions.get(&id).map(|s| s.conn) {
                let mut w = NetworkWriter::new();
                for other in self.hub_ids() {
                    if other == id || self.is_dead(other) {
                        continue;
                    }
                    let stats = self.stats(other).unwrap();
                    for stat in ALL {
                        if stats.mode(stat) == SyncMode::Private {
                            continue;
                        }
                        for (kind, value) in [
                            (MessageType::CurrentValue, stats.cur(stat)),
                            (MessageType::MaxValue, stats.max(stat)),
                        ] {
                            w.reset();
                            write_message(&mut w, other, stat, kind, value);
                            srv.send_bytes(conn, w.as_slice(), RELIABLE);
                        }
                    }
                }
            }
        }
    }
    /// HumeShield controllers spawn before OnRoleChanged and seed HsCurrent.
    pub(crate) fn spawn_hume(&mut self, srv: &mut Server, id: u32, role: Role) {
        let Some(hume) = templates::template(role, self.holiday).and_then(|t| t.hume.as_ref())
        else {
            return;
        };
        let value = if hume.cls == "ZombieShieldController" {
            0.
        } else {
            templates::evaluate(&hume.curve, 1.)
        };
        self.stats_mut(id).hume_next_regen = 0.;
        self.set_hume(srv, id, value);
    }

    fn deliver(
        &mut self,
        srv: &mut Server,
        owner: u32,
        stat: StatId,
        kind: MessageType,
        how: Delivery,
    ) {
        let stats = self.stats(owner).unwrap();
        let value = match kind {
            MessageType::CurrentValue => stats.cur(stat),
            MessageType::MaxValue => stats.max(stat),
        };
        let mode = stats.mode(stat);
        let owner_dead = self.is_dead(owner);
        let spectators: Vec<_> = match (mode, how) {
            (SyncMode::PrivateAndSpectators, Delivery::Direct) => self
                .sessions
                .iter()
                .filter(|(&hub, _)| self.is_dead(hub))
                .map(|(_, s)| s.conn)
                .collect(),
            _ => Vec::new(),
        };
        // Field borrows keep the per-frame path free of allocations.
        let w = &mut self.movement.stat;
        w.reset();
        write_message(w, owner, stat, kind, value);
        match mode {
            SyncMode::Public => {
                for s in self.sessions.values() {
                    srv.send_bytes(s.conn, w.as_slice(), RELIABLE);
                }
            }
            SyncMode::Private => {
                if let Some(s) = self.sessions.get(&owner) {
                    srv.send_bytes(s.conn, w.as_slice(), RELIABLE);
                }
            }
            SyncMode::PrivateAndSpectators => {
                if let Some(s) = self.sessions.get(&owner).filter(|_| !owner_dead) {
                    srv.send_bytes(s.conn, w.as_slice(), RELIABLE);
                }
                match how {
                    Delivery::Frame => {
                        if !self.movement.watchers.is_empty() {
                            self.movement.stamina.push(w.as_slice());
                        }
                    }
                    Delivery::Direct => {
                        for conn in spectators {
                            srv.send_bytes(conn, w.as_slice(), RELIABLE);
                        }
                    }
                }
            }
        }
    }

    /// PlayerStats.Update for one hub: send dirty values, then module logic.
    fn update_hub_stats(&mut self, srv: &mut Server, id: u32, dt: f32) {
        let now = srv.local_time();
        for stat in ALL {
            let Some(s) = self.stats(id).map(|s| s.stats[stat as usize]) else {
                return;
            };
            if s.value_dirty {
                self.deliver(srv, id, stat, MessageType::CurrentValue, Delivery::Frame);
                let s = &mut self.stats_mut(id).stats[stat as usize];
                s.value_dirty = false;
                s.last_sent = s.cur;
            }
            if s.max_dirty {
                self.deliver(srv, id, stat, MessageType::MaxValue, Delivery::Frame);
                self.stats_mut(id).stats[stat as usize].max_dirty = false;
            }
            match stat {
                StatId::Ahp => self.stats_mut(id).update_ahp(dt, true),
                StatId::HumeShield => {
                    let (mut max, regen) = self.hume_provider(srv, id);
                    let stats = self.stats_mut(id);
                    let cur = stats.cur(StatId::HumeShield);
                    let step = regen * dt;
                    let s = &mut stats.stats[StatId::HumeShield as usize];
                    if s.max != max {
                        if stats.hume_override {
                            max = s.max;
                        } else {
                            s.max = max;
                            s.max_dirty = true;
                        }
                    }
                    let next = if step > 0. {
                        (cur < max).then(|| move_towards(cur, max, step))
                    } else {
                        (cur > 0.).then_some(cur + step)
                    };
                    if let Some(value) = next {
                        if let Some((prev, new)) = stats.set(StatId::HumeShield, value, now) {
                            self.hume_changed(srv, id, prev, new);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    /// Every hub's PlayerStats.Update, coalescing Team.Dead deliveries per frame.
    pub(crate) fn update_stats(&mut self, srv: &mut Server, ids: &[u32], dt: f32) {
        self.movement.watchers.clear();
        self.movement.stamina.clear();
        for &id in ids {
            if self.is_dead(id) {
                if let Some(s) = self.sessions.get(&id) {
                    self.movement.watchers.push(s.conn);
                }
            }
        }
        for &id in ids {
            self.update_hub_stats(srv, id, dt);
        }
        if !self.movement.stamina.is_empty() {
            for &conn in &self.movement.watchers {
                srv.send_group(conn, &self.movement.stamina, RELIABLE);
            }
        }
    }
    /// Send a value immediately instead of waiting for the next Update.
    #[allow(dead_code)]
    pub(crate) fn send_stat_now(
        &mut self,
        srv: &mut Server,
        id: u32,
        stat: StatId,
        kind: MessageType,
    ) {
        self.deliver(srv, id, stat, kind, Delivery::Direct);
    }
}

fn move_towards(cur: f32, target: f32, step: f32) -> f32 {
    if (target - cur).abs() <= step {
        target
    } else {
        cur + (target - cur).signum() * step
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn max_health_follows_templates_and_overflow() {
        let mut w = World::new(Default::default(), Default::default(), Default::default());
        let role = |role| PlayerRoleManager {
            role,
            zombie_health: 400,
            ..Default::default()
        };
        assert_eq!(w.max_health(&role(Role::ClassD)), 100.);
        assert_eq!(w.max_health(&role(Role::Scp0492)), 400.);
        assert_eq!(w.max_health(&role(Role::Spectator)), 0.);
        let scp173 = w.max_health(&role(Role::Scp173));
        assert!(scp173 > 100.);
        w.scp_overflow = Some(1.5);
        assert_eq!(w.max_health(&role(Role::Scp173)), scp173 * 1.1);
        assert_eq!(w.max_health(&role(Role::Scientist)), 100.);
    }

    fn message(stat: StatId, kind: MessageType, value: f32) -> Vec<u8> {
        let mut w = NetworkWriter::new();
        write_message(&mut w, 0x01020304, stat, kind, value);
        w.as_slice()[2..].to_vec()
    }

    #[test]
    fn stat_message_fixtures() {
        use MessageType::*;
        let head = [4, 3, 2, 1];
        let fixture = |id: u8, kind: u8, tail: &[u8]| {
            let mut v = head.to_vec();
            v.extend([id, kind]);
            v.extend(tail);
            v
        };
        assert_eq!(
            message(StatId::Health, CurrentValue, 99.2),
            fixture(0, 0, &[100, 0])
        );
        assert_eq!(
            message(StatId::Health, MaxValue, 70000.),
            fixture(0, 1, &[255, 255])
        );
        assert_eq!(
            message(StatId::Ahp, CurrentValue, -3.),
            fixture(1, 0, &[0, 0])
        );
        assert_eq!(
            message(StatId::Stamina, CurrentValue, 0.5),
            fixture(2, 0, &[128])
        );
        assert_eq!(
            message(StatId::Stamina, CurrentValue, 2.),
            fixture(2, 0, &[255])
        );
        assert_eq!(
            message(StatId::AdminFlags, CurrentValue, 3.),
            fixture(3, 0, &[3])
        );
        assert_eq!(
            message(StatId::HumeShield, CurrentValue, 0.1),
            fixture(4, 0, &[1, 0])
        );
        assert_eq!(
            message(StatId::HumeShield, MaxValue, f32::MIN),
            fixture(4, 1, &f32::MIN.to_le_bytes())
        );
        assert_eq!(
            message(StatId::Vigor, CurrentValue, 0.001),
            fixture(5, 0, &[1])
        );
        assert_eq!(
            message(StatId::Essence, CurrentValue, 99.9),
            fixture(6, 0, &[99, 0])
        );
        assert_eq!(
            &{
                let mut w = NetworkWriter::new();
                write_message(&mut w, 0, StatId::Health, CurrentValue, 0.);
                w.into_vec()
            }[..2],
            &message_id(STAT_MESSAGE).to_le_bytes()
        );
    }

    #[test]
    fn dirty_checks_compare_against_last_sent() {
        let mut s = PlayerStats::default();
        s.class_changed(Role::ClassD, 100., true, 0.);
        assert_eq!(s.cur(StatId::Health), 100.);
        for stat in ALL {
            let synced = s.stats[stat as usize];
            assert_eq!(synced.value_dirty, stat != StatId::Ahp, "{stat:?}");
            assert_eq!(synced.max_dirty, stat != StatId::Ahp, "{stat:?}");
        }
        for synced in &mut s.stats {
            synced.value_dirty = false;
            synced.last_sent = synced.cur;
        }
        s.set(StatId::Health, 99.5, 0.);
        assert!(!s.stats[0].value_dirty);
        s.set(StatId::Health, 99., 0.);
        assert!(s.stats[0].value_dirty);
        s.set(StatId::Stamina, 0.999, 0.);
        assert!(!s.stats[2].value_dirty);
        s.set(StatId::Stamina, 0.99, 0.);
        assert!(s.stats[2].value_dirty);
    }

    #[test]
    fn ahp_processes_absorb_and_decay() {
        let mut s = PlayerStats::default();
        s.class_changed(Role::ClassD, 100., true, 0.);
        let first = s.add_ahp(40.);
        assert_eq!(s.cur(StatId::Ahp), 40.);
        assert_eq!(s.max(StatId::Ahp), 75.);
        // Efficacy 0.7: 70 % of the damage is absorbed by the process.
        assert!((s.process_ahp_damage(10.) - 3.).abs() < 1e-5);
        let strong = s.add_ahp_process(100., 100., 0., 1., 5., true);
        assert_eq!(s.ahp_processes()[0].kill_code, strong);
        // The total limit is the largest process limit.
        assert_eq!(s.ahp_processes()[0].amount, 100. - 33.);
        s.update_ahp(1., true);
        assert!((s.ahp_processes()[1].amount - 31.8).abs() < 1e-4);
        assert!(s.kill_ahp_process(first));
        assert!(!s.kill_ahp_process(first));
        s.update_ahp(10., true);
        assert_eq!(s.ahp_processes().len(), 1);
    }

    #[test]
    fn admin_flags_and_hume_overrides() {
        let mut s = PlayerStats::default();
        s.set_flag(admin::NOCLIP, true);
        s.set_flag(admin::GOD_MODE, true);
        s.set_flag(admin::NOCLIP, false);
        assert_eq!(s.flags(), admin::GOD_MODE);
        s.class_changed(Role::Spectator, 0., false, 0.);
        assert_eq!(s.max(StatId::HumeShield), f32::MIN);
        assert!(!s.hume_override);
        assert_eq!(s.flags(), admin::GOD_MODE);
        s.set_max(StatId::HumeShield, 10., 0.);
        assert!(s.hume_override);
        assert_eq!(s.set(StatId::HumeShield, -5., 0.), None);
    }
}
