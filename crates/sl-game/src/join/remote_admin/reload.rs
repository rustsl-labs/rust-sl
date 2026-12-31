//! ConfigFile.ReloadGameConfigs. Settings are read by the server, which also
//! owns the pre-auth queue, server browser, idle state and configuration paths.
use crate::{permissions::Permissions, state::ServerRoles, wire, RoundEvent, World};
use sl_config::{GameConfig, YamlConfig};
use sl_core::{Server, RELIABLE};

impl World {
    pub(crate) fn queue_config_reload(
        &mut self,
        srv: &mut Server,
        player: Option<u32>,
        tokens: &[&str],
    ) -> bool {
        let Some((name, args)) = tokens.split_first() else {
            return false;
        };
        let command = match name.to_ascii_lowercase().as_str() {
            "rc" => "RC",
            "reloadconfig" => "RELOADCONFIG",
            "reload"
                if args
                    .first()
                    .is_some_and(|s| s.eq_ignore_ascii_case("config")) =>
            {
                "RELOAD"
            }
            // CommandSystem...PermissionsManagement.ReloadCommand.
            "pm" | "permissionsmanagement"
                if args.first().is_some_and(|s| ["reload", "rl"].iter().any(|r| s.eq_ignore_ascii_case(r))) =>
            {
                if name.len() == 2 { "PM" } else { "PERMISSIONSMANAGEMENT" }
            }
            _ => return false,
        };
        if let Some(id) = player {
            let sender = self.sessions.get_mut(&id).unwrap();
            let bit = if command.starts_with('P') { 15 } else { 18 };
            if sender.permissions & (1 << bit) == 0 {
                let required = crate::permissions::NAMES[bit];
                sender.channel.reply(srv, sender.conn, false, &format!("{command}#You don't have permissions to execute this command.\nRequired permission: {required}"));
                return true;
            }
        }
        let bit = if command.starts_with('P') { 15 } else { 18 };
        if player.is_none() && self.sender_permissions(None) & (1 << bit) == 0 {
            let text = format!("{command}#You don't have permissions to execute this command.\nRequired permission: {}", crate::permissions::NAMES[bit]);
            self.query_reply(false, text);
            return true;
        }
        self.round
            .events
            .push(RoundEvent::ReloadConfig { player, command });
        true
    }

    pub fn finish_config_reload(
        &mut self,
        srv: &mut Server,
        player: Option<u32>,
        command: &str,
        result: std::io::Result<()>,
    ) -> String {
        let success = result.is_ok();
        let text = match result {
            Ok(()) if command.starts_with('P') => "Permissions file reloaded.".into(),
            Ok(()) => "Reloaded all configs!".into(),
            Err(e) => format!("Reloading configs failed: {e}"),
        };
        if let Some(sender) = player.and_then(|id| self.sessions.get_mut(&id)) {
            sender
                .channel
                .reply(srv, sender.conn, success, &format!("{command}#{text}"));
        }
        if player.is_none() {
            self.query_reloaded(success, &format!("{command}#{text}"));
        }
        text
    }

    pub fn reload_game_configs(
        &mut self,
        srv: &mut Server,
        game: GameConfig,
        [roles, sharing, groups, members]: [&YamlConfig; 4],
    ) {
        self.warhead.deadman_left = game.dms_activation_time;
        self.auth.config = game;
        self.refresh_protection();
        self.warhead_config_reloaded();
        self.permissions = Permissions::shared(roles, sharing, groups, members);
        self.reload_scene_config(roles);
        for id in self.hub_ids() {
            let Some(s) = self.sessions.get_mut(&id) else {
                continue;
            };
            let Some(user) = s.user.as_deref() else {
                continue;
            };
            if let Some(store) = &self.auth.moderation {
                let old = s.mutes.0;
                let local = if s.bypass_bans {
                    0
                } else {
                    u8::from(store.muted(user, false)) | (u8::from(store.muted(user, true)) << 1)
                };
                s.mutes.0 = (old & !3) | local;
                if s.mutes.0 != old {
                    srv.send_bytes(s.conn, wire::mute_message(s.mutes.0).as_slice(), RELIABLE);
                }
            }
            let was_global = s.hidden.as_ref().is_some_and(|(global, _)| *global);
            let global_visible = self
                .get::<ServerRoles>(id, 0)
                .is_some_and(|r| r.badge.0.as_ref().is_some_and(|s| !s.is_empty()));
            let s = self.sessions.get_mut(&id).unwrap();
            s.group_override = None;
            let local = self.permissions.group(s.user.as_deref().unwrap());
            let hide = s.local_visibility == 2
                || (s.local_visibility != 1 && local.is_some_and(|g| g.hidden));
            let show_badge =
                s.badge.is_some() && (s.preference == 1 || !local.is_some_and(|g| g.cover));
            self.refresh_local(srv, id, hide);
            if show_badge && (was_global || global_visible) {
                self.set_badge(srv, id, global_visible);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_support::Lobby, Game};

    #[tokio::test]
    async fn reload_recognizes_console_and_ra_checks_permission_and_replaces_membership() {
        let mut l = Lobby::new(2, Default::default()).await;
        let [a, b] = [l.players[0], l.players[1]];
        for (id, user) in [(a, "first@steam"), (b, "second@steam")] {
            let s = l.world.sessions.get_mut(&id).unwrap();
            s.user = Some(user.into());
            s.channel.key = Some([7; 32]);
        }
        let empty = YamlConfig::default();
        let roles = |member: &str| {
            YamlConfig::from_text(&format!("Roles: [owner]\nowner_color: red\nowner_badge: Owner\nMembers:\n - {member}@steam: owner\nPermissions:\n - ServerConfigs: [owner]\n - GameplayData: [owner]\n - AdminChat: [owner]"))
        };
        let reload = |l: &mut Lobby, member: &str| {
            l.world.reload_game_configs(
                &mut l.server,
                Default::default(),
                [&roles(member), &empty, &empty, &empty],
            )
        };
        reload(&mut l, "first");
        assert!(l.world.sessions[&a].admin_chat);
        assert!(l.world.queue_config_reload(&mut l.server, Some(b), &["rc"]));
        assert!(l.world.take_round_events().is_empty());
        assert!(l.world.queue_config_reload(&mut l.server, Some(a), &["rc"]));
        assert_eq!(
            l.world.take_round_events(),
            [RoundEvent::ReloadConfig {
                player: Some(a),
                command: "RC"
            }]
        );
        reload(&mut l, "second");
        assert_eq!(l.world.sessions[&a].permissions, 0);
        assert!(!l.world.sessions[&a].admin_chat);
        assert!(l.world.sessions[&b].admin_chat);
        assert!(l.world.queue_config_reload(&mut l.server, None, &["pm", "rl"]));
        assert_eq!(l.world.take_round_events().len(), 1);
        for command in ["reload config", "/reloadconfig", "rc"] {
            assert_eq!(l.world.console_command(&mut l.server, command), None);
            assert!(matches!(
                l.world.take_round_events().as_slice(),
                [RoundEvent::ReloadConfig { player: None, .. }]
            ));
        }
    }
}
