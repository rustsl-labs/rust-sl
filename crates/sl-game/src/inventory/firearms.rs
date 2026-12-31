//! Firearm inventory instances and the template databases shared by all serials.
use crate::HashMap;
use super::{template, AddReason, ItemType, World, AUTOSYNC};
use crate::movement::ballistics::{ImpactSettings, Pattern};
use serde::Deserialize;
use sl_core::{ConnId, Server, RELIABLE};
use sl_mirror::{message_id, NetworkWriter};
use sl_plugin::api::{self, Player};
use std::collections::VecDeque;

mod action;
mod animator;
mod disruptor;
pub(crate) mod dummy;
mod extras;
mod pump;
mod revolver;
mod scp127;
mod voice;
#[cfg(test)]
mod range;

const CODE: &str =
    "InventorySystem.Items.Firearms.Attachments.AttachmentCodeSync+AttachmentCodeMessage";
const PACK: &str =
    "InventorySystem.Items.Firearms.Attachments.AttachmentCodeSync+AttachmentCodePackMessage";
const AUTO: &str = "AutomaticActionModule";
const PUMP: &str = "PumpActionModule";
const DOUBLE: &str = "DoubleActionModule";
const DISRUPTOR: &str = "DisruptorActionModule";
const CYLINDER: &str = "CylinderAmmoModule";
const MAG: &str = "MagazineModule";
const EQUIP: &str = "EventBasedEquipperModule";
const FLASHLIGHT: &str = "FlashlightAttachment";
const REFLEX: &str = "ReflexSightAttachment";
const MODE: &str = "DisruptorModeSelector";
const TIERS: &str = "Scp127TierManagerModule";

#[derive(Deserialize)]
pub(super) struct Definition {
    length: f32,
    category: u8,
    running: Option<[f32; 2]>,
    action: Option<action::Automatic>,
    pump: Option<pump::Settings>,
    double: Option<revolver::Settings>,
    cylinder: Option<revolver::Cylinder>,
    hit: Option<action::Hitscan>,
    buckshot: Option<action::Buckshot>,
    /// SubsequentShotsInaccuracyModule._optionalModifier.
    subsequent: Option<f32>,
    /// A7BurnEffectModule: max and per shot duration, forward offset, radius.
    burn: Option<[f32; 4]>,
    scp127: Option<scp127::Settings>,
    animator: animator::Controller,
    exposed: action::Exposed,
    impact: Option<extras::Impacts>,
    #[serde(default)]
    clutter: Vec<extras::Clutter>,
    /// BarrelTipExtension of the disruptor pickup: position and direction.
    barrel: Option<[[f32; 3]; 2]>,
    /// AnimatorReloaderModuleBase._randomize.
    #[serde(default)]
    reload_random: bool,
    modules: Vec<String>,
    weight: f32,
    attachments: Vec<Attachment>,
    penalty: Option<[f32; 4]>,
    magazine: Option<Magazine>,
    randomize: bool,
    audio: Option<action::Audio>,
}

#[derive(Deserialize)]
struct Magazine {
    ammo: i32,
    capacity: i32,
    fixed: bool,
}

/// ConditionalEvaluator.AttachmentStatusPair: attachment index and AttachmentStatus.
type Condition = (u8, u8);
type Params = Vec<(u8, f32)>;

#[derive(Deserialize)]
struct Attachment {
    #[serde(default)]
    name: i32,
    slot: u8,
    weight: f32,
    length: f32,
    params: Params,
    /// ConditionalSerializableAttachment._overrides.
    #[serde(default)]
    overrides: Vec<(Vec<Condition>, Params)>,
    /// BuckshotPatternAttachment.Pattern.
    pattern: Option<Pattern>,
}
impl Attachment {
    fn active_params(&self, code: u32) -> &[(u8, f32)] {
        let found = self.overrides.iter().find(|(when, _)| when.iter().all(|&c| holds(code, c)));
        found.map_or(&self.params, |(_, params)| params)
    }
}
/// EvaluateAttachmentCondition. Only viewmodels wait for EnabledAndReady.
fn holds(code: u32, (index, status): Condition) -> bool {
    (code & (1 << index) != 0) == (status != 0)
}

fn definition(kind: ItemType) -> Option<&'static Definition> {
    template(kind)?.firearm.as_ref()
}

/// The module type whose behaviour a subclass keeps.
fn canonical(module: &str) -> &str {
    match module {
        "Scp127ActionModule" => AUTO,
        "Scp127MagazineModule" => MAG,
        "Scp127AdsModule" | "DisruptorAdsModule" => action::ADS,
        "DisruptorAudioModule" => action::AUDIO,
        _ => module,
    }
}

/// IPrimaryAmmoContainerModule.AmmoType of a firearm.
pub(crate) fn primary_ammo(kind: ItemType) -> Option<ItemType> {
    ItemType::from_i32(definition(kind)?.container()?.0)
}

impl Definition {
    fn index(&self, module: &str) -> Option<u8> {
        self.modules
            .iter()
            .position(|m| canonical(m) == module)
            .map(|i| i as u8)
    }
    /// AmmoType and _defaultCapacity of the IPrimaryAmmoContainerModule.
    fn container(&self) -> Option<(i32, i32)> {
        let magazine = self.magazine.as_ref().map(|m| (m.ammo, m.capacity));
        magazine.or(self.cylinder.as_ref().map(|c| (c.ammo, c.capacity)))
    }
    fn ammo(&self) -> ItemType {
        self.container().and_then(|c| ItemType::from_i32(c.0)).unwrap_or(ItemType::None)
    }
    /// IAmmoContainerModule.AmmoMax.
    fn capacity(&self, code: u32) -> i32 {
        self.container().map_or(0, |c| c.1 + self.param(code, 12) as i32)
    }
    /// Subcomponents that are attachments of type `name`: attachment index and SyncId.
    fn attachments_of<'a>(&'a self, name: &'a str) -> impl Iterator<Item = (u8, u8)> + 'a {
        let all = self.modules.iter().enumerate().filter(|(_, m)| m.ends_with("Attachment"));
        all.enumerate().filter(move |(_, (_, m))| *m == name).map(|(a, (sync, _))| (a as u8, sync as u8))
    }

    // First selected attachment wins each slot. Empty slots take their first entry.
    fn validate(&self, requested: u32) -> u32 {
        let mut result = 0;
        let mut used = 0u32;
        for mask in [requested, u32::MAX] {
            for (i, a) in self.attachments.iter().enumerate() {
                let slot = 1 << a.slot;
                if mask & (1 << i) != 0 && used & slot == 0 {
                    result |= 1 << i;
                    used |= slot;
                }
            }
        }
        result
    }

    /// AttachmentsUtils.GetRandomAttachmentsCode: one Random.Range per slot run.
    fn random_code(&self) -> u32 {
        let mut code = 0u32;
        let n = self.attachments.len();
        let mut start = 0;
        let mut rng = crate::unity_random::stream();
        while start < n {
            let slot = self.attachments[start].slot;
            let mut end = start + 1;
            while end < n && self.attachments[end].slot == slot {
                end += 1;
            }
            code |= 1 << rng.int(start as i32, end as i32);
            start = end;
        }
        code
    }

    /// AttachmentsUtils.AttachmentsValue without an owner.
    fn param(&self, code: u32, key: u8) -> f32 {
        self.param_with(code, key, 0.)
    }
    /// AttachmentsUtils.AttachmentsValue: `effects` is World::weapon_effects of the owner.
    fn param_with(&self, code: u32, key: u8, effects: f32) -> f32 {
        let additive = matches!(key, 12..=15 | 21);
        let mut out = if additive { 0. } else { 1. };
        for (i, a) in self.attachments.iter().enumerate() {
            if code & (1 << i) == 0 {
                continue;
            }
            if let Some(&(_, value)) = a.active_params(code).iter().find(|(p, _)| *p == key) {
                if key == 15 {
                    out = value;
                } else {
                    out += if additive { value } else { value - 1. };
                }
            }
        }
        out += effects;
        match key {
            5 | 6 | 8 => out.max(0.2),
            9 => out.max(0.1),
            _ => out,
        }
    }

    fn fraction(&self, code: u32, base: f32, value: fn(&Attachment) -> f32) -> f32 {
        let mut weight = base;
        let (mut min, mut max) = (base, base);
        let mut slots = 0u32;
        for (i, a) in self.attachments.iter().enumerate() {
            if code & (1 << i) != 0 {
                weight += value(a);
            }
            slots |= 1 << a.slot;
        }
        while slots != 0 {
            let slot = slots.trailing_zeros() as u8;
            slots &= slots - 1;
            let mut range = (f32::MAX, f32::MIN);
            for part in self.attachments.iter().filter(|a| a.slot == slot) {
                range.0 = range.0.min(value(part));
                range.1 = range.1.max(value(part));
            }
            min += range.0;
            max += range.1;
        }
        if min == max {
            0.
        } else {
            ((weight - min) / (max - min)).clamp(0., 1.)
        }
    }

    fn movement(&self, code: u32) -> (f32, f32) {
        let Some([s0, s1, u0, u1]) = self.penalty else {
            return (1., 1.);
        };
        let t = self.fraction(code, self.weight, |a| a.weight);
        (
            (1. - (s0 + (s1 - s0) * t) / 100.).min(1.),
            (1. + (u0 + (u1 - u0) * t) / 100.).max(1.),
        )
    }
}

#[derive(Default)]
pub(super) struct Database {
    // Sync dictionaries live until NetworkUtils.ClearDatabases, including dropped guns.
    order: Vec<u16>,
    pub(super) by_serial: HashMap<u16, Gun>,
    active: HashMap<u16, action::Equipped>,
    /// Firearm instances in an inventory.
    instances: HashMap<u16, Instance>,
    /// ReserveAmmoSync.ServerLastSent by RecyclablePlayerId.
    reserves: HashMap<i32, (ItemType, u16)>,
    /// ReflexSightAttachment.SyncData by serial and attachment.
    reflex: HashMap<(u16, u8), u16>,
    /// AnimatorSpectatorSyncModule.UpdateQueue.
    spectator_queue: VecDeque<u16>,
    /// DisruptorWorldmodelActionExtension of dropped disruptors.
    disruptors: Vec<disruptor::Dropped>,
    scp127: scp127::Scp127,
    voices: voice::Voices,
}

/// Per instance fields of the modules, lost when the item leaves its inventory.
#[derive(Default)]
struct Instance {
    owner: u32,
    /// Firearm.ServerIsPersonal.
    personal: bool,
    /// ReflexSightAttachment._serverPrefsReceived by attachment.
    prefs: u32,
    /// FlashlightAttachment.nextAllowedTime.
    light: f64,
    /// DisruptorHitregModule._serverPenetrations.
    penetrations: i32,
    /// PumpActionModule._initialChambered.
    chambered: u8,
    /// Scp127MagazineModule._remainingRegenPause and _regenProgress.
    pause: f32,
    progress: f32,
}

impl Database {
    /// Moves a firearm's synced state to another serial.
    pub(super) fn rekey(&mut self, from: u16, to: u16) {
        if let Some(mut gun) = self.by_serial.remove(&from) {
            gun.serial = to;
            self.by_serial.insert(to, gun);
            for s in &mut self.order {
                if *s == from {
                    *s = to;
                }
            }
        }
    }
    pub(super) fn penalty(&self, serial: u16) -> (f32, f32) {
        self.by_serial
            .get(&serial)
            .map_or((1., 1.), |gun| gun.penalty)
    }
    /// Firearm.Weight: FirearmUtils.TotalWeightKg with the synced attachments.
    pub(super) fn weight(&self, serial: u16, kind: ItemType) -> Option<f32> {
        let def = definition(kind)?;
        let code = self.by_serial.get(&serial).map_or(0, |g| g.code);
        let mut weight = def.weight;
        for (i, a) in def.attachments.iter().enumerate() {
            if code & (1 << i) != 0 {
                weight += a.weight;
            }
        }
        Some(weight)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Gun {
    kind: ItemType,
    serial: u16,
    code: u32,
    penalty: (f32, f32),
    first: bool,
    flags: u8,
    // Zero means absent, otherwise magazine rounds plus one.
    pub(super) mag: i32,
    /// PumpActionModule.ChamberedBySerial and CockedBySerial, once synced.
    barrels: Option<(u8, u8)>,
    /// DoubleActionModule.CockedHashes.
    hammer: bool,
    /// CylinderAmmoModule.ChambersCache and its length.
    chambers: [u8; revolver::CHAMBERS],
    cached: u8,
    /// AnimationToggleableReloaderModule.SyncLoadableAmmo.
    loadable: i32,
    /// EventBasedEquipperModule.NextSeeds.
    seed: Option<u16>,
    /// LinearAdsModule.AdsData._adjustSpeed.
    ads_speed: f32,
    /// DisruptorModeSelector._singleShotModeSync.
    single_shot: bool,
    /// DisruptorActionModule.ReloadRequiredSerials.
    reload_required: bool,
    /// FlashlightAttachment.DisabledSerials.
    dark: bool,
}

pub(crate) fn autosync(serial: u16, kind: ItemType, index: u8, data: &[u8]) -> NetworkWriter {
    let n = data.len() + 1;
    let mut w = NetworkWriter::with_capacity(n + 8);
    w.write_u16(const { message_id(AUTOSYNC) });
    w.write_u16(serial);
    w.write_u8(kind as u8);
    w.write_u8(n.min(255) as u8);
    if n >= 255 {
        w.write_u16((n - 255) as u16);
    }
    w.write_u8(index);
    w.write_bytes(data);
    w
}

impl Gun {
    fn new(serial: u16, kind: ItemType, def: &Definition, code: u32) -> Self {
        Self {
            kind,
            serial,
            code,
            penalty: def.movement(code),
            first: false,
            flags: 0,
            mag: 0,
            barrels: None,
            hammer: false,
            chambers: [0; revolver::CHAMBERS],
            cached: 0,
            loadable: 0,
            seed: None,
            ads_speed: 0.,
            single_shot: false,
            reload_required: false,
            dark: false,
        }
    }
    fn send(&self, world: &World, srv: &mut Server, module: &str, data: &[u8]) {
        if let Some(index) = definition(self.kind).and_then(|def| def.index(module)) {
            let w = autosync(self.serial, self.kind, index, data);
            world.send_to_ready(srv, w.as_slice());
        }
    }
    fn send_mag(&self, world: &World, srv: &mut Server) {
        let mut data = [0; 6];
        data[..2].copy_from_slice(&self.serial.to_le_bytes());
        data[2..].copy_from_slice(&self.mag.to_le_bytes());
        self.send(world, srv, MAG, &data);
    }
    fn code(&self, world: &World, srv: &mut Server) {
        let mut w = NetworkWriter::with_capacity(8);
        w.write_u16(const { message_id(CODE) });
        w.write_u16(self.serial);
        w.write_u32(self.code);
        world.send_to_ready(srv, w.as_slice());
    }
    /// AmmoStored of the primary container.
    fn stored(&self) -> i32 {
        (self.mag - 1).max(0) + self.live()
    }
    /// ModulesUtils.GetTotalStoredAmmo.
    fn total(&self) -> i32 {
        self.stored() + i32::from(self.flags & 15) + i32::from(self.barrels.map_or(0, |b| b.0))
    }
    /// Fills the primary container without an owner.
    fn fill(&mut self, def: &Definition) {
        let max = def.capacity(self.code);
        if def.magazine.is_some() {
            self.mag = max + 1;
        } else if def.cylinder.is_some() {
            self.fill_cylinder(max);
        }
    }
}

/// A firearm instance with its owner. Module state is always read through
/// the databases because damage and events can change it at any point.
struct Ctx<'a> {
    world: &'a mut World,
    srv: &'a mut Server,
    id: u32,
    serial: u16,
    def: &'static Definition,
}

impl Ctx<'_> {
    fn gun(&self) -> Gun {
        self.world.inventory.guns.by_serial[&self.serial]
    }
    fn edit(&mut self) -> &mut Gun {
        self.world.inventory.guns.by_serial.get_mut(&self.serial).unwrap()
    }
    fn instance(&mut self) -> &mut Instance {
        self.world.inventory.guns.instances.entry(self.serial).or_default()
    }
    /// How plugins see the player and the firearm.
    fn handles(&self) -> (Player, api::Item, ItemType) {
        (Player(self.id), api::Item(self.serial.into()), self.gun().kind)
    }
    fn may_shoot(&mut self) -> bool {
        let (player, item, kind) = self.handles();
        allowed!(self.world, self.srv, PlayerShooting { player, item, kind })
    }
    fn tell_shot(&mut self) {
        let (player, item, kind) = self.handles();
        tell!(self.world, self.srv, PlayerShot { player, item, kind });
    }
    fn may_dry_fire(&mut self) -> bool {
        let (player, item, _) = self.handles();
        allowed!(self.world, self.srv, PlayerDryFiring { player, item })
    }
    fn tell_dry_fired(&mut self) {
        let (player, item, _) = self.handles();
        tell!(self.world, self.srv, PlayerDryFired { player, item });
    }
    /// The instance still exists and is Inventory.CurInstance.
    fn held(&self) -> bool {
        self.world.held_serial(self.id) == self.serial
            && self.world.inventory(self.id).is_some_and(|i| i.items.get(self.serial).is_some())
    }
    fn param(&self, key: u8) -> f32 {
        self.def.param_with(self.gun().code, key, self.world.weapon_effects(self.id, key))
    }
    fn blocked(&self, flag: u16) -> bool {
        self.world.has_block(self.id, flag)
    }
    /// `ConsumeAmmo`: no BlockedInteraction.ItemConsumption.
    fn consumes(&self) -> bool {
        !self.blocked(crate::blockers::blocked::ITEM_CONSUMPTION)
    }
    fn inventory_ammo(&self) -> i32 {
        self.world.inventory(self.id).map_or(0, |i| i.cur_ammo(self.def.ammo())).into()
    }
    fn add_ammo(&mut self, amount: i32) {
        self.world.server_add_ammo(self.id, self.def.ammo(), amount);
    }
    fn capacity(&self) -> i32 {
        self.def.capacity(self.gun().code)
    }

    /// ServerSendPublicRpc.
    fn send(&mut self, module: &str, data: &[u8]) {
        self.gun().send(self.world, self.srv, module, data);
    }
    /// ServerSendConditionalRpc.
    fn send_if(&mut self, module: &str, data: &[u8], accept: impl Fn(&World, u32) -> bool) {
        if let Some(index) = self.def.index(module) {
            self.send_index_if(index, data, accept);
        }
    }
    fn send_index_if(&mut self, index: u8, data: &[u8], accept: impl Fn(&World, u32) -> bool) {
        let w = autosync(self.serial, self.gun().kind, index, data);
        for (&id, session) in &self.world.sessions {
            if accept(self.world, id) && self.srv.connection(session.conn).is_some_and(|c| c.is_ready) {
                self.srv.send_bytes(session.conn, w.as_slice(), RELIABLE);
            }
        }
    }
    /// SendRpc(toAll: false).
    fn private(&mut self, module: &str, data: &[u8]) {
        let owner = self.id;
        self.send_if(module, data, |_, id| id == owner);
    }
    fn others(&mut self, module: &str, data: &[u8]) {
        let owner = self.id;
        self.send_if(module, data, |_, id| id != owner);
    }
    fn send_mag(&mut self) {
        self.gun().send_mag(self.world, self.srv);
    }
    /// MagazineModule.ServerModifyAmmo.
    fn modify_mag(&mut self, amount: i32) {
        let gun = self.edit();
        if gun.mag > 0 {
            gun.mag += amount;
        }
        self.send_mag();
    }
    /// EventBasedEquipperModule.ServerUpdateSeed.
    fn update_seed(&mut self) {
        if self.def.randomize {
            let seed = crate::unity_random::stream().int(0, 65535) as u16;
            self.edit().seed = Some(seed);
            let [lo, hi] = seed.to_le_bytes();
            self.send(EQUIP, &[0, lo, hi]);
        }
    }

    /// AttachmentsUtils.ApplyAttachmentsCode with OnAttachmentsApplied, then
    /// ServerResendAttachmentCode.
    fn apply_code(&mut self, code: u32) {
        let def = self.def;
        let old = std::mem::replace(&mut self.edit().code, code);
        self.edit().penalty = def.movement(code);
        for (attachment, sync) in def.attachments_of(FLASHLIGHT) {
            if (old ^ code) & (1 << attachment) != 0 && self.gun().dark {
                self.send_light(sync, true);
            }
        }
        let max = def.capacity(code);
        if def.magazine.is_some() {
            let excess = self.gun().stored() - max;
            if excess > 0 {
                self.edit().mag -= excess;
                self.add_ammo(excess);
                self.send_mag();
            }
        } else if def.cylinder.is_some() && def.capacity(old) != max {
            self.resize_cylinder(max);
        }
        self.gun().code(self.world, self.srv);
    }

    /// ItemBase.OnAdded of every module, in subcomponent order.
    fn added(&mut self, reason: AddReason) {
        let def = self.def;
        let full = matches!(reason, AddReason::AdminCommand | AddReason::Scp2536);
        for (sync, module) in def.modules.iter().enumerate() {
            match canonical(module) {
                AUTO => {
                    let flags = self.gun().flags;
                    self.send(AUTO, &[1, flags]);
                }
                PUMP => self.instance().chambered = self.gun().barrels.map_or(0, |b| b.0),
                EQUIP => self.update_seed(),
                MAG => {
                    let mag = def.magazine.as_ref().unwrap();
                    if mag.fixed {
                        self.edit().mag = self.gun().mag.max(1);
                    }
                    if full {
                        self.edit().fill(def);
                    } else if reason == AddReason::StartingItem {
                        self.insert_magazine();
                        continue;
                    }
                    self.send_mag();
                    if def.scp127.is_some() {
                        self.regenerate_dropped();
                    }
                }
                CYLINDER => {
                    let max = self.capacity();
                    if full || reason == AddReason::StartingItem {
                        self.modify_cylinder(max);
                    }
                    if reason == AddReason::StartingItem {
                        self.add_ammo(-self.gun().live());
                    }
                    self.resync_cylinder();
                }
                TIERS => self.send_tier(),
                voice::MANAGER => self.voice_added(),
                REFLEX => self.reflex_added(sync as u8),
                _ => {}
            }
        }
    }

    /// MagazineModule.ServerInsertMagazine.
    fn insert_magazine(&mut self) {
        self.edit().mag = self.gun().mag.max(1);
        self.send_mag();
        self.load_from_inventory(i32::MAX);
    }
    /// MagazineModule.ServerLoadAmmoFromInventory.
    fn load_from_inventory(&mut self, limit: i32) {
        let amount = self.inventory_ammo().min(self.capacity() - self.gun().stored()).min(limit);
        self.add_ammo(-amount);
        self.modify_mag(amount);
    }
}

impl World {
    fn firearm_ctx<'a>(&'a mut self, srv: &'a mut Server, id: u32, serial: u16) -> Option<Ctx<'a>> {
        let def = definition(self.inventory.guns.by_serial.get(&serial)?.kind)?;
        Some(Ctx { world: self, srv, id, serial, def })
    }

    /// How much armour the bullets of a firearm ignore, without its attachments.
    pub(crate) fn firearm_penetration(&mut self, srv: &mut Server, id: u32, serial: u16, kind: ItemType) -> Option<f32> {
        if kind == ItemType::ParticleDisruptor {
            return Some(disruptor::PENETRATION);
        }
        self.firearm_ctx(srv, id, serial)?.base_penetration()
    }

    /// Firearm.InitializeSubcomponents and OnAdded.
    pub(super) fn add_firearm(
        &mut self,
        srv: &mut Server,
        id: u32,
        serial: u16,
        kind: ItemType,
        def: &'static Definition,
        reason: AddReason,
    ) {
        let personal = matches!(reason, AddReason::StartingItem | AddReason::AdminCommand | AddReason::Scp2536);
        let fresh = self.inventory.guns.by_serial.get(&serial).is_none_or(|g| g.kind != kind);
        if fresh {
            self.inventory.guns.by_serial.remove(&serial);
        }
        let gun = *self.gun_entry(serial, kind, def);
        let code = if personal {
            let session = self.sessions.get(&id);
            session.and_then(|s| s.settings.attachments.get(&(kind as u8))).copied().unwrap_or(0)
        } else {
            gun.code
        };
        self.inventory.guns.instances.insert(serial, Instance { owner: id, personal, ..Default::default() });
        let mut c = Ctx { world: self, srv, id, serial, def };
        c.others(MODE, &[gun.single_shot.into()]);
        c.apply_code(def.validate(code));
        // The attachments of a new instance start disabled, and enabling one lights it.
        for (attachment, sync) in def.attachments_of(FLASHLIGHT) {
            if c.gun().dark && c.gun().code & (1 << attachment) != 0 {
                c.send_light(sync, true);
            }
        }
        c.added(reason);
    }

    /// FirearmPickup.OnDistributed: AttachmentsUtils.GetRandomAttachmentsCode
    /// (one Random.Range per slot run) and the mapgen fill to AmmoMax.
    /// `blacklist` clears attachments as PredefinedItemSpawnpoint does.
    pub(super) fn distribute_firearm(
        &mut self,
        srv: &mut Server,
        serial: u16,
        kind: ItemType,
        blacklist: Option<&[i32]>,
    ) {
        let Some(def) = definition(kind) else {
            return;
        };
        let mut code = def.random_code();
        if let Some(blacklist) = blacklist {
            // RemoveBlacklistedAttachments draws a second random code.
            code = def.random_code();
            for &name in blacklist {
                if let Some(i) = def.attachments.iter().position(|a| a.name == name) {
                    code &= !(1 << i);
                }
            }
            code = def.validate(code);
        }
        let gun = self.gun_entry(serial, kind, def);
        *gun = Gun::new(serial, kind, def, code);
        gun.fill(def);
        let gun = *gun;
        gun.code(self, srv);
    }

    /// SpawnPickup draws another serial for a map gun. The C# drops it again, because
    /// PickupSyncInfo.Equals ignores the serial. Here the state of OnDistributed moves to it, so
    /// that the guns keep their attachments and ammunition as well. Only a flashlight stays off
    /// until somebody takes the gun, unlike in the C#, because it glares in the small chambers of
    /// a locker.
    pub(super) fn rename_map_gun(&mut self, srv: &mut Server, from: u16, to: u16) {
        self.inventory.guns.rekey(from, to);
        let Some(gun) = self.inventory.guns.by_serial.get_mut(&to) else { return };
        let Some(def) = definition(gun.kind) else { return };
        gun.dark = def.attachments_of(FLASHLIGHT).any(|(a, _)| gun.code & (1 << a) != 0);
        let gun = *gun;
        gun.code(self, srv);
        if gun.dark {
            gun.send(self, srv, FLASHLIGHT, &[1]);
        }
    }

    /// ModulesUtils.GetTotalStoredAmmo with the IPrimaryAmmoContainerModule type.
    pub(crate) fn stored_ammo(&self, serial: u16, kind: ItemType) -> Option<(ItemType, i32)> {
        let ammo = primary_ammo(kind)?;
        let gun = self.inventory.guns.by_serial.get(&serial);
        Some((ammo, gun.map_or(0, Gun::total)))
    }

    /// AmmoType and AmmoMax of a firearm's IPrimaryAmmoContainerModule.
    pub(crate) fn firearm_ammo_max(&self, serial: u16, kind: ItemType) -> Option<(ItemType, i32)> {
        let code = self.inventory.guns.by_serial.get(&serial).map_or(0, |gun| gun.code);
        Some((primary_ammo(kind)?, definition(kind)?.capacity(code)))
    }

    /// The synced state of a serial, created on its first write.
    fn gun_entry(&mut self, serial: u16, kind: ItemType, def: &Definition) -> &mut Gun {
        let db = &mut self.inventory.guns;
        db.by_serial.entry(serial).or_insert_with(|| {
            if !db.order.contains(&serial) {
                db.order.push(serial);
            }
            Gun::new(serial, kind, def, def.validate(0))
        })
    }

    /// AttachmentCodeSync.ServerSetCode with a random code.
    pub(crate) fn randomize_firearm(&mut self, srv: &mut Server, serial: u16, kind: ItemType) {
        let Some(def) = definition(kind) else {
            return;
        };
        let code = def.random_code();
        let gun = self.gun_entry(serial, kind, def);
        gun.code = code;
        gun.penalty = def.movement(code);
        self.resend_attachments(srv, serial);
    }

    /// MagazineModule.ServerSetInstanceAmmo(serial, AmmoMax).
    pub(crate) fn fill_firearm(&mut self, srv: &mut Server, serial: u16, kind: ItemType) {
        let Some(def) = definition(kind).filter(|d| d.magazine.is_some()) else {
            return;
        };
        let gun = self.gun_entry(serial, kind, def);
        gun.fill(def);
        let gun = *gun;
        gun.send_mag(self, srv);
    }

    /// AttachmentsServerHandler.ServerReceiveChangeRequest. The profile keeps
    /// the request while the firearm broadcasts its revalidated slot selection.
    pub(crate) fn change_workstation_attachments(&mut self, srv: &mut Server, id: u32, requested: u32) {
        if !self.any_workstation_nearby(srv, id) {
            return;
        }
        let serial = self.held_serial(id);
        let Some(mut c) = self.firearm_ctx(srv, id, serial) else { return };
        let (player, item, kind) = c.handles();
        let old = c.gun().code;
        let Some(asked) = ask!(c.world, c.srv, PlayerChangingAttachments { player, item, old, code: requested }) else {
            return;
        };
        let requested = asked.code;
        c.apply_code(c.def.validate(requested));
        let code = c.gun().code;
        tell!(c.world, c.srv, PlayerChangedAttachments { player, item, old, code });
        if let Some(session) = self.sessions.get_mut(&id) {
            session.settings.attachments.insert(kind as u8, requested);
        }
    }

    /// GetDisplayAdsValues and GetDisplayReloadingOrUnloading.
    pub(crate) fn firearm_display(&self, serial: u16) -> (bool, bool) {
        let state = self.inventory.guns.active.get(&serial);
        state.map_or((false, false), |s| (s.ads_target(), s.reloading || s.unloading))
    }
    /// AttachmentCodeSync of a serial.
    pub(crate) fn firearm_code(&self, serial: u16) -> u32 {
        self.inventory.guns.by_serial.get(&serial).map_or(0, |g| g.code)
    }
    /// The rounds in the magazine or the cylinder, and those chambered.
    pub(crate) fn firearm_rounds(&self, serial: u16) -> Option<(u16, u16)> {
        let gun = self.inventory.guns.by_serial.get(&serial)?;
        let stored = gun.stored();
        Some((stored.max(0) as u16, (gun.total() - stored).max(0) as u16))
    }
    /// Loads the magazine, which is put in if there is none, or the cylinder.
    pub(crate) fn set_firearm_rounds(&mut self, srv: &mut Server, serial: u16, kind: ItemType, rounds: u16) {
        let Some(def) = definition(kind) else { return };
        let gun = self.gun_entry(serial, kind, def);
        if def.magazine.is_some() {
            gun.mag = i32::from(rounds) + 1;
            let gun = *gun;
            gun.send_mag(self, srv);
        } else if def.cylinder.is_some() {
            let rounds = i32::from(rounds).min(def.capacity(gun.code));
            gun.chambers.fill(0);
            gun.fill_cylinder(rounds.min(revolver::CHAMBERS as i32));
            let gun = *gun;
            gun.send_cylinder(self, srv);
        }
    }
    /// Changes the attachments of a firearm somebody has.
    pub(crate) fn set_firearm_code(&mut self, srv: &mut Server, id: u32, serial: u16, code: u32) {
        if let Some(mut c) = self.firearm_ctx(srv, id, serial) {
            c.apply_code(c.def.validate(code));
        }
    }
    /// The attachment code of the held firearm and its attachment names.
    pub(crate) fn held_attachments(&self, id: u32) -> Option<(u32, Vec<&'static str>)> {
        let serial = self.held_serial(id);
        let gun = self.inventory.guns.by_serial.get(&serial)?;
        let def = definition(self.inventory(id)?.items.get(serial)?.kind)?;
        let names = def.attachments.iter().map(|a| crate::join::attachment_name(a.name));
        Some((gun.code, names.collect()))
    }

    /// ForceAttachmentsCommand: applies the validated code to the held firearm.
    pub(crate) fn force_attachment_code(&mut self, srv: &mut Server, id: u32, requested: u32) -> u32 {
        let serial = self.held_serial(id);
        let Some(mut c) = self.firearm_ctx(srv, id, serial) else { return 0 };
        let code = c.def.validate(requested);
        c.apply_code(code);
        code
    }

    pub(super) fn resend_attachments(&self, srv: &mut Server, serial: u16) {
        if let Some(gun) = self.inventory.guns.by_serial.get(&serial) {
            gun.code(self, srv);
        }
    }

    pub(super) fn equip_firearm(&mut self, srv: &mut Server, id: u32, serial: u16) {
        let Some(mut c) = self.firearm_ctx(srv, id, serial) else {
            return;
        };
        c.gun().code(c.world, c.srv);
        let state = action::Equipped::equip(&mut c);
        self.inventory.guns.active.insert(serial, state);
    }

    pub(super) fn holster_firearm(&mut self, srv: &mut Server, id: u32, serial: u16) {
        // A firearm that ticks holsters itself once the event returns.
        let Some(state) = self.inventory.guns.active.remove(&serial) else {
            return;
        };
        if let Some(mut c) = self.firearm_ctx(srv, id, serial) {
            state.holster(&mut c);
        }
    }

    /// ItemBase.OnRemoved, before OnHolstered.
    pub(super) fn firearm_removed(&mut self, srv: &mut Server, id: u32, serial: u16) {
        let Some(mut c) = self.firearm_ctx(srv, id, serial) else {
            return;
        };
        for (_, sync) in c.def.attachments_of(FLASHLIGHT) {
            c.send_light(sync, true);
        }
        if c.def.pump.is_some() && !c.consumes() {
            let chambered = c.instance().chambered;
            let gun = c.edit();
            gun.barrels = gun.barrels.map(|b| (chambered, b.1));
        }
    }

    /// The instance and its per-instance state are destroyed.
    pub(super) fn forget_firearm(&mut self, serial: u16) {
        self.inventory.guns.instances.remove(&serial);
        self.voice_removed(serial);
    }

    pub(super) fn process_firearm_sync(
        &mut self,
        srv: &mut Server,
        id: u32,
        serial: u16,
        kind: ItemType,
        payload: &[u8],
    ) {
        let Some((&index, data)) = payload.split_first() else {
            return;
        };
        let Some(module) = definition(kind).and_then(|d| d.modules.get(usize::from(index))) else {
            return;
        };
        let equipped = self.held_serial(id) == serial;
        let Some(mut c) = self.firearm_ctx(srv, id, serial) else {
            return;
        };
        match canonical(module) {
            EQUIP => {
                c.edit().first = true;
                c.send(EQUIP, &[1]);
            }
            // SubcomponentBase.AllowCmdsWhileHolstered.
            REFLEX => c.reflex_command(index, data),
            _ if !equipped => {}
            FLASHLIGHT => c.toggle_light(index),
            module => {
                if let Some(mut state) = self.inventory.guns.active.remove(&serial) {
                    let mut c = self.firearm_ctx(srv, id, serial).unwrap();
                    state.command(&mut c, module, data);
                    self.firearm_ticked(srv, id, serial, state);
                }
            }
        }
    }

    /// Puts back the state of a firearm, or holsters it when it was unequipped
    /// or removed while its state was taken.
    fn firearm_ticked(&mut self, srv: &mut Server, id: u32, serial: u16, state: action::Equipped) {
        if self.held_serial(id) == serial {
            self.inventory.guns.active.insert(serial, state);
        } else if let Some(mut c) = self.firearm_ctx(srv, id, serial) {
            state.holster(&mut c);
        }
    }

    pub(crate) fn update_firearms(&mut self, srv: &mut Server, ids: &[u32], dt: f32) {
        self.update_dropped_disruptors(srv, dt);
        self.update_scp127(srv, dt);
        self.update_reserve_ammo(srv);
        if self.inventory.guns.active.is_empty() {
            return;
        }
        for &id in ids {
            let serial = self.held_serial(id);
            let Some(mut state) = self.inventory.guns.active.remove(&serial) else {
                continue;
            };
            let mut c = self.firearm_ctx(srv, id, serial).unwrap();
            state.update(&mut c, dt);
            self.firearm_ticked(srv, id, serial, state);
        }
        self.update_spectator_queue(srv);
    }

    /// ServerOnPlayerConnected of the first subcomponent of each type.
    pub(crate) fn send_firearms(&self, srv: &mut Server, conn: ConnId) {
        use ItemType::*;
        let db = &self.inventory.guns;
        let mut codes = NetworkWriter::new();
        codes.write_u16(const { message_id(PACK) });
        codes.write_i32(db.order.len() as i32);
        let headed = |header| {
            let mut w = NetworkWriter::new();
            w.write_u8(header);
            w
        };
        let mut mags = NetworkWriter::new();
        let (mut flags, mut first, mut barrels) = (headed(5), headed(3), headed(1));
        let (mut hammers, mut dark, mut reload) = (headed(0), headed(2), headed(2));
        let mut cylinders = Vec::new();
        for serial in &db.order {
            let gun = &db.by_serial[serial];
            codes.write_u16(*serial);
            codes.write_u32(gun.code);
            if gun.flags != 0 {
                flags.write_u16(*serial);
                flags.write_u8(gun.flags);
            }
            for (set, w) in [
                (gun.first, &mut first),
                (gun.hammer, &mut hammers),
                (gun.dark, &mut dark),
                (gun.reload_required, &mut reload),
            ] {
                if set {
                    w.write_u16(*serial);
                }
            }
            if definition(gun.kind).unwrap().magazine.is_some() {
                mags.write_u16(*serial);
                mags.write_i32(gun.mag);
            }
            if let Some((chambered, cocked)) = gun.barrels {
                barrels.write_u16(*serial);
                barrels.write_bytes(&[chambered, cocked]);
            }
            if gun.cached > 0 {
                let mut w = NetworkWriter::new();
                w.write_u16(*serial);
                w.write_bytes(&gun.cylinder_bytes());
                cylinders.push(w);
            }
        }
        srv.send_bytes(conn, codes.as_slice(), RELIABLE);
        // The A7 is the first firearm in FastResources, and SCP-127 carries its
        // own types derived from the action and the magazine. The databases are
        // sent from the serial-0 template.
        let light = definition(GunCOM15).unwrap().attachments_of(FLASHLIGHT).next().unwrap().1;
        let index = |kind, module| definition(kind).unwrap().index(module).unwrap();
        let mut messages = vec![
            (GunA7, index(GunA7, AUTO), &flags),
            (GunA7, index(GunA7, EQUIP), &first),
            (GunA7, index(GunA7, MAG), &mags),
            (GunSCP127, index(GunSCP127, AUTO), &flags),
            (GunSCP127, index(GunSCP127, MAG), &mags),
            (GunRevolver, index(GunRevolver, DOUBLE), &hammers),
            (GunShotgun, index(GunShotgun, PUMP), &barrels),
            (ParticleDisruptor, index(ParticleDisruptor, DISRUPTOR), &reload),
            (GunCOM15, light, &dark),
        ];
        messages.extend(cylinders.iter().map(|w| (GunRevolver, index(GunRevolver, CYLINDER), w)));
        for (i, (kind, index, data)) in messages.into_iter().enumerate() {
            let w = autosync(0, kind, index, data.as_slice());
            if i == 1 {
                self.send_to_ready(srv, w.as_slice());
            } else {
                srv.send_bytes(conn, w.as_slice(), RELIABLE);
            }
        }
        self.send_tiers(srv);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{incoming, roles::RoleTypeId as Role, test_support::Lobby};
    use sl_mirror::NetworkReader;

    #[test]
    fn autosync_short_and_extended_count_includes_sync_id() {
        for size in [0, 253, 254, 255, 512] {
            let data = vec![6; size];
            let w = autosync(0x1234, ItemType::GunFSP9, 11, &data);
            let bytes = &w.as_slice()[2..];
            assert_eq!(&bytes[..4], &[0x34, 0x12, 23, (size + 1).min(255) as u8]);
            if size >= 254 {
                assert_eq!(&bytes[4..6], &((size - 254) as u16).to_le_bytes());
            }
            let mut reader = NetworkReader::new(bytes);
            let incoming::Incoming::Autosync {
                serial,
                kind,
                payload,
            } = incoming::read(message_id(AUTOSYNC), &mut reader).unwrap()
            else {
                panic!()
            };
            assert_eq!((serial, kind, payload[0]), (0x1234, 23, 11));
            assert_eq!(&payload[1..], data);
            assert_eq!(reader.remaining(), 0);
        }
    }

    #[tokio::test]
    async fn guard_sends_chamber_empty_mag_then_loaded_mag_and_checks_ownership() {
        let mut l = Lobby::new(2, Default::default()).await;
        let (a, b) = (l.players[0], l.players[1]);
        l.drain();
        l.set_role(a, Role::FacilityGuard);
        let packets = l.outgoing(a, AUTOSYNC);
        let bodies: Vec<_> = packets.iter().map(|m| &m[2..]).collect();
        assert_eq!(
            bodies,
            [
                &[2, 0, 23, 3, 0, 1, 0][..],
                &[2, 0, 23, 7, 11, 2, 0, 1, 0, 0, 0],
                &[2, 0, 23, 7, 11, 2, 0, 31, 0, 0, 0],
            ]
        );
        assert_eq!(&l.outgoing(b, CODE)[0][2..], &[2, 0, 0x49, 0x14, 0, 0]);
        l.world.process_autosync(&mut l.server, b, 2, 23, &[6]);
        l.world.process_autosync(&mut l.server, a, 2, 20, &[6]);
        l.world.process_autosync(&mut l.server, a, 2, 23, &[254]);
        assert!(l.outgoing(b, AUTOSYNC).is_empty());
        l.world.process_autosync(&mut l.server, a, 2, 23, &[6]);
        assert_eq!(&l.outgoing(b, AUTOSYNC)[0][2..], &[2, 0, 23, 2, 6, 1]);
        l.world.cmd_select_item(&mut l.server, a, 2);
        l.world.cmd_select_item(&mut l.server, a, 0);
        let messages = l.outgoing(b, AUTOSYNC);
        assert_eq!(&messages[0][2..], &[2, 0, 23, 7, 11, 2, 0, 31, 0, 0, 0]);
        assert_eq!(&messages[1][2..], &[2, 0, 23, 2, 6, 2]);
        let conn = l.conn(b);
        l.world.send_firearms(&mut l.server, conn);
        assert_eq!(
            &l.outgoing(b, PACK)[0][2..],
            &[1, 0, 0, 0, 2, 0, 0x49, 0x14, 0, 0]
        );
    }

    #[tokio::test]
    async fn e11_preference_takes_first_selected_magazine_and_penalizes_equipped_only() {
        let mut l = Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.world
            .sessions
            .get_mut(&a)
            .unwrap()
            .settings
            .attachments
            .insert(20, (1 << 6) | (1 << 7));
        l.set_role(a, Role::NtfSergeant);
        let gun = l.world.inventory.guns.by_serial[&2];
        assert_eq!(gun.code & 0x1e0, 1 << 6);
        assert_eq!(gun.mag, 61);
        assert_eq!(
            l.world.inventory(a).unwrap().cur_ammo(ItemType::Ammo556x45),
            60
        );
        for serial in [0, 2, 0] {
            l.world.cmd_select_item(&mut l.server, a, serial);
            l.world.update_inventories(&mut l.server, &[a]);
            let inv = l.world.get::<crate::state::Inventory>(a, 19).unwrap();
            assert_eq!(inv.sprint, if serial == 0 { 1. } else { gun.penalty.0 });
        }
        assert!(gun.penalty.0 < 1. && gun.penalty.1 > 1.);
    }
}
