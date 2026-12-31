//! Commands shared by the game console and Remote Admin.
use super::*;
use crate::join::command_tokens;
use sl_plugin::{api::Player, command::CommandOrigin};

/// HelpCommand.GetCommandList.
fn command_list(commands: &[permissions::Node], header: &str) -> String {
    let mut out = header.to_string();
    for cmd in commands.iter().filter(|c| !c.hidden) {
        write!(out, "\n{} - {}", cmd.command, cmd.description).unwrap();
        if !cmd.aliases.is_empty() {
            write!(out, " - Aliases: {}", cmd.aliases.join(", ")).unwrap();
        }
    }
    out
}
/// HelpCommand of one command handler.
pub(super) fn help(args: &[&str], commands: &[permissions::Node]) -> Result<String, String> {
    let Some((name, rest)) = args.split_first() else {
        return Ok(command_list(commands, "Command list:"));
    };
    let mut cmd = permissions::node(commands, name).ok_or_else(|| format!("Help for {name} isn't available!"))?;
    let mut path = cmd.command.clone();
    for name in rest {
        let Some(sub) = cmd.commands.as_deref().and_then(|c| permissions::node(c, name)) else {
            break;
        };
        cmd = sub;
        write!(path, " {}", cmd.command).unwrap();
    }
    let mut text = format!("{path} - {}", cmd.description);
    if !cmd.aliases.is_empty() {
        write!(text, "\nAliases: {}", cmd.aliases.join(", ")).unwrap();
    }
    if let Some(commands) = &cmd.commands {
        text += &command_list(commands, "\nSubcommand list:");
    }
    write!(text, "\nImplemented in: Northwood.SCPSL:{}", cmd.class).unwrap();
    Ok(text)
}

/// AudioSourcePoolManager.ProcessConsoleCommand. This server never plays its
/// sounds, so its pool stays empty.
fn audio_pool(force_update: bool) -> String {
    let freed = if force_update { "-- Returning free audio sources to the pool --\n" } else { "" };
    format!(
        "{freed}POOLABLE AUDIO SYSTEM DATA\n\nThis scene:\n  Active total: 0\n  Active and locked: 0\n  Active and awaiting recycling: 0\n  Active and awaiting removal: 0\n  Available in pool: 0\n\nTotal game session turnover:\n  New instantiations: 0\n  Recycled from pool: 0\n  Null rejections: 0\n  Destroyed during scene swaps: 0\n\nSingleton status: Active\n"
    )
}

impl World {
    pub(crate) fn client_command(&mut self, srv: &mut Server, id: u32, line: &str) {
        let tokens = command_tokens(line.trim().trim_start_matches('.'));
        let Some((&name, args)) = tokens.split_first() else {
            return;
        };
        let reply = self.run_command(srv, Some(id), CommandOrigin::ClientConsole, name, args, |world, srv, name, args| {
            Some(match world.dot_command(srv, id, &name.to_ascii_lowercase(), args)? {
                Ok(text) => (true, text),
                Err(text) => (false, text),
            })
        });
        match reply {
            Some((true, text)) => self.game_console(srv, id, &text, "green"),
            Some((false, text)) => self.game_console(srv, id, &text, "magenta"),
            None => self.game_console(srv, id, "Command not found.", "red"),
        }
    }
    fn dot_command(&mut self, srv: &mut Server, id: u32, name: &str, args: &[&str]) -> Option<Result<String, String>> {
        match name {
            "ow" | "overwatch" | "ovr" => Some(self.dot_overwatch(srv, id, args)),
            "groups" => Some(self.groups_text(Some(id))),
            "isrust" => Some(Ok(isrust::reply())),
            _ => self.shared_command(srv, Some(id), name, args, true),
        }
    }
    /// Shows or hides a badge if the plugins agree.
    fn show_badge(
        &mut self,
        srv: &mut Server,
        id: u32,
        visible: bool,
        done: &str,
        change: impl FnOnce(&mut Self, &mut Server),
    ) -> std::result::Result<String, String> {
        let player = Player(id);
        if !allowed!(self, srv, PlayerChangingBadge { player, visible }) {
            return Err("A plugin does not allow this.".into());
        }
        change(self, srv);
        tell!(self, srv, PlayerChangedBadge { player, visible });
        Ok(done.into())
    }

    /// `ServerRoles.TryHideTag`: hides whatever badge somebody shows. False if there is none.
    pub(crate) fn try_hide_tag(&mut self, srv: &mut Server, id: u32) -> Result<bool, String> {
        let Some(roles) = self.get::<ServerRoles>(id, 0) else { return Ok(false) };
        let text = roles.text.0.clone().filter(|t| !t.is_empty());
        let global = roles.badge.0.as_ref().is_some_and(|b| !b.is_empty());
        let Some(session) = self.sessions.get(&id) else { return Ok(false) };
        let hidden = match (text, session.global_text.clone().filter(|_| global)) {
            (Some(text), _) => Some((global || text.starts_with('[') && text.ends_with(']'), text)),
            (None, Some(text)) => Some((true, text)),
            (None, None) if session.bypass_bans => None,
            _ => return Ok(false),
        };
        self.show_badge(srv, id, false, "", |world, srv| {
            let roles = world.edit::<ServerRoles>(id, 0, 7);
            (roles.text, roles.color, roles.badge) = (crate::state::Text(None), crate::state::Text(None), crate::state::Text(None));
            if let Some(session) = world.sessions.get_mut(&id) {
                session.hidden = None;
            }
            if let Some((global, text)) = hidden {
                world.hide_tag(srv, id, global, text, false);
            }
        })
        .map(|_| true)
    }
    /// `ServerRoles.RefreshLocalTag` and `RefreshGlobalTag`: shows the badge of somebody's group, or the one from the central servers.
    pub(crate) fn show_tag(&mut self, srv: &mut Server, id: u32, global: bool) -> Result<String, String> {
        if !global {
            return self.show_badge(srv, id, true, "Local tag refreshed.", |w, srv| w.refresh_local(srv, id, false));
        }
        if self.sessions.get(&id).is_none_or(|s| s.badge.is_none()) {
            return Err("You don't have a global tag.".into());
        }
        self.show_badge(srv, id, true, "Global tag refreshed.", |w, srv| w.set_badge(srv, id, true))
    }

    /// HelpCommand, with the commands of plugins.
    pub(super) fn help_command(&self, args: &[&str], commands: &[permissions::Node], client: bool) -> Result<String, String> {
        if let Some(text) = args.first().and_then(|name| self.plugin_help(name, client)) {
            return Ok(text);
        }
        let mut text = help(args, commands)?;
        if args.is_empty() {
            text += &self.plugin_command_list(client);
        }
        Ok(text)
    }

    pub(super) fn shared_command(
        &mut self,
        srv: &mut Server,
        n: Option<u32>,
        name: &str,
        args: &[&str],
        dot: bool,
    ) -> Option<Result<String, String>> {
        let session = n.and_then(|id| self.sessions.get(&id));
        let bits = self.sender_permissions(n);
        let access = permissions::access(bits).0;
        let in_game = "You must be in-game to use this command!";
        Some(match name {
            "hello" => Ok("Hello World!".into()),
            "audiopooldebug" | "audiopoolingdebug" => {
                Ok(audio_pool(args.first().is_some_and(|a| a.trim().eq_ignore_ascii_case("true"))))
            }
            "stripdown" if !dot => {
                super::commands::require(bits, &[15])
                    .and_then(|_| self.stripdown_command(srv, n, args))
            }
            "help" => {
                let handlers = permissions::handlers();
                self.help_command(args, if dot { &handlers.client } else { &handlers.ra }, dot)
            }
            "noop" => Ok(String::new()),
            "echo" if !access => Err("You don't have permissions to use this command!".into()),
            "echo" => Ok(format!("Echo response: {}", args.join(" "))),
            "contact" if !access && !session.is_some_and(|s| s.bypass_bans) => {
                Err("You don't have permissions to execute this command.".into())
            }
            "contact" => Ok(format!(
                "Contact email address: {}",
                self.auth.config.contact_email
            )),
            "srvcfg" => {
                let cfg = &self.auth.config;
                let password = self.password_authentication();
                let flag = |value| if value { "True" } else { "False" };
                // SrvCfgCommand.Execute accepts either ServerConsoleCommands or ServerConfigs.
                if session.is_some_and(|s| s.bypass_bans) || bits & ((1 << 16) | (1 << 18)) != 0 {
                    return Some(Ok(format!(
                        concat!("Extended server configuration:\nServer name: {}\nServer IP: {}\n",
                            "Current Server IP: {}\nServer port: {}\nServer pastebin ID: {}\n",
                            "Server max players: {}\nOnline mode: {}\nRA password authentication: {}\n",
                            "IP banning: {}\nWhitelist: {}\nQuery status: {} with port shift {}\n",
                            "Friendly fire: {}\nMap seed: {}\n"),
                        cfg.server_name, cfg.server_ip, srv.cfg.bind_address.ip(), srv.cfg.bind_address.port(),
                        cfg.serverinfo_pastebin_id, cfg.max_players, flag(cfg.online_mode), flag(password), flag(cfg.ip_banning),
                        flag(cfg.whitelist_enabled), flag(cfg.enable_query), cfg.query_port_shift,
                        flag(cfg.friendly_fire), cfg.map_seed
                    )));
                }
                Ok(format!("Basic server configuration:\nServer name: {}\nServer pastebin ID: {}\nServer max players: {}\nRA password authentication: {}\nOnline mode: {}\nWhitelist: {}\nFriendly fire: {}\n",cfg.server_name,cfg.serverinfo_pastebin_id,cfg.max_players,flag(password),flag(cfg.online_mode),flag(cfg.whitelist_enabled),flag(cfg.friendly_fire)))
            }
            "globaltag" | "gtag" | "gtg" | "gt" => {
                if let Some(id) = n {
                    self.show_tag(srv, id, true)
                } else {
                    Err(in_game.into())
                }
            }
            "showtag" | "tag" | "stag" | "st" | "sh" => {
                if let Some(id) = n {
                    self.show_tag(srv, id, false)
                } else {
                    Err(in_game.into())
                }
            }
            "hidetag" | "htag" | "ht" => {
                if let Some(id) = n {
                    if self.sessions[&id].hidden.is_some() {
                        Err("Your badge is already hidden.".into())
                    } else {
                        self.try_hide_tag(srv, id).and_then(|done| if done { Ok("Tag hidden.".into()) } else { Err("Your don't have any badge.".into()) })
                    }
                } else {
                    Err(in_game.into())
                }
            }
            "roundtime" if !dot => {
                let ms = (self.round_length(srv) * 1000.) as u64;
                if ms == 0 {
                    Err("The round has not started yet!".into())
                } else {
                    Ok(format!(
                        "Round time: {:02}:{:02}:{:02}.{:03}",
                        ms / 3600000 % 24,
                        ms / 60000 % 60,
                        ms / 1000 % 60,
                        ms % 1000
                    ))
                }
            }
            "players" if !dot => {
                if session.is_some_and(|s| s.permissions & (1 << 20) == 0) {
                    Err("You don't have permissions to execute this command.\nRequired permission: PlayerSensitiveDataAccess".into())
                } else {
                    let mut out = format!(
                        "<color=cyan>List of players ({}):</color>\n",
                        self.sessions.len()
                    );
                    for id in self
                        .hub_ids()
                        .into_iter()
                        .filter(|id| self.sessions.get(id).is_some_and(|s| !s.dummy))
                    {
                        let name = self.ra_nick(id).combined();
                        writeln!(
                            out,
                            "- {name}: {} [{}]",
                            self.sessions[&id].user.as_deref().unwrap_or("(no UserID)"),
                            self.player_id(id).unwrap()
                        )
                        .unwrap();
                    }
                    Ok(out)
                }
            }
            "refreshcommands" if !dot => {
                if session.is_some_and(|s| s.permissions & (1 << 16) == 0) {
                    Err("You don't have permissions to execute this command.\nRequired permission: ServerConsoleCommands".into())
                } else {
                    Ok("Successfully reloaded all commands!".into())
                }
            }
            _ => return None,
        })
    }
    fn dot_overwatch(
        &mut self,
        srv: &mut Server,
        id: u32,
        args: &[&str],
    ) -> Result<String, String> {
        let current = self.ra_role(id) == Role::Overwatch;
        let enable = match args.first() {
            None => !current,
            Some(arg) => {
                crate::round::command_mode(arg).ok_or("SYNTAX: overwatch [enable/disable]")?
            }
        };
        let state = if enable { "enabled" } else { "disabled" };
        if current == enable {
            return Ok(format!("Overwatch mode is already {state}."));
        }
        if enable && self.sessions[&id].permissions & (1 << 12) == 0 {
            return Err("You don't have permissions to execute this command.\nRequired permission: Overwatch".into());
        }
        self.set_overwatch(srv, id, enable);
        Ok(format!("Overwatch mode has been {state}."))
    }
}

#[test]
fn help_walks_the_subcommands_of_each_handler() {
    let handlers = permissions::handlers();
    let text = help(&["PM", "gr", "info", "x"], &handlers.ra).unwrap();
    assert_eq!(
        text,
        "permissionsmanagement group info - Displays group info.\nImplemented in: Northwood.SCPSL:CommandSystem.Commands.RemoteAdmin.PermissionsManagement.Group.InfoCommand"
    );
    let text = help(&["outline"], &handlers.ra).unwrap();
    assert!(text.starts_with("outline - Outline base command\nAliases: outlineeffect\nSubcommand list:\nadd - "));
    assert!(help(&[], &handlers.console).unwrap().contains("\nseed - "));
    assert_eq!(help(&["seed"], &handlers.client).unwrap_err(), "Help for seed isn't available!");
}

#[test]
fn debug_commands_report_an_empty_process() {
    assert!(audio_pool(true).starts_with("-- Returning free audio sources to the pool --\nPOOLABLE AUDIO SYSTEM DATA\n\nThis scene:"));
    assert!(audio_pool(false).ends_with("\n\nSingleton status: Active\n"));
}
