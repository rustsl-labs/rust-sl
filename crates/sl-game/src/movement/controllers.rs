//! Server-owned FPC controllers and the initial state sent by OnPlayerAdded.
use super::{rotation, PlayerId, PlayerRoleManager, World, MANAGER};
use sl_core::{ConnId, Server, RELIABLE};
use sl_mirror::{message_id, NetworkWriter, WireWrite};

const ROTATION: &str = "PlayerRoles.FirstPersonControl.NetworkMessages.FpcRotationOverrideMessage";
const JUMP: &str =
    "PlayerRoles.FirstPersonControl.NetworkMessages.FpcJumpMessages+FpcForceJumpMessage";
const GRAVITY: &str = "PlayerRoles.FirstPersonControl.SyncedGravityMessages+GravityMessage";
const SCALE: &str = "PlayerRoles.FirstPersonControl.SyncedScaleMessages+ScaleMessage";

/// Players only collide as if they were this much larger, and fall with this much gravity (m/s²).
/// Clients get the values of the command, but the collisions of a player the size of the facility
/// take seconds per frame.
const MAX_SCALE: f32 = 20.;
const MAX_GRAVITY: f32 = 1000.;
pub(super) fn physical_gravity(gravity: [f32; 3]) -> [f32; 3] {
    gravity.map(|v| v.clamp(-MAX_GRAVITY, MAX_GRAVITY))
}

#[derive(Default)]
pub(super) struct Synced {
    pub gravity: Option<[f32; 3]>,
    pub scale: Option<[f32; 3]>,
}

fn pack(w: &mut NetworkWriter, name: &str, hub: Option<i32>, values: &[f32]) {
    w.reset();
    w.write_u16(message_id(name));
    if let Some(player) = hub {
        PlayerId(player).write_to(w).unwrap();
    }
    for &value in values {
        w.write_f32(value);
    }
}

impl World {
    /// Scp914Upgrader.Upgrade uses the CharacterController's lowered center while crouching.
    pub(crate) fn hub_body(&self, id: u32) -> Option<(f32, f32, f32)> {
        let m = self.movement.motors.get(&id)?;
        let (half, radius) = m.body();
        let standing = m.settings.controller()[0] * m.scale[1].abs();
        Some((half, radius, (standing * 0.5 - half).max(0.)))
    }
    /// FpcExtensionMethods.TryOverridePosition first dispatches to IPositionOverrideRole.
    pub fn override_position(&mut self, srv: &mut Server, id: u32, position: [f32; 3]) -> bool {
        if self
            .current_role(id)
            .is_some_and(|r| r.role == super::Role::DrivableChaosCar)
        {
            tracing::debug!(target: "fpc", id, ?position, reason = "vehicle", "position override");
            self.server_send_rpc(
                srv,
                id,
                "ChaosCarPositionOverrideReceiver",
                crate::subroutines::Recipients::Owner,
                |w| {
                    for axis in position {
                        w.write_f32(axis);
                    }
                },
            );
            return true;
        }
        if position.iter().any(|v| !v.is_finite()) {
            tracing::debug!(target: "fpc", id, ?position, reason = "not_finite", "override rejected");
            return false;
        }
        let Some(motor) = self.movement.motors.get_mut(&id) else {
            tracing::debug!(target: "fpc", id, ?position, reason = "no_motor", "override rejected");
            return false;
        };
        let Some(identity) = srv.identity_mut(id) else {
            tracing::debug!(target: "fpc", id, ?position, reason = "no_identity", "override rejected");
            return false;
        };
        let Some(point) = self.layout.relative(position, motor.yaw(&self.layout)) else {
            tracing::debug!(target: "fpc", id, ?position, reason = "no_waypoint", "override rejected");
            return false;
        };
        identity.position = position;
        motor.override_position(point);
        self.edit::<PlayerRoleManager>(id, MANAGER, 0).point = point;
        self.send_position_override(srv, id, point, "server_teleport");
        true
    }

    pub(super) fn send_position_override(
        &self,
        srv: &mut Server,
        id: u32,
        point: super::SpawnPoint,
        reason: &'static str,
    ) {
        tracing::debug!(target: "fpc", id, reason, waypoint = point.waypoint,
            relative = ?point.relative, connected = self.sessions.contains_key(&id), "position override");
        if let Some(session) = self.sessions.get(&id) {
            let mut w = NetworkWriter::new();
            w.write_u16(const { message_id(super::OVERRIDE) });
            point.write_position(&mut w);
            srv.send_bytes(session.conn, w.as_slice(), RELIABLE);
        }
    }

    // These two subscribers run once each, in registration order. Scale sends
    // even default values, gravity only sends explicitly assigned values.
    pub(crate) fn send_fpc_controllers(&self, srv: &mut Server, conn: ConnId) {
        let mut w = NetworkWriter::new();
        let ids = self.hub_ids();
        for &id in &ids {
            if let Some(value) = self.movement.controllers.get(&id).and_then(|s| s.gravity) {
                pack(&mut w, GRAVITY, self.player_id(id), &value);
                srv.send_bytes(conn, w.as_slice(), RELIABLE);
            }
        }
        for id in ids {
            if let Some(motor) = self.movement.motors.get(&id) {
                let scale = self.movement.controllers.get(&id).and_then(|s| s.scale).unwrap_or(motor.scale);
                pack(&mut w, SCALE, self.player_id(id), &scale);
                srv.send_bytes(conn, w.as_slice(), RELIABLE);
            }
            if self
                .current_role(id)
                .is_some_and(|r| r.role == super::Role::Scp096)
            {
                self.server_send_rpc(
                    srv,
                    id,
                    "Scp096StateController",
                    crate::subroutines::Recipients::Conn(conn),
                    |w| self.write_096(id, 1, w),
                );
            }
        }
    }

    fn broadcast_controller(&self, srv: &mut Server, name: &str, player: i32, vector: [f32; 3]) {
        let mut w = NetworkWriter::new();
        pack(&mut w, name, Some(player), &vector);
        // ClientInstanceMode.ReadyClient is assigned on authentication.
        for session in self.sessions.values().filter(|s| s.user.is_some()) {
            srv.send_bytes(session.conn, w.as_slice(), RELIABLE);
        }
    }

    /// FpcGravityController.ServerSetGravity also accepts spectators.
    pub(crate) fn fpc_gravity(&self, id: u32) -> [f32; 3] {
        let set = self.movement.controllers.get(&id).and_then(|s| s.gravity);
        set.or_else(|| self.movement.motors.get(&id).map(|m| m.gravity)).unwrap_or([0., -19.6, 0.])
    }
    pub fn set_fpc_gravity(&mut self, srv: &mut Server, id: u32, gravity: [f32; 3]) -> bool {
        let Some(player) = self.player_id(id) else {
            return false;
        };
        self.movement.controllers.entry(id).or_default().gravity = Some(gravity);
        if let Some(motor) = self.movement.motors.get_mut(&id) {
            motor.gravity = physical_gravity(gravity);
        }
        self.broadcast_controller(srv, GRAVITY, player, gravity);
        true
    }

    /// FpcScaleController.Scale updates the hub transform as well as the motor.
    pub fn set_fpc_scale(&mut self, srv: &mut Server, id: u32, scale: [f32; 3]) -> bool {
        let Some(player) = self.player_id(id) else {
            return false;
        };
        let Some(motor) = self.movement.motors.get_mut(&id) else {
            return false;
        };
        let Some(identity) = srv.identity_mut(id) else {
            return false;
        };
        motor.scale = scale.map(|v| v.clamp(-MAX_SCALE, MAX_SCALE));
        identity.scale = scale;
        self.movement.controllers.entry(id).or_default().scale = Some(scale);
        self.broadcast_controller(srv, SCALE, player, scale);
        true
    }

    /// FirstPersonMovementModule.ServerOverrideRotation takes vertical then horizontal.
    pub fn override_fpc_rotation(&mut self, srv: &mut Server, id: u32, angles: [f32; 2]) -> bool {
        let Some(motor) = self.movement.motors.get_mut(&id) else {
            return false;
        };
        let Some(identity) = srv.identity_mut(id) else {
            return false;
        };
        let vertical = angles[0].clamp(-88., 88.);
        let yaw = angles[1].rem_euclid(360.);
        identity.rotation = rotation(yaw);
        let local = self.layout.relative_yaw(motor.reported.waypoint, yaw).rem_euclid(360.);
        motor.look = [
            (local / 360. * 65535.).round_ties_even() as u16,
            ((vertical + 88.) / 176. * 65535.).round_ties_even() as u16,
        ];
        let waypoint = self.current_role(id).unwrap().point.waypoint;
        let relative = self.layout.relative_yaw(waypoint, yaw).rem_euclid(360.);
        self.edit::<PlayerRoleManager>(id, MANAGER, 0).point.yaw = relative;
        if let Some(session) = self.sessions.get(&id) {
            // GeneratedNetworkCode registers WriteVector2 for the original input.
            let mut w = NetworkWriter::new();
            pack(&mut w, ROTATION, None, &angles);
            srv.send_bytes(session.conn, w.as_slice(), RELIABLE);
        }
        true
    }

    /// ForceJump calls UpdateFloating immediately and sends the unscaled force to the owner.
    pub fn force_fpc_jump(&mut self, srv: &mut Server, id: u32, force: f32, dt: f32) -> bool {
        let Some(motor) = self.movement.motors.get_mut(&id) else {
            return false;
        };
        if motor.modifiers.jump <= 0. || dt <= 0. {
            return false;
        }
        let Some(identity) = srv.identity_mut(id) else {
            return false;
        };
        motor.force_jump(&self.layout, &mut identity.position, force, dt);
        if let Some(point) = self
            .layout
            .relative(identity.position, motor.yaw(&self.layout))
        {
            self.edit::<PlayerRoleManager>(id, MANAGER, 0).point = point;
        }
        if let Some(session) = self.sessions.get(&id) {
            let mut w = NetworkWriter::new();
            pack(&mut w, JUMP, self.player_id(id), &[force]);
            srv.send_bytes(session.conn, w.as_slice(), RELIABLE);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{roles::RoleTypeId as Role, test_support::Lobby};

    #[test]
    fn registered_ids_and_reference_hub_layout() {
        let mut w = NetworkWriter::new();
        for (name, prefix) in [(SCALE, [89, 234]), (GRAVITY, [145, 250])] {
            pack(&mut w, name, Some(511), &[0., -1., 2.]);
            let mut bytes = prefix.to_vec();
            bytes.extend([255, 255, 1, 0, 0, 0, 0, 0, 0, 128, 191, 0, 0, 0, 64]);
            assert_eq!(w.as_slice(), bytes);
        }
        pack(&mut w, ROTATION, None, &[90., -90.]);
        assert_eq!(w.as_slice(), [229, 210, 0, 0, 180, 66, 0, 0, 180, 194]);
        pack(&mut w, JUMP, Some(255), &[5.]);
        assert_eq!(w.as_slice(), [206, 72, 255, 0, 0, 0, 160, 64]);
    }

    #[tokio::test]
    async fn scale_and_gravity_have_distinct_snapshot_rules() {
        let mut l = Lobby::new(3, Default::default()).await;
        let (actor, dead, viewer) = (l.players[0], l.players[1], l.players[2]);
        let conn = l.conn(viewer);
        l.set_role(actor, Role::ClassD);
        l.set_role(dead, Role::Spectator);
        l.set_role(viewer, Role::Scientist);
        l.drain();
        let before = l.world.movement.motors[&actor].body();
        assert!(l.world.set_fpc_scale(&mut l.server, actor, [2.; 3]));
        assert!(!l.world.set_fpc_scale(&mut l.server, dead, [2.; 3]));
        assert_eq!(l.server.identity(actor).unwrap().scale, [2.; 3]);
        assert_eq!(
            l.world.movement.motors[&actor].body(),
            (before.0 * 2., before.1 * 2.)
        );
        for id in [actor, dead, viewer] {
            let messages = l.outgoing(id, SCALE);
            assert_eq!(messages.len(), 1);
            assert_eq!(&messages[0][3..], &[2f32.to_le_bytes(); 3].concat());
        }
        assert!(l.world.set_fpc_gravity(&mut l.server, dead, [1., -5., 2.]));
        l.drain();
        l.world.send_fpc_controllers(&mut l.server, conn);
        let messages = l.outgoing(viewer, GRAVITY);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0][2], l.world.player_id(dead).unwrap() as u8);
        l.world.send_fpc_controllers(&mut l.server, conn);
        let messages = l.outgoing(viewer, SCALE);
        assert_eq!(messages.len(), 2);
        assert_eq!(&messages[1][3..], &[1f32.to_le_bytes(); 3].concat());
        l.set_role(dead, Role::ClassD);
        l.set_role(actor, Role::Spectator);
        l.set_role(actor, Role::Scientist);
        assert_eq!(l.world.movement.motors[&dead].gravity, [1., -5., 2.]);
        assert_eq!(l.world.movement.motors[&actor].scale, [2.; 3]);
        l.server.destroy(actor, &mut l.world);
        assert!(!l.world.movement.controllers.contains_key(&actor));
    }

    #[tokio::test]
    async fn position_override_selects_relative_motor_or_car_subroutine() {
        let mut l = Lobby::new(2, Default::default()).await;
        let [actor, viewer] = [l.players[0], l.players[1]];
        l.set_role(actor, Role::ClassD);
        l.drain();
        let dest = l.world.layout.absolute(32, [0.5, 1., -0.5]).unwrap();
        assert!(l.world.override_position(&mut l.server, actor, dest));
        let message = l.outgoing(actor, super::super::OVERRIDE);
        assert_eq!(message.len(), 1);
        assert_eq!(message[0][2..], [32, 128, 0, 0, 1, 128, 255]);
        assert_eq!(l.server.identity(actor).unwrap().position, dest);
        assert_eq!(
            l.world.movement.motors[&actor].reported.relative,
            [0.5, 1., -0.5]
        );
        assert!(l.outgoing(viewer, super::super::OVERRIDE).is_empty());
        l.set_role(actor, Role::Spectator);
        assert!(!l.world.override_position(&mut l.server, actor, dest));
        l.set_role(actor, Role::DrivableChaosCar);
        l.drain();
        assert!(l
            .world
            .override_position(&mut l.server, actor, [1., 2., -1.]));
        let message = l.outgoing(actor, crate::subroutines::MESSAGE);
        let player = l.world.player_id(actor).unwrap() as u8;
        assert_eq!(message.len(), 1);
        assert_eq!(
            message[0][2..],
            [5, player, 31, 12, 0, 0, 128, 63, 0, 0, 0, 64, 0, 0, 128, 191]
        );
        assert!(l.outgoing(viewer, crate::subroutines::MESSAGE).is_empty());
    }

    #[tokio::test]
    async fn joining_connection_gets_only_scp096_state_controller() {
        use crate::subroutines::MESSAGE;
        let mut l = Lobby::new(2, Default::default()).await;
        let [actor, viewer] = [l.players[0], l.players[1]];
        l.set_role(actor, Role::Scp096);
        l.world.movement_modifiers(actor).unwrap().scp096 = super::super::Scp096State::Charging;
        let conn = l.conn(viewer);
        l.drain();
        l.world.send_fpc_controllers(&mut l.server, conn);
        let messages = l.outgoing(viewer, MESSAGE);
        assert_eq!(messages.len(), 1);
        let player = l.world.player_id(actor).unwrap() as u8;
        assert_eq!(messages[0][2..], [1, player, Role::Scp096 as u8, 2, 2, 3]);
        assert!(l.outgoing(actor, MESSAGE).is_empty());
    }

    #[tokio::test]
    async fn owner_receives_original_angles_and_unscaled_jump() {
        let mut l = Lobby::new(2, Default::default()).await;
        let (actor, viewer) = (l.players[0], l.players[1]);
        l.set_role(actor, Role::ClassD);
        l.drain();
        assert!(l
            .world
            .override_fpc_rotation(&mut l.server, actor, [90., -90.]));
        assert_eq!(
            l.outgoing(actor, ROTATION),
            [vec![229, 210, 0, 0, 180, 66, 0, 0, 180, 194]]
        );
        assert!(l.outgoing(viewer, ROTATION).is_empty());
        assert_eq!(l.world.movement.motors[&actor].look, [49151, 65535]);
        assert!(l
            .world
            .set_fpc_gravity(&mut l.server, actor, [0., -10., 0.]));
        l.world
            .movement
            .motors
            .get_mut(&actor)
            .unwrap()
            .modifiers
            .jump = 0.;
        assert!(!l.world.force_fpc_jump(&mut l.server, actor, 5., 0.1));
        assert!(l.outgoing(actor, JUMP).is_empty());
        l.world
            .movement
            .motors
            .get_mut(&actor)
            .unwrap()
            .modifiers
            .jump = 2.;
        let y = l.server.identity(actor).unwrap().position[1];
        assert!(l.world.force_fpc_jump(&mut l.server, actor, 5., 0.1));
        let player = l.world.player_id(actor).unwrap() as u8;
        assert_eq!(
            l.outgoing(actor, JUMP),
            [vec![206, 72, player, 0, 0, 160, 64]]
        );
        assert!(l.outgoing(viewer, JUMP).is_empty());
        assert!((l.server.identity(actor).unwrap().position[1] - y - 0.95).abs() < 1e-4);
    }
}
