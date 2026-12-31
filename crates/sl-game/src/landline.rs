//! LandlinePhone and LandlineCallManager: the facility phones, who is standing
//! at one that is in a call and the connection that opens between those users.
use crate::{
    roles::RoleTypeId as Role,
    templates::{evaluate, Curve},
    world::Behaviour,
    World,
};
use sl_core::{ConnId, Server, RELIABLE};
use sl_mirror::{message_id, NetworkBehaviourRef, NetworkWriter, WireWrite};
use std::sync::OnceLock;

/// LandlineCallManager.LandlineSyncMessage.
type Vec3 = [f32; 3];
const SYNC: &str = "PlayerRoles.Voice.LandlinePhones.LandlineCallManager+LandlineSyncMessage";

/// LandlinePhone.PhoneState.
pub(crate) mod state {
    pub const IDLE: i32 = 0;
    pub const DIALING_OUT: i32 = 1;
    pub const RINGING: i32 = 2;
    pub const IN_CALL: i32 = 3;
    pub const LINE_BUSY: i32 = 4;
    pub const DISCONNECTED: i32 = 5;
}

/// Prefab `_maxRingingTimeBeforeBusy`, `_onDisconnectCooldown`,
/// `_audibleRange` and `_autoHangupWithoutUsageTime`.
const MAX_RINGING: f64 = 15.;
const DISCONNECT_COOLDOWN: f64 = 6.5;
const AUDIBLE_RANGE: f32 = 10.;
const AUTO_HANGUP: f32 = 5.;
/// LandlineCallManager.VolumeResendThld.
const RESEND_THRESHOLD: i32 = 3;

/// `_transmitterVolumeOverDistance`.
fn volume_curve() -> &'static Curve {
    static CURVE: OnceLock<Curve> = OnceLock::new();
    CURVE.get_or_init(|| {
        [
            (1., 1., -0.009_272_802),
            (4.210_569_4, 0.289_768_6, -0.561_171_1),
            (4.970_886, 0., -0.014_598_273),
        ]
        .into_iter()
        .map(|(t, v, m)| (t, v, Some(m), Some(m)))
        .collect()
    })
}
/// LandlineCallManager.VolumeToCode.
fn volume_code(volume: f32) -> i8 {
    (volume.clamp(0., 1.) * 127.) as i8
}

/// The LandlinePhone behaviour: `[SyncVar] PhoneState CurState` (bit 1) and
/// `[SyncVar] string PhoneName` (bit 2).
pub(crate) struct PhoneView {
    state: i32,
    name: String,
}
impl PhoneView {
    pub(crate) fn new(name: String) -> Self {
        Self { state: state::IDLE, name }
    }
}
impl Behaviour for PhoneView {
    fn serialize(&self, w: &mut NetworkWriter, initial: bool, dirty: u64) -> sl_mirror::Result<()> {
        sl_mirror::sync::write_sync_vars(w, initial, 3, dirty, |i, w| {
            if i == 0 {
                w.write_i32(self.state);
                Ok(())
            } else {
                w.write_string(Some(&self.name))
            }
        })
    }
}

/// Server state of one LandlinePhone.
struct Phone {
    /// Every (netId, ComponentIndex) that syncs the component. A nested
    /// identity shares its behaviours with its parent, and its own Awake sets
    /// netIdentity last, so clients address the last one.
    views: Vec<(u32, usize)>,
    position: Vec3,
    state: i32,
    /// `_ringingSw` and `_cooldownSw` start times.
    ringing: f64,
    cooldown: f64,
    /// `_remainingAutoHangup`.
    hangup: f32,
}

impl Phone {
    /// NetworkBehaviour.netIdentity and ComponentIndex.
    fn identity(&self) -> (u32, usize) {
        *self.views.last().expect("a registered phone has a view")
    }
}
/// Whether two extracted transforms are the same LandlinePhone.
pub(crate) fn same_phone(a: Vec3, b: Vec3) -> bool {
    crate::tesla::distance(a, b) < 0.01
}

/// LandlineCallManager.PhoneUser.
struct User {
    hub: u32,
    phone: usize,
    code: i8,
}

#[derive(Default)]
pub(crate) struct Landlines {
    /// LandlinePhone.AllInstances.
    phones: Vec<Phone>,
    /// LandlinePhone.InCallInstances.
    in_call: Vec<usize>,
    /// LandlineCallManager.ServerPhoneUsers.
    users: Vec<User>,
}

impl Landlines {
    pub(crate) fn register(&mut self, net: u32, component: usize, position: Vec3) {
        if let Some(phone) = self.phones.iter_mut().find(|p| same_phone(p.position, position)) {
            phone.views.push((net, component));
            return;
        }
        self.phones.push(Phone {
            views: vec![(net, component)],
            position,
            state: state::IDLE,
            ringing: 0.,
            cooldown: 0.,
            hangup: 0.,
        });
    }
    pub(crate) fn find(&self, phone: Option<NetworkBehaviourRef>) -> Option<usize> {
        let phone = phone?;
        self.phones
            .iter()
            .position(|p| p.views.contains(&(phone.net_id, usize::from(phone.component_index))))
    }
    pub(crate) fn reference(&self, phone: usize) -> Option<NetworkBehaviourRef> {
        self.phones.get(phone).map(|p| {
            let (net_id, component) = p.identity();
            NetworkBehaviourRef { net_id, component_index: component as u8 }
        })
    }
    pub(crate) fn position(&self, phone: usize) -> Vec3 {
        self.phones[phone].position
    }
    /// Nobody is `connected`.
    pub(crate) fn idle(&self) -> bool {
        self.users.len() < 2
    }
    /// LandlineCallManager.GetConnectionBetweenPlayers.
    pub(crate) fn connected(&self, a: u32, b: u32) -> bool {
        self.users.len() > 1 && [a, b].iter().all(|&h| self.users.iter().any(|u| u.hub == h))
    }
}

impl World {
    fn set_phone_state(&mut self, i: usize, new: i32, now: f64) {
        let phone = &mut self.landlines.phones[i];
        if phone.state == new {
            return;
        }
        phone.state = new;
        let views = phone.views.clone();
        // LandlinePhone.OnStateChanged.
        match new {
            state::DIALING_OUT | state::RINGING => phone.ringing = now,
            state::IN_CALL => phone.hangup = AUTO_HANGUP,
            _ => {}
        }
        if new == state::IN_CALL {
            if !self.landlines.in_call.contains(&i) {
                self.landlines.in_call.push(i);
            }
        } else if !matches!(new, state::DIALING_OUT | state::RINGING) {
            self.landlines.in_call.retain(|&p| p != i);
        }
        for (net, component) in views {
            self.edit::<PhoneView>(net, component, 1).state = new;
        }
        if new == state::DISCONNECTED {
            if let [last] = self.landlines.in_call[..] {
                self.disconnect_phone(last, now);
            }
        }
    }
    /// LandlinePhone.ServerDisconnect.
    fn disconnect_phone(&mut self, i: usize, now: f64) {
        self.set_phone_state(i, state::DISCONNECTED, now);
        self.landlines.phones[i].cooldown = now;
    }
    /// LandlinePhone.ServerJoinCall.
    fn join_call(&mut self, i: usize, now: f64) {
        self.set_phone_state(i, state::IN_CALL, now);
        self.landlines.phones[i].hangup = AUTO_HANGUP;
    }

    /// LandlinePhone.ServerInteract.
    pub(crate) fn use_phone(&mut self, i: usize, now: f64) {
        match self.landlines.phones[i].state {
            state::IDLE if self.landlines.in_call.is_empty() => {
                // ServerDialOut rings every other phone, whatever it was doing.
                self.set_phone_state(i, state::DIALING_OUT, now);
                for other in 0..self.landlines.phones.len() {
                    if other != i {
                        self.set_phone_state(other, state::RINGING, now);
                    }
                }
            }
            state::IDLE | state::RINGING => self.join_call(i, now),
            state::IN_CALL if self.landlines.users.iter().filter(|u| u.phone == i).count() <= 1 => {
                self.disconnect_phone(i, now)
            }
            _ => {}
        }
    }

    /// InteractionCoordinator for a phone; its only collider has id 0 and no
    /// verification offset.
    pub(crate) fn interact_phone(&mut self, srv: &Server, player: u32, net: u32, collider: u8) -> bool {
        let Some(i) = self.landlines.phones.iter().position(|p| p.identity().0 == net) else {
            return false;
        };
        let point = self.landlines.phones[i].position;
        if collider == 0 && self.verify_facility_interaction(srv, player, point) {
            self.use_phone(i, srv.local_time());
        }
        true
    }

    /// ILandlinePhoneVoiceModule.LandlineUserPosition. Spectators listen from
    /// MainCameraController, which has no position on the server.
    fn landline_position(&self, srv: &Server, id: u32) -> Option<Vec3> {
        let role = self.current_role(id)?.role;
        if role == Role::Scp079 {
            return self
                .computer_phone(id)
                .map(|p| self.landlines.position(p))
                .or_else(|| self.camera_position(id));
        }
        role.is_alive().then(|| srv.identity(id).map(|p| p.position))?
    }

    /// LandlinePhone.ValidatePlayer: the transmitter volume at the player.
    fn phone_volume(&self, srv: &Server, phone: usize, id: u32) -> Option<f32> {
        let p = &self.landlines.phones[phone];
        if p.state != state::IN_CALL {
            return None;
        }
        let distance = crate::tesla::distance(p.position, self.landline_position(srv, id)?);
        (distance <= AUDIBLE_RANGE).then(|| evaluate(volume_curve(), distance))
    }

    /// LandlineCallManager.ServerReceiveRequestMessage.
    pub(crate) fn landline_report(&mut self, srv: &mut Server, id: u32, phone: Option<NetworkBehaviourRef>) {
        let Some(phone) = self.landlines.find(phone) else {
            return;
        };
        let Some(volume) = self.phone_volume(srv, phone, id) else {
            return;
        };
        if let Some(i) = self.landlines.users.iter().position(|u| u.hub == id) {
            if self.landlines.users[i].phone == phone {
                return;
            }
            self.landlines.users.remove(i);
        }
        let code = volume_code(volume);
        self.landlines.users.push(User { hub: id, phone, code });
        self.send_landline(srv, id, code, None);
    }

    fn send_landline(&self, srv: &mut Server, id: u32, code: i8, to: Option<ConnId>) {
        let Some(player) = self.player_id(id) else {
            return;
        };
        let mut w = NetworkWriter::new();
        w.write_u16(const { message_id(SYNC) });
        crate::state::PlayerId(player).write_to(&mut w).unwrap();
        w.write_i8(code);
        for s in self.sessions.values() {
            if to.is_none_or(|c| c == s.conn) {
                srv.send_bytes(s.conn, w.as_slice(), RELIABLE);
            }
        }
    }

    /// LandlineCallManager.OnPlayerAdded.
    pub(crate) fn sync_landlines(&self, srv: &mut Server, conn: ConnId) {
        for u in &self.landlines.users {
            self.send_landline(srv, u.hub, u.code, Some(conn));
        }
    }

    /// LandlineCallManager.OnPlayerRemoved.
    pub(crate) fn landline_left(&mut self, id: u32) {
        self.landlines.users.retain(|u| u.hub != id);
    }

    /// LandlinePhone.Update and LandlineCallManager.ServerUpdate.
    pub(crate) fn update_landlines(&mut self, srv: &mut Server, dt: f32) {
        let now = srv.local_time();
        for i in 0..self.landlines.phones.len() {
            let p = &mut self.landlines.phones[i];
            match p.state {
                state::DIALING_OUT if !self.landlines.in_call.is_empty() => self.join_call(i, now),
                state::DIALING_OUT if now - p.ringing > MAX_RINGING => {
                    p.cooldown = now;
                    self.set_phone_state(i, state::LINE_BUSY, now);
                }
                state::RINGING if now - p.ringing > MAX_RINGING => self.set_phone_state(i, state::IDLE, now),
                state::LINE_BUSY | state::DISCONNECTED if now - p.cooldown >= DISCONNECT_COOLDOWN => {
                    self.set_phone_state(i, state::IDLE, now)
                }
                state::IN_CALL => {
                    p.hangup -= dt;
                    if p.hangup <= 0. {
                        self.disconnect_phone(i, now);
                    }
                }
                _ => {}
            }
        }
        for i in (0..self.landlines.users.len()).rev() {
            let User { hub, phone, code } = self.landlines.users[i];
            match self.phone_volume(srv, phone, hub) {
                None => {
                    self.landlines.users.remove(i);
                    self.send_landline(srv, hub, i8::MIN, None);
                }
                Some(volume) => {
                    // ServerConfirmUsage.
                    self.landlines.phones[phone].hangup = AUTO_HANGUP;
                    let new = volume_code(volume);
                    if (i32::from(new) - i32::from(code)).abs() >= RESEND_THRESHOLD {
                        self.landlines.users[i].code = new;
                        self.send_landline(srv, hub, new, None);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Lobby;

    fn states(l: &Lobby) -> Vec<i32> {
        l.world.landlines.phones.iter().map(|p| p.state).collect()
    }
    fn stand_at(l: &mut Lobby, id: u32, phone: usize) {
        let p = l.world.landlines.position(phone);
        l.server.identity_mut(id).unwrap().position = p;
    }

    #[tokio::test]
    async fn a_call_connects_users_and_hangs_up_when_they_leave() {
        let mut l = Lobby::new(2, Default::default()).await;
        l.world.generate_layout(&mut l.server, 1);
        let [a, b] = l.players[..] else { unreachable!() };
        l.set_role(a, Role::ClassD);
        l.set_role(b, Role::Scientist);
        let n = l.world.landlines.phones.len();
        assert!(n > 1);
        let (net, component) = l.world.landlines.phones[0].identity();
        stand_at(&mut l, a, 0);
        assert!(l.world.interact_phone(&l.server, a, net, 0));
        let mut expected = vec![state::RINGING; n];
        expected[0] = state::DIALING_OUT;
        assert_eq!(states(&l), expected);
        assert_eq!(l.world.get::<PhoneView>(net, component).unwrap().state, state::DIALING_OUT);
        // Answering a ringing phone pulls the caller into the call.
        l.world.use_phone(1, 0.);
        l.world.update_landlines(&mut l.server, 0.1);
        assert_eq!(states(&l)[..2], [state::IN_CALL; 2]);
        stand_at(&mut l, b, 1);
        l.drain();
        let phones = [0, 1].map(|i| l.world.landlines.reference(i));
        l.world.landline_report(&mut l.server, a, phones[1]);
        assert!(l.world.landlines.users.is_empty());
        l.world.landline_report(&mut l.server, a, phones[0]);
        l.world.landline_report(&mut l.server, b, phones[1]);
        assert!(l.world.landlines.connected(a, b));
        let sync = l.outgoing(a, SYNC);
        assert_eq!(sync.len(), 2);
        assert_eq!(*sync[0].last().unwrap(), 127);
        for _ in 0..10 {
            l.world.update_landlines(&mut l.server, 1.);
        }
        assert_eq!(states(&l)[..2], [state::IN_CALL; 2]);
        // Walking away drops the user, then the phone hangs up on its own
        // and takes the last remaining one with it.
        l.server.identity_mut(b).unwrap().position = [0., 500., 0.];
        l.world.update_landlines(&mut l.server, 1.);
        assert!(!l.world.landlines.connected(a, b));
        assert_eq!(l.outgoing(a, SYNC)[0].last(), Some(&(i8::MIN as u8)));
        for _ in 0..5 {
            l.world.update_landlines(&mut l.server, 1.);
        }
        assert_eq!(states(&l)[..2], [state::DISCONNECTED; 2]);
    }

    /// The whole flow as two clients drive it, from every phone of the map:
    /// CmdServerInteract on both handsets, SelfReportMessage, then speech.
    #[tokio::test]
    async fn every_phone_places_a_call_and_carries_voice() {
        const REPORT: &str = "PlayerRoles.Voice.LandlinePhones.LandlineCallManager+SelfReportMessage";
        const PROXIMITY: u8 = 1;
        let mut l = Lobby::new(2, Default::default()).await;
        l.world.generate_layout(&mut l.server, 1);
        let [a, b] = l.players[..] else { unreachable!() };
        l.set_role(a, Role::ClassD);
        l.set_role(b, Role::Scientist);
        let speaker = l.world.player_id(a).unwrap() as u8;
        let n = l.world.landlines.phones.len();
        for i in 0..n {
            let j = (i + 1) % n;
            // The handset hangs where the room's InteractableCollider is.
            let nearest = l.world.layout.room_at(l.world.landlines.position(i));
            assert!(nearest.is_some(), "phone {i} is outside every room");
            stand_at(&mut l, a, i);
            stand_at(&mut l, b, j);
            let [caller, called] = [i, j].map(|p| l.world.landlines.reference(p).unwrap());
            l.interact(a, caller.net_id, 0);
            assert_eq!((states(&l)[i], states(&l)[j]), (state::DIALING_OUT, state::RINGING), "phone {i}");
            l.interact(b, called.net_id, 0);
            l.world.update_landlines(&mut l.server, 0.02);
            assert_eq!((states(&l)[i], states(&l)[j]), (state::IN_CALL, state::IN_CALL), "phone {i}");
            // Every identity that syncs the component agrees on its state.
            for &(net, component) in &l.world.landlines.phones[i].views {
                assert_eq!(l.world.get::<PhoneView>(net, component).unwrap().state, state::IN_CALL);
            }
            l.drain();
            for (hub, phone) in [(a, caller), (b, called)] {
                let mut body = phone.net_id.to_le_bytes().to_vec();
                body.push(phone.component_index);
                l.receive(hub, REPORT, &body);
            }
            assert_eq!(l.outgoing(b, SYNC).len(), 2);
            crate::voice::tests::audio(&mut l, b);
            let frame = [speaker, PROXIMITY, 2, 0, 0x42, 0x17];
            l.receive(a, crate::voice::MESSAGE, &frame);
            assert_eq!(crate::voice::tests::audio(&mut l, b), [frame], "phone {i}");
            // Alone at the handset, interacting again hangs up both ends.
            l.interact(a, caller.net_id, 0);
            assert_eq!((states(&l)[i], states(&l)[j]), (state::DISCONNECTED, state::DISCONNECTED), "phone {i}");
            l.world.update_landlines(&mut l.server, 0.02);
            assert!(l.world.landlines.users.is_empty());
            l.receive(a, crate::voice::MESSAGE, &frame);
            let near = crate::tesla::distance(l.world.landlines.position(i), l.world.landlines.position(j)) < 36.;
            assert_eq!(crate::voice::tests::audio(&mut l, b).is_empty(), !near, "phone {i}");
            for p in 0..n {
                l.world.set_phone_state(p, state::IDLE, 0.);
            }
        }
    }

    #[test]
    fn clients_get_the_state_and_the_name() {
        let mut view = PhoneView::new("LCZ".into());
        view.state = state::RINGING;
        let written = |initial, dirty| {
            let mut w = NetworkWriter::new();
            view.serialize(&mut w, initial, dirty).unwrap();
            w.as_slice().to_vec()
        };
        let state = state::RINGING.to_le_bytes();
        assert_eq!(written(true, 0), [&state[..], &[4, 0], b"LCZ"].concat());
        assert_eq!(written(false, 1), [&1u64.to_le_bytes()[..], &state].concat());
    }

    #[tokio::test]
    async fn nested_identities_share_one_phone() {
        let mut l = Lobby::new(1, Default::default()).await;
        l.world.generate_layout(&mut l.server, 1);
        let shared: Vec<_> = l.world.landlines.phones.iter().filter(|p| p.views.len() > 1).collect();
        assert_eq!(shared.len(), 1);
        // One TESTROOM phone keeps its plain name on both identities.
        for &(net, component) in &shared[0].views {
            assert_eq!(l.world.get::<PhoneView>(net, component).unwrap().name, "TESTROOM");
        }
    }

    #[test]
    fn volume_falls_with_distance() {
        assert_eq!(volume_code(evaluate(volume_curve(), 0.)), 127);
        assert_eq!(volume_code(evaluate(volume_curve(), 9.)), 0);
        let mid = evaluate(volume_curve(), 4.210_569_4);
        assert!((mid - 0.289_768_6).abs() < 1e-5);
    }
}
