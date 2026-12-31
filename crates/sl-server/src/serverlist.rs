//! The public server list: `ServerConsole.RefreshServerData`, its verification token, the
//! `!` central commands and `AuthenticatorQuery`.
use crate::{central::{self, Central}, shared::Shared};
use base64::{engine::general_purpose::STANDARD, Engine};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sl_config::{GameConfig, GeoblockingMode};
use sl_game::NewPlayer;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use tracing::{error, info};

/// `ServerInitializer.IpRetryDelay`.
const IP_RETRY: Duration = Duration::from_secs(180);

/// What an answer of the central server asks the game to do.
#[derive(Debug, PartialEq)]
pub enum Action {
    Restart,
    RoundRestart,
    RefreshKey,
    Reject { user: String, reason: String },
    Challenge { challenge: String, response: String },
}

/// The game state the thread of the original reads from statics.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub players: Vec<String>,
    pub slots: i32,
    pub name: String,
    pub pastebin: String,
    pub staff_ra: bool,
    pub friendly_fire: bool,
    pub geoblocking: u8,
    pub transparently_modded: bool,
    pub whitelist: bool,
    pub access_restriction: bool,
    pub enforce_same_ip: bool,
    pub contact_email: String,
}
impl Snapshot {
    pub fn new(cfg: &GameConfig, staff_ra: bool, players: Vec<String>, name: String) -> Self {
        Self {
            players,
            name,
            staff_ra,
            slots: cfg.max_players,
            pastebin: cfg.serverinfo_pastebin_id.clone(),
            friendly_fire: cfg.friendly_fire,
            geoblocking: match cfg.geoblocking_mode {
                GeoblockingMode::None => 0,
                GeoblockingMode::Whitelist => 1,
                GeoblockingMode::Blacklist => 2,
            },
            transparently_modded: cfg.transparently_modded_server,
            whitelist: cfg.whitelist_enabled,
            access_restriction: cfg.server_access_restriction,
            enforce_same_ip: cfg.enforce_same_ip,
            contact_email: cfg.contact_email.clone(),
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Response {
    success: bool,
    verified: bool,
    error: Option<String>,
    token: Option<String>,
    messages: Option<Vec<String>>,
    actions: Option<Vec<String>>,
    auth_accepted: Option<Vec<String>>,
    auth_rejected: Option<Vec<Reject>>,
    verification_challenge: Option<String>,
    verification_response: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Reject {
    id: String,
    reason: Option<String>,
}
#[derive(Serialize)]
struct Objects<'a, T> {
    objects: &'a [T],
}
fn objects<T: Serialize>(objects: &[T]) -> String {
    serde_json::to_string(&Objects { objects }).expect("strings")
}
fn flag(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}
/// `HttpQuery.ToPostArgs`.
fn post_args(data: &[String]) -> String {
    data.iter().map(|d| d.replace('&', "[AMP]")).collect::<Vec<_>>().join("&")
}

/// Why a server isn't sent to the list, as ServerInitializer.CreateLobby says it.
pub fn refusal(cfg: &GameConfig) -> Option<String> {
    let servermod = "(this is servermod function - if you are not using servermod, you can safely remove this config value, it won't change anything).";
    let key = if !cfg.online_mode {
        return Some("Server WON'T be visible on the public list due to online_mode turned off in server configuration.".into());
    } else if cfg.disable_global_badges {
        "disable_global_badges turned on in server configuration"
    } else if cfg.hide_global_badges {
        "hide_global_badges turned on in server configuration. You can still disable specific badges instead of using this command."
    } else if cfg.disable_ban_bypass {
        "disable_ban_bypass turned on in server configuration."
    } else {
        return None;
    };
    Some(format!("Server WON'T be visible on the public list due to {key} {servermod}"))
}

pub struct ServerList {
    central: Central,
    /// `verkey.txt`.
    token_path: PathBuf,
    shared: Arc<Shared>,
    /// `ServerConsole.PortToReport`.
    port: u16,
    actions: UnboundedSender<Action>,
    pub snapshot: Mutex<Snapshot>,
    /// `NewPlayers`.
    pub new_players: Mutex<Vec<NewPlayer>>,
    /// `ServerConsole.Update` and `ScheduleTokenRefresh`.
    update: AtomicBool,
    refresh_token: AtomicBool,
}

impl ServerList {
    pub fn new(central: Central, token_path: PathBuf, shared: Arc<Shared>, port: u16, actions: UnboundedSender<Action>) -> Arc<Self> {
        Arc::new(Self {
            central,
            token_path,
            shared,
            port,
            actions,
            snapshot: Default::default(),
            new_players: Default::default(),
            update: Default::default(),
            refresh_token: Default::default(),
        })
    }

    /// CreateLobby's external address, which the original waits for before it starts.
    pub async fn find_ip(&self, configured: &str) {
        if configured == "127.0.0.1" {
            *self.shared.ip.write() = configured.into();
            return;
        }
        if configured != "auto" {
            info!("Custom config detected. Your server IP address is {configured}");
            *self.shared.ip.write() = configured.into();
            return;
        }
        info!("Obtaining your external IP address...");
        let site = self.central.standard_url();
        loop {
            match central::get_text(&format!("{site}ip.php")).await {
                Ok(ip) => {
                    info!("Done, your server IP address is {ip}");
                    *self.shared.ip.write() = ip;
                    return;
                }
                Err(e) => error!("Error: connection to {site} failed. Website returned: {e} | Retrying in {} seconds...", IP_RETRY.as_secs()),
            }
            tokio::time::sleep(IP_RETRY).await;
        }
    }

    /// `RefreshToken`.
    fn load_token(&self, init: bool) {
        self.refresh_token.store(false, Relaxed);
        let Ok(text) = std::fs::read_to_string(&self.token_path) else { return };
        let text = text.trim_start_matches('\u{feff}').trim();
        let mut token = self.shared.token.write();
        if !init && token.is_empty() && !text.is_empty() {
            info!("Verification token loaded! Server probably will be listed on public list.");
        }
        if *token != text {
            info!("Verification token reloaded.");
            self.update.store(true, Relaxed);
        }
        *token = text.into();
        self.shared.verified.store(true, Relaxed);
    }
    /// `SaveNewToken`.
    fn save_token(&self, token: &str) {
        self.shared.verified.store(true, Relaxed);
        // With `-appdatapath` nothing else makes this folder.
        if let Some(folder) = self.token_path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        match std::fs::write(&self.token_path, format!("{token}\n")) {
            Ok(()) => {
                info!("New verification token saved.");
                self.update.store(true, Relaxed);
                self.refresh_token.store(true, Relaxed);
            }
            Err(e) => error!("New verification token could not be saved (2): {e}"),
        }
    }

    /// The first fields of every request.
    fn address(&self) -> Vec<String> {
        vec![format!("ip={}", self.shared.ip.read()), format!("port={}", self.port)]
    }
    fn with_token(&self, mut data: Vec<String>) -> String {
        let token = self.shared.token.read();
        if !token.is_empty() {
            data.push(format!("passcode={token}"));
        }
        post_args(&data)
    }
    /// The body for authenticator.php.
    fn data(&self, update: bool, new_players: &[NewPlayer]) -> String {
        let s = self.snapshot.lock().clone();
        let mut data = self.address();
        data.push(format!("players={}/{}", s.players.len(), s.slots));
        data.push(format!("newPlayers={}", objects(new_players)));
        data.push("version=2".into());
        if update {
            data.extend([
                format!("playersList={}", objects(&s.players)),
                format!("pastebin={}", s.pastebin),
                format!("gameVersion={}", sl_game::VERSION),
                "update=1".into(),
                format!("info={}", STANDARD.encode(&s.name).replace('+', "-")),
                "privateBeta=False".into(),
                format!("staffRA={}", flag(s.staff_ra)),
                format!("friendlyFire={}", flag(s.friendly_fire)),
                format!("geoblocking={}", s.geoblocking),
                // This isn't the stock server, so the list has to show it as modded.
                "modded=True".into(),
                format!("tModded={}", flag(s.transparently_modded)),
                format!("whitelist={}", flag(s.whitelist)),
                format!("accessRestriction={}", flag(s.access_restriction)),
                format!("emailSet={}", flag(!s.contact_email.is_empty())),
                format!("enforceSameIp={}", flag(s.enforce_same_ip)),
            ]);
        }
        self.with_token(data)
    }

    /// `RefreshServerData`. Never returns.
    pub async fn run(self: Arc<Self>) {
        let mut first = true;
        let mut step = 0;
        let mut explained = false;
        self.load_token(true);
        loop {
            step += 1;
            if !first && self.shared.token.read().is_empty() && step < 15 {
                if step == 5 || step == 12 || self.refresh_token.load(Relaxed) {
                    self.load_token(false);
                }
            } else {
                first = false;
                let update = self.update.swap(false, Relaxed) || step == 10;
                let new_players = std::mem::take(&mut *self.new_players.lock());
                let body = self.data(update, &new_players);
                if !self.send(body).await && !explained {
                    self.explain();
                }
                explained = true;
            }
            if step >= 15 {
                step = 0;
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
            if self.refresh_token.load(Relaxed) || step == 0 {
                self.load_token(false);
            }
        }
    }
    /// How to get on the list, printed once.
    fn explain(&self) {
        error!("Your server won't be visible on the public server list - ({})", self.shared.ip.read());
        if self.snapshot.lock().contact_email.is_empty() {
            error!("If you are 100% sure that the server is working, can be accessed from the Internet and YOU WANT TO MAKE IT PUBLIC, please set up your email in configuration file (\"contact_email\" value) and restart the server.");
            return;
        }
        for line in [
            "If you want to make your server PUBLIC, please make sure that:",
            "- Your server is working;",
            "- It can be accessed from the internet without the use of a VPN/proxy;",
            "- It complies with the CSG (PLEASE READ: https://scpslgame.com/CSG.pdf).",
            "If you have checked the above, you can use the following command:",
            "!verify static",
            "If you know that you have a dynamic IP, please use this command instead:",
            "!verify dynamic",
        ] {
            error!("{line}");
        }
    }

    /// `AuthenticatorQuery.SendData`: whether the server is on the list.
    async fn send(self: &Arc<Self>, body: String) -> bool {
        match central::post_form(&format!("{}v5/authenticator.php", self.central.master_url()), body).await {
            Ok(text) if text.starts_with("{\"") => self.process(&text),
            Ok(text) => self.process_legacy(&text),
            Err(e) => {
                error!("Could not update server data on server list - (LOCAL EXCEPTION) {e}");
                false
            }
        }
    }
    fn act(&self, action: Action) {
        let _ = self.actions.send(action);
    }
    /// `ProcessResponse`.
    fn process(self: &Arc<Self>, text: &str) -> bool {
        let r: Response = match serde_json::from_str(text) {
            Ok(r) => r,
            Err(e) => {
                error!("Could not update server data on server list - (LOCAL EXCEPTION) {e}");
                return false;
            }
        };
        let filled = |text: Option<String>| text.filter(|t| !t.is_empty());
        if let (Some(challenge), Some(response)) = (filled(r.verification_challenge), filled(r.verification_response)) {
            self.act(Action::Challenge { challenge, response });
            info!("Verification challenge and response have been obtained.\nThe system will attempt to check your server shortly, please allow up to 5 minutes.");
        }
        if !r.success {
            error!("Could not update server data on server list - {}", r.error.unwrap_or_default());
            return false;
        }
        if let Some(token) = filled(r.token) {
            info!("Received verification token from central server.");
            self.save_token(&token);
        }
        for action in r.actions.into_iter().flatten() {
            self.handle_action(&action);
        }
        for text in r.messages.into_iter().flatten() {
            info!("[MESSAGE FROM CENTRAL SERVER] {text}");
        }
        for user in r.auth_accepted.into_iter().flatten() {
            info!("Authentication token of player {user} has been confirmed by central server.");
        }
        for reject in r.auth_rejected.into_iter().flatten() {
            self.act(Action::Reject { user: reject.id, reason: reject.reason.unwrap_or_else(|| "<ERROR>".into()) });
        }
        r.verified
    }
    /// `ProcessLegacyResponse`.
    fn process_legacy(self: &Arc<Self>, text: &str) -> bool {
        const MESSAGE: &str = ":Message - ";
        if text == "YES" {
            return true;
        }
        if let Some(code) = text.strip_prefix("New code generated:") {
            self.save_token(code.replace(':', "").trim());
            return true;
        }
        let action = ["Restart", "RoundRestart", "UpdateData", "RefreshKey"].into_iter().find(|a| text.contains(&format!(":{a}:")));
        if let Some(action) = action {
            self.handle_action(action);
        } else if let Some((_, message)) = text.split_once(MESSAGE) {
            info!("[MESSAGE FROM CENTRAL SERVER] {}", message.split(":::").next().unwrap_or_default());
        } else if text.contains(":GetContactAddress:") {
            self.handle_action("GetContactAddress");
        } else if text.contains("Server is not verified.") {
            return false;
        } else {
            error!("Could not update data on server list (legacy)- {text}");
        }
        true
    }
    /// `HandleAction`.
    fn handle_action(self: &Arc<Self>, action: &str) {
        match action {
            "Restart" => {
                error!("Server restart requested by central server.");
                self.act(Action::Restart);
            }
            "RoundRestart" => {
                error!("Round restart requested by central server.");
                self.act(Action::RoundRestart);
            }
            "UpdateData" => self.update.store(true, Relaxed),
            "RefreshKey" => self.act(Action::RefreshKey),
            "GetContactAddress" => {
                let list = self.clone();
                tokio::spawn(async move { list.send_contact_address().await });
            }
            _ => {}
        }
    }
    fn contact_address(&self) -> String {
        let mut data = self.address();
        data.push("version=2".into());
        data.push(format!("address={}", STANDARD.encode(&self.snapshot.lock().contact_email)));
        self.with_token(data)
    }
    /// `SendContactAddress`.
    async fn send_contact_address(&self) {
        let url = format!("{}v5/contactaddress.php", self.central.master_url());
        if let Err(e) = central::post_form(&url, self.contact_address()).await {
            error!("Could not submit server contact info - (LOCAL EXCEPTION) {e}");
        }
    }

    /// `EnterCommand` for a line that starts with `!`.
    pub fn command(self: &Arc<Self>, line: &str) -> &'static str {
        let (name, args) = line.split_once(' ').unwrap_or((line, ""));
        // It becomes a part of the address.
        let name: String = name.chars().skip(1).filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')).collect::<String>().to_lowercase();
        if name.starts_with("verify") && self.snapshot.lock().contact_email.is_empty() {
            return "You have to set the contact email address (\"contact_email\" key in the gameplay config) before running this command!";
        }
        let (list, body) = (self.clone(), self.command_data(&name, args));
        tokio::spawn(async move {
            let url = format!("{}centralcommands/{name}.php", list.central.master_url());
            match central::post_form(&url, body).await {
                Ok(text) => info!("[{name}] {text}"),
                Err(e) => error!("Could not execute the central server command \"{name}\" - (LOCAL EXCEPTION) {e}"),
            }
        });
        "Sending command to central servers..."
    }
    fn command_data(&self, name: &str, args: &str) -> String {
        let mut data = self.address();
        data.push(format!("cmd={}", STANDARD.encode(name)));
        data.push(format!("args={}", STANDARD.encode(args)));
        self.with_token(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

    /// A list whose token lives in a temporary folder. Nothing here opens a connection.
    fn list(name: &str) -> (Arc<ServerList>, UnboundedReceiver<Action>, PathBuf) {
        let dir = std::env::temp_dir().join(format!("sl-list-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shared = Shared::new(crate::idle::IdleMode::new(false, 0, 0, 1));
        *shared.ip.write() = "192.0.2.1".into();
        let (tx, rx) = unbounded_channel();
        (ServerList::new(Central::default(), dir.join("verkey.txt"), shared, 7777, tx), rx, dir)
    }

    #[test]
    fn the_first_request_is_short_and_an_update_describes_the_server() {
        let (list, _rx, dir) = list("data");
        *list.snapshot.lock() = Snapshot { players: vec!["1@steam".into()], slots: 20, name: "A & B>>".into(), geoblocking: 2, ..Default::default() };
        let player = NewPlayer { id: "1@steam".into(), ip: "192.0.2.9".into(), request_ip: None, asn: "64500".into(), serial: "S".into(), vac: None };
        let body = list.data(false, &[player]);
        assert!(body.starts_with("ip=192.0.2.1&port=7777&players=1/20&newPlayers={\"objects\":[{\"Id\":\"1@steam\",\"Ip\":\"192.0.2.9\",\"RequestIp\":null,\"Asn\":\"64500\",\"AuthSerial\":\"S\",\"VacSession\":null}]}&version=2"), "{body}");
        assert!(!body.contains("update=1") && !body.contains("passcode"));
        *list.shared.token.write() = "TOKEN&".into();
        let body = list.data(true, &[]);
        for part in ["&newPlayers={\"objects\":[]}&", "&playersList={\"objects\":[\"1@steam\"]}&", "&info=QSAmIEI-Pg==&", "&geoblocking=2&", "&modded=True&", "&emailSet=False&"] {
            assert!(body.contains(part), "{part} {body}");
        }
        assert!(body.ends_with("&passcode=TOKEN[AMP]"));
        assert!(list.command_data("verify", "static").contains("&cmd=dmVyaWZ5&args=c3RhdGlj&"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_new_token_verifies_the_server() {
        let (list, mut rx, dir) = list("token");
        list.load_token(true);
        assert!(!list.shared.verified.load(Relaxed));
        let answer = r#"{"success":true,"verified":true,"error":null,"token":"NEW","messages":["hi"],"actions":["RoundRestart","UpdateData"],"authAccepted":[],"authRejected":[{"Id":"1@steam","Reason":"stolen"}],"verificationChallenge":"c","verificationResponse":"r"}"#;
        // The folder does not have to exist.
        std::fs::remove_dir(&dir).unwrap();
        assert!(list.process(answer));
        assert_eq!(std::fs::read_to_string(dir.join("verkey.txt")).unwrap(), "NEW\n");
        assert!(list.shared.verified.load(Relaxed) && list.update.load(Relaxed));
        assert_eq!(rx.try_recv().unwrap(), Action::Challenge { challenge: "c".into(), response: "r".into() });
        assert_eq!(rx.try_recv().unwrap(), Action::RoundRestart);
        assert_eq!(rx.try_recv().unwrap(), Action::Reject { user: "1@steam".into(), reason: "stolen".into() });
        list.load_token(false);
        assert_eq!(*list.shared.token.read(), "NEW");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn refusals_and_the_legacy_format() {
        let (list, mut rx, dir) = list("legacy");
        assert!(!list.process(r#"{"success":false,"error":"no"}"#) && !list.process("{\"broken"));
        assert!(list.process_legacy("YES") && !list.process_legacy("Server is not verified."));
        assert!(list.process_legacy("x:RoundRestart:"));
        assert_eq!(rx.try_recv().unwrap(), Action::RoundRestart);
        list.process_legacy("New code generated:ABC:");
        assert_eq!(std::fs::read_to_string(dir.join("verkey.txt")).unwrap(), "ABC\n");
        assert!(list.command("!verify static").starts_with("You have to set the contact email"));
        std::fs::remove_dir_all(dir).unwrap();
        let mut cfg = GameConfig { online_mode: true, ..Default::default() };
        assert_eq!(refusal(&cfg), None);
        cfg.disable_ban_bypass = true;
        assert!(refusal(&cfg).unwrap().contains("due to disable_ban_bypass"));
        cfg.online_mode = false;
        assert!(refusal(&cfg).unwrap().contains("due to online_mode"));
    }
}
