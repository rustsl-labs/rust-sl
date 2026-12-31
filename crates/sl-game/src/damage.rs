//! Damage handlers: the DamageHandlerBase hierarchy, the DamageHandlers id
//! registry, WriteDamageHandler and death screen serialization, and
//! StandardDamageHandler/AttackerDamageHandler.ApplyDamage over PlayerStats.
use crate::{
    roles::{is_enemy, RoleTypeId as Role, SpawnPoint},
    state::PlayerId,
    stats::{admin, StatId},
    templates::{template, DamageSettings},
    World,
};
use sl_core::Server;
use sl_mirror::{NetworkWriter, WireWrite};
use sl_plugin::{api::Player, events::{Damage, PlayerHurting}, types::DamageKind};

/// DeathTranslations: id and LogLabel. The client localizes the rest by id.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeathTranslation {
    pub id: u8,
    pub label: &'static str,
}
pub mod translations {
    use super::DeathTranslation as T;
    macro_rules! table {
        ($($name:ident = $id:literal, $label:literal;)*) => {
            $(pub const $name: T = T { id: $id, label: $label };)*
            pub const ALL: &[T] = &[$($name),*];
        };
    }
    table! {
        RECONTAINED = 0, "Recontained.";
        WARHEAD = 1, "Vaporized by the Alpha Warhead.";
        SCP049 = 2, "Died to SCP-049.";
        UNKNOWN = 3, "Unknown cause of death.";
        ASPHYXIATED = 4, "Asphyxiated.";
        BLEEDING = 5, "Bleeding.";
        FALLDOWN = 6, "Fall damage.";
        POCKET_DECAY = 7, "Decayed in the Pocket Dimension.";
        DECONTAMINATION = 8, "Melted by a highly corrosive substance.";
        POISONED = 9, "Poison.";
        SCP207 = 10, "SCP-207.";
        SEVERED_HANDS = 11, "Severed Hands from SCP-330.";
        MICRO_HID = 12, "Micro H.I.D.";
        TESLA = 13, "Tesla.";
        EXPLOSION = 14, "Explosion.";
        SCP096 = 15, "Died to SCP-096.";
        SCP173 = 16, "Died to SCP-173.";
        SCP939_LUNGE = 17, "Lunged by SCP-939.";
        ZOMBIE = 18, "Blunt trauma and minor scratches are present on the body.";
        BULLET_WOUNDS = 19, "{0} bullet wounds.";
        CRUSHED = 20, "Crushed.";
        USED_AS_106_BAIT = 21, "Used as bait for SCP-106.";
        FRIENDLY_FIRE_DETECTOR = 22, "Automatically killed for friendly fire.";
        HYPOTHERMIA = 23, "Died to hypothermia.";
        CARDIAC_ARREST = 24, "Died to a heart attack.";
        SCP939_OTHER = 25, "Died to SCP-939.";
        SCP3114_SLAP = 26, "Blunt trauma and minor scratches are present on the body.";
        MARSHMALLOW_MAN = 27, "Killed by Marshmallow Man.";
        SCP1344 = 28, "Died to SCP-1344.";
        SCP1507_PECK = 29, "Pecked by SCP-1507";
        SCP127_BULLETS = 30, "Bullet wounds with organic residue.";
        SCP1509 = 31, "Multiple open wounds with small insects crawling out of them.";
    }
    pub fn by_id(id: u8) -> Option<T> {
        ALL.get(usize::from(id)).copied()
    }
}

/// Footprinting.Footprint: a snapshot of the attacker when the handler was made.
#[derive(Clone, Debug, PartialEq)]
pub struct Footprint {
    /// Net id of the hub; `ReferenceHub == null` once it disconnects.
    pub hub: Option<u32>,
    pub is_set: bool,
    pub net_id: u32,
    /// LifeIdentifier.
    pub life: u32,
    pub role: Role,
    pub unit: u8,
    pub nickname: Option<String>,
}
impl Default for Footprint {
    /// `default(Footprint)`: unset, RoleTypeId 0 and a null nickname.
    fn default() -> Self {
        Self {
            hub: None,
            is_set: false,
            net_id: 0,
            life: 0,
            role: Role::Scp173,
            unit: 0,
            nickname: None,
        }
    }
}
impl Footprint {
    /// `new Footprint(null)`.
    pub fn null() -> Self {
        Self {
            is_set: true,
            role: Role::None,
            nickname: Some("(null)".into()),
            ..Default::default()
        }
    }
}

/// HitboxType.
pub use sl_plugin::types::Hitbox;

/// FirearmDamageHandler fields after the attacker.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Firearm {
    /// Runtime-only constructor arguments, absent from WriteAdditionalData.
    pub penetration: f32,
    pub use_human_hitboxes: bool,
    pub weapon: i8,
    pub ammo: i8,
    pub direction_x: i8,
    pub direction_z: i8,
}

/// Scp096DamageHandler.AttackType.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scp096Attack {
    GateKill,
    SlapLeft,
    SlapRight,
    Charge,
}

/// Only SkinSteal serializes another damage handler.
#[derive(Clone, Debug, PartialEq)]
pub enum Scp3114Attack {
    Slap,
    Strangulation,
    SkinSteal(Box<DamageHandler>),
}

/// One concrete DamageHandlerBase, in DamageHandlers.DefinedConstructors order.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Recontainment,
    Firearm(Firearm),
    Warhead,
    Universal(DeathTranslation),
    Scp(DeathTranslation),
    Scp096(Scp096Attack),
    /// Scp049DamageHandler.AttackType: Instakill, CardiacArrest, Scp0492.
    Scp049(u8),
    MicroHid {
        mode: u8,
        prevent_ragdoll: bool,
    },
    CustomReason(String),
    Explosion {
        kind: u8,
        force: [f32; 3],
    },
    Scp018 {
        ball_velocity: [f32; 3],
    },
    Disruptor {
        state: u8,
    },
    Jailbird {
        direction: [f32; 3],
    },
    /// Scp939DamageType: None 0, Claw 14, LungeTarget 15, LungeSecondary 16.
    Scp939 {
        kind: u8,
        rotation: u8,
        hit: SpawnPoint,
    },
    /// Scp3114DamageHandler.HandlerType and the replaced handler of a skin steal.
    Scp3114 {
        kind: Scp3114Attack,
        starting_ragdoll: bool,
    },
    Scp1507,
    Scp956 {
        velocity: [f32; 3],
    },
    Snowball {
        direction: [f32; 3],
    },
    CustomReasonFirearm {
        translation: u8,
        firearm: Firearm,
    },
    Silent,
    Scp1509 {
        direction: [f32; 3],
    },
    GrayCandy,
    Marshmallow,
    /// Scp953DamageType: None, Slash, Pounce, Grappled.
    Scp953 {
        kind: u8,
        rotation: u8,
    },
    /// TeslaGate.TriggerReason.
    Tesla {
        reason: u8,
    },
}
impl Kind {
    fn firearm(&self) -> Option<&Firearm> {
        match self {
            Self::Firearm(f) | Self::CustomReasonFirearm { firearm: f, .. } => Some(f),
            _ => None,
        }
    }
    /// DamageHandlers.IdsByTypeHash.
    pub fn id(&self) -> u8 {
        use Kind::*;
        match self {
            Recontainment => 0,
            Firearm(_) => 1,
            Warhead => 2,
            Universal(_) => 3,
            Scp(_) => 4,
            Scp096(_) => 5,
            Scp049(_) => 6,
            MicroHid { .. } => 7,
            CustomReason(_) => 8,
            Explosion { .. } => 9,
            Scp018 { .. } => 10,
            Disruptor { .. } => 11,
            Jailbird { .. } => 12,
            Scp939 { .. } => 13,
            Scp3114 { .. } => 14,
            Scp1507 => 15,
            Scp956 { .. } => 16,
            Snowball { .. } => 17,
            CustomReasonFirearm { .. } => 18,
            Silent => 19,
            Scp1509 { .. } => 20,
            GrayCandy => 21,
            Marshmallow => 22,
            Scp953 { .. } => 23,
            Tesla { .. } => 24,
        }
    }
    /// Whether the handler derives from AttackerDamageHandler.
    pub fn has_attacker(&self) -> bool {
        use Kind::*;
        !matches!(
            self,
            Warhead | Universal(_) | CustomReason(_) | Scp956 { .. } | Silent | Tesla { .. }
        )
    }
    /// AttackerDamageHandler.AllowSelfDamage.
    fn allow_self_damage(&self) -> bool {
        use Kind::*;
        match self {
            Recontainment | Explosion { .. } | Scp018 { .. } | Disruptor { .. } => true,
            Snowball { .. } => true,
            MicroHid {
                prevent_ragdoll, ..
            } => *prevent_ragdoll,
            _ => false,
        }
    }
}

/// DamageHandlerBase.HandlerOutput.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Output {
    Nothing,
    Damaged,
    Death,
}

/// A StandardDamageHandler with its runtime state.
#[derive(Clone, Debug, PartialEq)]
pub struct DamageHandler {
    pub kind: Kind,
    pub damage: f32,
    pub attacker: Footprint,
    pub hitbox: Hitbox,
    pub start_velocity: [f32; 3],
    pub force_full_friendly_fire: bool,
    pub friendly_fire: bool,
    pub suicide: bool,
    pub dealt_health: f32,
    pub absorbed_ahp: f32,
    pub absorbed_hume: f32,
}

/// StandardDamageHandler.KillValue.
pub const KILL: f32 = -1.;

/// BodyArmorUtils.ProcessDamage. Penetration is an integer percentage.
fn armored_damage(efficacy: i32, damage: f32, penetration: i32) -> f32 {
    damage * (1. - efficacy as f32 / 100. * (1. - penetration as f32 / 100.))
}

impl DamageHandler {
    pub fn new(kind: Kind, damage: f32, attacker: Footprint) -> Self {
        Self {
            force_full_friendly_fire: matches!(kind, Kind::Marshmallow),
            kind,
            damage,
            attacker,
            hitbox: Hitbox::Body,
            start_velocity: [0.; 3],
            friendly_fire: false,
            suicide: false,
            dealt_health: 0.,
            absorbed_ahp: 0.,
            absorbed_hume: 0.,
        }
    }
    pub fn universal(damage: f32, translation: DeathTranslation) -> Self {
        Self::new(Kind::Universal(translation), damage, Footprint::default())
    }
    pub fn custom_reason(reason: &str, damage: f32) -> Self {
        Self::new(
            Kind::CustomReason(reason.into()),
            damage,
            Footprint::default(),
        )
    }
    pub fn warhead() -> Self {
        Self::new(Kind::Warhead, KILL, Footprint::default())
    }
    pub fn silent() -> Self {
        Self::new(Kind::Silent, KILL, Footprint::default())
    }
    pub fn recontainment(attacker: Footprint) -> Self {
        Self::new(Kind::Recontainment, KILL, attacker)
    }
    pub fn scp(attacker: Footprint, damage: f32, translation: DeathTranslation) -> Self {
        Self::new(Kind::Scp(translation), damage, attacker)
    }
}

impl World {
    /// ExplosionDamageHandler snapshots the vest when the handler is created.
    pub(crate) fn explosion_damage(
        &self,
        victim: u32,
        attacker: Footprint,
        force: [f32; 3],
        damage: f32,
        penetration: i32,
        kind: u8,
    ) -> DamageHandler {
        if penetration == 0 {
            return DamageHandler::new(
                Kind::Explosion {
                    kind: 0,
                    force: [0.; 3],
                },
                0.,
                Footprint::default(),
            );
        }
        let vest = self.body_armor(victim).map_or(0, |a| a.vest);
        DamageHandler::new(
            Kind::Explosion { kind, force },
            armored_damage(vest, damage, penetration),
            attacker,
        )
    }
}

impl DamageHandler {
    pub fn translation(&self) -> Option<DeathTranslation> {
        match &self.kind {
            Kind::Universal(t) | Kind::Scp(t) => Some(*t),
            _ => None,
        }
    }

    /// IDeathRagdollModifier.PreventRagdollSpawn.
    pub fn prevents_ragdoll(&self) -> bool {
        matches!(
            self.kind,
            Kind::Silent
                | Kind::MicroHid {
                    prevent_ragdoll: true,
                    ..
                }
        )
    }
    /// IDeathInventoryModifier.PreventDropInventory.
    pub fn prevents_drop(&self) -> bool {
        matches!(self.kind, Kind::Silent)
    }

    /// DamageHandlerBase.ServerLogsText.
    pub fn logs_text(&self) -> String {
        let nick = self.attacker.nickname.as_deref().unwrap_or("");
        match &self.kind {
            Kind::Universal(t) => t.label.into(),
            Kind::CustomReason(r) => format!("Killed with a custom reason - {r}"),
            Kind::Warhead => "Died to alpha warhead.".into(),
            Kind::Recontainment => format!("Recontained by {nick}"),
            Kind::Explosion { .. } if self.attacker.is_set => {
                format!("{} caused by {nick}", translations::EXPLOSION.label)
            }
            Kind::Explosion { .. } => String::new(),
            Kind::Scp(_) => format!("Died to SCP ({nick}, {:?})", self.attacker.role),
            Kind::Scp096(attack) => {
                let reason = match attack {
                    Scp096Attack::SlapLeft => "Got slapped by SCP-096's left hand",
                    Scp096Attack::SlapRight => "Got slapped by SCP-096's right hand",
                    Scp096Attack::Charge => "Stood in a line of SCP-096's charge",
                    Scp096Attack::GateKill => "Tried to pass through a gate being breached by SCP-096",
                };
                format!("{reason} ({nick}).")
            }
            Kind::Scp049(kind) => {
                let reason = match kind {
                    0 => "Killed directly by SCP-049",
                    1 => "Died to a heart-attack forced by SCP-049",
                    _ => "Terminated by an instance of SCP-049-2",
                };
                format!("{reason} ({nick}).")
            }
            Kind::Firearm(f) | Kind::CustomReasonFirearm { firearm: f, .. } => {
                let weapon = crate::inventory::ItemType::from_i32(f.weapon.into());
                let weapon = weapon.map_or("None".into(), |w| format!("{w:?}"));
                format!("Shot by {nick} with {weapon} to the '{:?}' hitbox.", self.hitbox)
            }
            Kind::Disruptor { .. } => format!("Molecularly disrupted by {nick}"),
            Kind::Jailbird { .. } => format!("Jailbirded by {nick}"),
            Kind::Scp939 { kind, .. } => {
                let kind = match kind {
                    14 => "Claw",
                    15 => "LungeTarget",
                    16 => "LungeSecondary",
                    _ => "None",
                };
                format!("Killed by SCP-939 ({nick}) with {kind}.")
            }
            Kind::Scp3114 { kind, .. } => match kind {
                Scp3114Attack::Slap => "Slap",
                Scp3114Attack::Strangulation => "Strangulation",
                Scp3114Attack::SkinSteal(_) => "SkinSteal",
            }
            .into(),
            Kind::Scp1507 => format!("Pecked by {nick}"),
            Kind::Scp956 { .. } => "Died to SCP-956".into(),
            Kind::Snowball { .. } => format!("Snowballed by {nick}"),
            Kind::Scp1509 { .. } => format!("Stabbed with SCP-1509 by {nick}"),
            Kind::GrayCandy => format!("Metal piped by {nick}"),
            Kind::Marshmallow => translations::MARSHMALLOW_MAN.label.into(),
            Kind::Scp953 { kind, .. } => {
                let kind = ["None", "Slash", "Pounce", "Grappled"][usize::from(*kind).min(3)];
                format!("Killed by SCP-953 ({nick}) with {kind}.")
            }
            Kind::MicroHid {
                prevent_ragdoll: true,
                ..
            } => "MicroHID overcharge".into(),
            Kind::MicroHid { mode, .. } => format!(
                "Deep fried by {nick} with {} using {}",
                translations::MICRO_HID.label,
                ["PrimaryFire", "ChargeFire", "BrokenFire"][usize::from(*mode).min(2)]
            ),
            Kind::Scp018 { .. } => format!("SCP-018 thrown by: {nick}"),
            Kind::Tesla { .. } => translations::TESLA.label.into(),
            Kind::Silent => "Unknown".into(),
        }
    }

    /// DamageHandlerReaderWriter.WriteDamageHandler. `player_id` resolves a
    /// net id to the PlayerId of a hub that still exists.
    pub fn write(&self, w: &mut NetworkWriter, player_id: &dyn Fn(u32) -> Option<i32>) {
        w.write_u8(self.kind.id());
        self.write_additional(w, player_id);
    }
    fn write_standard(&self, w: &mut NetworkWriter, velocity: [f32; 3]) {
        for v in velocity {
            w.write_i16((v * 100.).round_ties_even() as i32 as i16);
        }
    }
    fn write_attacker(
        &self,
        w: &mut NetworkWriter,
        velocity: [f32; 3],
        player_id: &dyn Fn(u32) -> Option<i32>,
    ) {
        self.write_standard(w, velocity);
        let id = self.attacker.hub.and_then(player_id).unwrap_or(0);
        PlayerId(id).write_to(w).unwrap();
    }
    fn write_firearm(
        &self,
        w: &mut NetworkWriter,
        f: &Firearm,
        player_id: &dyn Fn(u32) -> Option<i32>,
    ) {
        self.write_attacker(w, self.start_velocity, player_id);
        w.write_i8(f.weapon);
        w.write_i8(f.ammo);
        w.write_u8(self.hitbox as u8);
        w.write_i8(f.direction_x);
        w.write_i8(f.direction_z);
    }
    fn write_additional(&self, w: &mut NetworkWriter, player_id: &dyn Fn(u32) -> Option<i32>) {
        let v = self.start_velocity;
        match &self.kind {
            Kind::Warhead | Kind::Silent => self.write_standard(w, v),
            Kind::Universal(t) => {
                self.write_standard(w, v);
                w.write_u8(t.id);
            }
            Kind::CustomReason(reason) => {
                self.write_standard(w, v);
                w.write_string(Some(reason)).unwrap();
            }
            Kind::Tesla { reason } => {
                self.write_standard(w, v);
                w.write_u8(*reason);
            }
            // Scp956DamageHandler assigns StartVelocity right before the base write.
            Kind::Scp956 { velocity } => self.write_standard(w, *velocity),
            Kind::Firearm(f) => self.write_firearm(w, f, player_id),
            Kind::CustomReasonFirearm {
                translation,
                firearm,
            } => {
                w.write_u8(*translation);
                self.write_firearm(w, firearm, player_id);
            }
            other => {
                self.write_attacker(w, v, player_id);
                match other {
                    Kind::Scp(t) => w.write_u8(t.id),
                    // Scp096DamageHandler never assigns ScpDamageHandler._translationId.
                    Kind::Scp096(_) => w.write_u8(0),
                    Kind::Scp049(kind) => {
                        w.write_u8(0);
                        w.write_u8(*kind);
                    }
                    Kind::MicroHid {
                        mode,
                        prevent_ragdoll,
                    } => {
                        w.write_u8(*mode);
                        w.write_bool(*prevent_ragdoll);
                    }
                    Kind::Disruptor { state } => w.write_u8(*state),
                    Kind::Scp939 {
                        kind,
                        rotation,
                        hit,
                    } => {
                        w.write_u8(*kind);
                        match kind {
                            15 => w.write_u8(*rotation),
                            16 => hit.write_position(w),
                            _ => {}
                        }
                    }
                    Kind::Scp3114 {
                        kind,
                        starting_ragdoll,
                    } => {
                        w.write_u8(match kind {
                            Scp3114Attack::Slap => 0,
                            Scp3114Attack::Strangulation => 1,
                            Scp3114Attack::SkinSteal(_) => 2,
                        });
                        w.write_bool(*starting_ragdoll);
                        if let Scp3114Attack::SkinSteal(replaced) = kind {
                            replaced.write(w, player_id);
                        }
                    }
                    Kind::Scp953 { kind, rotation } => {
                        w.write_u8(*kind);
                        if *kind == 2 {
                            w.write_u8(*rotation);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// DamageHandlerBase.WriteDeathScreen and its attacker overrides.
    pub fn write_death_screen(
        &self,
        w: &mut NetworkWriter,
        player_id: &dyn Fn(u32) -> Option<i32>,
    ) {
        if self.kind.has_attacker() {
            let role = match self.kind {
                Kind::Scp049(_) if self.attacker.role != Role::Scp0492 => Role::Scp049,
                _ => self.attacker.role,
            };
            w.write_u8(SpectatorSpawnReason::KilledByPlayer as u8);
            w.write_u32(self.attacker.net_id);
            w.write_string(self.attacker.nickname.as_deref()).unwrap();
            w.write_i8(role as i8);
        } else {
            w.write_u8(SpectatorSpawnReason::Other as u8);
            w.write_u32(0);
            self.write(w, player_id);
        }
    }
}

/// SpectatorSpawnReason.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SpectatorSpawnReason {
    None,
    KilledByPlayer,
    Other,
}

/// PlayerEffectsController indices of the IDamageModifierEffect implementations.
mod effects {
    pub const BURNED: usize = 8;
    pub const RAINBOW_TASTE: usize = 27;
    pub const BODYSHOT_REDUCTION: usize = 28;
    pub const DAMAGE_REDUCTION: usize = 29;
    pub const SPAWN_PROTECTED: usize = 35;
    pub const PIT_DEATH: usize = 45;
    pub const MARSHMALLOW: usize = 61;
}
pub(crate) use effects::SPAWN_PROTECTED;

fn normalize_ignore_y(v: [f32; 3]) -> [f32; 3] {
    let len = v[0].hypot(v[2]);
    if len <= 1e-5 {
        return [0.; 3];
    }
    [v[0] / len, 0., v[2] / len]
}
fn normalized(v: [f32; 3]) -> [f32; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len <= 1e-5 {
        return [0.; 3];
    }
    v.map(|c| c / len)
}
fn add(a: [f32; 3], b: [f32; 3], scale: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + b[i] * scale)
}

/// What plugins get to see of a handler.
impl DamageHandler {
    pub(crate) fn source(&self) -> Option<Player> {
        self.attacker.hub.filter(|_| self.kind.has_attacker()).map(Player)
    }
    pub(crate) fn describe(&self) -> Damage {
        Damage {
            kind: DamageKind::from_index(self.kind.id().into()).unwrap_or_default(),
            amount: self.damage,
            hitbox: self.hitbox,
            weapon: crate::achievements::weapon(self),
            reason: self.logs_text(),
        }
    }
}

impl World {
    /// `new Footprint(hub)`.
    pub(crate) fn footprint(&self, id: u32) -> Footprint {
        let Some(role) = self.current_role(id) else {
            return Footprint::null();
        };
        let nick = self
            .get::<crate::state::NicknameSync>(id, 3)
            .map(|n| n.name().to_owned());
        Footprint {
            hub: Some(id),
            is_set: true,
            net_id: id,
            life: role.life,
            role: role.role,
            unit: if role.role.is_human() { role.unit } else { 0 },
            nickname: Some(nick.unwrap_or_default()),
        }
    }
    /// ReferenceHub.PlayerId of a hub that has not been destroyed.
    pub(crate) fn player_id(&self, id: u32) -> Option<i32> {
        self.get::<crate::state::ReferenceHub>(id, 16)
            .map(|h| h.id.0)
    }
    /// FpcExtensionMethods.GetVelocity.
    pub(crate) fn velocity(&self, id: u32) -> [f32; 3] {
        self.motor_velocity(id)
    }
    pub(crate) fn effect(&self, id: u32, index: usize) -> u8 {
        self.get::<crate::state::PlayerEffectsController>(id, 2)
            .map_or(0, |e| e.values[index])
    }
    /// SpawnProtected.CheckPlayer.
    pub(crate) fn spawn_protected(&self, id: u32) -> bool {
        self.auth.config.spawn_protect_enabled && self.effect(id, SPAWN_PROTECTED) != 0
    }

    /// StandardDamageHandler.ProcessDamage: IDamageModifierEffect in effect order.
    fn effect_modifiers(&mut self, srv: &mut Server, id: u32, h: &mut DamageHandler) {
        let rainbow =
            [1., 0.6, 0.4, 0.35][usize::from(self.effect(id, effects::RAINBOW_TASTE)).min(3)];
        if self.effect(id, effects::BURNED) != 0 {
            h.damage *= 0.25 * rainbow + 1.;
        }
        let bodyshot = self.effect(id, effects::BODYSHOT_REDUCTION);
        if bodyshot != 0 && h.hitbox == Hitbox::Body {
            h.damage *= [1., 0.95, 0.9, 0.875, 0.85][usize::from(bodyshot).min(4)];
        }
        let reduction = self.effect(id, effects::DAMAGE_REDUCTION);
        if reduction != 0 {
            h.damage *= 1. - f32::from(reduction) * 0.005;
        }
        if self.effect(id, SPAWN_PROTECTED) != 0 && self.auth.config.spawn_protect_enabled {
            let cancel = if h.kind.has_attacker() {
                h.attacker.hub != Some(id)
            } else {
                self.auth.config.spawn_protect_prevent_all
            };
            if cancel {
                self.send_effect_pulse(srv, id, SPAWN_PROTECTED);
                h.damage = 0.;
            }
        }
        let fall =
            h.translation() == Some(translations::FALLDOWN) && matches!(h.kind, Kind::Universal(_));
        if self.effect(id, effects::PIT_DEATH) != 0 && fall {
            h.damage = 0.;
        }
        if self.resurrected_immune(id) {
            h.damage = 0.;
        }
        self.holiday_damage_modifiers(srv, id, h);
        // AntiScp207 runs in apply_standard.
    }

    fn armor_efficacy(&self, id: u32, hitbox: Hitbox) -> Option<i32> {
        let role = template(self.current_role(id)?.role, self.holiday)?;
        if let Some(DamageSettings::Statue { armor }) = role.damage {
            return Some(armor);
        }
        (role.cls == "HumanRole").then(|| {
            self.body_armor(id).map_or(0, |armor| match hitbox {
                Hitbox::Headshot => armor.helmet,
                Hitbox::Body => armor.vest,
                Hitbox::Limb => 0,
            })
        })
    }

    /// Melee armor and firearm hitboxes precede AttackerDamageHandler.
    /// Firearm armor applies after effects, only to damage beyond Hume Shield.
    fn process_damage(&mut self, srv: &mut Server, id: u32, h: &mut DamageHandler) {
        if let Some(f) = h.kind.firearm() {
            if f.use_human_hitboxes {
                h.damage *= match h.hitbox {
                    Hitbox::Body => 1.,
                    Hitbox::Headshot => 2.,
                    Hitbox::Limb => 0.7,
                };
            } else if self.current_role(id).is_some_and(|r| r.role.is_human()) {
                h.hitbox = Hitbox::Body;
            }
        } else if matches!(
            h.kind,
            Kind::Scp939 { kind: 14, .. } | Kind::Scp953 { kind: 1, .. }
        ) && self.current_role(id).is_some_and(|r| r.role.is_human())
        {
            let penetration = if matches!(h.kind, Kind::Scp939 { .. }) {
                75
            } else {
                100
            };
            h.damage = armored_damage(
                self.body_armor(id).map_or(0, |a| a.vest),
                h.damage,
                penetration,
            );
        }
        if h.kind.has_attacker() {
            let config = &self.auth.config;
            let attacker = h.attacker.hub.filter(|a| self.current_role(*a).is_some());
            if let Some(attacker) = attacker {
                if config.spawn_protect_can_shoot
                    && self.spawn_protected(attacker)
                    && attacker != id
                {
                    h.damage = 0.;
                    return;
                }
            }
            // MarshmallowEffect, the only IFriendlyFireModifier: an evil one is
            // everybody's enemy.
            h.force_full_friendly_fire |= self.effect(id, effects::MARSHMALLOW) != 0 && self.evil_marshmallow(id);
            if id == h.attacker.net_id || h.force_full_friendly_fire {
                if !h.kind.allow_self_damage() && !h.force_full_friendly_fire {
                    h.damage = 0.;
                    return;
                }
                h.suicide = true;
            } else {
                let victim = self.current_role(id).map_or(Role::None, |r| r.role);
                if !is_enemy(h.attacker.role.team(), victim.team()) {
                    let multiplier = if config.friendly_fire {
                        config.friendly_fire_multiplier
                    } else {
                        0.
                    };
                    h.damage *= multiplier;
                    h.friendly_fire = true;
                }
            }
        }
        self.effect_modifiers(srv, id, h);
        if let Some(f) = h.kind.firearm().filter(|_| h.damage > 0.) {
            if let Some(efficacy) = self.armor_efficacy(id, h.hitbox) {
                let shield = crate::clamp(self.stats(id).unwrap().cur(StatId::HumeShield), 0., h.damage);
                let penetration = (f.penetration * 100.).round_ties_even() as i32;
                h.damage = armored_damage(efficacy, h.damage - shield, penetration) + shield;
            }
        }
    }

    /// StandardDamageHandler.ApplyDamage.
    fn apply_standard(&mut self, srv: &mut Server, id: u32, h: &mut DamageHandler) -> Output {
        let v = self.velocity(id);
        h.start_velocity = [v[0], v[1].max(0.), v[2]];
        let now = srv.local_time();
        if h.damage == KILL {
            let stats = self.stats_mut(id);
            stats.set(StatId::Ahp, 0., now);
            stats.set(StatId::Health, 0., now);
            return Output::Death;
        }
        self.process_damage(srv, id, h);
        if h.damage > 0. && self.anti_scp207_save(srv, id, h) {
            h.damage = 0.;
        }
        if h.damage <= 0. {
            return Output::Nothing;
        }
        let stats = self.stats_mut(id);
        let before = stats.cur(StatId::Health);
        let remaining = stats.process_ahp_damage(h.damage);
        h.absorbed_ahp = h.damage - remaining;
        let hume = stats.cur(StatId::HumeShield);
        h.absorbed_hume = hume.min(remaining);
        let left = hume - remaining;
        if left < 0. {
            stats.set(StatId::Health, before + left, now);
        }
        let health = stats.cur(StatId::Health);
        h.dealt_health = before - health;
        self.set_hume(srv, id, left);
        if self.stats(id).unwrap().cur(StatId::Health) <= 0. {
            Output::Death
        } else {
            Output::Damaged
        }
    }

    /// Handlers that subtract health directly (Jailbird, Snowball, Disruptor's second half).
    fn apply_direct(&mut self, srv: &mut Server, id: u32, h: &mut DamageHandler) -> Output {
        let now = srv.local_time();
        let stats = self.stats_mut(id);
        let health = stats.cur(StatId::Health) - h.damage;
        stats.set(StatId::Health, health, now);
        if self.stats(id).unwrap().cur(StatId::Health) <= 0. {
            Output::Death
        } else {
            Output::Damaged
        }
    }

    /// DamageHandlerBase.ApplyDamage for the concrete handler.
    pub(crate) fn apply_damage(
        &mut self,
        srv: &mut Server,
        id: u32,
        h: &mut DamageHandler,
    ) -> Output {
        let role = self.current_role(id).map_or(Role::None, |r| r.role);
        match h.kind.clone() {
            Kind::Explosion { force, .. } => {
                let out = self.apply_standard(srv, id, h);
                h.start_velocity = add(h.start_velocity, force, 1.3);
                out
            }
            Kind::Scp096(attack) => {
                let out = self.apply_standard(srv, id, h);
                let attacker = h
                    .attacker
                    .hub
                    .and_then(|a| Some((a, srv.identity(a)?.position)));
                let Some((attacker, from)) = attacker else {
                    return out;
                };
                let to = srv.identity(id).map_or(from, |i| i.position);
                let dir = normalized(std::array::from_fn(|i| to[i] - from[i]));
                h.start_velocity = match attack {
                    Scp096Attack::Charge => [dir[0] * 8., 3.5, dir[2] * 8.],
                    Scp096Attack::GateKill => [dir[0] * 2., -10., dir[2] * 2.],
                    Scp096Attack::SlapLeft | Scp096Attack::SlapRight => {
                        let yaw = self.motor_yaw(attacker).unwrap_or(0.).to_radians();
                        let (s, c) = yaw.sin_cos();
                        let mut right = [c, 0., -s];
                        if attack == Scp096Attack::SlapLeft {
                            right = right.map(|v| -v);
                        }
                        let v = add(add(right, [s, 0., c], 1.), [0., 1., 0.], 1.);
                        let scale = (crate::unity_random::stream().value() + 1.5) * 3.;
                        v.map(|c| c * scale)
                    }
                };
                out
            }
            Kind::Scp049(_) => {
                let result = self.apply_standard(srv, id, h);
                if result == Output::Death {
                    self.doctors_killed_target(srv, id);
                }
                result
            }
            Kind::Disruptor { state } => {
                if role == Role::Scp0492 {
                    h.damage *= 2.;
                }
                match state {
                    // FiringRapid keeps the fly direction.
                    1 => {
                        let velocity = h.start_velocity;
                        let out = self.apply_standard(srv, id, h);
                        h.start_velocity = velocity;
                        out
                    }
                    // FiringSingle: half through the shields, half straight to health.
                    2 => {
                        let damage = h.damage;
                        h.damage *= 0.5;
                        let out = self.apply_standard(srv, id, h);
                        if out == Output::Death {
                            return out;
                        }
                        h.damage = damage * 0.5;
                        self.process_damage(srv, id, h);
                        if h.damage <= 0. {
                            return out;
                        }
                        let health = self.stats(id).unwrap().cur(StatId::Health);
                        h.dealt_health += health.min(h.damage);
                        self.apply_direct(srv, id, h)
                    }
                    _ => Output::Nothing,
                }
            }
            Kind::Jailbird { direction } | Kind::Snowball { direction } => {
                self.process_damage(srv, id, h);
                if h.damage <= 0. {
                    return Output::Nothing;
                }
                let jailbird = matches!(h.kind, Kind::Jailbird { .. });
                if jailbird && role == Role::Scp0492 {
                    h.damage *= 4.;
                }
                let out = self.apply_direct(srv, id, h);
                let flat = normalize_ignore_y(direction);
                h.start_velocity = if jailbird {
                    add(
                        h.start_velocity,
                        add(flat.map(|c| c * 0.1), [0., 0.02, 0.], 1.),
                        h.damage,
                    )
                } else {
                    add(add(h.start_velocity, flat, 15.), [0., 2., 0.], 1.)
                };
                out
            }
            Kind::Scp018 { ball_velocity } => {
                let out = self.apply_standard(srv, id, h);
                h.start_velocity = ball_velocity.map(|c| c * 0.5);
                out
            }
            Kind::Scp1509 { direction } => {
                use Role::*;
                if matches!(
                    role,
                    Scp0492 | AlphaFlamingo | Flamingo | ZombieFlamingo | Scp953
                ) {
                    h.damage *= 2.;
                }
                let out = self.apply_standard(srv, id, h);
                let flat = normalize_ignore_y(direction);
                let push = add(flat.map(|c| c * 0.05), [0., 0.02, 0.], 1.);
                h.start_velocity = add(h.start_velocity, push, h.damage / 2.);
                if out == Output::Death {
                    if let Some(attacker) = h.attacker.hub {
                        self.scp1509_kill(srv, attacker, id);
                    }
                }
                out
            }
            Kind::Scp956 { velocity } => {
                let out = self.apply_standard(srv, id, h);
                if out == Output::Death {
                    self.scp956_candies(srv, id, velocity);
                }
                out
            }
            _ => self.apply_standard(srv, id, h),
        }
    }

    /// IDamageHandlerProcessingRole.ProcessDamageHandler.
    fn role_process_handler(&self, id: u32, mut h: DamageHandler) -> DamageHandler {
        let Some(role) = self.current_role(id) else {
            return h;
        };
        match role.role {
            Role::Scp106 => {
                let hidden = self.sinkhole_hidden(id);
                let invalid = matches!(
                    h.kind,
                    Kind::Tesla { .. } | Kind::Explosion { .. } | Kind::MicroHid { .. }
                ) || h.kind.firearm().is_some()
                    || (matches!(h.kind, Kind::Scp018 { .. }) && self.motor_stalking(id));
                if hidden && invalid {
                    DamageHandler::new(
                        Kind::Universal(translations::RECONTAINED),
                        0.,
                        Footprint::default(),
                    )
                } else {
                    h
                }
            }
            Role::Scp3114 | Role::Scp953 => {
                match template(role.role, self.holiday).and_then(|t| t.damage.as_ref()) {
                    Some(DamageSettings::Skeleton {
                        explosion,
                        disguised_shield,
                        disguised_health,
                    }) => {
                        h.hitbox = Hitbox::Body;
                        if matches!(h.kind, Kind::Explosion { .. }) {
                            h.damage *= explosion;
                        } else if role.disguise.is_some() && h.kind.firearm().is_some() {
                            h.damage *= if self.stats(id).unwrap().cur(StatId::HumeShield) > 0. {
                                disguised_shield
                            } else {
                                disguised_health
                            };
                        }
                    }
                    Some(DamageSettings::Fox {
                        disguised,
                        early,
                        ..
                    }) if !self.fox_revealed(id) && h.damage > 0. => {
                        h.hitbox = Hitbox::Body;
                        h.damage *= if self.essence_regen_allowed(id) {
                            disguised
                        } else {
                            early
                        };
                    }
                    _ => {}
                }
                h
            }
            _ => h,
        }
    }

    /// PlayerStats.DealDamage.
    pub(crate) fn deal_damage(
        &mut self,
        srv: &mut Server,
        id: u32,
        handler: DamageHandler,
    ) -> bool {
        let Some(stats) = self.stats(id) else {
            return false;
        };
        if self.current_role(id).is_none() || stats.has_flag(admin::GOD_MODE) {
            return false;
        }
        if self.effect(id, SPAWN_PROTECTED) != 0 {
            return false;
        }
        let mut handler = self.role_process_handler(id, handler);
        let (player, attacker) = (Player(id), handler.source());
        if self.wants::<PlayerHurting>() {
            let damage = handler.describe();
            let Some(asked) = ask!(self, srv, PlayerHurting { player, attacker, damage }) else { return false };
            handler.damage = crate::plugins::finite(asked.damage.amount);
        }
        let output = self.apply_damage(srv, id, &mut handler);
        if output == Output::Nothing {
            return false;
        }
        self.on_damaged(srv, id);
        self.damage_objective(srv, id, &handler);
        self.achievements_damaged(srv, id, &handler);
        self.scp127_damaged(srv, id, &handler);
        self.friendly_fire(srv, id, &handler, false);
        self.scp1507_damaged(id, handler.kind.has_attacker().then_some(handler.attacker.hub).flatten());
        self.clouds_owner_damaged(srv, id, handler.kind.has_attacker().then_some(handler.attacker.hub).flatten());
        self.recorders_damaged(srv, id, &handler);
        self.foxes_damaged(srv, id, &handler);
        self.hurt_animation(srv, id, &handler);
        self.protection_damaged(srv, id, &handler);
        self.danger_damaged(id, &handler);
        // Scp173Role.OnDamaged: FirearmDamageHandler plays the hit sound.
        if matches!(handler.kind, Kind::Firearm(_) | Kind::CustomReasonFirearm { .. })
            && self.current_role(id).is_some_and(|r| r.role == Role::Scp173)
        {
            self.scp173_sound(srv, id, crate::movement::SCP173_SOUND_HIT);
        }
        if handler.kind.has_attacker()
            && self
                .current_role(id)
                .is_some_and(|r| r.role == Role::Scp096)
        {
            if let Some(attacker) = handler
                .attacker
                .hub
                .filter(|a| self.current_role(*a).is_some())
            {
                self.target_attacker(srv, id, attacker);
            }
        }
        tell!(self, srv, PlayerHurt { player, attacker, damage: handler.describe() });
        if output == Output::Death {
            return self.kill_player(srv, id, handler);
        }
        true
    }

    /// OnThisPlayerDamaged subscribers and PlayerStats._hurtTimestamp.
    fn on_damaged(&mut self, srv: &mut Server, id: u32) {
        self.interrupt_grip(srv, id);
        let now = srv.local_time();
        let cooldown = self
            .current_role(id)
            .and_then(|r| crate::templates::template(r.role, self.holiday))
            .and_then(|t| t.hume.as_ref())
            .map(|h| h.cooldown);
        // The only IHumeRegenModifier.
        let cooldown = cooldown.filter(|_| self.effect(id, crate::inventory::effects::index::ANOMALOUS_REGENERATION) == 0);
        self.scp1509_damaged(id, now);
        let stats = self.stats_mut(id);
        stats.hurt_timestamp = now;
        // DynamicHumeShieldController.OnDamaged delays regeneration.
        if let Some(cooldown) = cooldown {
            stats.hume_next_regen = now + f64::from(cooldown);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(h: &DamageHandler) -> Vec<u8> {
        let mut w = NetworkWriter::new();
        h.write(&mut w, &|net| (net == 7).then_some(300));
        w.as_slice().to_vec()
    }
    fn attacker() -> Footprint {
        Footprint {
            hub: Some(7),
            is_set: true,
            net_id: 7,
            life: 1,
            role: Role::NtfSergeant,
            unit: 1,
            nickname: Some("Bob".into()),
        }
    }

    #[test]
    fn registry_ids_follow_defined_constructors() {
        let f = Firearm::default();
        let kinds = [
            Kind::Recontainment,
            Kind::Firearm(f.clone()),
            Kind::Warhead,
            Kind::Universal(translations::UNKNOWN),
            Kind::Scp(translations::SCP173),
            Kind::Scp096(Scp096Attack::Charge),
            Kind::Scp049(0),
            Kind::MicroHid {
                mode: 0,
                prevent_ragdoll: false,
            },
            Kind::CustomReason(String::new()),
            Kind::Explosion {
                kind: 0,
                force: [0.; 3],
            },
            Kind::Scp018 {
                ball_velocity: [0.; 3],
            },
            Kind::Disruptor { state: 0 },
            Kind::Jailbird { direction: [0.; 3] },
            Kind::Scp939 {
                kind: 0,
                rotation: 0,
                hit: SpawnPoint::default(),
            },
            Kind::Scp3114 {
                kind: Scp3114Attack::Slap,
                starting_ragdoll: false,
            },
            Kind::Scp1507,
            Kind::Scp956 { velocity: [0.; 3] },
            Kind::Snowball { direction: [0.; 3] },
            Kind::CustomReasonFirearm {
                translation: 0,
                firearm: f,
            },
            Kind::Silent,
            Kind::Scp1509 { direction: [0.; 3] },
            Kind::GrayCandy,
            Kind::Marshmallow,
            Kind::Scp953 {
                kind: 0,
                rotation: 0,
            },
            Kind::Tesla { reason: 0 },
        ];
        for (i, kind) in kinds.iter().enumerate() {
            assert_eq!(usize::from(kind.id()), i);
            let text = DamageHandler::new(kind.clone(), 1., Footprint::default()).logs_text();
            assert!(!text.contains(['{', '[']), "{text}");
        }
        assert_eq!(translations::ALL.len(), 32);
        assert!(translations::ALL
            .iter()
            .enumerate()
            .all(|(i, t)| usize::from(t.id) == i));
    }

    #[test]
    fn handler_wire_fixtures() {
        let mut h = DamageHandler::universal(20., translations::FALLDOWN);
        h.start_velocity = [1.234, 0.5, -0.006];
        assert_eq!(bytes(&h), [3, 123, 0, 50, 0, 255, 255, 6]);

        let h = DamageHandler::custom_reason("hi", KILL);
        assert_eq!(bytes(&h), [8, 0, 0, 0, 0, 0, 0, 3, 0, b'h', b'i']);

        assert_eq!(bytes(&DamageHandler::warhead()), [2, 0, 0, 0, 0, 0, 0]);

        // Attacker player id 300 is 255 + 45.
        let h = DamageHandler::scp(attacker(), 10., translations::SCP173);
        assert_eq!(bytes(&h), [4, 0, 0, 0, 0, 0, 0, 255, 45, 16]);

        let mut gone = attacker();
        gone.hub = Some(8);
        assert_eq!(
            bytes(&DamageHandler::recontainment(gone)),
            [0, 0, 0, 0, 0, 0, 0, 0]
        );

        let mut h = DamageHandler::new(
            Kind::Firearm(Firearm {
                weapon: 24,
                ammo: 19,
                direction_x: -5,
                direction_z: 100,
                ..Default::default()
            }),
            30.,
            attacker(),
        );
        h.hitbox = Hitbox::Headshot;
        assert_eq!(
            bytes(&h),
            [1, 0, 0, 0, 0, 0, 0, 255, 45, 24, 19, 2, 251, 100]
        );

        let h = DamageHandler::new(
            Kind::CustomReasonFirearm {
                translation: 30,
                firearm: Firearm::default(),
            },
            1.,
            Footprint::default(),
        );
        assert_eq!(bytes(&h), [18, 30, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);

        let h = DamageHandler::new(Kind::Scp049(2), 1., attacker());
        assert_eq!(bytes(&h)[9..], [0, 2]);

        let h = DamageHandler::new(
            Kind::MicroHid {
                mode: 1,
                prevent_ragdoll: true,
            },
            1.,
            attacker(),
        );
        assert_eq!(bytes(&h)[9..], [1, 1]);

        let hit = SpawnPoint {
            waypoint: 0,
            ..Default::default()
        };
        let h = DamageHandler::new(
            Kind::Scp939 {
                kind: 16,
                rotation: 9,
                hit,
            },
            1.,
            attacker(),
        );
        assert_eq!(bytes(&h)[9..], [16, 0]);
        let h = DamageHandler::new(
            Kind::Scp939 {
                kind: 15,
                rotation: 9,
                hit,
            },
            1.,
            attacker(),
        );
        assert_eq!(bytes(&h)[9..], [15, 9]);

        for starting_ragdoll in [false, true] {
            let flag = u8::from(starting_ragdoll);
            let encode = |kind| {
                bytes(&DamageHandler::new(
                    Kind::Scp3114 {
                        kind,
                        starting_ragdoll,
                    },
                    1.,
                    attacker(),
                ))
            };
            assert_eq!(encode(Scp3114Attack::Slap)[9..], [0, flag]);
            assert_eq!(encode(Scp3114Attack::Strangulation)[9..], [1, flag]);
            let steal = Scp3114Attack::SkinSteal(Box::new(DamageHandler::warhead()));
            assert_eq!(encode(steal)[9..], [2, flag, 2, 0, 0, 0, 0, 0, 0]);
        }

        let h = DamageHandler::new(
            Kind::Scp953 {
                kind: 2,
                rotation: 77,
            },
            1.,
            attacker(),
        );
        assert_eq!(bytes(&h)[9..], [2, 77]);

        let h = DamageHandler::new(Kind::Tesla { reason: 3 }, 1., Footprint::default());
        assert_eq!(bytes(&h), [24, 0, 0, 0, 0, 0, 0, 3]);

        let h = DamageHandler::new(
            Kind::Scp956 {
                velocity: [0., 9., 0.],
            },
            KILL,
            Footprint::default(),
        );
        assert_eq!(bytes(&h), [16, 0, 0, 132, 3, 0, 0]);

        assert_eq!(bytes(&DamageHandler::silent()), [19, 0, 0, 0, 0, 0, 0]);
        let h = DamageHandler::new(Kind::Scp096(Scp096Attack::Charge), 1., attacker());
        assert_eq!(bytes(&h), [5, 0, 0, 0, 0, 0, 0, 255, 45, 0]);
    }

    #[test]
    fn server_log_texts_name_the_weapon_and_the_attack() {
        let by = Footprint { is_set: true, nickname: Some("Ana".into()), ..Default::default() };
        let text = |kind| DamageHandler::new(kind, 1., by.clone()).logs_text();
        let gun = Firearm { weapon: crate::inventory::ItemType::GunCOM15 as i8, ..Default::default() };
        assert_eq!(text(Kind::Firearm(gun)), "Shot by Ana with GunCOM15 to the 'Body' hitbox.");
        assert_eq!(text(Kind::Scp096(Scp096Attack::Charge)), "Stood in a line of SCP-096's charge (Ana).");
        assert_eq!(text(Kind::Scp953 { kind: 2, rotation: 0 }), "Killed by SCP-953 (Ana) with Pounce.");
        let hid = Kind::MicroHid { mode: 1, prevent_ragdoll: false };
        assert!(text(hid).ends_with(" using ChargeFire"));
    }
    #[test]
    fn death_screens() {
        let mut w = NetworkWriter::new();
        DamageHandler::warhead().write_death_screen(&mut w, &|_| None);
        assert_eq!(w.as_slice(), [2, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0]);

        let mut w = NetworkWriter::new();
        let mut zombie = attacker();
        zombie.role = Role::Scp0492;
        DamageHandler::new(Kind::Scp049(2), 1., zombie.clone())
            .write_death_screen(&mut w, &|_| None);
        assert_eq!(
            w.as_slice(),
            [1, 7, 0, 0, 0, 4, 0, b'B', b'o', b'b', Role::Scp0492 as u8]
        );

        let mut w = NetworkWriter::new();
        let mut other = zombie;
        other.role = Role::Scp173;
        DamageHandler::new(Kind::Scp049(0), 1., other).write_death_screen(&mut w, &|_| None);
        assert_eq!(*w.as_slice().last().unwrap(), Role::Scp049 as u8);

        // default(Footprint) has a null nickname and RoleTypeId 0.
        let mut w = NetworkWriter::new();
        World::new(Default::default(), Default::default(), Default::default())
            .explosion_damage(0, attacker(), [0.; 3], 50., 0, 1)
            .write_death_screen(&mut w, &|_| None);
        assert_eq!(w.as_slice(), [1, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[tokio::test]
    async fn armor_depends_on_attack_hitbox_and_shield_remainder() {
        let config = sl_config::GameConfig {
            spawn_protect_enabled: false,
            ..Default::default()
        };
        let mut l = crate::test_support::Lobby::new(2, config).await;
        let (a, b) = (l.players[0], l.players[1]);
        l.set_role(a, Role::ClassD);
        l.set_role(b, Role::NtfPrivate);
        let attacker = l.world.footprint(a);
        let gun = Firearm {
            penetration: 0.505,
            use_human_hitboxes: true,
            ..Default::default()
        };
        // RoundToInt(50.5) = 50. Combat armor has helmet 80, vest 60.
        for (hitbox, expected) in [
            (Hitbox::Body, 35.),
            (Hitbox::Headshot, 60.),
            (Hitbox::Limb, 35.),
        ] {
            let mut h = DamageHandler::new(Kind::Firearm(gun.clone()), 50., attacker.clone());
            h.hitbox = hitbox;
            l.world.process_damage(&mut l.server, b, &mut h);
            assert!((h.damage - expected).abs() < 1e-5);
        }
        let mut h = DamageHandler::new(
            Kind::Scp939 {
                kind: 14,
                rotation: 0,
                hit: Default::default(),
            },
            40.,
            attacker.clone(),
        );
        l.world.process_damage(&mut l.server, b, &mut h);
        assert_eq!(h.damage, 34.);
        let h = l
            .world
            .explosion_damage(b, attacker.clone(), [0.; 3], 40., 75, 1);
        assert_eq!(h.damage, 34.);
        l.set_role(b, Role::Scp173);
        l.world.set_hume(&mut l.server, b, 20.);
        let mut h = DamageHandler::new(
            Kind::CustomReasonFirearm {
                translation: 30,
                firearm: gun,
            },
            50.,
            attacker,
        );
        l.world.apply_damage(&mut l.server, b, &mut h);
        assert_eq!((h.absorbed_hume, h.dealt_health), (20., 15.));
    }

    #[tokio::test]
    async fn role_processors_run_before_hitboxes_and_preserve_kill_value() {
        let mut l = crate::test_support::Lobby::new(1, Default::default()).await;
        let id = l.players[0];
        l.set_role(id, Role::Scp3114);
        let mut h = l
            .world
            .explosion_damage(id, attacker(), [0.; 3], 100., 100, 1);
        h.hitbox = Hitbox::Headshot;
        let processed = l.world.role_process_handler(id, h.clone());
        assert_eq!((processed.hitbox, processed.damage), (Hitbox::Body, 80.));
        l.set_role(id, Role::Scp953);
        let processed = l.world.role_process_handler(id, h);
        assert_eq!((processed.hitbox, processed.damage), (Hitbox::Body, 50.));
        assert_eq!(
            l.world
                .role_process_handler(id, DamageHandler::warhead())
                .damage,
            KILL
        );
        l.set_role(id, Role::Scp096);
        l.server.begin_frame();
        for state in [crate::Scp096State::Charging, crate::Scp096State::Enraged] {
            l.world.movement_modifiers(id).unwrap().scp096 = state;
            assert_eq!(l.world.hume_provider(&l.server, id).1, 0.);
        }
        l.world.movement_modifiers(id).unwrap().scp096 = crate::Scp096State::Calming;
        assert!(l.world.hume_provider(&l.server, id).1 > 0.);
    }

    #[tokio::test]
    async fn apply_absorbs_shields_and_scales_friendly_fire() {
        use crate::test_support::Lobby;
        let config = sl_config::GameConfig {
            friendly_fire: true,
            ..Default::default()
        };
        let mut l = Lobby::new(3, config).await;
        let [a, b, c] = [l.players[0], l.players[1], l.players[2]];
        l.set_role(a, Role::ClassD);
        l.set_role(b, Role::ClassD);
        l.set_role(c, Role::Scientist);
        let now = l.server.local_time();
        l.world.stats_mut(b).add_ahp(30.);
        let attacker = l.world.footprint(a);
        assert_eq!(attacker.role, Role::ClassD);

        // Same faction: 0.4 of the damage, absorbed by AHP at 70% efficacy first.
        let h = DamageHandler::scp(attacker.clone(), 50., translations::UNKNOWN);
        let mut applied = h.clone();
        assert_eq!(
            l.world.apply_damage(&mut l.server, b, &mut applied),
            Output::Damaged
        );
        assert!(applied.friendly_fire && !applied.suicide);
        assert_eq!(applied.damage, 20.);
        assert_eq!(applied.absorbed_ahp + applied.dealt_health, 20.);
        assert!(applied.absorbed_ahp > 0.);

        // Self damage is refused unless the handler allows it.
        assert!(!l.world.deal_damage(&mut l.server, a, h.clone()));
        assert!(l.world.deal_damage(
            &mut l.server,
            a,
            DamageHandler::recontainment(attacker.clone())
        ));
        assert!(l.world.is_dead(a));

        // Enemies take full damage; god mode and spawn protection block everything.
        let enemy = DamageHandler::scp(l.world.footprint(b), 30., translations::UNKNOWN);
        assert!(l.world.deal_damage(&mut l.server, c, enemy.clone()));
        assert_eq!(l.world.stats(c).unwrap().cur(StatId::Health), 70.);
        l.world.stats_mut(c).set_flag(admin::GOD_MODE, true);
        assert!(!l.world.deal_damage(&mut l.server, c, enemy.clone()));
        l.world.stats_mut(c).set_flag(admin::GOD_MODE, false);
        l.world
            .edit::<crate::state::PlayerEffectsController>(c, 2, 0)
            .change(SPAWN_PROTECTED, 1);
        assert!(!l.world.deal_damage(&mut l.server, c, enemy));
        let _ = now;
    }

    #[tokio::test]
    async fn disabled_friendly_fire_zeroes_team_damage() {
        let mut l = crate::test_support::Lobby::new(2, Default::default()).await;
        let [a, b] = [l.players[0], l.players[1]];
        l.set_role(a, Role::NtfCaptain);
        l.set_role(b, Role::Scientist);
        let h = DamageHandler::scp(l.world.footprint(a), 30., translations::UNKNOWN);
        assert!(!l.world.deal_damage(&mut l.server, b, h));
        assert_eq!(l.world.stats(b).unwrap().cur(StatId::Health), 100.);
        // The lethal kill value ignores teams and empties AHP and health.
        assert!(l
            .world
            .deal_damage(&mut l.server, b, DamageHandler::warhead()));
        assert_eq!(l.world.current_role(b).unwrap().role, Role::Spectator);
    }
}
