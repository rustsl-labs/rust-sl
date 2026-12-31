//! Escape: civilians reaching the escape zone change sides.
use crate::{
    roles::{PlayerRoleManager, RoleChangeReason, RoleTypeId as Role},
    World,
};
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, NetworkWriter};
use sl_plugin::{api::Player, types::EscapeScenario};

const MESSAGE: &str = "Escape+EscapeMessage";
/// DefaultEscapeZone: center and half size.
const ZONE: ([f32; 3], f32) = ([-22.08, 296., -71.8], 12.5);
/// MinAliveTime.
const MIN_ALIVE: f32 = 10.;

/// EscapeScenarioType with the role it leads to.
fn scenario(role: Role, disarmed: bool) -> Option<(u8, Role)> {
    match (role, disarmed) {
        (Role::ClassD, false) => Some((1, Role::ChaosConscript)),
        (Role::ClassD, true) => Some((2, Role::NtfPrivate)),
        (Role::Scientist, false) => Some((3, Role::NtfSpecialist)),
        (Role::Scientist, true) => Some((4, Role::ChaosConscript)),
        _ => None,
    }
}

impl World {
    /// Escape.ServerHandlePlayer for every hub.
    pub(crate) fn update_escapes(&mut self, srv: &mut Server) {
        for id in self.hub_ids() {
            let Some((.., alive)) = self.motor_capsule(id) else {
                continue;
            };
            let Some(at) = srv.identity(id).map(|i| i.position) else {
                continue;
            };
            let disarmed = self.is_disarmed(id);
            if at.iter().zip(ZONE.0).any(|(a, b)| (a - b).abs() > ZONE.1)
                || alive < MIN_ALIVE
                || (disarmed && !self.auth.config.cuffed_escapee_change_team)
            {
                continue;
            }
            let old = self.current_role(id).map_or(Role::None, |r| r.role);
            let Some((scenario, role)) = scenario(old, disarmed) else {
                continue;
            };
            let kind = EscapeScenario::from_index(scenario.into()).unwrap_or_default();
            let player = Player(id);
            let Some(asked) = ask!(self, srv, PlayerEscaping { player, old, role, scenario: kind }) else {
                continue;
            };
            let (scenario, kind) = (asked.scenario as u8, asked.scenario);
            if kind == EscapeScenario::None {
                continue;
            }
            if let Some(s) = self.sessions.get(&id) {
                let mut w = NetworkWriter::new();
                w.write_u16(const { message_id(MESSAGE) });
                w.write_u8(scenario);
                w.write_u16(alive.ceil() as i32 as u16);
                srv.send_bytes(s.conn, w.as_slice(), RELIABLE);
            }
            // Escape.OnServerPlayerEscape.
            self.achievements_escaped(srv, id);
            let role = PlayerRoleManager {
                role: asked.role,
                reason: RoleChangeReason::Escaped,
                ..Default::default()
            };
            self.server_set_role(srv, id, role);
            tell!(self, srv, PlayerEscaped { player, old, role: asked.role, scenario: kind });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{inventory::ItemType, test_support::Lobby};

    #[tokio::test]
    async fn civilians_escape_after_ten_seconds() {
        for (role, disarmed, expected) in [
            (Role::ClassD, false, Role::ChaosConscript),
            (Role::ClassD, true, Role::NtfPrivate),
            (Role::Scientist, false, Role::NtfSpecialist),
            (Role::Scientist, true, Role::ChaosConscript),
        ] {
            let mut l = Lobby::new(1, Default::default()).await;
            let a = l.players[0];
            l.set_role(a, role);
            if disarmed {
                l.world.disarm_command(&mut l.server, &[a], true);
            } else {
                l.world.server_add_item(&mut l.server, a, ItemType::Coin);
            }
            l.server.identity_mut(a).unwrap().position = [-20., 290., -70.];
            l.world.age_motor(a, 9.9, true);
            l.world.update_escapes(&mut l.server);
            assert_eq!(l.world.current_role(a).unwrap().role, role);
            l.world.age_motor(a, 10.2, true);
            l.drain();
            let before = l.world.wave_influence(expected);
            l.world.update_escapes(&mut l.server);
            assert_eq!(l.world.current_role(a).unwrap().role, expected);
            assert!(!l.world.is_disarmed(a));
            assert_eq!(l.world.wave_influence(expected), before + 5.);
            let sent = l.outgoing(a, MESSAGE);
            assert!(sent[0].ends_with(&[super::scenario(role, disarmed).unwrap().0, 11, 0]));
            l.world.update_kept_items(&mut l.server, 0.);
            // The specialist loadout leaves one slot, which the keycard takes first.
            let item = if role == Role::Scientist { ItemType::KeycardScientist } else { ItemType::Coin };
            let kept = l.world.inventory(a).unwrap().items.iter().any(|(_, i)| i.kind == item);
            assert_eq!(kept, !disarmed);
        }
    }
}
