//! Respawning.Objectives: the FactionInfluenceManager objectives and the feed
//! message every one of them sends.
use super::side_of;
use crate::{
    damage::{DamageHandler, Footprint},
    inventory::{template, ItemType},
    roles::{is_enemy, Faction, RoleChangeReason, RoleTypeId as Role, Team},
    stats::StatId,
    World,
};
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, NetworkWriter};

const MESSAGE: &str = "Respawning.ObjectiveCompletionMessage";
/// FactionInfluenceManager.Objectives indices.
const KILL: i32 = 0;
const ESCAPE: i32 = 1;
const GENERATOR: i32 = 2;
const PICKUP: i32 = 3;
const DAMAGE: i32 = 4;

/// An ObjectiveHubFootprint: nickname and role.
type Hub = (String, Role);

impl World {
    /// NicknameSync.DisplayName.
    fn display_name(&self, id: u32) -> String {
        let name = self.get::<crate::state::NicknameSync>(id, 3);
        name.map(|n| n.shown()).unwrap_or_default()
    }
    fn hub_footprint(&self, id: u32) -> Hub {
        (self.display_name(id), self.current_role(id).map_or(Role::None, |r| r.role))
    }

    /// FactionObjectiveBase.ServerSendUpdate.
    fn send_objective(
        &self,
        srv: &mut Server,
        index: i32,
        (influence, seconds): (f32, f32),
        achiever: Hub,
        extra: impl FnOnce(&mut NetworkWriter),
    ) {
        let mut w = NetworkWriter::new();
        w.write_u16(const { message_id(MESSAGE) });
        w.write_i32(index);
        w.write_f32(influence);
        w.write_f32(seconds);
        write_hub(&mut w, &achiever);
        extra(&mut w);
        for s in self.sessions.values() {
            srv.send_bytes(s.conn, w.as_slice(), RELIABLE);
        }
    }

    /// HumanKillObjective.OnKill, before the victim changes roles.
    pub(crate) fn kill_objective(&mut self, srv: &mut Server, victim: u32, handler: &DamageHandler) {
        let attacker = &handler.attacker;
        if !handler.kind.has_attacker() || attacker.hub.is_none_or(|h| self.current_role(h).is_none()) {
            return;
        }
        let faction = attacker.role.team().faction();
        if side_of(faction).is_none() || !self.valid_enemy(attacker.role, victim) {
            return;
        }
        let killed = self.hub_footprint(victim);
        let (influence, seconds) = match killed.1 {
            Role::Scp0492 => (0., -5.),
            r if r.team() == Team::Scps => (15., -10.),
            _ => (2., -4.),
        };
        self.wave_reward(srv, faction, influence, seconds);
        self.send_objective(srv, KILL, (influence, seconds), footprint(attacker), |w| write_hub(w, &killed));
    }
    /// HumanKillObjective.IsValidEnemy.
    fn valid_enemy(&self, attacker: Role, victim: u32) -> bool {
        let Some(role) = self.current_role(victim).map(|r| r.role) else {
            return false;
        };
        let valid = match role.team() {
            Team::Scientists | Team::ClassD => {
                // ItemCategory.Firearm, Grenade and SpecialWeapon.
                let serial = self.held_serial(victim);
                let held = self.inventory(victim).and_then(|inv| inv.items.get(serial));
                held.and_then(|i| template(i.kind)).is_some_and(|t| matches!(t.category, 4 | 5 | 7))
            }
            Team::Scps => role != Role::Scp0492 || self.resurrections(victim) <= 1,
            Team::FoundationForces | Team::ChaosInsurgency => true,
            _ => false,
        };
        valid && is_enemy(attacker.team(), role.team())
    }

    /// EscapeObjective.OnServerRoleSet, before the role changes.
    pub(crate) fn escape_objective(&mut self, srv: &mut Server, id: u32, next: Role, reason: RoleChangeReason) {
        if reason != RoleChangeReason::Escaped {
            return;
        }
        let Some(role) = self.current_role(id).map(|r| r.role) else {
            return;
        };
        let disarmed = self.is_disarmed(id);
        let faction = match (role.team().faction(), disarmed) {
            (faction, false) => faction,
            (Faction::FoundationStaff, true) => Faction::FoundationEnemy,
            (Faction::FoundationEnemy, true) => Faction::FoundationStaff,
            _ => return,
        };
        let (influence, seconds) = match (role, disarmed) {
            (Role::ClassD, false) => (5., -20.),
            (Role::ClassD, true) => (5., -10.),
            (Role::Scientist, false) => (5., -30.),
            (Role::Scientist, true) => (5., -20.),
            _ => (0., 0.),
        };
        self.wave_reward(srv, faction, influence, seconds);
        self.send_objective(srv, ESCAPE, (influence, seconds), (self.display_name(id), next), |_| {});
    }

    /// GeneratorActivatedObjective.OnGeneratorEngaged.
    pub(crate) fn generator_objective(&mut self, srv: &mut Server, activator: &Footprint, computer: bool) {
        let (influence, seconds) = if computer { (3., -10.) } else { (0., 0.) };
        let faction = activator.role.team().faction();
        self.wave_influence_add(srv, faction, influence);
        self.wave_advance(srv, faction, seconds);
        if computer {
            self.send_objective(srv, GENERATOR, (influence, seconds), footprint(activator), |_| {});
        }
    }

    /// ScpItemPickupObjective.OnItemAdded once the item is known to count.
    pub(crate) fn pickup_objective(&mut self, srv: &mut Server, id: u32, kind: ItemType) {
        use ItemType::*;
        let Some(role) = self.current_role(id).map(|r| r.role) else {
            return;
        };
        let consumable = matches!(kind, SCP500 | SCP207 | AntiSCP207 | SCP1853 | Scp021J);
        let reward = (1., if consumable { -2. } else { -5. });
        self.wave_reward(srv, role.team().faction(), reward.0, reward.1);
        self.send_objective(srv, PICKUP, reward, self.hub_footprint(id), |w| w.write_u8(kind as i32 as u8));
    }

    /// HumanDamageObjective.OnPlayerDamaged: every tenth of an SCP's health.
    pub(crate) fn damage_objective(&mut self, srv: &mut Server, victim: u32, handler: &DamageHandler) {
        let hurt = self.hub_footprint(victim);
        let faction = handler.attacker.role.team().faction();
        if hurt.1.team() != Team::Scps
            || hurt.1 == Role::Scp0492
            || !handler.kind.has_attacker()
            || side_of(faction).is_none()
        {
            return;
        }
        let Some(health) = self.stats(victim).map(|s| s.normalized(StatId::Health)) else {
            return;
        };
        let before = self.waves.health_tracker.get(&victim).copied().unwrap_or_default();
        let now = ((1. - health) * 100. / 10.).floor() as i32;
        if now >= 10 || now <= before {
            return;
        }
        self.waves.health_tracker.insert(victim, now);
        let steps = (now - before) as f32;
        let reward = (steps, -2. * steps);
        self.wave_advance(srv, faction, reward.1);
        self.wave_influence_add(srv, faction, reward.0);
        self.send_objective(srv, DAMAGE, reward, footprint(&handler.attacker), |w| write_hub(w, &hurt));
    }
}
fn footprint(f: &Footprint) -> Hub {
    (f.nickname.clone().unwrap_or_default(), f.role)
}
fn write_hub(w: &mut NetworkWriter, (name, role): &Hub) {
    w.write_string(Some(name)).unwrap();
    w.write_i8(*role as i8);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{damage::Kind, test_support::Lobby};

    #[tokio::test]
    async fn scp_damage_and_kills_reward_the_attacking_faction() {
        let mut l = Lobby::new(2, Default::default()).await;
        let (a, b) = (l.players[0], l.players[1]);
        l.set_role(a, Role::ClassD);
        l.set_role(b, Role::Scp173);
        l.world.server_set_effect(b, 35, 0);
        l.world.stats_mut(b).set(StatId::HumeShield, 0., 0.);
        l.drain();
        let max = l.world.stats(b).unwrap().max(StatId::Health);
        let hit = |l: &mut Lobby, damage: f32| {
            let handler = DamageHandler::new(Kind::Firearm(Default::default()), damage, l.world.footprint(a));
            l.world.damage_objective(&mut l.server, b, &handler);
            handler
        };
        l.world.stats_mut(b).set(StatId::Health, max * 0.65, 0.);
        hit(&mut l, 1.);
        assert_eq!(l.world.wave_influence(Role::ClassD), 3.);
        hit(&mut l, 1.);
        assert_eq!(l.world.wave_influence(Role::ClassD), 3.);
        let sent = l.outgoing(a, MESSAGE);
        assert_eq!(sent.len(), 1);
        let mut head = DAMAGE.to_le_bytes().to_vec();
        head.extend(3f32.to_le_bytes());
        head.extend((-6f32).to_le_bytes());
        assert!(sent[0].windows(12).any(|w| w == head));
        // The kill of an SCP, then of an unarmed scientist, which is worthless.
        let handler = DamageHandler::new(Kind::Firearm(Default::default()), -1., l.world.footprint(a));
        l.world.kill_objective(&mut l.server, b, &handler);
        assert_eq!(l.world.wave_influence(Role::ClassD), 18.);
        l.set_role(b, Role::Scientist);
        assert!(l.world.waves.health_tracker.is_empty());
        l.world.kill_objective(&mut l.server, b, &handler);
        assert_eq!(l.world.wave_influence(Role::ClassD), 18.);
        let gun = l.world.server_add_item(&mut l.server, b, ItemType::GunCOM15).unwrap();
        l.world.server_select_item(&mut l.server, b, gun);
        l.world.kill_objective(&mut l.server, b, &handler);
        assert_eq!(l.world.wave_influence(Role::ClassD), 20.);
    }
}
