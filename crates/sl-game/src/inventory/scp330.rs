//! SCP-330: Scp330Bag, Scp330NetworkHandler, Scp330Pickup and its search
//! completor, the candies with the black candy outcomes, and the
//! Scp330Interobject bowl with its severed hands punishment.
use crate::HashMap;
use super::effects::index::*;
use super::{pickups::Extra, AddReason, ItemType, World};
use crate::{
    damage::DamageHandler,
    hints::Hint,
    state::PlayerEffectsController,
    stats::{admin, StatId},
};
use rapier3d::prelude::Vector;
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, rpc::function_hash, NetworkWriter};
use sl_plugin::{api::Player, types::Candy};

const SELECT: &str = "InventorySystem.Items.Usables.Scp330.SelectScp330Message";
const SYNC: &str = "InventorySystem.Items.Usables.Scp330.SyncScp330Message";
const SOUND_RPC: &str = "System.Void Interactables.Interobjects.Scp330Interobject::RpcMakeSound()";
/// Scp330Bag.MaxCandies.
const MAX_CANDIES: usize = 6;
/// Scp330Interobject.MaxAmountPerLife and TakeCooldown.
const MAX_PER_LIFE: usize = 2;
const TAKE_COOLDOWN: f64 = 0.1;
/// ExplosionType.PinkCandy.
const PINK_EXPLOSION: u8 = 2;

/// CandyKindID.
pub(crate) mod candy {
    pub const NONE: u8 = 0;
    pub const RAINBOW: u8 = 1;
    pub const YELLOW: u8 = 2;
    pub const PURPLE: u8 = 3;
    pub const RED: u8 = 4;
    pub const GREEN: u8 = 5;
    pub const BLUE: u8 = 6;
    pub const PINK: u8 = 7;
    pub const ORANGE: u8 = 8;
    pub const WHITE: u8 = 9;
    pub const GRAY: u8 = 10;
    pub const BLACK: u8 = 11;
    pub const BROWN: u8 = 12;
    pub const EVIL: u8 = 13;
}

/// Scp330Candies.NormalCandies with ICandy.SpawnChanceWeight. CandyPink keeps
/// the default 0 of its auto-property.
const CANDIES: [(u8, f32); 8] = [
    (candy::GREEN, 1.),
    (candy::PURPLE, 1.),
    (candy::RAINBOW, 1.),
    (candy::RED, 1.),
    (candy::YELLOW, 1.),
    (candy::BLUE, 1.),
    (candy::PINK, 0.),
    (candy::BLACK, 0.25),
];

/// Scp330Candies.HauntedCandies. ICandy.SpawnChanceWeight of the black one
/// stays CandyBlack's: HauntedCandyBlack hides the property without
/// implementing the interface again.
const HAUNTED_CANDIES: [(u8, f32); 13] = [
    (candy::GREEN, 11.),
    (candy::PURPLE, 11.),
    (candy::RAINBOW, 11.),
    (candy::RED, 11.),
    (candy::YELLOW, 11.),
    (candy::BLUE, 5.),
    (candy::PINK, 4.),
    (candy::BLACK, 0.25),
    (candy::GRAY, 9.5),
    (candy::WHITE, 10.),
    (candy::BROWN, 0.),
    (candy::ORANGE, 10.),
    (candy::EVIL, 0.5),
];

/// Scp330Candies.Candies.
fn candies(holiday: crate::Holiday) -> &'static [(u8, f32)] {
    match holiday {
        crate::Holiday::Halloween => &HAUNTED_CANDIES,
        _ => &CANDIES,
    }
}

/// RandomStatusEffectsOutcome.PossibleEffects: index, duration, intensity, max.
const RANDOM_EFFECTS: [(usize, f32, u8, Option<u8>); 10] = [
    (SCP207, 60., 1, Some(4)),
    (ANTI_SCP207, 60., 1, Some(4)),
    (BLEEDING, 20., 1, None),
    (CONCUSSED, 10., 1, None),
    (INVIGORATED, 15., 1, None),
    (SLOWNESS, 10., 25, None),
    (FLASHED, 5., 1, None),
    (POISONED, 20., 1, None),
    (MOVEMENT_BOOST, 10., 25, None),
    (LIGHTWEIGHT, 20., 60, None),
];

/// The effects HauntedCandyBlue and HauntedCandyEvil both disable.
const CANDY_DISABLED: [usize; 12] = [
    BODYSHOT_REDUCTION, INVIGORATED, MOVEMENT_BOOST, RAINBOW_TASTE, VITALITY, BLURRED, BURNED, CONCUSSED, DEAFENED,
    CARDIAC_ARREST, SCP207, ANTI_SCP207,
];

#[derive(Default, Clone)]
struct Bag {
    candies: Vec<u8>,
    selected: i32,
}

/// Scp330Interobject with its PreviousUses (hub and take time per life).
struct Bowl {
    net: u32,
    component: u8,
    point: [f32; 3],
    uses: Vec<(u32, f64)>,
}

#[derive(Default)]
pub(crate) struct Scp330 {
    bags: HashMap<u16, Bag>,
    /// Scp330Pickup.StoredCandies.
    pickups: HashMap<u32, Vec<u8>>,
    /// Pickups that have not run Scp330Pickup.Start yet.
    fresh: Vec<u32>,
    bowls: Vec<Bowl>,
    /// CandyRainbow._previousProcess, shared by every player.
    rainbow: Option<(u32, i32)>,
    /// The pickup an Scp330SearchCompletor is adding the bag for.
    adding_from: Option<u32>,
}

/// Scp330Candies.GetRandom.
pub(super) fn random_candy(holiday: crate::Holiday) -> u8 {
    let total: f32 = candies(holiday).iter().map(|c| c.1).sum();
    let mut left = crate::unity_random::stream().float(0., total);
    for &(kind, weight) in candies(holiday) {
        left -= weight;
        if left <= 0. {
            return kind;
        }
    }
    candy::NONE
}

fn sync_message(serial: u16, candies: &[u8]) -> NetworkWriter {
    let mut w = NetworkWriter::with_capacity(5 + candies.len());
    w.write_u16(const { message_id(SYNC) });
    w.write_u16(serial);
    w.write_u8(candies.len() as u8);
    w.write_bytes(candies);
    w
}

/// Scp330NetworkHandler.SerializeSelectMessage.
fn select_message(serial: u16, candy: i32, drop: bool) -> NetworkWriter {
    let mut w = NetworkWriter::with_capacity(5);
    w.write_u16(const { message_id(SELECT) });
    w.write_u16(serial);
    let n = candy + 1;
    w.write_i8(if drop { -n } else { n } as i8);
    w
}

impl World {
    fn bag_serials(&self, id: u32) -> Vec<u16> {
        self.inventory(id).map_or_else(Vec::new, |inv| {
            inv.items
                .iter()
                .filter(|(_, i)| i.kind == ItemType::SCP330)
                .map(|(s, _)| s)
                .collect()
        })
    }

    /// Scp330Bag.TryGetBag: the first bag with candies, else the last bag.
    fn try_get_bag(&self, id: u32) -> Option<u16> {
        let mut found = None;
        for serial in self.bag_serials(id) {
            found = Some(serial);
            if self.inventory.scp330.bags.get(&serial).is_some_and(|b| !b.candies.is_empty()) {
                return found;
            }
        }
        found
    }

    pub(crate) fn bag_candies(&self, serial: u16) -> &[u8] {
        self.inventory.scp330.bags.get(&serial).map_or(&[], |b| &b.candies)
    }

    /// Scp330Bag.TryAddSpecific.
    fn bag_try_add(&mut self, serial: u16, kind: u8) -> bool {
        let bag = self.inventory.scp330.bags.entry(serial).or_insert(Bag { selected: -1, ..Default::default() });
        if bag.candies.len() >= MAX_CANDIES {
            return false;
        }
        bag.candies.push(kind);
        true
    }

    /// Scp330Bag.ServerRefreshBag.
    fn refresh_bag(&mut self, srv: &mut Server, id: u32, serial: u16) {
        let candies = self.bag_candies(serial);
        if !candies.is_empty() {
            let w = sync_message(serial, candies);
            if let Some(session) = self.sessions.get(&id) {
                srv.send_bytes(session.conn, w.as_slice(), RELIABLE);
            }
        } else {
            // UsableItem.ServerRemoveSelf.
            if self.has_block(id, crate::blockers::blocked::ITEM_CONSUMPTION) {
                self.server_select_item(srv, id, 0);
            } else {
                self.server_remove_item(srv, id, serial);
            }
        }
    }

    /// Changes what is in a bag. An empty one is taken away.
    pub(crate) fn set_bag_candies(&mut self, srv: &mut Server, id: u32, serial: u16, mut candies: Vec<u8>) {
        candies.truncate(MAX_CANDIES);
        self.inventory.scp330.bags.entry(serial).or_default().candies = candies;
        self.refresh_bag(srv, id, serial);
    }

    /// Scp330Bag.ServerConfirmAcqusition: the client drops a SyncScp330Message
    /// for a bag it does not hold yet, so the candies go out again once it does.
    pub(super) fn scp330_confirmed(&mut self, srv: &mut Server, id: u32, serial: u16) {
        self.refresh_bag(srv, id, serial);
    }

    /// Scp330Bag.ServerProcessPickup.
    fn process_scp330_pickup(&mut self, srv: &mut Server, id: u32, pickup: Option<u32>) -> (bool, Option<u16>) {
        let Some(bag) = self.try_get_bag(id) else {
            let serial = pickup.and_then(|p| self.pickup(p)).map_or(0, |p| p.info.serial);
            self.inventory.scp330.adding_from = pickup;
            let bag = self.server_add_item_reason(srv, id, ItemType::SCP330, AddReason::Scp914Upgrade, serial);
            self.inventory.scp330.adding_from = None;
            return (bag.is_some(), bag);
        };
        let mut result = false;
        match pickup {
            None => result = self.bag_try_add(bag, random_candy(self.holiday)),
            Some(net) => {
                while let Some(&kind) = self.inventory.scp330.pickups.get(&net).and_then(|c| c.first()) {
                    if !self.bag_try_add(bag, kind) {
                        break;
                    }
                    result = true;
                    self.inventory.scp330.pickups.get_mut(&net).unwrap().remove(0);
                }
            }
        }
        self.refresh_bag(srv, id, bag);
        (result, Some(bag))
    }

    /// Scp330Bag.OnAdded.
    pub(super) fn scp330_added(&mut self, srv: &mut Server, id: u32, serial: u16) {
        self.inventory.scp330.bags.insert(serial, Bag { selected: -1, ..Default::default() });
        let pickup = self.inventory.scp330.adding_from.take();
        let (processed, bag) = self.process_scp330_pickup(srv, id, pickup);
        if processed && bag.is_some_and(|b| b != serial) {
            self.server_remove_item(srv, id, serial);
        }
    }

    /// Scp330Bag.TryAddCandy.
    pub(crate) fn try_add_candy(&mut self, srv: &mut Server, id: u32, kind: u8) -> bool {
        let bag = match self.try_get_bag(id) {
            Some(bag) => bag,
            None => {
                let Some(bag) = self.server_add_item_reason(srv, id, ItemType::SCP330, AddReason::Scp914Upgrade, 0)
                else {
                    return false;
                };
                if let Some(b) = self.inventory.scp330.bags.get_mut(&bag) {
                    b.candies.clear();
                }
                bag
            }
        };
        let result = self.bag_try_add(bag, kind);
        self.refresh_bag(srv, id, bag);
        result
    }

    /// Scp330Bag.CanAddCandy.
    fn can_add_candy(&self, id: u32) -> bool {
        match self.try_get_bag(id) {
            None => self.inventory(id).is_some_and(|i| i.items.len() < super::MAX_SLOTS),
            Some(bag) => self.bag_candies(bag).len() < MAX_CANDIES,
        }
    }

    /// Scp330SearchCompletor.ValidateAny and ShowOverloadHint.
    pub(super) fn candy_overload(&self, id: u32) -> Option<Hint> {
        if self.can_add_candy(id) {
            None
        } else if self.try_get_bag(id).is_some() {
            Some(Hint::CandiesFull(MAX_CANDIES as u8))
        } else {
            Some(Hint::ItemsFull(super::MAX_SLOTS as u8))
        }
    }

    /// Scp330SearchCompletor.Complete.
    pub(super) fn scp330_search_complete(&mut self, srv: &mut Server, id: u32, net: u32) {
        self.process_scp330_pickup(srv, id, Some(net));
        if self.inventory.scp330.pickups.get(&net).is_none_or(|c| c.is_empty()) {
            self.destroy_pickup(srv, net);
        } else if let Some(info) = self.pickup(net).map(|p| p.info) {
            self.set_pickup_info(net, super::pickups::Info { flags: info.flags & !super::pickups::Info::IN_USE, ..info });
        }
    }

    /// Scp330Bag.OnRemoved into a pickup: StoredCandies = Candies.
    pub(super) fn scp330_dropped(&mut self, serial: u16, net: u32) {
        let candies = self.inventory.scp330.bags.get(&serial).map(|b| b.candies.clone()).unwrap_or_default();
        self.inventory.scp330.pickups.insert(net, candies);
    }

    pub(super) fn scp330_removed(&mut self, serial: u16) {
        self.inventory.scp330.bags.remove(&serial);
    }

    pub(super) fn scp330_pickup_spawned(&mut self, net: u32) {
        self.inventory.scp330.fresh.push(net);
    }

    pub(super) fn scp330_pickup_destroyed(&mut self, net: u32) {
        self.inventory.scp330.pickups.remove(&net);
    }

    /// Scp330Bag.OnEquipped.
    pub(super) fn scp330_equipped(&mut self, serial: u16) {
        if let Some(bag) = self.inventory.scp330.bags.get_mut(&serial) {
            bag.selected = -1;
        }
    }

    /// Scp330NetworkHandler.ServerSelectMessageReceived.
    pub(crate) fn receive_scp330_select(&mut self, srv: &mut Server, id: u32, serial: u16, raw: i8) {
        let index = i32::from(raw).abs() - 1;
        let drop = raw < 0;
        let held = self.held_serial(id);
        let holding = held == serial
            && self.inventory(id).and_then(|i| i.items.get(serial)).is_some_and(|i| i.kind == ItemType::SCP330);
        if !holding || index < 0 || index as usize >= self.bag_candies(serial).len() {
            return;
        }
        if drop {
            self.drop_candy(srv, id, serial, index as usize);
        } else if !self.has_block(id, crate::blockers::blocked::ITEM_PRIMARY_ACTION) {
            self.select_candy(srv, id, serial, index as usize);
        }
    }

    /// Scp330NetworkHandler.ServerSelectCandy.
    pub(crate) fn select_candy(&mut self, srv: &mut Server, id: u32, serial: u16, index: usize) {
        let Some(&kind) = self.bag_candies(serial).get(index) else {
            return;
        };
        let (player, item) = (Player(id), sl_plugin::api::Item(serial.into()));
        if !allowed!(self, srv, PlayerUsingItem { player, item, kind: ItemType::SCP330 }) {
            return;
        }
        if let Some(bag) = self.inventory.scp330.bags.get_mut(&serial) {
            bag.selected = index as i32;
        }
        self.start_using(id, serial, ItemType::SCP330);
        self.send_authenticated(srv, &select_message(serial, i32::from(kind), false));
    }

    /// Scp330NetworkHandler.ServerDropCandy.
    pub(crate) fn drop_candy(&mut self, srv: &mut Server, id: u32, serial: u16, index: usize) {
        let Some((position, rotation)) = self.drop_pose(srv, id, ItemType::SCP330) else {
            return;
        };
        let new = self.inventory.next_serial();
        let info = super::pickups::Info { kind: ItemType::SCP330, serial: new, weight: self.item_weight(serial, ItemType::SCP330), flags: 0 };
        let Some(net) = self.spawn_pickup(srv, info, position, rotation, |_| {}) else {
            return;
        };
        if let Some(body) = self.inventory.pickups.bodies.get_mut(&net) {
            body.previous_owner = Some(id);
        }
        // Scp330Bag.TryRemove refreshes (and may remove) the bag.
        let kind = match self.inventory.scp330.bags.get_mut(&serial) {
            Some(bag) if index < bag.candies.len() => bag.candies.remove(index),
            _ => candy::NONE,
        };
        if kind != candy::NONE {
            self.refresh_bag(srv, id, serial);
            self.set_pickup_extra(net, Extra::Candy(kind));
            self.inventory.scp330.pickups.entry(net).or_default().push(kind);
        }
    }

    /// Scp956DamageHandler.ApplyDamage after a deadly hit: twenty candies fly out.
    pub(crate) fn scp956_candies(&mut self, srv: &mut Server, id: u32, velocity: [f32; 3]) {
        const CANDIES: usize = 20;
        let Some(weight) = super::template(ItemType::SCP330).map(|t| t.weight) else { return };
        let mut pink = crate::unity_random::stream().value() < 0.1;
        for _ in 0..CANDIES {
            let serial = self.inventory.next_serial();
            let Some((position, rotation)) = self.drop_pose(srv, id, ItemType::SCP330) else { return };
            let info = super::pickups::Info { kind: ItemType::SCP330, serial, weight, flags: 0 };
            let kind = match std::mem::take(&mut pink) {
                true => candy::PINK,
                false => crate::unity_random::stream().int(1, 7) as u8,
            };
            let Some(net) = self.spawn_pickup(srv, info, position, rotation, |e| *e = Extra::Candy(kind)) else { return };
            self.inventory.scp330.pickups.entry(net).or_default().push(kind);
            if let Some(body) = self.inventory.pickups.bodies.get_mut(&net) {
                body.previous_owner = Some(id);
                body.velocity = velocity.into();
                body.wake();
            }
        }
    }

    /// Scp330Bag.ServerOnUsingCompleted.
    pub(super) fn scp330_completed(&mut self, srv: &mut Server, id: u32, serial: u16) {
        let Some(bag) = self.inventory.scp330.bags.get(&serial) else {
            return;
        };
        let Some(&kind) = usize::try_from(bag.selected).ok().and_then(|i| bag.candies.get(i)) else {
            return;
        };
        self.apply_candy(srv, id, kind);
        if let Some(bag) = self.inventory.scp330.bags.get_mut(&serial) {
            if let Ok(i) = usize::try_from(bag.selected) {
                if i < bag.candies.len() {
                    bag.candies.remove(i);
                }
            }
        }
        self.server_select_item(srv, id, 0);
        if self.inventory(id).is_some_and(|i| i.items.get(serial).is_some()) {
            self.refresh_bag(srv, id, serial);
        }
    }

    /// Scp330Candies.CandiesById, then ICandy.ServerApplyEffects.
    fn apply_candy(&mut self, srv: &mut Server, id: u32, kind: u8) {
        if matches!(self.holiday, crate::Holiday::Halloween) {
            self.apply_haunted_candy(srv, id, kind);
        } else {
            self.apply_normal_candy(srv, id, kind);
        }
    }

    /// The HauntedCandies.
    fn apply_haunted_candy(&mut self, srv: &mut Server, id: u32, kind: u8) {
        match kind {
            candy::GREEN => self.set_timed_effect(id, SUGAR_HIGH, 1, 20.),
            candy::PURPLE => {
                let intensity = self.effect(id, SLOW_METABOLISM).max(1);
                self.set_timed_effect(id, SLOW_METABOLISM, intensity, 40.);
                self.stats_mut(id).add_ahp_process(330., 330., 8.25, 1., 0., false);
            }
            // This build ships no PrismaticCloud prefab, so Instantiate throws
            // before EnableEffect. The effect is granted without its cloud.
            candy::RAINBOW => self.set_timed_effect(id, PRISMATIC, 1, 3.),
            candy::RED => self.set_timed_effect(id, SPICY, 1, 10.),
            candy::YELLOW => self.set_timed_effect(id, SUGAR_RUSH, 1, 15.),
            candy::BLUE => {
                for index in CANDY_DISABLED.into_iter().chain([METAL, ORANGE_CANDY, WHITE_CANDY]) {
                    self.server_set_effect(id, index, 0);
                }
                self.server_set_effect(id, MARSHMALLOW, 1);
                self.server_set_effect(id, SUGAR_CRAVE, 1);
            }
            candy::PINK => self.candy_explode(srv, id),
            candy::BLACK => self.black_candy(srv, id),
            candy::GRAY => self.add_effect_duration(id, METAL, 1, 30.),
            candy::WHITE => self.add_effect_duration(id, WHITE_CANDY, 1, 25.),
            candy::BROWN => self.brown_candy(srv, id),
            candy::ORANGE => self.add_effect_duration(id, ORANGE_CANDY, 1, 20.),
            candy::EVIL => {
                for index in CANDY_DISABLED {
                    self.server_set_effect(id, index, 0);
                }
                self.server_set_effect(id, MARSHMALLOW, 1);
                self.release_evil(srv, id);
            }
            _ => {}
        }
    }

    /// HauntedCandyBrown: a small tantrum behind the player.
    fn brown_candy(&mut self, srv: &mut Server, id: u32) {
        if self.try_get_bag(id).is_none() || !self.current_role(id).is_some_and(|r| r.role.is_human()) {
            return;
        }
        let (Some(position), Some(yaw)) = (srv.identity(id).map(|i| i.position), self.motor_yaw(id)) else {
            return;
        };
        let mask = crate::layout::geometry::DEFAULT_LAYER as u32;
        let Some(ground) = self.layout.scene.sphere_cast(position, 0., Vector::new(0., -3., 0.), mask) else {
            return;
        };
        let (s, c) = yaw.to_radians().sin_cos();
        let back = Vector::new(-s, 0., -c);
        let root = Vector::from(position) + Vector::new(0., 1.25 - ground.distance, 0.) + back * 0.5;
        if let Some(net) = self.spawn_candy_tantrum(srv, root.into(), (back * 1.5).into()) {
            self.register_tantrum_with_teslas(srv, id, net);
        }
    }

    fn apply_normal_candy(&mut self, srv: &mut Server, id: u32, kind: u8) {
        let now = srv.local_time();
        match kind {
            candy::GREEN => {
                self.add_simple_regeneration(id, 1.5, 80.);
                self.add_effect_duration(id, VITALITY, 1, 30.);
            }
            candy::PURPLE => {
                self.add_simple_regeneration(id, 1.5, 10.);
                let intensity = self.effect(id, DAMAGE_REDUCTION).max(40);
                self.add_effect_duration(id, DAMAGE_REDUCTION, intensity, 15.);
            }
            candy::RAINBOW => {
                self.stats_mut(id).heal(15.);
                self.add_effect_duration(id, INVIGORATED, 1, 5.);
                let mut carried = 0.;
                if let Some((owner, code)) = self.inventory.scp330.rainbow {
                    if self.stats(owner).is_some() {
                        if let Some(p) = self.stats_mut(owner).ahp_process_mut(code) {
                            carried = p.amount;
                            p.amount = 0.;
                        }
                    }
                }
                let stats = self.stats_mut(id);
                let max = stats.max(StatId::Ahp);
                let code = stats.add_ahp_process(carried + 20., max, 1.2, 0.7, 10., false);
                self.inventory.scp330.rainbow = Some((id, code));
                self.set_timed_effect(id, RAINBOW_TASTE, 1, 10.);
                let bodyshot = self.effect(id, BODYSHOT_REDUCTION);
                if bodyshot < u8::MAX {
                    self.set_effect_intensity(id, BODYSHOT_REDUCTION, bodyshot + 1);
                }
            }
            candy::RED => self.add_simple_regeneration(id, 9., 5.),
            candy::YELLOW => {
                self.stats_mut(id).add(StatId::Stamina, 0.25, now);
                self.add_effect_duration(id, INVIGORATED, 1, 8.);
                let boost = self.effect(id, MOVEMENT_BOOST).saturating_add(10);
                self.add_effect_duration(id, MOVEMENT_BOOST, boost, 8.);
            }
            candy::BLUE => {
                let stats = self.stats_mut(id);
                let max = stats.max(StatId::Ahp);
                stats.add_ahp_process(30., max, 0., 0.7, 0., false);
            }
            candy::PINK => self.candy_explode(srv, id),
            candy::BLACK => self.black_candy(srv, id),
            _ => {}
        }
    }

    fn candy_explode(&mut self, srv: &mut Server, id: u32) {
        if let Some(position) = srv.identity(id).map(|i| Vector::from(i.position)) {
            let attacker = self.footprint(id);
            self.server_explode(srv, position, &attacker, PINK_EXPLOSION);
        }
    }

    /// CandyBlack: one of the available BlackCandyOutcomeBase outcomes.
    fn black_candy(&mut self, srv: &mut Server, id: u32) {
        let haunted = matches!(self.holiday, crate::Holiday::Halloween);
        let outcome = crate::unity_random::stream().int(0, 6 + i32::from(haunted));
        // The available outcomes keep their order.
        let outcome = if haunted || outcome < 3 { outcome } else { outcome + 1 };
        match outcome {
            0 => {
                // DuplicationOutcome.
                let held = self.held_serial(id);
                if self.inventory(id).and_then(|i| i.items.get(held)).is_some_and(|i| i.kind == ItemType::SCP330) {
                    self.bag_try_add(held, candy::BLACK);
                    self.bag_try_add(held, candy::BLACK);
                }
            }
            1 => self.candy_explode(srv, id),
            3 => {
                // RandomHauntedEffectsOutcome: one of the HauntedCandies.
                let kind = random_candy(self.holiday);
                self.apply_haunted_candy(srv, id, kind);
            }
            2 => {
                // RandomCandyEffectsOutcome over the candies with a weight.
                let count = crate::unity_random::stream().int(2, 5);
                let pool: Vec<(u8, f32)> = CANDIES.iter().copied().filter(|c| c.1 > 0.).collect();
                let total: f32 = pool.iter().map(|c| c.1).sum();
                for _ in 0..count {
                    let roll = crate::unity_random::stream().float(0., total);
                    let mut sum = 0.;
                    if let Some(&(kind, _)) = pool.iter().find(|c| {
                        sum += c.1;
                        roll <= sum
                    }) {
                        self.apply_normal_candy(srv, id, kind);
                    }
                }
            }
            4 => {
                // RandomStatusEffectsOutcome.
                let mut chosen = Vec::new();
                let count = crate::unity_random::stream().int(1, 4);
                for _ in 0..count {
                    chosen.push(crate::unity_random::stream().int(0, RANDOM_EFFECTS.len() as i32) as usize);
                }
                let mut effects: Vec<_> = chosen.iter().map(|&i| RANDOM_EFFECTS[i]).collect();
                effects.sort_by_key(|e| e.0);
                effects.dedup_by_key(|e| e.0);
                for (index, duration, intensity, max) in effects {
                    let Some(c) = self.get::<PlayerEffectsController>(id, 2) else {
                        return;
                    };
                    let current = c.values[index];
                    let duration = if c.duration(index) == 0. && current != 0 { 0. } else { duration };
                    let mut value = intensity.max(current);
                    if let Some(max) = max {
                        value = value.min(max);
                    }
                    self.set_timed_effect(id, index, value, duration);
                }
            }
            5 => {
                // TeleportOutcome.
                if !self.warhead.detonated && !self.warhead_in_progress() && self.movement.active(id) {
                    let zone = [1, 2][crate::unity_random::stream().int(0, 2) as usize];
                    let position = self.zone_exit_position(srv, id, zone);
                    self.override_position(srv, id, position);
                }
            }
            _ => {
                // VanishOutcome.
                self.deal_damage(srv, id, DamageHandler::silent());
            }
        }
    }

    /// Scp330Interobject.ServerInteract.
    fn interact_scp330(&mut self, srv: &mut Server, player: u32, bowl: usize) {
        let human = self.current_role(player).is_some_and(|r| r.role.is_human());
        if !human || self.has_block(player, crate::blockers::blocked::GRAB_ITEMS) {
            return;
        }
        let now = self.inventory.usables.time;
        let mut cooldown = TAKE_COOLDOWN;
        let mut uses = 0;
        for &(hub, time) in &self.inventory.scp330.bowls[bowl].uses {
            if hub == player {
                cooldown = cooldown.min(now - time);
                uses += 1;
            }
        }
        if cooldown < TAKE_COOLDOWN || !self.can_add_candy(player) {
            return;
        }
        let kind = random_candy(self.holiday);
        let god = self.stats(player).is_some_and(|s| s.has_flag(admin::GOD_MODE));
        let candy = Candy::from_index(kind.into()).unwrap_or_default();
        let lose_hands = !god && uses >= MAX_PER_LIFE;
        let by = Player(player);
        let Some(asked) = ask!(self, srv, PlayerTakingCandy { player: by, uses: uses as u32, candy, lose_hands }) else { return };
        let kind = asked.candy as u8;
        if kind == candy::NONE || !self.try_add_candy(srv, player, kind) {
            return;
        }
        let (net, component) = (self.inventory.scp330.bowls[bowl].net, self.inventory.scp330.bowls[bowl].component);
        srv.send_rpc(net, component, function_hash(SOUND_RPC), &[], RELIABLE, true);
        let bowl = &mut self.inventory.scp330.bowls[bowl];
        if asked.lose_hands {
            bowl.uses.retain(|u| u.0 != player);
            self.server_set_effect(player, SEVERED_HANDS, 1);
        } else {
            bowl.uses.push((player, now));
        }
        tell!(self, srv, PlayerTookCandy { player: by, uses: uses as u32, candy: asked.candy, lose_hands: asked.lose_hands });
    }

    /// Route an interaction to a registered Scp330Interobject.
    pub(crate) fn try_interact_scp330(&mut self, srv: &mut Server, player: u32, target: u32, collider: u8) -> bool {
        let Some(bowl) = self.inventory.scp330.bowls.iter().position(|b| b.net == target) else {
            return false;
        };
        let point = self.inventory.scp330.bowls[bowl].point;
        if collider == 0 && self.current_role(player).is_some_and(|r| r.role.is_alive()) && self.can_interact_at(srv, player, point) {
            self.interact_scp330(srv, player, bowl);
        }
        true
    }

    pub(crate) fn register_scp330_bowl(&mut self, net: u32, component: usize, point: [f32; 3]) {
        self.inventory.scp330.bowls.push(Bowl { net, component: component as u8, point, uses: Vec::new() });
    }

    pub(crate) fn clear_scp330_bowls(&mut self) {
        self.inventory.scp330.bowls.clear();
    }

    /// A new life no longer matches its previous Footprint.LifeIdentifier.
    pub(super) fn scp330_life_changed(&mut self, id: u32) {
        for bowl in &mut self.inventory.scp330.bowls {
            bowl.uses.retain(|u| u.0 != id);
        }
    }

    /// Scp330Pickup.Start destroys pickups spawned without candies.
    pub(super) fn update_scp330(&mut self, srv: &mut Server) {
        if self.inventory.scp330.fresh.is_empty() {
            return;
        }
        for net in std::mem::take(&mut self.inventory.scp330.fresh) {
            if self.inventory.scp330.pickups.get(&net).is_none_or(|c| c.is_empty()) {
                self.destroy_pickup(srv, net);
            }
        }
    }

    pub(crate) fn set_timed_effect(&mut self, id: u32, index: usize, intensity: u8, duration: f32) {
        if self.get::<PlayerEffectsController>(id, 2).is_some() {
            self.edit::<PlayerEffectsController>(id, 2, 1).timed_state(index, intensity, duration);
        }
    }

    /// ServerSetState with addDuration.
    pub(crate) fn add_effect_duration(&mut self, id: u32, index: usize, intensity: u8, duration: f32) {
        if self.get::<PlayerEffectsController>(id, 2).is_some() {
            self.edit::<PlayerEffectsController>(id, 2, 1).add_duration(index, intensity, duration);
        }
    }

    /// StatusEffectBase.Intensity setter, keeping the timer.
    pub(crate) fn set_effect_intensity(&mut self, id: u32, index: usize, intensity: u8) {
        if self.get::<PlayerEffectsController>(id, 2).is_some() {
            self.edit::<PlayerEffectsController>(id, 2, 1).set_intensity(index, intensity);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{roles::RoleTypeId, test_support::Lobby};

    async fn lobby() -> (Lobby, u32) {
        let mut l = Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.set_role(a, RoleTypeId::ClassD);
        l.drain();
        (l, a)
    }

    #[test]
    fn select_message_encodes_drop_as_negative() {
        assert_eq!(&select_message(7, 2, true).as_slice()[2..], &[7, 0, (-3i8) as u8]);
        assert_eq!(&select_message(7, 11, false).as_slice()[2..], &[7, 0, 12]);
    }

    #[tokio::test]
    async fn giving_a_bag_adds_one_random_candy_and_merges_bags() {
        let (mut l, a) = lobby().await;
        let first = l.world.server_add_item(&mut l.server, a, ItemType::SCP330).unwrap();
        assert_eq!(l.world.bag_candies(first).len(), 1);
        let sync = l.outgoing(a, SYNC);
        assert_eq!(sync.len(), 1);
        assert_eq!(sync[0][4], 1);
        // A second bag adds its candy to the first and removes itself.
        let second = l.world.server_add_item(&mut l.server, a, ItemType::SCP330).unwrap();
        assert_eq!(l.world.bag_candies(first).len(), 2);
        assert!(l.world.inventory(a).unwrap().items.get(second).is_none());
    }

    #[tokio::test]
    async fn a_scp956_kill_bursts_into_twenty_candies() {
        let (mut l, a) = lobby().await;
        let handler = |damage| {
            let mut h = DamageHandler::universal(damage, crate::damage::translations::SCP173);
            h.kind = crate::damage::Kind::Scp956 { velocity: [0., 9., 0.] };
            h
        };
        l.world.deal_damage(&mut l.server, a, handler(5.));
        assert!(l.world.inventory.scp330.pickups.is_empty());
        l.world.deal_damage(&mut l.server, a, handler(-1.));
        let pickups = &l.world.inventory.scp330.pickups;
        assert_eq!(pickups.len(), 20);
        let mut serials = crate::HashSet::default();
        for (&net, candies) in pickups {
            assert!(candies.len() == 1 && (1..=7).contains(&candies[0]));
            let p = l.world.pickup(net).unwrap();
            assert_eq!(p.extra, Extra::Candy(candies[0]));
            assert!(p.info.serial != 0 && serials.insert(p.info.serial));
        }
    }

    #[tokio::test]
    async fn eating_a_candy_applies_it_and_holsters() {
        let (mut l, a) = lobby().await;
        assert!(l.world.try_add_candy(&mut l.server, a, candy::BLUE));
        assert!(l.world.try_add_candy(&mut l.server, a, candy::RED));
        let bag = l.world.try_get_bag(a).unwrap();
        assert_eq!(l.world.bag_candies(bag), &[candy::BLUE, candy::RED]);
        l.world.cmd_select_item(&mut l.server, a, bag);
        l.drain();
        l.world.receive_scp330_select(&mut l.server, a, bag, 1);
        assert_eq!(&l.outgoing(a, SELECT)[0][2..], &[bag as u8, (bag >> 8) as u8, candy::BLUE + 1]);
        for _ in 0..32 {
            l.world.update_usables(&mut l.server, 0.05);
        }
        assert!(l.world.stats(a).unwrap().cur(StatId::Ahp) >= 29.);
        assert_eq!(l.world.bag_candies(bag), &[candy::RED]);
        assert_eq!(l.world.held_serial(a), 0);
    }

    /// Inventory.TargetRefreshItems creates the bag on the client, which then
    /// sends CmdConfirmAcquisition. SyncScp330Message is lost before that.
    fn confirm(l: &mut Lobby, a: u32) -> u16 {
        l.world.update_inventories(&mut l.server, &[a]);
        l.drain();
        let bag = l.world.try_get_bag(a).unwrap();
        let mut payload = 1i32.to_le_bytes().to_vec();
        payload.extend(bag.to_le_bytes());
        l.command(a, 19, "System.Void InventorySystem.Inventory::CmdConfirmAcquisition(System.UInt16[])", &payload);
        bag
    }
    fn select(l: &mut Lobby, a: u32, bag: u16, raw: i8) {
        let mut payload = bag.to_le_bytes().to_vec();
        l.command(a, 19, "System.Void InventorySystem.Inventory::CmdSelectItem(System.UInt16)", &payload);
        assert_eq!(l.world.held_serial(a), bag);
        payload.push(raw as u8);
        l.receive(a, SELECT, &payload);
    }
    /// The bag is gone, nothing is held and the client hears about it.
    fn assert_bag_removed(l: &mut Lobby, a: u32, bag: u16) {
        assert!(l.world.inventory(a).unwrap().items.get(bag).is_none());
        assert!(l.world.try_get_bag(a).is_none());
        assert_eq!(l.world.held_serial(a), 0);
        assert!(l.world.inventory(a).unwrap().send_items);
        l.world.update_inventories(&mut l.server, &[a]);
        assert!(!l.world.inventory(a).unwrap().send_items);
    }

    #[tokio::test]
    async fn a_confirmed_bag_sends_its_candies_again() {
        let (mut l, a) = lobby().await;
        l.world.try_add_candy(&mut l.server, a, candy::GREEN);
        let bag = confirm(&mut l, a);
        let sync = l.outgoing(a, SYNC);
        assert_eq!(sync.len(), 1);
        assert_eq!(&sync[0][2..], &[bag as u8, (bag >> 8) as u8, 1, candy::GREEN]);
    }

    #[tokio::test]
    async fn eating_the_last_candy_removes_the_bag() {
        let (mut l, a) = lobby().await;
        l.world.try_add_candy(&mut l.server, a, candy::GREEN);
        l.world.try_add_candy(&mut l.server, a, candy::YELLOW);
        let bag = confirm(&mut l, a);
        for left in [1, 0] {
            select(&mut l, a, bag, 1);
            for _ in 0..200 {
                l.world.update_usables(&mut l.server, 0.05);
            }
            assert_eq!(l.world.bag_candies(bag).len(), left);
        }
        assert_bag_removed(&mut l, a, bag);
    }

    #[tokio::test]
    async fn dropping_every_candy_removes_the_bag() {
        let (mut l, a) = lobby().await;
        l.world.try_add_candy(&mut l.server, a, candy::GREEN);
        l.world.try_add_candy(&mut l.server, a, candy::YELLOW);
        let bag = confirm(&mut l, a);
        select(&mut l, a, bag, -2);
        assert_eq!(l.world.bag_candies(bag), &[candy::GREEN]);
        l.receive(a, SELECT, &[bag as u8, (bag >> 8) as u8, -1i8 as u8]);
        assert_bag_removed(&mut l, a, bag);
        assert_eq!(l.world.inventory.scp330.pickups.len(), 2);
    }

    #[tokio::test]
    async fn dropping_a_candy_spawns_a_single_candy_pickup() {
        let (mut l, a) = lobby().await;
        l.world.try_add_candy(&mut l.server, a, candy::GREEN);
        let bag = l.world.try_get_bag(a).unwrap();
        l.world.cmd_select_item(&mut l.server, a, bag);
        l.world.receive_scp330_select(&mut l.server, a, bag, -1);
        // The emptied bag removes itself; the pickup keeps the candy.
        assert!(l.world.inventory(a).unwrap().items.get(bag).is_none());
        let (&net, stored) = l.world.inventory.scp330.pickups.iter().next().unwrap();
        assert_eq!(stored, &[candy::GREEN]);
        assert_eq!(l.world.pickup(net).unwrap().extra, Extra::Candy(candy::GREEN));
        l.world.update_usables(&mut l.server, 0.05);
        assert!(l.world.pickup(net).is_some());
        // Picking it back up empties and destroys it.
        l.world.scp330_search_complete(&mut l.server, a, net);
        assert!(l.world.pickup(net).is_none());
        let bag = l.world.try_get_bag(a).unwrap();
        assert_eq!(l.world.bag_candies(bag), &[candy::GREEN]);
    }

    #[tokio::test]
    async fn third_candy_from_the_bowl_severs_hands() {
        let (mut l, a) = lobby().await;
        l.world.register_scp330_bowl(9999, 0, [0.; 3]);
        l.world.server_set_effect(a, 57, 1); // Grappled
        l.world.interact_scp330(&mut l.server, a, 0);
        assert!(l.world.try_get_bag(a).is_none());
        l.world.server_set_effect(a, 57, 0);
        for take in 0..3 {
            l.world.inventory.usables.time += 1.;
            l.world.interact_scp330(&mut l.server, a, 0);
            let expected = if take < 2 { 0 } else { 1 };
            assert_eq!(l.world.effect(a, SEVERED_HANDS), expected, "take {take}");
        }
        let bag = l.world.try_get_bag(a).unwrap();
        assert_eq!(l.world.bag_candies(bag).len(), 3);
        // Severed hands block further takes.
        l.world.inventory.usables.time += 1.;
        l.world.interact_scp330(&mut l.server, a, 0);
        assert_eq!(l.world.bag_candies(bag).len(), 3);
    }

    #[tokio::test]
    async fn the_layout_registers_the_bowl_and_routes_interactions() {
        let (mut l, a) = lobby().await;
        l.world.generate_layout(&mut l.server, 1);
        assert!(!l.world.inventory.scp330.bowls.is_empty());
        let (net, point) = (l.world.inventory.scp330.bowls[0].net, l.world.inventory.scp330.bowls[0].point);
        l.world.override_position(&mut l.server, a, point);
        l.world.inventory.usables.time += 1.;
        assert!(l.world.try_interact_scp330(&mut l.server, a, net, 0));
        assert!(l.world.try_get_bag(a).is_some());
        assert!(!l.world.try_interact_scp330(&mut l.server, a, u32::MAX, 0));
    }
}
