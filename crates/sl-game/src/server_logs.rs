//! ServerLogs: the round log files and the `subscribe` data feeds.
use crate::{
    damage::{DamageHandler, Footprint},
    join::role_name,
    World,
};
use sl_core::Server;
use std::collections::BTreeSet;
use time::OffsetDateTime;

/// ServerLogs.ServerLogType.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Type {
    ConnectionUpdate,
    GameChanging,
    Misc,
    KillLog,
    GameEvent,
    InternalMessage,
    AuthRateLimit,
    Teamkill,
    Suicide,
    AdminChat,
    Query,
}
/// ServerLogs.Modules.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Module {
    Warhead,
    Networking,
    ClassChange,
    Permissions,
    Administrative,
    GameLogic,
    DataAccess,
    Detector,
    Throwable,
    Door,
}
impl Type {
    /// Txt.
    fn text(self) -> &'static str {
        match self {
            Self::ConnectionUpdate => "Connection update",
            Self::GameChanging => "Remote Admin",
            Self::Misc => "Remote Admin - Misc",
            Self::KillLog => "Kill",
            Self::GameEvent => "Game Event",
            Self::InternalMessage => "Internal",
            Self::AuthRateLimit => "Auth Rate Limit",
            Self::Teamkill => "Teamkill",
            Self::Suicide => "Suicide",
            Self::AdminChat => "AdminChat",
            Self::Query => "Query",
        }
    }
}
impl Module {
    /// Modulestxt.
    fn text(self) -> &'static str {
        match self {
            Self::Warhead => "Warhead",
            Self::Networking => "Networking",
            Self::ClassChange => "Class change",
            Self::Permissions => "Permissions",
            Self::Administrative => "Administrative",
            Self::GameLogic => "Game logic",
            Self::DataAccess => "Data access",
            Self::Detector => "FF Detector",
            Self::Throwable => "Throwable",
            Self::Door => "Door",
        }
    }
}

/// What the process appends to `ServerLogs/<port>/`.
#[derive(Clone, Debug, PartialEq)]
pub enum LogOutput {
    /// StartLogging: a new `Round <time>.txt`.
    Start(String),
    Line(String),
    /// MetricsAggregator: a `Metrics/<port>/Round <time>.json`.
    Metrics { name: String, text: String },
}

/// `now`, in local time where the platform tells the offset.
pub(crate) fn now() -> OffsetDateTime {
    #[cfg(test)]
    if crate::chance::SEEDED.with_borrow(|rng| rng.is_some()) {
        return crate::chance::utc();
    }
    OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc())
}
/// TimeBehaviour.Rfc3339Time.
pub(crate) fn stamp(t: OffsetDateTime) -> String {
    let (h, m, _) = t.offset().as_hms();
    let zone = match t.offset().is_utc() {
        true => "Z".into(),
        false => {
            let sign = if t.offset().is_negative() { '-' } else { '+' };
            format!(" {sign}{:02}:{:02}", h.abs(), m.abs())
        }
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}{zone}",
        t.year(),
        t.month() as u8,
        t.day(),
        t.hour(),
        t.minute(),
        t.second(),
        t.millisecond()
    )
}

#[derive(Default)]
pub(crate) struct ServerLogs {
    output: Vec<LogOutput>,
    /// Lines not yet printed on LiveLogOutput.
    pending: Vec<String>,
    /// LiveLogOutput: subscribed hubs and the server console.
    live: BTreeSet<u32>,
    console_live: bool,
    /// ServerConsole.ConsoleOutputs.
    console: BTreeSet<u32>,
}
impl ServerLogs {
    /// ServerLogs.AddLog.
    pub(crate) fn add(&mut self, module: Module, kind: Type, text: &str) {
        // The longest type and module names are 19 and 14 characters.
        let line = format!("{} | {:<19} | {:<14} | {text}", stamp(now()), kind.text(), module.text());
        self.pending.push(line.clone());
        self.output.push(LogOutput::Line(line));
    }

    pub(crate) fn push(&mut self, output: LogOutput) {
        self.output.push(output);
    }

    /// ServerLogs.StartLogging, from CharacterClassManager.Start of the host.
    pub(crate) fn start(&mut self) {
        let t = now();
        self.output.push(LogOutput::Start(format!(
            "Round {:04}-{:02}-{:02} {:02}.{:02}.{:02}.txt",
            t.year(),
            t.month() as u8,
            t.day(),
            t.hour(),
            t.minute(),
            t.second()
        )));
        for text in [
            "Started logging.".into(),
            format!("Game version: {}.", crate::wire::VERSION),
            "Build type: PublicBeta.".into(),
            format!("Build timestamp: {}.", crate::join::BUILD_TIMESTAMP),
            "Headless: True.".into(),
        ] {
            self.add(Module::GameLogic, Type::InternalMessage, &text);
        }
    }

    /// The scene reloads; players leave with their subscriptions.
    pub(crate) fn carry(self) -> Self {
        Self { live: Default::default(), console: Default::default(), ..self }
    }

    pub(crate) fn forget(&mut self, id: u32) {
        self.live.remove(&id);
        self.console.remove(&id);
    }

    /// SubscribeCommand after the ServerLogLiveFeed check. `console` is the
    /// ServerConsoleCommands check.
    pub(crate) fn subscribe(&mut self, n: Option<u32>, args: &[&str], console: Result<(), String>) -> Result<String, String> {
        const TAKEN: &str = "You are already subscribed to this feed.";
        const LOCAL: &str = "Console feed is not available for server or client console.";
        let feed = args[0].to_lowercase();
        match (feed.as_str(), n) {
            ("console", Some(id)) if self.console.contains(&id) => Err(TAKEN.into()),
            ("console" | "all", None) => Err(LOCAL.into()),
            ("console", Some(id)) => {
                console?;
                self.console.insert(id);
                Ok("Subscribed to console feed.".into())
            }
            ("log", n) => {
                let new = match n {
                    Some(id) => self.live.insert(id),
                    None => !std::mem::replace(&mut self.console_live, true),
                };
                if new { Ok("Subscribed to log feed.".into()) } else { Err(TAKEN.into()) }
            }
            ("all", Some(id)) => {
                console?;
                self.console.insert(id);
                self.live.insert(id);
                Ok("Subscribed to all feeds.".into())
            }
            _ => Err("Invalid feed name.".into()),
        }
    }

    /// UnsubscribeCommand.
    pub(crate) fn unsubscribe(&mut self, n: Option<u32>, feed: &str) -> Result<String, String> {
        let console = |logs: &mut Self| n.is_some_and(|id| logs.console.remove(&id));
        let log = |logs: &mut Self| match n {
            Some(id) => logs.live.remove(&id),
            None => std::mem::take(&mut logs.console_live),
        };
        let removed = match feed.to_lowercase().as_str() {
            "console" => console(self).then_some("Unsubscribed from console feed."),
            "log" => log(self).then_some("Unsubscribed from log feed."),
            "all" => {
                console(self);
                log(self);
                Some("Unsubscribed from all feeds.")
            }
            _ => return Err("Invalid feed name.".into()),
        };
        removed.map(Into::into).ok_or_else(|| "You are not subscribed to that feed.".into())
    }
}

impl World {
    pub(crate) fn log(&mut self, module: Module, kind: Type, text: &str) {
        self.logs.add(module, kind, text);
    }

    /// Misc.LoggedNameFromFootprint.
    pub(crate) fn footprint_name(&self, footprint: &Footprint) -> String {
        if let Some(id) = footprint.hub.filter(|id| self.sessions.contains_key(id)) {
            return self.logged_name(id);
        }
        format!("{} ({})", footprint.nickname.as_deref().unwrap_or_default(), self.departed_user(footprint.net_id))
    }

    /// DeathLogger.HandleDeath, before the victim's role changes.
    pub(crate) fn log_death(&mut self, id: u32, handler: &DamageHandler) {
        let role = self.current_role(id).map_or(crate::roles::RoleTypeId::None, |r| r.role);
        let mut text = format!("{}, playing as {}, ", self.logged_name(id), role_name(role));
        let attacker = &handler.attacker;
        let kind = if !handler.kind.has_attacker() {
            text += "has died.";
            Type::KillLog
        } else if attacker.net_id == id {
            text += "has commited suicide.";
            Type::Suicide
        } else {
            let (verb, kind) = match handler.friendly_fire {
                true => ("teamkilled", Type::Teamkill),
                false => ("killed", Type::KillLog),
            };
            text += &format!(
                "has been {verb} by {} playing as: {}.",
                self.footprint_name(attacker),
                role_name(attacker.role)
            );
            kind
        };
        let reason = handler.logs_text();
        text += &format!(" Specific death reason: {reason}");
        if !reason.ends_with('.') {
            text.push('.');
        }
        self.log(Module::ClassChange, kind, &text);
    }

    /// Prints the new log lines on the subscribed outputs.
    pub(crate) fn update_log_feeds(&mut self, srv: &mut Server) {
        for line in std::mem::take(&mut self.logs.pending) {
            if self.logs.console_live {
                tracing::info!("{line}");
            }
            self.query.print_log(&line);
            for id in &self.logs.live {
                if let Some(s) = self.sessions.get_mut(id) {
                    s.channel.ra_response(srv, s.conn, true, true, &line, "");
                }
            }
        }
    }

    pub fn take_server_logs(&mut self) -> Vec<LogOutput> {
        std::mem::take(&mut self.logs.output)
    }

    pub fn console_subscribed(&self) -> bool {
        !self.logs.console.is_empty() || self.query.console_subscribed()
    }
    /// ServerConsole.PrintOnOutputs of a line printed on the server console.
    pub fn print_console(&mut self, srv: &mut Server, line: &str) {
        self.query.print_console(line);
        for id in &self.logs.console {
            if let Some(s) = self.sessions.get_mut(id) {
                s.channel.ra_response(srv, s.conn, true, true, line, "");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{damage::Kind, roles::RoleTypeId, round::CommandSender, test_support::Lobby};

    fn lines(l: &mut Lobby) -> Vec<String> {
        let output = l.world.take_server_logs();
        output
            .into_iter()
            .filter_map(|o| match o {
                LogOutput::Line(text) => Some(text.split_once(" | ").unwrap().1.into()),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn rounds_deaths_and_commands_are_logged() {
        let mut l = Lobby::new(2, Default::default()).await;
        let [a, b] = l.players[..] else { unreachable!() };
        l.world.spawn_host(&mut l.server);
        assert!(lines(&mut l)[0].starts_with("Internal            | Game logic     | Started logging."));
        l.set_role(a, RoleTypeId::ClassD);
        l.set_role(b, RoleTypeId::Scientist);
        let (name, other) = (l.world.logged_name(a), l.world.logged_name(b));
        let attacker = l.world.footprint(b);
        l.world.kill_player(&mut l.server, a, DamageHandler::new(Kind::Scp(crate::damage::translations::ZOMBIE), 50., attacker));
        let text = lines(&mut l).pop().unwrap();
        assert!(
            text.starts_with(&format!(
                "Kill                | Class change   | {name}, playing as Class-D Personnel, has been killed by {other} playing as: Scientist. Specific death reason: "
            )),
            "{text}"
        );
        l.world.sessions.get_mut(&a).unwrap().permissions = u64::MAX;
        l.world.sessions.get_mut(&a).unwrap().channel.key = Some([7; 32]);
        let target = format!("{}.", l.world.player_id(b).unwrap());
        let mut run = |line: &str| {
            let line = line.replace("3.", &target);
            let line = line.as_str();
            let tokens = crate::join::command_tokens(line);
            l.world.admin_command(&mut l.server, CommandSender::Player(a), tokens[0], &tokens[1..]).unwrap().1
        };
        assert_eq!(run("sub nope"), "Invalid feed name.");
        assert_eq!(run("sub log"), "Subscribed to log feed.");
        assert_eq!(run("sub log"), "You are already subscribed to this feed.");
        assert_eq!(run("sub all"), "Subscribed to all feeds.");
        let toggled = run("god 3.");
        assert!(toggled.contains("affected 1 player"), "{toggled}");
        assert!(run("god 3. disable").contains("affected 1 player"));
        assert_eq!(run("unsub all"), "Unsubscribed from all feeds.");
        assert_eq!(run("unsub log"), "You are not subscribed to that feed.");
        let audited = lines(&mut l);
        let mut run = |line: &str| {
            let line = line.replace("3.", &target);
            let line = line.as_str();
            let tokens = crate::join::command_tokens(line);
            let reply = l.world.admin_command(&mut l.server, CommandSender::Player(a), tokens[0], &tokens[1..]);
            assert!(reply.as_ref().unwrap().0, "{line}: {reply:?}");
            let text = lines(&mut l).into_iter().map(|t| t.rsplit(" | ").next().unwrap().to_string());
            text.collect::<Vec<_>>()
        };
        assert_eq!(run("forcerole 3. Scientist"), [format!("{name} changed role of player {other} to Scientist.")]);
        assert_eq!(run("hp 3. 40"), [format!("{name} set health of player {other} to 40.")]);
        assert_eq!(run("roundlock"), [format!("{name} enabled round lock.")]);
        assert_eq!(run("warhead lock"), [format!("{name} locked the alpha warhead detonation.")]);
        assert_eq!(
            run("pbc 3. 5 hello there"),
            [format!(
                "{name} broadcast text \"hello there\" to 1 players. Duration: 5 seconds. Affected players: {other}. Broadcast Flag: Normal."
            )]
        );
        assert_eq!(
            audited,
            [
                format!("Remote Admin        | Administrative | {name} enabled god mode for player {other} using god mode toggle command."),
                format!("Remote Admin        | Administrative | {name} disabled god mode for player {other}."),
            ]
        );
    }
}
