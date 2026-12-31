//! What plugins can do with players.
use super::Access;
use crate::{
    damage::{translations, DamageHandler, KILL},
    roles::{PlayerRoleManager, RoleTypeId as Role},
    round::RoundRestartMessage,
    state::{NicknameSync, PlayerEffectsController, ServerRoles, Text},
    stats::{admin, StatId},
    World,
};
use sl_core::RELIABLE;
use sl_mirror::{rpc::function_hash, NetworkWriter};
use sl_plugin::{
    api::{Elevator, Item, Player, PlayerHost, Room},
    math::{Look, Vec3},
    settings::Setting,
    types::*,
};

const NAMES: usize = 3;
const EFFECTS: usize = 2;
/// Broadcast on the host hub.
const BROADCAST: u8 = 10;
const ADD_BROADCAST: &str = "System.Void Broadcast::TargetAddElement(Mirror.NetworkConnection,System.String,System.UInt16,Broadcast/BroadcastFlags)";
const CLEAR_BROADCASTS: &str = "System.Void Broadcast::TargetClearElements(Mirror.NetworkConnection)";
/// The longest text of a [SyncVar] or an RPC. Mirror's strings end at 65534 bytes.
const LONGEST: usize = 60_000;

/// Cuts a text at a character, so it fits in a message.
pub(crate) fn fit(text: &str) -> &str {
    let mut end = text.len().min(LONGEST);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}
fn owned(text: Option<&str>) -> Text {
    Text(text.map(|t| fit(t).to_owned()))
}
/// A number of a plugin the game can work with.
pub(crate) fn finite(value: f32) -> f32 {
    if value.is_finite() { value } else { 0. }
}
/// A place or a way. Nothing is that far off, and the squares of larger numbers are none.
pub(crate) fn point(v: Vec3) -> [f32; 3] {
    <[f32; 3]>::from(v).map(|v| finite(v).clamp(-1e6, 1e6))
}

impl Access<'_> {
    /// Whether a handle is a player who is still here.
    fn here(&self, p: Player) -> bool {
        self.world.sessions.contains_key(&p.0)
    }
    fn role_of(&self, p: Player) -> Option<&PlayerRoleManager> {
        self.world.current_role(p.0)
    }
    fn names(&self, p: Player) -> Option<&NicknameSync> {
        self.world.get(p.0, NAMES)
    }
    fn stat(&self, p: Player, stat: StatId) -> f32 {
        self.world.stats(p.0).map_or(0., |s| s.cur(stat))
    }
    fn set_stat(&mut self, p: Player, stat: StatId, value: f32) {
        if self.here(p) {
            let now = self.srv.local_time();
            self.world.stats_mut(p.0).set(stat, finite(value).max(0.), now);
        }
    }
    fn hurt(&mut self, p: Player, handler: DamageHandler) {
        if self.here(p) {
            self.world.deal_damage(self.srv, p.0, handler);
        }
    }
    pub(super) fn send_broadcast(&mut self, p: Player, text: &str, seconds: u16, clear: bool) {
        let (Some(host), Some(session)) = (self.world.host, self.world.sessions.get(&p.0)) else { return };
        let conn = Some(session.conn);
        if clear {
            self.srv.send_target_rpc(conn, host, BROADCAST, function_hash(CLEAR_BROADCASTS), &[], RELIABLE);
        }
        if seconds > 0 {
            let mut w = NetworkWriter::new();
            if w.write_string(Some(fit(text))).is_ok() {
                w.write_u16(seconds);
                w.write_u8(0);
                self.srv.send_target_rpc(conn, host, BROADCAST, function_hash(ADD_BROADCAST), w.as_slice(), RELIABLE);
            }
        }
    }
    /// The players a plugin sees: everybody but the host.
    pub(super) fn everyone(&self) -> Vec<Player> {
        let ids = self.world.hub_ids();
        ids.into_iter().filter(|id| self.world.sessions.contains_key(id)).map(Player).collect()
    }
}

impl World {
    /// The name of the group a player has in the Remote Admin config.
    pub(crate) fn group_name(&self, id: u32) -> Option<String> {
        self.sessions.get(&id)?.group.as_ref().map(|(name, _)| name.clone())
    }
}

impl PlayerHost for Access<'_> {
    fn is_online(&mut self, p: Player) -> bool {
        self.here(p)
    }
    fn is_dummy(&mut self, p: Player) -> bool {
        self.world.is_dummy(p.0)
    }
    fn is_verified(&mut self, p: Player) -> bool {
        self.world.sessions.get(&p.0).is_some_and(|s| s.user.is_some() && !s.dummy)
    }
    fn nickname(&mut self, p: Player) -> String {
        self.names(p).map(|n| n.name().to_owned()).unwrap_or_default()
    }
    fn display_name(&mut self, p: Player) -> Option<String> {
        self.names(p)?.display.0.clone().filter(|n| !n.trim().is_empty())
    }
    fn set_display_name(&mut self, p: Player, name: Option<&str>) {
        if self.here(p) {
            self.world.change_display_name(self.srv, p.0, name.map(|n| fit(n).to_owned()));
        }
    }
    fn user_id(&mut self, p: Player) -> String {
        self.world.sessions.get(&p.0).and_then(|s| s.user.clone()).unwrap_or_default()
    }
    fn player_id(&mut self, p: Player) -> i32 {
        self.world.player_id(p.0).unwrap_or_default()
    }
    fn ip_address(&mut self, p: Player) -> String {
        let conn = self.world.sessions.get(&p.0).filter(|s| !s.dummy).map(|s| s.conn);
        conn.and_then(|c| self.srv.connection(c)).map(|c| c.address()).unwrap_or_default()
    }
    fn ping(&mut self, p: Player) -> u32 {
        self.world.sessions.get(&p.0).filter(|s| !s.dummy).map_or(0, |s| self.world.ping(self.srv, s.conn))
    }
    fn do_not_track(&mut self, p: Player) -> bool {
        self.world.sessions.get(&p.0).is_some_and(|s| s.do_not_track)
    }
    fn is_northwood_staff(&mut self, p: Player) -> bool {
        self.world.sessions.get(&p.0).is_some_and(|s| s.staff)
    }

    fn role(&mut self, p: Player) -> Role {
        self.role_of(p).map_or(Role::None, |r| r.role)
    }
    fn life_id(&mut self, p: Player) -> i32 {
        self.role_of(p).map_or(0, |r| r.life as i32)
    }
    fn unit_name(&mut self, p: Player) -> Option<String> {
        let role = self.role_of(p).filter(|r| r.role.team() == Team::FoundationForces)?;
        self.world.unit_name(role.unit)
    }
    fn role_reason(&mut self, p: Player) -> RoleChangeReason {
        self.role_of(p).map_or(RoleChangeReason::None, |r| r.reason)
    }
    fn set_role(&mut self, p: Player, role: Role, reason: RoleChangeReason, flags: SpawnFlags) {
        if self.here(p) {
            // The bits the game does not name stay set, as in RoleSpawnFlags.All.
            let flags = if flags == SpawnFlags::ALL { u8::MAX } else { flags.0 };
            self.world.server_set_role(self.srv, p.0, PlayerRoleManager { role, reason, flags, ..Default::default() });
        }
    }

    fn health(&mut self, p: Player) -> f32 {
        self.stat(p, StatId::Health)
    }
    fn set_health(&mut self, p: Player, value: f32) {
        self.set_stat(p, StatId::Health, value);
    }
    fn max_health(&mut self, p: Player) -> f32 {
        self.world.stats(p.0).map_or(0., |s| s.max(StatId::Health))
    }
    fn set_max_health(&mut self, p: Player, value: f32) {
        if self.here(p) {
            let now = self.srv.local_time();
            self.world.stats_mut(p.0).set_max(StatId::Health, finite(value).max(0.), now);
        }
    }
    fn heal(&mut self, p: Player, amount: f32) {
        if self.here(p) {
            self.world.stats_mut(p.0).heal(finite(amount));
        }
    }
    fn regenerate(&mut self, p: Player, per_second: f32, seconds: f32) {
        if self.here(p) && finite(per_second) > 0. && finite(seconds) > 0. {
            self.world.add_simple_regeneration(p.0, per_second, seconds);
        }
    }
    fn artificial_health(&mut self, p: Player) -> f32 {
        self.stat(p, StatId::Ahp)
    }
    fn max_artificial_health(&mut self, p: Player) -> f32 {
        self.world.stats(p.0).map_or(0., |s| s.max(StatId::Ahp))
    }
    fn add_artificial_health(&mut self, p: Player, amount: f32, limit: f32, decay: f32, efficacy: f32, sustain: f32, persistent: bool) {
        if self.here(p) {
            let [amount, limit, decay, efficacy, sustain] = [amount, limit, decay, efficacy, sustain].map(finite);
            self.world.stats_mut(p.0).add_ahp_process(amount, limit, decay, efficacy.clamp(0., 1.), sustain, persistent);
        }
    }
    fn clear_artificial_health(&mut self, p: Player) {
        if self.here(p) {
            self.world.stats_mut(p.0).kill_all_ahp();
        }
    }
    fn hume_shield(&mut self, p: Player) -> f32 {
        self.stat(p, StatId::HumeShield)
    }
    fn set_hume_shield(&mut self, p: Player, value: f32) {
        if self.here(p) {
            self.world.set_hume(self.srv, p.0, finite(value).max(0.));
        }
    }
    fn max_hume_shield(&mut self, p: Player) -> f32 {
        if self.here(p) { self.world.hume_provider(self.srv, p.0).0.max(0.) } else { 0. }
    }
    fn stamina(&mut self, p: Player) -> f32 {
        self.stat(p, StatId::Stamina)
    }
    fn set_stamina(&mut self, p: Player, value: f32) {
        self.set_stat(p, StatId::Stamina, value.min(1.));
    }

    fn damage(&mut self, p: Player, amount: f32, reason: &str) {
        self.hurt(p, DamageHandler::custom_reason(fit(reason), finite(amount)));
    }
    fn damage_by(&mut self, p: Player, attacker: Player, amount: f32) {
        let attacker = self.world.footprint(attacker.0);
        // LabAPI's Player.Damage does it like this too. 100 ignores the armor.
        let handler = self.world.explosion_damage(p.0, attacker, [0.; 3], finite(amount), 100, 0);
        self.hurt(p, handler);
    }
    fn kill(&mut self, p: Player, reason: &str) {
        let handler = if reason.is_empty() {
            DamageHandler::universal(KILL, translations::UNKNOWN)
        } else {
            DamageHandler::custom_reason(fit(reason), KILL)
        };
        self.hurt(p, handler);
    }
    fn vaporize(&mut self, p: Player) {
        self.hurt(p, DamageHandler::silent());
    }

    fn position(&mut self, p: Player) -> Vec3 {
        self.srv.identity(p.0).map(|i| i.position.into()).unwrap_or_default()
    }
    fn teleport(&mut self, p: Player, position: Vec3) {
        self.world.override_position(self.srv, p.0, position.into());
    }
    fn look(&mut self, p: Player) -> Look {
        let angles = self.world.dummy_angles(p.0);
        // The game counts up as more than zero, and the plugin API as less.
        angles.map(|(pitch, yaw)| Look::new(yaw.rem_euclid(360.), -pitch)).unwrap_or_default()
    }
    fn set_look(&mut self, p: Player, look: Look) {
        self.world.override_fpc_rotation(self.srv, p.0, [-finite(look.pitch), finite(look.yaw)]);
    }
    fn velocity(&mut self, p: Player) -> Vec3 {
        self.world.motor_velocity(p.0).into()
    }
    fn eye_position(&mut self, p: Player) -> Vec3 {
        let eyes = self.world.camera_pose(self.srv, p.0);
        eyes.map_or_else(|| self.position(p), |(at, _)| <[f32; 3]>::from(at).into())
    }
    fn movement(&mut self, p: Player) -> MovementState {
        self.world.motor_state(p.0).and_then(|s| MovementState::from_index(s.into())).unwrap_or_default()
    }
    fn jump(&mut self, p: Player, strength: f32) {
        if self.here(p) && strength.is_finite() {
            self.world.force_fpc_jump(self.srv, p.0, strength, crate::join::FIXED_STEP);
        }
    }
    fn gravity(&mut self, p: Player) -> Vec3 {
        self.world.fpc_gravity(p.0).into()
    }
    fn set_gravity(&mut self, p: Player, gravity: Vec3) {
        if self.here(p) {
            self.world.set_fpc_gravity(self.srv, p.0, point(gravity));
        }
    }
    fn scale(&mut self, p: Player) -> Vec3 {
        self.srv.identity(p.0).map_or(Vec3::ONE, |i| i.scale.into())
    }
    fn set_scale(&mut self, p: Player, scale: Vec3) {
        if self.here(p) {
            self.world.set_fpc_scale(self.srv, p.0, point(scale));
        }
    }
    fn room(&mut self, p: Player) -> Option<Room> {
        self.world.player_room(self.srv, p.0).map(|i| Room(i as u32))
    }
    fn elevator(&mut self, p: Player) -> Option<Elevator> {
        let waypoint = self.role_of(p).filter(|_| self.world.movement.active(p.0))?.point.waypoint;
        self.world.layout.elevator_index(waypoint).map(|i| Elevator(i as u32))
    }

    fn items(&mut self, p: Player) -> Vec<Item> {
        let items = self.world.inventory(p.0).into_iter().flat_map(|i| i.items.iter());
        items.map(|(serial, _)| Item(serial.into())).collect()
    }
    fn held_item(&mut self, p: Player) -> Option<Item> {
        Some(self.world.held_serial(p.0)).filter(|s| *s != 0).map(|s| Item(s.into()))
    }
    fn hold(&mut self, p: Player, item: Option<Item>) {
        let serial = item.map_or(0, |i| i.0 as u16);
        if self.here(p) && (serial == 0 || self.world.inventory(p.0).is_some_and(|i| i.items.get(serial).is_some())) {
            self.world.server_select_item(self.srv, p.0, serial);
        }
    }
    fn give(&mut self, p: Player, serial: u16, kind: ItemType) {
        if self.here(p) && crate::inventory::available(kind, self.world.holiday) {
            self.world.server_add_item_reason(self.srv, p.0, kind, AddReason::AdminCommand, serial);
        }
    }
    fn ammo(&mut self, p: Player, kind: ItemType) -> u16 {
        self.world.inventory(p.0).map_or(0, |i| i.cur_ammo(kind))
    }
    fn set_ammo(&mut self, p: Player, kind: ItemType, amount: u16) {
        if self.here(p) && kind.is_ammo() {
            self.world.server_set_ammo(p.0, kind, amount.into());
        }
    }
    fn add_ammo(&mut self, p: Player, kind: ItemType, amount: u16) {
        if self.here(p) && kind.is_ammo() {
            self.world.server_add_ammo(p.0, kind, amount.into());
        }
    }
    fn drop_ammo(&mut self, p: Player, kind: ItemType, amount: u16) {
        if self.here(p) {
            self.world.server_drop_ammo(self.srv, p.0, kind, amount, false);
        }
    }
    fn give_candy(&mut self, p: Player, candy: Candy) {
        if self.here(p) && candy != Candy::None {
            self.world.try_add_candy(self.srv, p.0, candy as u8);
        }
    }
    fn drop_everything(&mut self, p: Player) {
        if self.here(p) {
            self.world.server_drop_everything(self.srv, p.0);
        }
    }
    fn clear_items(&mut self, p: Player) {
        for item in self.items(p) {
            self.world.server_remove_item(self.srv, p.0, item.0 as u16);
        }
    }
    fn clear_ammo(&mut self, p: Player) {
        for kind in ItemType::all().filter(|k| k.is_ammo()) {
            if self.ammo(p, kind) != 0 {
                self.world.server_set_ammo(p.0, kind, 0);
            }
        }
    }

    fn effect(&mut self, p: Player, effect: Effect) -> u8 {
        self.world.effect(p.0, effect as usize)
    }
    fn effect_time_left(&mut self, p: Player, effect: Effect) -> f32 {
        self.world.get::<PlayerEffectsController>(p.0, EFFECTS).map_or(0., |e| e.time_left(effect as usize))
    }
    fn effects(&mut self, p: Player) -> Vec<(Effect, u8)> {
        let Some(effects) = self.world.get::<PlayerEffectsController>(p.0, EFFECTS) else { return Vec::new() };
        Effect::ALL.iter().zip(&effects.values).filter(|(_, v)| **v != 0).map(|(e, v)| (*e, *v)).collect()
    }
    fn enable_effect(&mut self, p: Player, effect: Effect, intensity: u8, seconds: f32) {
        if self.here(p) {
            let effects = self.world.edit::<PlayerEffectsController>(p.0, EFFECTS, 1);
            effects.timed_state(effect as usize, intensity, finite(seconds).max(0.));
        }
    }
    fn disable_effect(&mut self, p: Player, effect: Effect) {
        if self.here(p) {
            self.world.edit::<PlayerEffectsController>(p.0, EFFECTS, 1).change(effect as usize, 0);
            if effect == Effect::SpawnProtected {
                self.world.deaths.protection.remove(&p.0);
            }
        }
    }
    fn clear_effects(&mut self, p: Player) {
        for (effect, _) in self.effects(p) {
            self.disable_effect(p, effect);
        }
    }

    fn broadcast(&mut self, p: Player, text: &str, seconds: u16, clear_previous: bool) {
        self.send_broadcast(p, text, seconds, clear_previous);
    }
    fn clear_broadcasts(&mut self, p: Player) {
        self.send_broadcast(p, "", 0, true);
    }
    fn hint(&mut self, p: Player, text: &str, seconds: f32) {
        self.world.show_text(self.srv, p.0, fit(text), finite(seconds).max(0.));
    }
    fn console_message(&mut self, p: Player, text: &str, color: &str) {
        self.world.game_console(self.srv, p.0, fit(text), color);
    }
    fn admin_message(&mut self, p: Player, text: &str, success: bool) {
        if let Some(session) = self.world.sessions.get_mut(&p.0) {
            session.channel.ra_response(self.srv, session.conn, success, true, fit(text), "");
        }
    }
    fn hitmarker(&mut self, p: Player, size: f32) {
        self.world.sized_hitmarker(self.srv, p.0, finite(size), true);
    }

    fn kick(&mut self, p: Player, reason: &str) {
        self.ban(p, 0, reason);
    }
    fn ban(&mut self, p: Player, seconds: u64, reason: &str) {
        if self.here(p) {
            let seconds = seconds.min(u32::MAX.into()) as i64;
            if let Err(e) = self.world.ban_player(self.srv, None, p.0, seconds, fit(reason)) {
                tracing::error!("Could not ban {}: {e}", self.world.logged_name(p.0));
            }
        }
    }
    fn disconnect(&mut self, p: Player, reason: &str) {
        if self.world.is_dummy(p.0) {
            self.world.destroy_dummy(self.srv, p.0);
        } else if let Some(session) = self.world.sessions.get(&p.0) {
            self.srv.kick(session.conn, fit(reason));
        }
    }
    fn redirect(&mut self, p: Player, port: u16) {
        if let Some(session) = self.world.sessions.get(&p.0) {
            self.srv.send(session.conn, &RoundRestartMessage::redirect(port, 0.1), RELIABLE);
        }
    }
    fn reconnect(&mut self, p: Player, after_seconds: f32) {
        if let Some(session) = self.world.sessions.get(&p.0) {
            self.srv.send(session.conn, &RoundRestartMessage::reboot(finite(after_seconds)), RELIABLE);
        }
    }
    fn is_muted(&mut self, p: Player) -> bool {
        self.world.sessions.get(&p.0).is_some_and(|s| s.mutes.blocks(false))
    }
    fn is_intercom_muted(&mut self, p: Player) -> bool {
        self.world.sessions.get(&p.0).is_some_and(|s| s.mutes.blocks(true))
    }
    fn set_muted(&mut self, p: Player, muted: bool, lasting: bool) {
        self.mute(p, false, muted, lasting);
    }
    fn set_intercom_muted(&mut self, p: Player, muted: bool, lasting: bool) {
        self.mute(p, true, muted, lasting);
    }
    fn is_speaking(&mut self, p: Player) -> bool {
        let now = self.srv.local_time();
        self.world.sessions.get(&p.0).is_some_and(|s| s.voice.sending(now))
    }
    fn set_global_voice(&mut self, p: Player, enabled: bool) {
        if let Some(session) = self.world.sessions.get_mut(&p.0) {
            session.voice.global = enabled;
        }
    }

    fn is_cuffed(&mut self, p: Player) -> bool {
        self.world.is_disarmed(p.0)
    }
    fn cuffed_by(&mut self, p: Player) -> Option<Player> {
        self.world.disarmed_by(p.0).filter(|by| *by != 0).map(Player)
    }
    fn cuff(&mut self, p: Player, by: Option<Player>) {
        if self.here(p) {
            // The number 0 stands for an admin, whom nobody has to stay close to.
            self.world.set_disarmed(self.srv, p.0, Some(by.map_or(0, |b| b.0)));
        }
    }
    fn uncuff(&mut self, p: Player) {
        if self.world.is_disarmed(p.0) {
            self.world.set_disarmed(self.srv, p.0, None);
        }
    }

    fn god_mode(&mut self, p: Player) -> bool {
        self.world.stats(p.0).is_some_and(|s| s.has_flag(admin::GOD_MODE))
    }
    fn set_god_mode(&mut self, p: Player, enabled: bool) {
        if self.here(p) {
            self.world.stats_mut(p.0).set_flag(admin::GOD_MODE, enabled);
        }
    }
    fn bypass_mode(&mut self, p: Player) -> bool {
        self.world.doors.bypass.contains(&p.0)
    }
    fn set_bypass_mode(&mut self, p: Player, enabled: bool) {
        if self.here(p) {
            if enabled {
                self.world.doors.bypass.insert(p.0);
            } else {
                self.world.doors.bypass.remove(&p.0);
            }
            self.world.stats_mut(p.0).set_flag(admin::BYPASS_MODE, enabled);
        }
    }
    fn can_noclip(&mut self, p: Player) -> bool {
        self.world.movement.permitted.contains(&p.0)
    }
    fn allow_noclip(&mut self, p: Player, allowed: bool) {
        if self.here(p) && allowed != self.can_noclip(p) {
            self.world.permit_noclip(self.srv, p.0, Some(allowed));
        }
    }
    fn is_noclipping(&mut self, p: Player) -> bool {
        self.world.stats(p.0).is_some_and(|s| s.has_flag(admin::NOCLIP))
    }
    fn overwatch(&mut self, p: Player) -> bool {
        self.role(p) == Role::Overwatch
    }
    fn set_overwatch(&mut self, p: Player, enabled: bool) {
        if self.here(p) {
            self.world.set_overwatch(self.srv, p.0, enabled);
        }
    }
    fn can_be_spectated(&mut self, p: Player) -> bool {
        self.world.sessions.get(&p.0).is_some_and(|s| !s.hidden_spectatable)
    }
    fn allow_spectators(&mut self, p: Player, allowed: bool) {
        if self.here(p) {
            self.world.hide_from_spectators(self.srv, p.0, !allowed);
        }
    }
    fn spectating(&mut self, p: Player) -> Option<Player> {
        if !matches!(self.role(p), Role::Spectator | Role::Overwatch) {
            return None;
        }
        self.world.deaths.spectating.get(&p.0).copied().map(Player).filter(|t| self.here(*t))
    }

    fn group(&mut self, p: Player) -> Option<String> {
        self.world.group_name(p.0)
    }
    fn set_group(&mut self, p: Player, name: Option<&str>) {
        let name = name.unwrap_or("-1");
        if self.here(p) && (name == "-1" || self.world.permissions.named(name).is_some()) {
            self.world.change_group(self.srv, p.0, name);
        }
    }
    fn badge(&mut self, p: Player) -> Option<(String, String)> {
        let roles = self.world.get::<ServerRoles>(p.0, 0)?;
        let text = roles.text.0.clone().filter(|t| !t.is_empty())?;
        Some((text, roles.color.0.clone().unwrap_or_default()))
    }
    fn set_badge(&mut self, p: Player, text: &str, color: &str) {
        if self.here(p) {
            let roles = self.world.edit::<ServerRoles>(p.0, 0, 3);
            (roles.text, roles.color) = (owned(Some(text)), owned(Some(color)));
        }
    }
    fn has_admin_permission(&mut self, p: Player, permission: Permission) -> bool {
        self.world.sessions.get(&p.0).is_some_and(|s| s.permissions & (1 << permission as u32) != 0)
    }
    fn has_permission(&mut self, p: Player, permission: &str) -> bool {
        self.here(p) && self.world.plugin_permission(p.0, permission)
    }
    fn custom_info(&mut self, p: Player) -> Option<String> {
        self.names(p)?.custom.0.clone()
    }
    fn set_custom_info(&mut self, p: Player, text: Option<&str>) {
        if self.here(p) {
            self.world.edit::<NicknameSync>(p.0, NAMES, 2).custom = owned(text);
        }
    }
    fn info_area(&mut self, p: Player) -> InfoArea {
        self.names(p).map_or(InfoArea::ALL, |n| InfoArea(n.areas as u32 & InfoArea::ALL.0))
    }
    fn set_info_area(&mut self, p: Player, area: InfoArea) {
        if self.here(p) {
            self.world.edit::<NicknameSync>(p.0, NAMES, 4).areas = area.0 as i32;
        }
    }
    fn set_emotion(&mut self, p: Player, emotion: Emotion) {
        if self.here(p) {
            self.world.set_emotion(self.srv, p.0, emotion as u8);
        }
    }
    fn grant_achievement(&mut self, p: Player, achievement: Achievement) {
        self.world.achieve(self.srv, p.0, achievement);
    }
    fn send_settings(&mut self, p: Player, entries: Vec<Setting>) {
        self.world.send_plugin_settings(self.srv, p.0, entries);
    }
    fn send_raw(&mut self, p: Player, message: u16, payload: &[u8]) {
        if let Some(session) = self.world.sessions.get(&p.0) {
            let bytes = [&message.to_le_bytes(), payload].concat();
            if bytes.len() <= self.srv.max_message_size(RELIABLE) {
                self.srv.send_bytes(session.conn, &bytes, RELIABLE);
            }
        }
    }

    fn dummy_look(&mut self, p: Player, look: Look) {
        if self.world.is_dummy(p.0) {
            self.world.set_dummy_look(p.0, -finite(look.pitch), finite(look.yaw));
        }
    }
    fn dummy_walk(&mut self, p: Player, forward: f32, right: f32) {
        let speed = [finite(right), finite(forward)];
        if self.world.is_dummy(p.0) && speed != [0.; 2] {
            self.world.plugins.walks.insert(p.0, speed);
        } else {
            self.world.plugins.walks.remove(&p.0);
        }
    }
    fn dummy_action(&mut self, p: Player, name: &str) {
        if !self.world.is_dummy(p.0) {
            return;
        }
        let actions = named_actions(self.world.dummy_actions(p.0));
        if let Some((_, act)) = actions.into_iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
            self.world.run_dummy_action(self.srv, p.0, act);
        }
    }
    fn dummy_actions(&mut self, p: Player) -> Vec<String> {
        if !self.world.is_dummy(p.0) {
            return Vec::new();
        }
        named_actions(self.world.dummy_actions(p.0)).into_iter().map(|(name, _)| name).collect()
    }
}
impl Access<'_> {
    fn mute(&mut self, p: Player, intercom: bool, muted: bool, lasting: bool) {
        if self.here(p) {
            if let Err(e) = self.world.set_mute(self.srv, p.0, intercom, muted, lasting) {
                tracing::error!("Could not save a mute: {e}");
            }
        }
    }
}
impl World {
    /// Moves the dummies plugins told to walk.
    pub(super) fn walk_dummies(&mut self, srv: &mut sl_core::Server, dt: f32) {
        if self.plugins.walks.is_empty() {
            return;
        }
        let walks: Vec<_> = self.plugins.walks.iter().map(|(&id, &speed)| (id, speed)).collect();
        for (id, speed) in walks {
            if self.is_dummy(id) {
                self.walk_dummy(srv, id, speed.map(|v| v * dt));
            } else {
                self.plugins.walks.remove(&id);
            }
        }
    }
}
/// The actions with the category in front, as in `Motor/Walk forward 1m`.
fn named_actions<T>(list: Vec<(String, Option<T>)>) -> Vec<(String, T)> {
    let mut category = String::new();
    let mut named = Vec::new();
    for (name, act) in list {
        match act {
            Some(act) => named.push((format!("{category}/{name}"), act)),
            None => category = name,
        }
    }
    named
}
