//! Server-side EmotionSync and WearableSync. Each database is keyed by hub net id.
use crate::HashMap;
use crate::World;
use sl_core::{ConnId, Server, RELIABLE};
use sl_mirror::{message_id, NetworkWriter};

pub(crate) const EMOTION: &str =
    "PlayerRoles.FirstPersonControl.Thirdperson.Subcontrollers.EmotionSync+EmotionSyncMessage";
const WEARABLE: &str =
    "PlayerRoles.FirstPersonControl.Thirdperson.Subcontrollers.Wearables.WearableSyncMessage";
const ARMOR: u8 = 4;

#[derive(Default)]
pub(super) struct Appearance {
    emotions: HashMap<u32, u8>,
    /// WearableSync database flags (WearableElements) by hub.
    wearables: HashMap<u32, u8>,
    // WearableSync uses one static PayloadWriter. Only OverrideWearables
    // with nonempty flags resets it. OnHubAdded appends to the same writer.
    payload: Vec<u8>,
}

impl Appearance {
    pub(super) fn remove(&mut self, id: u32) {
        self.emotions.remove(&id);
        self.wearables.remove(&id);
    }
}

fn emotion(w: &mut NetworkWriter, id: u32, preset: u8) {
    w.reset();
    w.write_u16(const { message_id(EMOTION) });
    w.write_u32(id);
    w.write_u8(preset);
}

fn wearable(w: &mut NetworkWriter, id: u32, flags: u8, payload: &[u8]) {
    w.reset();
    w.write_u16(const { message_id(WEARABLE) });
    w.write_u32(id);
    w.write_u8(flags);
    w.write_u8(payload.len() as u8);
    w.write_bytes(payload);
}

impl World {
    pub(crate) fn set_emotion(&mut self, srv: &mut Server, id: u32, preset: u8) {
        self.movement.appearance.emotions.insert(id, preset);
        let mut w = NetworkWriter::new();
        emotion(&mut w, id, preset);
        self.send_to_ready(srv, w.as_slice());
    }

    pub(crate) fn reset_appearance(&mut self, srv: &mut Server, id: u32) {
        self.set_emotion(srv, id, 0);
        // WearableSync.OnServerRoleSet.
        if self.wearable_flags(id) != 0 {
            self.override_wearables(srv, id, 0);
        }
    }

    pub(crate) fn wearable_flags(&self, id: u32) -> u8 {
        self.movement.appearance.wearables.get(&id).copied().unwrap_or(0)
    }

    /// WearableSync.OverrideWearables. Only humans have a WearableSubcontroller;
    /// the SCP-268 hat and SCP-1344 goggles write no syncvars.
    pub(crate) fn override_wearables(&mut self, srv: &mut Server, id: u32, flags: u8) {
        let mut w = NetworkWriter::new();
        let visible = self.movement.active(id)
            && self
                .current_role(id)
                .is_some_and(|r| r.disguise.unwrap_or(r.role).is_human());
        if !visible || flags == 0 {
            self.movement.appearance.wearables.insert(id, 0);
            wearable(&mut w, id, 0, &[]);
        } else {
            let armor = self.armor_type(id).map_or(255, |kind| kind as u8);
            let state = &mut self.movement.appearance;
            state.wearables.insert(id, flags);
            state.payload.clear();
            if flags & ARMOR != 0 {
                state.payload.push(armor);
            }
            wearable(&mut w, id, flags, &state.payload);
        }
        for conn in srv.connection_ids() {
            srv.send_bytes(conn, w.as_slice(), RELIABLE);
        }
    }

    /// WearableSync.EnableWearables.
    pub(crate) fn enable_wearables(&mut self, srv: &mut Server, id: u32, flags: u8) {
        let cur = self.wearable_flags(id);
        if cur | flags != cur {
            self.override_wearables(srv, id, cur | flags);
        }
    }

    /// WearableSync.DisableWearables.
    pub(crate) fn disable_wearables(&mut self, srv: &mut Server, id: u32, flags: u8) {
        let cur = self.wearable_flags(id);
        if cur & !flags != cur {
            self.override_wearables(srv, id, cur & !flags);
        }
    }

    pub(crate) fn wear_armor(&mut self, srv: &mut Server, id: u32, enable: bool) {
        if enable {
            if self.armor_type(id).is_some() {
                self.enable_wearables(srv, id, ARMOR);
            }
        } else {
            self.disable_wearables(srv, id, ARMOR);
        }
    }

    pub(crate) fn send_appearance(&mut self, srv: &mut Server, conn: ConnId) {
        let ids = self.hub_ids();
        let mut w = NetworkWriter::new();
        for &id in &ids {
            if let Some(&preset) = self
                .movement
                .appearance
                .emotions
                .get(&id)
                .filter(|&&v| v != 0)
            {
                emotion(&mut w, id, preset);
                srv.send_bytes(conn, w.as_slice(), RELIABLE);
            }
        }
        for id in ids {
            let flags = self.wearable_flags(id);
            if flags == 0 {
                continue;
            }
            let item = self.armor_type(id).map_or(255, |kind| kind as u8);
            let payload = &mut self.movement.appearance.payload;
            if flags & ARMOR != 0 {
                if payload.len() == 128 {
                    // WearableSyncMessage refuses payloads over 128 bytes.
                    break;
                }
                payload.push(item);
            }
            wearable(&mut w, id, flags, payload);
            srv.send_bytes(conn, w.as_slice(), RELIABLE);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{roles::RoleTypeId as Role, test_support::Lobby, Game};
    use sl_mirror::NetworkReader;

    #[tokio::test]
    async fn only_owner_sets_expression_and_role_change_clears_it() {
        let mut l = Lobby::new(2, Default::default()).await;
        let (id, viewer) = (l.players[0], l.players[1]);
        let (a, b) = (l.conn(id), l.conn(viewer));
        l.set_role(id, Role::ClassD);
        l.drain();
        let mut packet = vec![30, 136];
        packet.extend(id.to_le_bytes());
        packet.push(6);
        for conn in [b, a] {
            l.world
                .on_message(
                    &mut l.server,
                    conn,
                    34846,
                    &mut NetworkReader::new(&packet[2..]),
                )
                .unwrap();
            for receiver in [id, viewer] {
                let result = l.outgoing(receiver, EMOTION);
                if conn == a {
                    assert_eq!(result, [packet.clone()]);
                } else {
                    assert!(result.is_empty());
                }
            }
        }
        l.world.send_appearance(&mut l.server, b);
        assert_eq!(l.outgoing(viewer, EMOTION), [packet.clone()]);
        l.set_role(id, Role::Spectator);
        packet[6] = 0;
        assert_eq!(l.outgoing(viewer, EMOTION), [packet]);
        l.world.send_appearance(&mut l.server, b);
        assert!(l.outgoing(viewer, EMOTION).is_empty());
    }

    #[tokio::test]
    async fn armor_flags_follow_item_hooks_and_snapshot_writer() {
        let mut l = Lobby::new(2, Default::default()).await;
        let (id, viewer) = (l.players[0], l.players[1]);
        let conn = l.conn(viewer);
        l.drain();
        l.set_role(id, Role::FacilityGuard);
        let mut packet = vec![167, 172];
        packet.extend(id.to_le_bytes());
        let mut equip = packet.clone();
        equip.extend([4, 1, 36]);
        assert_eq!(l.outgoing(viewer, WEARABLE), [equip]);
        let mut snapshot = packet.clone();
        snapshot.extend([4, 2, 36, 36]);
        l.world.send_appearance(&mut l.server, conn);
        assert_eq!(l.outgoing(viewer, WEARABLE), [snapshot]);
        l.world.server_drop_everything(&mut l.server, id);
        packet.extend([0, 0]);
        assert_eq!(l.outgoing(viewer, WEARABLE), [packet]);
        l.world.send_appearance(&mut l.server, conn);
        assert!(l.outgoing(viewer, WEARABLE).is_empty());
    }
}
