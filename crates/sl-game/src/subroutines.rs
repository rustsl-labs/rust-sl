//! SubroutineManagerModule: SubroutineMessage framing and validation in both
//! directions, KeySyncSubroutine state and the AbilityCooldown family.
use crate::HashMap;
use crate::{roles::RoleTypeId as Role, state::PlayerId, World};
use sl_core::{ConnId, Server, RELIABLE};
use sl_mirror::{message_id, NetworkReader, NetworkWriter, Result, WireWrite};

pub const MESSAGE: &str = "PlayerRoles.Subroutines.SubroutineMessage";

/// SubroutineMessage.Write: the payload length is a byte, with 255 adding a
/// ushort extension; anything past 65790 bytes is sent empty.
pub fn write_message(w: &mut NetworkWriter, index: u8, player: i32, role: Role, payload: &[u8]) {
    w.write_u16(const { message_id(MESSAGE) });
    w.write_u8(index);
    if index == 0 {
        return;
    }
    PlayerId(player).write_to(w).unwrap();
    w.write_i8(role as i8);
    let len = if payload.len() > 65790 {
        0
    } else {
        payload.len()
    };
    w.write_u8(len.min(255) as u8);
    if len >= 255 {
        w.write_u16((len - 255) as u16);
    }
    w.write_bytes(&payload[..len]);
}

/// A SubroutineMessage read from a client, before ServerApplyTrigger.
#[derive(Clone, Debug, PartialEq)]
pub struct Received {
    pub index: u8,
    pub target: u32,
    pub role: i8,
    pub payload: Vec<u8>,
}
impl Received {
    /// SubroutineMessage(NetworkReader).
    pub fn read(r: &mut NetworkReader<'_>) -> Result<Self> {
        let index = r.read_u8()?;
        if index == 0 {
            return Ok(Self {
                index,
                target: 0,
                role: Role::None as i8,
                payload: Vec::new(),
            });
        }
        let mut target = 0;
        loop {
            let b = r.read_u8()?;
            target += u32::from(b);
            if b < 255 {
                break;
            }
        }
        let role = r.read_i8()?;
        let mut len = usize::from(r.read_u8()?);
        if len == 255 {
            len += usize::from(r.read_u16()?);
        }
        let payload = r.read_bytes(len)?.to_vec();
        Ok(Self {
            index,
            target,
            role,
            payload,
        })
    }
}

/// AbilityCooldown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AbilityCooldown {
    pub initial: f64,
    pub next_use: f64,
}
impl AbilityCooldown {
    pub fn is_ready(&self, now: f64) -> bool {
        now >= self.next_use
    }
    pub fn remaining(&self, now: f64) -> f32 {
        ((self.next_use - now) as f32).max(0.)
    }
    pub fn set_remaining(&mut self, now: f64, value: f32) {
        self.next_use = now + f64::from(value);
    }
    pub fn readiness(&self, now: f64) -> f32 {
        (((now - self.initial) / (self.next_use - self.initial)) as f32).clamp(0., 1.)
    }
    pub fn write(&self, w: &mut NetworkWriter) {
        w.write_f64(self.next_use);
        w.write_f64(self.initial);
    }
    pub fn clear(&mut self) {
        self.initial = 0.;
        self.next_use = 1.;
    }
    pub fn trigger(&mut self, now: f64, cooldown: f64) {
        self.initial = now;
        self.next_use = now + cooldown;
    }
}

/// InconsistentAbilityCooldown differs only in the client's ReadCooldown.
pub type InconsistentAbilityCooldown = AbilityCooldown;

/// DynamicAbilityCooldown: a flagged append sends only the new NextUse to readers.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DynamicAbilityCooldown {
    pub base: AbilityCooldown,
    append_next: bool,
}
impl DynamicAbilityCooldown {
    pub fn append(&mut self, now: f64, cooldown: f64) {
        self.base.set_remaining(now, cooldown as f32);
        self.append_next = true;
    }
    pub fn write(&mut self, w: &mut NetworkWriter) {
        w.write_bool(self.append_next);
        self.base.write(w);
        self.append_next = false;
    }
    pub fn clear(&mut self) {
        self.base.clear();
        self.append_next = false;
    }
}

/// TolerantAbilityCooldown: triggering early extends the running cooldown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TolerantAbilityCooldown {
    pub base: AbilityCooldown,
    tolerance: f64,
}
impl Default for TolerantAbilityCooldown {
    fn default() -> Self {
        Self::new(0.2)
    }
}
impl TolerantAbilityCooldown {
    pub fn new(tolerance: f32) -> Self {
        Self {
            base: AbilityCooldown::default(),
            tolerance: f64::from(tolerance),
        }
    }
    pub fn tolerant_is_ready(&self, now: f64) -> bool {
        now >= self.base.next_use - self.tolerance
    }
    pub fn trigger(&mut self, now: f64, cooldown: f64) {
        if self.base.is_ready(now) {
            self.base.trigger(now, cooldown);
        } else {
            self.base.next_use += cooldown;
        }
    }
}

/// Who receives a SubroutineBase.ServerSendRpc.
#[derive(Clone, Copy, Debug)]
pub enum Recipients {
    /// NetworkServer.SendToReady.
    Ready,
    /// ServerSendRpc(false): the owner only.
    Owner,
    /// ServerSendRpc(ReferenceHub): one connection.
    Conn(ConnId),
}

/// KeySyncSubroutine state per hub and subroutine index.
#[derive(Default)]
pub(crate) struct Subroutines {
    keys: HashMap<(u32, u8), bool>,
    writers: std::cell::RefCell<(NetworkWriter, NetworkWriter)>,
}

/// KeySyncSubroutine implementations in this build.
/// SCP-953's own two keep their key state in scp953.rs.
const KEY_SYNC: [&str; 1] = ["Scp939FocusKeySync"];

impl World {
    /// SubroutineBase.SyncIndex for the hub's current role template.
    pub(crate) fn subroutine_index(&self, role: Role, class: &str) -> Option<u8> {
        crate::templates::template(role, self.holiday)?.subroutine(class)
    }

    /// SubroutineMessage(subroutine, isConfirmation: true) with ServerWriteRpc output.
    pub(crate) fn server_send_rpc(
        &self,
        srv: &mut Server,
        id: u32,
        class: &str,
        recipients: Recipients,
        write: impl FnOnce(&mut NetworkWriter),
    ) {
        let Some(role) = self.current_role(id).map(|r| r.role) else {
            return;
        };
        let Some(index) = self.subroutine_index(role, class) else {
            return;
        };
        let (payload, w) = &mut *self.subroutines.writers.borrow_mut();
        payload.reset();
        write(payload);
        w.reset();
        write_message(
            w,
            index,
            self.player_id(id).unwrap_or(0),
            role,
            payload.as_slice(),
        );
        match recipients {
            Recipients::Ready => self.send_to_ready(srv, w.as_slice()),
            Recipients::Owner => {
                if let Some(s) = self.sessions.get(&id) {
                    srv.send_bytes(s.conn, w.as_slice(), RELIABLE);
                }
            }
            Recipients::Conn(conn) => srv.send_bytes(conn, w.as_slice(), RELIABLE),
        }
    }

    /// SubroutineBase.ServerSendRpc(Func<ReferenceHub, bool>): SendToHubsConditionally.
    pub(crate) fn server_send_rpc_where(
        &self,
        srv: &mut Server,
        id: u32,
        class: &str,
        condition: impl Fn(u32) -> bool,
        write: impl FnOnce(&mut NetworkWriter),
    ) {
        let conns: Vec<ConnId> = self
            .hub_ids()
            .into_iter()
            .filter(|&hub| condition(hub))
            .filter_map(|hub| self.sessions.get(&hub).map(|s| s.conn))
            .collect();
        if conns.is_empty() {
            return;
        }
        let Some(role) = self.current_role(id).map(|r| r.role) else {
            return;
        };
        let Some(index) = self.subroutine_index(role, class) else {
            return;
        };
        let (payload, w) = &mut *self.subroutines.writers.borrow_mut();
        payload.reset();
        write(payload);
        w.reset();
        write_message(w, index, self.player_id(id).unwrap_or(0), role, payload.as_slice());
        for conn in conns {
            srv.send_bytes(conn, w.as_slice(), RELIABLE);
        }
    }

    /// SubroutineMessage.ServerApplyTrigger for the sender's own hub.
    pub(crate) fn process_subroutine(&mut self, srv: &mut Server, sender: u32, msg: Received) {
        if msg.index == 0 {
            return;
        }
        let Some(role) = self.current_role(sender).map(|r| r.role) else {
            return;
        };
        if role as i8 != msg.role {
            return;
        }
        let Some(template) = crate::templates::template(role, self.holiday) else {
            return;
        };
        let Some(class) = template.subroutines.get(usize::from(msg.index) - 1) else {
            return;
        };
        let mut r = NetworkReader::new(&msg.payload);
        match class.as_str() {
            "Scp049ResurrectAbility" | "ZombieConsumeAbility" => {
                self.corpse_input(srv, sender, &mut r)
            }
            "ZombieAttackAbility" => self.zombie_attack(srv, sender, &mut r),
            "Scp049CallAbility" | "Scp049SenseAbility" | "Scp049AttackAbility" => {
                self.doctor_input(srv, sender, class, &mut r);
            }
            "Scp3114Slap" | "Scp3114Strangle" | "Scp3114Reveal" | "Scp3114Disguise"
            | "Scp3114Dance" => self.skeleton_input(srv, sender, class, &mut r),
            "Scp079TeslaAbility"
            | "Scp079ElevatorStateChanger"
            | "Scp079DoorStateChanger"
            | "Scp079DoorLockChanger"
            | "Scp079DoorLockReleaser"
            | "Scp079LockdownRoomAbility" => self.computer_device(srv, sender, class, &mut r),
            "Scp079CurrentCameraSync" | "Scp079CameraRotationSync" => {
                self.computer_input(srv, sender, class, &mut r)
            }
            "Scp079MapToggler"
            | "Scp079ScannerMenuToggler"
            | "Scp079ScannerTeamFilterSelector"
            | "Scp079ScannerZoneSelector"
            | "Scp079BlackoutRoomAbility"
            | "Scp079BlackoutZoneAbility"
            | "Scp079PingAbility"
            | "Scp079LandlinePhoneAbility" => self.computer_menu(srv, sender, class, &mut r),
            "Scp106StalkAbility" => self.toggle_stalk(srv, sender),
            "Scp106HuntersAtlasAbility" => self.hunters_atlas(srv, sender, &mut r),
            "Scp173BreakneckSpeedsAbility"
            | "Scp173TeleportAbility"
            | "Scp173SnapAbility"
            | "Scp173TantrumAbility" => self.scp173_input(srv, sender, class, &mut r),
            "Scp939ClawAbility"
            | "Scp939LungeAbility"
            | "Scp939AmnesticCloudAbility"
            | "MimicPointController"
            | "EnvironmentalMimicry"
            | "MimicryRecorder"
            | "MimicryTransmitter" => self.scp939_input(srv, sender, class, &mut r),
            "Scp1507AttackAbility" | "Scp1507VocalizeAbility" => self.scp1507_input(srv, sender, class, &mut r),
            "Scp953SlashAbility"
            | "Scp953FoxHuntAbility"
            | "Scp953BewitchAbility"
            | "Scp953PounceAbility"
            | "Scp953GrappleHandler"
            | "Scp953PolymorphicAbility"
            | "Scp953DisguiseMenuSynchronizer" => self.scp953_input(srv, sender, class, &mut r),
            "ChaosCarSynchronizer" | "ChaosCarSettings" => self.chaos_car_input(srv, sender, class, &mut r),
            "Scp106Attack" => self.scp106_attack(srv, sender, &mut r),
            "OverwatchPlayerInfoModule" => self.overwatch_ping(srv, sender),
            "Scp096AttackAbility" => self.slap_096(srv, sender, &mut r),
            "Scp096PrygateAbility" => self.pry_096(srv, sender, &mut r),
            "Scp096TryNotToCryAbility" => self.try_not_to_cry(srv, sender, &mut r),
            "Scp096ChargeAbility" | "Scp096RageCycleAbility" => {
                self.scp096_input(srv, sender, msg.index)
            }
            name if KEY_SYNC.contains(&name) => {
                // KeySyncSubroutine.ServerProcessCmd reads the held flag.
                if let Ok(held) = r.read_bool() {
                    self.subroutines.keys.insert((sender, msg.index), held);
                }
            }
            _ => {}
        }
    }

    /// OverwatchPlayerInfoModule.ServerWriteRpc: the ping of the watched player.
    pub(crate) fn overwatch_ping(&self, srv: &mut Server, id: u32) {
        let target = self.deaths.spectating.get(&id).and_then(|t| self.sessions.get(t)).filter(|s| !s.dummy);
        let ping = target.and_then(|s| srv.connection(s.conn)).and_then(|c| srv.net().peer_ping(c.peer)).unwrap_or(0);
        self.server_send_rpc(srv, id, "OverwatchPlayerInfoModule", Recipients::Owner, |w| w.write_i32(ping * 2));
    }

    /// KeySubroutine.IsKeyHeld as last reported by the owner.
    pub(crate) fn key_held(&self, id: u32, class: &str) -> bool {
        let Some(role) = self.current_role(id).map(|r| r.role) else {
            return false;
        };
        self.subroutine_index(role, class)
            .and_then(|i| self.subroutines.keys.get(&(id, i)).copied())
            .unwrap_or(false)
    }

    /// IPoolResettable.ResetObject for every subroutine of the previous role.
    pub(crate) fn reset_subroutines(&mut self, id: u32) {
        self.subroutines.keys.retain(|(hub, _), _| *hub != id);
        self.reset_dummy_input(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_framing_and_length_extension() {
        let mut w = NetworkWriter::new();
        write_message(&mut w, 10, 300, Role::Scp953, &[1, 2]);
        let id = message_id(MESSAGE).to_le_bytes();
        assert_eq!(
            w.as_slice(),
            [id[0], id[1], 10, 255, 45, Role::Scp953 as u8, 2, 1, 2]
        );

        for (len, header) in [
            (254usize, vec![254]),
            (255, vec![255, 0, 0]),
            (300, vec![255, 45, 0]),
        ] {
            let mut w = NetworkWriter::new();
            write_message(&mut w, 1, 1, Role::Scp096, &vec![7; len]);
            assert_eq!(w.as_slice()[5..5 + header.len()], header[..]);
            let mut r = NetworkReader::new(&w.as_slice()[2..]);
            let msg = Received::read(&mut r).unwrap();
            assert_eq!(
                (msg.index, msg.target, msg.role, msg.payload.len()),
                (1, 1, Role::Scp096 as i8, len)
            );
        }
        let mut w = NetworkWriter::new();
        write_message(&mut w, 1, 1, Role::Scp096, &vec![0; 65791]);
        assert_eq!(w.as_slice()[5..], [0]);
        let mut w = NetworkWriter::new();
        write_message(&mut w, 0, 1, Role::Scp096, &[1]);
        assert_eq!(w.as_slice()[2..], [0]);
    }

    #[test]
    fn cooldown_serialization() {
        let mut c = AbilityCooldown::default();
        c.trigger(10., 5.);
        let mut w = NetworkWriter::new();
        c.write(&mut w);
        let mut expected = 15f64.to_le_bytes().to_vec();
        expected.extend(10f64.to_le_bytes());
        assert_eq!(w.as_slice(), expected);
        assert!(!c.is_ready(14.) && c.is_ready(15.));
        assert_eq!(c.readiness(12.5), 0.5);
        c.clear();
        assert_eq!((c.initial, c.next_use), (0., 1.));

        let mut d = DynamicAbilityCooldown::default();
        d.append(2., 3.);
        let mut w = NetworkWriter::new();
        d.write(&mut w);
        assert_eq!(w.as_slice()[0], 1);
        assert_eq!(w.as_slice()[1..9], 5f64.to_le_bytes());
        let mut w = NetworkWriter::new();
        d.write(&mut w);
        assert_eq!(w.as_slice()[0], 0);

        let mut t = TolerantAbilityCooldown::default();
        t.trigger(0., 4.);
        t.trigger(1., 4.);
        assert_eq!(t.base.next_use, 8.);
        assert!(t.tolerant_is_ready(7.8) && !t.tolerant_is_ready(7.7));
    }

    #[tokio::test]
    async fn routing_validates_role_and_index() {
        let mut l = crate::test_support::Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.set_role(a, Role::Scp939);
        let index = l
            .world
            .subroutine_index(Role::Scp939, "Scp939FocusKeySync")
            .unwrap();
        assert_eq!(index, 3);
        let msg = |index, role: Role, held| Received {
            index,
            target: 0,
            role: role as i8,
            payload: vec![held],
        };
        l.world
            .process_subroutine(&mut l.server, a, msg(index, Role::Scp096, 1));
        assert!(!l.world.key_held(a, "Scp939FocusKeySync"));
        l.world
            .process_subroutine(&mut l.server, a, msg(26, Role::Scp939, 1));
        assert!(!l.world.key_held(a, "Scp939FocusKeySync"));
        l.world
            .process_subroutine(&mut l.server, a, msg(index, Role::Scp939, 1));
        assert!(l.world.key_held(a, "Scp939FocusKeySync"));
        l.set_role(a, Role::ClassD);
        assert!(!l.world.key_held(a, "Scp939FocusKeySync"));
    }

    #[tokio::test]
    async fn scp096_and_953_wire_output_is_unchanged() {
        let mut l = crate::test_support::Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.world.sessions.get_mut(&a).unwrap().user = Some("a@steam".into());
        l.set_role(a, Role::Scp096);
        l.drain();
        l.world.enable_rage_input(&mut l.server, a);
        let now = l.server.local_time();
        let player = l.world.player_id(a).unwrap() as u8;
        let id = message_id(MESSAGE).to_le_bytes();
        let mut expected = vec![id[0], id[1], 8, player, Role::Scp096 as u8, 16];
        expected.extend((now + 10.).to_le_bytes());
        expected.extend(now.to_le_bytes());
        assert_eq!(l.outgoing(a, MESSAGE), [expected]);

        let mut role = crate::roles::PlayerRoleManager {
            role: Role::Scp953,
            disguise: Some(Role::ClassD),
            ..Default::default()
        };
        l.world.fox_role_change(a, &mut role);
        *l.world.edit::<crate::roles::PlayerRoleManager>(a, 23, 0) = role;
        let conn = l.conn(a);
        l.world.sync_953(&mut l.server, a, "Scp953DisguiseController", Recipients::Conn(conn));
        let mut expected = vec![id[0], id[1], 10, player, Role::Scp953 as u8, 6];
        expected.extend(3i32.to_le_bytes());
        expected.extend([0, 0]);
        assert_eq!(l.outgoing(a, MESSAGE), [expected]);
    }
}
