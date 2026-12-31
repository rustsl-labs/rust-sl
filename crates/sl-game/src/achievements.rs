//! Achievements.Handlers: what the server unlocks for its players. Hawkeye and
//! T-Minus are unlocked by the client itself.
use crate::{HashMap, HashSet};
use crate::{
    damage::{translations, DamageHandler, Kind},
    inventory::{effects::index, ItemType},
    roles::{is_enemy, RoleChangeReason, RoleTypeId as Role, Team},
    round::LeadingTeam,
    World,
};
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, NetworkWriter};
use sl_plugin::api::Player;
use Name::*;

/// AchievementName.
pub(crate) use sl_plugin::types::Achievement as Name;

/// ExplosionType.
mod explosion {
    pub const GRENADE: u8 = 0;
    pub const SCP018: u8 = 1;
    pub const DISRUPTOR: u8 = 4;
    pub const JAILBIRD: u8 = 5;
}
const ITEM_KEYCARD: u8 = 1;
const ITEM_SCP: u8 = 6;

/// The static dictionaries of the handlers, cleared by OnRoundStarted.
#[derive(Default)]
pub(crate) struct Achievements {
    /// ArmyOfOneHandler.Kills.
    army: HashMap<u32, Vec<ItemType>>,
    /// BePoliteBeEfficientHandler: Timers and Kills, then AlreadyAchieved.
    polite: HashMap<u32, (f64, u32)>,
    polite_done: HashSet<u32>,
    /// EscapeHandler._escapeFired.
    escaped: bool,
    /// HatsOffToYouHandler.Timers.
    hats: HashMap<u32, f64>,
    /// JustResourcesHandler._interactedPlayers.
    resources: HashSet<u32>,
    /// SimpleTriggerModule.SyncData: whether held, and PressTime.
    triggers: HashMap<u16, (bool, f64)>,
    /// LMGGHandler: LastHeldTime and KillsSinceHeld.
    lmgg_held: HashMap<u32, f64>,
    lmgg_kills: HashMap<u32, u32>,
    /// MelancholyOfDecayHandler.TimeframesPerNetId.
    decay: HashMap<u32, f64>,
    /// RuleBreakerHandler.CandiesEaten.
    candies: HashMap<u32, u32>,
    /// TrilateralTerminationHandler.Kills.
    trilateral: HashMap<u32, u32>,
    /// TurnThemAllHandler._healedPlayers. `_alreadyAchieved` is never set.
    healed: u32,
    #[cfg(test)]
    pub sent: Vec<(u32, Name)>,
}

impl Achievements {
    /// SimpleTriggerModule.ClientProcessRpcTemplate on the host.
    pub(crate) fn trigger(&mut self, serial: u16, held: bool, now: f64) {
        let data = self.triggers.entry(serial).or_default();
        if data.0 != held {
            data.0 = held;
            if held {
                data.1 = now;
            }
        }
    }
    /// ReferenceHub keys die with their hub.
    pub(crate) fn forget(&mut self, id: u32) {
        self.army.remove(&id);
        self.polite.remove(&id);
        self.hats.remove(&id);
        self.lmgg_held.remove(&id);
        self.lmgg_kills.remove(&id);
        self.candies.remove(&id);
        self.trilateral.remove(&id);
    }
}

/// The firearm that did the damage.
pub(crate) fn weapon(handler: &DamageHandler) -> Option<ItemType> {
    match &handler.kind {
        Kind::Firearm(f) | Kind::CustomReasonFirearm { firearm: f, .. } => {
            ItemType::all().find(|&t| t as i32 == i32::from(f.weapon))
        }
        _ => None,
    }
}

impl World {
    /// AchievementHandlerBase.ServerAchieve.
    pub(crate) fn achieve(&mut self, srv: &mut Server, id: u32, name: Name) {
        if !self.scene_config.achievements_enabled() {
            return;
        }
        // The host never receives one.
        let Some(session) = self.sessions.get(&id) else {
            return;
        };
        let mut w = NetworkWriter::new();
        w.write_u16(const { message_id("Achievements.AchievementManager+AchievementMessage") });
        w.write_u8(name as u8);
        srv.send_bytes(session.conn, w.as_slice(), RELIABLE);
        #[cfg(test)]
        self.achievements.sent.push((id, name));
        tell!(self, srv, PlayerGotAchievement { player: Player(id), achievement: name });
    }

    fn holds(&self, id: u32, matches: impl Fn(ItemType) -> bool) -> bool {
        let serial = self.held_serial(id);
        self.inventory(id)
            .and_then(|i| i.items.get(serial))
            .is_some_and(|i| matches(i.kind))
    }
    fn role_of(&self, id: u32) -> Role {
        self.current_role(id).map_or(Role::None, |r| r.role)
    }

    /// The PlayerStats.OnAnyPlayerDied subscribers, before the role changes.
    pub(crate) fn achievements_died(&mut self, srv: &mut Server, victim: u32, handler: &DamageHandler) {
        let now = srv.local_time();
        let role = self.role_of(victim);
        let explosion = match handler.kind {
            Kind::Explosion { kind, .. } => Some(kind),
            _ => None,
        };
        let scp018 = matches!(handler.kind, Kind::Scp018 { .. }) || explosion == Some(explosion::SCP018);
        // GeneralKillsHandler.
        if matches!(handler.kind, Kind::Tesla { .. }) && self.holds(victim, |k| k == ItemType::MicroHID) {
            self.achieve(srv, victim, Overcurrent);
        }
        // ObjectClassThaumiel.TryGetScp244Owner.
        if role.team() == Team::Scps && matches!(handler.kind, Kind::Universal(t) if t == translations::HYPOTHERMIA) {
            let owner = self
                .camera_pose(srv, victim)
                .and_then(|p| self.scp244_owner_at(p.0.into()));
            if let Some(owner) = owner.filter(|&o| o != victim && self.role_of(o).is_human()) {
                self.achieve(srv, owner, ObjectClassThaumiel);
            }
        }
        let hub = handler.attacker.hub.filter(|h| self.current_role(*h).is_some());
        let Some(hub) = hub.filter(|_| handler.kind.has_attacker()) else {
            return;
        };
        let attacker = self.role_of(hub);
        let footprint = handler.attacker.role;
        let enemy = is_enemy(footprint.team(), role.team());
        let gun = weapon(handler);

        // BePoliteBeEfficientHandler.
        if gun.is_some() && enemy && !self.achievements.polite_done.contains(&hub) {
            let timer = self.achievements.polite.entry(hub).or_insert((now, 0));
            timer.1 += 1;
            if timer.1 > 1 && now - timer.0 > 30. {
                *timer = (now, 1);
            } else if timer.1 >= 5 {
                self.achievements.polite.remove(&hub);
                self.achievements.polite_done.insert(hub);
                self.achieve(srv, hub, BePoliteBeEfficient);
            }
        }

        // GeneralKillsHandler.HandleAttackerKill.
        match role {
            Role::Scp0492 if attacker.is_human() && matches!(handler.kind, Kind::Jailbird { .. }) => {
                self.achieve(srv, hub, UndeadSpaceProgram);
            }
            Role::Scp096 if self.scp096_distressed(victim) => self.achieve(srv, hub, Pacified),
            _ => {}
        }
        match footprint.team() {
            Team::Scientists if role.team() == Team::Scps => self.achieve(srv, hub, SomethingDoneRight),
            Team::ClassD
                if role == Role::Scientist
                    && self.holds(victim, |k| crate::inventory::template(k).is_some_and(|t| t.category == ITEM_KEYCARD)) =>
            {
                self.achieve(srv, hub, AccessGranted);
            }
            Team::Scps if self.round_length(srv) < 60. => self.achieve(srv, hub, AnomalouslyEfficient),
            _ => {}
        }
        match gun {
            Some(ItemType::GunRevolver)
                if (role.is_human() || role == Role::Scp0492)
                    && handler.hitbox == crate::damage::Hitbox::Headshot
                    && matches!(
                        (srv.identity(victim), srv.identity(hub)),
                        (Some(a), Some(b)) if crate::tesla::distance(a.position, b.position) >= 25.
                    ) =>
            {
                self.achieve(srv, hub, ArizonaRanger);
            }
            Some(ItemType::GunCOM15) if role.is_human() && self.body_armor(victim).is_some() => {
                self.achieve(srv, hub, Underdog);
            }
            _ => {}
        }
        match handler.kind {
            Kind::Explosion { kind: explosion::GRENADE, .. } if hub != victim => self.achieve(srv, hub, FireInTheHole),
            Kind::Scp939 { kind: 15, .. }
                if role.is_human() && footprint == Role::Scp939 && self.effect(victim, index::AMNESIA_VISION) != 0 =>
            {
                self.achieve(srv, hub, AmnesticAmbush);
            }
            Kind::MicroHid { .. } if role.team() == Team::Scps => self.achieve(srv, hub, MicrowaveMeal),
            _ => {}
        }

        // IllPassThanksHandler.
        if attacker.team() == Team::Scps && self.micro_busy(victim) {
            self.achieve(srv, hub, IllPassThanks);
        }

        // SecureContainProtectHandler.
        if role.team() == Team::Scps
            && attacker.team() == Team::FoundationForces
            && !self.hub_ids().into_iter().any(|h| {
                let r = self.role_of(h);
                h != victim && r.team() == Team::Scps && !matches!(r, Role::Scp079 | Role::Scp0492)
            })
        {
            self.achieve(srv, hub, SecureContainProtect);
        }

        // ArmyOfOneHandler.
        let item = gun.or(match handler.kind {
            Kind::Disruptor { .. } => Some(ItemType::ParticleDisruptor),
            Kind::Jailbird { .. } => Some(ItemType::Jailbird),
            Kind::MicroHid { .. } => Some(ItemType::MicroHID),
            Kind::Explosion { kind: explosion::GRENADE, .. } => Some(ItemType::GrenadeHE),
            Kind::Explosion { kind: explosion::DISRUPTOR, .. } => Some(ItemType::ParticleDisruptor),
            Kind::Explosion { kind: explosion::JAILBIRD, .. } => Some(ItemType::Jailbird),
            _ => None,
        });
        if let Some(item) = item.filter(|_| attacker.is_human() && enemy) {
            let kills = self.achievements.army.entry(hub).or_default();
            if !kills.contains(&item) {
                kills.push(item);
                if kills.len() >= 4 {
                    self.achieve(srv, hub, ArmyOfOne);
                }
            }
        }

        // LMGGHandler: kills during one press of the trigger.
        if matches!(gun, Some(ItemType::GunFRMG0 | ItemType::GunLogicer)) && attacker.is_human() && enemy {
            let serial = self.held_serial(hub);
            let press = self.achievements.triggers.get(&serial).map_or(0., |t| t.1);
            let last = self.achievements.lmgg_held.entry(hub).or_insert(press);
            let kills = self.achievements.lmgg_kills.entry(hub).or_default();
            if (press - *last).abs() > 1e-9 {
                *last = press;
                *kills = 1;
            } else {
                *kills += 1;
                if *kills >= 3 {
                    self.achieve(srv, hub, Lmgg);
                }
            }
        }

        // HatsOffToYouHandler.
        if attacker.team() != Team::Scps && is_enemy(attacker.team(), role.team()) {
            if let Some(visible) = self.achievements.hats.remove(&hub) {
                if now - visible <= 5. {
                    self.achieve(srv, hub, HatsOffToYou);
                }
            }
        }

        // JustResourcesHandler.
        if attacker.team() == Team::Scientists
            && role.team() == Team::ClassD
            && !self.achievements.resources.contains(&victim)
        {
            // The original remembers the killer, not the victim.
            self.achievements.resources.insert(hub);
            self.achieve(srv, hub, JustResources);
        }

        if enemy {
            if scp018 {
                self.achieve(srv, hub, ThinkFast);
            }
            // TrilateralTerminationHandler.
            if matches!(handler.kind, Kind::Disruptor { .. }) || explosion == Some(explosion::DISRUPTOR) {
                let kills = self.achievements.trilateral.entry(hub).or_default();
                *kills += 1;
                if *kills >= 3 {
                    self.achievements.trilateral.remove(&hub);
                    self.achieve(srv, hub, TrilateralTermination);
                }
            }
            if (scp018 || explosion == Some(explosion::GRENADE)) && !attacker.is_alive() {
                self.achieve(srv, hub, MutuallyAssuredDestruction);
            }
        }

        // ObjectClassThaumiel.
        let scp_item = scp018
            || matches!(handler.kind, Kind::Scp1509 { .. })
            || matches!(gun, Some(ItemType::GunSCP127 | ItemType::SCP1509));
        if scp_item && role.team() == Team::Scps && hub != victim && attacker.is_human() {
            self.achieve(srv, hub, ObjectClassThaumiel);
        }
    }

    /// GeneralDamageHandler on PlayerStats.OnAnyPlayerDamaged.
    pub(crate) fn achievements_damaged(&mut self, srv: &mut Server, id: u32, handler: &DamageHandler) {
        let health = self.stats(id).map_or(0., |s| s.cur(crate::stats::StatId::Health));
        if health <= 0. {
            return;
        }
        if matches!(handler.kind, Kind::Universal(t) if t == translations::FALLDOWN) {
            let before = health + handler.damage;
            if before > 0. && health / before < 0.5 {
                self.achieve(srv, id, WalkItOff);
            }
        }
        if self.role_of(id).is_human() && health - handler.absorbed_ahp <= 0. {
            self.achieve(srv, id, DidntEvenFeelThat);
        }
    }

    /// The PlayerRoleManager.OnServerRoleSet subscribers and
    /// Escape.OnServerPlayerEscape, before the role changes.
    pub(crate) fn achievements_role_set(&mut self, srv: &mut Server, id: u32, next: Role, reason: RoleChangeReason) {
        if reason == RoleChangeReason::Escaped {
            if !std::mem::replace(&mut self.achievements.escaped, true) {
                self.achieve(srv, id, EscapeArtist);
            }
        } else {
            self.achievements.army.remove(&id);
            self.achievements.trilateral.remove(&id);
        }
        self.achievements.candies.remove(&id);
        // RespawnHandler.
        if matches!(reason, RoleChangeReason::Respawn | RoleChangeReason::RespawnMiniwave) {
            match next.team() {
                Team::FoundationForces => self.achieve(srv, id, LightsOut),
                Team::ChaosInsurgency => self.achieve(srv, id, DeltaCommand),
                _ => {}
            }
        }
        // TurnThemAllHandler.
        if next == Role::Scp0492 && reason == RoleChangeReason::Revived {
            self.achievements.healed += 1;
            let doctors: Vec<u32> = self
                .hub_ids()
                .into_iter()
                .filter(|&h| self.role_of(h) == Role::Scp049)
                .collect();
            if let ([doctor], 10..) = (&doctors[..], self.achievements.healed) {
                self.achieve(srv, *doctor, TurnThemAll);
            }
        }
    }

    /// EscapeHandler.OnEscaped.
    pub(crate) fn achievements_escaped(&mut self, srv: &mut Server, id: u32) {
        if self.effect(id, index::SCP207) != 0 {
            self.achieve(srv, id, Escape207);
        }
        match self.role_of(id) {
            Role::Scientist => self.achieve(srv, id, ForScience),
            Role::ClassD => {
                self.achieve(srv, id, ItsAlwaysLeft);
                let items = self.inventory(id).map_or(0, |i| {
                    let scp = |k| crate::inventory::template(k).is_some_and(|t| t.category == ITEM_SCP);
                    i.items.iter().filter(|(_, item)| scp(item.kind)).count()
                });
                if items >= 2 && !self.is_disarmed(id) {
                    self.achieve(srv, id, PropertyOfChaos);
                }
            }
            _ => {}
        }
    }

    /// The DisarmingHandlers.OnPlayerDisarmed subscribers.
    pub(crate) fn achievements_disarmed(&mut self, srv: &mut Server, by: u32, target: u32) {
        let (role, team) = (self.role_of(by), self.role_of(target).team());
        if team == Team::FoundationForces && role == Role::ClassD {
            self.achieve(srv, by, ChangeInCommand);
        }
        if role.team() == Team::Scientists && team == Team::ClassD && self.achievements.resources.insert(target) {
            self.achieve(srv, by, JustResources);
        }
    }

    /// The RoundSummary.OnRoundEnded subscribers.
    pub(crate) fn achievements_round_ended(&mut self, srv: &mut Server, leading: LeadingTeam) {
        let hubs = self.hub_ids();
        // CompleteTheMissionHandler: the only survivor of the leading team.
        let winners: Vec<u32> = hubs
            .iter()
            .copied()
            .filter(|&h| {
                let team = self.role_of(h).team();
                let side = match team {
                    Team::ChaosInsurgency | Team::ClassD => LeadingTeam::ChaosInsurgency,
                    Team::FoundationForces | Team::Scientists => LeadingTeam::FacilityForces,
                    Team::Scps => LeadingTeam::Anomalies,
                    _ => LeadingTeam::Draw,
                };
                team != Team::Dead && side == leading
            })
            .collect();
        if let [winner] = winners[..] {
            self.achieve(srv, winner, CompleteTheMission);
        }
        for id in hubs {
            let guard = self.current_role(id).is_some_and(|r| {
                r.role == Role::FacilityGuard && matches!(r.reason, RoleChangeReason::RoundStart | RoleChangeReason::LateJoin)
            });
            if guard {
                self.achieve(srv, id, Overtime);
            }
        }
    }

    /// HatsOffToYouHandler on StatusEffectBase.OnDisabled of Invisible.
    pub(crate) fn achievements_visible(&mut self, id: u32, now: f64) {
        let timer = self.achievements.hats.entry(id).or_insert(now);
        if now - *timer >= 5. {
            *timer = now;
        }
    }

    /// Scp106Attack.OnPlayerTeleported.
    pub(crate) fn achievements_teleported(&mut self, srv: &mut Server, scp106: u32, target: u32) {
        if self.micro_busy(target) {
            self.achieve(srv, scp106, IllPassThanks);
        }
        if self.achievements.decay.get(&scp106).is_some_and(|&t| srv.local_time() <= t) {
            self.achieve(srv, scp106, MelancholyOfDecay);
        }
    }
    /// Scp106SinkholeController.OnSubmergeStateChange when emerging.
    pub(crate) fn achievements_emerged(&mut self, id: u32, now: f64, duration: f32) {
        self.achievements.decay.insert(id, now + f64::from(duration) + 5.);
    }

    /// ItemPickupHandler on InventoryExtensions.OnItemAdded.
    pub(crate) fn achievements_item_added(&mut self, srv: &mut Server, id: u32, kind: ItemType) {
        if kind == ItemType::KeycardO5 {
            self.achieve(srv, id, ExecutiveAccess);
        } else if self.role_of(id) == Role::ClassD
            && crate::inventory::template(kind).is_some_and(|t| t.is_firearm())
        {
            self.achieve(srv, id, ThatCanBeUseful);
        }
    }

    /// The UsableItemsController.ServerOnUsingCompleted subscribers.
    pub(crate) fn achievements_used(&mut self, srv: &mut Server, id: u32, kind: ItemType) {
        match kind {
            ItemType::SCP1576 => self.achieve(srv, id, AfterlifeCommunicator),
            ItemType::SCP330 => {
                let eaten = self.achievements.candies.entry(id).or_default();
                *eaten += 1;
                if *eaten >= 3 {
                    self.achieve(srv, id, RuleBreaker);
                }
            }
            _ => {}
        }
    }

    /// OnSpeakingTerms on VoiceTransceiver.OnVoiceMessageReceiving over the radio.
    pub(crate) fn achievements_radio(&mut self, srv: &mut Server, speaker: u32, listener: u32) {
        if self.role_of(speaker).team() == Team::ChaosInsurgency
            && self.role_of(listener).team() == Team::FoundationForces
        {
            self.achieve(srv, speaker, OnSpeakingTerms);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{damage::Firearm, test_support::Lobby};

    fn sent(l: &mut Lobby) -> Vec<(u32, Name)> {
        std::mem::take(&mut l.world.achievements.sent)
    }
    fn gun(kind: ItemType) -> Kind {
        Kind::Firearm(Firearm { weapon: kind as i32 as i8, ..Default::default() })
    }

    #[tokio::test]
    async fn a_kill_right_after_being_invisible_counts() {
        use crate::inventory::effects::index::INVISIBLE;
        let mut l = Lobby::new(2, Default::default()).await;
        let [a, b] = l.players[..] else { unreachable!() };
        l.set_role(a, Role::Scientist);
        for expected in [false, true, false] {
            l.set_role(b, Role::ClassD);
            if expected {
                for intensity in [1, 0] {
                    l.world.server_set_effect(a, INVISIBLE, intensity);
                    l.world.update_item_effects(&mut l.server, 0.02);
                }
            }
            sent(&mut l);
            let handler = DamageHandler::new(gun(ItemType::GunE11SR), 50., l.world.footprint(a));
            l.world.kill_player(&mut l.server, b, handler);
            assert_eq!(sent(&mut l).contains(&(a, HatsOffToYou)), expected);
        }
    }

    #[tokio::test]
    async fn kills_unlock_the_achievements_of_their_handlers() {
        let mut l = Lobby::new(3, Default::default()).await;
        let [a, b, c] = l.players[..] else { unreachable!() };
        let kill = |l: &mut Lobby, victim: u32, role: Role, kind: Kind| {
            l.set_role(victim, role);
            let attacker = l.world.footprint(a);
            sent(l);
            l.world.kill_player(&mut l.server, victim, DamageHandler::new(kind, 50., attacker));
            sent(l).into_iter().filter(|s| s.0 == a).map(|s| s.1).collect::<Vec<_>>()
        };
        l.set_role(a, Role::Scientist);
        l.set_role(c, Role::Scp173);
        // Four kinds of weapon in one life.
        assert_eq!(kill(&mut l, b, Role::ClassD, gun(ItemType::GunE11SR)), [JustResources]);
        assert_eq!(kill(&mut l, b, Role::ChaosRifleman, Kind::Disruptor { state: 1 }), []);
        assert_eq!(kill(&mut l, b, Role::ChaosRifleman, Kind::Explosion { kind: 0, force: [0.; 3] }), [FireInTheHole]);
        assert_eq!(kill(&mut l, b, Role::ChaosRifleman, Kind::Jailbird { direction: [0.; 3] }), [ArmyOfOne]);
        assert_eq!(kill(&mut l, b, Role::Scp0492, Kind::Jailbird { direction: [0.; 3] }), [UndeadSpaceProgram, SomethingDoneRight]);
        // Three disruptor kills in one life.
        assert_eq!(kill(&mut l, b, Role::ChaosRifleman, Kind::Disruptor { state: 1 }), []);
        assert_eq!(kill(&mut l, b, Role::ChaosRifleman, Kind::Disruptor { state: 1 }), [TrilateralTermination]);
        // The last SCP: SCP-173 is still alive for the first kill.
        l.set_role(a, Role::NtfSergeant);
        assert_eq!(kill(&mut l, b, Role::Scp049, Kind::Scp018 { ball_velocity: [0.; 3] }), [ThinkFast, ObjectClassThaumiel]);
        assert_eq!(kill(&mut l, c, Role::Scp173, Kind::MicroHid { mode: 0, prevent_ragdoll: false }), [
            MicrowaveMeal,
            SecureContainProtect
        ]);
        // LMGG: three kills on one press.
        l.world.achievements.trigger(0, true, 1.);
        assert_eq!(kill(&mut l, b, Role::ChaosRifleman, gun(ItemType::GunFRMG0)), []);
        l.world.achievements.trigger(0, false, 2.);
        l.world.achievements.trigger(0, true, 3.);
        // The last one is also the fifth firearm kill within thirty seconds.
        for expected in [&[][..], &[], &[BePoliteBeEfficient, Lmgg]] {
            assert_eq!(kill(&mut l, b, Role::ChaosRifleman, gun(ItemType::GunFRMG0)), expected);
        }
    }

    #[tokio::test]
    async fn escapes_items_and_role_changes_unlock_achievements() {
        let mut l = Lobby::new(3, Default::default()).await;
        let [a, b, c] = l.players[..] else { unreachable!() };
        l.set_role(a, Role::ClassD);
        l.set_role(b, Role::FacilityGuard);
        l.set_role(c, Role::Scp049);
        sent(&mut l);
        for kind in [ItemType::GunCOM15, ItemType::KeycardO5, ItemType::SCP500, ItemType::SCP207] {
            l.world.server_add_item(&mut l.server, a, kind);
        }
        l.world.achievements_disarmed(&mut l.server, a, b);
        l.world.server_set_effect(a, index::SCP207, 1);
        l.world.achievements_escaped(&mut l.server, a);
        let role = |role, reason| crate::roles::PlayerRoleManager { role, reason, ..Default::default() };
        l.world.server_set_role(&mut l.server, a, role(Role::ChaosConscript, RoleChangeReason::Escaped));
        l.world.update_kept_items(&mut l.server, 0.);
        l.world.server_set_role(&mut l.server, b, role(Role::NtfPrivate, RoleChangeReason::Respawn));
        assert_eq!(sent(&mut l), [
            (a, ThatCanBeUseful),
            (a, ExecutiveAccess),
            (a, ChangeInCommand),
            (a, Escape207),
            (a, ItsAlwaysLeft),
            (a, PropertyOfChaos),
            (a, EscapeArtist),
            // The escaped player's items are added again.
            (a, ExecutiveAccess),
            (b, LightsOut),
        ]);
        for _ in 0..10 {
            assert!(sent(&mut l).is_empty());
            l.world.server_set_role(&mut l.server, b, role(Role::Scp0492, RoleChangeReason::Revived));
        }
        assert_eq!(sent(&mut l), [(c, TurnThemAll)]);
        // The lone survivor of the leading team.
        l.world.achievements_round_ended(&mut l.server, LeadingTeam::ChaosInsurgency);
        assert_eq!(sent(&mut l), [(a, CompleteTheMission)]);
        // EventsMessage flags: DisableAchievements.
        l.world.scene_config.flags |= 2;
        l.world.achieve(&mut l.server, a, Hawkeye);
        assert!(sent(&mut l).is_empty());
    }
}
