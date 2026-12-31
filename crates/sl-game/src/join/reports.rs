//! CheaterReport: players reporting players, to the staff, a Discord webhook and Northwood.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Serialize;

/// `RateLimitAmount` commands per `RateLimitTimeWindow` seconds.
const RATE: (usize, f64) = (3, 3.);
/// `MaxReasonLength`, in UTF-16 units.
const MAX_REASON: usize = 300;

/// `CharacterReplacements`.
const LATIN: &[(char, &str)] = &[
    ('а', "a"), ('б', "b"), ('в', "v"), ('г', "g"), ('д', "d"), ('е', "e"), ('ё', "yo"),
    ('ж', "zh"), ('з', "z"), ('и', "i"), ('й', "j"), ('к', "k"), ('л', "l"), ('м', "m"),
    ('н', "n"), ('о', "o"), ('п', "p"), ('р', "r"), ('с', "s"), ('т', "t"), ('у', "u"),
    ('ф', "f"), ('х', "h"), ('ц', "c"), ('ч', "ch"), ('ш', "sh"), ('щ', "sch"), ('ъ', "j"),
    ('ы', "i"), ('ь', "j"), ('э', "e"), ('ю', "yu"), ('я', "ya"), ('А', "A"), ('Б', "B"),
    ('В', "V"), ('Г', "G"), ('Д', "D"), ('Е', "E"), ('Ё', "Yo"), ('Ж', "Zh"), ('З', "Z"),
    ('И', "I"), ('Й', "J"), ('К', "K"), ('Л', "L"), ('М', "M"), ('Н', "N"), ('О', "O"),
    ('П', "P"), ('Р', "R"), ('С', "S"), ('Т', "T"), ('У', "U"), ('Ф', "F"), ('Х', "H"),
    ('Ц', "C"), ('Ч', "Ch"), ('Ш', "Sh"), ('Щ', "Sch"), ('Ъ', "J"), ('Ы', "I"), ('Ь', "J"),
    ('Э', "E"), ('Ю', "Yu"), ('Я', "Ya"),
];

/// `ConvertToLatin`.
fn latin(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match LATIN.iter().find(|(from, _)| *from == c) {
            Some((_, to)) => out.push_str(to),
            None => out.push(c),
        }
    }
    out
}
/// `AsDiscordCode`.
fn code(text: &str) -> String {
    format!("`{}`", text.replace('`', "'"))
}
/// `DiscordSanitize`.
fn sanitize(text: &str) -> String {
    text.replace('<', "(")
        .replace('>', ")")
        .replace('@', "@ ")
        .replace('`', "'")
        .replace("~~", "∼∼")
        .replace('*', "★")
        .replace('_', "\u{ff3f}")
        .replace('&', " [AMP] ")
        .replace('?', " [QM] ")
}

/// Plain text on one line, for staff and logs.
fn plain(text: &str) -> String {
    let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    text.replace(['<', '＜'], "[").replace(r"\u003c", "[").replace(['>', '＞'], "]").replace(r"\u003e", "]")
}

/// What a session keeps of its `AuthenticationResponse`.
pub(crate) struct Identity {
    pub signed: Signed,
    pub pem: String,
}
impl Identity {
    /// `PlayerAuthenticationManager.GetAuthToken`.
    pub fn token(&self) -> String {
        serde_json::to_string(&self.signed).unwrap()
    }
}

/// The parameters of `CmdReport`.
pub struct ReportRequest {
    pub player: u32,
    pub reason: Option<String>,
    pub signature: Option<Vec<u8>>,
    pub global: bool,
}

/// The two tokens and addresses Global Moderation gets.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Evidence {
    reporter_auth: String,
    reporter_ip: String,
    reporter_key: String,
    reported_auth: Option<String>,
    reported_ip: String,
    signature: Vec<u8>,
}
/// A report for the process to deliver over HTTP.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// The network ID of the reporter; the friendly fire detector has none.
    pub reporter: Option<u32>,
    pub reported: u32,
    reporter_user: String,
    reporter_nick: String,
    reported_user: String,
    reported_nick: String,
    reason: String,
    evidence: Option<Evidence>,
}
/// `SendSafeConsoleMessage`, and whether `_reportedPlayers` gets the player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportReply {
    pub reporter: u32,
    pub reported: Option<u32>,
    pub text: String,
    pub color: &'static str,
}

#[derive(Serialize)]
struct Webhook<'a> {
    content: &'a str,
    username: &'a str,
    avatar_url: &'a str,
    tts: bool,
    embeds: [Embed<'a>; 1],
}
#[derive(Serialize)]
struct Embed<'a> {
    title: &'a str,
    #[serde(rename = "type")]
    kind: &'a str,
    description: &'a str,
    color: i32,
    fields: Vec<Field>,
}
#[derive(Serialize)]
struct Field {
    name: &'static str,
    value: String,
    inline: bool,
}

impl Report {
    /// FriendlyFireDetector.TakeAction's `SubmitReport`.
    pub(crate) fn friendly_fire(target: u32, name: String, nick: String, detector: &str) -> Self {
        const DETECTOR: &str = "Friendly Fire Detector";
        Self {
            reporter: None,
            reported: target,
            reporter_user: DETECTOR.into(),
            reporter_nick: DETECTOR.into(),
            reported_user: name,
            reported_nick: nick,
            reason: format!("Friendly fire has been detected. Detector: {detector}."),
            evidence: None,
        }
    }
    /// Whether it goes to Global Moderation (`notifyGm`).
    pub fn global(&self) -> bool {
        self.evidence.is_some()
    }
    /// `IssueReport`'s body for ingamereport.php. The original throws without the token
    /// of the reported player.
    pub fn form(&self, token: &str, port: u16, ip: &str) -> Option<String> {
        let e = self.evidence.as_ref()?;
        let b64 = |text: &str| STANDARD.encode(text);
        Some(format!(
            "reporterAuth={}&reporterIp={}&reportedAuth={}&reportedIp={}&reason={}&signature={}&reporterKey={}&token={token}&port={port}&serverIp={ip}",
            b64(&e.reporter_auth),
            e.reporter_ip,
            b64(e.reported_auth.as_ref()?),
            e.reported_ip,
            b64(&latin(&self.reason)),
            STANDARD.encode(&e.signature),
            b64(&e.reporter_key),
        ))
    }
    /// The answers of ingamereport.php.
    pub fn answer(&self, response: std::result::Result<&str, ()>) -> Option<ReportReply> {
        let (text, color) = match response {
            Ok("OK") => ("[REPORTING] Player report successfully sent.".into(), "green"),
            Ok("ReportedUserIDAlreadyReported") => ("[REPORTING] A report for this User ID already exists!\n".into(), "yellow"),
            Ok("RateLimited") => ("[REPORTING] You are Ratelimited! Try again tomorrow.\n".into(), "red"),
            Ok(other) => (format!("[REPORTING] Error during **PROCESSING** player report:\n{other}"), "red"),
            Err(()) => ("[REPORTING] Error during **SENDING** player report.".into(), "yellow"),
        };
        let reported = (response == Ok("OK")).then_some(self.reported);
        Some(ReportReply { reporter: self.reporter?, reported, text, color })
    }
    /// `LogReport`: the outcome of the webhook. A success after a global report is silent.
    pub fn webhook_answer(&self, sent: bool) -> Option<ReportReply> {
        let reporter = self.reporter?;
        match (sent, self.global()) {
            (true, true) => None,
            (true, false) => Some(ReportReply {
                reporter,
                reported: Some(self.reported),
                text: "[REPORTING] Player report successfully sent to local administrators by webhooks.".into(),
                color: "green",
            }),
            (false, _) => Some(ReportReply {
                reporter,
                reported: None,
                text: "[REPORTING] Failed to send report to local administrators by webhooks.".into(),
                color: "red",
            }),
        }
    }
    /// `SubmitReport`: the URL and the DiscordWebhook.
    pub fn webhook<'a>(&self, cfg: &'a sl_config::GameConfig, endpoint: &str) -> (&'a str, String) {
        let url = if self.reporter.is_none() { &cfg.ff_detector_webhook_url } else { &cfg.report_discord_webhook_url };
        let now = crate::chance::utc();
        let fields = [
            ("Server Name", cfg.report_server_name.clone()),
            ("Server Endpoint", endpoint.into()),
            ("Reporter UserID", code(&self.reporter_user)),
            ("Reporter Nickname", sanitize(&self.reporter_nick)),
            ("Reported UserID", code(&self.reported_user)),
            ("Reported Nickname", sanitize(&self.reported_nick)),
            ("Reported NetID", self.reported.to_string()),
            ("Reason", sanitize(&self.reason)),
            ("Timestamp", crate::server_logs::stamp(crate::server_logs::now())),
            ("UTC Timestamp", crate::server_logs::stamp(now)),
        ]
        .map(|(name, value)| Field { name, value, inline: false });
        let body = Webhook {
            content: "",
            username: &cfg.report_username,
            avatar_url: &cfg.report_avatar_url,
            tts: false,
            embeds: [Embed {
                title: &cfg.report_header,
                kind: "rich",
                description: &cfg.report_content,
                color: cfg.report_color,
                fields: fields.into(),
            }],
        };
        (url, serde_json::to_string(&body).expect("strings and numbers"))
    }
}

impl World {
    /// `NicknameSync.MyNick`.
    fn nickname(&self, id: u32) -> String {
        self.get::<NicknameSync>(id, 3).map(|n| n.name().to_owned()).unwrap_or_default()
    }

    /// `UserCode_CmdReport`.
    pub(super) fn report_player(&mut self, srv: &mut Server, n: u32, request: ReportRequest) {
        if let Err((text, color)) = self.try_report(srv, n, request) {
            self.game_console(srv, n, &format!("[REPORTING] {text}"), color);
        }
    }
    fn try_report(&mut self, srv: &mut Server, n: u32, request: ReportRequest) -> std::result::Result<(), (&'static str, &'static str)> {
        let red = |text| Err((text, "red"));
        let now = srv.local_time();
        let session = self.sessions.get_mut(&n).unwrap();
        while session.reports.front().is_some_and(|&at| now - at >= RATE.1) {
            session.reports.pop_front();
        }
        if session.reports.len() >= RATE.0 {
            return red("Reporting rate limit exceeded (1).");
        }
        session.reports.push_back(now);
        let Some(reason) = request.reason.filter(|r| r.encode_utf16().count() <= MAX_REASON) else {
            return red("Reason is empty or too long (>300 characters)");
        };
        if request.global && !self.auth.moderation.as_ref().is_some_and(|m| m.verified() && m.has_token()) {
            return red("Server is not verified - you can't use report feature on this server.");
        }
        let target = request.player;
        if !self.hub_ids().contains(&target) {
            return red("Can't find player with that PlayerID.");
        }
        let session = &self.sessions[&n];
        if session.reported.contains(&target) {
            return red("You have already reported that player.");
        }
        let reported = self.sessions.get(&target);
        let reported_user = if Some(target) == self.host { Some("ID_Dedicated") } else { reported.and_then(|s| s.user.as_deref()) };
        let Some(reported_user) = reported_user.filter(|u| !u.is_empty()) else {
            return red("Failed: User ID of reported player is null.");
        };
        let Some(user) = session.user.as_deref().filter(|u| !u.is_empty()) else {
            return red("Failed: your User ID is null :eyebrow:");
        };
        if user == reported_user {
            return Err(("You can't report yourself!\n", "yellow"));
        }
        let evidence = if request.global {
            let Some(signature) = request.signature else { return Ok(()) };
            let synced = self.get::<PlayerAuthenticationManager>(target, 7).and_then(|p| p.user_id.0.clone()).unwrap_or_default();
            let identity = session.identity.as_ref();
            let valid = identity.and_then(|i| sl_auth::ecdsa::PublicKey::from_pem(&i.pem).ok()).is_some_and(|key| {
                sl_auth::ecdsa::verify_bytes(&format!("{synced};{}", latin(&reason)), &signature, &key)
            });
            let Some(identity) = identity.filter(|_| valid) else {
                return red("Invalid report signature.");
            };
            let address = |s: Option<&Session>| s.and_then(|s| srv.connection(s.conn)).map_or_else(|| "localhost".into(), |c| c.address());
            Some(Evidence {
                reporter_auth: identity.token(),
                reporter_ip: address(Some(session)),
                reporter_key: identity.pem.clone(),
                reported_auth: reported.and_then(|s| s.identity.as_ref()).map(Identity::token),
                reported_ip: address(reported),
                signature,
            })
        } else {
            None
        };
        let (user, reported_user) = (user.to_owned(), reported_user.to_owned());
        let (player, reported) = (Player(n), Player(target));
        let reason = if evidence.is_some() {
            if !allowed!(self, srv, CheaterReporting { player, target: reported, reason: reason.clone() }) {
                return Ok(());
            }
            reason
        } else {
            let Some(asked) = ask!(self, srv, PlayerReporting { player, target: reported, reason }) else {
                return Ok(());
            };
            asked.reason
        };
        let report = Report {
            reporter: Some(n),
            reported: target,
            reporter_user: user,
            reporter_nick: self.nickname(n),
            reported_user,
            reported_nick: self.nickname(target),
            reason,
            evidence,
        };
        tracing::info!(
            "Player {} reported player {} with reason {}.{}",
            self.logged_name(n),
            self.logged_name(target),
            plain(&report.reason),
            if report.global() { " Sending report to Global Moderation." } else { "" }
        );
        if !report.global() {
            self.game_console(srv, n, "[REPORTING] Player report successfully sent to local administrators.", "green");
        }
        self.report_notification(srv, &report);
        if report.global() {
            tell!(self, srv, CheaterReported { player, target: reported, reason: report.reason.clone() });
        } else {
            tell!(self, srv, PlayerReported { player, target: reported, reason: report.reason.clone() });
        }
        if report.global() || self.auth.config.report_send_using_discord_webhook {
            self.round.events.push(crate::RoundEvent::Report(Box::new(report)));
        }
        Ok(())
    }
    /// `SendStaffChatNotification`.
    fn report_notification(&mut self, srv: &mut Server, r: &Report) {
        let text = format!(
            "0!<align=center><color=red><u>REPORT RECEIVED</u></color></align>\n<color=yellow>Reporter:</color>\n{} ({})\n<color=yellow>Reported:</color>\n{} ({})\n<color=yellow>Reason:</color>\n{}",
            r.reporter_nick, r.reporter_user, r.reported_nick, r.reported_user, plain(&r.reason)
        );
        for s in self.sessions.values_mut().filter(|s| s.admin_chat && s.user.is_some()) {
            s.channel.admin_chat(srv, s.conn, &text);
        }
    }
    /// The process delivered (or not) a [`Report`].
    pub fn finish_report(&mut self, srv: &mut Server, reply: ReportReply) {
        if let Some(session) = self.sessions.get_mut(&reply.reporter) {
            session.reported.extend(reply.reported);
        }
        self.game_console(srv, reply.reporter, &reply.text, reply.color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_support::Lobby, Game, RoundEvent};
    use p384::ecdsa::{signature::hazmat::PrehashSigner, Signature, SigningKey};
    use sha2::Digest;

    struct Verified;
    impl auth::Moderation for Verified {
        fn verified(&self) -> bool {
            true
        }
        fn has_token(&self) -> bool {
            true
        }
        fn muted(&self, _: &str, _: bool) -> bool {
            false
        }
    }
    fn request(player: u32, reason: &str) -> ReportRequest {
        ReportRequest { player, reason: Some(reason.into()), signature: None, global: false }
    }

    #[test]
    fn reasons_become_latin_and_discord_safe() {
        assert_eq!(latin("Щука ест, ok"), "Schuka est, ok");
        assert_eq!(sanitize("<@1> a_b? ~~x~~"), "(@ 1) a\u{ff3f}b [QM]  ∼∼x∼∼");
        assert_eq!(code("a`b"), "`a'b`");
        assert_eq!(plain("<size=99>x</size>\n[SERVER] y ＜b＞ \\u003ci\\u003e"), "[size=99]x[/size] [SERVER] y [b] [i]");
    }

    #[tokio::test]
    async fn local_reports_reach_the_webhook_once_per_player() {
        let yaml = "report_send_using_discord_webhook: true\nreport_discord_webhook_url: https://example.invalid/hook";
        let config = sl_config::GameConfig::from_yaml(&sl_config::YamlConfig::from_text(yaml), &Default::default(), 0);
        let mut l = Lobby::new(2, config).await;
        let (a, b) = (l.players[0], l.players[1]);
        let refusal = |l: &mut Lobby, r| l.world.try_report(&mut l.server, a, r).unwrap_err().0;
        assert!(refusal(&mut l, request(a, "me")).starts_with("You can't report yourself!"));
        assert!(refusal(&mut l, request(b, &"x".repeat(301))).starts_with("Reason is empty"));
        l.world.try_report(&mut l.server, a, request(b, "teamkill")).unwrap();
        // The fourth command within three seconds.
        assert!(refusal(&mut l, request(b, "again")).starts_with("Reporting rate limit"));
        let events = l.world.take_round_events();
        let [RoundEvent::Report(report)] = events.as_slice() else { panic!("{events:?}") };
        assert_eq!(report.form("", 0, ""), None);
        let (url, body) = report.webhook(&l.world.auth.config, "192.0.2.1:7777");
        assert_eq!(url, "https://example.invalid/hook");
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        let fields = body["embeds"][0]["fields"].as_array().unwrap();
        assert_eq!(fields.len(), 10);
        assert_eq!(fields[1]["value"], "192.0.2.1:7777");
        assert_eq!(fields[7]["value"], "teamkill");
        let reply = report.webhook_answer(true).unwrap();
        l.world.finish_report(&mut l.server, reply);
        l.world.sessions.get_mut(&a).unwrap().reports.clear();
        assert!(refusal(&mut l, request(b, "again")).starts_with("You have already"));
    }

    #[tokio::test]
    async fn global_reports_need_a_verified_server_and_the_players_signature() {
        let mut l = Lobby::new(2, Default::default()).await;
        let (a, b) = (l.players[0], l.players[1]);
        let key = SigningKey::from_slice(&[7; 48]).unwrap();
        let pem = p384::pkcs8::EncodePublicKey::to_public_key_pem(&p384::PublicKey::from(key.verifying_key()), Default::default()).unwrap();
        for id in [a, b] {
            let signed = Signed { token: format!("token{id}"), signature: "s".into() };
            l.world.sessions.get_mut(&id).unwrap().identity = Some(Identity { signed, pem: pem.clone() });
        }
        let synced = l.world.get::<PlayerAuthenticationManager>(b, 7).unwrap().user_id.0.clone().unwrap();
        let sign = |text: &str| {
            let s: Signature = key.sign_prehash(&sha2::Sha256::digest(text)).unwrap();
            s.to_der().as_bytes().to_vec()
        };
        let global = |signature: Vec<u8>| ReportRequest { signature: Some(signature), global: true, ..request(b, "чит") };
        let good = sign(&format!("{synced};chit"));
        assert!(l.world.try_report(&mut l.server, a, global(good.clone())).unwrap_err().0.starts_with("Server is not verified"));
        l.world.auth.moderation = Some(std::sync::Arc::new(Verified));
        assert_eq!(l.world.try_report(&mut l.server, a, global(sign("other"))).unwrap_err().0, "Invalid report signature.");
        l.world.try_report(&mut l.server, a, global(good.clone())).unwrap();
        let events = l.world.take_round_events();
        let [RoundEvent::Report(report)] = events.as_slice() else { panic!("{events:?}") };
        let form = report.form("PASS", 7777, "192.0.2.1").unwrap();
        assert!(form.contains(&format!("&reason={}&", STANDARD.encode("chit"))), "{form}");
        assert!(form.contains(&format!("&signature={}&", STANDARD.encode(&good))));
        assert!(form.ends_with("&token=PASS&port=7777&serverIp=192.0.2.1"));
        assert_eq!(report.answer(Ok("OK")).unwrap().reported, Some(b));
        assert_eq!(report.answer(Ok("RateLimited")).unwrap().reported, None);
        assert_eq!(report.webhook_answer(true), None);
    }
}
