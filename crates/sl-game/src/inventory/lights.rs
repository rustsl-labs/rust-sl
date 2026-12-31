//! ToggleableLightItemBase: the held Flashlight and Lantern.
use crate::HashSet;
use super::{ItemType, World};
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, NetworkWriter};
use sl_plugin::api::{Item, Player};

const MESSAGE: &str = "InventorySystem.Items.ToggleableLights.FlashlightNetworkHandler+FlashlightMessage";

#[derive(Default)]
pub(crate) struct Lights {
    /// Held items without IsEmittingLight.
    off: HashSet<u16>,
    /// AlreadyRequestedFirstimeSync.
    asked: HashSet<u32>,
}

fn message(serial: u16, on: bool) -> NetworkWriter {
    let mut w = NetworkWriter::with_capacity(5);
    w.write_u16(const { message_id(MESSAGE) });
    w.write_u16(serial);
    w.write_bool(on);
    w
}

fn is_light(kind: ItemType) -> bool {
    matches!(kind, ItemType::Flashlight | ItemType::Lantern)
}

impl World {
    /// ILightEmittingItem.IsEmittingLight of the held item.
    pub(crate) fn emits_light(&self, id: u32) -> bool {
        self.held_item(id).is_some_and(|(kind, serial)| {
            if is_light(kind) {
                return !self.inventory.lights.off.contains(&serial);
            }
            self.firearm_emits_light(serial)
        })
    }

    /// SendToAuthenticated.
    fn send_light_status(&self, srv: &mut Server, serial: u16, on: bool) {
        let w = message(serial, on);
        for session in self.sessions.values() {
            srv.send_bytes(session.conn, w.as_slice(), RELIABLE);
        }
    }

    /// ToggleableLightItemBase.OnEquipped always turns the light on.
    pub(super) fn light_equipped(&mut self, srv: &mut Server, serial: u16, kind: ItemType) {
        if is_light(kind) {
            self.inventory.lights.off.remove(&serial);
            self.send_light_status(srv, serial, true);
        }
    }

    /// FlashlightNetworkHandler.ServerProcessMessage.
    pub(crate) fn toggle_flashlight(&mut self, srv: &mut Server, id: u32, serial: u16, on: bool) {
        if serial == 0 && self.inventory.lights.asked.insert(id) {
            let conn = self.sessions[&id].conn;
            for hub in self.hub_ids() {
                let held = self.held_serial(hub);
                if held != 0 && self.inventory.lights.off.contains(&held) {
                    srv.send_bytes(conn, message(held, false).as_slice(), RELIABLE);
                }
            }
        }
        let held = self.held_item(id).is_some_and(|(kind, held)| held == serial && is_light(kind));
        if held {
            let (player, item) = (Player(id), Item(serial.into()));
            let was = !self.inventory.lights.off.contains(&serial);
            let asked = ask!(self, srv, PlayerTogglingLight { player, item, enabled: on });
            // The client that asked already switched it.
            let on = asked.map_or(was, |e| e.enabled);
            if on {
                self.inventory.lights.off.remove(&serial);
            } else {
                self.inventory.lights.off.insert(serial);
            }
            self.send_light_status(srv, serial, on);
            if on != was {
                tell!(self, srv, PlayerToggledLight { player, item, enabled: on });
            }
        }
    }
    /// The hub object with its net id is destroyed.
    pub(crate) fn lights_left(&mut self, id: u32) {
        self.inventory.lights.asked.remove(&id);
    }
}

#[cfg(test)]
#[tokio::test]
async fn held_lights_turn_on_when_equipped_and_sync_to_later_players() {
    use crate::{inventory::AddReason, test_support::Lobby};
    let mut l = Lobby::new(2, Default::default()).await;
    let (a, b) = (l.players[0], l.players[1]);
    l.set_role(a, crate::roles::RoleTypeId::ClassD);
    let light = ItemType::Flashlight;
    let serial = l.world.server_add_item_reason(&mut l.server, a, light, AddReason::AdminCommand, 0).unwrap();
    let [lo, hi] = serial.to_le_bytes();
    l.world.toggle_flashlight(&mut l.server, a, serial, false);
    assert!(l.outgoing(b, MESSAGE).is_empty(), "only a held light toggles");
    l.world.cmd_select_item(&mut l.server, a, serial);
    l.world.toggle_flashlight(&mut l.server, a, serial, false);
    let sent = l.outgoing(b, MESSAGE);
    assert_eq!(sent.iter().map(|m| &m[2..]).collect::<Vec<_>>(), [[lo, hi, 1], [lo, hi, 0]]);
    // CmdFirstTimeSync answers once with the lights that are off.
    l.world.toggle_flashlight(&mut l.server, b, 0, false);
    l.world.toggle_flashlight(&mut l.server, b, 0, false);
    let sent = l.outgoing(b, MESSAGE);
    assert_eq!(sent.iter().map(|m| &m[2..]).collect::<Vec<_>>(), [[lo, hi, 0]]);
    l.world.cmd_select_item(&mut l.server, a, 0);
    l.world.cmd_select_item(&mut l.server, a, serial);
    assert_eq!(l.outgoing(b, MESSAGE)[0][2..], [lo, hi, 1]);
}
