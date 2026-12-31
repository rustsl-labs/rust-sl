//! What plugins can do with items and pickups.
use super::{
    player::{finite, point},
    Access,
};
use crate::inventory::pickups::{quaternion, Extra, Info, Pickup as Body};
use rapier3d::prelude::Vector;
use sl_plugin::{
    api::{Item, ItemHost, Pickup, PickupHost, Player},
    math::{Quat, Vec3},
    types::*,
};

/// A rotation of a plugin the game can work with.
pub(super) fn turn(q: Quat) -> [f32; 4] {
    let q = <[f32; 4]>::from(q);
    let length = q.iter().map(|v| v * v).sum::<f32>().sqrt();
    if length.is_finite() && length > 1e-6 { q.map(|v| v / length) } else { [0., 0., 0., 1.] }
}

impl Access<'_> {
    /// The owner and the kind of an item.
    fn stored(&self, item: Item) -> Option<(u32, ItemType)> {
        let serial = u16::try_from(item.0).ok().filter(|s| *s != 0)?;
        self.world.sessions.keys().find_map(|&id| Some((id, self.world.inventory(id)?.items.get(serial)?.kind)))
    }
    fn body(&self, pickup: Pickup) -> Option<&Body> {
        self.world.inventory.pickups.bodies.get(&pickup.0)?;
        self.world.pickup(pickup.0)
    }
    fn flag(&mut self, pickup: Pickup, flag: u8, on: bool) {
        if let Some(mut info) = self.body(pickup).map(|p| p.info) {
            info.flags = if on { info.flags | flag } else { info.flags & !flag };
            self.world.set_pickup_info(pickup.0, info);
        }
    }
}

impl ItemHost for Access<'_> {
    fn exists(&mut self, item: Item) -> bool {
        self.stored(item).is_some()
    }
    fn kind(&mut self, item: Item) -> ItemType {
        self.stored(item).map_or(ItemType::None, |i| i.1)
    }
    fn owner(&mut self, item: Item) -> Option<Player> {
        self.stored(item).map(|i| Player(i.0))
    }
    fn is_held(&mut self, item: Item) -> bool {
        self.stored(item).is_some_and(|(id, _)| u32::from(self.world.held_serial(id)) == item.0)
    }
    fn remove(&mut self, item: Item) {
        if let Some((id, _)) = self.stored(item) {
            self.world.server_remove_item(self.srv, id, item.0 as u16);
        }
    }
    fn drop(&mut self, item: Item) {
        if let Some((id, _)) = self.stored(item) {
            self.world.server_drop_item(self.srv, id, item.0 as u16);
        }
    }
    fn magazine(&mut self, item: Item) -> u16 {
        self.world.firearm_rounds(item.0 as u16).map_or(0, |r| r.0)
    }
    fn set_magazine(&mut self, item: Item, rounds: u16) {
        let lying = || {
            let bodies = &self.world.inventory.pickups.bodies;
            bodies.keys().filter_map(|net| self.world.pickup(*net)).find(|p| u32::from(p.info.serial) == item.0).map(|p| p.info.kind)
        };
        if let Some(kind) = self.stored(item).map(|s| s.1).or_else(lying) {
            self.world.set_firearm_rounds(self.srv, item.0 as u16, kind, rounds);
        }
    }
    fn magazine_size(&mut self, item: Item) -> u16 {
        let Some((_, kind)) = self.stored(item) else { return 0 };
        self.world.firearm_ammo_max(item.0 as u16, kind).map_or(0, |(_, max)| max.max(0) as u16)
    }
    fn chambered(&mut self, item: Item) -> u16 {
        self.world.firearm_rounds(item.0 as u16).map_or(0, |r| r.1)
    }
    fn attachments(&mut self, item: Item) -> u32 {
        self.world.firearm_code(item.0 as u16)
    }
    fn set_attachments(&mut self, item: Item, code: u32) {
        if let Some((id, _)) = self.stored(item) {
            self.world.set_firearm_code(self.srv, id, item.0 as u16, code);
        }
    }
    fn battery(&mut self, item: Item) -> u8 {
        self.world.inventory.radios.get(&(item.0 as u16)).map_or(0, |r| r.battery.clamp(0., 100.) as u8)
    }
    fn set_battery(&mut self, item: Item, percent: u8) {
        if let Some(radio) = self.world.inventory.radios.get_mut(&(item.0 as u16)) {
            radio.battery = f32::from(percent.min(100));
            if let Some((id, _)) = self.stored(item) {
                self.world.send_radio(self.srv, id);
            }
        }
    }
    fn energy(&mut self, item: Item) -> f32 {
        match self.stored(item) {
            Some((_, ItemType::MicroHID)) => self.world.inventory.micro_hids.energy(item.0 as u16),
            _ => 0.,
        }
    }
    fn set_energy(&mut self, item: Item, value: f32) {
        if let Some((_, ItemType::MicroHID)) = self.stored(item) {
            let serial = item.0 as u16;
            self.world.micro_set_energy(self.srv, serial, serial, finite(value));
        }
    }
    fn candies(&mut self, item: Item) -> Vec<Candy> {
        let candies = self.world.bag_candies(item.0 as u16);
        candies.iter().filter_map(|c| Candy::from_index((*c).into())).collect()
    }
    fn set_candies(&mut self, item: Item, candies: Vec<Candy>) {
        if let Some((id, ItemType::SCP330)) = self.stored(item) {
            let candies = candies.into_iter().filter(|c| *c != Candy::None).map(|c| c as u8);
            self.world.set_bag_candies(self.srv, id, item.0 as u16, candies.collect());
        }
    }
    fn keycard_permissions(&mut self, item: Item) -> DoorPermissions {
        let Some((_, kind)) = self.stored(item) else { return DoorPermissions::NONE };
        DoorPermissions(self.world.card_permissions(item.0 as u16, kind))
    }
    fn penetration(&mut self, item: Item) -> f32 {
        let Some((id, kind)) = self.stored(item) else { return 0. };
        self.world.firearm_penetration(self.srv, id, item.0 as u16, kind).unwrap_or(0.)
    }
}

impl PickupHost for Access<'_> {
    fn exists(&mut self, p: Pickup) -> bool {
        self.body(p).is_some()
    }
    fn kind(&mut self, p: Pickup) -> ItemType {
        self.body(p).map_or(ItemType::None, |b| b.info.kind)
    }
    fn item(&mut self, p: Pickup) -> Item {
        self.body(p).map(|b| Item(b.info.serial.into())).unwrap_or_default()
    }
    fn position(&mut self, p: Pickup) -> Vec3 {
        let body = self.world.inventory.pickups.bodies.get(&p.0);
        body.map(|b| <[f32; 3]>::from(b.position).into()).unwrap_or_default()
    }
    fn set_position(&mut self, p: Pickup, position: Vec3) {
        self.world.move_pickup(self.srv, p.0, point(position));
    }
    fn rotation(&mut self, p: Pickup) -> Quat {
        let body = self.world.inventory.pickups.bodies.get(&p.0);
        body.map(|b| crate::inventory::pickups::components(&b.rotation).into()).unwrap_or_default()
    }
    fn set_rotation(&mut self, p: Pickup, rotation: Quat) {
        if let Some(body) = self.world.inventory.pickups.bodies.get_mut(&p.0) {
            body.rotation = quaternion(turn(rotation));
            body.wake();
        }
    }
    fn set_velocity(&mut self, p: Pickup, velocity: Vec3, spin: Vec3) {
        if let Some(body) = self.world.inventory.pickups.bodies.get_mut(&p.0) {
            (body.velocity, body.angular) = (Vector::from(point(velocity)), Vector::from(point(spin)));
            body.wake();
        }
    }
    fn previous_owner(&mut self, p: Pickup) -> Option<Player> {
        self.world.inventory.pickups.bodies.get(&p.0)?.previous_owner.map(Player)
    }
    fn is_locked(&mut self, p: Pickup) -> bool {
        self.body(p).is_some_and(|b| b.info.flags & Info::LOCKED != 0)
    }
    fn set_locked(&mut self, p: Pickup, locked: bool) {
        self.flag(p, Info::LOCKED, locked);
    }
    fn is_in_use(&mut self, p: Pickup) -> bool {
        self.body(p).is_some_and(|b| b.info.flags & Info::IN_USE != 0)
    }
    fn is_live(&mut self, p: Pickup) -> bool {
        self.world.projectile_live(p.0)
    }
    fn shatter(&mut self, p: Pickup) {
        match PickupHost::kind(self, p) {
            ItemType::SCP2176 => self.world.immediately_shatter(self.srv, p.0),
            ItemType::SCP244a | ItemType::SCP244b => self.world.scp244_shatter(p.0),
            _ => {}
        }
    }
    fn ammo(&mut self, p: Pickup) -> u16 {
        match self.body(p).map(|b| b.extra) {
            Some(Extra::Ammo(amount)) => amount,
            _ => 0,
        }
    }
    fn set_ammo(&mut self, p: Pickup, amount: u16) {
        if let Some(Extra::Ammo(_)) = self.body(p).map(|b| b.extra) {
            self.world.set_pickup_extra(p.0, Extra::Ammo(amount));
        }
    }
    fn destroy(&mut self, p: Pickup) {
        self.world.destroy_pickup(self.srv, p.0);
    }
}
