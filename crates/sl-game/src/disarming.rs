//! InventorySystem.Disarming: DisarmedPlayers and DisarmingHandlers.
use crate::HashMap;
use crate::{
    blockers::blocked,
    inventory::{template, ItemType, INVENTORY},
    roles::{Faction, RoleTypeId as Role},
    World,
};
use sl_core::{ConnId, Server, RELIABLE};
use sl_mirror::{message_id, NetworkWriter};
use sl_plugin::api::Player;

const LIST: &str = "InventorySystem.Disarming.DisarmedPlayersListMessage";
/// ServerDisarmingDistanceSqrt and AutoDisarmDistanceSquared.
const REQUEST_RANGE: f32 = 20.;
const RELEASE_RANGE: f32 = 8100.;
/// ServerRequestCooldown.
const COOLDOWN: f32 = 0.8;
/// ItemFlags.Lethal.
const LETHAL: u64 = 1;

#[derive(Default)]
pub(crate) struct Disarmed {
    /// DisarmedPlayers.Entries: the disarmed player and who did it (0: an admin).
    entries: Vec<(u32, u32)>,
    /// ServerCooldowns.
    cooldowns: HashMap<u32, f32>,
}

impl World {
    /// DisarmedPlayers.IsDisarmed.
    pub(crate) fn is_disarmed(&self, id: u32) -> bool {
        self.disarmed.entries.iter().any(|e| e.0 == id)
    }
    /// Who tied a player's hands, 0 for an admin.
    pub(crate) fn disarmed_by(&self, id: u32) -> Option<u32> {
        self.disarmed.entries.iter().find(|e| e.0 == id).map(|e| e.1)
    }
    /// The IsDisarmed check of StandardDistanceVerification.
    pub(crate) fn cuffs_block_interaction(&self, id: u32) -> bool {
        !self.auth.config.allow_disarmed_interaction && self.is_disarmed(id)
    }

    fn disarmed_list(&self) -> NetworkWriter {
        let mut w = NetworkWriter::new();
        w.write_u16(const { message_id(LIST) });
        w.write_u8(self.disarmed.entries.len() as u8);
        for &(player, by) in &self.disarmed.entries {
            w.write_u32(player);
            w.write_u32(by);
        }
        w
    }
    fn sync_disarmed(&self, srv: &mut Server) {
        self.send_authenticated(srv, &self.disarmed_list());
    }
    /// DisarmingHandlers.ServerSendDataToNewConnection.
    pub(crate) fn send_disarmed(&self, srv: &mut Server, conn: ConnId) {
        srv.send_bytes(conn, self.disarmed_list().as_slice(), RELIABLE);
    }

    /// DisarmedPlayers.SetDisarmedStatus.
    pub(crate) fn set_disarmed(&mut self, srv: &mut Server, id: u32, by: Option<u32>) {
        self.disarmed.entries.retain(|e| e.0 != id);
        self.disarmed.entries.extend(by.map(|by| (id, by)));
        self.sync_disarmed(srv);
    }

    /// IInventoryRole.DisarmingFaction.
    fn disarming_faction(&self, id: u32) -> Option<Faction> {
        let role = self.current_role(id)?;
        match role.role {
            Role::Scp3114 => role.disguise.map(|d| d.team().faction()),
            Role::Scp953 if self.fox_disguised(id) => role.disguise.filter(|d| d.is_human()).map(|d| d.team().faction()),
            r if r.is_human() => Some(r.team().faction()),
            _ => None,
        }
    }
    fn held_kind(&self, id: u32) -> Option<ItemType> {
        let (kind, serial) = {
            let item = &self.get::<crate::state::Inventory>(id, INVENTORY as usize)?.item;
            (item.0, item.1)
        };
        let held = self.inventory(id)?.items.get(serial)?.kind;
        (held as i32 == kind).then_some(held)
    }

    /// DisarmedPlayers.ValidateDisarmament.
    fn validate_disarmament(&self, by: u32, target: u32) -> bool {
        let (Some(a), Some(b)) = (self.disarming_faction(by), self.disarming_faction(target)) else {
            return false;
        };
        a != b
            && !self.has_block(target, blocked::BE_DISARMED)
            && self.held_kind(target).and_then(template).is_none_or(|t| t.flags & LETHAL == 0)
    }
    /// DisarmedPlayers.CanStartDisarming: every Firearm is an IDisarmingItem.
    fn can_start_disarming(&self, by: u32, target: u32) -> bool {
        self.validate_disarmament(by, target)
            && self
                .held_kind(by)
                .and_then(template)
                .is_some_and(|t| matches!(t.cls.as_str(), "Firearm" | "ParticleDisruptor"))
    }
    /// DisarmedPlayers.CanUndisarm.
    fn can_undisarm(&self, by: u32, target: u32) -> bool {
        self.is_disarmed(target)
            && self.disarming_faction(by).is_some()
            && self.disarming_faction(target).is_some()
            && !self.has_block(by, blocked::UNDISARM_PLAYERS)
            && !self.is_disarmed(by)
    }
    fn distance_squared(srv: &Server, a: u32, b: u32) -> Option<f32> {
        let (a, b) = (srv.identity(a)?.position, srv.identity(b)?.position);
        Some(a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum())
    }

    /// DisarmingHandlers.ServerProcessDisarmMessage.
    pub(crate) fn receive_disarm(&mut self, srv: &mut Server, id: u32, target: u32, disarm: bool) {
        let last = self.disarmed.cooldowns.get(&id).copied().unwrap_or_default();
        if self.uptime < last + COOLDOWN {
            return;
        }
        self.disarmed.cooldowns.insert(id, self.uptime);
        if self.current_role(target).is_none()
            || Self::distance_squared(srv, id, target).is_none_or(|d| d.is_nan() || d > REQUEST_RANGE)
            || self.is_disarmed(target) == disarm
        {
            return;
        }
        let (by, prisoner) = (Player(id), Player(target));
        if disarm && self.can_start_disarming(id, target) {
            if allowed!(self, srv, PlayerCuffing { player: by, target: prisoner }) {
                self.set_disarmed(srv, target, Some(id));
                self.achievements_disarmed(srv, id, target);
                tell!(self, srv, PlayerCuffed { player: by, target: prisoner });
            }
        } else if !disarm && self.can_undisarm(id, target)
            && allowed!(self, srv, PlayerUncuffing { player: Some(by), target: prisoner })
        {
            self.set_disarmed(srv, target, None);
            tell!(self, srv, PlayerUncuffed { player: Some(by), target: prisoner });
        }
    }

    /// DisarmedPlayers.OnItemsModified and Update, which release at most one
    /// player each frame and keep the others from carrying anything.
    pub(crate) fn update_disarmed(&mut self, srv: &mut Server) {
        for i in 0..self.disarmed.entries.len() {
            let (target, by) = self.disarmed.entries[i];
            if by == 0 {
                continue;
            }
            // ItemCategory.Firearm or SpecialWeapon.
            let armed = self.inventory(by).is_some_and(|inv| {
                inv.items.iter().any(|(_, item)| template(item.kind).is_some_and(|t| matches!(t.category, 4 | 7)))
            });
            let near = Self::distance_squared(srv, by, target).is_some_and(|d| d <= RELEASE_RANGE);
            if armed && near && self.validate_disarmament(by, target) {
                self.server_drop_everything(srv, target);
            } else if allowed!(self, srv, PlayerUncuffing { player: None, target: Player(target) }) {
                self.disarmed.entries.remove(i);
                self.sync_disarmed(srv);
                tell!(self, srv, PlayerUncuffed { player: None, target: Player(target) });
                break;
            }
        }
    }

    /// PlayerRoleManager.OnRoleChanged subscriber. `prev` is the old role.
    pub(crate) fn disarmed_role_changed(&mut self, srv: &mut Server, id: u32, prev: Role) {
        if (prev.is_human() || matches!(prev, Role::Scp3114 | Role::Scp953)) && self.is_disarmed(id) {
            self.set_disarmed(srv, id, None);
            tell!(self, srv, PlayerUncuffed { player: None, target: Player(id) });
        }
    }

    /// DisarmCommand and ReleaseCommand.
    pub(crate) fn disarm_command(&mut self, srv: &mut Server, targets: &[u32], disarm: bool) -> String {
        for &id in targets {
            if disarm {
                self.server_drop_everything(srv, id);
            }
            self.set_disarmed(srv, id, disarm.then_some(0));
        }
        let end = if targets.len() == 1 { "!" } else { "s!" };
        format!("Done! The request affected {} player{end}", targets.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Lobby;

    async fn lobby() -> (Lobby, u32, u32) {
        let mut l = Lobby::new(2, Default::default()).await;
        let (a, b) = (l.players[0], l.players[1]);
        l.set_role(a, Role::Scientist);
        l.set_role(b, Role::ClassD);
        for id in [a, b] {
            l.server.identity_mut(id).unwrap().position = [0., 500., 0.];
        }
        let gun = l.world.server_add_item(&mut l.server, a, ItemType::GunCOM15).unwrap();
        l.world.server_select_item(&mut l.server, a, gun);
        (l, a, b)
    }

    #[tokio::test]
    async fn a_gun_disarms_enemies_and_anyone_free_releases_them() {
        let (mut l, a, b) = lobby().await;
        l.world.server_add_item(&mut l.server, b, ItemType::Coin);
        let gun = l.world.server_add_item(&mut l.server, b, ItemType::GunCOM15).unwrap();
        l.world.server_select_item(&mut l.server, b, gun);
        // Whoever holds a lethal item can't be disarmed.
        l.world.receive_disarm(&mut l.server, a, b, true);
        assert!(!l.world.is_disarmed(b));
        l.world.server_select_item(&mut l.server, b, 0);
        l.world.receive_disarm(&mut l.server, a, b, true);
        assert!(!l.world.is_disarmed(b), "request cooldown");
        l.world.uptime += 1.;
        l.drain();
        l.world.receive_disarm(&mut l.server, a, b, true);
        assert!(l.world.is_disarmed(b) && l.world.cuffs_block_interaction(b));
        let mut expected = vec![1];
        expected.extend(b.to_le_bytes());
        expected.extend(a.to_le_bytes());
        assert!(l.outgoing(b, LIST)[0].ends_with(&expected));
        l.world.update_disarmed(&mut l.server);
        assert_eq!(l.world.inventory(b).unwrap().items.iter().count(), 0);
        assert!(l.world.is_disarmed(b));
        // Prisoners can't free themselves.
        l.world.receive_disarm(&mut l.server, b, b, false);
        assert!(l.world.is_disarmed(b));
        l.world.uptime += 1.;
        l.world.receive_disarm(&mut l.server, a, b, false);
        assert!(!l.world.is_disarmed(b));
    }

    #[tokio::test]
    async fn prisoners_are_released_with_their_captor_gone_or_unarmed() {
        let (mut l, a, b) = lobby().await;
        let cuff = |l: &mut Lobby| {
            l.world.uptime += 1.;
            l.world.receive_disarm(&mut l.server, a, b, true);
            assert!(l.world.is_disarmed(b));
        };
        cuff(&mut l);
        l.server.identity_mut(a).unwrap().position[0] = 91.;
        l.world.update_disarmed(&mut l.server);
        assert!(!l.world.is_disarmed(b));
        l.server.identity_mut(a).unwrap().position[0] = 0.;
        cuff(&mut l);
        l.world.server_drop_everything(&mut l.server, a);
        l.world.update_disarmed(&mut l.server);
        assert!(!l.world.is_disarmed(b));
        // An admin's cuffs only open on command or with a new role.
        l.world.disarm_command(&mut l.server, &[b], true);
        l.world.update_disarmed(&mut l.server);
        assert!(l.world.is_disarmed(b));
        l.set_role(b, Role::ClassD);
        assert!(!l.world.is_disarmed(b));
    }
}
