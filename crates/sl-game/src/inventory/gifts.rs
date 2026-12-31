//! Christmas.Scp2536: the gifts SCP-2536 hands out and GiftCommand grants.
//! Commands that need the tree fail outside of Christmas.
use super::{
    effects::index::{ANOMALOUS_REGENERATION, ANOMALOUS_TARGET, CARDIAC_ARREST, CORRODING, FOCUSED_VISION, MOVEMENT_BOOST},
    throwables::throwable,
    *,
};
use crate::{
    damage::{translations, DamageHandler},
    inventory::pickups::Info,
    roles::{PlayerRoleManager, RoleChangeReason, RoleTypeId as Role, Team},
    stats::StatId,
};
use rapier3d::prelude::Vector;

type Reply = Result<String, String>;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Gift {
    Tape,
    Naughty,
    NonStandardWeapons,
    TargetFinder,
    Buddy,
    HealthBoost,
    Emergency,
    FlyingCorpse,
    NoPresent,
    TemporaryFocus,
    VigorBoost,
    Zombie,
    LastStand,
    HumeShieldRefresh,
    Throwables,
    KeycardUpgrade,
    MedicalItems,
    StarterCard,
    /// TierOneWeapons to TierFourWeapons.
    Weapons,
    CandyBag,
    AbilityCooldownReset,
    SpeedBoost,
}
/// Scp2536ItemGift.Rewards: items with their weights.
type Rewards = &'static [(ItemType, f32)];
// `None` stays Option::None.
use ItemType::{
    AntiSCP207, Coal, Coin, GrenadeFlash, GrenadeHE, GunA7, GunAK, GunCOM15, GunCOM18, GunCom45, GunCrossvec, GunE11SR,
    GunFRMG0, GunFSP9, GunLogicer, GunRevolver, GunShotgun, Jailbird, KeycardChaosInsurgency,
    KeycardContainmentEngineer, KeycardCustomManagement, KeycardCustomMetalCase, KeycardCustomSite02,
    KeycardCustomTaskForce, KeycardFacilityManager, KeycardGuard, KeycardJanitor, KeycardMTFCaptain,
    KeycardMTFOperative, KeycardMTFPrivate, KeycardO5, KeycardResearchCoordinator, KeycardScientist,
    KeycardZoneManager, Medkit, Painkillers, ParticleDisruptor, Scp021J, SpecialCoal, SurfaceAccessPass, SCP018,
    SCP1507Tape, SCP1853, SCP207, SCP2176, SCP330, SCP500,
};
/// Scp2536GiftController.Gifts, ordered by urgency, with the type names.
const GIFTS: [(Gift, &str, Rewards); 25] = [
    (Gift::Tape, "TAPEGIFT", &[]),
    (
        Gift::Naughty,
        "NAUGHTY",
        &[
            (Coal, 45.), (SpecialCoal, 5.), (GrenadeFlash, 10.), (GrenadeHE, 10.), (SCP018, 10.),
            (ItemType::None, 10.), (Scp021J, 10.),
        ],
    ),
    (
        Gift::NonStandardWeapons,
        "NONSTANDARDWEAPONS",
        &[(ParticleDisruptor, 25.), (Jailbird, 25.), (GunCom45, 10.), (Scp021J, 40.)],
    ),
    (Gift::TargetFinder, "TARGETFINDER", &[]),
    (Gift::Buddy, "BUDDYINABOX", &[]),
    (Gift::HealthBoost, "HEALTHBOOST", &[]),
    (Gift::Emergency, "EMERGENCY", &[(SCP500, 100.), (SCP207, 100.)]),
    (Gift::FlyingCorpse, "FLYINGCORPSE", &[]),
    (Gift::NoPresent, "NOPRESENT", &[]),
    (Gift::TemporaryFocus, "TEMPORARYFOCUS", &[]),
    (Gift::VigorBoost, "VIGORBOOST", &[]),
    (Gift::Zombie, "ZOMBIEINABOX", &[]),
    (Gift::LastStand, "LASTSTAND", &[(GunLogicer, 100.), (SCP500, 100.), (SCP1853, 100.)]),
    (Gift::HumeShieldRefresh, "HUMESHIELDREFRESH", &[]),
    (Gift::Throwables, "THROWABLES", &[(GrenadeHE, 40.), (GrenadeFlash, 45.), (SCP018, 5.), (SCP2176, 10.)]),
    (Gift::KeycardUpgrade, "KEYCARDUPGRADE", &[]),
    (Gift::MedicalItems, "MEDICALITEMS", &[(Medkit, 50.), (Painkillers, 40.), (AntiSCP207, 10.)]),
    (Gift::StarterCard, "STARTERCARD", &[(KeycardJanitor, 50.), (KeycardScientist, 50.)]),
    (Gift::Weapons, "TIERONEWEAPONS", &[(GunCOM15, 50.), (GunCOM18, 50.)]),
    (Gift::Weapons, "TIERTWOWEAPONS", &[(GunFSP9, 30.), (GunCrossvec, 45.), (GunA7, 10.), (GunRevolver, 15.)]),
    (Gift::Weapons, "TIERTHREEWEAPONS", &[(GunE11SR, 35.), (GunAK, 35.), (GunShotgun, 30.)]),
    (Gift::Weapons, "TIERFOURWEAPONS", &[(GunLogicer, 50.), (GunFRMG0, 50.)]),
    (Gift::CandyBag, "CANDYBAGGIFT", &[]),
    (Gift::AbilityCooldownReset, "ABILITYCOOLDOWNRESET", &[]),
    (Gift::SpeedBoost, "SPEEDBOOST", &[]),
];
/// Scp2536AnomalousGiftBase subclasses.
const ANOMALOUS: [Gift; 10] = [
    Gift::TargetFinder, Gift::HealthBoost, Gift::FlyingCorpse, Gift::NoPresent, Gift::TemporaryFocus,
    Gift::VigorBoost, Gift::Zombie, Gift::HumeShieldRefresh, Gift::AbilityCooldownReset, Gift::SpeedBoost,
];

/// CommandProcessor's reply to an exception in a command.
const NULL_REFERENCE: &str = "Command execution failed! Error: System.NullReferenceException: Object reference not set to an instance of an object";
const KEY_NOT_FOUND: &str = "Command execution failed! Error: System.Collections.Generic.KeyNotFoundException: The given key";

#[derive(Default)]
pub(crate) struct Gifts {
    /// Scp2536AnomalousGiftBase.GlobalObtainedBy.
    obtained: Vec<u32>,
    /// Scp2536GiftBase.ObtainedBy of every gift, by its type name.
    obtained_by: Vec<(&'static str, u32)>,
    /// LastStand._hasBeenGranted.
    last_stand: bool,
    /// Emergency.TargetTracker: when SCP-096's targets stop counting.
    targeted: HashMap<u32, f64>,
}
impl Gifts {
    /// Emergency.OnTargetAdded.
    pub(crate) fn enraged(&mut self, target: u32, now: f64) {
        const PERSISTENCE: f64 = 30.;
        self.targeted.insert(target, now + PERSISTENCE);
    }
    /// Scp2536GiftBase.Reset of every gift.
    pub(crate) fn reset(&mut self) {
        self.obtained.clear();
        self.obtained_by.clear();
    }
    pub(crate) fn anomalous_obtained(&self, id: u32) -> bool {
        self.obtained.contains(&id)
    }
    pub(crate) fn role_changed(&mut self, id: u32) {
        self.targeted.remove(&id);
    }
}

/// ITimeLimitedGift: SecondsUntilAvailable and SecondsUntilUnavailable. Two
/// of them end before they begin, so only commands grant those.
fn window(name: &str) -> Option<(f64, f64)> {
    Some(match name {
        "LASTSTAND" => (360., 0.),
        "TIERONEWEAPONS" => (120., 240.),
        "TIERTWOWEAPONS" => (240., 360.),
        "TIERTHREEWEAPONS" => (360., 600.),
        "TIERFOURWEAPONS" => (600., 0.),
        _ => return None,
    })
}
fn is_keycard(kind: ItemType) -> bool {
    (KeycardJanitor as i32..=KeycardO5 as i32).contains(&(kind as i32))
        || matches!(
            kind,
            SurfaceAccessPass | KeycardCustomTaskForce | KeycardCustomSite02 | KeycardCustomManagement | KeycardCustomMetalCase
        )
}
fn pick(outcomes: &[ItemType]) -> ItemType {
    outcomes[crate::unity_random::stream().int(0, outcomes.len() as i32) as usize]
}
/// KeycardUpgrade.UpgradeKeycard.
fn upgraded(card: ItemType) -> ItemType {
    match card {
        KeycardJanitor => pick(&[KeycardZoneManager, KeycardScientist]),
        KeycardScientist => KeycardResearchCoordinator,
        KeycardResearchCoordinator | KeycardContainmentEngineer => KeycardFacilityManager,
        KeycardZoneManager => pick(&[KeycardFacilityManager, KeycardMTFOperative]),
        KeycardGuard | KeycardMTFPrivate => KeycardMTFOperative,
        KeycardMTFOperative => KeycardMTFCaptain,
        _ => KeycardChaosInsurgency,
    }
}
/// Scp2536ItemGift.GenerateRandomReward.
fn random_reward(rewards: Rewards) -> ItemType {
    let mut left = crate::unity_random::stream().float(0., rewards.iter().map(|r| r.1).sum());
    for &(item, weight) in rewards {
        left -= weight;
        if left <= 0. {
            return item;
        }
    }
    rewards.last().map_or(Coin, |r| r.0)
}

impl World {
    /// GiftCommand.
    pub(crate) fn gift_command(&mut self, srv: &mut Server, targets: &[u32], name: Option<&str>) -> Reply {
        let wanted = name.map(str::to_uppercase);
        let found = wanted.and_then(|name| GIFTS.iter().find(|g| g.1.contains(&name)));
        let mut unexpected = false;
        for &id in targets {
            let Some(&(gift, name, rewards)) = found else {
                self.grant_random_gift(srv, id)?;
                continue;
            };
            unexpected = self.grantable(srv, id, gift, name);
            self.grant_gift(srv, id, gift, rewards)?;
        }
        let forced = if unexpected && targets.len() > 1 {
            " Forcefully, as the target didn't meet the expected conditions."
        } else {
            ""
        };
        Ok(format!("Gift granted!{forced}"))
    }

    /// TeleportTreeCommand.
    pub(crate) fn tree_command(&mut self, srv: &mut Server, targets: &[u32]) -> Reply {
        let Some(&target) = targets.first() else {
            return Err("Command execution failed! Error: System.ArgumentOutOfRangeException: Index was out of range. Must be non-negative and less than the size of the collection.\nParameter name: index".into());
        };
        let position = srv.identity(target).map(|i| i.position).filter(|_| self.has_tree()).ok_or(NULL_REFERENCE)?;
        self.move_tree(srv, position, [0., 0., 0., 1.], 0);
        self.prepare_gifts(srv);
        Ok(String::new())
    }

    /// Scp2536GiftController.ServerGrantRandomGift: the first gift, by urgency,
    /// that suits the player.
    pub(crate) fn grant_random_gift(&mut self, srv: &mut Server, id: u32) -> Result<(), String> {
        /// NonStandardWeapons.OverrideWeaponGiftChance.
        const OVERRIDE_CHANCE: i32 = 15;
        // Scp2536Controller.Singleton is null outside of Christmas.
        if !self.has_tree() {
            return Err(NULL_REFERENCE.into());
        }
        let role = self.current_role(id).map_or(Role::None, |r| r.role);
        let scp = role.team() == Team::Scps && role != Role::Scp0492;
        let elapsed = self.round_length(srv);
        for &(gift, name, rewards) in &GIFTS {
            // IgnoredByRandomness.
            if scp != ANOMALOUS.contains(&gift)
                || matches!(gift, Gift::Naughty | Gift::NonStandardWeapons)
                || !self.grantable(srv, id, gift, name)
                || window(name).is_some_and(|(from, to)| elapsed <= from || elapsed >= to)
            {
                continue;
            }
            // NonStandardWeapons.CanOverrideGift.
            let special = crate::unity_random::stream().int(1, 101) <= OVERRIDE_CHANCE && gift == Gift::Weapons;
            let (gift, name, rewards) = if special { GIFTS[2] } else { (gift, name, rewards) };
            let entry = (name, id);
            if !self.inventory.gifts.obtained_by.contains(&entry) {
                self.inventory.gifts.obtained_by.push(entry);
            }
            return self.grant_gift(srv, id, gift, rewards);
        }
        let (gift, _, rewards) = GIFTS[1];
        self.grant_gift(srv, id, gift, rewards)
    }

    /// Scp2536GiftBase.CanBeGranted, which Naughty and TapeGift do not ask.
    fn grantable(&self, srv: &Server, id: u32, gift: Gift, name: &'static str) -> bool {
        (matches!(gift, Gift::Tape | Gift::Naughty) || !self.inventory.gifts.obtained_by.contains(&(name, id)))
            && self.can_be_granted(srv, id, gift)
    }

    /// The CanBeGranted overrides.
    fn can_be_granted(&self, srv: &Server, id: u32, gift: Gift) -> bool {
        const LOW: f32 = 0.4;
        const IN_COMBAT: f64 = 15.;
        /// FacilityZone.Surface.
        const SURFACE: u8 = 4;
        if ANOMALOUS.contains(&gift) && self.inventory.gifts.obtained.contains(&id) {
            return false;
        }
        let role = self.current_role(id).map_or(Role::None, |r| r.role);
        let stat = |stat| self.stats(id).map_or(0., |s| s.normalized(stat));
        let mut items = self.inventory(id).into_iter().flat_map(|i| i.items.iter()).map(|(_, i)| i.kind);
        let now = srv.local_time();
        let waiting = || self.spectators().filter(|&other| other != id).count();
        match gift {
            Gift::Tape => {
                let players = self.hub_ids().into_iter().filter(|&hub| Some(hub) != self.host).count();
                self.holidays.tape.ready(self.round_length(srv), now)
                    && self.available_players(Team::Flamingos).len() as f32 >= players as f32 * 0.5
            }
            Gift::Naughty => {
                crate::unity_random::stream().float(0., 100.) <= 50.
                    && self.inventory.gifts.obtained_by.iter().filter(|o| o.1 == id).count() > 3
            }
            Gift::NonStandardWeapons | Gift::SpeedBoost => true,
            Gift::TargetFinder => (1..=5).contains(&(self.target_count() + self.extra_targets())),
            Gift::Buddy => {
                let human = matches!(role.team(), Team::ClassD | Team::ChaosInsurgency | Team::FoundationForces | Team::Scientists);
                let mut others = self.hub_ids().into_iter().filter(|&other| other != id);
                human
                    && !others.any(|other| self.current_role(other).is_some_and(|r| r.role.team() == role.team()))
                    && waiting() < 2
            }
            Gift::HealthBoost => stat(StatId::Health) <= LOW,
            Gift::Emergency => {
                self.effect(id, CARDIAC_ARREST) != 0
                    || self.effect(id, CORRODING) != 0
                    || self.inventory.gifts.targeted.get(&id).is_some_and(|&until| now <= until)
                    || self.warhead_in_progress() && self.gift_zone(srv, id) != Some(SURFACE)
            }
            Gift::FlyingCorpse => {
                role == Role::Scp3114 && self.current_role(id).is_some_and(|r| r.disguise.is_none())
            }
            Gift::NoPresent => role == Role::Scp096,
            Gift::TemporaryFocus => role == Role::Scp939,
            Gift::VigorBoost => role == Role::Scp106 && stat(StatId::Vigor) <= LOW,
            Gift::Zombie => {
                let zombie = |other: &u32| {
                    self.current_role(*other).is_some_and(|r| matches!(r.role, Role::Scp0492 | Role::ZombieFlamingo))
                };
                role == Role::Scp049 && !self.hub_ids().iter().any(zombie) && waiting() >= 1
            }
            Gift::LastStand => {
                let faction = role.team().faction();
                let same = |id: &u32| self.current_role(*id).is_some_and(|r| r.role.team().faction() == faction);
                !self.inventory.gifts.last_stand && self.hub_ids().iter().filter(|id| same(id)).count() <= 3
            }
            Gift::HumeShieldRefresh => {
                self.stats(id).is_some_and(|s| now - s.hurt_timestamp <= IN_COMBAT) && stat(StatId::HumeShield) <= LOW
            }
            Gift::Throwables => !items.any(|kind| throwable(kind).is_some()),
            Gift::KeycardUpgrade => items.any(|k| is_keycard(k) && !(8..=11).contains(&(k as i32))),
            Gift::MedicalItems => stat(StatId::Health) <= 0.5,
            Gift::StarterCard => !items.any(is_keycard),
            Gift::Weapons => {
                /// ItemCategory.Firearm.
                const FIREARM: u8 = 4;
                let held = items.filter(|&k| template(k).is_some_and(|t| t.firearm.is_some())).count();
                (held as i32) < self.category_limit(id, FIREARM).into()
            }
            Gift::CandyBag => !items.any(|kind| kind == SCP330),
            Gift::AbilityCooldownReset => self.ability_cooldowns(id, now),
        }
    }

    /// ReferenceHub.GetCurrentZone.
    fn gift_zone(&self, srv: &Server, id: u32) -> Option<u8> {
        let room = self.layout.room_at(srv.identity(id)?.position)?;
        Some(self.layout.zone_of(room))
    }

    /// ServerAddItem(Scp2536) followed by GrantAmmoReward, which dereferences
    /// the missing item of a full inventory.
    fn add_gift(&mut self, srv: &mut Server, id: u32, kind: ItemType) -> Result<(), String> {
        let added = self.server_add_item_reason(srv, id, kind, AddReason::Scp2536, 0).ok_or(NULL_REFERENCE)?;
        if let Some((ammo, amount)) = self.firearm_ammo_max(added, kind) {
            self.server_add_ammo(id, ammo, amount);
        }
        Ok(())
    }

    /// The ServerGrant overrides.
    fn grant_gift(&mut self, srv: &mut Server, id: u32, gift: Gift, rewards: Rewards) -> Result<(), String> {
        const EVIL_BOTTLE: i32 = 40;
        if ANOMALOUS.contains(&gift) {
            self.inventory.gifts.obtained.push(id);
        }
        match gift {
            Gift::Tape => {
                self.holidays.tape.given(srv.local_time());
                self.server_add_item_reason(srv, id, SCP1507Tape, AddReason::Scp2536, 0);
            }
            Gift::Naughty => match random_reward(rewards) {
                kind @ (GrenadeHE | GrenadeFlash) => self.drop_live(srv, id, kind, None),
                SCP018 => {
                    for _ in 0..3 {
                        let direction = crate::unity_random::stream().on_unit_sphere();
                        self.drop_live(srv, id, SCP018, Some(direction * 15.));
                    }
                }
                ItemType::None => self.pinata_behind(srv, id),
                kind => self.add_gift(srv, id, kind)?,
            },
            Gift::NonStandardWeapons | Gift::MedicalItems | Gift::StarterCard | Gift::Weapons => {
                self.add_gift(srv, id, random_reward(rewards))?;
            }
            Gift::Throwables => {
                self.server_add_item_reason(srv, id, random_reward(rewards), AddReason::Scp2536, 0);
            }
            Gift::LastStand => {
                self.inventory.gifts.last_stand = true;
                self.add_gift(srv, id, random_reward(rewards))?;
                if crate::unity_random::stream().int(1, 101) > EVIL_BOTTLE {
                    self.server_add_item_reason(srv, id, Scp021J, AddReason::Scp2536, 0);
                }
            }
            Gift::Emergency => {
                for &(kind, _) in rewards {
                    let last = self.inventory(id).filter(|i| i.items.len() >= MAX_SLOTS).and_then(|i| i.items.iter().last());
                    if let Some(serial) = last.map(|(serial, _)| serial) {
                        self.server_drop_item(srv, id, serial);
                    }
                    self.add_gift(srv, id, kind)?;
                }
            }
            Gift::KeycardUpgrade => {
                let card = self.inventory(id).and_then(|i| i.items.iter().find(|(_, i)| is_keycard(i.kind)));
                let Some((serial, kind)) = card.map(|(serial, i)| (serial, i.kind)) else {
                    return Ok(());
                };
                let next = upgraded(kind);
                self.server_remove_item(srv, id, serial);
                self.add_gift(srv, id, next)?;
            }
            Gift::CandyBag => {
                for _ in 0..6 {
                    // The black candy roll is overwritten by the pink one.
                    if crate::unity_random::stream().float(0., 100.) > 10. {
                        scp330::random_candy(self.holiday);
                    }
                    let kind = if crate::unity_random::stream().float(0., 100.) <= 5. {
                        scp330::candy::PINK
                    } else {
                        scp330::random_candy(self.holiday)
                    };
                    self.try_add_candy(srv, id, kind);
                }
            }
            Gift::TargetFinder => {
                // ApplyEffect is bound to the tree. Its loop never yields, so
                // it spends its fifteen seconds in one frame.
                if !self.has_tree() {
                    return Err(NULL_REFERENCE.into());
                }
                for other in self.hub_ids() {
                    let team = self.current_role(other).map_or(Team::Dead, |r| r.role.team());
                    if !matches!(team, Team::Scps | Team::Dead) && self.effect(other, ANOMALOUS_TARGET) == 0 {
                        self.set_timed_effect(other, ANOMALOUS_TARGET, 1, 15.);
                    }
                }
            }
            Gift::Buddy => {
                let role = self.current_role(id).map_or(Role::None, |r| r.role);
                if self.movement.active(id) {
                    let buddy = match role.team() {
                        Team::ClassD | Team::ChaosInsurgency => Role::ChaosFlamingo,
                        Team::FoundationForces | Team::Scientists => Role::NtfFlamingo,
                        team => {
                            let team = if team == Team::Scps { "SCPs".into() } else { format!("{team:?}") };
                            return Err(format!("{KEY_NOT_FOUND} '{team}' was not present in the dictionary."));
                        }
                    };
                    self.spawn_beside(srv, id, buddy, role.team(), 2);
                }
            }
            Gift::Zombie => self.spawn_beside(srv, id, Role::Scp0492, Team::Scps, 1),
            Gift::HealthBoost => {
                let stats = self.stats_mut(id);
                stats.heal(stats.max(StatId::Health) * 0.15);
            }
            Gift::FlyingCorpse => self.flying_corpse(srv, id),
            Gift::NoPresent => {
                if self.current_role(id).is_some_and(|r| r.role == Role::Scp096) {
                    self.try_enable_rage_input(srv, id, 15.);
                }
            }
            Gift::TemporaryFocus => self.enable_effect_for(id, FOCUSED_VISION, 1, 40.),
            Gift::HumeShieldRefresh => self.enable_effect_for(id, ANOMALOUS_REGENERATION, 1, 20.),
            Gift::SpeedBoost => self.set_timed_effect(id, MOVEMENT_BOOST, 30, 25.),
            Gift::VigorBoost => {
                let stats = self.stats_mut(id);
                stats.set(StatId::Vigor, stats.max(StatId::Vigor), 0.);
            }
            Gift::AbilityCooldownReset => self.clear_ability_cooldowns(srv, id),
        }
        Ok(())
    }

    /// PlayerEffectsController.EnableEffect(duration): the intensity only rises.
    pub(super) fn enable_effect_for(&mut self, id: u32, index: usize, intensity: u8, duration: f32) {
        let intensity = self.effect(id, index).max(intensity);
        self.set_timed_effect(id, index, intensity, duration);
    }

    /// Naughty.SpawnProjectile at the player's feet.
    fn drop_live(&mut self, srv: &mut Server, id: u32, kind: ItemType, velocity: Option<Vector<f32>>) {
        let Some(projectile) = throwable(kind).and_then(|t| t.projectile.as_ref()) else {
            return;
        };
        let Some(position) = srv.identity(id).map(|i| i.position) else {
            return;
        };
        let info = Info {
            kind,
            serial: self.inventory.next_serial(),
            weight: template(kind).map_or(1., |t| t.weight),
            flags: Info::LOCKED,
        };
        let Some(net) = self.spawn_pickup_prefab(srv, projectile.asset, info, position, [0., 0., 0., 1.], |_| {}) else {
            return;
        };
        let owner = self.footprint(id);
        match velocity {
            // Only the grenades call ServerActivate.
            None => self.projectile_thrown(srv, net, owner),
            Some(velocity) => {
                self.set_projectile_owner(net, owner);
                if let Some(body) = self.inventory.pickups.bodies.get_mut(&net) {
                    body.velocity = velocity;
                    body.wake();
                }
            }
        }
    }

    /// The respawns of BuddyInABox and ZombieInABox.
    fn spawn_beside(&mut self, srv: &mut Server, id: u32, role: Role, team: Team, count: usize) {
        const DISTANCE: f32 = 3.;
        const USE_SPAWNPOINT: u8 = 2;
        let Some((_, look)) = self.camera_pose(srv, id).filter(|_| self.movement.active(id)) else {
            return;
        };
        let forward: [f32; 3] = (look * Vector::z()).into();
        let position = srv.identity(id).map(|i| i.position).unwrap_or_default();
        for other in self.available_players(team).into_iter().take(count) {
            let reason = RoleChangeReason::ItemUsage;
            let role = PlayerRoleManager { role, reason, flags: !USE_SPAWNPOINT, ..Default::default() };
            self.server_set_role(srv, other, role);
            if !self.movement.active(other) {
                continue;
            }
            let safe = self.safe_position_towards(other, position, forward, DISTANCE);
            let [x, y, z]: [f32; 3] = std::array::from_fn(|i| position[i] - safe[i]);
            let pitch = (-y).atan2(x.hypot(z)).to_degrees();
            self.override_position(srv, other, safe);
            self.override_fpc_rotation(srv, other, [pitch.rem_euclid(360.), x.atan2(z).to_degrees().rem_euclid(360.)]);
        }
    }

    /// FlyingCorpse.ServerGrant. The impulse only moves the server's
    /// rigidbodies, which are not synchronized.
    fn flying_corpse(&mut self, srv: &mut Server, id: u32) {
        const DISTANCE: f32 = 6.05;
        const HEIGHT: f32 = 0.5;
        const SCALE: f32 = 0.75;
        const ROLES: [Role; 8] = [
            Role::NtfPrivate, Role::NtfSergeant, Role::NtfCaptain, Role::NtfSpecialist, Role::ChaosMarauder,
            Role::ChaosRepressor, Role::ChaosRifleman, Role::ChaosConscript,
        ];
        let Some((camera, look)) = self.camera_pose(srv, id) else {
            return;
        };
        let mask = crate::layout::geometry::HITREG;
        let motion = look * Vector::z() * DISTANCE;
        let Some(hit) = self.layout.scene.raycast_hit(camera.into(), motion, mask) else {
            return;
        };
        let at = hit.point + Vector::y() * HEIGHT;
        let facing = at - (camera + Vector::y() * 5.);
        let rotation = rapier3d::na::UnitQuaternion::face_towards(&facing, &Vector::y());
        let role = ROLES[crate::unity_random::stream().int(0, ROLES.len() as i32) as usize];
        let handler = DamageHandler::universal(0., translations::ASPHYXIATED);
        const IMPULSE: f32 = -7.;
        if let Some(net) = self.spawn_loose_body(srv, id, role, &handler, (at.into(), rotation.coords.into()), SCALE) {
            self.deaths.rigs.push(net, rotation * Vector::z() * IMPULSE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{round::CommandSender, test_support::Lobby};

    async fn lobby(count: usize) -> (Lobby, u32) {
        let mut l = Lobby::new(count, Default::default()).await;
        let a = l.players[0];
        l.set_role(a, Role::ClassD);
        (l, a)
    }
    fn gift(l: &mut Lobby, id: u32, name: &str) -> (bool, String) {
        let player = l.world.player_id(id).unwrap().to_string();
        l.world.player_command(&mut l.server, CommandSender::Console, "gift", &[&player, name]).unwrap()
    }
    fn items(l: &Lobby, id: u32) -> Vec<ItemType> {
        l.world.inventory(id).unwrap().items.iter().map(|(_, i)| i.kind).collect()
    }

    #[test]
    fn gifts_keep_the_urgency_order_for_partial_names() {
        let find = |name: &str| GIFTS.iter().find(|g| g.1.contains(name)).unwrap().1;
        assert_eq!(find("TIER"), "TIERONEWEAPONS");
        assert_eq!(find("WEAPONS"), "NONSTANDARDWEAPONS");
        assert_eq!(find("BOX"), "BUDDYINABOX");
        assert_eq!(upgraded(KeycardGuard), KeycardMTFOperative);
        assert_eq!(upgraded(KeycardMTFCaptain), KeycardChaosInsurgency);
    }

    #[tokio::test]
    async fn item_gifts_reach_the_player() {
        let (mut l, a) = lobby(1).await;
        assert_eq!(gift(&mut l, a, "tierfour"), (true, "Gift granted!".into()));
        let kind = items(&l, a)[0];
        assert!(matches!(kind, GunLogicer | GunFRMG0));
        assert!(l.world.inventory(a).unwrap().cur_ammo(primary_ammo(kind).unwrap()) > 0);
        l.world.server_add_item(&mut l.server, a, KeycardGuard);
        gift(&mut l, a, "keycardup");
        assert!(items(&l, a).contains(&KeycardMTFOperative) && !items(&l, a).contains(&KeycardGuard));
        gift(&mut l, a, "candybag");
        let bag = l.world.inventory(a).unwrap().items.iter().find(|(_, i)| i.kind == SCP330).unwrap().0;
        assert_eq!(l.world.bag_candies(bag).len(), 6);
        while l.world.server_add_item(&mut l.server, a, Coin).is_some() {}
        // A full inventory drops its last item for each reward, so SCP-500
        // makes room for SCP-207.
        gift(&mut l, a, "emergency");
        assert!(!items(&l, a).contains(&SCP500) && items(&l, a).contains(&SCP207));
        assert_eq!(items(&l, a).len(), MAX_SLOTS);
        assert_eq!(gift(&mut l, a, "medical"), (false, NULL_REFERENCE.into()));
        assert_eq!(gift(&mut l, a, "no such gift"), (false, NULL_REFERENCE.into()));
    }

    #[tokio::test]
    async fn anomalous_gifts_help_scps() {
        let (mut l, a) = lobby(2).await;
        let b = l.players[1];
        l.set_role(a, Role::Scp049);
        l.set_role(b, Role::Spectator);
        l.world.stats_mut(a).set(StatId::Health, 100., 0.);
        let max = l.world.stats(a).unwrap().max(StatId::Health);
        assert!(gift(&mut l, a, "health").0);
        assert_eq!(l.world.stats(a).unwrap().cur(StatId::Health), 100. + max * 0.15);
        l.world.uptime += 60.;
        assert!(gift(&mut l, a, "zombie").0);
        assert_eq!(l.world.current_role(b).unwrap().role, Role::Scp0492);
        let at = |l: &Lobby, id| Vector::from(l.server.identity(id).unwrap().position);
        assert!((at(&l, a) - at(&l, b)).norm() < 5.);
        gift(&mut l, a, "speed");
        assert_eq!(l.world.effect(a, MOVEMENT_BOOST), 30);
        l.world.set_hume(&mut l.server, a, 1.);
        // Hurt before the clock of the test began.
        l.world.stats_mut(a).hume_next_regen = -1.;
        gift(&mut l, a, "humeshield");
        assert_eq!(l.world.effect(a, ANOMALOUS_REGENERATION), 1);
        l.world.update_item_effects(&mut l.server, 0.);
        let shield = |l: &Lobby| (l.world.stats(a).unwrap().cur(StatId::HumeShield), l.world.role_shield(&l.server, a).unwrap());
        let (cur, (max, regen)) = shield(&l);
        assert!(cur == max && max > 1. && regen > 0.);
        // It comes back while somebody shoots.
        l.world.deal_damage(&mut l.server, a, crate::damage::DamageHandler::custom_reason("test", 5.));
        assert!(shield(&l).0 < max && shield(&l).1 .1 > 0.);
        l.world.server_set_effect(a, ANOMALOUS_REGENERATION, 0);
        l.world.deal_damage(&mut l.server, a, crate::damage::DamageHandler::custom_reason("test", 5.));
        assert_eq!(shield(&l).1 .1, 0.);
        assert!(!l.world.can_be_granted(&l.server, a, Gift::SpeedBoost));
        assert_eq!(gift(&mut l, a, "targetfinder").1, NULL_REFERENCE);
    }

    #[tokio::test]
    async fn random_gifts_follow_urgency_time_and_history() {
        let mut l = Lobby::christmas(2, 1).await;
        let (a, b) = (l.players[0], l.players[1]);
        l.set_role(a, Role::ClassD);
        l.set_role(b, Role::Scp173);
        l.world.force_round_start(&mut l.server);
        let start = |l: &mut Lobby, seconds: f64| {
            let lobby = l.world.lobby.as_ref().unwrap().net_id;
            let now = l.server.local_time();
            l.world.edit::<crate::state::RoundStart>(lobby, 0, 0).timestamp = now - seconds;
        };
        // Nobody spectates: a friend arrives before anything else, then the
        // gifts of urgency five in their order.
        start(&mut l, 60.);
        let names = |l: &Lobby, id| {
            let all = l.world.inventory.gifts.obtained_by.iter();
            all.filter(|o| o.1 == id).map(|o| o.0).collect::<Vec<_>>()
        };
        for _ in 0..3 {
            l.world.grant_random_gift(&mut l.server, a).unwrap();
        }
        assert_eq!(names(&l, a), ["BUDDYINABOX", "THROWABLES", "STARTERCARD"]);
        // Tier one from two to four minutes, unless a special weapon replaces it.
        start(&mut l, 130.);
        l.world.grant_random_gift(&mut l.server, a).unwrap();
        let fourth = names(&l, a)[3];
        assert!(matches!(fourth, "KEYCARDUPGRADE" | "TIERONEWEAPONS" | "NONSTANDARDWEAPONS"), "{fourth}");
        // SCPs only get anomalous gifts, once between two visits.
        l.world.grant_random_gift(&mut l.server, b).unwrap();
        assert_eq!(names(&l, b).len(), 1);
        assert!(l.world.inventory.gifts.anomalous_obtained(b));
        l.world.prepare_gifts(&mut l.server);
        assert!(names(&l, a).is_empty() && !l.world.inventory.gifts.anomalous_obtained(b));
        assert_eq!(window("TIERFOURWEAPONS"), Some((600., 0.)));
    }

    #[tokio::test]
    async fn commands_use_the_tree_of_christmas() {
        let mut l = Lobby::christmas(2, 1).await;
        let (a, b) = (l.players[0], l.players[1]);
        l.set_role(a, Role::ClassD);
        l.set_role(b, Role::Scp049);
        assert_eq!(l.world.gift_command(&mut l.server, &[a], None).unwrap(), "Gift granted!");
        assert_eq!(l.world.tree_command(&mut l.server, &[a]).unwrap(), "");
        l.world.gift_command(&mut l.server, &[b], Some("targetfinder")).unwrap();
        assert_eq!((l.world.effect(a, ANOMALOUS_TARGET), l.world.effect(b, ANOMALOUS_TARGET)), (1, 0));
    }

    #[tokio::test]
    async fn cooldown_gift_clears_the_role_abilities() {
        for role in [Role::Scp173, Role::Scp939, Role::Scp049, Role::Scp096] {
            let (mut l, a) = lobby(1).await;
            l.set_role(a, role);
            let now = l.server.local_time();
            l.world.start_ability_cooldowns(a, now);
            assert!(l.world.can_be_granted(&l.server, a, Gift::AbilityCooldownReset), "{role:?}");
            assert!(gift(&mut l, a, "cooldown").0);
            // AbilityCooldown.Clear leaves NextUse at one second.
            assert!(!l.world.ability_cooldowns(a, now + 1.), "{role:?}");
        }
    }
}
