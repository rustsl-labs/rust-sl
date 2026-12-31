//! Inventory.ServerDropItem (with throwing), InventoryExtensions.ServerDropAmmo
//! and ServerDropEverything, plus InventoryLimits and BodyArmorUtils limits.
use super::{
    pickups::{components, quaternion, Info},
    template, ItemType, World, CATEGORY_ARMOR, INVENTORY,
};
use crate::state::Inventory;
use rapier3d::prelude::Vector;
use sl_core::Server;
use sl_plugin::api::{self, Pickup, Player};

/// Ammo types in ServerConfigSynchronizer.AmmoLimitsSync order.
const AMMO_LIMIT_TYPES: [ItemType; 5] = [
    ItemType::Ammo9x19,
    ItemType::Ammo556x45,
    ItemType::Ammo762x39,
    ItemType::Ammo44cal,
    ItemType::Ammo12gauge,
];

/// InventoryLimits.StandardAmmoLimits.
fn standard_ammo_limit(kind: ItemType) -> Option<u16> {
    Some(match kind {
        ItemType::Ammo9x19 | ItemType::Ammo556x45 | ItemType::Ammo762x39 => 40,
        ItemType::Ammo44cal => 18,
        ItemType::Ammo12gauge => 14,
        _ => return None,
    })
}

impl World {
    /// ItemBase.Weight of an inventory or pickup instance.
    pub(crate) fn item_weight(&self, serial: u16, kind: ItemType) -> f32 {
        self.inventory
            .guns
            .weight(serial, kind)
            .unwrap_or_else(|| template(kind).map_or(1., |t| t.weight))
    }

    /// InventoryExtensions.ServerCreatePickup(inv, ...): the owner's position and
    /// the camera rotation times the pickup prefab rotation.
    pub(super) fn drop_pose(&self, srv: &Server, id: u32, kind: ItemType) -> Option<([f32; 3], [f32; 4])> {
        let position = srv.identity(id)?.position;
        let prefab = quaternion(World::pickup_rotation(kind));
        let camera = self
            .camera_pose(srv, id)
            .map_or_else(rapier3d::na::UnitQuaternion::identity, |(_, r)| r);
        Some((position, components(&(camera * prefab))))
    }

    /// InventoryLimits.GetAmmoLimit.
    pub(crate) fn ammo_limit(&self, id: u32, kind: ItemType) -> u16 {
        let configured = AMMO_LIMIT_TYPES
            .iter()
            .position(|&t| t == kind)
            .map(|i| self.auth.config.ammo_limits[i]);
        let mut limit = match configured {
            Some(0) => return u16::MAX,
            Some(n) => i32::from(n),
            None => match standard_ammo_limit(kind) {
                Some(n) => i32::from(n),
                None => return u16::MAX,
            },
        };
        if let Some(armor) = self.body_armor(id) {
            if let Some(&(_, extra)) = armor.ammo.iter().find(|(t, _)| *t == kind as i32) {
                limit += i32::from(extra);
            }
        }
        limit.min(65535) as u16
    }

    /// InventoryLimits.GetCategoryLimit.
    pub(crate) fn category_limit(&self, id: u32, category: u8) -> i8 {
        let mut limit = match self.auth.config.category_limits.get(usize::from(category)) {
            Some(&n) => i32::from(n),
            None => return i8::MAX,
        };
        if let Some(armor) = self.body_armor(id) {
            if let Some(&(_, extra)) = armor.categories.iter().find(|(c, _)| *c == category) {
                limit += i32::from(extra);
            }
        }
        limit.clamp(-8, 8) as i8
    }

    /// ItemBase.ServerDropItem with the item overrides.
    pub(crate) fn server_drop_item(&mut self, srv: &mut Server, id: u32, serial: u16) -> Option<u32> {
        let kind = self.inventory(id)?.items.get(serial)?.kind;
        if let Some(result) = self.scp_item_drop(srv, id, serial, kind) {
            return result;
        }
        self.server_drop_item_base(srv, id, serial)
    }

    /// ItemBase.ServerDropItem: spawn the pickup, then remove the instance.
    pub(super) fn server_drop_item_base(&mut self, srv: &mut Server, id: u32, serial: u16) -> Option<u32> {
        let item = *self.inventory(id)?.items.get(serial)?;
        // What was thrown is on its way and only stays in the hand until the animation is over.
        if self.throwable_pending_removal(serial) {
            self.server_remove_item(srv, id, serial);
            return None;
        }
        template(item.kind)?.pickup?;
        let info = Info {
            kind: item.kind,
            serial,
            weight: self.item_weight(serial, item.kind),
            flags: 0,
        };
        let (position, rotation) = self.drop_pose(srv, id, item.kind)?;
        let radio = self.inventory.radios.get(&serial).copied();
        let net = self.spawn_pickup(srv, info, position, rotation, |extra| {
            if let Some(r) = radio {
                *extra = super::pickups::Extra::Radio(r.enabled, r.range);
            }
        })?;
        // ItemBase.OnRemoved(pickup) copies item state onto the pickup.
        self.scp_item_dropped(srv, id, serial, item.kind, net);
        let replaced = self.throwable_removed(srv, id, serial, item.kind, net);
        self.server_remove_item(srv, id, serial);
        if replaced {
            return None;
        }
        let armor = template(item.kind).is_some_and(|t| t.category == super::CATEGORY_ARMOR);
        let armor_yaw = self.motor_yaw(id).filter(|_| armor);
        if let Some(body) = self.inventory.pickups.bodies.get_mut(&net) {
            body.previous_owner = Some(id);
            if let Some(yaw) = armor_yaw {
                body.drop_armor(yaw);
            }
            if let Some(r) = radio {
                body.radio_battery = r.battery;
            }
        }
        Some(net)
    }

    /// Inventory.UserCode_CmdDropItem and Inventory.ServerDropItem.
    pub(crate) fn cmd_drop_item(&mut self, srv: &mut Server, id: u32, serial: u16, throw: bool) {
        let Some(item) = self.inventory(id).and_then(|inv| inv.items.get(serial)).copied() else {
            return;
        };
        let equipped = self
            .get::<Inventory>(id, INVENTORY as usize)
            .is_some_and(|i| i.item.1 == serial);
        // ItemBase.AllowDropping.
        let droppable = item.kind == ItemType::ParticleDisruptor || self.item_allow_holster(id, serial, item);
        if !droppable && equipped {
            return;
        }
        let (player, kind) = (Player(id), item.kind);
        let Some(asked) = ask!(self, srv, PlayerDroppingItem { player, item: api::Item(serial.into()), kind, throw }) else {
            // The client already took it out of its list.
            self.user_inventory(id).send_items = true;
            return;
        };
        let net = self.server_drop_item(srv, id, serial);
        self.user_inventory(id).send_items = true;
        if let Some(net) = net {
            if asked.throw {
                self.throw_dropped(srv, id, item.kind, net);
            }
            tell!(self, srv, PlayerDroppedItem { player, pickup: Pickup(net), kind, throw: asked.throw });
        }
    }
    /// The throw of Inventory.UserCode_CmdDropItem.
    fn throw_dropped(&mut self, srv: &mut Server, id: u32, kind: ItemType, net: u32) {
        let Some((camera, rotation)) = self.camera_pose(srv, id) else {
            return;
        };
        let velocity = self.hub_velocity(id);
        let weight = self.pickup(net).map_or(1., |p| p.info.weight).max(0.001);
        let forward = rotation * Vector::z();
        let t = ((weight - 7.) / (0.1 - 7.)).clamp(0., 1.);
        let mut linear = velocity / 3. + forward * 6. * (t + 0.3);
        for axis in 0..3 {
            let sign = if linear[axis] < 0. { -1. } else { 1. };
            linear[axis] = velocity[axis].abs().max(linear[axis].abs()) * sign;
        }
        let [a, b] = template(kind).map_or([[0.; 3]; 2], |t| t.torque);
        let lerp = crate::unity_random::stream().value();
        let angular = Vector::from(a) + (Vector::from(b) - Vector::from(a)) * lerp;
        if let Some(body) = self.inventory.pickups.bodies.get_mut(&net) {
            body.position = camera;
            body.velocity = linear;
            body.angular = angular;
            body.wake();
        }
    }

    /// Inventory.UserCode_CmdDropAmmo.
    pub(crate) fn cmd_drop_ammo(&mut self, srv: &mut Server, id: u32, kind: ItemType, amount: u16) {
        let player = Player(id);
        let Some(asked) = ask!(self, srv, PlayerDroppingAmmo { player, kind, amount }) else {
            self.user_inventory(id).send_ammo = true;
            return;
        };
        for net in self.server_drop_ammo(srv, id, kind, asked.amount, true) {
            let amount = match self.pickup(net).map(|p| p.extra) {
                Some(super::pickups::Extra::Ammo(amount)) => amount,
                _ => 0,
            };
            tell!(self, srv, PlayerDroppedAmmo { player, kind, amount, pickup: Pickup(net) });
        }
    }

    /// InventoryExtensions.ServerDropAmmo.
    pub(crate) fn server_drop_ammo(
        &mut self,
        srv: &mut Server,
        id: u32,
        kind: ItemType,
        amount: u16,
        check_minimals: bool,
    ) -> Vec<u32> {
        let mut spawned = Vec::new();
        let Some(reserve) = self
            .inventory(id)
            .and_then(|inv| inv.ammo.iter().find(|a| a.0 == kind))
            .map(|a| a.1)
        else {
            return spawned;
        };
        let Some(t) = template(kind) else {
            return spawned;
        };
        if t.pickup.is_none() {
            return spawned;
        }
        let mut amount = amount;
        if let Some(ammo) = t.ammo.as_ref().filter(|_| check_minimals) {
            let minimum = ammo.saved / 2;
            if amount < minimum && reserve > minimum {
                amount = minimum;
            }
        }
        let mut remaining = amount.min(reserve);
        let inv = self.user_inventory(id);
        if let Some(entry) = inv.ammo.iter_mut().find(|a| a.0 == kind) {
            entry.1 = reserve - remaining;
        }
        inv.send_ammo = true;
        while remaining > 0 {
            let serial = self.inventory.next_serial();
            let info = Info {
                kind,
                serial,
                weight: t.weight,
                flags: 0,
            };
            let max = t.ammo.as_ref().map_or(u16::MAX, |a| a.max);
            let saved = max.min(remaining);
            let pose = self.drop_pose(srv, id, kind);
            let net = pose.and_then(|(position, rotation)| {
                self.spawn_pickup(srv, info, position, rotation, |_| {})
            });
            match net {
                Some(net) if self.pickup(net).is_some_and(|p| matches!(p.extra, super::pickups::Extra::Ammo(_))) => {
                    if let Some(body) = self.inventory.pickups.bodies.get_mut(&net) {
                        body.previous_owner = Some(id);
                    }
                    self.set_pickup_extra(net, super::pickups::Extra::Ammo(saved));
                    spawned.push(net);
                    remaining -= saved;
                }
                _ => remaining -= 1,
            }
        }
        spawned
    }

    /// InventoryExtensions.ServerDropEverything: ammo with a positive count, then every item.
    /// Returns the spawned pickups.
    pub(crate) fn server_drop_everything(&mut self, srv: &mut Server, id: u32) -> Vec<u32> {
        let mut spawned = Vec::new();
        self.scp_items_inventory_dropped(srv, id);
        let Some(inv) = self.inventory(id) else {
            return spawned;
        };
        let ammo: Vec<ItemType> = inv.ammo.iter().filter(|a| a.1 > 0).map(|a| a.0).collect();
        let serials: Vec<u16> = inv.items.iter().map(|(serial, _)| serial).collect();
        for kind in ammo {
            spawned.extend(self.server_drop_ammo(srv, id, kind, u16::MAX, false));
        }
        for serial in serials {
            match self.server_drop_item(srv, id, serial) {
                Some(net) => spawned.push(net),
                // Items without a drop model are destroyed with the inventory.
                None => {
                    self.server_remove_item(srv, id, serial);
                }
            }
        }
        spawned
    }

    /// BodyArmorUtils.RemoveEverythingExceedingLimits.
    pub(crate) fn remove_exceeding_limits(&mut self, srv: &mut Server, id: u32) {
        let Some(inv) = self.inventory(id) else {
            return;
        };
        let mut counts = [0i32; 16];
        let mut items = Vec::new();
        for (serial, item) in inv.items.iter() {
            let Some(category) = template(item.kind).map(|t| t.category) else {
                continue;
            };
            if category == CATEGORY_ARMOR {
                continue;
            }
            let limit = i32::from(self.category_limit(id, category)).abs();
            let count = &mut counts[usize::from(category) & 15];
            *count += 1;
            if *count > limit {
                items.push(serial);
            }
        }
        let ammo: Vec<(ItemType, u16)> = inv
            .ammo
            .iter()
            .filter_map(|&(kind, n)| {
                let limit = self.ammo_limit(id, kind);
                (n > limit).then(|| (kind, n - limit))
            })
            .collect();
        for serial in items {
            self.server_drop_item(srv, id, serial);
        }
        for (kind, n) in ammo {
            self.server_drop_ammo(srv, id, kind, n, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{inventory::pickups::Extra, roles::RoleTypeId, test_support::Lobby};

    #[tokio::test]
    async fn dropping_spawns_pickups_with_serial_weight_and_ammo_split() {
        let mut l = Lobby::new(2, Default::default()).await;
        let (a, b) = (l.players[0], l.players[1]);
        l.set_role(a, RoleTypeId::NtfSergeant);
        l.set_role(b, RoleTypeId::ClassD);
        l.drain();
        // Serial 2 is the E-11: its pickup keeps the serial and the gun weight.
        l.world.cmd_drop_item(&mut l.server, a, 2, false);
        let (&net, _) = l.world.inventory.pickups.bodies.iter().next().unwrap();
        let info = l.world.pickup(net).unwrap().info;
        assert_eq!((info.kind, info.serial), (ItemType::GunE11SR, 2));
        assert!((info.weight - l.world.item_weight(2, ItemType::GunE11SR)).abs() < 1e-6);
        assert!(l.world.inventory(a).unwrap().items.get(2).is_none());
        let identity = l.server.identity(net).unwrap();
        assert_eq!(identity.asset_id, 1925130715);
        // 40 rounds of 9mm split into a 75-round max pickup: one pickup of 40.
        // Serials keep counting from the loadout (8 after the gun and Class-D).
        let before = l.world.inventory.next_serial();
        let spawned = l.world.server_drop_ammo(&mut l.server, a, ItemType::Ammo9x19, 40, true);
        assert_eq!(spawned.len(), 1);
        let pickup = l.world.pickup(spawned[0]).unwrap();
        assert_eq!(pickup.extra, Extra::Ammo(40));
        assert_eq!(pickup.info.serial, before + 1);
        assert_eq!(l.world.inventory(a).unwrap().cur_ammo(ItemType::Ammo9x19), 0);
        // Death drops the remaining ammo first, then every item.
        let count = l.world.inventory.pickups.bodies.len();
        l.world.kill_player(&mut l.server, a, crate::damage::DamageHandler::warhead());
        let dropped = l.world.inventory.pickups.bodies.len() - count;
        // 556 ammo (60 in reserve, 80 per pickup) plus five items left.
        assert_eq!(dropped, 1 + 5);
        // The client sees the pickups spawn with the item pickup prefabs.
        assert!(!l.outgoing(b, "Mirror.SpawnMessage").is_empty());
    }

    #[tokio::test]
    async fn pickups_fall_sleep_and_freeze_through_the_sync_list() {
        let mut l = Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.world.generate_layout(&mut l.server, 1);
        l.set_role(a, RoleTypeId::Scientist);
        let before: Vec<u32> = l.world.inventory.pickups.bodies.keys().copied().collect();
        // Map items drew serials first: drop the first loadout item.
        let serial = l.world.inventory(a).unwrap().items.iter().next().unwrap().0;
        l.world.cmd_drop_item(&mut l.server, a, serial, true);
        let (&net, body) = l.world.inventory.pickups.bodies.iter().find(|(n, _)| !before.contains(n)).unwrap();
        assert!(body.velocity.norm() > 1.);
        for _ in 0..400 {
            l.world.update_pickups(&mut l.server, 0.02);
        }
        let body = &l.world.inventory.pickups.bodies[&net];
        assert!(body.sleeping, "{body:?}");
        let start = l.server.identity(a).unwrap().position;
        assert!((body.position.y - start[1]).abs() < 2., "{body:?} {start:?}");
        // The rest state is a frozen sync record: order clock, position, rotation only.
        let pickup = l.world.pickup(net).unwrap();
        assert!(pickup.extra == Extra::None);
    }
}
