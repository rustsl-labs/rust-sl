//! Inventory: StartingInventories loadouts, ItemSerialGenerator, CurItem
//! selection, body armor mobility modifiers and the owner refresh RPCs.
//! Item templates (category, armor values) come from data/items.json.
use crate::HashMap;
use crate::{
    roles::{RoleChangeReason, RoleTypeId as Role, Team},
    state::{Inventory, Item},
    World,
};
use serde::Deserialize;
use sl_core::{Server, RELIABLE};
use sl_mirror::{rpc::function_hash, NetworkWriter};
use sl_plugin::api::{self, Player};
use std::sync::OnceLock;
pub(crate) mod distributor;
pub(crate) mod lockers;
pub(crate) mod jailbird;
mod lights;
mod keycards;
mod snake;
mod melee;
pub(crate) mod micro_hid;
mod tape;
mod usables;
mod drops;
pub(crate) mod dummy;
pub(crate) mod effects;
mod scp1344;
pub(crate) mod scp1509;
mod scp1576;
mod scp244;
mod scp330;
mod holiday_effects;
mod gifts;
mod marshmallow;
mod scp_items;
pub(crate) mod firearms;
pub(crate) mod pickups;
mod projectiles;
pub(crate) mod search;
mod snowballs;
mod throwables;
pub(crate) use firearms::primary_ammo;
pub(crate) use keycards::is_keycard;
pub(crate) use throwables::{read_request as read_throwable, Request as ThrowRequest};
pub(crate) use search::{read_request as read_search, Request as SearchRequest, Searches};
pub(crate) const AUTOSYNC: &str = "InventorySystem.Items.Autosync.AutosyncMessage";
const COIN_RATE_LIMIT: f32 = 0.6;

pub const REFRESH_ITEMS: &str = "System.Void InventorySystem.Inventory::TargetRefreshItems(InventorySystem.Items.Identifiers.ItemIdentifier[])";
pub const REFRESH_AMMO: &str =
    "System.Void InventorySystem.Inventory::TargetRefreshAmmo(System.Byte[],System.UInt16[])";
/// Inventory component index on the player prefab.
pub const INVENTORY: u8 = 19;
/// Inventory.MaxSlots.
pub const MAX_SLOTS: usize = 8;
/// ItemCategory.Ammo.
const CATEGORY_AMMO: u8 = 8;
/// ItemCategory.Armor.
const CATEGORY_ARMOR: u8 = 9;
const CATEGORY_MEDICAL: u8 = 2;
/// Scp1853 is the only IHeavyItemPenaltyImmunity effect (effect index 0).
const SCP1853: usize = 0;

pub use sl_plugin::types::{AddReason, ItemType};

#[derive(Deserialize)]
// The ammo and category limits apply once pickups and drops exist.
#[allow(dead_code)]
pub(crate) struct Armor {
    pub helmet: i32,
    pub vest: i32,
    pub civilian: f32,
    pub stamina: f32,
    pub movement: f32,
    /// ArmorAmmoLimit `[ammo type, limit]`, enforced once ammo can drop.
    pub ammo: Vec<(i32, u16)>,
    /// ArmorCategoryLimitModifier `[category, extra slots]`.
    pub categories: Vec<(u8, u8)>,
}
impl Armor {
    /// BodyArmor.ProcessMultiplier: civilians feel the downsides more.
    fn process(&self, f: f32, team: Option<Team>) -> f32 {
        match team {
            Some(Team::ClassD | Team::Scientists) => (f - 1.) * self.civilian + 1.,
            _ => f,
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct AmmoPickup {
    /// AmmoPickup.SavedAmmo on the prefab.
    pub saved: u16,
    /// AmmoPickup.MaxAmmo (_maxDisplayedValue).
    pub max: u16,
}

#[derive(Deserialize)]
pub(crate) struct Template {
    pub cls: String,
    pub category: u8,
    /// Index in the FastResources item list (InventoryItemLoader order).
    #[allow(dead_code)]
    pub order: u16,
    /// ItemBase.Weight of the template (firearms without attachments).
    pub weight: f32,
    /// Asset id of ItemBase.PickupDropModel.
    pub pickup: Option<u32>,
    /// ItemThrowSettings.RandomTorqueA and RandomTorqueB.
    pub torque: [[f32; 3]; 2],
    pub ammo: Option<AmmoPickup>,
    /// ItemBase.Rarity (Common, Rare, Unique).
    #[serde(default)]
    pub rarity: u8,
    /// ItemFlags.
    #[serde(default)]
    pub flags: u64,
    pub armor: Option<Armor>,
    /// KeycardItem.OpenDoorsOnThrow.
    #[serde(default)]
    pub open_doors: bool,
    firearm: Option<firearms::Definition>,
    usable: Option<usables::Usable>,
    throwable: Option<throwables::Throwable>,
}
impl Template {
    pub(crate) fn is_firearm(&self) -> bool {
        self.firearm.is_some()
    }
}

impl Template {
    /// Scp106PocketItemManager.GetRarity.
    pub(crate) fn pocket_rarity(&self) -> usize {
        let military = usize::from(self.flags & 4 != 0);
        (military + usize::from(self.rarity.min(2))).min(2)
    }
}

pub(crate) fn prepare() {
    template(ItemType::None);
    keycards::prepare();
    pickups::shapes::prepare();
}
pub(crate) fn template(item: ItemType) -> Option<&'static Template> {
    static DATA: OnceLock<HashMap<i32, Template>> = OnceLock::new();
    DATA.get_or_init(|| serde_json::from_str(include_str!("../../../data/items.json")).unwrap())
        .get(&(item as i32))
}

/// InventoryItemLoader.AvailableItems: an IHolidayItem outside of its
/// TargetHolidays is never loaded, since this build is no development build.
pub(crate) fn available(item: ItemType, holiday: crate::Holiday) -> bool {
    use crate::Holiday::{Christmas, Halloween};
    match item {
        ItemType::None => false,
        ItemType::Snowball | ItemType::Coal | ItemType::SpecialCoal | ItemType::SCP1507Tape | ItemType::Scp021J => {
            matches!(holiday, Christmas)
        }
        ItemType::MarshmallowItem => matches!(holiday, Christmas | Halloween),
        _ => true,
    }
}

/// InventoryRoleInfo: items, then ammo in dictionary insertion order.
pub type Loadout = (&'static [ItemType], &'static [(ItemType, u16)]);

/// StartingInventories.DefinedInventories.
pub fn loadout(role: Role) -> Option<Loadout> {
    use ItemType::*;
    Some(match role {
        Role::Scientist => (&[KeycardScientist, Medkit], &[]),
        Role::FacilityGuard => (
            &[
                KeycardGuard,
                GunFSP9,
                Medkit,
                GrenadeFlash,
                Radio,
                ArmorLight,
            ],
            &[(Ammo9x19, 60)],
        ),
        Role::NtfPrivate => (
            &[KeycardMTFOperative, GunCrossvec, Medkit, Radio, ArmorCombat],
            &[(Ammo9x19, 160), (Ammo556x45, 40)],
        ),
        Role::NtfSergeant => (
            &[
                KeycardMTFOperative,
                GunE11SR,
                Medkit,
                GrenadeHE,
                Radio,
                ArmorCombat,
            ],
            &[(Ammo9x19, 40), (Ammo556x45, 120)],
        ),
        Role::NtfSpecialist => (
            &[
                KeycardMTFOperative,
                GunE11SR,
                Medkit,
                Medkit,
                GrenadeHE,
                Radio,
                ArmorCombat,
            ],
            &[(Ammo9x19, 40), (Ammo556x45, 150)],
        ),
        Role::NtfCaptain => (
            &[
                KeycardMTFCaptain,
                GunFRMG0,
                Adrenaline,
                Medkit,
                GrenadeHE,
                Radio,
                ArmorHeavy,
            ],
            &[(Ammo9x19, 40), (Ammo556x45, 230)],
        ),
        Role::ChaosConscript => (
            &[
                KeycardChaosInsurgency,
                GunAK,
                Medkit,
                Medkit,
                Painkillers,
                ArmorCombat,
            ],
            &[(Ammo762x39, 150), (Ammo12gauge, 14)],
        ),
        Role::ChaosRifleman => (
            &[
                KeycardChaosInsurgency,
                GunAK,
                Medkit,
                Painkillers,
                ArmorCombat,
            ],
            &[(Ammo762x39, 120), (Ammo12gauge, 7)],
        ),
        Role::ChaosMarauder => (
            &[
                KeycardChaosInsurgency,
                GunShotgun,
                GunRevolver,
                Medkit,
                Painkillers,
                ArmorCombat,
            ],
            &[(Ammo44cal, 24), (Ammo12gauge, 49)],
        ),
        Role::ChaosRepressor => (
            &[
                KeycardChaosInsurgency,
                GunLogicer,
                Medkit,
                Adrenaline,
                ArmorHeavy,
            ],
            &[(Ammo762x39, 200)],
        ),
        _ => return Option::None,
    })
}

/// An ItemBase instance in a player's inventory.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stored {
    pub kind: ItemType,
    /// IAcquisitionConfirmationTrigger.AcquisitionAlreadyReceived.
    pub acquired: bool,
}

/// `Dictionary<ushort, ItemBase>` with .NET enumeration order: removed slots
/// go on a LIFO free list that later insertions reuse before appending.
#[derive(Default)]
pub struct Items {
    entries: Vec<Option<(u16, Stored)>>,
    free: Vec<usize>,
    len: usize,
}
impl Items {
    pub fn len(&self) -> usize {
        self.len
    }
    fn slot(&self, serial: u16) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| e.is_some_and(|(s, _)| s == serial))
    }
    pub fn get(&self, serial: u16) -> Option<&Stored> {
        self.slot(serial)
            .and_then(|i| self.entries[i].as_ref())
            .map(|e| &e.1)
    }
    fn get_mut(&mut self, serial: u16) -> Option<&mut Stored> {
        let i = self.slot(serial)?;
        self.entries[i].as_mut().map(|e| &mut e.1)
    }
    fn insert(&mut self, serial: u16, item: Stored) {
        if let Some(i) = self.slot(serial) {
            self.entries[i] = Some((serial, item));
        } else if let Some(i) = self.free.pop() {
            self.entries[i] = Some((serial, item));
            self.len += 1;
        } else {
            self.entries.push(Some((serial, item)));
            self.len += 1;
        }
    }
    fn remove(&mut self, serial: u16) -> Option<Stored> {
        let i = self.slot(serial)?;
        let (_, item) = self.entries[i].take()?;
        self.free.push(i);
        self.len -= 1;
        Some(item)
    }
    pub fn iter(&self) -> impl Iterator<Item = (u16, Stored)> + '_ {
        self.entries.iter().flatten().copied()
    }
}

/// Inventory.UserInventory plus the server send flags.
#[derive(Default)]
pub struct UserInventory {
    pub items: Items,
    /// ReserveAmmo. Entries are only cleared, never removed, so a Vec keeps
    /// the dictionary's insertion order.
    pub ammo: Vec<(ItemType, u16)>,
    pub send_items: bool,
    pub send_ammo: bool,
}
impl UserInventory {
    pub fn cur_ammo(&self, kind: ItemType) -> u16 {
        self.ammo.iter().find(|a| a.0 == kind).map_or(0, |a| a.1)
    }
}

#[derive(Default)]
pub(crate) struct Inventories {
    cards: keycards::Database,
    pub(crate) radios: HashMap<u16, crate::voice::Radio>,
    pub users: HashMap<u32, UserInventory>,
    /// Coin._lastUseSw starts when the inventory instance is created.
    coin_last_use: HashMap<u16, f32>,
    guns: firearms::Database,
    pub(crate) lights: lights::Lights,
    pub pickups: pickups::Pickups,
    pub searches: Searches,
    pub distributor: distributor::Distributor,
    pub lockers: lockers::Lockers,
    pub(crate) usables: usables::Usables,
    effects: effects::ItemEffects,
    scp244: scp244::Scp244,
    scp244_ids: Vec<u32>,
    scp330: scp330::Scp330,
    scp1344: scp1344::Scp1344,
    jailbirds: jailbird::Jailbirds,
    pub(crate) micro_hids: micro_hid::MicroHids,
    pub(crate) scp1509: scp1509::Scp1509,
    pub(crate) marshmallows: marshmallow::Marshmallows,
    tapes: tape::Tapes,
    pub(crate) gifts: gifts::Gifts,
    pub(crate) scp1576: scp1576::Scp1576,
    pub(crate) throwables: throwables::Throwables,
    /// InventoryItemProvider: InventoriesToReplenish and PreviousInventoryPickups.
    replenish: std::collections::VecDeque<u32>,
    previous: HashMap<u32, Vec<u32>>,
    /// The hub in HintDisplay.SuppressedReceivers.
    pub(crate) collecting: Option<u32>,
    /// SingleUseKeycardItem._timeToDestroy of the destroyed ones, by serial.
    used_cards: HashMap<u16, (u32, f32)>,
    /// BodyArmorUtils.DirtyArmorPlayers, processed in the late update.
    pub(crate) armor_dirty: Vec<u32>,
    /// ItemSerialGenerator._ai, process-wide in C#.
    last_serial: u16,
}
impl Inventories {
    /// ItemSerialGenerator.GenerateNext.
    pub fn next_serial(&mut self) -> u16 {
        if self.last_serial > 65000 {
            self.last_serial = 0;
        }
        self.last_serial += 1;
        self.last_serial
    }
}

impl World {
    /// AutosyncMessage.ProcessCmd routes by sender, serial and template type.
    pub(crate) fn process_autosync(
        &mut self,
        srv: &mut Server,
        id: u32,
        serial: u16,
        kind: u8,
        payload: &[u8],
    ) {
        let Some(item) = self.inventory(id).and_then(|inv| inv.items.get(serial)) else {
            return;
        };
        if item.kind as u8 != kind {
            return;
        }
        match item.kind {
            ItemType::Coin => {}
            ItemType::Jailbird => return self.jailbird_command(srv, id, serial, payload),
            ItemType::SCP1509 => return self.scp1509_command(srv, id, serial, payload),
            ItemType::SCP1507Tape => return self.tape_command(srv, id, serial),
            ItemType::MarshmallowItem => return self.marshmallow_command(srv, id, serial, payload),
            ItemType::MicroHID => return self.micro_command(srv, id, serial, payload),
            kind if keycards::is_keycard(kind) => return self.keycard_command(srv, id, serial, kind, payload),
            _ => return self.process_firearm_sync(srv, id, serial, item.kind, payload),
        }
        if self.has_block(id, crate::blockers::blocked::ITEM_PRIMARY_ACTION) {
            return;
        }
        // Coin.ServerProcessCmd has an empty request and a single isTails
        // bool in the AutosyncRpc. There is no wear or use count in 15.0.
        let Some(last) = self.inventory.coin_last_use.get_mut(&serial) else {
            return;
        };
        if !payload.is_empty() || self.uptime - *last < COIN_RATE_LIMIT {
            return;
        }
        let before = std::mem::replace(last, self.uptime);
        let (player, item) = (Player(id), api::Item(serial.into()));
        let tails = crate::unity_random::stream().value() >= 0.5;
        let Some(asked) = ask!(self, srv, PlayerFlippingCoin { player, item, tails }) else {
            // It did not fly, so it can right away.
            self.inventory.coin_last_use.entry(serial).and_modify(|last| *last = before);
            return;
        };
        let mut w = NetworkWriter::with_capacity(7);
        w.write_u16(const { sl_mirror::message_id(AUTOSYNC) });
        w.write_u16(serial);
        w.write_u8(kind);
        w.write_u8(1);
        w.write_bool(asked.tails);
        self.animation_cue(crate::movement::bodies::Cue::Coin(serial));
        self.send_to_ready(srv, w.as_slice());
        tell!(self, srv, PlayerFlippedCoin { player, item, tails: asked.tails });
    }

    /// BodyArmorUtils.TryGetBodyArmor returns the first armor in dictionary order.
    pub(crate) fn body_armor(&self, id: u32) -> Option<&'static Armor> {
        template(self.armor_type(id)?)?.armor.as_ref()
    }

    pub(crate) fn armor_type(&self, id: u32) -> Option<ItemType> {
        self.inventory(id)?
            .items
            .iter()
            .find_map(|(_, item)| template(item.kind)?.armor.as_ref().map(|_| item.kind))
    }

    pub(crate) fn inventory(&self, id: u32) -> Option<&UserInventory> {
        self.inventory.users.get(&id)
    }
    fn user_inventory(&mut self, id: u32) -> &mut UserInventory {
        self.inventory.users.entry(id).or_default()
    }

    /// InventoryExtensions.ServerAddItem with a fresh serial for a starting item.
    pub(crate) fn server_add_item(
        &mut self,
        srv: &mut Server,
        id: u32,
        kind: ItemType,
    ) -> Option<u16> {
        self.server_add_item_reason(srv, id, kind, AddReason::StartingItem, 0)
    }
    /// InventoryExtensions.ServerAddItem.
    pub(crate) fn server_add_item_reason(
        &mut self,
        srv: &mut Server,
        id: u32,
        kind: ItemType,
        reason: AddReason,
        serial: u16,
    ) -> Option<u16> {
        let template = template(kind).filter(|_| available(kind, self.holiday));
        let full = self
            .inventory(id)
            .is_some_and(|inv| inv.items.len() >= MAX_SLOTS);
        if full && template.is_some_and(|t| t.category != CATEGORY_AMMO) {
            return None;
        }
        let serial = if serial == 0 {
            self.inventory.next_serial()
        } else {
            serial
        };
        // CreateItemInstance fails for types missing from AvailableItems.
        let template = template?;
        self.process_card(srv, kind, serial, Some(id), None);
        let inv = self.user_inventory(id);
        let item = Stored {
            kind,
            acquired: false,
        };
        inv.items.insert(serial, item);
        inv.send_items = true;
        if kind == ItemType::Coin {
            self.inventory.coin_last_use.insert(serial, self.uptime);
        }
        if template.armor.is_some() {
            self.wear_armor(srv, id, true);
            self.inventory.armor_dirty.push(id);
        }
        if let Some(def) = &template.firearm {
            self.add_firearm(srv, id, serial, kind, def, reason);
        }
        if kind == ItemType::Radio {
            self.inventory.radios.insert(serial, Default::default());
        }
        // ItemBase.OnAdded.
        self.scp_item_added(srv, id, serial, kind, matches!(reason, AddReason::PickedUp | AddReason::Scp914Upgrade));
        // AmmoItem.OnAdded: the item only carries the prefab's SavedAmmo into the reserve.
        // Ammo pickups are collected by AmmoSearchCompletor and never get here.
        if let Some(ammo) = &template.ammo {
            self.server_add_ammo(id, kind, i32::from(ammo.saved));
            self.server_remove_item(srv, id, serial);
        }
        self.achievements_item_added(srv, id, kind);
        Some(serial)
    }

    /// InventoryExtensions.ServerRemoveItem.
    pub(crate) fn server_remove_item(
        &mut self,
        srv: &mut Server,
        id: u32,
        serial: u16,
    ) -> Option<Stored> {
        let kind = self.inventory.users.get(&id)?.items.get(serial)?.kind;
        // Inventory.DestroyItemInstance: OnRemoved, then OnHolstered if held.
        self.usable_removed(srv, id, serial, kind);
        self.firearm_removed(srv, id, serial);
        let inv = self.inventory.users.get_mut(&id)?;
        let item = inv.items.remove(serial)?;
        inv.send_items = true;
        self.forget_throwable(serial);
        self.inventory.used_cards.remove(&serial);
        self.inventory.coin_last_use.remove(&serial);
        if item.kind == ItemType::Radio {
            self.inventory.radios.remove(&serial);
        }
        if template(item.kind).is_some_and(|t| t.armor.is_some()) {
            self.wear_armor(srv, id, false);
            self.inventory.armor_dirty.push(id);
        }
        if self
            .get::<Inventory>(id, INVENTORY as usize)
            .is_some_and(|i| i.item.1 == serial)
        {
            self.holster_firearm(srv, id, serial);
            self.edit::<Inventory>(id, INVENTORY as usize, 1).item = Item(-1, 0);
            self.usable_holstered(srv, id, serial, Some(item.kind));
        }
        self.forget_firearm(serial);
        Some(item)
    }

    /// InventoryExtensions.ServerSetAmmo.
    pub(crate) fn server_set_ammo(&mut self, id: u32, kind: ItemType, amount: i32) {
        let amount = amount.clamp(0, 65535) as u16;
        let inv = self.user_inventory(id);
        match inv.ammo.iter_mut().find(|a| a.0 == kind) {
            Some(entry) => entry.1 = amount,
            None => inv.ammo.push((kind, amount)),
        }
        inv.send_ammo = true;
    }

    /// InventoryExtensions.ServerAddAmmo.
    pub(crate) fn server_add_ammo(&mut self, id: u32, kind: ItemType, amount: i32) {
        if kind != ItemType::None {
            let current = self.inventory(id).map_or(0, |inv| inv.cur_ammo(kind));
            self.server_set_ammo(id, kind, i32::from(current) + amount);
        }
    }

    /// InventoryItemProvider.RoleChanged for roles spawned with AssignInventory.
    pub(crate) fn inventory_role_changed(
        &mut self,
        srv: &mut Server,
        id: u32,
        role: Role,
        reason: RoleChangeReason,
        flags: u8,
    ) {
        if flags & 1 == 0 {
            return;
        }
        let keep =
            self.auth.config.keep_items_after_escaping && reason == RoleChangeReason::Escaped;
        if keep {
            let items: Vec<_> = self.inventory(id).map_or(Vec::new(), |inv| inv.items.iter().collect());
            let mut dropped = Vec::new();
            for (serial, item) in items {
                // Worn goggles stay on, a throwable in the air is already gone.
                if item.kind == ItemType::SCP1344 {
                    self.scp1344_idle(srv, serial);
                } else if !self.throwable_pending_removal(serial) {
                    dropped.extend(self.server_drop_item(srv, id, serial));
                }
            }
            self.inventory.previous.insert(id, dropped);
        }
        self.server_grant_loadout(srv, id, role, !keep);
        self.inventory.replenish.push_back(id);
    }

    /// SingleUseKeycardItem.OnUsed with a granted request.
    pub(crate) fn single_use_card_used(&mut self, serial: u16) {
        /// SurfaceAccessPass _timeToDestroy.
        const TIME_TO_DESTROY: f32 = 2.38;
        let owner = self.inventory.users.iter().find(|(_, inv)| inv.items.get(serial).is_some());
        if let Some((&id, _)) = owner {
            self.inventory.used_cards.entry(serial).or_insert((id, TIME_TO_DESTROY));
        }
    }
    pub(crate) fn single_use_card_destroyed(&self, serial: u16) -> bool {
        self.inventory.used_cards.contains_key(&serial)
    }

    /// SingleUseKeycardItem.AlwaysUpdate.
    fn update_used_cards(&mut self, srv: &mut Server, dt: f32) {
        let mut gone = Vec::new();
        for (&serial, (id, left)) in &mut self.inventory.used_cards {
            *left -= dt;
            gone.push((serial, *id, *left <= 0.));
        }
        for (serial, id, expired) in gone {
            if expired || self.held_serial(id) != serial {
                self.server_remove_item(srv, id, serial);
            }
        }
    }

    /// InventoryItemProvider.Update: one hub per frame.
    pub(crate) fn update_kept_items(&mut self, srv: &mut Server, dt: f32) {
        self.update_used_cards(srv, dt);
        let Some(id) = self.inventory.replenish.pop_front() else { return };
        if let Some(pickups) = self.inventory.previous.remove(&id) {
            if self.sessions.contains_key(&id) {
                self.collect_kept(srv, id, pickups);
            }
        }
    }

    /// InventoryItemProvider.ServerGrantLoadout.
    pub(crate) fn server_grant_loadout(
        &mut self,
        srv: &mut Server,
        id: u32,
        role: Role,
        reset: bool,
    ) {
        let (items, ammo) = loadout(role).unwrap_or_default();
        let player = Player(id);
        let (mut items, mut ammo, mut reset) = (items.to_vec(), ammo.to_vec(), reset);
        if role.team() != Team::Dead && role != Role::None {
            let Some(asked) = ask!(self, srv, PlayerReceivingLoadout { player, items, ammo, clear: reset }) else { return };
            (items, ammo, reset) = (asked.items, asked.ammo, asked.clear);
        }
        if reset {
            while let Some((serial, _)) = self.inventory(id).and_then(|inv| inv.items.iter().next())
            {
                self.server_remove_item(srv, id, serial);
            }
            let inv = self.user_inventory(id);
            inv.ammo.clear();
            inv.send_ammo = true;
        }
        ammo.retain(|a| a.0.is_ammo());
        for &(kind, amount) in &ammo {
            self.server_add_ammo(id, kind, i32::from(amount));
        }
        for &kind in &items {
            self.server_add_item(srv, id, kind);
        }
        if role.team() != Team::Dead && role != Role::None {
            tell!(self, srv, PlayerReceivedLoadout { player, items, ammo, clear: reset });
        }
    }

    /// Inventory.ServerSelectItem.
    pub(crate) fn server_select_item(&mut self, srv: &mut Server, id: u32, serial: u16) {
        let Some(cur) = self
            .get::<Inventory>(id, INVENTORY as usize)
            .map(|i| i.item.1)
        else {
            return;
        };
        if serial == cur {
            return;
        }
        let inv = self.inventory(id);
        let current = inv.and_then(|inv| inv.items.get(cur)).copied();
        let next = inv.and_then(|inv| inv.items.get(serial)).copied();
        // On the server CurInstance always follows CurItem.
        let valid = cur == 0 || current.is_some();
        let item = if serial == 0 || next.is_some() {
            let holster = cur != 0
                && valid
                && !current.is_some_and(|c| self.item_allow_holster(id, cur, c));
            if holster || next.is_some_and(|n| !allow_equip(n) || !self.scp_item_allow_equip(serial, n.kind)) {
                return;
            }
            next.map_or(Item(-1, 0), |n| Item(n.kind as i32, serial))
        } else if !valid {
            Item(-1, 0)
        } else {
            return;
        };
        let handle = |serial: u16| (serial != 0).then_some(api::Item(serial.into()));
        let (player, old, new) = (Player(id), handle(cur), handle(item.1));
        if !allowed!(self, srv, PlayerChangingItem { player, old, item: new }) {
            return;
        }
        self.holster_firearm(srv, id, cur);
        self.equip_firearm(srv, id, item.1);
        if item.0 == ItemType::Radio as i32 {
            self.send_radio(srv, id);
        }
        let equipped = item.1;
        self.edit::<Inventory>(id, INVENTORY as usize, 1).item = item;
        self.usable_holstered(srv, id, cur, current.map(|c| c.kind));
        self.usable_equipped(srv, id, equipped);
        if let Some(next) = next {
            self.light_equipped(srv, equipped, next.kind);
        }
        tell!(self, srv, PlayerChangedItem { player, old, item: new });
        // WhiteCandy drops whatever its owner selects.
        if equipped != 0 && self.effect(id, effects::index::WHITE_CANDY) != 0 {
            self.server_drop_item(srv, id, equipped);
        }
    }

    /// ItemBase.AllowHolster of an inventory instance.
    pub(crate) fn item_allow_holster(&self, id: u32, serial: u16, item: Stored) -> bool {
        allow_holster(item)
            && self.usable_allow_holster(id, serial)
            && self.jailbird_allow_holster(serial)
            && self.tape_allow_holster(serial)
            && (item.kind != ItemType::ParticleDisruptor || self.disruptor_allow_holster(serial))
            && (item.kind != ItemType::MicroHID || self.micro_allow_holster(serial))
            && self.throwable_allow_holster(id, serial, item.kind)
    }

    /// Inventory.UserCode_CmdSelectItem.
    pub(crate) fn cmd_select_item(&mut self, srv: &mut Server, id: u32, serial: u16) {
        if !self.has_block(id, crate::blockers::blocked::OPEN_INVENTORY) {
            self.server_select_item(srv, id, serial);
        }
    }

    /// Inventory.UserCode_CmdConfirmAcquisition.
    pub(crate) fn cmd_confirm_acquisition(&mut self, srv: &mut Server, id: u32, serials: &[u16]) {
        for &serial in serials {
            let Some(inv) = self.inventory.users.get_mut(&id) else {
                return;
            };
            if let Some(item) = inv
                .items
                .get_mut(serial)
                .filter(|i| acquisition_trigger(i.kind))
            {
                if !item.acquired {
                    item.acquired = true;
                    if item.kind == ItemType::SCP330 {
                        self.scp330_confirmed(srv, id, serial);
                    }
                    self.resend_attachments(srv, serial);
                    self.send_radio(srv, id);
                }
            }
        }
    }

    /// Inventory.Update on the server: pending refreshes, then RefreshModifiers,
    /// then BodyArmorUtils.UpdateDirty from the late update.
    pub(crate) fn update_inventories(&mut self, srv: &mut Server, ids: &[u32]) {
        for &id in ids {
            self.send_inventory(srv, id);
            self.refresh_modifiers(id);
        }
        let mut dirty = std::mem::take(&mut self.inventory.armor_dirty);
        let mut seen = Vec::with_capacity(dirty.len());
        for id in dirty.drain(..) {
            if !seen.contains(&id) {
                seen.push(id);
                self.remove_exceeding_limits(srv, id);
            }
        }
        self.inventory.armor_dirty = dirty;
    }

    fn send_inventory(&mut self, srv: &mut Server, id: u32) {
        let owner = self.sessions.contains_key(&id);
        let Some(inv) = self.inventory.users.get_mut(&id) else {
            return;
        };
        if std::mem::take(&mut inv.send_items) && owner {
            // ServerSendItems copies the keys through a HashSet, which keeps
            // the dictionary order because the serials are unique.
            let mut w = NetworkWriter::new();
            w.write_i32(inv.items.len() as i32);
            for (serial, item) in inv.items.iter() {
                w.write_i32(item.kind as i32);
                w.write_u16(serial);
            }
            srv.send_target_rpc(
                None,
                id,
                INVENTORY,
                function_hash(REFRESH_ITEMS),
                w.as_slice(),
                RELIABLE,
            );
        }
        if std::mem::take(&mut inv.send_ammo) && owner {
            let keys: Vec<u8> = inv.ammo.iter().map(|a| a.0 as i32 as u8).collect();
            let mut w = NetworkWriter::new();
            w.write_bytes_and_size(Some(&keys)).unwrap();
            w.write_i32(inv.ammo.len() as i32);
            for &(_, amount) in &inv.ammo {
                w.write_u16(amount);
            }
            srv.send_target_rpc(
                None,
                id,
                INVENTORY,
                function_hash(REFRESH_AMMO),
                w.as_slice(),
                RELIABLE,
            );
        }
    }

    /// Inventory.RefreshModifiers, syncing only values that changed.
    fn refresh_modifiers(&mut self, id: u32) {
        let mut stamina = 1f32;
        let mut movement = 1f32;
        let mut sprint = 1f32;
        let mut limit = f32::MAX;
        if let Some(inv) = self.inventory.users.get(&id) {
            let immune = self
                .get::<crate::state::PlayerEffectsController>(id, 2)
                .is_some_and(|e| e.values[SCP1853] > 0);
            let team = self.current_role(id).map(|r| r.role.team());
            let equipped = self
                .get::<Inventory>(id, INVENTORY as usize)
                .map(|i| i.item.1);
            for (serial, item) in inv.items.iter() {
                if equipped == Some(serial) {
                    let (speed, usage) = self.inventory.guns.penalty(serial);
                    sprint *= speed;
                    stamina *= usage;
                    if let Some((usage, speed, max)) = self.inventory.micro_hids.held_modifiers(serial) {
                        stamina *= usage;
                        movement *= speed;
                        limit = limit.min(max);
                    }
                }
                if item.kind == ItemType::Jailbird && self.jailbird_charging(serial) {
                    movement *= jailbird::CHARGE_SPEED;
                    limit = limit.min(jailbird::CHARGE_LIMIT);
                }
                let Some(armor) = template(item.kind).and_then(|t| t.armor.as_ref()) else {
                    continue;
                };
                // BodyArmor is always worn; Scp1853 grants heavy item immunity.
                if !immune {
                    stamina *= armor.process(armor.stamina, team);
                    movement *= armor.process(armor.movement, team);
                }
            }
        }
        let Some(current) = self.get::<Inventory>(id, INVENTORY as usize) else {
            return;
        };
        let values = [
            current.stamina,
            current.limit,
            current.movement,
            current.sprint,
        ];
        let target = [stamina, limit, movement, sprint];
        let mut dirty = 0;
        for (i, (old, new)) in values.iter().zip(target).enumerate() {
            if *old != new {
                dirty |= 2 << i;
            }
        }
        if dirty != 0 {
            let inv = self.edit::<Inventory>(id, INVENTORY as usize, dirty);
            [inv.stamina, inv.limit, inv.movement, inv.sprint] = target;
        }
    }
}

/// ItemBase.AllowEquip overrides that do not depend on item state.
fn allow_equip(item: Stored) -> bool {
    template(item.kind).is_none_or(|t| t.armor.is_none())
}
/// ItemBase.AllowHolster overrides that do not depend on item state.
fn allow_holster(item: Stored) -> bool {
    // Consumables, throwables, the Jailbird and the MicroHID also check instance
    // state, see World::item_allow_holster.
    item.kind != ItemType::MarshmallowItem
}
/// Items implementing IAcquisitionConfirmationTrigger: every AutosyncItem,
/// RadioItem and Scp330Bag.
fn acquisition_trigger(kind: ItemType) -> bool {
    const TRIGGERS: &[&str] = &[
        "Firearm",
        "ParticleDisruptor",
        "MicroHIDItem",
        "JailbirdItem",
        "Scp1509Item",
        "KeycardItem",
        "ChaosKeycardItem",
        "SingleUseKeycardItem",
        "Coin",
        "TapeItem",
        "MarshmallowItem",
        "RadioItem",
        "Scp330Bag",
    ];
    template(kind).is_some_and(|t| TRIGGERS.contains(&t.cls.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{roles::RoleTypeId, test_support::Lobby};

    #[tokio::test]
    async fn coin_autosync_broadcasts_one_bool_per_flip_and_limits_each_instance() {
        let mut l = Lobby::new(2, Default::default()).await;
        let (a, b) = (l.players[0], l.players[1]);
        l.set_role(a, RoleTypeId::ClassD);
        let serial = l.world.server_add_item(&mut l.server, a, ItemType::Coin).unwrap();
        l.world.cmd_select_item(&mut l.server, a, serial);
        l.drain();
        let [lo, hi] = serial.to_le_bytes();
        let kind = ItemType::Coin as u8;
        let request = [lo, hi, kind, 0];
        let crate::incoming::Incoming::Autosync { serial, kind, payload } = crate::incoming::read(
            sl_mirror::message_id(AUTOSYNC), &mut sl_mirror::NetworkReader::new(&request),
        ).unwrap() else { panic!() };
        l.world.process_autosync(&mut l.server, a, serial, kind, payload);
        l.world.uptime += COIN_RATE_LIMIT;
        l.world.process_autosync(&mut l.server, b, serial, kind, payload);
        l.world.process_autosync(&mut l.server, a, serial, kind, &[1]);
        assert!(l.outgoing(b, AUTOSYNC).is_empty());
        for _ in 0..3 {
            l.world.process_autosync(&mut l.server, a, serial, kind, payload);
            l.world.process_autosync(&mut l.server, a, serial, kind, payload);
            let flips = l.outgoing(a, AUTOSYNC);
            assert_eq!(flips, l.outgoing(b, AUTOSYNC));
            assert_eq!(flips.len(), 1);
            assert_eq!(&flips[0][2..6], &[lo, hi, kind, 1]);
            assert!(matches!(&flips[0][6..], [0 | 1]));
            l.world.uptime += 0.61;
        }
        assert!(l.world.inventory(a).unwrap().items.get(serial).is_some());
    }

    #[test]
    fn templates_and_loadouts() {
        assert_eq!(function_hash(REFRESH_ITEMS), -865191047i32 as u16);
        assert_eq!(function_hash(REFRESH_AMMO), 1974569553i32 as u16);
        assert_eq!(ItemType::from_i32(69), Some(ItemType::Scp021J));
        assert_eq!(ItemType::from_i32(70), None);
        assert_eq!(ItemType::from_i32(-1), None);
        let combat = template(ItemType::ArmorCombat)
            .unwrap()
            .armor
            .as_ref()
            .unwrap();
        assert_eq!(
            (combat.civilian, combat.stamina, combat.movement),
            (1.5, 1.1, 1.)
        );
        assert_eq!(
            template(ItemType::Ammo9x19).unwrap().category,
            CATEGORY_AMMO
        );
        for item in ItemType::ALL {
            assert!(template(*item).is_some(), "{item:?}");
        }
        assert!(loadout(RoleTypeId::ClassD).is_none());
        assert_eq!(
            loadout(RoleTypeId::NtfCaptain).unwrap().1[1],
            (ItemType::Ammo556x45, 230)
        );
    }

    #[test]
    fn inventory_commands_decode() {
        use crate::wire::{decode, Action};
        let decode = |name: &str, bytes: &[u8]| {
            let name = format!("System.Void InventorySystem.Inventory::{name}");
            decode(
                INVENTORY,
                function_hash(&name),
                &mut sl_mirror::NetworkReader::new(bytes),
            )
            .unwrap()
        };
        assert!(matches!(
            decode("CmdSelectItem(System.UInt16)", &[7, 1]),
            Action::SelectItem(263)
        ));
        let confirm = decode(
            "CmdConfirmAcquisition(System.UInt16[])",
            &[2, 0, 0, 0, 1, 0, 2, 0],
        );
        assert!(matches!(confirm, Action::ConfirmAcquisition(s) if s == [1, 2]));
        let null = decode(
            "CmdConfirmAcquisition(System.UInt16[])",
            &[255, 255, 255, 255],
        );
        assert!(matches!(null, Action::ConfirmAcquisition(s) if s.is_empty()));
        let drop = decode("CmdDropItem(System.UInt16,System.Boolean)", &[3, 0, 1]);
        assert!(matches!(drop, Action::DropItem(3, true)));
        let ammo = decode("CmdDropAmmo(System.Byte,System.UInt16)", &[29, 15, 0]);
        assert!(matches!(ammo, Action::DropAmmo(29, 15)));
    }

    #[test]
    fn dictionary_order_reuses_freed_slots_last_in_first_out() {
        let mut items = Items::default();
        let item = |kind| Stored {
            kind,
            acquired: false,
        };
        for serial in 1..=3 {
            items.insert(serial, item(ItemType::Coin));
        }
        // ServerGrantLoadout removes ElementAt(0) repeatedly.
        for serial in 1..=3 {
            items.remove(serial);
        }
        for serial in 4..=6 {
            items.insert(serial, item(ItemType::Medkit));
        }
        assert_eq!(items.iter().map(|e| e.0).collect::<Vec<_>>(), [6, 5, 4]);
        items.insert(7, item(ItemType::Radio));
        assert_eq!(items.iter().map(|e| e.0).collect::<Vec<_>>(), [6, 5, 4, 7]);
    }

    /// Inventory target RPCs queued for a player: (function hash, payload).
    fn refreshes(l: &mut Lobby, id: u32) -> Vec<(u16, Vec<u8>)> {
        l.outgoing(id, "Mirror.RpcMessage")
            .into_iter()
            .filter(|m| m[2..6] == id.to_le_bytes() && m[6] == INVENTORY)
            .map(|m| (u16::from_le_bytes([m[7], m[8]]), m[13..].to_vec()))
            .collect()
    }
    fn refresh(l: &mut Lobby, id: u32, name: &str) -> Vec<Vec<u8>> {
        let hash = function_hash(name);
        refreshes(l, id)
            .into_iter()
            .filter_map(|(h, payload)| (h == hash).then_some(payload))
            .collect()
    }

    #[tokio::test]
    async fn loadout_serials_refresh_and_selection() {
        let mut l = Lobby::new(2, Default::default()).await;
        let [a, b] = [l.players[0], l.players[1]];
        l.set_role(a, RoleTypeId::FacilityGuard);
        l.set_role(b, RoleTypeId::Scientist);
        let ids = l.world.hub_ids();
        l.drain();
        l.world.update_inventories(&mut l.server, &ids);

        // Guard: six items with serials 1..=6, 30 in the FSP-9 and 30 in reserve.
        let mut items = vec![6, 0, 0, 0];
        for (serial, kind) in [(1u16, 4i32), (2, 23), (3, 14), (4, 26), (5, 12), (6, 36)] {
            items.extend(kind.to_le_bytes());
            items.extend(serial.to_le_bytes());
        }
        assert_eq!(refresh(&mut l, a, REFRESH_ITEMS), [items]);
        l.world.send_inventory(&mut l.server, a);
        assert!(refresh(&mut l, a, REFRESH_ITEMS).is_empty());
        let guard = l.world.inventory(a).unwrap();
        assert_eq!(guard.ammo, [(ItemType::Ammo9x19, 30)]);
        // The scientist's grant ran after the guard's: serials 7 and 8.
        let science: Vec<_> = l
            .world
            .inventory(b)
            .unwrap()
            .items
            .iter()
            .map(|e| e.0)
            .collect();
        assert_eq!(science, [7, 8]);

        // Light armor has no downsides: the modifiers stay neutral.
        let sync = l.world.get::<Inventory>(a, 19).unwrap();
        assert_eq!(
            (sync.stamina, sync.movement, sync.sprint, sync.limit),
            (1., 1., 1., f32::MAX)
        );

        // Ammo refresh: WriteBytesAndSize keys, then the ushort array.
        l.world.server_add_ammo(a, ItemType::Ammo12gauge, 70_000);
        l.world.update_inventories(&mut l.server, &ids);
        let ammo = vec![3, 0, 0, 0, 29, 19, 2, 0, 0, 0, 30, 0, 255, 255];
        assert_eq!(refresh(&mut l, a, REFRESH_AMMO), [ammo]);

        // Selecting: armor refuses to equip, the gun is selected, an unknown
        // serial keeps it, zero holsters and removal clears CurItem.
        l.world.cmd_select_item(&mut l.server, a, 6);
        assert_eq!(l.world.get::<Inventory>(a, 19).unwrap().item.1, 0);
        l.world.cmd_select_item(&mut l.server, a, 2);
        let cur = &l.world.get::<Inventory>(a, 19).unwrap().item;
        assert_eq!((cur.0, cur.1), (ItemType::GunFSP9 as i32, 2));
        l.world.cmd_select_item(&mut l.server, a, 999);
        assert_eq!(l.world.get::<Inventory>(a, 19).unwrap().item.1, 2);
        l.world.cmd_select_item(&mut l.server, a, 0);
        assert_eq!(l.world.get::<Inventory>(a, 19).unwrap().item.0, -1);
        l.world.cmd_select_item(&mut l.server, a, 3);
        l.world.server_remove_item(&mut l.server, a, 3);
        assert_eq!(l.world.get::<Inventory>(a, 19).unwrap().item.1, 0);

        // Acquisition confirmation flags only trigger items.
        l.world
            .cmd_confirm_acquisition(&mut l.server, a, &[1, 2, 5]);
        let acquired: Vec<_> = l
            .world
            .inventory(a)
            .unwrap()
            .items
            .iter()
            .map(|e| e.1.acquired)
            .collect();
        assert_eq!(acquired, [true, true, false, true, false]);
    }

    #[tokio::test]
    async fn armor_modifiers_slot_limit_and_death() {
        let mut l = Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.set_role(a, RoleTypeId::NtfCaptain);
        let ids = l.world.hub_ids();
        l.world.update_inventories(&mut l.server, &ids);
        // Heavy armor on a foundation soldier: stamina usage ×1.2.
        let sync = l.world.get::<Inventory>(a, 19).unwrap();
        assert_eq!((sync.stamina, sync.movement), (1.2, 1.));
        // A scientist feels the downsides 1.125× harder.
        l.world.server_set_role(
            &mut l.server,
            a,
            crate::roles::PlayerRoleManager {
                role: RoleTypeId::Scientist,
                flags: 0,
                ..Default::default()
            },
        );
        l.world.update_inventories(&mut l.server, &ids);
        let stamina = l.world.get::<Inventory>(a, 19).unwrap().stamina;
        assert_eq!(stamina, (1.2f32 - 1.) * 1.125 + 1.);

        // Seven loadout items plus one: the ninth regular item is refused,
        // ammo items always fit.
        assert!(l
            .world
            .server_add_item(&mut l.server, a, ItemType::Coin)
            .is_some());
        assert!(l
            .world
            .server_add_item(&mut l.server, a, ItemType::Coin)
            .is_none());
        assert!(l
            .world
            .server_add_item(&mut l.server, a, ItemType::Ammo9x19)
            .is_some());

        // Death drops everything, then Spectator resets and clears the ammo.
        l.world
            .kill_player(&mut l.server, a, crate::damage::DamageHandler::warhead());
        let inv = l.world.inventory(a).unwrap();
        assert!(inv.items.len() == 0 && inv.ammo.is_empty());
        l.drain();
        l.world.update_inventories(&mut l.server, &ids);
        let sent = refreshes(&mut l, a);
        let expected = [
            (function_hash(REFRESH_ITEMS), vec![0, 0, 0, 0]),
            (function_hash(REFRESH_AMMO), vec![1, 0, 0, 0, 0, 0, 0, 0]),
        ];
        assert_eq!(sent, expected);
        let sync = l.world.get::<Inventory>(a, 19).unwrap();
        assert_eq!(sync.stamina, 1.);
    }

    #[tokio::test]
    async fn escaping_keeps_items_behind_the_new_loadout() {
        let mut l = Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.set_role(a, RoleTypeId::Scientist);
        l.world.server_set_role(
            &mut l.server,
            a,
            crate::roles::PlayerRoleManager {
                role: RoleTypeId::NtfSpecialist,
                reason: RoleChangeReason::Escaped,
                point: crate::roles::SpawnPoint {
                    waypoint: 32,
                    ..Default::default()
                },
                ..Default::default()
            },
        );
        // The kept items lie on the floor until the next frame.
        assert_eq!(l.world.inventory(a).unwrap().items.len(), 7);
        l.world.update_kept_items(&mut l.server, 0.);
        let inv = l.world.inventory(a).unwrap();
        let kinds: Vec<_> = inv.items.iter().map(|(s, i)| (s, i.kind)).collect();
        // Seven specialist items reuse freed slots; the keycard (serial 1)
        // fits as the eighth and the scientist's medkit is refused.
        assert_eq!(kinds.len(), 8);
        assert_eq!(kinds.last(), Some(&(1, ItemType::KeycardScientist)));
        assert_eq!(
            inv.ammo,
            [(ItemType::Ammo9x19, 40), (ItemType::Ammo556x45, 110)]
        );
    }
}
