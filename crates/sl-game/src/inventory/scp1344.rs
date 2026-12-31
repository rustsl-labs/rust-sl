//! SCP-1344: Scp1344Item with its status machine, Scp1344NetworkHandler and
//! the server side of Scp1344HumanXrayProvider, which feeds Scp1344Detected.
use crate::{HashMap, HashSet};
use super::effects::index::*;
use super::{ItemType, World};
use crate::roles::is_enemy;
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, NetworkWriter};

pub(crate) const STATUS: &str = "InventorySystem.Items.Usables.Scp1344.Scp1344StatusMessage";
/// WearableElements.Scp1344Goggles.
pub(super) const GOGGLES: u8 = 2;
/// Scp1344Item.EquipTime, ActivationTime, StabTime, DeactivationTime,
/// DeactivationTransitionTime and ActivationItemDeselectionTime.
const EQUIP_TIME: f32 = 1.3;
const ACTIVATION_TIME: f32 = 5.;
const STAB_TIME: f32 = 0.065;
const DEACTIVATION_TIME: f32 = 5.1;
const DEACTIVATION_TRANSITION_TIME: f32 = 0.5;
const DESELECTION_TIME: f32 = 0.75;
/// Scp1344Item.ActivationTransitionTime.
const ACTIVATION_TRANSITION_TIME: f32 = 1.;
/// Scp1344Item.ActivationBlindnessIntensity, LockedBlindnessIntensity and
/// MinBlindnessIntensity.
const ACTIVATION_BLINDNESS: u8 = 100;
const LOCKED_BLINDNESS: u8 = 101;
const MIN_BLINDNESS: u8 = 15;
/// Scp1344HumanXrayProvider.VisionDistance, SurfaceVisionDistance and
/// VisionTranslucentDistance.
const VISION_DISTANCE: f32 = 22.;
const SURFACE_VISION_DISTANCE: f32 = 44.;
const TRANSLUCENT_DISTANCE: f32 = 4.;
/// Scp1344HumanXrayProvider.MovementRange, MovementTimer and CampThreshold.
const MOVEMENT_RANGE: f32 = 1.;
const MOVEMENT_TIMER: f64 = 2.;
const CAMP_THRESHOLD: f64 = 30.;

/// Scp1344Status.
pub(crate) mod status {
    pub const IDLE: u8 = 0;
    pub const EQUIPPING: u8 = 1;
    pub const ACTIVATING: u8 = 2;
    pub const STABBING: u8 = 3;
    pub const ACTIVE: u8 = 4;
    pub const DROPPING: u8 = 5;
    pub const DEACTIVATING: u8 = 6;
    pub const CANCELING_DEACTIVATION: u8 = 7;
    pub const INSPECTING: u8 = 8;
}
use status::*;

/// Scp1344Item instance state.
#[derive(Clone, Copy)]
struct Item {
    owner: u32,
    status: u8,
    use_time: f32,
    cancelation_time: f32,
    saved_intensity: u8,
}

/// Scp1344HumanXrayProvider.OrbInstance without its visuals.
struct Orb {
    target: u32,
    movement_time: f64,
    camp_time: f64,
    moving: bool,
    last_position: [f32; 3],
    tracked: bool,
}

#[derive(Default)]
pub(crate) struct Scp1344 {
    items: HashMap<u16, Item>,
    /// Scp1344NetworkHandler.AlreadySyncedJoinNetIds.
    synced: HashSet<u32>,
    /// Orb instances of each player whose SCP-1344 vision is active.
    orbs: HashMap<u32, Vec<Orb>>,
    /// Scp1344Detected._seenBy: the observing players of each target.
    seen_by: HashMap<u32, Vec<u32>>,
    /// The status of the last removed instance, read by OnPlayerInventoryDropped.
    removed: Option<(u16, u8)>,
}

fn message(serial: u16, status: u8) -> NetworkWriter {
    let mut w = NetworkWriter::with_capacity(5);
    w.write_u16(const { message_id(STATUS) });
    w.write_u16(serial);
    w.write_u8(status);
    w
}

impl World {
    fn scp1344(&self, serial: u16) -> Option<Item> {
        self.inventory.scp1344.items.get(&serial).copied()
    }

    pub(super) fn scp1344_status(&self, serial: u16) -> Option<u8> {
        self.scp1344(serial).map(|i| i.status)
    }

    /// The Intensity setter: raising Blindness needs AllowEnabling.
    fn set_blindness(&mut self, id: u32, intensity: u8) {
        if intensity <= self.effect(id, BLINDNESS) || !self.spawn_protected(id) {
            self.set_effect_intensity(id, BLINDNESS, intensity);
        }
    }

    /// Scp1344NetworkHandler.ServerSendMessage: every authenticated client, then
    /// the local ClientProcessStatusMessage of the dedicated server.
    fn send_scp1344(&mut self, srv: &mut Server, serial: u16, status: u8) {
        self.send_authenticated(srv, &message(serial, status));
        self.change_scp1344(srv, serial, status);
        if status == INSPECTING {
            self.change_scp1344(srv, serial, IDLE);
        }
    }

    /// Scp1344Item.ServerSetStatus.
    fn set_scp1344(&mut self, srv: &mut Server, serial: u16, status: u8) {
        let Some(owner) = self.scp1344(serial).map(|i| i.owner) else {
            return;
        };
        self.send_scp1344(srv, serial, status);
        match status {
            ACTIVATING => self.enable_wearables(srv, owner, GOGGLES),
            IDLE => self.disable_wearables(srv, owner, GOGGLES),
            _ => {}
        }
    }

    /// Scp1344Item.Status setter with ServerChangeStatus.
    fn change_scp1344(&mut self, srv: &mut Server, serial: u16, status: u8) {
        let Some(item) = self.inventory.scp1344.items.get_mut(&serial) else {
            return;
        };
        item.status = status;
        let owner = item.owner;
        match status {
            IDLE | EQUIPPING | ACTIVATING | STABBING | DEACTIVATING => item.use_time = 0.,
            ACTIVE => {
                item.use_time = item.cancelation_time;
                item.cancelation_time = 0.;
                let saved = item.saved_intensity;
                if self.effect(owner, SCP1344) == 0 {
                    self.set_effect_intensity(owner, SCP1344, 1);
                }
                self.set_blindness(owner, saved);
            }
            DROPPING => {
                item.cancelation_time = item.use_time;
                let blindness = self.effect(owner, BLINDNESS);
                self.inventory.scp1344.items.get_mut(&serial).unwrap().saved_intensity = blindness;
                self.set_blindness(owner, LOCKED_BLINDNESS);
                if self.held_serial(owner) == serial {
                    self.set_scp1344(srv, serial, DEACTIVATING);
                } else {
                    self.server_select_item(srv, owner, serial);
                }
            }
            CANCELING_DEACTIVATION => {
                item.use_time = 0.;
                let blindness = self.effect(owner, BLINDNESS);
                self.inventory.scp1344.items.get_mut(&serial).unwrap().saved_intensity = blindness;
                self.set_blindness(owner, ACTIVATION_BLINDNESS);
            }
            _ => {}
        }
    }

    /// ItemBase.OnAdded.
    pub(super) fn scp1344_added(&mut self, id: u32, serial: u16) {
        let item = Item { owner: id, status: IDLE, use_time: 0., cancelation_time: 0., saved_intensity: 0 };
        self.inventory.scp1344.items.insert(serial, item);
    }

    /// ItemBase.OnRemoved, with OnHolstered when the instance was held.
    pub(super) fn scp1344_removed(&mut self, srv: &mut Server, id: u32, serial: u16) {
        if self.held_serial(id) == serial {
            self.scp1344_holstered(srv, serial);
        }
        if let Some(item) = self.inventory.scp1344.items.remove(&serial) {
            self.inventory.scp1344.removed = Some((serial, item.status));
        }
    }

    /// Scp1344Item.CanStartUsing.
    pub(super) fn scp1344_can_start(&self, id: u32, serial: u16) -> bool {
        match self.scp1344_status(serial) {
            Some(DEACTIVATING) => true,
            Some(IDLE) => self.effect(id, SCP1344) == 0 && self.effect(id, BLINDNESS) <= ACTIVATION_BLINDNESS,
            _ => false,
        }
    }

    /// Scp1344Item.OnUsingStarted.
    pub(super) fn scp1344_started(&mut self, srv: &mut Server, serial: u16) {
        if self.scp1344_status(serial) == Some(DEACTIVATING) {
            self.set_scp1344(srv, serial, CANCELING_DEACTIVATION);
        }
    }

    /// Scp1344Item.ServerOnUsingCompleted.
    pub(super) fn scp1344_completed(&mut self, srv: &mut Server, serial: u16) {
        if self.scp1344_status(serial) == Some(IDLE) {
            self.set_scp1344(srv, serial, EQUIPPING);
        }
    }

    /// InventoryItemProvider.RoleChanged sets the status of kept goggles.
    pub(super) fn scp1344_idle(&mut self, srv: &mut Server, serial: u16) {
        if self.scp1344_status(serial).is_some() {
            self.set_scp1344(srv, serial, IDLE);
        }
    }

    /// Scp1344Item.AllowEquip.
    pub(super) fn scp1344_allow_equip(&self, serial: u16) -> bool {
        self.scp1344_status(serial) != Some(ACTIVE)
    }

    /// Scp1344Item.AllowHolster of the held instance.
    pub(super) fn scp1344_allow_holster(&self, serial: u16) -> bool {
        self.scp1344_status(serial) != Some(DEACTIVATING)
    }

    /// Scp1344Item.OnHolstered.
    pub(super) fn scp1344_holstered(&mut self, srv: &mut Server, serial: u16) {
        if self
            .scp1344_status(serial)
            .is_some_and(|s| !matches!(s, STABBING | ACTIVE | DROPPING | CANCELING_DEACTIVATION))
        {
            self.set_scp1344(srv, serial, IDLE);
        }
    }

    /// Scp1344Item.OnEquipped.
    pub(super) fn scp1344_equipped(&mut self, srv: &mut Server, serial: u16) {
        if self.scp1344_status(serial) == Some(DROPPING) {
            self.set_scp1344(srv, serial, DEACTIVATING);
        }
    }

    /// Scp1344Item.ServerDropItem: Some(None) when the drop is intercepted.
    pub(super) fn scp1344_drop(&mut self, srv: &mut Server, serial: u16) -> Option<Option<u32>> {
        match self.scp1344_status(serial)? {
            DEACTIVATING | CANCELING_DEACTIVATION => Some(None),
            ACTIVE => {
                self.set_scp1344(srv, serial, DROPPING);
                Some(None)
            }
            _ => None,
        }
    }

    /// Scp1344Item.ActivateFinalEffects.
    fn scp1344_final_effects(&mut self, id: u32) {
        self.set_blindness(id, LOCKED_BLINDNESS);
        self.set_effect_intensity(id, SCP1344, 0);
        if self.effect(id, SEVERED_EYES) == 0 {
            self.set_effect_intensity(id, SEVERED_EYES, 1);
        }
    }

    /// Scp1344Item.OnPlayerInventoryDropped, run when ServerDropEverything starts.
    pub(super) fn scp1344_inventory_dropped(&mut self, srv: &mut Server, id: u32) {
        let mut serials: Vec<u16> = self
            .inventory
            .scp1344
            .items
            .iter()
            .filter(|(_, i)| i.owner == id)
            .map(|(&s, _)| s)
            .collect();
        serials.sort_unstable();
        for serial in serials {
            self.inventory.scp1344.removed = None;
            if self.server_drop_item_base(srv, id, serial).is_none() {
                self.server_remove_item(srv, id, serial);
            }
            let status = match self.inventory.scp1344.removed.take() {
                Some((s, status)) if s == serial => status,
                _ => continue,
            };
            if matches!(status, ACTIVE | STABBING | DEACTIVATING) {
                self.scp1344_final_effects(id);
            }
        }
    }

    /// Scp1344Item.OnAnyPlayerDied and the life identifier check of Status:
    /// the owner's instances fall back to Idle without a message.
    pub(super) fn scp1344_reset_owner(&mut self, srv: &mut Server, id: u32, died: bool) {
        let mut serials: Vec<u16> = self
            .inventory
            .scp1344
            .items
            .iter()
            .filter(|(_, i)| i.owner == id)
            .map(|(&s, _)| s)
            .collect();
        serials.sort_unstable();
        for serial in serials {
            if died {
                self.change_scp1344(srv, serial, IDLE);
            } else if let Some(item) = self.inventory.scp1344.items.get_mut(&serial) {
                item.status = IDLE;
            }
        }
    }

    /// Scp1344Item.ServerUpdateTimedStatus.
    fn scp1344_timed(&mut self, srv: &mut Server, serial: u16, dt: f32, time: f32, next: u8) {
        let Some(item) = self.inventory.scp1344.items.get_mut(&serial) else {
            return;
        };
        item.use_time += dt;
        if item.use_time < time {
            return;
        }
        match item.status {
            STABBING => item.saved_intensity = ACTIVATION_BLINDNESS,
            CANCELING_DEACTIVATION => {
                let owner = item.owner;
                self.server_select_item(srv, owner, 0);
            }
            _ => {}
        }
        self.set_scp1344(srv, serial, next);
    }

    /// Scp1344Item.ServerUpdateActive.
    fn scp1344_update_active(&mut self, srv: &mut Server, serial: u16, dt: f32) {
        let Some(owner) = self.scp1344(serial).map(|i| i.owner) else {
            return;
        };
        if self.effect(owner, BLINDNESS) <= MIN_BLINDNESS {
            return;
        }
        let item = self.inventory.scp1344.items.get_mut(&serial).unwrap();
        item.use_time += dt;
        let use_time = item.use_time;
        if use_time < DESELECTION_TIME {
            return;
        }
        if use_time < ACTIVATION_TRANSITION_TIME {
            if self.held_serial(owner) == serial {
                self.server_select_item(srv, owner, 0);
            }
        } else {
            let value = 100. - 20. * use_time.powf(0.385);
            self.set_blindness(owner, value as u8);
        }
    }

    /// Scp1344Item.ServerUpdateDeactivating.
    fn scp1344_update_deactivating(&mut self, srv: &mut Server, serial: u16, dt: f32) {
        let Some(item) = self.inventory.scp1344.items.get_mut(&serial) else {
            return;
        };
        item.use_time += dt;
        let (owner, use_time, saved) = (item.owner, item.use_time, item.saved_intensity);
        if use_time < DEACTIVATION_TRANSITION_TIME {
            return;
        }
        if use_time < DEACTIVATION_TIME {
            self.set_blindness(owner, saved);
            return;
        }
        self.scp1344_final_effects(owner);
        if self.server_drop_item_base(srv, owner, serial).is_none() {
            self.server_remove_item(srv, owner, serial);
        }
    }

    /// Scp1344Item.Update of every instance, held or not, then the x-ray vision.
    pub(super) fn update_scp1344(&mut self, srv: &mut Server, dt: f32) {
        if !self.inventory.scp1344.items.is_empty() {
            let mut serials: Vec<u16> = self.inventory.scp1344.items.keys().copied().collect();
            serials.sort_unstable();
            for serial in serials {
                let Some(status) = self.scp1344_status(serial) else {
                    continue;
                };
                match status {
                    EQUIPPING => self.scp1344_timed(srv, serial, dt, EQUIP_TIME, ACTIVATING),
                    ACTIVATING => self.scp1344_timed(srv, serial, dt, ACTIVATION_TIME, STABBING),
                    STABBING => self.scp1344_timed(srv, serial, dt, STAB_TIME, ACTIVE),
                    ACTIVE => self.scp1344_update_active(srv, serial, dt),
                    DEACTIVATING => self.scp1344_update_deactivating(srv, serial, dt),
                    CANCELING_DEACTIVATION => {
                        self.scp1344_timed(srv, serial, dt, DEACTIVATION_TRANSITION_TIME, ACTIVE)
                    }
                    _ => {}
                }
            }
        }
        self.update_scp1344_vision(srv);
    }

    /// Scp1344NetworkHandler.ServerProcessStatusMessage.
    pub(crate) fn receive_scp1344_status(&mut self, srv: &mut Server, id: u32, serial: u16, status: u8) {
        match status {
            IDLE if serial == 0 && self.inventory.scp1344.synced.insert(id) => {
                // SyncAllInstances: every held instance that is not idle.
                let Some(conn) = self.sessions.get(&id).map(|s| s.conn) else {
                    return;
                };
                for hub in self.hub_ids() {
                    let held = self.held_serial(hub);
                    if let Some(item) = self.scp1344(held).filter(|i| i.owner == hub && i.status != IDLE) {
                        srv.send_bytes(conn, message(held, item.status).as_slice(), RELIABLE);
                    }
                }
            }
            INSPECTING => {
                // TryInspect: AllowInspect of the held instance.
                let held = self.held_serial(id);
                let holding = self.inventory(id).and_then(|i| i.items.get(held)).is_some_and(|i| i.kind == ItemType::SCP1344);
                if holding && self.scp1344_status(held) == Some(IDLE) {
                    self.send_scp1344(srv, held, INSPECTING);
                }
            }
            _ => {}
        }
    }

    /// Scp1344HumanXrayProvider.OrbInstance.TryUpdate.
    fn scp1344_tracks(&self, srv: &Server, owner: u32, orb: &Orb) -> bool {
        if orb.target == owner || !self.movement.active(orb.target) || self.motor_stalking(orb.target) {
            return false;
        }
        let Some(position) = srv.identity(orb.target).map(|i| i.position) else {
            return false;
        };
        let Some((camera, _)) = self.camera_pose(srv, owner) else {
            return false;
        };
        let range = if self.layout.surface(position) { SURFACE_VISION_DISTANCE } else { VISION_DISTANCE };
        let distance = (camera - rapier3d::prelude::Vector::from(position)).norm();
        distance < range + TRANSLUCENT_DISTANCE && orb.moving
    }

    /// Scp1344Detected.ValidateObserver.
    fn scp1344_valid_observer(&self, observer: u32, target: u32) -> bool {
        let team = |id| self.current_role(id).map(|r| r.role.team());
        let (Some(a), Some(b)) = (team(observer), team(target)) else {
            return false;
        };
        is_enemy(a, b)
            && self
                .inventory
                .scp1344
                .orbs
                .get(&observer)
                .and_then(|orbs| orbs.iter().find(|o| o.target == target))
                .is_some_and(|o| o.tracked)
    }

    /// Scp1344Detected.UpdateStatus.
    fn scp1344_detected_status(&mut self, target: u32) {
        let mut seen = self.inventory.scp1344.seen_by.remove(&target).unwrap_or_default();
        seen.retain(|&o| self.scp1344_valid_observer(o, target));
        let enabled = !seen.is_empty();
        if !seen.is_empty() {
            self.inventory.scp1344.seen_by.insert(target, seen);
        }
        let current = self.effect(target, SCP1344_DETECTED);
        if enabled && current == 0 {
            // AllowEnabling of a negative effect.
            if !self.spawn_protected(target) && self.effect(target, VITALITY) == 0 {
                self.set_effect_intensity(target, SCP1344_DETECTED, 1);
            }
        } else if !enabled && current != 0 {
            self.set_effect_intensity(target, SCP1344_DETECTED, 0);
        }
    }

    /// Scp1344 effect UpdateVision for every player, then Scp1344Detected.
    fn update_scp1344_vision(&mut self, srv: &mut Server) {
        let s = &self.inventory.scp1344;
        if s.orbs.is_empty()
            && s.seen_by.is_empty()
            && !self.sessions.keys().any(|&id| self.effect(id, SCP1344) != 0 || self.effect(id, SCP1344_DETECTED) != 0)
        {
            return;
        }
        let hubs = self.hub_ids();
        // Scp1344Detected.Disabled clears its observers.
        self.inventory.scp1344.seen_by.retain(|&t, _| {
            hubs.contains(&t)
        });
        let detached: Vec<u32> = self
            .inventory
            .scp1344
            .seen_by
            .keys()
            .copied()
            .filter(|&t| self.effect(t, SCP1344_DETECTED) == 0)
            .collect();
        for t in detached {
            self.inventory.scp1344.seen_by.remove(&t);
        }
        let now = self.inventory.usables.time;
        let mut owners: Vec<u32> = hubs.iter().copied().filter(|&h| self.effect(h, SCP1344) != 0).collect();
        owners.sort_unstable();
        // OnVisionDisabled.
        self.inventory.scp1344.orbs.retain(|o, _| owners.contains(o));
        let mut registered = Vec::new();
        for &owner in &owners {
            let mut orbs = self.inventory.scp1344.orbs.remove(&owner).unwrap_or_default();
            // OnVisionEnabled and OnPlayerAdded/OnPlayerRemoved.
            orbs.retain(|o| hubs.contains(&o.target));
            for &hub in &hubs {
                if !orbs.iter().any(|o| o.target == hub) {
                    orbs.push(Orb {
                        target: hub,
                        movement_time: 0.,
                        camp_time: 0.,
                        moving: false,
                        last_position: [0.; 3],
                        tracked: false,
                    });
                }
            }
            for orb in &mut orbs {
                // UpdateTracking, then UpdateMovementStatus.
                orb.tracked = self.scp1344_tracks(srv, owner, orb);
                if orb.tracked {
                    registered.push((orb.target, owner));
                }
                let position = srv.identity(orb.target).map_or([0.; 3], |i| i.position);
                let d: f32 = (0..3).map(|i| (position[i] - orb.last_position[i]).powi(2)).sum::<f32>().sqrt();
                if d > MOVEMENT_RANGE {
                    orb.last_position = position;
                    orb.movement_time = now + MOVEMENT_TIMER;
                    orb.camp_time = now + CAMP_THRESHOLD;
                    orb.moving = true;
                }
                if now > orb.camp_time {
                    orb.moving = true;
                } else if now > orb.movement_time {
                    orb.moving = false;
                }
            }
            self.inventory.scp1344.orbs.insert(owner, orbs);
        }
        // Scp1344Detected.ServerRegisterObserver.
        for (target, owner) in registered {
            let known = self.inventory.scp1344.seen_by.get(&target).is_some_and(|s| s.contains(&owner));
            if !known && self.scp1344_valid_observer(owner, target) {
                self.inventory.scp1344.seen_by.entry(target).or_default().push(owner);
                self.scp1344_detected_status(target);
            }
        }
        // Scp1344Detected.OnEffectUpdate.
        let mut detected: Vec<u32> = hubs.iter().copied().filter(|&h| self.effect(h, SCP1344_DETECTED) != 0).collect();
        detected.sort_unstable();
        for target in detected {
            self.scp1344_detected_status(target);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{roles::RoleTypeId, stats::StatId, test_support::Lobby};

    async fn holding() -> (Lobby, u32, u16) {
        let mut l = Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.set_role(a, RoleTypeId::ClassD);
        let serial = l.world.server_add_item(&mut l.server, a, ItemType::SCP1344).unwrap();
        l.world.cmd_select_item(&mut l.server, a, serial);
        l.drain();
        (l, a, serial)
    }

    fn advance(l: &mut Lobby, seconds: f64) {
        for _ in 0..(seconds / 0.05).round() as usize {
            l.world.update_usables(&mut l.server, 0.05);
        }
    }

    fn statuses(l: &mut Lobby, a: u32) -> Vec<u8> {
        l.outgoing(a, STATUS).iter().map(|m| m[4]).collect()
    }

    #[test]
    fn status_message_layout() {
        assert_eq!(&message(0x1234, ACTIVE).as_slice()[2..], &[0x34, 0x12, ACTIVE]);
    }

    #[tokio::test]
    async fn wearing_goes_through_every_status_and_lowers_blindness() {
        let (mut l, a, serial) = holding().await;
        l.world.receive_usable_status(&mut l.server, a, super::super::usables::START, serial);
        advance(&mut l, 0.1);
        assert_eq!(l.world.scp1344_status(serial), Some(EQUIPPING));
        advance(&mut l, 1.3);
        assert_eq!(l.world.scp1344_status(serial), Some(ACTIVATING));
        assert_eq!(l.world.wearable_flags(a) & GOGGLES, GOGGLES);
        advance(&mut l, 5.3);
        assert_eq!(l.world.scp1344_status(serial), Some(ACTIVE));
        assert_eq!(statuses(&mut l, a), [EQUIPPING, ACTIVATING, STABBING, ACTIVE]);
        assert_eq!(l.world.effect(a, SCP1344), 1);
        // The goggles deselect themselves and refuse to be equipped while active.
        advance(&mut l, 1.);
        assert_eq!(l.world.held_serial(a), 0);
        l.world.cmd_select_item(&mut l.server, a, serial);
        assert_eq!(l.world.held_serial(a), 0);
        advance(&mut l, 10.);
        let blindness = l.world.effect(a, BLINDNESS);
        assert!(blindness < 60 && blindness > MIN_BLINDNESS, "{blindness}");
        advance(&mut l, 200.);
        assert_eq!(l.world.effect(a, BLINDNESS), MIN_BLINDNESS);
    }

    #[tokio::test]
    async fn removing_active_goggles_severs_the_eyes() {
        let (mut l, a, serial) = holding().await;
        l.world.receive_usable_status(&mut l.server, a, super::super::usables::START, serial);
        advance(&mut l, 8.);
        assert_eq!(l.world.scp1344_status(serial), Some(ACTIVE));
        // Dropping is intercepted: the goggles are equipped and start deactivating.
        assert!(l.world.server_drop_item(&mut l.server, a, serial).is_none());
        assert_eq!(l.world.scp1344_status(serial), Some(DEACTIVATING));
        assert_eq!(l.world.held_serial(a), serial);
        assert_eq!(l.world.effect(a, BLINDNESS), LOCKED_BLINDNESS);
        l.world.cmd_select_item(&mut l.server, a, 0);
        assert_eq!(l.world.held_serial(a), serial);
        advance(&mut l, 5.2);
        assert!(l.world.inventory(a).unwrap().items.get(serial).is_none());
        assert_eq!(l.world.effect(a, SEVERED_EYES), 1);
        assert_eq!(l.world.effect(a, SCP1344), 0);
        assert_eq!(l.world.wearable_flags(a) & GOGGLES, 0);
        let hp = l.world.stats(a).unwrap().cur(StatId::Health);
        advance(&mut l, 2.2);
        assert!(l.world.stats(a).unwrap().cur(StatId::Health) <= hp - 20.);
    }

    #[tokio::test]
    async fn using_while_deactivating_cancels_back_to_active() {
        let (mut l, a, serial) = holding().await;
        l.world.receive_usable_status(&mut l.server, a, super::super::usables::START, serial);
        advance(&mut l, 8.);
        l.world.server_drop_item(&mut l.server, a, serial);
        advance(&mut l, 1.);
        l.world.receive_usable_status(&mut l.server, a, super::super::usables::START, serial);
        assert_eq!(l.world.scp1344_status(serial), Some(CANCELING_DEACTIVATION));
        advance(&mut l, 0.6);
        assert_eq!(l.world.scp1344_status(serial), Some(ACTIVE));
        assert_eq!(l.world.held_serial(a), 0);
        assert_eq!(l.world.effect(a, SEVERED_EYES), 0);
        assert!(l.world.inventory(a).unwrap().items.get(serial).is_some());
    }

    #[tokio::test]
    async fn dying_drops_the_goggles_without_severing() {
        let (mut l, a, serial) = holding().await;
        l.world.receive_usable_status(&mut l.server, a, super::super::usables::START, serial);
        advance(&mut l, 8.);
        l.world.kill_player(&mut l.server, a, crate::damage::DamageHandler::warhead());
        assert!(l.world.scp1344(serial).is_none());
        assert!(l.world.inventory.pickups.bodies.values().count() >= 1);
    }

    #[tokio::test]
    async fn inventory_drop_of_active_goggles_applies_final_effects() {
        let (mut l, a, serial) = holding().await;
        l.world.receive_usable_status(&mut l.server, a, super::super::usables::START, serial);
        advance(&mut l, 8.);
        l.world.server_drop_everything(&mut l.server, a);
        assert!(l.world.inventory(a).unwrap().items.get(serial).is_none());
        assert_eq!(l.world.effect(a, SEVERED_EYES), 1);
        assert_eq!(l.world.effect(a, BLINDNESS), LOCKED_BLINDNESS);
    }

    #[tokio::test]
    async fn join_sync_and_inspect() {
        let (mut l, a, serial) = holding().await;
        l.world.receive_scp1344_status(&mut l.server, a, serial, INSPECTING);
        assert_eq!(statuses(&mut l, a), [INSPECTING]);
        assert_eq!(l.world.scp1344_status(serial), Some(IDLE));
        l.world.receive_usable_status(&mut l.server, a, super::super::usables::START, serial);
        advance(&mut l, 0.1);
        l.drain();
        l.world.receive_scp1344_status(&mut l.server, a, 0, IDLE);
        assert_eq!(statuses(&mut l, a), [EQUIPPING]);
        // Only the first join request is answered.
        l.world.receive_scp1344_status(&mut l.server, a, 0, IDLE);
        assert!(statuses(&mut l, a).is_empty());
    }

    #[tokio::test]
    async fn active_vision_detects_moving_enemies() {
        let mut l = Lobby::new(2, Default::default()).await;
        let (a, b) = (l.players[0], l.players[1]);
        l.set_role(a, RoleTypeId::ClassD);
        l.set_role(b, RoleTypeId::NtfPrivate);
        let p = l.server.identity(a).unwrap().position;
        l.world.override_position(&mut l.server, b, [p[0] + 3., p[1], p[2]]);
        l.world.server_set_effect(b, SPAWN_PROTECTED, 0);
        l.world.set_effect_intensity(a, SCP1344, 1);
        l.world.update_usables(&mut l.server, 0.05);
        l.world.update_usables(&mut l.server, 0.05);
        assert_eq!(l.world.effect(b, SCP1344_DETECTED), 1);
        // A target standing still for two seconds is lost.
        for _ in 0..50 {
            l.world.update_usables(&mut l.server, 0.05);
        }
        assert_eq!(l.world.effect(b, SCP1344_DETECTED), 0);
    }
}
