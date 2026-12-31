//! FriendlyFireHandler and its four detectors.
use crate::HashMap;
use crate::{
    damage::{DamageHandler, Footprint, Kind},
    roles::RoleTypeId as Role,
    World,
};
use sl_config::{FriendlyFireAction as Action, FriendlyFireDetector as Config};
use sl_core::Server;

/// PlayerPermissions.FriendlyFireDetectorImmunity.
const IMMUNITY: u64 = 1 << 27;
const NAMES: [&str; 4] = ["Round", "Life", "Window", "Respawn"];
const WINDOW: usize = 2;
const RESPAWN: usize = 3;
/// OnAnyDied and OnAnyDamaged stop at the first detector that acts.
const ORDER: [usize; 4] = [RESPAWN, WINDOW, 1, 0];

#[derive(Clone, Copy, Default)]
struct Detector {
    kills: u32,
    damage: f32,
    triggered: bool,
    last_reset: f32,
}
/// What a Footprint keeps of a hub for a later ban.
pub(crate) struct Known {
    pub(crate) user: Option<String>,
    pub(crate) address: String,
    pub(crate) bypass: bool,
}
#[derive(Default)]
pub(crate) struct FriendlyFire {
    /// FriendlyFireConfig.PauseDetector.
    pub(crate) paused: bool,
    detectors: HashMap<u32, [Detector; 4]>,
    departed: HashMap<u32, Known>,
}

impl World {
    fn ff_config(&self, detector: usize) -> &Config {
        let c = &self.auth.config;
        [&c.ff_detector_round, &c.ff_detector_life, &c.ff_detector_window, &c.ff_detector_spawn][detector]
    }

    /// The hub's FriendlyFireHandler is created with it.
    pub(crate) fn ff_joined(&mut self, id: u32) {
        let fresh = Detector { last_reset: self.uptime, ..Default::default() };
        self.friendly_fire.detectors.insert(id, [fresh; 4]);
    }
    pub(crate) fn ff_left(&mut self, c: &sl_core::Connection, id: u32) {
        self.friendly_fire.detectors.remove(&id);
        if let Some(s) = self.sessions.get(&id) {
            let known = Known { user: s.user.clone(), address: c.address(), bypass: s.bypass_bans };
            self.friendly_fire.departed.insert(id, known);
        }
    }

    /// FriendlyFireHandler.IsFriendlyFire.
    fn is_friendly_fire(&self, victim: u32, handler: &DamageHandler) -> bool {
        // AttackerDamageHandler.IgnoreFriendlyFireDetector.
        let ignored = handler.force_full_friendly_fire || matches!(handler.kind, Kind::Marshmallow | Kind::Scp018 { .. });
        if self.friendly_fire.paused || !handler.kind.has_attacker() || ignored || handler.attacker.role == Role::None {
            return false;
        }
        let Some(role) = self.current_role(victim).map(|r| r.role) else {
            return false;
        };
        let attacker = &handler.attacker;
        if role.team().faction() != attacker.role.team().faction() {
            return false;
        }
        if let Some(hub) = attacker.hub.filter(|h| self.current_role(*h).is_some()) {
            if hub == victim || self.sessions.get(&hub).is_some_and(|s| s.permissions & IMMUNITY != 0) {
                return false;
            }
        }
        !self.auth.config.ff_detector_class_d_can_damage_class_d || role != Role::ClassD || attacker.role != Role::ClassD
    }

    /// FriendlyFireHandler.OnAnyDamaged (`kill` false) and OnAnyDied.
    pub(crate) fn friendly_fire(&mut self, srv: &mut Server, victim: u32, handler: &DamageHandler, kill: bool) {
        if !self.is_friendly_fire(victim, handler) {
            return;
        }
        let Some(hub) = handler.attacker.hub.filter(|h| self.current_role(*h).is_some()) else {
            let config = self.auth.config.ff_detector_explosion_after_disconnecting.clone();
            if kill && config.enabled && matches!(handler.kind, Kind::Explosion { .. }) {
                self.ff_action(srv, &handler.attacker, &config, "Explosion After Disconnection");
            }
            return;
        };
        for detector in ORDER {
            if self.ff_register(hub, detector, (!kill).then_some(handler.damage)) {
                let config = self.ff_config(detector).clone();
                let footprint = self.footprint(hub);
                self.ff_action(srv, &footprint, &config, NAMES[detector]);
                break;
            }
        }
    }

    /// FriendlyFireDetector.RegisterDamage, or RegisterKill without damage.
    fn ff_register(&mut self, hub: u32, detector: usize, damage: Option<f32>) -> bool {
        let config = self.ff_config(detector);
        let (enabled, kills, limit) = (config.enabled, config.kills, config.damage);
        let window = match detector {
            WINDOW => self.auth.config.ff_detector_window_seconds as f32,
            _ => self.auth.config.ff_detector_spawn_window_seconds as f32,
        };
        let now = self.uptime;
        let Some(d) = self.friendly_fire.detectors.get_mut(&hub).map(|d| &mut d[detector]) else {
            return false;
        };
        let expired = now > d.last_reset + window;
        if !enabled || d.triggered || (detector == RESPAWN && expired) {
            return false;
        }
        if detector == WINDOW && expired {
            (d.kills, d.damage, d.last_reset) = (0, 0., now);
        }
        let reached = if let Some(damage) = damage {
            d.damage += damage;
            limit.is_some_and(|l| l != 0 && d.damage >= l as f32)
        } else {
            d.kills += 1;
            kills.is_some_and(|k| k != 0 && d.kills >= k)
        };
        d.triggered |= reached;
        reached
    }

    /// The UserId of a hub that left.
    pub(crate) fn departed_user(&self, net: u32) -> &str {
        self.friendly_fire.departed.get(&net).and_then(|k| k.user.as_deref()).unwrap_or_default()
    }

    /// FriendlyFireDetector.TakeAction.
    fn ff_action(&mut self, srv: &mut Server, target: &Footprint, config: &Config, detector: &str) {
        let nick = target.nickname.clone().unwrap_or_default();
        let fill = |text: &Option<String>| {
            text.as_ref().filter(|t| !t.trim().is_empty()).map(|t| t.replace("%nick", &nick))
        };
        let seconds = self.auth.config.ff_detector_global_adminchat_seconds;
        if let Some(text) = fill(&config.adminchat_message).filter(|_| seconds > 0) {
            for s in self.sessions.values_mut() {
                s.notify_admin(srv, &format!("@!{seconds} {text}"));
            }
        }
        let seconds = self.auth.config.ff_detector_global_broadcast_seconds;
        if let Some(text) = fill(&config.broadcast_message).filter(|_| seconds > 0) {
            self.facility_broadcast(srv, &text, seconds);
        }
        if config.webhook_report {
            let report = crate::Report::friendly_fire(target.net_id, self.footprint_name(target), nick.clone(), detector);
            self.round.events.push(crate::RoundEvent::Report(Box::new(report)));
        }
        let hub = target.hub.filter(|h| self.current_role(*h).is_some());
        tracing::info!("{nick} was caught teamkilling. Detector: {detector}. Action: {:?}", config.action);
        let action = match (config.action, hub) {
            (Action::Kill, Some(_)) => "killed",
            (Action::Kick, Some(_)) => "kicked",
            (Action::Ban, _) => "banned",
            _ => "",
        };
        if !action.is_empty() {
            let name = match hub {
                Some(id) => self.logged_name(id),
                None => self.footprint_name(target),
            };
            let role = crate::join::role_name(hub.and_then(|h| self.current_role(h)).map_or(target.role, |r| r.role));
            let mut text = format!("{name} playing as {role} has been automatically {action} for teamkilling. Detector: {detector}.");
            if action == "banned" {
                text += &format!(" Duration: {} seconds.", config.ban_time);
            }
            self.log(crate::server_logs::Module::Detector, crate::server_logs::Type::Teamkill, &text);
        }
        match (config.action, hub) {
            (Action::Kill, Some(id)) => {
                let translation = crate::damage::translations::FRIENDLY_FIRE_DETECTOR;
                self.deal_damage(srv, id, DamageHandler::universal(crate::damage::KILL, translation));
            }
            (Action::Kick, Some(id)) => self.kick_player(srv, None, id, &config.bankick_reason),
            (Action::Ban, _) => self.ff_ban(srv, target, hub, config),
            _ => {}
        }
    }
    /// BanPlayer.BanUser issued by the server console.
    fn ff_ban(&mut self, srv: &mut Server, target: &Footprint, hub: Option<u32>, config: &Config) {
        let (seconds, reason) = (config.ban_time, config.bankick_reason.as_str());
        let banned = match hub {
            Some(id) => self.ban_player(srv, None, id, seconds, reason),
            None => match self.friendly_fire.departed.remove(&target.net_id) {
                Some(known) => {
                    let nick = target.nickname.as_deref().unwrap_or_default();
                    self.ban_known(srv, None, target.net_id, known, nick, seconds, reason)
                }
                None => Ok(()),
            },
        };
        if let Err(e) = banned {
            tracing::error!("Failed to issue a friendly fire ban: {e}");
        }
    }

    /// FriendlyFireDetectorCommand.
    pub(crate) fn ff_detector_command(&mut self, argument: &str, targets: &[u32]) -> Result<String, String> {
        let paused = self.friendly_fire.paused;
        match argument {
            "status" => {
                let not = if paused { "" } else { "**NOT** " };
                return Ok(format!("FFD#Friendly fire detector is currently {not}paused."));
            }
            "pause" if paused => return Err("Friendly fire detector is already paused.".into()),
            "pause" => {
                self.friendly_fire.paused = true;
                return Ok("Friendly fire detector has been paused.".into());
            }
            "unpause" if !paused => return Err("Friendly fire detector is not paused.".into()),
            "unpause" => {
                self.friendly_fire.paused = false;
                return Ok("Friendly fire detector has been unpaused.".into());
            }
            _ => {}
        }
        let &[id] = targets else {
            return Err("FFD command requires exact one selected player, not an array of players!".into());
        };
        let d = self.friendly_fire.detectors.get(&id).copied().unwrap_or_default();
        let line = |i: usize| format!("{}: {} - {}", NAMES[i], d[i].kills, d[i].damage);
        Ok(format!(
            "--- Friendly Fire Detector Stats ---\nKills - Damage dealt\n\n{}\n{}\n{} [Window: {}s]\n{} [Window: {}s]",
            line(0),
            line(1),
            line(2),
            self.auth.config.ff_detector_window_seconds,
            line(3),
            self.auth.config.ff_detector_spawn_window_seconds
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_support::Lobby, Game};

    #[tokio::test]
    async fn repeated_teamkills_trigger_one_detector() {
        let yaml = "ff_detector_spawn_action: kill\nff_detector_spawn_broadcast_enable: true";
        let config = sl_config::GameConfig::from_yaml(&sl_config::YamlConfig::from_text(yaml), &Default::default(), 0);
        let mut l = Lobby::new(2, config).await;
        let (a, b) = (l.players[0], l.players[1]);
        l.set_role(a, Role::Scientist);
        l.set_role(b, Role::Scientist);
        l.world.server_set_effect(a, 35, 0);
        let kill = DamageHandler::new(Kind::Firearm(Default::default()), 40., l.world.footprint(a));
        l.world.friendly_fire(&mut l.server, b, &kill, true);
        assert_eq!(l.world.current_role(a).unwrap().role, Role::Scientist);
        let stats = l.world.ff_detector_command("1", &[a]).unwrap();
        assert!(stats.contains("Round: 1 - 0") && stats.contains("Respawn: 1 - 0 [Window: 120s]"), "{stats}");
        // The second kill within the spawn window kills the attacker.
        l.world.friendly_fire(&mut l.server, b, &kill, true);
        assert_eq!(l.world.current_role(a).unwrap().role, Role::Spectator);
        let reports = l.world.take_round_events();
        assert!(matches!(reports.as_slice(), [crate::RoundEvent::Report(r)] if r.reporter.is_none() && r.reported == a), "{reports:?}");
        // Only the respawn detector counted it.
        assert!(l.world.ff_detector_command("1", &[a]).unwrap().contains("Round: 1 - 0"));
        // Enemies, self damage and a paused detector never count.
        l.set_role(a, Role::ClassD);
        let enemy = DamageHandler::new(Kind::Firearm(Default::default()), 40., l.world.footprint(a));
        assert!(!l.world.is_friendly_fire(b, &enemy) && !l.world.is_friendly_fire(a, &enemy));
        assert!(l.world.is_friendly_fire(b, &kill));
        l.world.ff_detector_command("pause", &[]).unwrap();
        assert!(!l.world.is_friendly_fire(b, &kill));
        assert!(l.world.ff_detector_command("pause", &[]).is_err());
    }
}
