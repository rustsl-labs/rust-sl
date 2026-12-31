//! What plugins can do with the server, the round and the map.
use super::{
    facility::{raycast, tint},
    items::turn,
    player::{finite, fit, point},
    Access,
};
use crate::{
    cassie::{duration, knows, Announcement, Payload},
    damage::{DamageHandler, Footprint, KILL},
    decontamination::{ACTIVE, DISABLED},
    inventory::pickups::Info,
    round::{NextRoundAction, RoundEvent},
};
use rapier3d::prelude::Vector;
use sl_core::RELIABLE;
use sl_mirror::{message_id, NetworkWriter};
use sl_plugin::{
    api::*,
    events::PluginMessage,
    math::{Color, Quat, Vec3},
    settings::Setting,
    types::*,
};

const AUDIO: &str = "VoiceChat.Networking.AudioMessage";
/// AudioMessageReadersWriters.ReceiveArray.
const LONGEST_FRAME: usize = 512;

impl ServerHost for Access<'_> {
    fn name(&mut self) -> String {
        self.world.server_name(self.srv).unwrap_or_else(|_| self.world.auth.config.server_name.clone())
    }
    fn port(&mut self) -> u16 {
        self.srv.cfg.bind_address.port()
    }
    fn ip_address(&mut self) -> String {
        self.world.public_ip.clone()
    }
    fn max_players(&mut self) -> u32 {
        self.world.auth.config.max_players.max(0) as u32
    }
    fn players(&mut self) -> Vec<Player> {
        self.everyone()
    }
    fn tps(&mut self) -> f32 {
        if self.world.smooth_delta > 0. { 1. / self.world.smooth_delta } else { 0. }
    }
    fn uptime(&mut self) -> f64 {
        self.world.uptime.into()
    }
    fn friendly_fire(&mut self) -> bool {
        self.world.auth.config.friendly_fire
    }
    fn set_friendly_fire(&mut self, enabled: bool) {
        self.world.set_friendly_fire(enabled);
    }
    fn run_command(&mut self, line: &str) {
        if let Some(answer) = self.world.console_command(self.srv, line) {
            tracing::info!("{answer}");
        }
    }
    fn restart(&mut self, now: bool) {
        if now {
            self.world.round.events.push(RoundEvent::Quit { restart: true });
        } else {
            self.world.round.next_round = NextRoundAction::Restart;
        }
    }
    fn shutdown(&mut self) {
        self.world.round.events.push(RoundEvent::Quit { restart: false });
    }
    fn broadcast(&mut self, text: &str, seconds: u16, clear_previous: bool) {
        if clear_previous {
            ServerHost::clear_broadcasts(self);
        }
        self.world.facility_broadcast(self.srv, fit(text), seconds);
    }
    fn clear_broadcasts(&mut self) {
        self.world.clear_broadcasts(self.srv);
    }
    fn admin_chat(&mut self, text: &str) {
        self.world.admin_chat(self.srv, None, fit(text));
    }
    fn bans(&mut self) -> Vec<Ban> {
        let mut all = Vec::new();
        for (kind, list) in [(BanKind::UserId, sl_auth::bans::BanType::UserId), (BanKind::Ip, sl_auth::bans::BanType::Ip)] {
            let entries = self.world.bans().map(|b| b.list(list)).unwrap_or_default();
            all.extend(entries.into_iter().map(|b| Ban {
                kind,
                id: b.id,
                nickname: b.nickname,
                issuer: b.issuer,
                reason: b.reason,
                issued: b.issued,
                expires: b.expires,
            }));
        }
        all
    }
    fn ban_user(&mut self, user_id: &str, seconds: u64, reason: &str) {
        self.ban(BanKind::UserId, user_id, seconds, reason);
    }
    fn ban_address(&mut self, address: &str, seconds: u64, reason: &str) {
        self.ban(BanKind::Ip, address, seconds, reason);
    }
    fn unban(&mut self, kind: BanKind, id: &str) {
        if let Err(e) = self.world.revoke_ban(self.srv, kind, id) {
            tracing::warn!("Could not remove the ban of {id}: {e}");
        }
    }
    fn has_reserved_slot(&mut self, user_id: &str) -> bool {
        self.world.auth.moderation.as_ref().is_some_and(|m| m.reserved_slot(user_id))
    }
    fn is_whitelisted(&mut self, user_id: &str) -> bool {
        self.world.auth.moderation.as_ref().is_some_and(|m| m.whitelisted(user_id))
    }
    fn send_audio(&mut self, controller: u8, frame: &[u8], players: Option<Vec<Player>>) {
        if frame.len() > LONGEST_FRAME {
            return;
        }
        let mut w = NetworkWriter::with_capacity(frame.len() + 5);
        w.write_u16(const { message_id(AUDIO) });
        w.write_u8(controller);
        w.write_u16(frame.len() as u16);
        w.write_bytes(frame);
        for (id, session) in &self.world.sessions {
            if session.user.is_some() && players.as_ref().is_none_or(|p| p.contains(&Player(*id))) {
                self.srv.send_bytes(session.conn, w.as_slice(), RELIABLE);
            }
        }
    }
    fn publish(&mut self, topic: &str, data: &[u8]) {
        self.world.emit(self.srv, &mut PluginMessage { topic: topic.into(), data: data.into() });
    }
    fn next_serial(&mut self) -> u16 {
        self.world.inventory.next_serial()
    }
    fn next_net_id(&mut self) -> u32 {
        self.srv.reserve_net_id()
    }
    /// The loader writes the log, since it knows whose line it is.
    fn log(&mut self, _level: u8, _text: &str) {}
    fn spawn_dummy(&mut self, id: u32, name: &str) {
        self.srv.use_net_id(Some(id));
        self.world.spawn_dummy(self.srv, fit(name));
    }
    fn select(&mut self, text: &str) -> Vec<Player> {
        let everyone = self.everyone();
        if text == "*" {
            return everyone;
        }
        if text.contains('@') && !text.starts_with('@') {
            let user = |p: &Player| self.world.sessions.get(&p.0).and_then(|s| s.user.as_deref()) == Some(text);
            return everyone.into_iter().filter(user).collect();
        }
        self.world.ra_targets(&[text]).0.into_iter().map(Player).collect()
    }
}
impl Access<'_> {
    fn ban(&mut self, kind: BanKind, id: &str, seconds: u64, reason: &str) {
        let seconds = u32::try_from(seconds).unwrap_or(u32::MAX).max(1);
        let names = ("Unknown - offline ban", "Server");
        if let Err(e) = self.world.issue_ban(self.srv, kind, id, names, fit(reason), seconds) {
            tracing::warn!("Could not ban {id}: {e}");
        }
    }
    fn player(&self, player: Option<Player>) -> Option<u32> {
        player.map(|p| p.0).filter(|id| self.world.sessions.contains_key(id))
    }
}

impl RoundHost for Access<'_> {
    fn is_started(&mut self) -> bool {
        self.world.round_in_progress()
    }
    fn is_ended(&mut self) -> bool {
        self.world.round.summary.as_ref().is_some_and(|s| s.is_round_ended)
    }
    fn duration(&mut self) -> f64 {
        self.world.round_length(self.srv)
    }
    fn start(&mut self) {
        if !self.world.round_started() {
            self.world.force_round_start(self.srv);
        }
    }
    fn restart(&mut self) {
        self.world.round.restart_pending = true;
    }
    fn end(&mut self) {
        if self.world.round_in_progress() {
            self.world.force_round_end();
        }
    }
    fn is_locked(&mut self) -> bool {
        self.world.round.round_lock
    }
    fn set_locked(&mut self, locked: bool) {
        self.world.round.round_lock = locked;
        if locked {
            self.world.cancel_round_ending(self.srv);
        }
    }
    fn is_lobby_locked(&mut self) -> bool {
        self.world.round.lobby_lock
    }
    fn set_lobby_locked(&mut self, locked: bool) {
        self.world.round.lobby_lock = locked;
    }
    fn lobby_time(&mut self) -> Option<i16> {
        self.world.round_start_timer().filter(|t| *t >= 0)
    }
    fn count(&mut self) -> i32 {
        self.world.round.uptime_rounds + 1
    }
    fn extra_targets(&mut self) -> i32 {
        self.world.extra_targets()
    }
    fn set_extra_targets(&mut self, targets: i32) {
        self.world.set_extra_targets(targets);
    }
    fn stats(&mut self) -> RoundStats {
        self.world.round.summary.as_ref().map_or_else(Default::default, |s| RoundStats {
            kills: s.kills,
            kills_by_scps: s.killed_by_scps,
            escaped_class_d: s.escaped_class_d,
            escaped_scientists: s.escaped_scientists,
            turned_into_zombies: s.changed_into_zombies,
            surviving_scps: s.surviving_scps,
        })
    }
}

/// The handles of a kind of object that is counted from 0.
fn numbered<T>(count: usize, handle: impl Fn(u32) -> T) -> Vec<T> {
    (0..count as u32).map(handle).collect()
}
fn sorted<T>(ids: impl Iterator<Item = u32>, handle: impl Fn(u32) -> T) -> Vec<T> {
    let mut ids: Vec<u32> = ids.collect();
    ids.sort_unstable();
    ids.into_iter().map(handle).collect()
}

impl MapHost for Access<'_> {
    fn seed(&mut self) -> i32 {
        self.world.seed.unwrap_or_default()
    }
    fn rooms(&mut self) -> Vec<Room> {
        numbered(self.world.layout.room_count(), Room)
    }
    fn doors(&mut self) -> Vec<Door> {
        numbered(self.world.doors.len(), Door)
    }
    fn door(&mut self, name: &str) -> Option<Door> {
        let named = |i: &usize| self.world.doors.name(*i).is_some_and(|n| n.eq_ignore_ascii_case(name));
        (0..self.world.doors.len()).find(named).map(|i| Door(i as u32))
    }
    fn elevators(&mut self) -> Vec<Elevator> {
        numbered(self.world.layout.elevators.len(), Elevator)
    }
    fn generators(&mut self) -> Vec<Generator> {
        numbered(self.world.generator_count(), Generator)
    }
    fn teslas(&mut self) -> Vec<Tesla> {
        numbered(self.world.teslas.gates.len(), Tesla)
    }
    fn lockers(&mut self) -> Vec<Locker> {
        numbered(self.world.inventory.lockers.count(), Locker)
    }
    fn windows(&mut self) -> Vec<Window> {
        numbered(self.world.layout.scene.window_count(), Window)
    }
    fn cameras(&mut self) -> Vec<Camera> {
        self.world.layout.camera_labels().map(|(_, id)| Camera(id.into())).collect()
    }
    fn pickups(&mut self) -> Vec<Pickup> {
        sorted(self.world.inventory.pickups.bodies.keys().copied(), Pickup)
    }
    fn ragdolls(&mut self) -> Vec<Ragdoll> {
        sorted(self.world.deaths.ragdolls.keys().copied(), Ragdoll)
    }
    fn toys(&mut self) -> Vec<Toy> {
        self.world.toy_ids().into_iter().map(Toy).collect()
    }
    fn hazards(&mut self) -> Vec<Hazard> {
        self.world.hazard_ids().into_iter().map(Hazard).collect()
    }
    fn room_at(&mut self, position: Vec3) -> Option<Room> {
        self.room_of(point(position))
    }
    fn raycast(&mut self, from: Vec3, direction: Vec3, distance: f32) -> Option<RayHit> {
        raycast(&self.world.layout.scene, from, direction, distance)
    }
    fn target(&mut self, from: Vec3, direction: Vec3, distance: f32, ignore: Option<Player>) -> Option<(Target, RayHit)> {
        self.world.target(self.srv, from, direction, distance, ignore)
    }
    fn spawn_point(&mut self, role: RoleTypeId) -> Option<(Vec3, f32)> {
        self.world.layout.spawn(role).map(|(position, point)| (position.into(), point.yaw))
    }
    fn black_out(&mut self, zone: Option<FacilityZone>, seconds: f32) {
        for light in 0..self.world.light_count() {
            let room = self.world.light_info(light).1;
            if zone.is_none_or(|z| z as u8 == self.world.layout.room_info(room).0) {
                self.world.flicker_controller(light, finite(seconds));
            }
        }
    }
    fn set_light_color(&mut self, color: Option<Color>) {
        for light in 0..self.world.light_count() {
            self.world.set_light_color(light, tint(color));
        }
    }
    fn explode(&mut self, position: Vec3, kind: ExplosionKind, owner: Option<Player>) {
        let attacker = self.player(owner).map_or_else(Footprint::default, |id| self.world.footprint(id));
        self.world.server_explode(self.srv, Vector::from(point(position)), &attacker, kind as u8);
    }
    fn spawn_tantrum(&mut self, position: Vec3) {
        self.world.spawn_tantrum(self.srv, point(position));
    }
    fn spawn_pickup(&mut self, id: u32, serial: u16, kind: ItemType, position: Vec3, rotation: Quat) {
        let info = Info { kind, serial, weight: self.world.item_weight(serial, kind), flags: 0 };
        self.srv.use_net_id(Some(id));
        self.world.spawn_pickup(self.srv, info, point(position), turn(rotation), |_| {});
    }
    fn spawn_projectile(
        &mut self,
        id: u32,
        serial: u16,
        kind: ItemType,
        position: Vec3,
        velocity: Vec3,
        owner: Option<Player>,
        fuse: Option<f32>,
    ) {
        let owner = self.player(owner);
        let (velocity, fuse) = (Vector::from(point(velocity)), fuse.map(|f| finite(f).max(0.)));
        self.srv.use_net_id(Some(id));
        self.world.throw_projectile(self.srv, (kind, serial), point(position), velocity, owner, fuse);
    }
    fn spawn_ragdoll(&mut self, id: u32, role: RoleTypeId, nickname: &str, position: Vec3, rotation: Quat, reason: &str) {
        let handler = DamageHandler::custom_reason(fit(reason), KILL);
        let pose = (point(position), turn(rotation));
        self.srv.use_net_id(Some(id));
        self.world.spawn_unknown_body(self.srv, role, fit(nickname), &handler, pose);
    }
    fn spawn_toy(&mut self, id: u32, kind: ToyKind, position: Vec3, rotation: Quat, scale: Vec3) {
        self.place(id, kind, position, rotation, scale);
    }
}

impl WarheadHost for Access<'_> {
    fn is_started(&mut self) -> bool {
        self.world.warhead_time_left(self.srv.local_time()).is_some()
    }
    fn is_detonated(&mut self) -> bool {
        self.world.warhead.detonated
    }
    fn time_left(&mut self) -> Option<f32> {
        self.world.warhead_time_left(self.srv.local_time())
    }
    fn set_time_left(&mut self, seconds: f32) {
        self.world.set_warhead_time(self.srv, finite(seconds).max(0.));
    }
    fn start(&mut self) {
        self.world.start_warhead(self.srv, false, false, None);
    }
    fn stop(&mut self) {
        self.world.cancel_warhead(self.srv, None);
    }
    fn detonate(&mut self) {
        // The permission the command wants of players.
        let _ = self.world.ra_warhead(self.srv, &["instant"], u64::MAX);
    }
    fn is_locked(&mut self) -> bool {
        self.world.warhead.locked
    }
    fn set_locked(&mut self, locked: bool) {
        self.world.warhead.locked = locked;
    }
    fn lever(&mut self) -> bool {
        self.world.warhead_switch(false)
    }
    fn set_lever(&mut self, enabled: bool) {
        self.world.set_warhead_switch(false, enabled);
    }
    fn is_unlocked(&mut self) -> bool {
        self.world.warhead_switch(true)
    }
    fn set_unlocked(&mut self, unlocked: bool) {
        self.world.set_warhead_switch(true, unlocked);
    }
    fn cooldown(&mut self) -> f32 {
        self.world.warhead_cooldown(self.srv.local_time())
    }
    fn shake(&mut self) {
        self.world.shake_warhead(self.srv);
    }
}

impl DecontaminationHost for Access<'_> {
    fn state(&mut self) -> DecontaminationState {
        match self.world.decon_status() {
            DISABLED => DecontaminationState::Disabled,
            ACTIVE => DecontaminationState::Decontaminating,
            _ => DecontaminationState::Countdown,
        }
    }
    fn elapsed(&mut self) -> f64 {
        self.world.decon_elapsed().into()
    }
    fn set_enabled(&mut self, enabled: bool) {
        if !enabled {
            self.world.disable_decon(self.srv);
        } else if self.world.decon_status() == DISABLED {
            self.world.override_decon(self.srv, 0);
        }
    }
    fn begin(&mut self) {
        if self.world.decon_status() != ACTIVE {
            self.world.override_decon(self.srv, ACTIVE);
        }
    }
}

impl CassieHost for Access<'_> {
    fn is_speaking(&mut self) -> bool {
        self.world.cassie.current.is_some()
    }
    fn knows(&mut self, word: &str) -> bool {
        knows(&word.to_uppercase())
    }
    fn duration(&mut self, text: &str) -> f32 {
        duration(&Payload::text(fit(text).to_uppercase(), false, false)) as f32
    }
    fn say(&mut self, text: &str, subtitles: Option<&str>, chime: bool) {
        let text = fit(text).to_uppercase();
        let payload = match subtitles {
            // Subtitles of the words themselves, or none at all.
            None => Payload::text(text, true, chime),
            Some("") => Payload::text(text, false, chime),
            Some(own) => Payload::custom(text, Some(fit(own).to_owned()), chime),
        };
        self.world.cassie_queue(Announcement::new(payload, 0., 0.));
    }
    fn clear(&mut self) {
        self.world.cassie_clear(self.srv);
    }
}

impl RespawnHost for Access<'_> {
    fn time_left(&mut self, wave: WaveKind) -> f32 {
        self.world.wave_state(wave as usize).0
    }
    fn set_time_left(&mut self, wave: WaveKind, seconds: f32) {
        self.world.set_wave_time(self.srv, wave as usize, finite(seconds));
    }
    fn tokens(&mut self, wave: WaveKind) -> i32 {
        self.world.wave_state(wave as usize).1
    }
    fn set_tokens(&mut self, wave: WaveKind, tokens: i32) {
        self.world.set_wave_tokens(self.srv, wave as usize, tokens);
    }
    fn influence(&mut self, faction: Faction) -> f32 {
        self.world.influence(faction)
    }
    fn set_influence(&mut self, faction: Faction, influence: f32) {
        let change = finite(influence) - self.world.influence(faction);
        self.world.wave_influence_add(self.srv, faction, change);
    }
    fn spawn(&mut self, wave: WaveKind) {
        self.world.spawn_wave(self.srv, wave as usize);
    }
    fn arrive(&mut self, wave: WaveKind) {
        self.world.call_wave(wave as usize);
    }
}

impl Scp914Host for Access<'_> {
    fn knob(&mut self) -> KnobSetting {
        self.world.knob()
    }
    fn set_knob(&mut self, setting: KnobSetting) {
        self.world.set_knob(self.srv, setting);
    }
    fn is_running(&mut self) -> bool {
        self.world.scp914_running()
    }
    fn activate(&mut self) {
        if !self.world.scp914_running() {
            self.world.activate_scp914(self.srv, None);
        }
    }
    fn position(&mut self) -> Option<Vec3> {
        let machine = self.world.scp914.as_ref()?;
        Some(<[f32; 3]>::from((machine.intake + machine.output) / 2.).into())
    }
}

impl Scp079Host for Access<'_> {
    fn experience(&mut self, p: Player) -> u32 {
        self.world.computer_progress(p.0).map_or(0, |c| c.0)
    }
    fn set_experience(&mut self, p: Player, experience: u32) {
        let total = experience.min(i32::MAX as u32) as i32;
        self.world.experience_command(self.srv, p.0, "setexperience", total);
    }
    fn level(&mut self, p: Player) -> u32 {
        self.world.computer_progress(p.0).map_or(0, |c| c.1)
    }
    fn set_level(&mut self, p: Player, level: u32) {
        self.world.experience_command(self.srv, p.0, "setlevel", level.min(5) as i32);
    }
    fn energy(&mut self, p: Player) -> f32 {
        self.world.computer_energy(p.0).map_or(0., |c| c.0)
    }
    fn set_energy(&mut self, p: Player, energy: f32) {
        self.world.set_computer_energy(p.0, finite(energy));
    }
    fn max_energy(&mut self, p: Player) -> f32 {
        self.world.computer_energy(p.0).map_or(0., |c| c.1)
    }
    fn camera(&mut self, p: Player) -> Option<Camera> {
        self.world.current_camera(p.0).map(|c| Camera(c.into()))
    }
    fn set_camera(&mut self, p: Player, camera: Camera) {
        if let Ok(camera) = u16::try_from(camera.0) {
            self.world.set_computer_camera(self.srv, p.0, camera);
        }
    }
    fn cut_signal(&mut self, p: Player, seconds: f32) {
        self.world.cut_signal(self.srv, p.0, finite(seconds).max(0.));
    }
    fn has_signal(&mut self, p: Player) -> bool {
        !self.world.computer_lost(p.0, self.srv.local_time())
    }
}

impl IntercomHost for Access<'_> {
    fn state(&mut self) -> IntercomState {
        let state = self.world.intercom.component.map(|_| self.world.intercom.state);
        state.and_then(|s| IntercomState::from_index(s.into())).unwrap_or(IntercomState::NotFound)
    }
    fn speaker(&mut self) -> Option<Player> {
        self.world.intercom_speaker().map(Player)
    }
    fn time_left(&mut self) -> f32 {
        match IntercomHost::state(self) {
            IntercomState::InUse | IntercomState::Cooldown | IntercomState::Starting => {
                (self.world.intercom.next - self.srv.local_time()).max(0.) as f32
            }
            _ => 0.,
        }
    }
    fn set_text(&mut self, text: Option<&str>) {
        self.world.set_intercom_text(text.map(|t| fit(t).to_owned()));
    }
    fn reset(&mut self) {
        use crate::voice::icom;
        match IntercomHost::state(self) {
            IntercomState::InUse | IntercomState::Starting => self.world.set_intercom_state(self.srv, icom::COOLDOWN),
            IntercomState::Cooldown => self.world.set_intercom_state(self.srv, icom::READY),
            _ => {}
        }
    }
}

impl SettingsHost for Access<'_> {
    fn define(&mut self, entries: Vec<Setting>) {
        self.world.define_plugin_settings(self.srv, entries);
    }
}
