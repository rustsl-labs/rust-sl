//! VoiceTransceiver and the per-role send/receive rules. Opus stays opaque.
use crate::{
    roles::{RoleTypeId as Role, Team},
    state::PlayerId,
    world::Behaviour,
    World,
};
use sl_core::{Server, RELIABLE, UNRELIABLE};
use sl_mirror::{message_id, NetworkWriter, WireWrite};
use sl_plugin::{api::{Item, Player}, types::IntercomState};
use crate::inventory::pickups::Extra;

pub(crate) const MESSAGE: &str = "VoiceChat.Networking.VoiceMessage";
const PROX: u8 = 1;
const RADIO: u8 = 2;
const SCP: u8 = 3;
const SPECTATOR: u8 = 4;
const SUMMARY: u8 = 5;
const INTERCOM: u8 = 6;
const MIMIC: u8 = 7;
const SCP1576: u8 = 8;
const LOBBY: u8 = 9;
const FLAMINGO: u8 = 10;

/// HumanVoiceModule.FirstProxPlayback.Source.maxDistance.
pub(crate) const PROXIMITY_RANGE: f32 = 22.;
/// SpatializedRadioPlaybackBase.Source.maxDistance, and a step between two packets.
const RADIO_SOUND: f32 = 8.645 + 1.;

/// RadioItem.Ranges: MinuteCostWhenIdle and MinuteCostWhenTalking.
fn radio_cost(range: u8, talking: bool) -> f32 {
    match (range, talking) {
        (0, false) => 1.2,
        (0, true) => 60.,
        (_, false) => 10.,
        (_, true) => 200.,
    }
}

#[derive(Default)]
pub(crate) struct Voice {
    pub global: bool,
    broadcast: bool,
    window: f64,
    count: u8,
    channel: u8,
    until: f64,
    /// Scp939VoiceModule._serverLastIntercomActive.
    last_mimicry: f64,
}
impl Voice {
    pub(crate) fn speaking(&self, now: f64, channel: u8) -> bool {
        self.channel == channel && self.until > now
    }
    #[cfg(test)]
    pub(crate) fn talk(&mut self, until: f64) {
        (self.channel, self.until) = (PROX, until);
    }
    /// Every role has a voice of its own.
    pub(crate) fn begin(&mut self) {
        (self.channel, self.until) = (0, 0.);
    }
    /// VoiceModuleBase.ServerIsSending.
    pub(crate) fn sending(&self, now: f64) -> bool {
        self.until > now && self.channel != 0
    }
    pub(crate) fn broadcasting(&self, now: f64) -> bool {
        self.until > now && (self.broadcast || self.channel == RADIO)
    }
    fn allow(&mut self, now: f64) -> bool {
        if now - self.window >= 0.5 {
            self.count = 0;
            self.window = now;
        }
        if self.count >= 128 {
            return false;
        }
        self.count += 1;
        true
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Radio {
    pub enabled: bool,
    pub range: u8,
    pub battery: f32,
}
impl Default for Radio {
    fn default() -> Self {
        Self {
            enabled: true,
            range: 1,
            battery: 100.,
        }
    }
}
impl Radio {
    fn status(self, id: u32) -> NetworkWriter {
        let mut w = NetworkWriter::new();
        w.write_u16(const { message_id("InventorySystem.Items.Radio.RadioStatusMessage") });
        w.write_i8(if self.enabled { self.range as i8 } else { -1 });
        w.write_u8(self.battery.round_ties_even() as u8);
        w.write_u32(id);
        w
    }
    fn reaches(self, other: Self, a: [f32; 3], b: [f32; 3]) -> bool {
        let (range, vertical) = if self.range.max(other.range) == 0 {
            (175., 0)
        } else {
            (10000., 10)
        };
        self.enabled
            && other.enabled
            && crate::tesla::distance(a, b) <= range
            && ((a[1] - b[1]).abs() * 0.004) as i32 <= vertical
    }
}

// PlayerRoles.Voice.Intercom serialized fields (sharedassets2 395799 and 401900).
pub(crate) const INTERCOM_WAKEUP: f64 = 1.5;
pub(crate) const INTERCOM_SUSTAIN: f64 = 0.8;
const PLAY_CLIP: &str = "System.Void PlayerRoles.Voice.Intercom::RpcPlayClip(System.Boolean)";

/// IntercomState.
pub(crate) mod icom {
    pub const READY: u8 = 0;
    pub const STARTING: u8 = 1;
    pub const IN_USE: u8 = 2;
    pub const COOLDOWN: u8 = 3;
    pub const NAMES: [&str; 5] = ["Ready", "Starting", "InUse", "Cooldown", "NotFound"];
}

/// The Intercom behaviour: `[SyncVar] byte _state` (bit 1) and
/// `[SyncVar] double _nextTime` (bit 2). The World keeps the server-side copy.
#[derive(Default, Copy, Clone)]
pub(crate) struct Intercom {
    pub component: Option<(u32, usize)>,
    /// The IntercomDisplay behaviour on the same object.
    pub display: Option<(u32, usize)>,
    speaker: u32,
    pub(crate) state: u8,
    pub(crate) next: f64,
    /// `_sustain` stopwatch start.
    sustain: f64,
}
impl Behaviour for Intercom {
    fn serialize(&self, w: &mut NetworkWriter, initial: bool, dirty: u64) -> sl_mirror::Result<()> {
        sl_mirror::sync::write_sync_vars(w, initial, 3, dirty, |i, w| {
            if i == 0 {
                w.write_u8(self.state)
            } else {
                w.write_f64(self.next)
            }
            Ok(())
        })
    }
}

/// IntercomDisplay `[SyncVar] string _overrideText` (bit 1).
#[derive(Default, Clone)]
pub(crate) struct IntercomDisplay {
    pub text: Option<String>,
}
impl Behaviour for IntercomDisplay {
    fn serialize(&self, w: &mut NetworkWriter, initial: bool, dirty: u64) -> sl_mirror::Result<()> {
        sl_mirror::sync::write_sync_vars(w, initial, 1, dirty, |_, w| w.write_string(self.text.as_deref()))
    }
}

fn primary(role: Role) -> Option<u8> {
    match role {
        Role::None => Some(LOBBY),
        Role::Spectator | Role::Overwatch => Some(SPECTATOR),
        Role::Flamingo
        | Role::AlphaFlamingo
        | Role::ZombieFlamingo
        | Role::NtfFlamingo
        | Role::ChaosFlamingo => Some(FLAMINGO),
        r if r.team() == Team::Scps => Some(SCP),
        r if r.is_human() => Some(PROX),
        _ => None,
    }
}
impl World {
    pub(crate) fn radio_serial(&self, id: u32) -> Option<u16> {
        self.inventory(id)?
            .items
            .iter()
            .find(|(_, item)| item.kind == crate::inventory::ItemType::Radio)
            .map(|(serial, _)| serial)
    }
    pub(crate) fn send_radio(&self, srv: &mut Server, id: u32) {
        if let Some(radio) = self
            .radio_serial(id)
            .and_then(|serial| self.inventory.radios.get(&serial))
        {
            self.send_to_ready(srv, radio.status(id).as_slice());
        }
    }
    pub(crate) fn radio_command(&mut self, srv: &mut Server, id: u32, cmd: u8) {
        if self.has_block(id, crate::blockers::blocked::ITEM_USAGE) {
            return;
        }
        let Some(serial) = self.radio_serial(id) else {
            return;
        };
        let Some(radio) = self.inventory.radios.get_mut(&serial) else {
            return;
        };
        let (player, item) = (Player(id), Item(serial.into()));
        match cmd {
            0 | 1 => {
                let enabled = cmd == 0;
                if enabled && radio.battery <= 0. {
                    return;
                }
                if allowed!(self, srv, PlayerTogglingRadio { player, item, enabled }) {
                    if let Some(radio) = self.inventory.radios.get_mut(&serial) {
                        radio.enabled = enabled;
                    }
                    tell!(self, srv, PlayerToggledRadio { player, item, enabled });
                }
            }
            2 => {
                let range = radio.range ^ 1;
                if let Some(asked) = ask!(self, srv, PlayerChangingRadioRange { player, item, range }) {
                    let range = asked.range.min(1);
                    if let Some(radio) = self.inventory.radios.get_mut(&serial) {
                        radio.range = range;
                    }
                    tell!(self, srv, PlayerChangedRadioRange { player, item, range });
                }
            }
            _ => return,
        }
        self.send_radio(srv, id);
    }
    pub(crate) fn tick_radio(&mut self, srv: &mut Server, id: u32, dt: f32) {
        let Some(serial) = self.radio_serial(id) else {
            return;
        };
        let Some(radio) = self.inventory.radios.get_mut(&serial).filter(|r| r.enabled) else {
            return;
        };
        let talking = self
            .sessions
            .get(&id)
            .is_some_and(|s| s.voice.speaking(srv.local_time(), RADIO));
        let cost = radio_cost(radio.range, talking);
        let prev = radio.battery.round_ties_even();
        radio.battery = (radio.battery - cost * dt / 120.).max(0.);
        radio.enabled = radio.battery > 0.;
        if !radio.enabled || prev != radio.battery.round_ties_even() {
            self.send_radio(srv, id)
        }
        if talking {
            let mut w = NetworkWriter::new();
            w.write_u16(message_id(
                "VoiceChat.Playbacks.PersonalRadioPlayback+TransmitterPositionMessage",
            ));
            PlayerId(self.player_id(id).unwrap_or_default())
                .write_to(&mut w)
                .unwrap();
            w.write_u8(self.live_role(srv, id).point.waypoint);
            self.send_to_ready(srv, w.as_slice());
        }
    }
    pub(crate) fn sync_radio(&self, srv: &mut Server, id: u32, conn: sl_core::ConnId) {
        if let Some(r) = self
            .radio_serial(id)
            .and_then(|serial| self.inventory.radios.get(&serial))
        {
            srv.send_bytes(conn, r.status(id).as_slice(), RELIABLE);
        }
    }
    pub(crate) fn radio_link(&self, srv: &Server, from: u32, to: u32) -> bool {
        let radio = |id| {
            self.radio_serial(id)
                .and_then(|s| self.inventory.radios.get(&s))
        };
        let (Some(a), Some(b), Some(x), Some(y)) =
            (radio(from), radio(to), srv.identity(from), srv.identity(to))
        else {
            return false;
        };
        a.reaches(*b, x.position, y.position)
    }
    /// SpatializedRadioPlaybackBase.AllInstances: where somebody without a radio can hear what is
    /// said into the radio of `from`, which is near radios in other hands and on the ground.
    fn sounding_radios(&self, srv: &Server, from: u32) -> Vec<[f32; 3]> {
        let own = self.radio_serial(from).and_then(|serial| self.inventory.radios.get(&serial));
        let (Some(own), Some(at)) = (own, srv.identity(from).map(|i| i.position)) else {
            return Vec::new();
        };
        let held = self.hub_ids().into_iter().filter(|&id| id != from).filter_map(|id| {
            let serial = self.held_serial(id);
            let item = self.inventory(id)?.items.get(serial)?;
            let radio = self.inventory.radios.get(&serial).filter(|_| item.kind == crate::inventory::ItemType::Radio)?;
            Some((*radio, srv.identity(id)?.position))
        });
        let dropped = self.inventory.pickups.bodies.iter().filter_map(|(&net, body)| match self.pickup(net)?.extra {
            Extra::Radio(enabled, range) => Some((Radio { enabled, range, battery: 0. }, body.position.into())),
            _ => None,
        });
        held.chain(dropped).filter(|(radio, place)| own.reaches(*radio, at, *place)).map(|r| r.1).collect()
    }
    /// RadioPickup.LateUpdate: a radio on the ground uses its battery up.
    pub(crate) fn drain_dropped_radios(&mut self, dt: f32) {
        let time = &mut self.inventory.pickups.radio_time;
        *time += dt;
        if *time < 1. {
            return;
        }
        let seconds = std::mem::take(time);
        let nets: Vec<u32> = self.inventory.pickups.bodies.keys().copied().collect();
        for net in nets {
            let Some(Extra::Radio(true, range)) = self.pickup(net).map(|p| p.extra) else { continue };
            let Some(body) = self.inventory.pickups.bodies.get_mut(&net) else { continue };
            body.radio_battery = (body.radio_battery - seconds * radio_cost(range, false) / 60.).max(0.);
            if body.radio_battery <= 0. {
                self.set_pickup_extra(net, Extra::Radio(false, range));
            }
        }
    }
    /// Intercom.CheckRange: FPC roles within `_range` of the intercom.
    fn intercom_range(&self, srv: &Server, id: u32) -> bool {
        self.movement.active(id)
            && srv
                .identity(id)
                .is_some_and(|p| self.layout.intercom_in_range(p.position))
    }

    /// Intercom.CheckPlayer.
    fn intercom_check(&self, srv: &Server, id: u32, now: f64) -> bool {
        let Some(session) = self.sessions.get(&id) else {
            return false;
        };
        let Some(role) = self.current_role(id) else {
            return false;
        };
        // IIntercomVoiceModule.WantsToUseIntercom.
        let sending = session.voice.until > now;
        let wants = match role.role {
            r if r.is_human() => sending,
            // Scp939VoiceModule: mimicry within the last 3 seconds.
            Role::Scp939 => now - session.voice.last_mimicry < 3.,
            Role::Scp953 => sending && self.fox_disguised(id) && session.voice.channel == PROX,
            _ => false,
        };
        self.intercom_range(srv, id) && wants && !session.mutes.blocks(true)
    }

    /// The `Intercom.State` setter.
    pub(crate) fn set_intercom_state(&mut self, srv: &mut Server, state: u8) {
        let mut ic = self.intercom;
        let Some((net, index)) = ic.component else {
            return;
        };
        let now = srv.local_time();
        let clip = |srv: &mut Server, start: bool| {
            srv.send_rpc(net, index as u8, sl_mirror::rpc::function_hash(PLAY_CLIP), &[u8::from(start)], RELIABLE, true);
        };
        match state {
            icom::IN_USE => ic.next = now + f64::from(self.auth.config.intercom_max_speech_time),
            icom::STARTING => {
                ic.next = now + INTERCOM_WAKEUP;
                self.achieve(srv, ic.speaker, crate::achievements::Name::IsThisThingOn);
                clip(srv, true);
            }
            icom::COOLDOWN => {
                clip(srv, false);
                ic.next = if ic.speaker != 0 && self.doors.bypass.contains(&ic.speaker) {
                    0.
                } else {
                    now + f64::from(self.auth.config.intercom_cooldown)
                };
            }
            _ => {}
        }
        ic.state = state;
        let old = self.intercom;
        let dirty = u64::from(old.state != ic.state) | (u64::from(old.next != ic.next) << 1);
        if dirty != 0 {
            *self.edit::<Intercom>(net, index, dirty) = ic;
        }
        self.intercom = ic;
        if old.state != ic.state {
            let player = Some(ic.speaker).filter(|id| self.sessions.contains_key(id)).map(Player);
            let state = IntercomState::from_index(ic.state.into()).unwrap_or_default();
            tell!(self, srv, PlayerUsedIntercom { player, state });
        }
    }

    /// Who speaks, or is about to.
    pub(crate) fn intercom_speaker(&self) -> Option<u32> {
        let busy = matches!(self.intercom.state, icom::STARTING | icom::IN_USE);
        Some(self.intercom.speaker).filter(|id| busy && self.sessions.contains_key(id))
    }
    /// IntercomDisplay.Network_overrideText. False without a display.
    pub(crate) fn set_intercom_text(&mut self, text: Option<String>) -> bool {
        let Some((net, index)) = self.intercom.display else { return false };
        if self.get::<IntercomDisplay>(net, index).is_some_and(|d| d.text != text) {
            self.edit::<IntercomDisplay>(net, index, 1).text = text;
        }
        true
    }

    /// Intercom.Update on the server.
    pub(crate) fn tick_intercom(&mut self, srv: &mut Server) {
        if self.intercom.component.is_none() {
            return;
        }
        let now = srv.local_time();
        let ic = self.intercom;
        match ic.state {
            icom::READY => {
                // ReferenceHub.AllHubs.TryGetFirst(_checkPlayer).
                for id in self.hub_ids() {
                    if self.intercom_check(srv, id, now)
                        && allowed!(self, srv, PlayerUsingIntercom { player: Player(id), state: IntercomState::Starting })
                    {
                        self.intercom.speaker = id;
                        self.set_intercom_state(srv, icom::STARTING);
                        break;
                    }
                }
            }
            icom::STARTING if ic.next <= now => {
                self.intercom.sustain = now;
                self.set_intercom_state(srv, icom::IN_USE);
            }
            icom::IN_USE => {
                let active = if ic.speaker != 0 && self.intercom_check(srv, ic.speaker, now) {
                    self.intercom.sustain = now;
                    true
                } else {
                    now - ic.sustain < INTERCOM_SUSTAIN
                };
                if !active || (ic.next <= now && ic.next != 0.) {
                    self.set_intercom_state(srv, icom::COOLDOWN);
                }
            }
            icom::COOLDOWN if ic.next <= now => self.set_intercom_state(srv, icom::READY),
            _ => {}
        }
    }

    /// Intercom.CheckPerms for a voice packet (admin override included).
    fn intercom_perms(&self, srv: &Server, id: u32, channel: u8) -> bool {
        let Some(s) = self.sessions.get(&id) else {
            return false;
        };
        if self.intercom.component.is_none() || s.mutes.blocks(true) {
            return false;
        }
        if s.voice.global {
            return true;
        }
        // `_ignoredChannels`: ScpChat and RoundSummary.
        self.intercom.state == icom::IN_USE
            && self.intercom_range(srv, id)
            && self.intercom.speaker == id
            && !matches!(channel, SCP | 8)
    }

    /// IntercomResetCommand, IntercomTimeoutCommand and IntercomTextCommand.
    pub(crate) fn intercom_command(&mut self, srv: &mut Server, canonical: &str, args: &[&str]) -> Result<String, String> {
        let state = if self.intercom.component.is_some() { self.intercom.state } else { 4 };
        match canonical {
            "intercom-reset" => {
                if state != icom::COOLDOWN {
                    return Err(format!(
                        "Intercom is not currently on cooldown. Current state: {}",
                        icom::NAMES[usize::from(state).min(4)]
                    ));
                }
                self.set_intercom_state(srv, icom::READY);
                Ok("Done! Intercom cooldown reset.".into())
            }
            "intercom-timeout" => {
                self.set_intercom_state(srv, icom::COOLDOWN);
                Ok("Done! Intercom speaker timed out.".into())
            }
            _ => {
                let text = (!args.is_empty()).then(|| args.join(" ").trim().to_owned());
                if !self.set_intercom_text(text.clone()) {
                    return Err(if text.is_some() {
                        "Intercom text override failed. Display not found."
                    } else {
                        "Intercom text reset failed. Display not found."
                    }
                    .into());
                }
                Ok(match text {
                    Some(t) => format!("Set intercom text to: {t}"),
                    None => "Reset intercom text.".into(),
                })
            }
        }
    }

    fn voice_send(&self, id: u32, channel: u8, now: f64) -> bool {
        let Some(role) = self.current_role(id) else {
            return false;
        };
        if primary(role.role) == Some(channel) {
            return true;
        }
        match (role.role, channel) {
            (Role::Scp939, MIMIC) => true,
            // HumanVoiceModule.ValidateSend never refuses SCP-1576 (it falls
            // back to Proximity) and the channel itself is relayed unchanged.
            (r, SCP1576) if r.is_human() => true,
            (Role::Scp3114, PROX) => role.disguise.is_some(),
            (Role::Scp953, PROX) => self.fox_disguised(id),
            (Role::Scp079, PROX) => self.computers.get(&id).is_some_and(|pc| !pc.lost(now)),
            (r, RADIO) if r.is_human() => self
                .radio_serial(id)
                .and_then(|s| self.inventory.radios.get(&s))
                .is_some_and(|r| r.enabled),
            _ => false,
        }
    }
    fn voice_receive(
        &mut self,
        srv: &Server,
        from: u32,
        to: u32,
        channel: u8,
        global: bool,
    ) -> Option<u8> {
        if from == to {
            return None;
        }
        let session = self.sessions.get(&to)?;
        let role = self.current_role(to)?.role;
        let primary = primary(role)?;
        let flags = session.settings.group_mute;
        let overwatch = session.settings.overwatch;
        if session.user.is_none() || (primary == LOBBY && flags & 4 != 0) {
            return None;
        }
        let human = role.is_human();
        let mut resolved = if role == Role::Overwatch && matches!(channel, SCP | LOBBY | SCP1576) {
            channel
        } else if channel == LOBBY && primary == SPECTATOR && self.round.summary.is_none() {
            SPECTATOR
        } else if channel == SCP1576 && primary == SPECTATOR {
            // SpectatorVoiceModule skips the standard checks for SCP-1576.
            SCP1576
        } else if self
            .round
            .summary
            .as_ref()
            .is_some_and(|r| r.is_round_ended)
            && channel != MIMIC
            && flags & 8 == 0
        {
            SUMMARY
        } else if global {
            INTERCOM
        } else if human && channel == SPECTATOR {
            // HumanVoiceModule: spectators reach validated SCP-1576 receivers.
            if self.inventory.scp1576.receivers.contains(&to) {
                SCP1576
            } else {
                return None;
            }
        } else if human && channel == SCP1576 {
            // Heard nearby as proximity chat; the range check follows.
            PROX
        } else if channel == primary || matches!(channel, PROX | RADIO | MIMIC) {
            channel
        } else {
            return None;
        };
        if matches!(primary, LOBBY | SPECTATOR) {
            // OverwatchVoiceModule passes SCP-1576 without the spectator mute flags.
            let muted_alive = matches!(resolved, PROX | RADIO | MIMIC | INTERCOM)
                || (resolved == SCP1576 && role != Role::Overwatch);
            if (resolved == SPECTATOR && flags & 1 != 0) || (muted_alive && flags & 2 != 0) {
                return None;
            }
            if role == Role::Overwatch {
                let (spatial, disabled, _, _) = overwatch.unwrap_or((true, 1 << SCP, false, false));
                if disabled & (1 << resolved) != 0 {
                    return None;
                }
                if !spatial && matches!(resolved, PROX | RADIO | MIMIC) {
                    resolved = SUMMARY;
                }
            }
        } else if matches!(resolved, PROX | RADIO) {
            let nearby = if role == Role::Scp079 {
                crate::tesla::distance(self.camera_position(to)?, srv.identity(from)?.position)
                    <= 110.
            } else if let Some(camera) = self.camera_position(from) {
                crate::tesla::distance(camera, srv.identity(to)?.position) <= 110.
            } else {
                self.validate_visibility(srv, to, from).0
            };
            // Radio playback also mixes local speech. Keep that path for nearby non-owners.
            // LandlineCallManager.GetConnectionBetweenPlayers opens proximity
            // chat between the users of connected phones.
            // Everybody hears a radio that is near enough.
            let radio = || {
                let ear = self.camera_position(to).or_else(|| srv.identity(to).map(|i| i.position));
                self.radio_link(srv, from, to)
                    || ear.is_some_and(|ear| self.radio_sounds.iter().any(|&at| crate::tesla::distance(ear, at) <= RADIO_SOUND))
            };
            if !nearby && !self.landlines.connected(from, to) && !(resolved == RADIO && radio()) {
                return None;
            }
        }
        Some(resolved)
    }
    pub(crate) fn relay_voice(
        &mut self,
        srv: &mut Server,
        id: u32,
        speaker: u32,
        channel: u8,
        data: &[u8],
    ) {
        let now = srv.local_time();
        if speaker == 0
            || self.player_id(id) != Some(speaker as i32)
            || data.is_empty()
            || !self.voice_send(id, channel, now)
        {
            return;
        }
        let s = self.sessions.get_mut(&id).unwrap();
        if s.user.is_none() || s.mutes.blocks(false) || !s.voice.allow(now) {
            return;
        }
        if !allowed!(self, srv, PlayerSendingVoice { player: Player(id) }) {
            return;
        }
        let s = self.sessions.get_mut(&id).unwrap();
        s.voice.until = now + 0.1;
        s.voice.channel = channel;
        if channel == MIMIC {
            s.voice.last_mimicry = now;
        }
        let global = self.intercom_perms(srv, id, channel);
        let s = self.sessions.get_mut(&id).unwrap();
        s.voice.broadcast = global;
        self.radio_sounds = if channel == RADIO { self.sounding_radios(srv, id) } else { Vec::new() };
        let mut w = NetworkWriter::new();
        let mut previous = 0;
        for to in self.hub_ids() {
            let Some(resolved) = self.voice_receive(srv, id, to, channel, global) else {
                continue;
            };
            if !allowed!(self, srv, PlayerReceivingVoice { player: Player(to), sender: Player(id) }) {
                continue;
            }
            if resolved != previous {
                w.reset();
                w.write_u16(const { message_id(MESSAGE) });
                PlayerId(speaker as i32).write_to(&mut w).unwrap();
                w.write_u8(resolved);
                w.write_u16(data.len() as u16);
                w.write_bytes(data);
                previous = resolved;
            }
            if resolved == RADIO {
                self.achievements_radio(srv, id, to);
            }
            srv.send_bytes(self.sessions[&to].conn, w.as_slice(), UNRELIABLE);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{test_support::Lobby, Game};
    pub(crate) fn audio(l: &mut Lobby, id: u32) -> Vec<Vec<u8>> {
        let conn = l.conn(id);
        let mut frames = vec![];
        while let Some(bytes) = l.server.pop_outgoing(conn, UNRELIABLE) {
            let mut b = sl_mirror::Unbatcher::new();
            b.add_batch(&bytes).unwrap();
            while let Some((frame, _)) = b.get_next_message().unwrap() {
                if frame.starts_with(&message_id(MESSAGE).to_le_bytes()) {
                    frames.push(frame[2..].to_vec())
                }
            }
        }
        frames
    }
    #[test]
    fn rate_limit_and_multibyte_voice_header() {
        let mut voice = Voice::default();
        for _ in 0..128 {
            assert!(voice.allow(0.1));
        }
        assert!(!voice.allow(0.49));
        assert!(voice.allow(0.5));
        let mut r = sl_mirror::NetworkReader::new(&[255, 45, 1, 1, 0, 42]);
        let crate::incoming::Incoming::Voice {
            speaker,
            channel,
            data,
        } = crate::incoming::read(message_id(MESSAGE), &mut r).unwrap()
        else {
            unreachable!()
        };
        assert_eq!((speaker, channel, data), (300, 1, &[42u8][..]));
        let mut r = sl_mirror::NetworkReader::new(&[1, 1, 1, 2]);
        assert!(crate::incoming::read(message_id(MESSAGE), &mut r).is_err());
    }
    #[tokio::test]
    async fn voice_wire_ownership_channels_and_mutes() {
        let mut l = Lobby::new(3, Default::default()).await;
        let [a, b, c] = l.players[..] else {
            unreachable!()
        };
        l.set_role(a, Role::ClassD);
        l.set_role(b, Role::Scientist);
        l.set_role(c, Role::Spectator);
        let player = l.world.player_id(a).unwrap() as u8;
        let frame = [player, PROX, 3, 0, 0x42, 0, 0xff];
        let conn = l.conn(a);
        l.world
            .on_message(
                &mut l.server,
                conn,
                message_id(MESSAGE),
                &mut sl_mirror::NetworkReader::new(&frame),
            )
            .unwrap();
        assert_eq!(audio(&mut l, b), [frame]);
        assert_eq!(audio(&mut l, c), [frame]);
        assert!(audio(&mut l, a).is_empty());
        for (speaker, ch) in [
            (player + 1, PROX),
            (player, SCP),
            (player, INTERCOM),
            (player, RADIO),
        ] {
            l.world
                .relay_voice(&mut l.server, a, speaker.into(), ch, &[1]);
        }
        assert!(audio(&mut l, b).is_empty());
        // Intercom.CheckPerms needs the intercom singleton.
        l.world.intercom.component = Some((0, 0));
        l.world.sessions.get_mut(&a).unwrap().voice.global = true;
        l.world.sessions.get_mut(&c).unwrap().settings.group_mute = 2;
        l.world
            .relay_voice(&mut l.server, a, player.into(), PROX, &[7]);
        assert_eq!(audio(&mut l, b), [vec![player, INTERCOM, 1, 0, 7]]);
        assert!(audio(&mut l, c).is_empty());
        l.world.sessions.get_mut(&a).unwrap().mutes.0 = 1;
        l.world
            .relay_voice(&mut l.server, a, player.into(), PROX, &[7]);
        assert!(audio(&mut l, b).is_empty());
    }
    #[tokio::test]
    async fn team_and_radio_range() {
        let mut l = Lobby::new(3, Default::default()).await;
        let [a, b, c] = l.players[..] else {
            unreachable!()
        };
        l.set_role(a, Role::Scp939);
        l.set_role(b, Role::Scp049);
        l.set_role(c, Role::Scientist);
        let player = l.world.player_id(a).unwrap() as u32;
        l.world.relay_voice(&mut l.server, a, player, SCP, &[42]);
        assert_eq!(audio(&mut l, b)[0][1], SCP);
        assert!(audio(&mut l, c).is_empty());
        l.world.relay_voice(&mut l.server, a, player, MIMIC, &[42]);
        assert_eq!(audio(&mut l, c)[0][1], MIMIC);
        audio(&mut l, b);
        for n in [a, b] {
            l.set_role(n, Role::NtfPrivate);
            if l.world.radio_serial(n).is_none() {
                l.world
                    .server_add_item(&mut l.server, n, crate::inventory::ItemType::Radio);
            }
        }
        l.server.identity_mut(b).unwrap().position[0] += 200.;
        l.world.relay_voice(&mut l.server, a, player, RADIO, &[42]);
        assert_eq!(audio(&mut l, b)[0][1], RADIO);
        for n in [a, b] {
            l.world.radio_command(&mut l.server, n, 2);
        }
        l.world.relay_voice(&mut l.server, a, player, RADIO, &[42]);
        assert!(audio(&mut l, b).is_empty());
        l.world.radio_command(&mut l.server, a, 1);
        assert!(!l.world.voice_send(a, RADIO, l.server.local_time()));
    }

    #[tokio::test]
    async fn radios_in_other_hands_and_on_the_ground_can_be_heard() {
        use crate::inventory::ItemType;
        let mut l = Lobby::new(3, Default::default()).await;
        let [a, b, c] = l.players[..] else {
            unreachable!()
        };
        let mut radio = 0;
        for id in [a, b, c] {
            l.set_role(id, Role::ClassD);
        }
        for id in [a, b] {
            radio = l.world.server_add_item(&mut l.server, id, ItemType::Radio).unwrap();
        }
        // The two with a radio are far apart, and the third stands next to the second.
        let far = l.server.identity(a).unwrap().position;
        for (id, off) in [(b, 100.), (c, 103.)] {
            l.server.identity_mut(id).unwrap().position = [far[0] + off, far[1], far[2]];
        }
        let player = l.world.player_id(a).unwrap() as u32;
        let say = |l: &mut Lobby| {
            l.world.relay_voice(&mut l.server, a, player, RADIO, &[42]);
            [b, c].map(|id| audio(l, id).first().map(|m| m[1]))
        };
        // In a pocket it is only heard by its owner.
        assert_eq!(say(&mut l), [Some(RADIO), None]);
        l.world.server_select_item(&mut l.server, b, radio);
        assert_eq!(say(&mut l), [Some(RADIO), Some(RADIO)]);
        l.server.identity_mut(c).unwrap().position[0] += 10.;
        assert_eq!(say(&mut l), [Some(RADIO), None]);
        l.server.identity_mut(c).unwrap().position[0] -= 10.;
        // On the ground it goes on, until the battery is empty.
        let net = l.world.server_drop_item(&mut l.server, b, radio).unwrap();
        assert_eq!(say(&mut l), [Some(RADIO), Some(RADIO)]);
        let before = l.world.inventory.pickups.bodies[&net].radio_battery;
        l.world.drain_dropped_radios(60.);
        let used = before - l.world.inventory.pickups.bodies[&net].radio_battery;
        // A radio starts with the longer range.
        assert!((used - 10.).abs() < 1e-3, "{used}");
        l.world.inventory.pickups.bodies.get_mut(&net).unwrap().radio_battery = 0.5;
        l.world.drain_dropped_radios(60.);
        assert_eq!(say(&mut l), [None, None]);
    }

    #[test]
    fn intercom_sync_vars_match_the_weaver() {
        assert_eq!(sl_mirror::rpc::function_hash(PLAY_CLIP), -1505159510i32 as u16);
        let ic = Intercom { state: icom::IN_USE, next: 2., ..Default::default() };
        let mut w = NetworkWriter::new();
        ic.serialize(&mut w, true, 0).unwrap();
        assert_eq!(w.as_slice(), &[2, 0, 0, 0, 0, 0, 0, 0, 64]);
        let mut d = NetworkWriter::new();
        ic.serialize(&mut d, false, 2).unwrap();
        assert_eq!(d.as_slice(), &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 64]);
        let display = IntercomDisplay { text: None };
        let mut w = NetworkWriter::new();
        display.serialize(&mut w, true, 0).unwrap();
        assert_eq!(w.as_slice(), &[0, 0]);
    }

    #[tokio::test]
    async fn intercom_state_machine_and_remote_admin() {
        let mut l = Lobby::new(2, Default::default()).await;
        let [a, b] = l.players[..] else { unreachable!() };
        l.world.generate_layout(&mut l.server, 1);
        l.set_role(a, Role::ClassD);
        l.set_role(b, Role::Scientist);
        let spot = l.world.layout.intercom_position().unwrap();
        l.server.identity_mut(a).unwrap().position = spot;
        let (w, srv) = (&mut l.world, &mut l.server);
        let now = srv.local_time();
        w.tick_intercom(srv);
        assert_eq!(w.intercom.state, icom::READY);
        w.sessions.get_mut(&a).unwrap().voice.until = now + 10.;
        w.tick_intercom(srv);
        assert_eq!(w.intercom.state, icom::STARTING);
        assert_eq!(w.intercom.speaker, a);
        w.intercom.next = 0.;
        w.tick_intercom(srv);
        assert_eq!(w.intercom.state, icom::IN_USE);
        assert!(w.intercom.next > now + 19.);
        assert!(w.intercom_perms(srv, a, PROX));
        assert!(!w.intercom_perms(srv, a, SCP));
        assert!(!w.intercom_perms(srv, b, PROX));
        // Bypass does not shorten the speech, only skips the cooldown.
        w.doors.bypass.insert(a);
        w.sessions.get_mut(&a).unwrap().voice.until = 0.;
        w.intercom.sustain = now - 1.;
        w.tick_intercom(srv);
        assert_eq!(w.intercom.state, icom::COOLDOWN);
        assert_eq!(w.intercom.next, 0.);
        w.doors.bypass.remove(&a);
        w.tick_intercom(srv);
        assert_eq!(w.intercom.state, icom::READY);
        let cmd = |w: &mut World, srv: &mut Server, c: &str, args: &[&str]| {
            w.player_command(srv, crate::round::CommandSender::Console, c, args).unwrap()
        };
        assert_eq!(
            cmd(w, srv, "ir", &[]),
            (false, "Intercom is not currently on cooldown. Current state: Ready".into())
        );
        assert_eq!(cmd(w, srv, "it", &[]), (true, "Done! Intercom speaker timed out.".into()));
        assert_eq!(w.intercom.state, icom::COOLDOWN);
        assert!(w.intercom.next > now + 100.);
        assert_eq!(cmd(w, srv, "intercom-reset", &[]), (true, "Done! Intercom cooldown reset.".into()));
        assert_eq!(w.intercom.state, icom::READY);
        assert_eq!(
            cmd(w, srv, "icomtxt", &["Hello", "there "]),
            (true, "Set intercom text to: Hello there".into())
        );
        let (net, c) = w.intercom.display.unwrap();
        assert_eq!(w.get::<IntercomDisplay>(net, c).unwrap().text.as_deref(), Some("Hello there"));
        assert_eq!(cmd(w, srv, "intercomtext", &[]), (true, "Reset intercom text.".into()));
        assert_eq!(w.get::<IntercomDisplay>(net, c).unwrap().text, None);
    }
}
