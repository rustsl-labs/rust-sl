//! SCP-1576: Scp1576Item with its transmission, Scp1576Pickup's horn position,
//! the Scp1576 effect, Scp1576SpectatorWarningHandler and the validated voice
//! receivers read by HumanVoiceModule.
use crate::{HashMap, HashSet};
use super::effects::index::*;
use super::{pickups::Extra, usables, ItemType, World};
use crate::roles::RoleTypeId;
use sl_core::Server;
use sl_mirror::{message_id, NetworkWriter};

const WARNING: &str = "InventorySystem.Items.Usables.Scp1576.Scp1576SpectatorWarningHandler+SpectatorWarningMessage";
/// Scp1576Item.TransmissionDuration, UseCooldown, HornReturnSpeed,
/// HornReturnDelay, SqrAudibleRange and WarningDuration.
const TRANSMISSION_DURATION: f64 = 30.;
const USE_COOLDOWN: f32 = 120.;
const HORN_RETURN_SPEED: f32 = 0.4;
const HORN_RETURN_DELAY: f64 = 1.100000023841858;
const SQR_AUDIBLE_RANGE: f32 = 110.;
const WARNING_DURATION: f64 = 2.;
/// The ServerSetState duration of ServerOnUsingCompleted.
const EFFECT_DURATION: f32 = 32.;

/// Scp1576Item instance state.
#[derive(Default, Clone, Copy)]
struct Item {
    /// _useStopwatch start while running.
    stopwatch: Option<f64>,
    start_warning: bool,
    /// _serverHornPos.
    horn: f32,
}

#[derive(Default)]
pub(crate) struct Scp1576 {
    items: HashMap<u16, Item>,
    /// Scp1576SpectatorWarningHandler.CurrentlyUsed and _stopSoundScheduled.
    currently_used: HashSet<u16>,
    stop_scheduled: bool,
    /// Scp1576Item.ValidatedReceivers.
    pub(crate) receivers: HashSet<u32>,
}

impl Scp1576 {
    pub(super) fn items_contains(&self, serial: u16) -> bool {
        self.items.contains_key(&serial)
    }
}

/// Scp1576Pickup.HornPos setter.
fn horn_byte(value: f32) -> u8 {
    (value * 255.).round_ties_even().clamp(0., 255.) as u8
}

impl World {
    fn scp1576_use_time() -> f32 {
        usables::usable(ItemType::SCP1576).map_or(0., |u| u.use_time)
    }

    /// Scp1576SpectatorWarningHandler.SendMessage to every SpectatorRole.
    fn send_scp1576_warning(&self, srv: &mut Server, stop: bool) {
        let mut w = NetworkWriter::with_capacity(3);
        w.write_u16(const { message_id(WARNING) });
        w.write_bool(stop);
        for (&id, session) in &self.sessions {
            if self.current_role(id).is_some_and(|r| matches!(r.role, RoleTypeId::Spectator | RoleTypeId::Overwatch)) {
                srv.send_bytes(session.conn, w.as_slice(), sl_core::RELIABLE);
            }
        }
    }

    /// Scp1576SpectatorWarningHandler.TriggerStart.
    fn scp1576_trigger_start(&mut self, srv: &mut Server, serial: u16) {
        let s = &mut self.inventory.scp1576;
        s.stop_scheduled = false;
        let first = s.currently_used.is_empty();
        s.currently_used.insert(serial);
        if first {
            self.send_scp1576_warning(srv, false);
        }
    }

    /// Scp1576SpectatorWarningHandler.TriggerStop.
    fn scp1576_trigger_stop(&mut self, serial: u16) {
        let s = &mut self.inventory.scp1576;
        if s.currently_used.remove(&serial) {
            s.stop_scheduled = s.currently_used.is_empty();
        }
    }

    /// ItemBase.OnAdded with the Scp1576Pickup horn position.
    pub(super) fn scp1576_added(&mut self, serial: u16, pickup_horn: Option<u8>) {
        let horn = pickup_horn.map_or(0., |h| f32::from(h) / 255.);
        self.inventory.scp1576.items.insert(serial, Item { horn, ..Default::default() });
    }

    pub(super) fn scp1576_removed(&mut self, serial: u16) {
        self.inventory.scp1576.items.remove(&serial);
    }

    /// Scp1576Item.OnRemoved(pickup): HornPos = _serverHornPos.
    pub(super) fn scp1576_dropped(&mut self, serial: u16, net: u32) {
        let horn = self.inventory.scp1576.items.get(&serial).map_or(0., |i| i.horn);
        self.set_pickup_extra(net, Extra::Horn(horn_byte(horn)));
    }

    /// Scp1576Item.ServerValidateStartRequest.
    pub(super) fn scp1576_can_start(&self, serial: u16) -> bool {
        self.inventory.scp1576.items.get(&serial).is_none_or(|i| i.stopwatch.is_none())
    }

    /// Scp1576Item.OnUsingStarted.
    pub(super) fn scp1576_started(&mut self, serial: u16) {
        let now = self.inventory.usables.time;
        let item = self.inventory.scp1576.items.entry(serial).or_default();
        item.stopwatch = Some(now);
        item.start_warning = true;
    }

    /// Scp1576Item.OnUsingCancelled.
    pub(super) fn scp1576_cancelled(&mut self, serial: u16) {
        if let Some(item) = self.inventory.scp1576.items.get_mut(&serial) {
            item.stopwatch = None;
        }
    }

    /// Scp1576Item.ServerValidateCancelRequest: a cancel after the use
    /// completed stops the transmission instead.
    pub(super) fn scp1576_validate_cancel(&mut self, srv: &mut Server, id: u32, serial: u16, using: Option<u16>) -> bool {
        let running = self.inventory.scp1576.items.get(&serial).is_some_and(|i| i.stopwatch.is_some());
        if using == Some(serial) || !running {
            return true;
        }
        self.scp1576_stop(srv, id, serial);
        false
    }

    /// Scp1576Item.ServerOnUsingCompleted.
    pub(super) fn scp1576_completed(&mut self, id: u32) {
        self.set_timed_effect(id, SCP1576, 1, EFFECT_DURATION);
    }

    /// Scp1576Item.OnHolstered.
    pub(super) fn scp1576_holstered(&mut self, srv: &mut Server, id: u32, serial: u16) {
        if self.inventory.scp1576.items.get(&serial).is_some_and(|i| i.stopwatch.is_some()) {
            self.scp1576_stop(srv, id, serial);
        }
    }

    /// Scp1576Item.ServerStopTransmitting.
    fn scp1576_stop(&mut self, srv: &mut Server, id: u32, serial: u16) {
        if let Some(item) = self.inventory.scp1576.items.get_mut(&serial) {
            item.stopwatch = None;
        }
        self.server_set_effect(id, SCP1576, 0);
        self.set_global_cooldown(serial, f64::from(USE_COOLDOWN));
        self.scp1576_trigger_stop(serial);
        self.send_authenticated(srv, &usables::status(usables::CANCEL, serial));
        self.send_cooldown(srv, id, serial, USE_COOLDOWN);
    }

    /// Scp1576Item.EquipUpdate.
    pub(super) fn scp1576_equip_update(&mut self, srv: &mut Server, id: u32, serial: u16, dt: f32) {
        let now = self.inventory.usables.time;
        let use_time = Self::scp1576_use_time();
        let total = TRANSMISSION_DURATION + f64::from(use_time);
        let Some(item) = self.inventory.scp1576.items.get_mut(&serial) else {
            return;
        };
        let elapsed = item.stopwatch.map_or(0., |start| now - start);
        if elapsed < HORN_RETURN_DELAY {
            return;
        }
        if elapsed < f64::from(use_time) {
            item.horn = (item.horn - dt * HORN_RETURN_SPEED).max(0.);
            if item.start_warning && f64::from(use_time) - elapsed < WARNING_DURATION {
                item.start_warning = false;
                self.scp1576_trigger_start(srv, serial);
            }
        } else if elapsed < total {
            item.horn = ((elapsed - f64::from(use_time)) / total).clamp(0., 1.) as f32;
        } else {
            item.horn = 1.;
            self.scp1576_stop(srv, id, serial);
        }
    }

    /// Scp1576 effect OnEffectUpdate: Intensity follows TimeLeft.
    fn update_scp1576_effects(&mut self, ids: &[u32]) {
        for &id in ids {
            if self.effect(id, SCP1576) == 0 {
                continue;
            }
            let Some(left) = self.get::<crate::state::PlayerEffectsController>(id, 2).map(|e| e.time_left(SCP1576)) else {
                continue;
            };
            let intensity = left.clamp(0., 255.) as u8;
            self.set_effect_intensity(id, SCP1576, intensity);
        }
    }

    /// Scp1576Item.RevalidateReceivers and the scheduled stop warning.
    pub(super) fn update_scp1576(&mut self, srv: &mut Server) {
        if std::mem::take(&mut self.inventory.scp1576.stop_scheduled) {
            self.send_scp1576_warning(srv, true);
        }
        if !self.sessions.keys().any(|&id| self.effect(id, SCP1576) != 0) {
            self.inventory.scp1576.receivers.clear();
            return;
        }
        let hubs = self.hub_ids();
        self.update_scp1576_effects(&hubs);
        let mut receivers = std::mem::take(&mut self.inventory.scp1576.receivers);
        receivers.clear();
        let active: Vec<[f32; 3]> = hubs
            .iter()
            .filter(|&&h| self.movement.active(h) && self.effect(h, SCP1576) != 0)
            .filter_map(|&h| srv.identity(h).map(|i| i.position))
            .collect();
        if !active.is_empty() {
            for &hub in &hubs {
                if !self.movement.active(hub) {
                    if self.current_role(hub).is_some_and(|r| r.role.is_alive()) {
                        receivers.insert(hub);
                    }
                    continue;
                }
                let Some(p) = srv.identity(hub).map(|i| i.position) else {
                    continue;
                };
                if active.iter().any(|a| (0..3).map(|i| (p[i] - a[i]).powi(2)).sum::<f32>() <= SQR_AUDIBLE_RANGE) {
                    receivers.insert(hub);
                }
            }
        }
        self.inventory.scp1576.receivers = receivers;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Lobby;

    async fn holding() -> (Lobby, u32, u32, u16) {
        let mut l = Lobby::new(2, Default::default()).await;
        let (a, b) = (l.players[0], l.players[1]);
        l.set_role(a, RoleTypeId::ClassD);
        l.set_role(b, RoleTypeId::Spectator);
        let serial = l.world.server_add_item(&mut l.server, a, ItemType::SCP1576).unwrap();
        l.world.cmd_select_item(&mut l.server, a, serial);
        l.drain();
        (l, a, b, serial)
    }

    fn advance(l: &mut Lobby, seconds: f64) {
        for _ in 0..(seconds / 0.05).round() as usize {
            l.world.update_usables(&mut l.server, 0.05);
        }
    }

    #[test]
    fn horn_position_rounds_to_a_byte() {
        assert_eq!(horn_byte(0.5), 128);
        assert_eq!(horn_byte(1.2), 255);
    }

    #[tokio::test]
    async fn transmitting_warns_spectators_and_ends_with_a_cooldown() {
        let (mut l, a, b, serial) = holding().await;
        l.world.receive_usable_status(&mut l.server, a, usables::START, serial);
        advance(&mut l, 2.5);
        let warnings = l.outgoing(b, WARNING);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0][2], 0);
        advance(&mut l, 1.6);
        assert!(l.world.effect(a, SCP1576) > 0);
        assert!(l.world.inventory.scp1576.receivers.contains(&a));
        // The intensity counts the remaining seconds down.
        l.world.edit::<crate::state::PlayerEffectsController>(a, 2, 0).tick_durations(2.);
        advance(&mut l, 0.1);
        let intensity = l.world.effect(a, SCP1576);
        assert!((28..=30).contains(&intensity), "{intensity}");
        // Cancelling after the use completed stops the transmission.
        l.drain();
        l.world.receive_usable_status(&mut l.server, a, usables::CANCEL, serial);
        assert_eq!(l.world.effect(a, SCP1576), 0);
        let cancel = l.outgoing(b, "InventorySystem.Items.Usables.StatusMessage");
        assert_eq!(cancel[0][2], usables::CANCEL);
        let cooldown = l.outgoing(a, "InventorySystem.Items.Usables.ItemCooldownMessage");
        assert_eq!(f32::from_le_bytes(cooldown[0][4..8].try_into().unwrap()), USE_COOLDOWN);
        advance(&mut l, 0.05);
        let stop = l.outgoing(b, WARNING);
        assert_eq!(stop.len(), 1);
        assert_eq!(stop[0][2], 1);
        // The global cooldown refuses another use.
        l.world.receive_usable_status(&mut l.server, a, usables::START, serial);
        assert!(l.world.inventory.scp1576.items[&serial].stopwatch.is_none());
    }

    #[tokio::test]
    async fn holstering_stops_and_the_pickup_keeps_the_horn() {
        let (mut l, a, _, serial) = holding().await;
        l.world.receive_usable_status(&mut l.server, a, usables::START, serial);
        advance(&mut l, 20.);
        let horn = l.world.inventory.scp1576.items[&serial].horn;
        assert!(horn > 0.3 && horn < 0.6, "{horn}");
        l.world.cmd_select_item(&mut l.server, a, 0);
        assert_eq!(l.world.held_serial(a), 0);
        assert_eq!(l.world.effect(a, SCP1576), 0);
        let net = l.world.server_drop_item(&mut l.server, a, serial).unwrap();
        assert_eq!(l.world.pickup(net).unwrap().extra, Extra::Horn(horn_byte(horn)));
    }
}
