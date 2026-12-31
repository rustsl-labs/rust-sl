//! CommandSystem.Commands.RemoteAdmin: bans, player utilities and the debug
//! commands of single roles.
use super::{
    commands::{affected, require, usage, Reply},
    *,
};
use crate::{
    facility::SyncConfig,
    round::{CommandSender, RoundEvent},
    state::Text,
};
use crate::join::{ban_seconds, command_tokens};
use sl_auth::bans::BanType;
use sl_plugin::{api::Ban, command::CommandOrigin, events::BanIssuing, types::BanKind};
use std::{fmt::Write, net::IpAddr};

fn list_of(kind: BanKind) -> BanType {
    match kind {
        BanKind::UserId => BanType::UserId,
        BanKind::Ip => BanType::Ip,
    }
}

/// Scp330.CandyKindID.
const CANDIES: [&str; 14] = [
    "None", "Rainbow", "Yellow", "Purple", "Red", "Green", "Blue", "Pink", "Orange", "White", "Gray", "Black", "Brown",
    "Evil",
];
/// MapGeneration.FacilityZone.
const ZONES: [&str; 6] = ["None", "LightContainment", "HeavyContainment", "Entrance", "Surface", "Other"];
/// KeyCommand needs every permission, checked in this order.
const KEY_PERMISSIONS: [usize; 4] = [16, 15, 20, 18];

/// Misc.ValidateIpOrHostname without hostnames and localhost.
fn is_ip(text: &str) -> bool {
    text.parse::<IpAddr>().is_ok()
}

/// The permission check shared by BanCommand and OfflineBanCommand.
fn require_ban(bits: u64, seconds: i64) -> Result<(), String> {
    match seconds {
        0 => require(bits, &[0, 1, 2]),
        1..=3600 => require(bits, &[0]),
        3601..=86400 => require(bits, &[1]),
        _ => require(bits, &[2]),
    }
}

/// bool.TryParse.
fn parse_bool(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn boolean(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

impl World {
    /// CommandSender.LogName.
    pub(crate) fn sender_name(&self, n: Option<u32>) -> String {
        n.map_or_else(
            || self.query_sender().unwrap_or("SERVER CONSOLE").into(),
            |id| format!("{} ({})", self.ra_nick(id).name(), self.sessions[&id].user.as_deref().unwrap_or_default()),
        )
    }

    /// Misc.LoggedNameFromRefHub.
    pub(crate) fn logged_name(&self, id: u32) -> String {
        let user = self.sessions.get(&id).and_then(|s| s.user.as_deref()).unwrap_or("null");
        format!("{} ({user})", self.ra_nick(id).combined())
    }

    /// CommandProcessor.ProcessQuery for a player.
    pub(crate) fn process_query(&mut self, srv: &mut Server, n: u32, query: &str) {
        if let Some(request) = query.strip_prefix('$') {
            self.panel_query(srv, n, request);
            return;
        }
        let tokens = command_tokens(query);
        if self.queue_config_reload(srv, Some(n), &tokens) {
            return;
        }
        let Some((&name, args)) = tokens.split_first() else {
            return;
        };
        let (ok, text) = match self.admin_command(srv, CommandSender::Player(n), name, args) {
            Some((_, response)) if response.is_empty() => return,
            Some((ok, response)) => (ok, format!("{}#{response}", name.to_uppercase())),
            None => (false, "SYSTEM#Unknown command!".into()),
        };
        if let Some(sender) = self.sessions.get_mut(&n) {
            sender.channel.reply(srv, sender.conn, ok, &text);
        }
    }

    /// RemoteAdminCommandHandler: every command of the RA panel and `/query`.
    pub(crate) fn admin_command(
        &mut self,
        srv: &mut Server,
        sender: CommandSender,
        name: &str,
        args: &[&str],
    ) -> Option<(bool, String)> {
        let origin = if sender == CommandSender::Console { CommandOrigin::ServerConsole } else { CommandOrigin::RemoteAdmin };
        self.run_command(srv, sender.player(), origin, name, args, |world, srv, name, args| {
            world.game_admin_command(srv, sender, name, args)
        })
    }
    fn game_admin_command(&mut self, srv: &mut Server, sender: CommandSender, name: &str, args: &[&str]) -> Option<(bool, String)> {
        let n = sender.player();
        let audit = self.begin_audit(n, name, args);
        let reply = self
            .round_command(srv, sender, name, args, true)
            .or_else(|| self.player_command(srv, sender, name, args))
            .or_else(|| {
                let tokens: Vec<_> = std::iter::once(name).chain(args.iter().copied()).collect();
                self.door_command(srv, n, &tokens)
            });
        if let Some((true, response)) = &reply {
            self.finish_audit(audit, response);
        }
        reply
    }

    pub(super) fn moderation_command(
        &mut self,
        srv: &mut Server,
        n: Option<u32>,
        command: &str,
        name: &str,
        args: &[&str],
        description: &str,
    ) -> Option<Reply> {
        let bits = self.sender_permissions(n);
        let need = |count: usize| {
            if args.len() < count {
                Err(usage(name, count, description))
            } else {
                Ok(())
            }
        };
        Some(match command {
            "ban" => self.ban_command(srv, n, bits, name, args),
            "unban" => require(bits, &[2]).and_then(|_| need(2)).and_then(|_| self.unban_command(srv, args)),
            "offlineban" => self.offline_ban(srv, n, bits, args),
            "gban-kick" => self.global_ban(srv, n, args),
            "externallookup" => self.external_lookup(srv, n, bits, args),
            "setconfig" => require(bits, &[18]).and_then(|_| self.set_config(srv, args)),
            "config" => self.config_command(n, bits, args),
            "remoteconsole" => {
                require(bits, &[16]).and_then(|_| need(1)).and_then(|_| self.remote_console(srv, n, args))
            }
            "executeas" => require(bits, &[30]).and_then(|_| self.execute_as(srv, bits, args)),
            "addcandy" => require(bits, &[6]).and_then(|_| need(2)).and_then(|_| self.add_candy(srv, args)),
            "changecolor" => require(bits, &[13]).and_then(|_| self.change_color(srv, n, args)),
            "custominfo" => require(bits, &[14]).and_then(|_| need(1)).map(|_| self.custom_info(args)),
            "danger" => require(bits, &[26]).and_then(|_| need(1)).and_then(|_| self.danger_text(args)),
            "lockdown" => require(bits, &[13]).and_then(|_| self.lockdown(args)),
            "forceattachments" => require(bits, &[14]).and_then(|_| self.force_attachments(srv, n, args)),
            "enkey" => KEY_PERMISSIONS
                .iter()
                .try_for_each(|&p| require(bits, &[p]))
                .and_then(|_| self.encryption_keys(n, args)),
            "grapple" => require(bits, &[14]).and_then(|_| self.grapple_command(srv, n, args)),
            "stare" => require(bits, &[3, 5]).and_then(|_| self.stare_command(srv, n, name, args)),
            "permissionsmanagement" => self.permissions_management(n, bits, name, args),
            "line" => self.line_command(srv, n, args),
            "outline" => require(bits, &[26]).and_then(|_| self.outline_command(srv, args)),
            "query" => require(bits, &[16]).and_then(|_| self.query_admin(args)),
            _ => return None,
        })
    }

    /// BanCommand. A zero duration kicks.
    fn ban_command(&mut self, srv: &mut Server, n: Option<u32>, bits: u64, name: &str, args: &[&str]) -> Reply {
        if args.len() < 3 {
            return Err(format!(
                "To execute this command provide at least 2 arguments!\nUsage: {name} %player% Duration Reason"
            ));
        }
        let (targets, rest) = self.ra_targets(args);
        let duration = rest.first().map_or("", String::as_str);
        let seconds = ban_seconds(duration).ok_or_else(|| format!("Invalid time: {duration}"))?;
        require_ban(bits, seconds)?;
        let reason = rest.get(1..).unwrap_or_default().join(" ");
        let power = self.sender_kick_power(n);
        let (mut failures, mut last_error) = (0, String::new());
        for &target in &targets {
            let required = self.required_kick_power(target);
            if (n.is_some() || self.query_sender().is_some()) && required > power {
                failures += 1;
                last_error = format!(
                    "You can't kick/ban {}. Required kick power: {required}, your kick power: {power}.",
                    self.ra_nick(target).combined()
                );
                if let Some(s) = n.and_then(|id| self.sessions.get_mut(&id)) {
                    s.channel.reply(srv, s.conn, false, &last_error);
                }
                continue;
            }
            if self.auth.verified() && self.sessions.get(&target).is_some_and(|s| s.bypass_bans) {
                self.kick_player(srv, n, target, &reason);
                continue;
            }
            let told = self.broadcast_ban(srv, target, seconds == 0);
            if let Err(e) = told.and_then(|()| self.ban_player(srv, n, target, seconds, &reason)) {
                failures += 1;
                last_error = format!("Error occured during banning: {e}");
            }
        }
        if failures == 0 {
            let verb = if seconds == 0 { "Kicked" } else { "Banned" };
            let suffix = if targets.len() == 1 { "" } else { "s" };
            Ok(format!("Done! {verb} {} player{suffix}!", targets.len()))
        } else {
            Err(format!("Failed to execute the command! Failures: {failures}\nLast error log:\n{last_error}"))
        }
    }

    /// GbanKickCommand and BanPlayer.GlobalBanUser. The clients of the global
    /// banning team send it with the message in base64.
    fn global_ban(&mut self, srv: &mut Server, n: Option<u32>, args: &[&str]) -> Reply {
        let n = n.ok_or("This command can only be executed by players in-game.")?;
        if !self.sessions.get(&n).is_some_and(|s| s.global_kick) {
            return Err("You do not have permission to run this command. Did you mean \"ban\"?".into());
        }
        let &[target, message] = args else {
            return Err("To run this program, type exactly 2 argument!.".into());
        };
        let (targets, _) = self.ra_targets(&[target]);
        let &[id] = targets.as_slice() else {
            return Err("An unexpected problem has occurred during PlayerId processing. (This command only accepts one ID).".into());
        };
        use base64::Engine;
        let text = base64::engine::general_purpose::STANDARD.decode(message).map_err(|e| e.to_string())?;
        let conn = self.sessions[&id].conn;
        let config = &self.auth.config;
        if let Some(peer) = srv.connection(conn).filter(|_| config.gban_ban_ip && config.ip_banning) {
            let name = self.ban_nickname(self.ra_nick(id).name());
            let reason = "You have been Globally Banned.";
            let issuer = self.sender_name(Some(n));
            let address = peer.address();
            self.issue_ban(srv, BanKind::Ip, &address, (&name, &issuer), reason, u32::MAX).map_err(|e| e.to_string())?;
        }
        srv.kick(conn, &String::from_utf8_lossy(&text));
        Ok(format!("Done! Globally banned and kicked {target}."))
    }

    /// Puts a ban on its list. Plugins can change or stop it.
    pub(crate) fn issue_ban(
        &mut self,
        srv: &mut Server,
        kind: BanKind,
        id: &str,
        (nickname, issuer): (&str, &str),
        reason: &str,
        seconds: u32,
    ) -> std::io::Result<()> {
        let issued = crate::chance::utc().unix_timestamp();
        let ban = Ban {
            kind,
            id: id.into(),
            nickname: nickname.into(),
            issuer: issuer.into(),
            reason: reason.into(),
            issued,
            expires: issued + i64::from(seconds),
        };
        let Some(BanIssuing { ban, .. }) = ask!(self, srv, BanIssuing { ban }) else { return Ok(()) };
        let seconds = (ban.expires - ban.issued).clamp(1, u32::MAX.into()) as u32;
        let list = self.bans().map_err(std::io::Error::other)?;
        list.issue(list_of(ban.kind), &ban.id, &ban.nickname, &ban.issuer, &ban.reason, seconds)?;
        tell!(self, srv, BanIssued { ban });
        Ok(())
    }
    pub(crate) fn revoke_ban(&mut self, srv: &mut Server, kind: BanKind, id: &str) -> Result<(), String> {
        if allowed!(self, srv, BanRevoking { kind, id: id.into() }) {
            self.bans()?.remove(list_of(kind), id).map_err(|e| e.to_string())?;
            tell!(self, srv, BanRevoked { kind, id: id.into() });
        }
        Ok(())
    }

    pub(crate) fn bans(&self) -> Result<&sl_auth::bans::BanHandler, String> {
        self.auth.moderation.as_ref().and_then(|m| m.bans()).ok_or_else(|| "Ban files unavailable".into())
    }

    /// UnbanCommand.
    fn unban_command(&mut self, srv: &mut Server, args: &[&str]) -> Reply {
        let kind = match args[0] {
            "id" | "playerid" | "player" => BanKind::UserId,
            "ip" | "address" => BanKind::Ip,
            // C# prints the array itself.
            _ => return Err("Incorrect syntax! Usage: unbanSystem.String[]".into()),
        };
        self.revoke_ban(srv, kind, args[1])?;
        Ok("Done!".into())
    }

    /// OfflineBanCommand.
    fn offline_ban(&mut self, srv: &mut Server, n: Option<u32>, bits: u64, args: &[&str]) -> Reply {
        if args.len() < 3 {
            return Err(
                "To execute this command provide at least 3 arguments!\nUsage: oban AuthId/IP Address Duration Reason "
                    .into(),
            );
        }
        let seconds = ban_seconds(args[1]).ok_or_else(|| format!("Invalid time: {}", args[1]))?;
        require_ban(bits, seconds)?;
        let ip = is_ip(args[0]);
        if !ip && !args[0].contains('@') {
            return Err("Target must be a valid UserID or IP (v4 or v6) address.".into());
        }
        let kind = if ip { BanKind::Ip } else { BanKind::UserId };
        let issuer = self.sender_name(n);
        self.issue_ban(srv, kind, args[0], ("Unknown - offline ban", &issuer), &args[2..].join(" "), seconds as u32)
            .map_err(|e| e.to_string())?;
        let label = if ip { "IP address" } else { "UserID" };
        Ok(format!("{label} {} has been banned from this server.", args[0]))
    }

    /// ExternalLookupCommand; the binary performs the "fullauth" request.
    fn external_lookup(&mut self, srv: &mut Server, n: Option<u32>, bits: u64, args: &[&str]) -> Reply {
        // The permissions are combined into one mask, so any of them is enough.
        require(bits, &[1, 2, 10, 14, 15, 17, 20, 24])
            .map_err(|e| e.replace("You need at least one of following permissions", "Required permission"))?;
        let id = n.ok_or("This command can only be executed by players!")?;
        let mut user = String::new();
        if let Some(player) = args.first() {
            let player: i32 = player.trim().parse().map_err(|_| "Invalid player id!")?;
            let target = self.hub_ids().into_iter().find(|&t| self.player_id(t) == Some(player));
            let target = target.ok_or("Invalid player id!")?;
            user = self.sessions.get(&target).and_then(|s| s.user.clone()).unwrap_or_default();
        }
        let config = &self.scene_config;
        let session = self.sessions.get_mut(&id).unwrap();
        match config.mode.as_str() {
            "fullauth" => {
                let address = srv.connection(session.conn).map(|c| c.address()).unwrap_or_default();
                let url = format!(
                    "{}?user-id={}&user-ip={address}&token={}",
                    config.url,
                    session.user.as_deref().unwrap_or_default(),
                    config.token
                );
                self.round.events.push(RoundEvent::ExternalLookup { player: id, user, url });
                Ok("Initiated communication with external server.".into())
            }
            "urlonly" => {
                session.channel.reply(srv, session.conn, true, &format!("%{user}%{}", config.url));
                Ok("Lookup success!".into())
            }
            _ => Err("Invalid mode or command disabled via config.".into()),
        }
    }

    /// ExternalLookupCommand.AuthenticateWithExternalServer once the server answered.
    pub fn finish_external_lookup(&mut self, srv: &mut Server, player: u32, user: &str, result: Result<String, String>) {
        let Some(session) = self.sessions.get_mut(&player) else {
            return;
        };
        let result = result.map_err(|e| format!(" {e}")).and_then(|text| {
            if !text.starts_with("https://") && !text.starts_with("http://") {
                Err(" - URL Invalid".into())
            } else if text.encode_utf16().count() > 2000 {
                Err(" - URL Too Long".into())
            } else {
                Ok(text)
            }
        });
        let (ok, text) = match result {
            Ok(url) => (true, format!("%{user}%{url}")),
            Err(e) => (false, format!("Error while processing reply from server{e}.")),
        };
        session.channel.reply(srv, session.conn, ok, &text);
    }

    /// ServerConfigSynchronizer.RefreshMainBools and ServerName.
    pub(crate) fn refresh_scene_config(&mut self) {
        let friendly_fire = self.auth.config.friendly_fire;
        self.scene_config.flags = (self.scene_config.flags & !1) | u8::from(friendly_fire);
        self.show_scene_config();
    }
    /// Sends the clients what is new of the settings they see.
    fn show_scene_config(&mut self) {
        let Some((net, component)) = self.config_sync else { return };
        let next = self.scene_config.clone();
        let changed = self.edit::<SyncConfig>(net, component, 0).renew(&next);
        self.edit::<SyncConfig>(net, component, changed);
    }
    /// ServerConfigSynchronizer.RefreshAllConfigs after the files were read again. The name has its own way.
    pub(crate) fn reload_scene_config(&mut self, roles: &sl_config::YamlConfig) {
        let name = std::mem::take(&mut self.scene_config.name);
        self.scene_config = SyncConfig::new(&self.auth.config, roles);
        self.scene_config.name = name;
        self.show_scene_config();
    }

    pub(crate) fn set_friendly_fire(&mut self, enabled: bool) {
        self.auth.config.friendly_fire = enabled;
        self.refresh_scene_config();
    }

    /// RAConfigCommand.
    fn set_config(&mut self, srv: &Server, args: &[&str]) -> Reply {
        if args.len() < 2 {
            return Err("To execute this command provide at least 2 arguments!".into());
        }
        let key = args[0];
        let text = args[1..].join(" ");
        let done = |value: &str| Ok(format!("Done! Config [{key}] has been set to [{value}]!"));
        let bad_bool = || format!("{key} has invalid value, {text} is not a valid bool!");
        let toggled = |old: bool| {
            let toggle = text.eq_ignore_ascii_case("toggle").then_some(!old);
            parse_bool(&text).or(toggle).ok_or_else(bad_bool)
        };
        let config = &mut self.auth.config;
        let reply = match key.to_uppercase().as_str() {
            "FRIENDLY_FIRE" => {
                config.friendly_fire = toggled(config.friendly_fire)?;
                done(boolean(config.friendly_fire))
            }
            "PLAYER_LIST_TITLE" => {
                let name = self.set_title(srv, &text)
                    .map_err(|e| format!("Could not set player list title [{text}]:\n{e}"))?;
                done(&name)
            }
            "PD_REFRESH_EXIT" => {
                config.pd_refresh_exit = parse_bool(&text).ok_or_else(bad_bool)?;
                done(boolean(config.pd_refresh_exit))
            }
            "SPAWN_PROTECT_ENABLED" => {
                config.spawn_protect_enabled = toggled(config.spawn_protect_enabled)?;
                self.refresh_protection();
                let config = &self.auth.config;
                done(boolean(config.spawn_protect_enabled))
            }
            "SPAWN_PROTECT_TIME" => {
                let time: i32 = text
                    .parse()
                    .map_err(|_| format!("{key} has invalid value, {text} is not a valid integer!"))?;
                config.spawn_protect_time = time as f32;
                done(&time.to_string())
            }
            _ => return Err(format!("Invalid config {key}")),
        };
        self.refresh_scene_config();
        reply
    }

    /// ConfigCommand: Open, Path and Value. Reload is queued before the dispatch.
    pub(super) fn config_command(&self, n: Option<u32>, bits: u64, args: &[&str]) -> Reply {
        let config = &self.auth.config;
        match args.first().map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("path") => {
                require(bits, &[18])?;
                Ok(format!("Configuration file path: <i>{}</i>", config.folder.join("").display()))
            }
            Some("value" | "val") => {
                require(bits, &[18])?;
                let key = args.get(1).ok_or("Please specify the config key!")?;
                if ["query_administrator_password", "administrator_query_password"]
                    .iter()
                    .any(|k| k.eq_ignore_ascii_case(key))
                {
                    return Err("You can't read value of this config key for security reasons.".into());
                }
                match config.raw_value(key) {
                    Some(value) => Ok(format!("The value of <i>'{key}'</i> is: {value}")),
                    None => Err(format!("Key <i>'{key}'</i> is not present in the config!")),
                }
            }
            Some("open" | "o" | "op") => {
                if n.is_some() {
                    return Err("This command can only be executed from the server or client console.".into());
                }
                // Application.OpenURL has no desktop to open the file on.
                if config.folder.join("config_gameplay.txt").exists() {
                    Ok("Config file opened.".into())
                } else {
                    Err("Config file not found!".into())
                }
            }
            _ => Err("Please specify a valid subcommand! The valid commands are: Reload/Path/Value/Open.".into()),
        }
    }

    /// RconCommand: ServerConsole.EnterCommand prints its answer to the sender.
    fn remote_console(&mut self, srv: &mut Server, n: Option<u32>, args: &[&str]) -> Reply {
        if args[0].starts_with('!') && !self.permissions.central_commands {
            return Err("Running central server commands in Remote Admin is disabled in RA config file!".into());
        }
        // FormatArguments ends with a space.
        let text = args.join(" ") + " ";
        match (text.strip_prefix('/').filter(|q| q.len() > 1), n) {
            (Some(query), Some(id)) => self.process_query(srv, id, query.trim_start_matches('$')),
            _ => {
                let response = self.enter_command(srv, n, text.trim()).filter(|r| !r.trim().is_empty());
                if let Some(response) = response {
                    if let Some(s) = n.and_then(|id| self.sessions.get_mut(&id)) {
                        s.channel.reply(srv, s.conn, true, &response);
                    } else if !self.query_print(&response) {
                        tracing::info!("{response}");
                    }
                }
            }
        }
        Ok(format!("Command \"{text}\" executed in server console!"))
    }

    /// ExecuteAsCommand: the players run it with the permissions both sides hold.
    fn execute_as(&mut self, srv: &mut Server, bits: u64, args: &[&str]) -> Reply {
        if args.is_empty() {
            return Err("You must specify the players and the command to run!\nUsage: executeas %player% Command ".into());
        }
        let (targets, rest) = self.ra_targets(args);
        let text = rest.join(" ");
        let mut count = 0;
        for id in targets {
            let Some(session) = self.sessions.get_mut(&id) else {
                continue;
            };
            let permissions = session.permissions;
            session.permissions &= bits;
            self.process_query(srv, id, &text);
            if let Some(session) = self.sessions.get_mut(&id) {
                session.permissions = permissions;
            }
            count += 1;
        }
        Ok(affected(count))
    }

    /// AddCandyCommand and InventoryExtensions.GrantCandy.
    fn add_candy(&mut self, srv: &mut Server, args: &[&str]) -> Reply {
        let (targets, rest) = self.ra_targets(args);
        let name = rest.first().ok_or("Could not process provided arguments.")?;
        let index = name.parse::<u8>().ok();
        let kind = match index {
            Some(i) => usize::from(i),
            None => CANDIES
                .iter()
                .position(|c| c.eq_ignore_ascii_case(name))
                .ok_or_else(|| format!("{name} could not be parsed as candy type"))?,
        };
        if kind == 0 || kind >= CANDIES.len() {
            return Err(format!("{name} isn't a valid candy type!"));
        }
        let count = targets.len();
        for id in targets {
            self.try_add_candy(srv, id, kind as u8);
        }
        Ok(affected(count))
    }

    /// ChangeColorCommand.
    fn change_color(&mut self, srv: &Server, n: Option<u32>, args: &[&str]) -> Reply {
        let id = n.ok_or("You must be in-game to use this command!")?;
        if !self.ra_role(id).is_alive() {
            return Err("You need to be alive to run this command!".into());
        }
        let position = srv.identity(id).map(|i| i.position).unwrap_or_default();
        let room = self.layout.room_at(position).ok_or("You are not in a a room!")?;
        let light = self
            .closest_light(room, position)
            .filter(|_| self.movement.active(id))
            .ok_or("You are not in a room that supports changing lights color!")?;
        if args.is_empty() {
            self.set_light_color(light, [0.; 4]);
            return Ok("Done! Reset warhead lights to default color.".into());
        }
        if args.len() < 3 {
            return Err("Type 3 numbers, eg: 255 255 255".into());
        }
        let mut color = [0., 0., 0., 1.];
        for (value, arg) in color.iter_mut().zip(&args[..3]) {
            *value = arg.parse::<f32>().map_err(|_| "Invalid input. Type 3 numbers, eg: 255 255 255")? / 255.;
        }
        self.set_light_color(light, color);
        Ok("Done!".into())
    }

    /// ChangeCustomPlayerInfoCommand.
    fn custom_info(&mut self, args: &[&str]) -> String {
        let (targets, rest) = self.ra_targets(args);
        let text = (args.len() > 1).then(|| rest.join(" "));
        let mut out = String::new();
        for id in targets {
            let name = self.logged_name(id);
            match &text {
                Some(text) => writeln!(out, "Set {name}'s custom info to: {text}"),
                None => writeln!(out, "Reset {name}'s custom info."),
            }
            .unwrap();
            self.edit::<NicknameSync>(id, 3, 2).custom = Text(text.clone());
        }
        out.trim().to_owned()
    }

    /// DangerCommand.
    fn danger_text(&self, args: &[&str]) -> Reply {
        let (targets, _) = self.ra_targets(args);
        let &[id] = targets.as_slice() else {
            return Err("This commands requires you to specify exactly one specific player!".into());
        };
        let (danger, multiplier, active) =
            self.active_dangers(id).ok_or("The specified player does not have SCP-1853 active.")?;
        let display = self.ra_nick(id).shown();
        let mut out = format!(
            "{display} has <color=#65dbeb>{danger}</color> danger stacks. <color=#80eb65>x{multiplier}</color> stat boost."
        );
        for (name, value, left) in active {
            write!(
                out,
                "\n- <color=#f59e42>{name}:</color> {value} danger stacks <color=#65aeeb>({left}s left)</color>"
            )
            .unwrap();
        }
        Ok(out)
    }

    /// RemoteAdmin LockdownCommand.
    fn lockdown(&mut self, args: &[&str]) -> Reply {
        let zone = match args.first() {
            None => 0,
            Some(arg) => arg
                .parse::<usize>()
                .ok()
                .or_else(|| ZONES.iter().position(|z| z.eq_ignore_ascii_case(arg)))
                .ok_or("Specified zone is invalid.")?,
        };
        let duration = match args.get(1) {
            None => 0.,
            Some(arg) => arg.parse::<f32>().map_err(|_| "Specified duration is invalid.")?,
        };
        if self.round.summary.as_ref().is_some_and(|s| s.is_round_ended) {
            return Ok(String::new());
        }
        self.lock_zone(zone as u8, duration != -1.);
        self.doors.lockdown = (duration != 0.).then_some((duration, zone as u8));
        let end = if duration == 0. { ".".into() } else { format!(" for {duration} seconds.") };
        Ok(if zone == 0 {
            format!("Locked down the facility{end}")
        } else {
            let name = ZONES.get(zone).map_or_else(|| zone.to_string(), |z| z.to_string());
            format!("Locked down {name}{end}")
        })
    }

    /// ForceAttachmentsCommand.
    fn force_attachments(&mut self, srv: &mut Server, n: Option<u32>, args: &[&str]) -> Reply {
        let id = n.ok_or("Only players can run this command.")?;
        let (code, names) = self.held_attachments(id).ok_or("You are not holding any firearm.")?;
        if args.is_empty() {
            let mut out = format!(
                "\nThe attachments combination ID of the currently held firearm is {code}\n\nAttachment codes, based on their order in different slots:\n"
            );
            for (i, name) in names.iter().enumerate() {
                let bit = 1u32 << i;
                let label = if code & bit != 0 { format!("<color=red>{bit}</color>") } else { bit.to_string() };
                let end = if i + 1 < names.len() { ", " } else { "" };
                write!(out, "{name} ({label}){end}").unwrap();
            }
            out.push_str("\n\nRed color indicates currently installed attachments.");
            out.push_str("\n\nTo change the attachments, use <b><i>forceattachments x</i></b>, where <b><i>x</i></b> is a sum of selected attachment codes. The number is later validated, so feel free to experiment - you can't break anything. ");
            out.push_str("Tip: You can use the plus sign if you don't want to do the math (for example: <i>forceattachments 2+64+1024</i>).");
            return Ok(out);
        }
        let text = args.join(" ") + " ";
        let mut requested = 0u32;
        if text.contains('+') {
            for part in text.split('+') {
                requested = requested.wrapping_add(part.trim().parse().unwrap_or(0));
            }
        }
        if requested == 0 {
            requested = text.trim().parse().map_err(|_| format!("Could not parse the code: '{text}'"))?;
        }
        let code = self.force_attachment_code(srv, id, requested);
        Ok(if code == requested {
            format!("Successfully assigned code: {requested}")
        } else {
            format!("Successfully assigned code: {requested} (validated: {code})")
        })
    }

    /// KeyCommand.
    fn encryption_keys(&self, n: Option<u32>, args: &[&str]) -> Reply {
        if !self.auth.config.crypto_debug {
            return Err("This command is disabled on this server!\nDO NOT ENABLE IT if you don't know what you are doing!\nEnabling this command is a SECURITY RISK. This is meant only for debugging purposes!".into());
        }
        let own = args.is_empty() || (args.len() == 1 && !args[0].contains(['.', '@']));
        let targets = match n.filter(|_| own) {
            Some(id) => vec![id],
            None => self.ra_targets(args).0,
        };
        if targets.is_empty() {
            return Err("No players specified!".into());
        }
        let mut out = "Encryption keys:\n".to_owned();
        for id in targets {
            let key = self.sessions.get(&id).and_then(|s| s.channel.key).map_or_else(
                || "(null)".into(),
                |key| key.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join("-"),
            );
            writeln!(out, "{}: {key}", self.logged_name(id)).unwrap();
        }
        Ok(out)
    }

    /// GrappleCommand.
    fn grapple_command(&mut self, srv: &mut Server, n: Option<u32>, args: &[&str]) -> Reply {
        let id = n.ok_or("You must be in-game to use this command!")?;
        let target = if args.is_empty() { Some(id) } else { self.ra_targets(args).0.first().copied() };
        let target = target.filter(|&t| self.grapple_receiver(t)).ok_or("Provided target is not grapple-able.")?;
        if self.grapple_with_nearest_dummy(srv, target) {
            Ok("Grapple initiated".into())
        } else {
            Err("No nearby dummy SCP-953s charging in fox hunt found.".into())
        }
    }

    /// OutlineCommand.
    fn outline_command(&mut self, srv: &mut Server, args: &[&str]) -> Reply {
        let usage = |name: &str, usage: &[&str]| {
            let count = usage.len();
            format!("To execute this command provide {count} arguments!\nUsage: {name} {}", usage.join(" "))
        };
        let given = |what: &str, value: &str| format!("Unable to parse {what}: given {value}");
        match args.split_first().map(|(name, rest)| (name.to_lowercase(), rest)) {
            Some((name, rest)) if name == "add" => {
                let &[_, priority, color, thickness, shrink, see, fill, ..] = rest else {
                    return Err(usage("add", &[
                        "%player%",
                        "Priority (higher number wins)",
                        "Color (hexadecimal)",
                        "Thickness",
                        "Shrink",
                        "SeeThroughWalls",
                        "Fill",
                    ]));
                };
                let (targets, _) = self.ra_targets(rest);
                let outline = crate::outlines::Outline::everyone(
                    priority.parse().map_err(|_| given("priority", priority))?,
                    parse_color(color).ok_or_else(|| given("color", color))?,
                    thickness.parse().map_err(|_| given("thickness", thickness))?,
                    shrink.parse().map_err(|_| given("shrink", shrink))?,
                    see.to_lowercase().parse().map_err(|_| given("shrink", see))?,
                    fill.to_lowercase().parse().map_err(|_| given("fill", fill))?,
                );
                let ids: Vec<_> = targets
                    .iter()
                    .filter_map(|&id| self.add_outline(srv, id, outline))
                    .map(|id| id.to_string())
                    .collect();
                Ok(format!("Given outline to {}/{} players with ids ({})", ids.len(), targets.len(), ids.join(",")))
            }
            Some((name, rest)) if name == "remove" => {
                let &[_, which, ..] = rest else {
                    return Err(usage("remove", &["%player%", "ID/all"]));
                };
                let (targets, _) = self.ra_targets(rest);
                let id = match which.eq_ignore_ascii_case("all") {
                    true => None,
                    false => Some(which.parse::<i32>().map_err(|_| given("id", which))?),
                };
                let mut removed = 0;
                for &target in &targets {
                    match id {
                        Some(id) => removed += usize::from(self.remove_outline(srv, target, id)),
                        None => {
                            self.clear_outlines(srv, target);
                            removed += 1;
                        }
                    }
                }
                Ok(format!("Removed outline from {removed}/{} players", targets.len()))
            }
            _ => Err("Please specify a valid subcommand:\nadd - Adds outline to specified player(s) visible to everyone.\nremove - Removes outline from specified player(s)".into()),
        }
    }

    /// StareCommand.
    fn stare_command(&mut self, srv: &mut Server, n: Option<u32>, name: &str, args: &[&str]) -> Reply {
        let id = n.ok_or("Only players can run this command.")?;
        let Some(duration) = args.first() else {
            return Err(format!("To execute this command provide at least 1 argument!\nUsage: {name} Time=Duration"));
        };
        let duration: f32 = duration
            .parse()
            .map_err(|_| format!("To execute this command provide the duration!\nUsage: {name} System.String[]"))?;
        Ok(match self.simulate_stare(srv, id, self.ra_role(id), duration) {
            Some(text) => text.into(),
            None => String::new(),
        })
    }
}

/// Misc.TryParseColor.
pub fn parse_color(input: &str) -> Option<[f32; 4]> {
    let rgba = match input {
        "red" => 0xFF0000FF,
        "cyan" | "aqua" => 0x00FFFFFF,
        "blue" => 0x0000FFFF,
        "darkblue" => 0x00008BFF,
        "lightblue" => 0xADD8E6FF,
        "purple" => 0x800080FF,
        "yellow" => 0xFFFF00FF,
        "lime" => 0x00FF00FF,
        "fuchsia" | "magenta" => 0xFF00FFFF,
        "white" => 0xFFFFFFFF,
        "silver" => 0xC0C0C0FF,
        "gray" | "grey" => 0x808080FF,
        "black" => 0x000000FF,
        "orange" => 0xFFA500FF,
        "brown" => 0xA52A2AFF,
        "maroon" => 0x800000FF,
        "green" => 0x008000FF,
        "olive" => 0x808000FF,
        "navy" => 0x000080FF,
        "teal" => 0x008080FF,
        _ => {
            let hex = input.strip_prefix('#').unwrap_or(input);
            let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
            let alpha = if hex.len() >= 8 { byte(6)? } else { 255 };
            u32::from_be_bytes([byte(0)?, byte(2)?, byte(4)?, alpha])
        }
    };
    Some(u32::to_be_bytes(rgba).map(|b| f32::from(b) / 255.))
}

/// AttachmentName, in enum order.
pub(crate) fn attachment_name(index: i32) -> &'static str {
    const NAMES: [&str; 46] = [
        "None", "IronSights", "DotSight", "HoloSight", "NightVisionSight", "AmmoSight", "ScopeSight", "StandardStock",
        "ExtendedStock", "RetractedStock", "LightweightStock", "HeavyStock", "RecoilReducingStock", "Foregrip", "Laser",
        "Flashlight", "AmmoCounter", "StandardBarrel", "ExtendedBarrel", "SoundSuppressor", "FlashHider", "MuzzleBrake",
        "MuzzleBooster", "StandardMagFMJ", "StandardMagAP", "StandardMagJHP", "ExtendedMagFMJ", "ExtendedMagAP",
        "ExtendedMagJHP", "DrumMagFMJ", "DrumMagAP", "DrumMagJHP", "LowcapMagFMJ", "LowcapMagAP", "LowcapMagJHP",
        "CylinderMag5", "CylinderMag6", "CylinderMag7", "CarbineBody", "RifleBody", "ShortBarrel", "ShotgunChoke",
        "ShotgunExtendedBarrel", "NoRifleStock", "ShotgunSingleShot", "ShotgunDoubleShot",
    ];
    usize::try_from(index).ok().and_then(|i| NAMES.get(i)).copied().unwrap_or("None")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{inventory::effects::index, test_support::Lobby};

    fn run(l: &mut Lobby, id: u32, line: &str) -> (bool, String) {
        let tokens = command_tokens(line);
        l.world.admin_command(&mut l.server, CommandSender::Player(id), tokens[0], &tokens[1..]).expect("known command")
    }

    async fn admins(count: usize) -> Lobby {
        let mut l = Lobby::new(count, Default::default()).await;
        for id in l.players.clone() {
            l.world.sessions.get_mut(&id).unwrap().permissions = u32::MAX.into();
        }
        l
    }

    #[tokio::test]
    async fn configs_and_custom_info_change_the_synchronized_state() {
        let mut l = admins(1).await;
        l.world.spawn_host(&mut l.server);
        let a = l.players[0];
        assert_eq!(run(&mut l, a, "sc friendly_fire toggle"), (true, "Done! Config [friendly_fire] has been set to [True]!".into()));
        assert!(l.world.auth.config.friendly_fire);
        let (net, component) = l.world.config_sync.expect("scene config");
        assert_eq!(l.world.get::<SyncConfig>(net, component).unwrap().flags & 1, 1);
        assert_eq!(run(&mut l, a, "setconfig spawn_protect_time 7").1, "Done! Config [spawn_protect_time] has been set to [7]!");
        assert_eq!(l.world.auth.config.spawn_protect_time, 7.);
        assert!(!run(&mut l, a, "setconfig pd_refresh_exit toggle").0);
        assert_eq!(run(&mut l, a, "setconfig nope 1"), (false, "Invalid config nope".into()));
        assert_eq!(run(&mut l, a, "config value missing").1, "Key <i>'missing'</i> is not present in the config!");
        assert!(!run(&mut l, a, "config value query_administrator_password").0);

        let player = l.world.player_id(a).unwrap();
        run(&mut l, a, &format!("cinfo {player}. hello there"));
        assert_eq!(l.world.ra_nick(a).custom.0.as_deref(), Some("hello there"));
        run(&mut l, a, &format!("cinfo {player}."));
        assert_eq!(l.world.ra_nick(a).custom.0, None);
        l.world.sessions.get_mut(&a).unwrap().permissions = 1;
        assert!(run(&mut l, a, "sc friendly_fire toggle").1.contains("ServerConfigs"));
    }

    #[tokio::test]
    async fn lockdown_filters_zones_and_expires() {
        let mut l = admins(1).await;
        l.world.spawn_host(&mut l.server);
        let a = l.players[0];
        let locked = |l: &Lobby, zone| {
            let mut doors = l.world.doors.list.iter().filter(|d| d.in_zone(zone));
            doors.all(|d| d.vars.locks & crate::layout::doors::lock::ADMIN_COMMAND != 0)
        };
        assert_eq!(run(&mut l, a, "ld entrance 5").1, "Locked down Entrance for 5 seconds.");
        assert!(locked(&l, 3) && !locked(&l, 1));
        l.world.update_doors(4.9);
        assert!(locked(&l, 3));
        l.world.update_doors(0.2);
        assert!(!locked(&l, 3));
        assert_eq!(run(&mut l, a, "lockdown").1, "Locked down the facility.");
        assert!(locked(&l, 1) && locked(&l, 4));
        assert_eq!(run(&mut l, a, "lockdown 0 -1").1, "Locked down the facility for -1 seconds.");
        assert!(!locked(&l, 1));
        assert_eq!(run(&mut l, a, "lockdown moon").1, "Specified zone is invalid.");
    }

    #[tokio::test]
    async fn commands_run_as_other_players_with_shared_permissions() {
        let mut l = admins(2).await;
        l.world.spawn_host(&mut l.server);
        let [a, b] = l.players[..] else { unreachable!() };
        let (pa, pb) = (l.world.player_id(a).unwrap(), l.world.player_id(b).unwrap());
        l.world.sessions.get_mut(&a).unwrap().permissions = 1 << 30;
        run(&mut l, a, &format!("runas {pb}. cinfo {pa}. x"));
        assert_eq!(l.world.ra_nick(a).custom.0, None);
        l.world.sessions.get_mut(&a).unwrap().permissions |= 1 << 14;
        assert_eq!(run(&mut l, a, &format!("runas {pb}. cinfo {pa}. x")).1, "Done! The request affected 1 player!");
        assert_eq!(l.world.ra_nick(a).custom.0.as_deref(), Some("x"));
        assert_eq!(l.world.sessions[&b].permissions, u64::from(u32::MAX));

        assert!(run(&mut l, b, "rcon !verify").1.starts_with("Running central server commands"));
        assert_eq!(run(&mut l, b, "sudo rnr").1, "Command \"rnr \" executed in server console!");
        assert_eq!(l.world.round.next_round, crate::round::NextRoundAction::Restart);
        assert_eq!(l.world.console_command(&mut l.server, &format!("/cinfo {pb}. y")).unwrap().split('#').next(), Some("CINFO"));
        assert_eq!(l.world.ra_nick(b).custom.0.as_deref(), Some("y"));
    }

    #[tokio::test]
    async fn candies_light_colors_and_attachments_reach_the_player() {
        let mut l = admins(1).await;
        l.world.spawn_host(&mut l.server);
        let a = l.players[0];
        let player = l.world.player_id(a).unwrap();
        assert_eq!(run(&mut l, a, "ccolor 255 0 51").1, "You need to be alive to run this command!");
        l.set_role(a, Role::ClassD);
        assert_eq!(run(&mut l, a, &format!("candy {player}. pink")).1, "Done! The request affected 1 player!");
        assert!(!run(&mut l, a, &format!("candy {player}. none")).0);
        let bag = l.world.inventory(a).unwrap().items.iter().find(|(_, i)| i.kind == crate::inventory::ItemType::SCP330);
        assert!(bag.is_some());

        assert_eq!(run(&mut l, a, "ccolor 255 0 51"), (true, "Done!".into()));
        let position = l.server.identity(a).unwrap().position;
        let room = l.world.layout.room_at(position).unwrap();
        let light = l.world.closest_light(room, position).unwrap();
        let (reference, ..) = l.world.light_info(light);
        let color = |l: &Lobby| {
            l.world.get::<crate::state::RoomLight>(reference.net_id, reference.component_index.into()).unwrap().color
        };
        assert_eq!(color(&l), [1., 0., 0.2, 1.]);
        run(&mut l, a, "ccolor");
        assert_eq!(color(&l), [0.; 4]);

        assert_eq!(run(&mut l, a, "forceatt 1").1, "You are not holding any firearm.");
        let gun = l.world.server_add_item(&mut l.server, a, crate::inventory::ItemType::GunE11SR).unwrap();
        l.world.server_select_item(&mut l.server, a, gun);
        assert!(run(&mut l, a, "forceatt").1.contains("IronSights (<color=red>1</color>)"));
        assert!(run(&mut l, a, "forceatt 2+4").1.starts_with("Successfully assigned code: 6 (validated: "));
        assert_eq!(l.world.held_attachments(a).unwrap().0 & 7, 2);
    }

    #[tokio::test]
    async fn danger_lists_damage_and_encounters_for_twenty_seconds() {
        let mut l = admins(2).await;
        l.world.spawn_host(&mut l.server);
        let [a, b] = l.players[..] else { unreachable!() };
        let player = l.world.player_id(a).unwrap();
        l.set_role(a, Role::ClassD);
        l.set_role(b, Role::Scp173);
        let danger = |l: &mut Lobby| run(l, a, &format!("danger {player}."));
        assert_eq!(danger(&mut l).1, "The specified player does not have SCP-1853 active.");
        l.world.server_set_effect(a, index::SCP1853, 1);
        l.world.update_item_effects(&mut l.server, 0.02);
        // 12 damage: one step and 2 left over; 9 more reach the next step.
        for (damage, stacks) in [(12., 0.25), (9., 0.5)] {
            let handler = crate::damage::DamageHandler::custom_reason("x", damage);
            l.world.deal_damage(&mut l.server, a, handler);
            l.world.update_item_effects(&mut l.server, 0.02);
            let text = danger(&mut l).1;
            assert!(text.contains(&format!("PlayerDamagedDanger:</color> {stacks} danger stacks")), "{text}");
        }
        assert_eq!(l.world.effect(a, index::SCP1853), 6);
        // An SCP right in front of the player.
        let there = l.server.identity(a).unwrap().position;
        l.server.identity_mut(b).unwrap().position = [there[0], there[1], there[2] + 3.];
        let camera = l.world.camera_pose(&l.server, a).unwrap().0;
        l.look_along(a, camera, rapier3d::prelude::Vector::z());
        l.world.update_item_effects(&mut l.server, 0.02);
        assert!(danger(&mut l).1.contains("ScpEncounterDanger:</color> 1 danger stacks"));
        l.set_role(b, Role::Spectator);
        l.world.inventory.usables.time += 20.5;
        l.world.update_item_effects(&mut l.server, 0.02);
        assert_eq!(l.world.effect(a, index::SCP1853), 4);
        assert!(danger(&mut l).1.ends_with("x1</color> stat boost."));
    }

    #[tokio::test]
    async fn stare_simulates_observers_until_it_runs_out() {
        let mut l = admins(1).await;
        l.world.spawn_host(&mut l.server);
        let a = l.players[0];
        l.set_role(a, Role::Scp096);
        assert!(run(&mut l, a, "stare 5").1.contains("ENRAGE"));
        l.set_role(a, Role::ClassD);
        assert_eq!(run(&mut l, a, "stare 5"), (true, String::new()));
        assert_eq!(run(&mut l, a, "grapple").1, "No nearby dummy SCP-953s charging in fox hunt found.");
        l.set_role(a, Role::Spectator);
        assert_eq!(run(&mut l, a, "grapple").1, "Provided target is not grapple-able.");
    }

    #[tokio::test]
    async fn outlines_are_added_and_removed_by_id() {
        let mut l = admins(2).await;
        l.world.spawn_host(&mut l.server);
        let [a, b] = l.players[..] else { unreachable!() };
        l.set_role(b, Role::ClassD);
        let id = l.world.get::<crate::state::ReferenceHub>(b, 16).unwrap().id.0;
        assert_eq!(parse_color("#FF000080"), Some([1., 0., 0., 128. / 255.]));
        assert_eq!(parse_color("nope"), None);
        assert_eq!(
            run(&mut l, a, &format!("outline add {id}. 5 lime 3.5 0 True false")).1,
            "Given outline to 1/1 players with ids (0)"
        );
        assert_eq!(l.outgoing(a, "Effects.Outlines.OutlineAddMessage").len(), 1);
        assert!(l.world.sees_outline(a, b));
        assert_eq!(run(&mut l, a, &format!("outline remove {id}. 7")).1, "Removed outline from 0/1 players");
        assert_eq!(run(&mut l, a, &format!("outline remove {id}. 0")).1, "Removed outline from 1/1 players");
        assert!(!l.world.sees_outline(a, b));
        assert_eq!(run(&mut l, a, "outline remove 1. x").1, "Unable to parse id: given x");
        assert!(run(&mut l, a, "outline add 1.").1.starts_with("To execute this command provide 7 arguments!"));
    }
}
