//! UsableItemsController with the consumables (Medkit, Painkillers, Adrenaline,
//! SCP-500, SCP-207, Anti-SCP-207, SCP-1853, SCP-021-J) and SCP-268.
use crate::HashMap;
use crate::blockers::blocked::{ITEM_CONSUMPTION, ITEM_PRIMARY_ACTION, ITEM_USAGE};
use super::effects::index::*;
use super::{template, ItemType, World, INVENTORY};
use crate::{
    state::{Item, PlayerEffectsController},
    stats::StatId,
    templates::{evaluate, Curve},
};
use serde::Deserialize;
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, NetworkWriter};
use sl_plugin::api::{self, Player};

/// UsableItem.TryGetSoundEmissionRange while in use.
const USABLE_SOUND_RANGE: f32 = 15.;
const STATUS: &str = "InventorySystem.Items.Usables.StatusMessage";
const COOLDOWN: &str = "InventorySystem.Items.Usables.ItemCooldownMessage";
pub(super) const START: u8 = 0;
pub(super) const CANCEL: u8 = 1;
/// WearableElements.Scp268Hat.
pub(super) const HAT: u8 = 1;
/// Scp268.InvisibilityTime and CooldownTime.
const INVISIBILITY_TIME: f64 = 15.;
const SCP268_COOLDOWN: f64 = 120.;

/// UsableItem.UseTime, MaxCancellableTime, Consumable._activationTime and
/// the _healProgress curve of Painkillers and SCP-500.
#[derive(Deserialize)]
pub(crate) struct Usable {
    #[serde(rename = "use")]
    pub(super) use_time: f32,
    pub(super) cancel: f32,
    activation: Option<f32>,
    curve: Option<Curve>,
}

#[derive(Clone, Copy)]
struct Current {
    serial: u16,
    kind: ItemType,
    start: f64,
    /// Consumable._realActivationTime.
    activation: f64,
    activated: bool,
}

/// RegenerationProcess.
struct Regeneration {
    curve: std::borrow::Cow<'static, Curve>,
    max: f32,
    speed: f32,
    hp: f32,
    heal: f32,
    elapsed: f32,
}

#[derive(Default)]
struct Handler {
    current: Option<Current>,
    regenerations: Vec<Regeneration>,
    personal: HashMap<ItemType, f64>,
}

#[derive(Default)]
pub(crate) struct Usables {
    handlers: HashMap<u32, Handler>,
    global: HashMap<u16, f64>,
    /// Scp268._isWorn with its stopwatch start, by serial.
    worn: HashMap<u16, f64>,
    /// Time.timeSinceLevelLoad, advanced by the usable update.
    pub(crate) time: f64,
}

pub(super) fn usable(kind: ItemType) -> Option<&'static Usable> {
    template(kind)?.usable.as_ref()
}

fn consumable(kind: ItemType) -> bool {
    use ItemType::*;
    matches!(
        kind,
        Medkit | Painkillers | Adrenaline | SCP500 | SCP207 | AntiSCP207 | SCP1853 | Scp021J
    )
}

/// The usables with server behaviour so far.
fn supported(kind: ItemType) -> bool {
    consumable(kind) || kind == ItemType::SCP268 || super::scp_items::handles_status(kind)
}

pub(super) fn status(status: u8, serial: u16) -> NetworkWriter {
    let mut w = NetworkWriter::with_capacity(5);
    w.write_u16(const { message_id(STATUS) });
    w.write_u8(status);
    w.write_u16(serial);
    w
}

impl World {
    pub(crate) fn held_serial(&self, id: u32) -> u16 {
        self.get::<super::Inventory>(id, INVENTORY as usize).map_or(0, |i| i.item.1)
    }

    /// UsableItemsController.GetCooldown.
    fn usable_cooldown(&self, id: u32, serial: u16, kind: ItemType) -> f32 {
        let u = &self.inventory.usables;
        let global = u.global.get(&serial).copied().unwrap_or(0.);
        let personal = u
            .handlers
            .get(&id)
            .and_then(|h| h.personal.get(&kind))
            .copied()
            .unwrap_or(0.);
        (global.max(personal) - u.time) as f32
    }

    pub(super) fn send_cooldown(&self, srv: &mut Server, id: u32, serial: u16, cooldown: f32) {
        if let Some(session) = self.sessions.get(&id) {
            let mut w = NetworkWriter::with_capacity(8);
            w.write_u16(const { message_id(COOLDOWN) });
            w.write_u16(serial);
            w.write_f32(cooldown);
            srv.send_bytes(session.conn, w.as_slice(), RELIABLE);
        }
    }

    /// UsableItem.ServerSetGlobalItemCooldown.
    pub(super) fn set_global_cooldown(&mut self, serial: u16, seconds: f64) {
        let until = self.inventory.usables.time + seconds;
        self.inventory.usables.global.insert(serial, until);
    }

    /// UsableItem.ServerSetPersonalCooldown.
    pub(super) fn set_personal_cooldown(&mut self, id: u32, kind: ItemType, seconds: f64) {
        let until = self.inventory.usables.time + seconds;
        self.inventory.usables.handlers.entry(id).or_default().personal.insert(kind, until);
    }

    /// UsableItemsController.ServerReceivedStatus.
    pub(crate) fn receive_usable_status(&mut self, srv: &mut Server, id: u32, kind: u8, serial: u16) {
        if serial == 0 || self.held_serial(id) != serial {
            return;
        }
        let Some(item) = self.inventory(id).and_then(|inv| inv.items.get(serial)).copied() else {
            return;
        };
        let Some(data) = usable(item.kind).filter(|_| supported(item.kind)) else {
            return;
        };
        let now = self.inventory.usables.time;
        match kind {
            START => {
                if self.inventory.usables.handlers.get(&id).is_some_and(|h| h.current.is_some())
                    || self.has_block(id, ITEM_PRIMARY_ACTION)
                    || !self.usable_can_start(id, serial, item.kind)
                {
                    return;
                }
                let cooldown = self.usable_cooldown(id, serial, item.kind);
                if cooldown > 0. {
                    self.send_cooldown(srv, id, serial, cooldown);
                    return;
                }
                if self.amnesia_blocks_usable(srv, id, item.kind) {
                    return;
                }
                let speed = self.item_speed_multiplier(id, item.kind);
                if speed <= 0. {
                    return;
                }
                let (player, handle) = (Player(id), api::Item(serial.into()));
                if !allowed!(self, srv, PlayerUsingItem { player, item: handle, kind: item.kind }) {
                    return;
                }
                let activation = f64::from(data.activation.unwrap_or(f32::MAX) / speed);
                let handler = self.inventory.usables.handlers.entry(id).or_default();
                handler.current =
                    Some(Current { serial, kind: item.kind, start: now, activation, activated: false });
                self.usable_started(srv, id, serial, item.kind);
                self.send_authenticated(srv, &status(START, serial));
            }
            CANCEL => {
                let using = self.inventory.usables.handlers.get(&id).and_then(|h| h.current).map(|c| c.serial);
                if self.has_block(id, ITEM_USAGE) || !self.scp_item_validate_cancel(srv, id, serial, item.kind, using) {
                    return;
                }
                let Some(current) = self.inventory.usables.handlers.get(&id).and_then(|h| h.current) else {
                    return;
                };
                let cancel = usable(current.kind).map_or(0., |u| u.cancel);
                let speed = self.item_speed_multiplier(id, current.kind);
                let (player, item) = (Player(id), api::Item(current.serial.into()));
                if current.start + f64::from(cancel / speed) > now
                    && allowed!(self, srv, PlayerCancellingItem { player, item, kind: current.kind })
                {
                    self.inventory.usables.handlers.get_mut(&id).unwrap().current = None;
                    self.usable_cancelled(srv, id, current.serial, current.kind);
                    self.send_authenticated(srv, &status(CANCEL, serial));
                    tell!(self, srv, PlayerCancelledItem { player, item, kind: current.kind });
                }
            }
            _ => {}
        }
    }

    /// UsableItem.CanStartUsing and ServerValidateStartRequest overrides.
    fn usable_can_start(&self, id: u32, serial: u16, kind: ItemType) -> bool {
        match kind {
            ItemType::SCP268 => !self.inventory.usables.worn.contains_key(&serial),
            _ => self.scp_item_can_start(id, serial, kind),
        }
    }

    /// UsableItem.OnUsingStarted overrides.
    fn usable_started(&mut self, srv: &mut Server, id: u32, serial: u16, kind: ItemType) {
        self.scp_item_started(srv, id, serial, kind);
    }

    /// UsableItem.OnUsingCancelled overrides.
    fn usable_cancelled(&mut self, srv: &mut Server, id: u32, serial: u16, kind: ItemType) {
        self.scp_item_cancelled(srv, id, serial, kind);
    }

    /// UsableItem.OnEquipped sends the remaining cooldown.
    pub(super) fn usable_equipped(&mut self, srv: &mut Server, id: u32, serial: u16) {
        let Some(item) = self.inventory(id).and_then(|inv| inv.items.get(serial)).copied() else {
            return;
        };
        if usable(item.kind).is_none() {
            self.scp_item_equipped(srv, id, serial, item.kind);
            return;
        }
        let cooldown = self.usable_cooldown(id, serial, item.kind);
        self.send_cooldown(srv, id, serial, cooldown);
        self.scp_item_equipped(srv, id, serial, item.kind);
    }

    /// UsableItem.IsUsing.
    pub(crate) fn usable_in_use(&self, id: u32, serial: u16) -> bool {
        self.inventory.usables.handlers.get(&id).and_then(|h| h.current).is_some_and(|c| c.serial == serial)
    }

    /// ISoundEmittingItem of the held item: MicroHIDItem and UsableItem.
    pub(crate) fn sound_emission_range(&self, id: u32) -> f32 {
        let serial = self.held_serial(id);
        match self.inventory(id).and_then(|inv| inv.items.get(serial)).map(|i| i.kind) {
            Some(ItemType::MicroHID) => self.micro_sound_range(serial),
            Some(_) if self.usable_in_use(id, serial) => USABLE_SOUND_RANGE,
            _ => 0.,
        }
    }

    /// ItemBase.AllowHolster of the usables.
    pub(super) fn usable_allow_holster(&self, id: u32, serial: u16) -> bool {
        let now = self.inventory.usables.time;
        let Some(current) = self
            .inventory
            .usables
            .handlers
            .get(&id)
            .and_then(|h| h.current)
            .filter(|c| c.serial == serial)
        else {
            return self.scp_item_allow_holster(id, serial, false);
        };
        if consumable(current.kind) {
            // Consumable.AllowHolster.
            return now - current.start >= current.activation;
        }
        match current.kind {
            // Scp268.AllowHolster: IsUsing implies IsWorn.
            ItemType::SCP268 => self.inventory.usables.worn.contains_key(&serial),
            _ => self.scp_item_allow_holster(id, serial, true),
        }
    }

    /// ItemBase.OnHolstered of the usables.
    pub(super) fn usable_holstered(&mut self, srv: &mut Server, id: u32, serial: u16, kind: Option<ItemType>) {
        let activated = self
            .inventory
            .usables
            .handlers
            .get(&id)
            .and_then(|h| h.current)
            .is_some_and(|c| c.serial == serial && c.activated);
        if activated {
            // Consumable.OnHolstered removes an already activated consumable.
            self.inventory.usables.handlers.get_mut(&id).unwrap().current = None;
            self.server_remove_item(srv, id, serial);
            return;
        }
        if self.inventory.usables.worn.contains_key(&serial) {
            self.scp268_set_state(srv, id, serial, false);
        }
        self.scp_item_holstered(srv, id, serial, kind);
    }

    /// ItemBase.OnRemoved of the usables, before the instance is destroyed.
    pub(super) fn usable_removed(&mut self, srv: &mut Server, id: u32, serial: u16, kind: ItemType) {
        if usable(kind).is_none() {
            self.scp_item_removed(srv, id, serial, kind);
            return;
        }
        let now = self.inventory.usables.time;
        if let Some(c) = self.inventory.usables.handlers.get(&id).and_then(|h| h.current) {
            if c.serial == serial && consumable(kind) && !c.activated && now - c.start >= c.activation {
                self.activate_effects(srv, id, kind);
            }
        }
        // Consumable.OnRemoved clears the handler whatever is being used.
        if consumable(kind) {
            if let Some(h) = self.inventory.usables.handlers.get_mut(&id) {
                h.current = None;
            }
        }
        self.scp_item_removed(srv, id, serial, kind);
    }

    /// Scp268.SetState.
    fn scp268_set_state(&mut self, srv: &mut Server, id: u32, serial: u16, state: bool) {
        if state {
            self.server_set_effect(id, INVISIBLE, 1);
            let now = self.inventory.usables.time;
            self.inventory.usables.worn.insert(serial, now);
        } else if self.inventory.usables.worn.remove(&serial).is_some() {
            self.server_set_effect(id, INVISIBLE, 0);
            self.disable_wearables(srv, id, HAT);
            let held = self.held_serial(id);
            if self.inventory(id).and_then(|i| i.items.get(held)).is_some_and(|i| i.kind == ItemType::SCP268) {
                self.server_select_item(srv, id, 0);
            }
        }
    }

    /// RegenerationProcess for UsableItem.ServerAddRegeneration.
    fn add_regeneration(&mut self, id: u32, kind: ItemType, speed: f32, hp: f32) {
        let Some(curve) = usable(kind).and_then(|u| u.curve.as_ref()) else {
            return;
        };
        let handler = self.inventory.usables.handlers.entry(id).or_default();
        handler.regenerations.push(Regeneration {
            curve: std::borrow::Cow::Borrowed(curve),
            max: curve.last().map_or(0., |k| k.0),
            speed,
            hp: hp * speed,
            heal: 0.,
            elapsed: 0.,
        });
    }

    /// Scp330Bag.AddSimpleRegeneration: AnimationCurve.Constant(0, duration, rate).
    pub(crate) fn add_simple_regeneration(&mut self, id: u32, rate: f32, duration: f32) {
        let curve = vec![(0., rate, Some(0.), Some(0.)), (duration, rate, Some(0.), Some(0.))];
        let handler = self.inventory.usables.handlers.entry(id).or_default();
        handler.regenerations.push(Regeneration {
            curve: std::borrow::Cow::Owned(curve),
            max: duration,
            speed: 1.,
            hp: 1.,
            heal: 0.,
            elapsed: 0.,
        });
    }

    /// `handler.CurrentUsable = new CurrentlyUsedItem(...)` outside the StatusMessage flow.
    pub(super) fn start_using(&mut self, id: u32, serial: u16, kind: ItemType) {
        let now = self.inventory.usables.time;
        let handler = self.inventory.usables.handlers.entry(id).or_default();
        handler.current = Some(Current { serial, kind, start: now, activation: f64::MAX, activated: false });
    }

    /// PlayerEffectsController.UseMedicalItem: IHealableEffect.IsHealable per effect.
    pub(crate) fn use_medical_item(&mut self, id: u32, kind: ItemType) {
        use ItemType::{Adrenaline, Medkit, Painkillers, SCP500};
        let Some(values) = self.get::<PlayerEffectsController>(id, 2).map(|e| e.values.clone()) else {
            return;
        };
        for (index, &value) in values.iter().enumerate() {
            if value == 0 {
                continue;
            }
            let heal = match index {
                SCP1853 | DEAFENED | POISONED | SCP207 | ANTI_SCP207 | SLOW_METABOLISM | TRAUMATIZED_BY_EVIL
                | SCP559 => {
                    kind == SCP500
                }
                BLEEDING => {
                    // Bleeding.IsHealable.
                    if kind == SCP500 {
                        self.calm_bleeding(id);
                    }
                    kind == Medkit
                }
                BURNED => matches!(kind, Medkit | SCP500),
                CONCUSSED => matches!(kind, SCP500 | Adrenaline | Painkillers),
                CARDIAC_ARREST => matches!(kind, SCP500 | Adrenaline),
                BLINDNESS => {
                    // Blindness.OnHeal (ICustomHealableEffect).
                    if kind == SCP500 && value > 15 && value <= 100 {
                        self.server_set_effect(id, BLINDNESS, 15);
                    }
                    false
                }
                HEXED => {
                    // Hexed.OnHeal: TimeLeft *= _adrenalineReductionMult.
                    if kind == Adrenaline {
                        self.edit::<PlayerEffectsController>(id, 2, 0).scale_time_left(HEXED, 0.5);
                    }
                    false
                }
                _ => false,
            };
            if heal {
                self.server_set_effect(id, index, 0);
            }
        }
    }

    /// Consumable.ActivateEffects and each OnEffectsActivated.
    fn activate_effects(&mut self, srv: &mut Server, id: u32, kind: ItemType) {
        if self.has_block(id, ITEM_CONSUMPTION) {
            return;
        }
        let now = srv.local_time();
        match kind {
            ItemType::Medkit => {
                self.stats_mut(id).heal(65.);
                self.use_medical_item(id, kind);
            }
            ItemType::Painkillers => {
                self.add_regeneration(id, kind, 1. / 15., 50.);
                self.use_medical_item(id, kind);
            }
            ItemType::Adrenaline => {
                let stats = self.stats_mut(id);
                stats.add(StatId::Stamina, 1., now);
                stats.add_ahp(40.);
                // EnableEffect<Invigorated>(8, addDuration: true).
                if self.get::<PlayerEffectsController>(id, 2).is_some() {
                    self.edit::<PlayerEffectsController>(id, 2, 1).add_duration(INVIGORATED, 1, 8.);
                }
                self.use_medical_item(id, kind);
                self.server_set_effect(id, AMNESIA_VISION, 0);
            }
            ItemType::SCP500 => {
                if self.stats(id).is_some_and(|s| s.cur(StatId::Health) < 20.) {
                    self.achieve(srv, id, crate::achievements::Name::CrisisAverted);
                }
                self.stats_mut(id).heal(100.);
                self.add_regeneration(id, kind, 0.1, 100.);
                self.use_medical_item(id, kind);
            }
            ItemType::SCP207 => {
                self.stats_mut(id).set(StatId::Stamina, 1., now);
                self.stats_mut(id).heal(30.);
                let intensity = self.effect(id, SCP207);
                if intensity < 4 {
                    self.server_set_effect(id, SCP207, intensity + 1);
                }
            }
            ItemType::AntiSCP207 => {
                let intensity = self.effect(id, ANTI_SCP207);
                if intensity < 4 {
                    self.server_set_effect(id, ANTI_SCP207, intensity + 1);
                }
            }
            ItemType::SCP1853 => {
                // EnableEffect<Scp1853>() keeps a running intensity.
                if self.effect(id, SCP1853) == 0 {
                    self.server_set_effect(id, SCP1853, 1);
                }
            }
            ItemType::Scp021J => {
                // Scp021J.DisableEffectConditionally.
                for index in [
                    BODYSHOT_REDUCTION, INVIGORATED, MOVEMENT_BOOST, RAINBOW_TASTE, VITALITY, BLURRED,
                    BURNED, CONCUSSED, DEAFENED, CARDIAC_ARREST, SCP207, ANTI_SCP207,
                ] {
                    self.server_set_effect(id, index, 0);
                }
                self.server_set_effect(id, MARSHMALLOW, 1);
                self.release_evil(srv, id);
            }
            _ => {}
        }
        if let Some(c) = self
            .inventory
            .usables
            .handlers
            .get_mut(&id)
            .and_then(|h| h.current.as_mut())
            .filter(|c| c.kind == kind)
        {
            c.activated = true;
        }
    }

    fn usable_completed(&mut self, srv: &mut Server, id: u32, current: Current) {
        let kind = current.kind;
        self.complete_usable(srv, id, current);
        self.achievements_used(srv, id, kind);
        tell!(self, srv, PlayerUsedItem { player: Player(id), item: api::Item(current.serial.into()), kind });
    }

    /// UsableItem.ServerOnUsingCompleted.
    fn complete_usable(&mut self, srv: &mut Server, id: u32, current: Current) {
        if consumable(current.kind) {
            self.edit::<super::Inventory>(id, INVENTORY as usize, 1).item = Item(-1, 0);
            if !current.activated {
                self.activate_effects(srv, id, current.kind);
            }
            if let Some(h) = self.inventory.usables.handlers.get_mut(&id) {
                h.current = None;
            }
            self.server_remove_item(srv, id, current.serial);
            return;
        }
        match current.kind {
            ItemType::SCP268 => {
                self.enable_wearables(srv, id, HAT);
                self.scp268_set_state(srv, id, current.serial, true);
                self.set_personal_cooldown(id, current.kind, SCP268_COOLDOWN);
            }
            kind => self.scp_item_completed(srv, id, current.serial, kind),
        }
    }

    /// UsableItemsController.Update, PlayerHandler.DoUpdate and the EquipUpdate
    /// of the held usables.
    /// The serial of the usable being used.
    pub(crate) fn using_item(&self, id: u32) -> Option<u16> {
        Some(self.inventory.usables.handlers.get(&id)?.current?.serial)
    }
    pub(crate) fn update_usables(&mut self, srv: &mut Server, dt: f32) {
        self.inventory.usables.time += f64::from(dt);
        self.update_item_effects(srv, dt);
        let now = self.inventory.usables.time;
        let mut ids: Vec<u32> = self.inventory.usables.handlers.keys().copied().collect();
        ids.sort_unstable();
        for id in ids {
            let mut heal = 0;
            let Some(handler) = self.inventory.usables.handlers.get_mut(&id) else {
                continue;
            };
            // Only the first finished regeneration is removed per frame.
            let mut done = None;
            for (i, r) in handler.regenerations.iter_mut().enumerate() {
                r.elapsed += dt * r.speed;
                r.heal += evaluate(&r.curve, r.elapsed) * dt * r.hp;
                let value = r.heal as i32;
                r.heal -= value as f32;
                heal += value;
                if r.elapsed >= r.max {
                    done = Some(i);
                    break;
                }
            }
            if let Some(i) = done {
                handler.regenerations.remove(i);
            }
            let current = handler.current;
            if heal != 0 && self.stats(id).is_some() {
                self.stats_mut(id).heal(heal as f32);
            }
            let Some(current) = current else {
                continue;
            };
            let Some(data) = usable(current.kind) else {
                continue;
            };
            if self.held_serial(id) != current.serial {
                self.inventory.usables.handlers.get_mut(&id).unwrap().current = None;
                self.usable_cancelled(srv, id, current.serial, current.kind);
                if let Some(session) = self.sessions.get(&id) {
                    srv.send_bytes(session.conn, status(CANCEL, current.serial).as_slice(), RELIABLE);
                }
                let (player, item) = (Player(id), api::Item(current.serial.into()));
                tell!(self, srv, PlayerCancelledItem { player, item, kind: current.kind });
                continue;
            }
            let speed = self.item_speed_multiplier(id, current.kind);
            if now >= current.start + f64::from(data.use_time / speed) {
                self.inventory.usables.handlers.get_mut(&id).unwrap().current = None;
                self.usable_completed(srv, id, current);
            }
        }
        // ItemBase.EquipUpdate of the held usables.
        let mut holders = std::mem::take(&mut self.inventory.effects.ids);
        self.fill_hub_ids(&mut holders);
        for &id in &holders {
            let serial = self.held_serial(id);
            let Some(item) = self.inventory(id).and_then(|i| i.items.get(serial)).copied() else {
                continue;
            };
            // Consumable.EquipUpdate activates once the activation time passes.
            if let Some(c) = self.inventory.usables.handlers.get(&id).and_then(|h| h.current) {
                if c.serial == serial && consumable(c.kind) && !c.activated && now - c.start >= c.activation {
                    self.activate_effects(srv, id, c.kind);
                }
            }
            if let Some(&start) = self.inventory.usables.worn.get(&serial) {
                // Scp268.EquipUpdate.
                if now - start >= INVISIBILITY_TIME || self.effect(id, INVISIBLE) == 0 {
                    self.scp268_set_state(srv, id, serial, false);
                }
            }
            self.scp_item_equip_update(srv, id, serial, item.kind, dt);
        }
        self.inventory.effects.ids = holders;
        self.update_scp_items(srv, dt);
    }

    /// UsableItemsController.ResetPlayerOnRoleChange.
    pub(crate) fn reset_usables(&mut self, srv: &mut Server, id: u32) {
        if let Some(h) = self.inventory.usables.handlers.get_mut(&id) {
            // PlayerHandler.ResetAll.
            h.current = None;
            h.regenerations.clear();
            h.personal.clear();
        }
        self.scp330_life_changed(id);
        self.scp1344_reset_owner(srv, id, false);
        self.hypothermia_role_changed(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{roles::RoleTypeId, test_support::Lobby};

    async fn holding(kind: ItemType) -> (Lobby, u32, u16) {
        let mut l = Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.set_role(a, RoleTypeId::ClassD);
        let serial = l.world.server_add_item(&mut l.server, a, kind).unwrap();
        l.world.cmd_select_item(&mut l.server, a, serial);
        l.drain();
        (l, a, serial)
    }

    fn advance(l: &mut Lobby, seconds: f64) {
        let steps = (seconds / 0.05).round() as usize;
        for _ in 0..steps {
            l.world.update_usables(&mut l.server, 0.05);
        }
    }

    #[tokio::test]
    async fn medkit_heals_after_activation_and_is_consumed() {
        let (mut l, a, serial) = holding(ItemType::Medkit).await;
        l.world.stats_mut(a).set(StatId::Health, 10., 0.);
        l.world.receive_usable_status(&mut l.server, a, START, serial);
        assert_eq!(&l.outgoing(a, STATUS)[0][2..], &[START, serial as u8, (serial >> 8) as u8]);
        // A second start while using is ignored, cancel after 2 s is refused.
        advance(&mut l, 2.5);
        l.world.receive_usable_status(&mut l.server, a, CANCEL, serial);
        assert!(l.outgoing(a, STATUS).is_empty());
        assert_eq!(l.world.stats(a).unwrap().cur(StatId::Health), 10.);
        advance(&mut l, 2.);
        assert_eq!(l.world.stats(a).unwrap().cur(StatId::Health), 75.);
        assert!(l.world.inventory(a).unwrap().items.get(serial).is_none());
    }

    #[tokio::test]
    async fn amnesia_items_blocks_healing_after_its_delay() {
        use crate::inventory::effects::index::AMNESIA_ITEMS;
        let (mut l, a, serial) = holding(ItemType::Medkit).await;
        l.world.server_set_effect(a, AMNESIA_ITEMS, 1);
        advance(&mut l, 2.);
        // Inside the 3 s block delay the medkit still starts.
        l.world.receive_usable_status(&mut l.server, a, START, serial);
        assert_eq!(l.outgoing(a, STATUS).len(), 1);
        l.world.receive_usable_status(&mut l.server, a, CANCEL, serial);
        l.drain();
        advance(&mut l, 1.5);
        l.world.receive_usable_status(&mut l.server, a, START, serial);
        assert!(l.outgoing(a, STATUS).is_empty());
        assert_eq!(l.world.item_speed_multiplier(a, ItemType::Medkit), 0.);
        assert_eq!(l.world.item_speed_multiplier(a, ItemType::SCP268), 1.);
        l.world.server_set_effect(a, AMNESIA_ITEMS, 0);
        advance(&mut l, 0.1);
        l.world.receive_usable_status(&mut l.server, a, START, serial);
        assert_eq!(l.outgoing(a, STATUS).len(), 1);
    }

    #[tokio::test]
    async fn painkillers_regenerate_over_fifteen_seconds_and_can_be_cancelled() {
        let (mut l, a, serial) = holding(ItemType::Painkillers).await;
        l.world.stats_mut(a).set(StatId::Health, 10., 0.);
        l.world.receive_usable_status(&mut l.server, a, START, serial);
        l.world.receive_usable_status(&mut l.server, a, CANCEL, serial);
        let sent = l.outgoing(a, STATUS);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1][2], CANCEL);
        l.world.receive_usable_status(&mut l.server, a, START, serial);
        advance(&mut l, 1.5);
        assert!(l.world.inventory(a).unwrap().items.get(serial).is_none());
        advance(&mut l, 16.);
        let hp = l.world.stats(a).unwrap().cur(StatId::Health);
        assert!((55. ..=61.).contains(&hp), "{hp}");
    }

    #[tokio::test]
    async fn adrenaline_grants_ahp_stamina_and_invigorated() {
        let (mut l, a, serial) = holding(ItemType::Adrenaline).await;
        l.world.receive_usable_status(&mut l.server, a, START, serial);
        advance(&mut l, 1.);
        assert!(l.world.stats(a).unwrap().cur(StatId::Ahp) > 0.);
        let effects = l.world.get::<PlayerEffectsController>(a, 2).unwrap();
        assert_eq!(effects.values[INVIGORATED], 1);
        // Holstering after activation consumes the item.
        l.world.cmd_select_item(&mut l.server, a, 0);
        assert!(l.world.inventory(a).unwrap().items.get(serial).is_none());
    }

    #[tokio::test]
    async fn scp500_heals_regenerates_and_cures() {
        let (mut l, a, serial) = holding(ItemType::SCP500).await;
        l.world.stats_mut(a).set(StatId::Health, 5., 0.);
        l.world.server_set_effect(a, POISONED, 1);
        l.world.receive_usable_status(&mut l.server, a, START, serial);
        advance(&mut l, 1.);
        assert_eq!(l.world.stats(a).unwrap().cur(StatId::Health), 100.);
        assert_eq!(l.world.effect(a, POISONED), 0);
        advance(&mut l, 0.5);
        assert!(l.world.inventory(a).unwrap().items.get(serial).is_none());
    }

    #[tokio::test]
    async fn scp207_stacks_up_to_four() {
        let mut l = Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.set_role(a, RoleTypeId::ClassD);
        for expected in [1, 2, 3, 4, 4] {
            let serial = l.world.server_add_item(&mut l.server, a, ItemType::SCP207).unwrap();
            l.world.cmd_select_item(&mut l.server, a, serial);
            l.world.receive_usable_status(&mut l.server, a, START, serial);
            advance(&mut l, 3.3);
            assert_eq!(l.world.effect(a, SCP207), expected);
        }
    }

    #[tokio::test]
    async fn scp268_turns_invisible_for_fifteen_seconds_then_cools_down() {
        let (mut l, a, serial) = holding(ItemType::SCP268).await;
        l.world.receive_usable_status(&mut l.server, a, START, serial);
        advance(&mut l, 1.4);
        assert_eq!(l.world.effect(a, INVISIBLE), 1);
        assert_eq!(l.world.wearable_flags(a), HAT);
        advance(&mut l, 15.);
        assert_eq!(l.world.effect(a, INVISIBLE), 0);
        assert_eq!(l.world.wearable_flags(a), 0);
        assert_eq!(l.world.held_serial(a), 0);
        l.drain();
        l.world.cmd_select_item(&mut l.server, a, serial);
        let cooldown = l.outgoing(a, COOLDOWN);
        assert_eq!(cooldown.len(), 1);
        let remaining = f32::from_le_bytes(cooldown[0][4..8].try_into().unwrap());
        assert!((100. ..120.).contains(&remaining), "{remaining}");
        l.world.receive_usable_status(&mut l.server, a, START, serial);
        assert_eq!(l.outgoing(a, COOLDOWN).len(), 1);
        assert!(l.outgoing(a, STATUS).is_empty());
    }

    #[tokio::test]
    async fn scp268_ends_when_holstered() {
        let (mut l, a, serial) = holding(ItemType::SCP268).await;
        l.world.receive_usable_status(&mut l.server, a, START, serial);
        // Cannot holster while putting the hat on.
        advance(&mut l, 0.5);
        l.world.cmd_select_item(&mut l.server, a, 0);
        assert_eq!(l.world.held_serial(a), serial);
        advance(&mut l, 1.);
        l.world.cmd_select_item(&mut l.server, a, 0);
        assert_eq!(l.world.effect(a, INVISIBLE), 0);
    }
}
