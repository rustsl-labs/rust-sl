//! Shared and game console commands that control the server process.
use super::{
    commands::{require, Reply},
    *,
};
use sl_mirror::NetworkMessage;
use crate::round::{exit_action, NextRoundAction, RoundEvent, RoundRestartMessage};

/// PlayerPermissions.ServerConsoleCommands.
const CONSOLE: usize = 16;
/// RedirectCommand.ScheduleShutdown.
const REDIRECT_SHUTDOWN: f32 = 5.;
/// boot.config and the header of the serialized files.
const BUILD_GUID: &str = "1f1ff6fa26f2440094665ec4f7770c8a";
const UNITY_VERSION: &str = "6000.4.11f1";
pub(crate) const BUILD_TIMESTAMP: &str = "2026-12-19 22:11:24Z";

impl World {
    /// Commands of both RemoteAdminCommandHandler and GameConsoleCommandHandler.
    /// `n` is None for the server console.
    pub(super) fn server_command(&mut self, srv: &mut Server, n: Option<u32>, command: &str, args: &[&str]) -> Option<Reply> {
        let bits = self.sender_permissions(n);
        Some(match command {
            "nextround" => require(bits, &[CONSOLE]).map(|()| self.next_round_text()),
            "restartnextround" => require(bits, &[CONSOLE]).map(|()| self.restart_next_round()),
            "stopnextround" => require(bits, &[CONSOLE]).and_then(|()| self.stop_next_round(args)),
            "softrestart" => require(bits, &[CONSOLE]).map(|()| {
                self.round.next_round = NextRoundAction::Restart;
                self.round.restart_pending = true;
                "Server will softly restart in a couple of seconds.".into()
            }),
            "redirect" => require(bits, &[CONSOLE]).and_then(|()| self.redirect_players(srv, args)),
            "subscribe" | "unsubscribe" => self.feed_command(n, bits, command, args),
            "quit" => {
                let query = self.query_sender().is_some();
                if (n.is_some() || query) && !args.first().is_some_and(|a| a.eq_ignore_ascii_case("-y")) {
                    let leave = if query { "\nTo disconnect from query use \"disconnect\" command." } else { "" };
                    return Some(Err(format!("[WARNING] This command stops the entire server. It doesn't disconnect you from the server.\nTo confirm server shutdown add \"-y\" argument.{leave}")));
                }
                require(bits, &[CONSOLE]).map(|()| {
                    self.round.events.push(exit_action::SHUTDOWN);
                    self.round.events.push(RoundEvent::Quit { restart: false });
                    "<size=50>GOODBYE!</size>".into()
                })
            }
            "uptime" => Ok(format!("Server uptime: {} seconds, {} rounds.", self.uptime, self.round.uptime_rounds)),
            "tps" => {
                let tps = (1. / self.smooth_delta).round_ties_even();
                Ok(format!("TPS: {tps}/{}", self.auth.config.server_tickrate))
            }
            "buildinfo" => Ok(self.build_info()),
            "perm" => Ok(self.permission_list(n)),
            _ => return None,
        })
    }

    /// SubscribeCommand and UnsubscribeCommand.
    pub(super) fn feed_command(&mut self, n: Option<u32>, bits: u64, command: &str, args: &[&str]) -> Reply {
        if args.len() != 1 {
            return Err(format!("Usage: {command} <feed>\nAvailable feeds: console/log/all"));
        }
        let subscribe = command == "subscribe";
        if subscribe {
            require(bits, &[29])?;
        }
        if n.is_none() {
            if let Some(reply) = self.query.feed(subscribe, args[0], require(bits, &[CONSOLE])) {
                return reply;
            }
        }
        if !subscribe {
            return self.logs.unsubscribe(n, args[0]);
        }
        self.logs.subscribe(n, args, require(bits, &[CONSOLE]))
    }

    /// NextRoundCommand.
    fn next_round_text(&self) -> String {
        match (self.round.next_round, self.round.redirect_port) {
            (NextRoundAction::Restart, _) => "Server will RESTART.".into(),
            (NextRoundAction::Shutdown, 0) => "Server will SHUTDOWN.".into(),
            (NextRoundAction::Shutdown, port) => {
                format!("Server will SHUTDOWN and all players will be redirected to port {port}.")
            }
            (NextRoundAction::DoNothing, _) => "Round will normally restart.".into(),
        }
    }
    /// RestartNextRoundCommand.
    fn restart_next_round(&mut self) -> String {
        if self.round.next_round == NextRoundAction::Restart {
            self.round.events.push(exit_action::RESET);
            self.round.next_round = NextRoundAction::DoNothing;
            "Server WON'T restart after next round.".into()
        } else {
            self.round.events.push(exit_action::RESTART);
            self.round.next_round = NextRoundAction::Restart;
            "Server WILL restart after next round.".into()
        }
    }
    /// StopNextRoundCommand.
    fn stop_next_round(&mut self, args: &[&str]) -> Reply {
        let round = &mut self.round;
        if let Some(arg) = args.first() {
            let port = arg.trim().parse::<u16>();
            let port = port.map_err(|_| "First argument, if set, must be a valid port number.")?;
            if port == round.redirect_port {
                return Ok(format!("Server is already set to redirect players to port {port}."));
            }
            round.redirect_port = port;
        } else {
            round.redirect_port = 0;
        }
        if round.next_round == NextRoundAction::Shutdown && round.redirect_port == 0 {
            round.events.push(exit_action::RESET);
            round.next_round = NextRoundAction::DoNothing;
            return Ok("Server WON'T stop after next round.".into());
        }
        round.events.push(exit_action::SHUTDOWN);
        round.next_round = NextRoundAction::Shutdown;
        let redirect = match round.redirect_port {
            0 => String::new(),
            port => format!(" and players will be redirected to port {port}"),
        };
        Ok(format!("Server WILL stop after next round{redirect}."))
    }
    /// RedirectCommand.
    fn redirect_players(&mut self, srv: &mut Server, args: &[&str]) -> Reply {
        let port = match args {
            [port] => port.trim().parse::<u16>().ok(),
            _ => None,
        };
        let port = port.ok_or("First argument must be a valid port number.")?;
        self.round.events.push(RoundEvent::DelayConnections);
        self.round.events.push(exit_action::SHUTDOWN);
        let mut w = sl_mirror::NetworkWriter::new();
        RoundRestartMessage::redirect(port, 0.).pack(&mut w).map_err(|e| e.to_string())?;
        self.send_authenticated(srv, &w);
        self.round.quit_in = Some(REDIRECT_SHUTDOWN);
        Ok(format!("Players have been redirected to port {port}. Server will shutdown in a couple of seconds."))
    }

    /// BuildInfoCommand.BuildInfoString of a public beta build. The server
    /// guidelines call any change to the stock server a modification.
    fn build_info(&self) -> String {
        format!(
            "Build info:\nGame version: {}\nPreauth version: 15.0.0\nBackward compatibility: False\n\
             Build timestamp: {BUILD_TIMESTAMP}\nBuild type: PublicBeta\nHoliday type: None\n\
             Always accept release builds: False\nBuild GUID: {BUILD_GUID}\nUnity version: {UNITY_VERSION}\n\n\
             Private beta: False\nPublic beta: True\nRelease candidate: False\nStreaming allowed: True\n\
             Headless: True\nModded: True",
            crate::wire::VERSION
        )
    }
    /// PingCommand.
    fn ping_text(&self, srv: &Server, n: Option<u32>, bits: u64, args: &[&str]) -> Reply {
        let (id, label) = match args {
            [] => (n.ok_or("This command is only available for players!")?, "Your ping"),
            [player] => {
                require(bits, &[14])?;
                let player: i32 = player.trim().parse().map_err(|_| "Invalid player id!")?;
                let id = self.hub_ids().into_iter().find(|&id| self.player_id(id) == Some(player));
                (id.ok_or("Invalid player id!")?, "Ping")
            }
            _ => return Err("Too many arguments! (expected 0 or 1)".into()),
        };
        let Some(session) = self.sessions.get(&id).filter(|s| !s.dummy) else {
            return Err("This command is not available for the host!".into());
        };
        Ok(format!("{label}: {}ms", self.ping(srv, session.conn)))
    }
    pub(crate) fn ping(&self, srv: &Server, conn: sl_core::ConnId) -> u32 {
        // LiteNetPeer.Ping is half of the round trip.
        let rtt = srv.connection(conn).map_or(0., |c| c.rtt.value);
        (rtt * 500.) as u32 * 2
    }

    /// PermCommand.
    fn permission_list(&self, n: Option<u32>) -> String {
        let session = n.map(|id| &self.sessions[&id]);
        let group = session.and_then(|s| s.group.as_ref()).map(|(_, g)| g);
        let power = match session {
            None => self.sender_kick_power(None),
            Some(s) if s.global_kick => u8::MAX,
            Some(_) => group.map_or(0, |g| g.kick_power),
        };
        let required = match session {
            None => "N/A".into(),
            Some(_) => group.map_or(0, |g| g.required_kick_power).to_string(),
        };
        let bits = self.sender_permissions(n);
        let mut text = format!("Your kick power: {power}\nKick power required to kick you: {required}\nYour permissions:");
        for (i, name) in permissions::NAMES.iter().enumerate() {
            let value = 1u64 << i;
            let star = if permissions::access(value).0 { "*" } else { "" };
            let granted = if bits & value != 0 { "YES" } else { "NO" };
            write!(text, "\n{name}{star} ({value}): {granted}").unwrap();
        }
        text
    }

    /// Commands registered only by RemoteAdminCommandHandler.
    pub(super) fn remote_server_command(&self, srv: &Server, n: Option<u32>, command: &str, args: &[&str]) -> Option<Reply> {
        let bits = self.sender_permissions(n);
        Some(match command {
            "wiki" => Ok("Wiki page has been opened.".into()),
            "ping" => self.ping_text(srv, n, bits, args),
            _ => return None,
        })
    }

    /// GameConsoleCommandHandler.
    pub(crate) fn game_console_command(&mut self, srv: &mut Server, n: Option<u32>, name: &str, args: &[&str]) -> Option<Reply> {
        const SHARED: [&str; 8] =
            ["echo", "hello", "help", "noop", "players", "refreshcommands", "audiopooldebug", "stripdown"];
        let command = permissions::node(&permissions::handlers().console, name)?.command.to_ascii_lowercase();
        if let Some(reply) = self.console_only_command(srv, n, &command, args) {
            return Some(reply);
        }
        if let Some(reply) = self.server_command(srv, n, &command, args) {
            return Some(reply);
        }
        if command == "config" {
            let bits = self.sender_permissions(n);
            return Some(self.config_command(n, bits, args));
        }
        if SHARED.contains(&command.as_str()) {
            return self.shared_command(srv, n, &command, args, false);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_support::Lobby, Game};

    fn console(l: &mut Lobby, line: &str) -> String {
        l.world.console_command(&mut l.server, line).unwrap()
    }

    #[tokio::test]
    async fn the_next_round_can_stop_and_redirect_the_server() {
        let mut l = Lobby::new(1, Default::default()).await;
        l.world.spawn_host(&mut l.server);
        assert_eq!(console(&mut l, "nr"), "Round will normally restart.");
        assert_eq!(console(&mut l, "rnr"), "Server WILL restart after next round.");
        assert_eq!(console(&mut l, "/rnr"), "RNR#Server WON'T restart after next round.");
        assert_eq!(console(&mut l, "snr x"), "First argument, if set, must be a valid port number.");
        assert_eq!(
            console(&mut l, "snr 7778"),
            "Server WILL stop after next round and players will be redirected to port 7778."
        );
        assert_eq!(console(&mut l, "snr 7778"), "Server is already set to redirect players to port 7778.");
        assert_eq!(
            console(&mut l, "nextround"),
            "Server will SHUTDOWN and all players will be redirected to port 7778."
        );
        l.drain();
        l.world.server_restart_round(&mut l.server);
        let conn = l.conn(l.players[0]);
        let sent: Vec<_> = std::iter::from_fn(|| l.server.pop_outgoing(conn, 4)).collect();
        let redirect = [2, 0x62, 0x1e, 0];
        assert!(sent.iter().any(|b| b.windows(4).any(|w| w == redirect)), "{sent:?}");
        let events = l.world.take_round_events();
        let output = |code| RoundEvent::Output(code);
        assert_eq!(
            events,
            [output(22), output(19), output(20), RoundEvent::RestartTriggered, output(20), RoundEvent::Quit { restart: true }]
        );
        // Without a port the command toggles.
        assert_eq!(console(&mut l, "snr"), "Server WON'T stop after next round.");
        assert_eq!(console(&mut l, "snr"), "Server WILL stop after next round.");
    }

    #[tokio::test]
    async fn redirect_shuts_the_server_down_after_five_seconds() {
        let mut l = Lobby::new(1, Default::default()).await;
        l.world.spawn_host(&mut l.server);
        let a = l.players[0];
        assert!(l.world.server_command(&mut l.server, Some(a), "redirect", &["1"]).unwrap().is_err());
        l.drain();
        assert_eq!(console(&mut l, "rstop"), "First argument must be a valid port number.");
        console(&mut l, "rstop 7779");
        assert_eq!(l.outgoing(a, "RoundRestarting.RoundRestartMessage").len(), 1);
        assert_eq!(l.world.take_round_events(), [RoundEvent::DelayConnections, RoundEvent::Output(20)]);
        l.world.update_round(&mut l.server, 4.9);
        assert!(l.world.take_round_events().is_empty());
        l.world.update_round(&mut l.server, 0.2);
        assert_eq!(l.world.take_round_events(), [RoundEvent::Quit { restart: false }]);
    }

    #[tokio::test]
    async fn console_commands_report_and_control_the_process() {
        let mut l = Lobby::new(1, Default::default()).await;
        l.world.spawn_host(&mut l.server);
        let a = l.players[0];
        assert!(console(&mut l, "itemlist").contains("ITEM#013 : GunCOM15\n"));
        assert!(!console(&mut l, "itemlist").contains("Snowball"));
        assert!(console(&mut l, "rolelist").contains("Role #001 : ClassD - \"Class-D Personnel\"\n"));
        assert!(console(&mut l, "buildinfo").contains("\nBuild type: PublicBeta\n"));
        assert!(console(&mut l, "perm").contains("\nServerConsoleCommands* (65536): YES"));
        l.world.smooth_delta = 1. / 59.7;
        assert_eq!(console(&mut l, "/tps"), "TPS#TPS: 60/60");
        // An alias of buildinfo wins over VersionCommand.
        assert!(console(&mut l, "/version").starts_with("VERSION#Build info:"));
        assert_eq!(console(&mut l, "/ping"), "PING#This command is only available for players!");
        let player = l.world.player_id(a).unwrap();
        assert_eq!(console(&mut l, &format!("/ping {player}")), "PING#Ping: 0ms");
        assert!(console(&mut l, "echo hi").contains("hi"));
        assert_eq!(console(&mut l, "idle e"), "You can't enable the idle mode when players are connected to the server.");
        console(&mut l, "idle f");
        assert_eq!(l.world.take_round_events(), [RoundEvent::Idle(true)]);
        l.world.sessions.get_mut(&a).unwrap().permissions = 1 << CONSOLE;
        let quit = |l: &mut Lobby, args: &[&str]| l.world.server_command(&mut l.server, Some(a), "quit", args).unwrap();
        assert!(quit(&mut l, &[]).unwrap_err().starts_with("[WARNING]"));
        assert!(quit(&mut l, &["-y"]).is_ok());
        assert_eq!(l.world.take_round_events(), [RoundEvent::Output(20), RoundEvent::Quit { restart: false }]);
    }
}
