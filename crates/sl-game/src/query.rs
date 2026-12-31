//! QueryCommandSender: remote console clients that run commands and follow the
//! console and log feeds. The binary owns the sockets (Query.QueryServer).
use crate::{join::command_tokens, round::CommandSender, World};
use sl_core::Server;
use std::collections::BTreeMap;

/// What a client gets, before the framing its handshake asked for.
#[derive(Clone, Debug, PartialEq)]
pub enum QueryOutput {
    /// QueryCommandSender.Print.
    Console(String),
    /// QueryCommandSender.RaReply.
    RemoteAdmin { success: bool, text: String },
    /// QueryUser.Disconnect.
    Disconnect,
}

/// The rights an authenticated QueryUser ends up with.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueryRights {
    pub permissions: u64,
    pub kick_power: u8,
    /// ServerConsole.ConsoleOutputs and ServerLogs.LiveLogOutput membership.
    pub console: bool,
    pub log: bool,
}

struct Client {
    /// QueryUser.SenderID.
    id: String,
    /// None until the handshake succeeds.
    rights: Option<QueryRights>,
}

#[derive(Default)]
pub(crate) struct Query {
    /// CustomNetworkManager.QueryServer != null.
    running: bool,
    clients: BTreeMap<u64, Client>,
    /// The client whose command is running.
    sender: Option<u64>,
    /// The client that asked for the config reload in progress.
    reloading: Option<u64>,
    output: Vec<(u64, QueryOutput)>,
}

impl Query {
    fn current(&self) -> Option<(&str, &QueryRights)> {
        let client = self.clients.get(&self.sender?)?;
        Some((&client.id, client.rights.as_ref()?))
    }
    fn rights_mut(&mut self) -> Option<&mut QueryRights> {
        self.clients.get_mut(&self.sender?)?.rights.as_mut()
    }
    fn send(&mut self, key: u64, output: QueryOutput) {
        self.output.push((key, output));
    }
    /// Prints a line on the clients that `follow` it.
    fn print(&mut self, line: &str, follow: impl Fn(&QueryRights) -> bool) {
        for (&key, client) in &self.clients {
            if client.rights.as_ref().is_some_and(&follow) {
                self.output.push((key, QueryOutput::Console(line.into())));
            }
        }
    }
    pub(crate) fn print_log(&mut self, line: &str) {
        self.print(line, |r| r.log);
    }
    pub(crate) fn print_console(&mut self, line: &str) {
        self.print(line, |r| r.console);
    }
    pub(crate) fn console_subscribed(&self) -> bool {
        self.clients.values().any(|c| c.rights.as_ref().is_some_and(|r| r.console))
    }

    /// SubscribeCommand and UnsubscribeCommand of the running client; None when
    /// the sender is not a query client.
    pub(crate) fn feed(&mut self, subscribe: bool, feed: &str, console: Result<(), String>) -> Option<Result<String, String>> {
        const TAKEN: &str = "You are already subscribed to this feed.";
        let rights = self.rights_mut()?;
        let feed = feed.to_lowercase();
        Some(match (feed.as_str(), subscribe) {
            ("console", true) if rights.console => Err(TAKEN.into()),
            ("console", true) => console.map(|()| {
                rights.console = true;
                "Subscribed to console feed.".into()
            }),
            ("log", true) if rights.log => Err(TAKEN.into()),
            ("log", true) => {
                rights.log = true;
                Ok("Subscribed to log feed.".into())
            }
            ("all", true) => console.map(|()| {
                (rights.console, rights.log) = (true, true);
                "Subscribed to all feeds.".into()
            }),
            ("all", false) => {
                (rights.console, rights.log) = (false, false);
                Ok("Unsubscribed from all feeds.".into())
            }
            ("console" | "log", false) => {
                let on = if feed == "log" { &mut rights.log } else { &mut rights.console };
                if std::mem::take(on) {
                    Ok(format!("Unsubscribed from {feed} feed."))
                } else {
                    Err("You are not subscribed to that feed.".into())
                }
            }
            _ => Err("Invalid feed name.".into()),
        })
    }
}

impl World {
    /// CommandSender.Permissions. Without a player the sender is a query client
    /// or the server console, which has every permission.
    pub(crate) fn sender_permissions(&self, n: Option<u32>) -> u64 {
        match n {
            Some(id) => self.sessions.get(&id).map_or(0, |s| s.permissions),
            None => self.query.current().map_or(u64::MAX, |(_, r)| r.permissions),
        }
    }
    /// CommandSender.KickPower.
    pub(crate) fn sender_kick_power(&self, n: Option<u32>) -> u8 {
        match n {
            Some(id) => self.kick_power(id),
            None => self.query.current().map_or(u8::MAX, |(_, r)| r.kick_power),
        }
    }
    /// QueryUser.SenderID of the client whose command is running.
    pub(crate) fn query_sender(&self) -> Option<&str> {
        self.query.current().map(|(id, _)| id)
    }

    /// CustomNetworkManager.QueryServer was created.
    pub fn start_query(&mut self) {
        self.query.running = true;
    }
    pub fn query_connected(&mut self, key: u64, id: String) {
        self.query.clients.insert(key, Client { id, rights: None });
    }
    pub fn query_authenticated(&mut self, key: u64, id: String, rights: QueryRights) {
        self.query.clients.insert(key, Client { id, rights: Some(rights) });
    }
    pub fn query_closed(&mut self, key: u64) {
        self.query.clients.remove(&key);
    }
    pub fn log_query(&mut self, text: &str) {
        self.log(crate::server_logs::Module::Networking, crate::server_logs::Type::Query, text);
    }
    pub fn take_query_output(&mut self) -> Vec<(u64, QueryOutput)> {
        std::mem::take(&mut self.query.output)
    }

    /// ServerConsole.EnterCommand with a QueryCommandSender.
    pub fn query_command(&mut self, srv: &mut Server, key: u64, line: &str) {
        if !self.query.clients.get(&key).is_some_and(|c| c.rights.is_some()) {
            return;
        }
        self.query.sender = Some(key);
        if let Some(output) = self.run_query_command(srv, key, line) {
            self.query.send(key, output);
        }
        self.query.sender = None;
    }

    /// Whether a client may ask the central servers something in the name of the server. If not, it is told.
    pub fn query_may_use_console(&mut self, key: u64) -> bool {
        const SERVER_CONSOLE: u64 = 1 << 16;
        let Some(rights) = self.query.clients.get(&key).and_then(|c| c.rights.as_ref()) else { return false };
        let may = rights.permissions & SERVER_CONSOLE != 0;
        if !may {
            let text = "You don't have permissions to execute this command.\nRequired permission: ServerConsoleCommands".into();
            self.query.send(key, QueryOutput::RemoteAdmin { success: false, text });
        }
        may
    }
    fn run_query_command(&mut self, srv: &mut Server, key: u64, line: &str) -> Option<QueryOutput> {
        if let Some(text) = line.strip_prefix('@').filter(|t| !t.is_empty()) {
            const ADMIN_CHAT: u64 = 1 << 23;
            if self.sender_permissions(None) & ADMIN_CHAT != 0 {
                self.admin_chat(srv, None, text);
                return None;
            }
            let text = "Admin Chat#You don't have permissions to execute this command.\nRequired permission: AdminChat";
            return Some(QueryOutput::RemoteAdmin { success: false, text: text.into() });
        }
        let admin = line.strip_prefix('/').filter(|q| !q.is_empty());
        let line = admin.map_or(line, |q| q.trim_start_matches('$'));
        if admin.is_some() && line.is_empty() {
            return Some(QueryOutput::Console("Command cant be empty!".into()));
        }
        let tokens = command_tokens(line);
        let (&name, args) = tokens.split_first()?;
        self.query.reloading = Some(key);
        if self.queue_config_reload(srv, None, &tokens) {
            return None;
        }
        self.query.reloading = None;
        if admin.is_none() {
            let text = self.enter_command(srv, None, line).filter(|t| !t.trim().is_empty())?;
            return Some(QueryOutput::Console(text));
        }
        Some(match self.admin_command(srv, CommandSender::Console, name, args) {
            Some((_, text)) if text.is_empty() => return None,
            Some((success, text)) => QueryOutput::RemoteAdmin { success, text: format!("{}#{text}", name.to_uppercase()) },
            None => QueryOutput::RemoteAdmin { success: false, text: "SYSTEM#Unknown command!".into() },
        })
    }

    /// CommandSender.RaReply of a reload refused to the running client.
    pub(crate) fn query_reply(&mut self, success: bool, text: String) {
        self.query.reloading = None;
        if let Some(key) = self.query.sender {
            self.query.send(key, QueryOutput::RemoteAdmin { success, text });
        }
    }

    /// The reload a client asked for has finished.
    pub(crate) fn query_reloaded(&mut self, success: bool, text: &str) {
        if let Some(key) = self.query.reloading.take() {
            self.query.send(key, QueryOutput::RemoteAdmin { success, text: text.into() });
        }
    }

    /// The query client of the running command asked to leave (DisconnectCommand).
    pub(crate) fn query_leave(&mut self) -> bool {
        let Some(key) = self.query.sender else {
            return false;
        };
        self.query.send(key, QueryOutput::Disconnect);
        true
    }

    /// CommandSender.Print of the running query client; false without one.
    pub(crate) fn query_print(&mut self, text: &str) -> bool {
        let Some(key) = self.query.sender else {
            return false;
        };
        self.query.send(key, QueryOutput::Console(text.into()));
        true
    }

    /// QueryCommand, after the ServerConsoleCommands check.
    pub(crate) fn query_admin(&mut self, args: &[&str]) -> Result<String, String> {
        if !self.query.running {
            return Err("Query server is not initialized.".into());
        }
        match args.first().map(|a| a.to_lowercase()).as_deref() {
            None if self.query.clients.is_empty() => Ok("There are no query clients connected.".into()),
            None => {
                let line = |c: &Client| match c.rights {
                    Some(_) => format!(" - {}\n", c.id),
                    None => format!(" - {} [UNAUTHENTICATED]\n", c.id),
                };
                Ok(format!("Connected query clients:\n{}", self.query.clients.values().map(line).collect::<String>()))
            }
            Some("kickall" | "ka") => {
                let text = format!("{} disconnected all query clients.", self.sender_name(None));
                self.log(crate::server_logs::Module::Administrative, crate::server_logs::Type::Misc, &text);
                for key in self.query.clients.keys().copied().collect::<Vec<_>>() {
                    self.query.send(key, QueryOutput::Disconnect);
                }
                Ok("All query clients have been disconnected.".into())
            }
            Some(_) => Err("Unknown subcommand.\nUsage: query kickall (optional).".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Lobby;

    async fn lobby(rights: QueryRights) -> Lobby {
        let mut l = Lobby::new(1, Default::default()).await;
        l.world.spawn_host(&mut l.server);
        l.world.start_query();
        l.world.query_connected(7, "Query (1.2.3.4:5)".into());
        l.world.query_authenticated(7, "bot (1.2.3.4:5)".into(), rights);
        l
    }
    fn run(l: &mut Lobby, line: &str) -> Vec<QueryOutput> {
        l.world.query_command(&mut l.server, 7, line);
        l.world.take_query_output().into_iter().map(|(key, o)| { assert_eq!(key, 7); o }).collect()
    }
    fn full() -> QueryRights {
        QueryRights { permissions: u64::MAX, kick_power: u8::MAX, ..Default::default() }
    }

    #[tokio::test]
    async fn commands_run_with_the_rights_of_the_client() {
        let mut l = lobby(full()).await;
        assert_eq!(run(&mut l, "hello"), [QueryOutput::Console("Hello World!".into())]);
        assert_eq!(run(&mut l, "/hello"), [QueryOutput::RemoteAdmin { success: true, text: "HELLO#Hello World!".into() }]);
        assert_eq!(run(&mut l, "/nope"), [QueryOutput::RemoteAdmin { success: false, text: "SYSTEM#Unknown command!".into() }]);
        assert_eq!(run(&mut l, "query"), [QueryOutput::Console("Connected query clients:\n - bot (1.2.3.4:5)\n".into())]);
        assert_eq!(run(&mut l, "disconnect"), [QueryOutput::Disconnect]);
        let QueryOutput::Console(text) = &run(&mut l, "quit")[0] else { unreachable!() };
        assert!(text.contains("\"-y\"") && text.ends_with("use \"disconnect\" command."), "{text}");
        assert!(crate::Game::take_round_events(&mut l.world).is_empty());

        // The console keeps every permission once the command is over.
        l.world.query_authenticated(7, "bot (1.2.3.4:5)".into(), QueryRights::default());
        for (line, permission) in [("/roundlock", "RoundEvents"), ("/bc 5 hi", "Broadcasting"), ("prr long 5", "ServerConsoleCommands"),
            ("/rc", "ServerConfigs"), ("/lock *", "FacilityManagement"), ("@hi", "AdminChat")] {
            let out = run(&mut l, line);
            let (QueryOutput::Console(text) | QueryOutput::RemoteAdmin { success: false, text }) = &out[0] else { panic!("{line}: {out:?}") };
            assert!(text.contains(permission), "{line}: {text}");
        }
        assert!(l.world.console_command(&mut l.server, "/roundlock").unwrap().contains("enabled"));
        l.world.query_closed(7);
        assert!(run(&mut l, "hello").is_empty());
        assert_eq!(l.world.console_command(&mut l.server, "query").unwrap(), "There are no query clients connected.");
    }

    #[tokio::test]
    async fn feeds_reach_the_subscribed_clients() {
        let mut l = lobby(full()).await;
        assert!(!l.world.console_subscribed());
        let text = |o: &[QueryOutput]| match o { [QueryOutput::Console(t)] => t.clone(), o => panic!("{o:?}") };
        assert_eq!(text(&run(&mut l, "sub all")), "Subscribed to all feeds.");
        assert!(l.world.console_subscribed());
        assert_eq!(text(&run(&mut l, "sub console")), "You are already subscribed to this feed.");
        l.world.print_console(&mut l.server, "line");
        assert_eq!(l.world.take_query_output(), [(7, QueryOutput::Console("line".into()))]);
        l.world.update_log_feeds(&mut l.server);
        l.world.take_query_output();
        l.world.log_query("Query client joined.");
        l.world.update_log_feeds(&mut l.server);
        assert!(matches!(&l.world.take_query_output()[..], [(7, QueryOutput::Console(t))] if t.contains("Query               | Networking     | Query client joined.")));
        assert_eq!(text(&run(&mut l, "unsub log")), "Unsubscribed from log feed.");
        assert_eq!(text(&run(&mut l, "unsub log")), "You are not subscribed to that feed.");
        assert_eq!(run(&mut l, "/query kickall").len(), 2);
    }
}
