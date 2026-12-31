//! Player lifecycle from AddPlayer through PlayerAuthenticationManager.UserIdHook.
use crate::{
    auth::{self, Challenge, Signed},
    channel::{Channel, Message},
    incoming::{self, Incoming},
    permissions, player,
    state::*,
    wire::{self, Action},
    Game, World,
};
use sl_core::{ConnId, Server, RELIABLE};
use sl_mirror::{rpc::function_hash, NetworkReader, NetworkWriter, Result};
use sl_plugin::api::Player;

mod password;
mod reports;
pub use reports::{Report, ReportReply, ReportRequest};
pub use password::Login;
pub(crate) use password::Guesses;
mod remote_admin;
pub(crate) use remote_admin::{attachment_name, require, role_name, DrawableLines, Stripdown, BUILD_TIMESTAMP};
pub use remote_admin::parse_color;

pub(crate) struct Session {
    pub(crate) do_not_track: bool,
    pub(crate) group_override: Option<String>,
    /// `ServerRoles._group` with its name: what he got last, whatever became of the lists since.
    pub(crate) group: Option<(String, permissions::Group)>,
    claims: Option<permissions::Claims>,
    pub(crate) hidden_spectatable: bool,
    pub(crate) conn: ConnId,
    pub(crate) settings: incoming::Settings,
    challenge: Option<Challenge>,
    /// `EncryptedChannelManager.EcdhKeys` of an offline password login.
    exchange: Option<Challenge>,
    password_attempts: u32,
    password_cooldown: f32,
    identity: Option<reports::Identity>,
    /// `CheaterReport._commandRateLimit` and `_reportedPlayers`.
    reports: std::collections::VecDeque<f64>,
    reported: crate::HashSet<u32>,
    unverified_seconds: Option<f32>,
    pub(crate) user: Option<String>,
    nick_set: bool,
    pub(crate) voice: crate::voice::Voice,
    pub(crate) mutes: auth::Mutes,
    pub(crate) permissions: u64,
    pub(crate) staff: bool,
    global_kick: bool,
    pub(crate) bypass_bans: bool,
    admin_chat: bool,
    commands_synced: bool,
    real_ids: bool,
    global_text: Option<String>,
    hidden: Option<(bool, String)>,
    preference: i32,
    local_visibility: i32,
    badge: Option<Signed>,
    pub(crate) channel: Channel,
    /// `ReferenceHub.IsDummy` (`ClientInstanceMode.Dummy`).
    pub(crate) dummy: bool,
}
impl Session {
    /// FriendlyFireDetector.TakeAction notifies ServerRoles.AdminChatPerms.
    pub(crate) fn notify_admin(&mut self, srv: &mut Server, text: &str) {
        if self.admin_chat && self.user.is_some() {
            self.channel.ra_response(srv, self.conn, true, false, text, "");
        }
    }
    pub(crate) fn new(conn: ConnId) -> Self {
        Self {
            do_not_track: false,
            group_override: None,
            group: None,
            claims: None,
            hidden_spectatable: false,
            conn,
            settings: Default::default(),
            challenge: None,
            exchange: None,
            password_attempts: 0,
            password_cooldown: 0.,
            identity: None,
            reports: Default::default(),
            reported: Default::default(),
            unverified_seconds: None,
            user: None,
            nick_set: false,
            voice: Default::default(),
            mutes: Default::default(),
            permissions: 0,
            staff: false,
            global_kick: false,
            bypass_bans: false,
            admin_chat: false,
            commands_synced: false,
            real_ids: false,
            global_text: None,
            hidden: None,
            preference: 0,
            local_visibility: 0,
            badge: None,
            channel: Channel::default(),
            dummy: false,
        }
    }
}

fn bounded_chat(text: &str) -> String {
    if text.encode_utf16().count() <= 2000 {
        return text.to_owned();
    }
    String::from_utf16_lossy(&text.encode_utf16().take(2000).collect::<Vec<_>>()) + "..."
}

// CommandProcessor.ProcessQuery splits on literal spaces, retaining the
// unparsed tail as item 512. Tabs within a token are significant.
pub(crate) fn command_tokens(query: &str) -> Vec<&str> {
    let mut tail = query.trim();
    let mut tokens = Vec::new();
    while tokens.len() < 511 {
        let Some((token, rest)) = tail.split_once(' ') else {
            break;
        };
        tokens.push(token);
        tail = rest.trim_start_matches(' ');
    }
    if !tail.is_empty() {
        tokens.push(tail);
    }
    tokens
}

// RAUtils formats the entire argument segment, including the unsplit 512th token.
pub(crate) fn ban_arguments(args: &[&str], players: &[(u32, i32, &str)]) -> (Vec<u32>, Vec<String>) {
    use std::sync::LazyLock;
    static NAMES: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r#"@"(.*?)".|@[^\s.]+\."#).unwrap());
    let mut targets = Vec::new();
    let mut add = |net| {
        if !targets.contains(&net) {
            targets.push(net);
        }
    };
    let first = args[0];
    let rest = if first.starts_with('@') {
        let text = args.join(" ") + " ";
        NAMES
            .replace_all(&text, |m: &regex::Captures<'_>| {
                let name = m[0][1..].replace(['"', '.'], "");
                let mut found = players.iter().filter(|p| p.2 == name);
                if let (Some(p), None) = (found.next(), found.next()) {
                    add(p.0);
                }
                ""
            })
            .into_owned()
    } else {
        use icu_properties::{
            props::{GeneralCategory, GeneralCategoryGroup as G},
            CodePointMapData,
        };
        // RAUtils indexes a single UTF-16 char. A leading surrogate is neither.
        let category = first
            .encode_utf16()
            .next()
            .and_then(|u| char::from_u32(u.into()))
            .map(|c| CodePointMapData::<GeneralCategory>::new().get(c));
        for item in first.split('.') {
            if category.is_some_and(|c| G::DecimalNumber.contains(c)) {
                if let Some(p) = players
                    .iter()
                    .find(|p| item.trim_ascii().parse() == Ok(p.1))
                {
                    add(p.0);
                }
            } else if category.is_some_and(|c| G::Letter.contains(c)) {
                for p in players.iter().filter(|p| p.2 == item) {
                    add(p.0);
                }
            }
        }
        args[1..].join(" ")
    };
    (
        targets,
        rest.split(' ')
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .collect(),
    )
}

#[test]
fn selectors_classify_the_first_utf16_unit() {
    let players = [(7, 1, "Ada")];
    let select = |s: &str| ban_arguments(&[s, "1m", "why"], &players).0;
    // Nd chooses the numeric branch. Int32.TryParse still uses ASCII digits.
    assert_eq!(select("١.1.Ada"), [7]);
    assert!(select("１.Ada").is_empty());
    for letter in ["Ω", "é", "ǅ", "ʰ", "漢"] {
        assert_eq!(select(&format!("{letter}.Ada")), [7]);
    }
    for other in ["²", "Ⅳ", "◌", "\u{345}", "𐐀", "𝟙"] {
        assert!(select(&format!("{other}.Ada.1")).is_empty());
    }
}

#[test]
fn ban_selectors_and_resplit_tail() {
    let players = [
        (7, 1, "First Last"),
        (8, 2, "Twin"),
        (9, 3, "Twin"),
        (10, 4, "Ada"),
    ];
    let parse = |q: &str| ban_arguments(&command_tokens(q)[1..], &players);
    let (ids, rest) = parse(r#"ban @"First Last".@Ada. @Twin. @Ada. 0 some reason"#);
    assert_eq!(ids, [7, 10]);
    assert_eq!(rest, ["0", "some", "reason"]);
    assert_eq!(parse("ban 2.1.2.1. 0 reason").0, [8, 7]);
    assert_eq!(parse("ban Twin.Ada.Twin. 0 reason").0, [8, 9, 10]);
    let q = format!("ban {}0   reason  here", "@Ada. ".repeat(510));
    assert_eq!(command_tokens(&q).len(), 512);
    let (ids, rest) = parse(&q);
    assert_eq!(ids, [10]);
    assert_eq!(rest, ["0", "reason", "here"]);
}

// Misc.RelativeTimeToSeconds uses unchecked Int64 arithmetic and defaults to minutes for ban.
fn ban_seconds(input: &str) -> Option<i64> {
    let (number, factor) = match input.chars().last()? {
        's' | 'S' => (&input[..input.len() - 1], 1),
        'm' => (&input[..input.len() - 1], 60),
        'h' | 'H' => (&input[..input.len() - 1], 3600),
        'd' | 'D' => (&input[..input.len() - 1], 86400),
        'M' => (&input[..input.len() - 1], 2592000),
        'y' | 'Y' => (&input[..input.len() - 1], 31536000),
        _ => (input, 60),
    };
    Some(
        number
            .trim_ascii()
            .parse::<i64>()
            .ok()?
            .wrapping_mul(factor)
            .max(0),
    )
}

#[test]
fn command_spacing_and_reason_boundary() {
    assert_eq!(command_tokens("  ban  3.   0  "), ["ban", "3.", "0"]);
    assert_eq!(command_tokens("ban 3. 0\tbad"), ["ban", "3.", "0\tbad"]);
    assert_eq!(
        command_tokens("ban 3. 0  bad\tname"),
        ["ban", "3.", "0", "bad\tname"]
    );
    let long = "x ".repeat(511) + "last  two";
    assert_eq!(command_tokens(&long)[511], "last  two");
}

#[test]
fn stock_ban_durations() {
    for s in ["0", "-5", "+00", "-1Y", "0m", "-2D", "-10s"] {
        assert_eq!(ban_seconds(s), Some(0));
    }
    for (s, t) in [
        ("1", 60),
        ("2m", 120),
        ("1M", 2592000),
        ("1H", 3600),
        ("1d", 86400),
        ("1S", 1),
        ("1y", 31536000),
    ] {
        assert_eq!(ban_seconds(s), Some(t));
    }
    for s in ["", "s", "0w", "-", "1h30m", "9223372036854775808"] {
        assert_eq!(ban_seconds(s), None);
    }
}

#[test]
fn chat_limit_counts_utf16_code_units() {
    let full = "🦀".repeat(1000);
    assert_eq!(bounded_chat(&full), full);
    assert_eq!(bounded_chat(&format!("{full}a")), format!("{full}..."));
    assert_eq!(
        bounded_chat(&format!("{}🦀", "a".repeat(1999))),
        format!("{}�...", "a".repeat(1999))
    );
}

fn target_text(
    srv: &mut Server,
    receiver: ConnId,
    n: u32,
    index: u8,
    rpc: &str,
    value: Option<&str>,
) {
    let mut body = NetworkWriter::new();
    if body.write_string(value).is_ok() {
        srv.send_target_rpc(
            Some(receiver),
            n,
            index,
            function_hash(rpc),
            body.as_slice(),
            RELIABLE,
        );
    }
}

fn target(srv: &mut Server, n: u32, index: u8, name: &str, body: &[u8]) {
    srv.send_target_rpc(None, n, index, function_hash(name), body, RELIABLE);
}

impl World {
    /// GameConsoleTransmission.SendToClient: "color#text" on the encrypted console channel.
    pub(crate) fn game_console(&mut self, srv: &mut Server, id: u32, text: &str, color: &str) {
        if let Some(session) = self.sessions.get_mut(&id) {
            let conn = session.conn;
            session.channel.console(srv, conn, &format!("{color}#{text}"));
        }
    }
    /// Register an SSS definition. Only plaintext uses the UTF-16 character limit.
    pub fn define_setting(&mut self, code: u8, id: i32, limit: usize) {
        self.defined_settings.insert((code, id), limit);
    }
    pub fn setting(&self, hub: u32, code: u8, id: i32) -> Option<&crate::SettingValue> {
        self.sessions.get(&hub)?.settings.specific.get(&(code, id))
    }
    pub(crate) fn start_host(&mut self, n: u32) {
        self.logs.start();
        let slots = self.auth.config.max_players.max(0) as u16;
        let pastebin = self.auth.config.serverinfo_pastebin_id.clone();
        let class = self.edit::<CharacterClassManager>(n, 1, 3);
        class.pastebin = Text(Some(pastebin));
        class.max_players = slots;
        self.edit::<EncryptedChannelManager>(n, 8, 1).random = Text(Some(auth::random(32)));
        self.publish_password(n);
        self.edit::<NicknameSync>(n, 3, 8).nick = Text(Some("Dedicated Server".into()));
        self.publish_id(n, "ID_Dedicated".into());
    }
    pub(crate) fn publish_id(&mut self, n: u32, synced: String) {
        // The client's UserIdHook interprets nonempty, non-reserved IDs as ReadyClient.
        self.edit::<PlayerAuthenticationManager>(n, 7, 1).user_id = Text(Some(synced));
    }
    fn refresh_real_id(&self, srv: &mut Server, n: u32) {
        for viewer in self.sessions.values().filter(|v| v.real_ids) {
            target_text(
                srv,
                viewer.conn,
                n,
                7,
                wire::REAL_ID,
                self.sessions[&n].user.as_deref(),
            );
        }
    }
    fn hide_tag(
        &mut self,
        srv: &mut Server,
        n: u32,
        global: bool,
        text: String,
        notify_owner: bool,
    ) {
        for (&id, viewer) in &self.sessions {
            if (notify_owner && id == n) || permissions::view_hidden(viewer.permissions, global) {
                target_text(srv, viewer.conn, n, 0, wire::HIDDEN, Some(&text));
            }
        }
        self.sessions.get_mut(&n).unwrap().hidden = Some((global, text));
    }
    fn set_badge(&mut self, srv: &mut Server, n: u32, visible: bool) {
        let Some(badge) = self.sessions[&n].badge.clone() else {
            return;
        };
        srv.send_rpc(n, 0, function_hash(wire::RESET), &[], RELIABLE, true);
        self.sessions.get_mut(&n).unwrap().hidden = None;
        if !visible {
            if let Some(text) = self.sessions[&n].global_text.clone() {
                self.hide_tag(srv, n, true, text, false);
            }
        }
        let roles = self.edit::<ServerRoles>(n, 0, 15);
        roles.text = Text(None);
        roles.color = Text(None);
        roles.badge = Text(visible.then_some(badge.token));
        roles.signature = Text(Some(badge.signature));
    }
    /// `ServerRoles.RefreshPermissions`, or `SetGroup` after a command that asked the plugins already. False if a plugin refused, and
    /// whether the badge covers the global one if he belongs to a group.
    fn local_group(&mut self, srv: &mut Server, n: u32, refresh: bool, asked: bool) -> (bool, Option<bool>) {
        let mut allowed = true;
        let cover = self.give_group(srv, n, refresh, asked, &mut allowed);
        (allowed, cover)
    }
    fn give_group(&mut self, srv: &mut Server, n: u32, refresh: bool, asked: bool, allowed: &mut bool) -> Option<bool> {
        let verified = self.auth.verified();
        let named = |world: &World| {
            let session = world.sessions.get(&n)?;
            let name = world.permissions.group_name(session.user.as_deref()?, session.group_override.as_deref())?;
            Some((name.to_owned(), world.permissions.named(name)?.clone()))
        };
        let mut group = named(self);
        if let Some((name, _)) = group.as_ref().filter(|_| !asked) {
            let event = ask!(self, srv, PlayerChangingGroup { player: Player(n), group: Some(name.clone()) });
            match event {
                // A plugin gives him another one.
                Some(event) if event.group.as_ref() != Some(name) => {
                    self.sessions.get_mut(&n)?.group_override = Some(event.group.unwrap_or_else(|| "-1".into()));
                    group = named(self);
                }
                Some(_) => {}
                // He keeps what he has.
                None => {
                    *allowed = false;
                    return None;
                }
            }
        }
        let session = self.sessions.get_mut(&n)?;
        session.permissions = session.claims.as_ref().map_or(0, |claims| self.permissions.global(claims, verified));
        session.group = group;
        let g = session.group.as_ref()?.1.clone();
        session.permissions |= g.bits;
        let source = if session.group_override.is_some() { "set by server administrator" } else { "local permissions" };
        session.channel.console(srv, session.conn, &format!("cyan#Updating your group on server ({source})..."));
        if permissions::access(session.permissions).0 {
            session.password_attempts = 0;
            session.channel.console(srv, session.conn, &format!("cyan#Your remote admin access has been granted ({source})."));
        }
        let text = format!("{} has been assigned to group {}.", self.logged_name(n), g.text);
        self.log(crate::server_logs::Module::Permissions, crate::server_logs::Type::ConnectionUpdate, &text);
        let session = self.sessions.get_mut(&n)?;
        if g.color == "none" {
            srv.send_rpc(n, 0, function_hash(wire::RESET), &[], RELIABLE, true);
            return Some(g.cover);
        }
        let hidden = !refresh
            && (session.local_visibility == 2 || (g.hidden && session.local_visibility != 1));
        let cover = if hidden {
            session.preference == 2
        } else {
            g.cover
        };
        if hidden {
            self.hide_tag(srv, n, false, g.text.clone(), true);
        } else {
            session.hidden = None;
            srv.send_rpc(n, 0, function_hash(wire::RESET), &[], RELIABLE, true);
        }
        let roles = self.edit::<ServerRoles>(n, 0, 3);
        roles.text = Text((!hidden).then_some(g.text));
        roles.color = Text(Some(if hidden { "default".into() } else { g.color }));
        Some(cover)
    }
    pub(crate) fn refresh_local(&mut self, srv: &mut Server, n: u32, hide: bool) {
        self.renew_group(srv, n, hide, false);
    }
    /// `asked`: the plugins had their say about the group.
    pub(crate) fn renew_group(&mut self, srv: &mut Server, n: u32, hide: bool, asked: bool) {
        let roles = self.edit::<ServerRoles>(n, 0, 15);
        roles.text = Text(None);
        roles.color = Text(None);
        roles.badge = Text(None);
        roles.signature = Text(None);
        self.sessions.get_mut(&n).unwrap().hidden = None;
        srv.send_rpc(n, 0, function_hash(wire::RESET), &[], RELIABLE, true);
        let (allowed, cover) = self.local_group(srv, n, true, asked);
        if allowed {
            self.finalize_group(srv, n);
            if asked || cover.is_some() {
                self.tell_group(srv, n);
            }
        }
        if hide {
            if let Some(text) = self.get::<ServerRoles>(n, 0).unwrap().text.0.clone() {
                let roles = self.edit::<ServerRoles>(n, 0, 3);
                roles.text = Text(None);
                roles.color = Text(None);
                self.hide_tag(srv, n, false, text, false);
            }
        }
    }
    fn finalize_group(&mut self, srv: &mut Server, n: u32) {
        let session = self.sessions.get_mut(&n).unwrap();
        let bits = session.permissions;
        let receiver = session.conn;
        let (ra, gameplay) = permissions::access(bits);
        session.admin_chat = bits & (1 << 23) != 0;
        target(srv, n, 0, wire::ADMIN, &[u8::from(ra)]);
        if ra && !std::mem::replace(&mut session.commands_synced, true) {
            target(srv, n, 9, wire::COMMAND_LIST, &permissions::commands(self.plugin_commands()));
        }
        let session = self.sessions.get_mut(&n).unwrap();
        target(srv, n, 9, wire::GAMEPLAY, &[u8::from(gameplay)]);
        let allow = permissions::real_ids(bits, session.staff);
        let send_ids = allow || session.real_ids;
        session.real_ids = allow;
        for id in self.hub_ids() {
            let other = self.sessions.get(&id);
            if send_ids {
                let user = if !allow {
                    None
                } else if Some(id) == self.host {
                    Some("ID_Dedicated")
                } else {
                    other.and_then(|s| s.user.as_deref())
                };
                target_text(srv, receiver, id, 7, wire::REAL_ID, user);
            }
            if let Some((global, text)) = other.and_then(|s| s.hidden.as_ref()) {
                if !text.is_empty() && permissions::view_hidden(bits, *global) {
                    target_text(srv, receiver, id, 0, wire::HIDDEN, Some(text));
                }
            }
        }
        let scope = match (
            permissions::view_hidden(bits, false),
            permissions::view_hidden(bits, true),
        ) {
            (true, true) => "local and global",
            (true, false) => "local only",
            (false, true) => "global only",
            _ => "",
        };
        if !scope.is_empty() {
            let text = format!("gray#Hidden badges ({scope}) have been displayed for you (if there are any).");
            self.sessions.get_mut(&n).unwrap().channel.console(srv, receiver, &text);
        }
    }
    fn tell_group(&mut self, srv: &mut Server, n: u32) {
        tell!(self, srv, PlayerChangedGroup { player: Player(n), group: self.group_name(n) });
    }
    fn authenticate(&mut self, srv: &mut Server, n: u32, response: auth::Response) {
        let session = self.sessions.get_mut(&n).unwrap();
        let c = session.conn;
        let Some(challenge) = session.challenge.take() else {
            session.channel.console(
                srv,
                c,
                "yellow#Authentication token was not requested by the server.",
            );
            return;
        };
        session.unverified_seconds = None;
        let Some(conn) = srv.connection(c) else {
            return;
        };
        let addr = conn.address();
        let endpoint = conn.addr;
        let player = self.edit::<ReferenceHub>(n, 16, 0).id.0;
        let accepted = match self
            .auth
            .verify(response, &challenge, player, endpoint, &addr)
        {
            Ok(a) => a,
            Err(refusal) => {
                self.refuse(srv, n, &addr, refusal);
                return;
            }
        };
        tracing::info!(
            "{} authenticated from endpoint {endpoint}. Player ID assigned: {player}. Auth token serial number: {}.",
            accepted.user,
            accepted.serial
        );
        if !self.auth.config.same_account_joining {
            for (&id, other) in &self.sessions {
                if other.conn != c && other.user.as_ref() == Some(&accepted.user) {
                    tracing::info!(
                        "Player {} ({}, {addr}) has been kicked from the server, because he has just joined the server again from IP address {addr}.",
                        accepted.user,
                        self.player_id(id).unwrap_or_default()
                    );
                    srv.kick(
                        other.conn,
                        "Only one player instance of the same player is allowed.",
                    );
                }
            }
        }
        self.new_players.push(accepted.new_player);
        self.publish_id(n, accepted.synced);
        let session = self.sessions.get_mut(&n).unwrap();
        for msg in accepted.mute_notices.notices() {
            session.channel.console(srv, c, &format!("red#{msg}"));
        }
        session.identity = Some(reports::Identity { signed: accepted.signed, pem: accepted.pem });
        session.do_not_track = accepted.do_not_track;
        session.bypass_bans = accepted.bypass_bans;
        session.mutes = accepted.mutes;
        srv.send_bytes(c, wire::mute_message(session.mutes.0).as_slice(), RELIABLE);
        let authenticated = format!(
            "{} authenticated from endpoint {endpoint}. Player ID assigned: {player}. Auth token serial number: {}.",
            accepted.user, accepted.serial
        );
        session.user = Some(accepted.user);
        session.nick_set = true;
        session.channel.key = Some(accepted.key);
        self.log_connection(&authenticated);
        self.update_nickname(srv, n, accepted.nick);
        if accepted.do_not_track {
            let text = format!("{} connected from IP address {addr} sent Do Not Track signal.", self.logged_name(n));
            self.log_connection(&text);
        }
        let hello = format!("green#Hi {}! You have been authenticated on this server.", self.ra_nick(n).name());
        self.sessions.get_mut(&n).unwrap().channel.console(srv, c, &hello);
        self.refresh_real_id(srv, n);
        self.settings_joined(srv, n);
        self.late_join(srv, n);
        let (_, cover) = self.local_group(srv, n, false, false);
        if cover.is_some() {
            self.finalize_group(srv, n);
            self.tell_group(srv, n);
        }
        let verified = self.auth.verified();
        let session = self.sessions.get_mut(&n).unwrap();
        match accepted.badge {
            Ok(Some(badge)) => {
                session.permissions |= self.permissions.global(&badge.claims, verified);
                session.staff = badge.claims.staff;
                session.global_kick = badge.claims.global_kick();
                session.claims = Some(badge.claims);
                session.global_text = badge.text;
                session.badge = badge.signed;
                if session.badge.is_some() {
                    if cover == Some(true) && session.preference != 1 {
                        session.channel.console(srv,c,"yellow#Your global badge is covered by server badge. Use \".gtag\" command in the game console to show your global badge.");
                    } else if badge.hidden {
                        session.channel.console(srv,c,"yellow#Your global badge has been granted, but it's hidden. Use \".gtag\" command in the game console to show your global badge.");
                        if let Some(text) = session.global_text.clone() {
                            self.hide_tag(srv, n, true, text, false);
                        }
                    } else {
                        session
                            .channel
                            .console(srv, c, "cyan#Your global badge has been granted.");
                        self.set_badge(srv, n, true);
                    }
                }
                self.finalize_group(srv, n);
                self.tell_group(srv, n);
            }
            Err(reason) => session.channel.console(
                srv,
                c,
                &format!("red#Your global badge token is invalid. Reason: {reason}"),
            ),
            Ok(None) => {}
        }
        tell!(self, srv, PlayerJoined { player: Player(n) });
    }
    /// RejectAuthentication and the kicks of CheckBans.
    fn refuse(&mut self, srv: &mut Server, n: u32, addr: &str, refusal: auth::Refusal) {
        use auth::Refusal;
        let failed = |user: Option<String>, reason: &str| {
            let user = user.as_deref().unwrap_or("(unknown)");
            format!("Player {user} ({addr}) failed to authenticate: {reason}")
        };
        let (message, console, log) = match refusal {
            Refusal::Kicked { message, console, log } => (message, console, log),
            Refusal::Rejected { reason, user, mut console } => {
                let message = format!("Authentication failure: {reason}");
                console.push(message.clone());
                (message, console, failed(user, &reason))
            }
            Refusal::Exception(cause) => {
                tracing::error!("Exception during authentication (client address: {addr}): {cause}");
                let reason = "server exception during authentication!";
                let message = format!("Authentication failure: {reason}");
                (message.clone(), vec![message], failed(None, reason))
            }
        };
        tracing::info!("{log}");
        let session = self.sessions.get_mut(&n).unwrap();
        for line in console {
            session.channel.console(srv, session.conn, &format!("red#{line}"));
        }
        srv.kick(session.conn, &message);
    }
    fn log_connection(&mut self, text: &str) {
        self.log(crate::server_logs::Module::Networking, crate::server_logs::Type::ConnectionUpdate, text);
    }
    /// NicknameSync.UpdateNickname.
    fn update_nickname(&mut self, srv: &mut Server, n: u32, nick: std::result::Result<String, auth::BadNick>) {
        use auth::BadNick;
        /// 50 years, in seconds.
        const FOREVER: i64 = 1_577_847_600;
        let bad = match nick {
            Ok(nick) => return self.set_nick(n, nick),
            Err(bad) => bad,
        };
        let conn = self.sessions[&n].conn;
        let addr = srv.connection(conn).map(|c| c.address()).unwrap_or_default();
        let ban = match bad {
            BadNick::Null => Some(("passing null name", "Null name")),
            BadNick::TooLong => Some(("passing a too long name", "Too long name")),
            BadNick::Empty => None,
        };
        if let Some((why, reason)) = ban {
            tracing::info!("Banned {addr} for {why}.");
            if let Err(e) = self.ban_player(srv, None, n, FOREVER, reason) {
                tracing::error!("Failed to ban {addr}: {e}");
            }
        } else {
            tracing::info!("Kicked {addr} for having an empty name.");
            srv.kick(conn, "You may not have an empty name.");
        }
        self.set_nick(n, bad.nick().into());
    }
    /// NicknameSync.SetNick, with the filter of the server config.
    fn set_nick(&mut self, n: u32, nick: String) {
        let config = &self.auth.config;
        let mut shown = None;
        if !config.nickname_filter.is_empty() {
            // .NET patterns may look around, which the regex crate cannot.
            match fancy_regex::Regex::new(&format!("(?i){}", config.nickname_filter)) {
                Ok(filter) => {
                    shown = Some(match filter.try_replacen(&nick, 0, config.nickname_filter_replacement.as_str()) {
                        Ok(text) => text.into_owned(),
                        Err(e) => {
                            tracing::error!("Error when filtering nick {nick}: {e}");
                            "(filter failed)".into()
                        }
                    });
                }
                Err(e) => tracing::error!("Invalid nickname_filter: {e}"),
            }
        }
        let user = self.sessions.get(&n).and_then(|s| s.user.as_deref()).unwrap_or_default();
        let text = format!("Nickname of {user} is now {nick}.");
        if let Some(shown) = shown.filter(|shown| *shown != nick) {
            self.edit::<NicknameSync>(n, 3, 16).display = Text(Some(shown));
        }
        self.edit::<NicknameSync>(n, 3, 8).nick = Text(Some(nick));
        tracing::info!("{text}");
        self.log_connection(&text);
    }
    /// CharacterClassManager.SyncServerCmdBinding.
    fn sync_bindings(&self, srv: &mut Server, n: u32) {
        const CHANGE: &str = "System.Void CharacterClassManager::TargetChangeCmdBinding(UnityEngine.KeyCode,System.String)";
        for (key, command) in self.bindings.iter().filter(|(_, c)| c.starts_with(['.', '/'])) {
            let mut w = NetworkWriter::new();
            w.write_i32(*key);
            w.write_string(Some(command)).unwrap();
            target(srv, n, 1, CHANGE, w.as_slice());
        }
    }
    fn start_hubs(&mut self, srv: &mut Server) {
        for n in std::mem::take(&mut self.pending_start) {
            if let Some(conn) = self.sessions.get(&n).map(|s| s.conn) {
                let mut version = NetworkWriter::new();
                version.write_string(Some(wire::VERSION)).unwrap();
                target(srv, n, 13, wire::CHECK, version.as_slice());
                srv.send_bytes(conn, self.role_pack(srv, n).as_slice(), RELIABLE);
                self.sync_landlines(srv, conn);
                self.sync_audio_logs(srv);
                self.sync_simulators(srv, conn);
                for id in self.hub_ids() {
                    let to = crate::subroutines::Recipients::Conn(conn);
                    self.sync_953(srv, id, "Scp953DisguiseController", to);
                    self.sync_953(srv, id, "Scp953FoxHuntAbility", to);
                    self.sync_camera(srv, id, conn);
                    self.sync_skeleton(srv, id, crate::subroutines::Recipients::Conn(conn));
                    self.sync_radio(srv, id, conn);
                }
            }
            self.publish_password(n);
            let inventory = self.edit::<Inventory>(n, 19, 0b11110);
            inventory.stamina = 1.;
            inventory.limit = f32::MAX;
            inventory.movement = 1.;
            inventory.sprint = 1.;
        }
    }
    fn fixed_update(&mut self, srv: &mut Server) {
        self.update_escape_barrier(srv);
        for (&n, session) in &mut self.sessions {
            if session.password_cooldown > 0. {
                session.password_cooldown -= FIXED_STEP;
            }
            let Some(elapsed) = session.unverified_seconds.as_mut() else {
                continue;
            };
            if session.challenge.is_none()
                && srv.connection(session.conn).is_some_and(|c| c.is_ready)
            {
                let challenge = Challenge::new();
                target(srv, n, 7, wire::REQUEST, challenge.payload().as_slice());
                session.challenge = Some(challenge);
            }
            *elapsed += FIXED_STEP;
            if *elapsed > self.auth.config.authentication_timeout as f32 {
                session.unverified_seconds = None;
                session.challenge = None;
                srv.kick(
                    session.conn,
                    "Authentication failure: authentication timeout exceeded.",
                );
            }
        }
    }
    fn console(
        &mut self,
        srv: &mut Server,
        n: u32,
        packet: crate::channel::Envelope,
    ) -> Result<()> {
        let session = self.sessions.get_mut(&n).unwrap();
        let Some(cmd) = session.channel.receive(
            packet,
            srv.local_time(),
            permissions::access(session.permissions).0,
        )?
        else {
            return Ok(());
        };
        if !session
            .channel
            .can_execute(srv.local_time(), &self.auth.config)
        {
            if self.auth.config.ratelimit_kick {
                srv.kick(session.conn, "Reason: Exceeding rate limit.");
            }
            return Ok(());
        }
        if session.user.is_none() {
            return Ok(());
        }
        match cmd {
            Message::Console(cmd) => self.client_command(srv, n, &cmd),
            Message::AdminChat(text) => {
                if !session.admin_chat {
                    let denied = "You don't have permissions to access Admin Chat!";
                    session
                        .channel
                        .console(srv, session.conn, &format!("red#{denied}"));
                    session.channel.reply(srv, session.conn, false, denied);
                    return Ok(());
                }
                self.admin_chat(srv, Some(n), &text);
            }
            Message::RemoteAdmin(query) if permissions::access(session.permissions).0 => {
                self.process_query(srv, n, &query);
            }
            _ => {}
        }
        Ok(())
    }

    /// CommandProcessor.ProcessAdminChat, after the permission check.
    pub(crate) fn admin_chat(&mut self, srv: &mut Server, n: Option<u32>, text: &str) {
        let clean = text
            .replace('~', "-")
            .replace('<', "[")
            .replace(r"\u003c", "[")
            .replace('>', "]")
            .replace(r"\u003e", "]");
        let clean = clean.trim();
        if !clean.chars().any(|c| c != '@' && !c.is_whitespace()) {
            return;
        }
        let player = n.map(Player);
        let Some(asked) = ask!(self, srv, AdminChatSending { player, message: bounded_chat(clean) }) else {
            return;
        };
        let clean = asked.message;
        let name = self.sender_name(n);
        tracing::info!("[AC {name}] {clean}");
        self.log(crate::server_logs::Module::Administrative, crate::server_logs::Type::AdminChat, &format!("[{name}] {clean}"));
        let content = format!("{}!{clean}", n.or(self.host).unwrap_or_default());
        for target in self.sessions.values_mut().filter(|s| s.admin_chat && s.user.is_some()) {
            target.channel.admin_chat(srv, target.conn, &content);
        }
        tell!(self, srv, AdminChatSent { player, message: clean });
    }

    /// BanPlayer.ValidateNick.
    pub(crate) fn ban_nickname(&self, name: &str) -> String {
        let config = &self.auth.config;
        let mut original = if name.is_empty() { "(no nick)" } else { name }.to_owned();
        if config.ban_nickname_trimunicode {
            original.retain(|c| c.is_ascii());
        }
        let units: Vec<_> = original.encode_utf16().take(config.ban_nickname_maxlength).collect();
        String::from_utf16_lossy(&units)
    }

    /// BanPlayer.KickUser.
    pub(crate) fn kick_player(&mut self, srv: &mut Server, sender: Option<u32>, target: u32, reason: &str) {
        let Some(conn) = self.sessions.get(&target).map(|s| s.conn) else { return };
        let (player, issuer) = (sl_plugin::api::Player(target), sender.map(sl_plugin::api::Player));
        let Some(asked) = ask!(self, srv, PlayerKicking { player, issuer, reason: reason.to_owned() }) else { return };
        srv.kick(conn, &format!("You have been kicked. Reason: {}", asked.reason));
        tell!(self, srv, PlayerKicked { player, issuer, reason: asked.reason });
    }
    /// BanPlayer.BanUser, or KickUser without `seconds`.
    pub(crate) fn ban_player(
        &mut self,
        srv: &mut Server,
        sender: Option<u32>,
        target: u32,
        seconds: i64,
        reason: &str,
    ) -> std::io::Result<()> {
        let Some(session) = self.sessions.get(&target) else { return Ok(()) };
        if seconds <= 0 {
            self.kick_player(srv, sender, target, reason);
            return Ok(());
        }
        let known = crate::friendly_fire::Known {
            user: session.user.clone(),
            address: srv.connection(session.conn).map(|c| c.address()).unwrap_or_default(),
            bypass: session.bypass_bans,
        };
        let nick = self.get::<NicknameSync>(target, 3).and_then(|n| n.nick.0.clone());
        self.ban_known(srv, sender, target, known, nick.as_deref().unwrap_or("(null)"), seconds, reason)
    }
    /// BanPlayer.BanUser for a Footprint, whose player can be gone.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ban_known(
        &mut self,
        srv: &mut Server,
        sender: Option<u32>,
        target: u32,
        known: crate::friendly_fire::Known,
        nick: &str,
        seconds: i64,
        reason: &str,
    ) -> std::io::Result<()> {
        use sl_plugin::{api::Player, types::BanKind};
        if known.bypass {
            return Ok(());
        }
        let (player, issuer) = (Player(target), sender.map(Player));
        let Some(asked) = ask!(self, srv, PlayerBanning { player, issuer, seconds: seconds as u64, reason: reason.to_owned() }) else {
            return Ok(());
        };
        let (seconds, reason) = (asked.seconds.clamp(1, u32::MAX.into()), asked.reason);
        let (name, by) = (self.ban_nickname(nick), self.sender_name(sender));
        let address = self.auth.config.ip_banning.then_some(known.address);
        for (kind, id) in [(BanKind::Ip, address), (BanKind::UserId, known.user)] {
            if let Some(id) = id.filter(|id| !id.is_empty()) {
                self.issue_ban(srv, kind, &id, (&name, &by), &reason, seconds as u32)?;
            }
        }
        let message = format!("You have been banned. Reason: {reason}");
        tell!(self, srv, PlayerBanned { player, issuer, seconds, reason });
        if let Some(session) = self.sessions.get(&target) {
            srv.kick(session.conn, &message);
        }
        Ok(())
    }
    /// What BanCommand tells everybody about it.
    pub(crate) fn broadcast_ban(&mut self, srv: &mut Server, target: u32, kick: bool) -> std::io::Result<()> {
        let config = &self.auth.config;
        let (on, template, duration) = if kick {
            (config.broadcast_kicks, &config.broadcast_kick_text, config.broadcast_kick_duration)
        } else {
            (
                config.broadcast_bans,
                &config.broadcast_ban_text,
                config.broadcast_ban_duration,
            )
        };
        if let Some(host) = self.host.filter(|_| on) {
            let combined = self.ra_nick(target).combined();
            let mut body = NetworkWriter::new();
            body.write_string(Some(&template.replace("%nick%", &combined)))
                .map_err(std::io::Error::other)?;
            body.write_u16(duration);
            body.write_u8(0);
            srv.send_rpc(host, 10, (-775219482i32) as u16, body.as_slice(), RELIABLE, true);
        }
        Ok(())
    }

    /// PlayerCommandSender.KickPower.
    pub(crate) fn kick_power(&self, id: u32) -> u8 {
        let s = &self.sessions[&id];
        if s.global_kick {
            return u8::MAX;
        }
        s.group.as_ref().map_or(0, |(_, g)| g.kick_power)
    }

    /// ServerRoles.Group.RequiredKickPower.
    pub(crate) fn required_kick_power(&self, id: u32) -> u8 {
        self.sessions[&id].group.as_ref().map_or(0, |(_, g)| g.required_kick_power)
    }

    /// A player may kick others whose required kick power is not above theirs.
    pub fn can_kick(&self, sender: u32, target: u32) -> bool {
        self.sessions.get(&sender).is_some_and(|s| s.user.is_some() && s.permissions & 7 != 0)
            && self.sessions.get(&target).is_some_and(|s| s.user.is_some())
            && self.kick_power(sender) >= self.required_kick_power(target)
    }
}

// globalgamemanagers / TimeManager.Fixed Timestep (RationalTime).
pub(crate) const FIXED_STEP: f32 = 2_822_399. / 141_120_000.;
impl Game for World {
    fn on_connected(&self, srv: &mut Server, conn: ConnId) {
        if let Some(seed) = self.seed {
            srv.send_bytes(
                conn,
                crate::facility::seed_message(seed).as_slice(),
                RELIABLE,
            );
        }
    }
    fn hub_count(&self) -> usize {
        self.sessions.len() + usize::from(self.host.is_some())
    }
    fn take_round_events(&mut self) -> Vec<crate::RoundEvent> {
        std::mem::take(&mut self.round.events)
    }
    fn log_network(&mut self, text: &str, rate_limit: bool) {
        use crate::server_logs::{Module, Type};
        let kind = if rate_limit { Type::AuthRateLimit } else { Type::ConnectionUpdate };
        self.log(Module::Networking, kind, text);
    }
    fn take_server_logs(&mut self) -> Vec<crate::LogOutput> {
        World::take_server_logs(self)
    }
    fn console_subscribed(&self) -> bool {
        World::console_subscribed(self)
    }
    fn print_console(&mut self, srv: &mut Server, line: &str) {
        World::print_console(self, srv, line);
    }
    fn console_command(&mut self, srv: &mut Server, line: &str) -> Option<String> {
        World::console_command(self, srv, line)
    }
    fn message_ids(&self) -> Vec<(u16, bool)> {
        incoming::handlers()
    }
    fn on_add_player(&mut self, srv: &mut Server, c: ConnId) {
        let Some(n) = srv.add_player_for_connection(c, player::identity(), self) else {
            return;
        };
        if let Some(conn) = srv.connection_mut(c) {
            conn.ip_override = self
                .auth
                .preauth
                .real_ip_addresses
                .get(&conn.peer)
                .map(|ip| ip.clone());
        }
        let mut session = Session {
            settings: self.pending_settings.remove(&c).unwrap_or_default(),
            unverified_seconds: self.auth.config.online_mode.then_some(0.),
            ..Session::new(c)
        };
        if !self.auth.config.online_mode {
            let user = format!(
                "ID_Offline_{n}_{}",
                crate::chance::utc().unix_timestamp()
            );
            self.publish_id(n, auth::hash_id(&user));
            session.user = Some(user);
        }
        self.sessions.insert(n, session);
        self.afk_added(n);
        srv.send_bytes(c, self.deadman_message().as_slice(), sl_core::RELIABLE);
        self.sync_waves(srv,c,true);
        if self.decon_id.is_some() {
            srv.send_bytes(c, self.decon.elapsed_message().as_slice(), sl_core::RELIABLE);
        }
        self.ff_joined(n);
        self.traits_player_joined(srv);
        self.send_disarmed(srv, c);
        self.send_hidden_spectatables(srv, c);
        self.send_fpc_controllers(srv, c);
        self.send_appearance(srv, c);
        self.send_firearms(srv, c);
        self.send_scp1509(srv, c);
        self.send_micro_hids(srv, c);
        self.send_keycards(srv, c);
        self.send_inspections(srv, c);
        if !self.auth.config.online_mode {
            self.settings_joined(srv, n);
            self.late_join(srv, n);
        }
    }
    fn on_leaving(&mut self, srv: &mut Server, c: &sl_core::Connection, disconnect_drop: bool) {
        if let Some(id) = c.identity {
            // Whoever never got past the login was not here for the plugins.
            if self.sessions.get(&id).is_some_and(|s| s.user.is_some()) {
                tell!(self, srv, PlayerLeft { player: Player(id) });
            }
            if disconnect_drop && self.current_role(id).is_some_and(|r| r.role.team() != crate::roles::Team::Dead) {
                use crate::damage::{translations, DamageHandler};
                self.deal_damage(srv, id, DamageHandler::universal(-1., translations::UNKNOWN));
            }
            self.ff_left(c, id);
            self.settings_left(id);
            if self.sessions.get(&id).is_some_and(|s| !s.dummy) {
                let role = self.current_role(id).map_or(crate::roles::RoleTypeId::None, |r| r.role);
                let text = format!("{} disconnected from IP address {}. Last class: {role:?}.", self.logged_name(id), c.address());
                tracing::info!("{text}");
                self.log(crate::server_logs::Module::Networking, crate::server_logs::Type::ConnectionUpdate, &text);
            }
        }
        self.pending_settings.remove(&c.id);
    }
    fn on_message(
        &mut self,
        srv: &mut Server,
        c: ConnId,
        id: u16,
        r: &mut NetworkReader<'_>,
    ) -> Result<()> {
        let msg = incoming::read(id, r)?;
        let hub = srv
            .connection(c)
            .and_then(|v| v.identity)
            .filter(|n| self.sessions.contains_key(n));
        match (hub, msg) {
            (Some(n), Incoming::Auth(response)) if self.auth.config.online_mode => {
                self.authenticate(srv, n, response)
            }
            (Some(n), Incoming::Voice { speaker, channel, data }) => {
                self.relay_voice(srv, n, speaker, channel, data)
            }
            (Some(n), Incoming::Radio(cmd)) => self.radio_command(srv, n, cmd),
            (Some(n), Incoming::Flashlight(serial, on)) => self.toggle_flashlight(srv, n, serial, on),
            (Some(n), Incoming::Landline(phone)) => self.landline_report(srv, n, phone),
            (Some(n), Incoming::TeslaHit { gate, reason }) => {
                self.receive_tesla_hit(srv, n, gate, reason)
            }
            (Some(n), Incoming::Subroutine(msg)) => self.process_subroutine(srv, n, msg),
            (Some(n), Incoming::Autosync { serial, kind, payload }) => {
                self.process_autosync(srv, n, serial, kind, payload)
            }
            (Some(n), Incoming::Disarm(player, disarm)) => {
                let hubs = self.hub_ids();
                if let Some(target) = hubs.into_iter().find(|&id| self.player_id(id) == Some(player as i32)) {
                    self.receive_disarm(srv, n, target, disarm);
                }
            }
            (Some(n), Incoming::Attachments(code)) => self.change_workstation_attachments(srv, n, code),
            (Some(n), Incoming::Search(request)) => self.receive_search(srv, n, request),
            (Some(n), Incoming::Throwable(request)) => self.receive_throwable(srv, n, request),
            (Some(n), Incoming::SearchAbort(request)) => self.abort_search(srv, n, request),
            (Some(n), Incoming::UsableStatus(status, serial)) => {
                self.receive_usable_status(srv, n, status, serial)
            }
            (Some(n), Incoming::Scp330Select(serial, candy)) => self.receive_scp330_select(srv, n, serial, candy),
            (Some(n), Incoming::Scp1344Status(serial, status)) => self.receive_scp1344_status(srv, n, serial, status),
            (Some(n), Incoming::RefuseRevive) => self.refuse_revive(n),
            (Some(n), Incoming::Noclip) => self.toggle_noclip(srv, n),
            (Some(n), Incoming::Movement(input)) => self.apply_input(n, input),
            (Some(n), Incoming::Emotion { hub, preset }) if n == hub => self.set_emotion(srv, n, preset),
            (Some(n), Incoming::Envelope(packet)) => self.console(srv, n, packet)?,
            (Some(n), Incoming::Response { code, id, payload }) => self.setting_received(srv, n, code, id, &payload)?,
            (Some(n), Incoming::Setting(incoming::Setting::Spectate(target))) => {
                self.sessions.get_mut(&n).unwrap().settings.apply(incoming::Setting::Spectate(target));
                self.spectate(n, target);
            }
            (Some(n), Incoming::Setting(s)) => self.sessions.get_mut(&n).unwrap().settings.apply(s),
            (None, Incoming::Setting(s)) => self.pending_settings.entry(c).or_default().apply(s),
            // The rest needs a hub.
            _ => {}
        }
        Ok(())
    }
    fn on_command(
        &mut self,
        srv: &mut Server,
        c: ConnId,
        n: u32,
        index: u8,
        hash: u16,
        payload: &[u8],
    ) {
        if !self.sessions.get(&n).is_some_and(|s| s.conn == c) {
            return;
        }
        let Ok(b) = self.component(n, index as usize) else {
            return;
        };
        let Ok(action) = b
            .behaviour
            .handle_command(index, hash, &mut NetworkReader::new(payload))
        else {
            srv.disconnect(c);
            return;
        };
        let session = self.sessions.get_mut(&n).unwrap();
        match action {
            Action::Interact(target, panel) => {
                if !self.interact_warhead(srv, n, target, panel)
                    && !self.interact_toy(srv, n, target, panel)
                    && !self.interact_generator(srv, n, target, panel)
                    && !self.interact_station(srv, n, target, panel)
                    && !self.interact_phone(srv, n, target, panel)
                    && !self.interact_audio_log(srv, n, target, panel)
                    && !self.interact_snowpile(srv, n, target, panel)
                    && !self.interact_cake(srv, n, target, panel)
                    && !self.interact_tree(srv, n, target, panel)
                    && !self.try_interact_scp330(srv, n, target, panel)
                    && !self.interact_scp914(srv, n, target, panel)
                {
                    self.interact(srv, n, target, panel);
                }
            }
            Action::SelectItem(serial) => self.cmd_select_item(srv, n, serial),
            Action::ConfirmAcquisition(serials) => self.cmd_confirm_acquisition(srv, n, &serials),
            Action::DropItem(serial, throw) => self.cmd_drop_item(srv, n, serial, throw),
            Action::DropAmmo(kind, amount) => {
                if let Some(kind) = crate::inventory::ItemType::from_i32(i32::from(kind)) {
                    self.cmd_drop_ammo(srv, n, kind, amount);
                }
            }
            Action::Aspect(ratio) if ratio.is_finite() => {
                let edge = (35f32.to_radians().tan() * ratio.max(1.))
                    .atan()
                    .to_degrees();
                self.edit::<AspectRatioSync>(n, 17, 1).edge = edge;
            }
            Action::Nick(name) if !self.auth.config.online_mode && !session.nick_set => {
                session.nick_set = true;
                let nick = auth::clean_nick(name.as_deref(), true);
                let joined = nick.is_ok();
                self.update_nickname(srv, n, nick);
                if joined && self.auth.config.enable_sync_command_binding {
                    self.sync_bindings(srv, n);
                }
                // Without online mode somebody has joined as soon as he said his name.
                if joined {
                    tell!(self, srv, PlayerJoined { player: Player(n) });
                }
            }
            Action::Preferences {
                preference,
                global,
                local,
                refresh,
            } => {
                session.preference = preference;
                session.local_visibility = local;
                if refresh {
                    let group = session
                        .user
                        .as_deref()
                        .and_then(|u| self.permissions.effective_group(u, session.group_override.as_deref()));
                    if session.badge.is_some() && (preference == 1 || group.is_none()) {
                        self.set_badge(srv, n, global != 2);
                    } else if group.is_some() {
                        self.refresh_local(srv, n, local == 2);
                    }
                }
            }
            Action::Report(request) => self.report_player(srv, n, request),
            Action::Password(login) => self.password_login(srv, n, login),
            _ => {}
        }
    }
    fn update(&mut self, srv: &mut Server, dt: f32) {
        // What handlers asked for while the messages came in.
        self.run_plugin_jobs(srv);
        let previous = self.uptime as i32;
        self.uptime += dt;
        self.smooth_delta += (dt - self.smooth_delta) * 0.2;
        let now = self.uptime as i32;
        if now != previous {
            if let Some(host) = self.host {
                self.edit::<ServerTime>(host, 14, 1).seconds = now;
            }
        }
        self.metrics.time = self.round_length(srv) as f32;
        self.start_hubs(srv);
        self.update_lobby(srv, dt);
        self.update_kept_items(srv, dt);
        self.update_escapes(srv);
        self.update_afk(srv, dt);
        self.update_disarmed(srv);
        self.update_waves(srv,dt);
        self.tick_deadman(srv, dt);
        self.update_warhead(srv);
        self.update_warhead_outlines(srv, dt);
        self.update_log_feeds(srv);
        self.update_title(srv, dt);
        self.update_decon(srv, dt);
        self.update_cassie(srv, dt);
        self.update_round(srv, dt);
        self.update_structures(srv);
        self.update_lights(dt);
        self.update_stations(srv, srv.local_time());
        self.update_landlines(srv, dt);
        self.drain_dropped_radios(dt);
        self.update_generators(srv, dt);
        self.update_recontainer(dt);
        self.update_pocket(srv, dt);
        self.update_scp914(srv, dt);
        self.update_snowpiles(dt);
        self.update_cake(srv, dt);
        self.update_pinata(srv, dt);
        self.update_tree(srv, dt);
        self.update_doors(dt);
        self.update_chaos_cars(srv.local_time(), dt);
        self.update_blast_doors(dt);
        self.update_followers(srv, dt);
        self.update_setting_abilities(srv, dt);
        self.update_dummies(srv, dt);
        self.update_movement(srv, dt);
        self.fixed_remainder += dt as f64;
        while self.fixed_remainder >= f64::from(FIXED_STEP) {
            self.fixed_remainder -= f64::from(FIXED_STEP);
            self.record_traces(srv);
            self.fixed_update(srv);
            self.update_teslas(srv, FIXED_STEP);
        }
        self.update_plugins(srv, dt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sl_core::{App, EntityStore};
    use sl_netlib::{NetConfig, NetManager};

    impl App for World {}

    use crate::test_support::Store;
    use sl_auth::bans::{BanHandler, BanType};

    #[tokio::test]
    async fn invalid_nicknames_and_global_bans_ban_the_address() {
        use crate::{auth::BadNick, test_support::Lobby};
        use base64::Engine;
        let config = sl_config::GameConfig {
            ip_banning: true,
            nickname_filter: r"\bnorth(?!star)\w*".into(),
            nickname_filter_replacement: "***".into(),
            ..Default::default()
        };
        let dir = std::env::temp_dir().join(format!("sl-nick-{}", rand::random::<u64>()));
        let mut l = Lobby::new(5, config).await;
        l.world.auth.moderation = Some(std::sync::Arc::new(Store(BanHandler::open(&dir).unwrap())));
        let [a, null, empty, staff, cheater] = l.players[..] else { unreachable!() };
        for (id, address) in [(null, "192.0.2.1"), (empty, "192.0.2.2"), (cheater, "192.0.2.3")] {
            let conn = l.conn(id);
            l.server.connection_mut(conn).unwrap().ip_override = Some(address.into());
        }
        let kicked = |l: &Lobby, id| l.server.connection(l.conn(id)).is_none_or(|c| !c.is_ready);
        for id in l.players.clone() {
            let conn = l.conn(id);
            l.server.connection_mut(conn).unwrap().is_ready = true;
        }

        // The filter only changes the name the others see.
        l.world.update_nickname(&mut l.server, a, Ok("I am NorthWood".into()));
        assert_eq!(l.world.ra_nick(a).name(), "I am NorthWood");
        assert_eq!(l.world.ra_nick(a).shown(), "I am ***<color=#855439>*</color>");
        l.world.update_nickname(&mut l.server, a, Ok("Northstar".into()));
        assert_eq!(l.world.ra_nick(a).name(), "Northstar");

        l.world.update_nickname(&mut l.server, null, Err(BadNick::Null));
        l.world.update_nickname(&mut l.server, empty, Err(BadNick::Empty));
        assert!(kicked(&l, null) && kicked(&l, empty) && !kicked(&l, a));
        let bans = BanHandler::open(&dir).unwrap();
        assert_eq!(bans.query(BanType::Ip, "192.0.2.1").unwrap().reason, "Null name");
        assert!(bans.query(BanType::Ip, "192.0.2.2").is_none());

        // gban-kick belongs to the global banning team.
        let message = base64::engine::general_purpose::STANDARD.encode("Cheating");
        let cmd = format!("gban-kick {}. {message}", l.world.player_id(cheater).unwrap());
        l.world.sessions.get_mut(&staff).unwrap().permissions = u32::MAX.into();
        l.world.process_query(&mut l.server, staff, &cmd);
        assert!(!kicked(&l, cheater));
        l.world.sessions.get_mut(&staff).unwrap().global_kick = true;
        l.world.process_query(&mut l.server, staff, &cmd);
        assert!(kicked(&l, cheater));
        assert!(bans.query(BanType::Ip, "192.0.2.3").is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn timed_ban_uses_permission_tier_and_persists_both_ids() {
        let dir = std::env::temp_dir().join(format!("sl-ra-{}", rand::random::<u64>()));
        let store = std::sync::Arc::new(Store(BanHandler::open(&dir).unwrap()));
        let (net, _events) = NetManager::start(NetConfig {
            port: 0,
            bind_v4: std::net::Ipv4Addr::LOCALHOST,
            bind_v6: None,
            ..Default::default()
        })
        .await
        .unwrap();
        let mut srv = Server::new(net.clone(), Default::default());
        let mut w = World::new(
            sl_config::GameConfig {
                online_mode: false,
                ip_banning: true,
                ..Default::default()
            },
            Default::default(),
            Default::default(),
        )
        .with_auth_policy(false, store);
        for peer in 0..3 {
            srv.on_transport_connected(peer, "127.0.0.1:2222".parse().unwrap(), &mut w);
            Game::on_add_player(&mut w, &mut srv, peer + 1);
            srv.connection_mut(peer + 1).unwrap().is_ready = true;
        }
        let [sender, target, staff] =
            [1, 2, 3].map(|conn| srv.connection(conn).unwrap().identity.unwrap());
        w.sessions.get_mut(&target).unwrap().user = Some("42@steam".into());
        w.sessions.get_mut(&staff).unwrap().bypass_bans = true;
        w.edit::<NicknameSync>(target, 3, 8).nick = Text(Some("Åda".into()));
        w.edit::<NicknameSync>(staff, 3, 8).nick = Text(Some("Staff".into()));
        srv.connection_mut(2).unwrap().ip_override = Some("192.0.2.3".into());
        let cmd = "ban Åda.Staff 1d bad; behavior";
        w.sessions.get_mut(&sender).unwrap().permissions = 1;
        w.process_query(&mut srv, sender, cmd);
        assert!(srv.connection(2).unwrap().is_ready);
        w.sessions.get_mut(&sender).unwrap().permissions = 2;
        w.process_query(&mut srv, sender, cmd);
        assert!(!srv.connection(2).unwrap().is_ready && !srv.connection(3).unwrap().is_ready);
        assert!(w.auth.moderation.as_ref().unwrap().banned("42@steam"));
        let store = BanHandler::open(&dir).unwrap();
        let user = store.query(BanType::UserId, "42@steam").unwrap();
        assert_eq!(user.reason, "bad: behavior");
        assert!(store.query(BanType::Ip, "192.0.2.3").is_some());
        assert!(store.query(BanType::Ip, "127.0.0.1").is_none());
        let data = std::fs::read_to_string(dir.join("UserIdBans.txt")).unwrap();
        assert!(data.starts_with("da;42@steam;"));
        assert_eq!(data.lines().count(), 1);
        assert_eq!(
            user.expires - data.split(';').next_back().unwrap().parse::<i64>().unwrap(),
            86400 * 10_000_000
        );
        net.stop();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn humans_prefer_the_least_repeated_role() {
        let (net, _events) = NetManager::start(NetConfig {
            port: 0,
            bind_v4: std::net::Ipv4Addr::LOCALHOST,
            bind_v6: None,
            ..Default::default()
        })
        .await
        .unwrap();
        let mut srv = Server::new(net.clone(), Default::default());
        use crate::roles::RoleTypeId::{ClassD, Scientist};
        let mut w = World::new(
            sl_config::GameConfig {
                online_mode: false,
                team_respawn_queue: "43".into(),
                ..Default::default()
            },
            Default::default(),
            Default::default(),
        );
        for (i, role) in [ClassD, Scientist].into_iter().enumerate() {
            srv.on_transport_connected(i as _, "127.0.0.1:2222".parse().unwrap(), &mut w);
            Game::on_add_player(&mut w, &mut srv, (i + 1) as _);
            let n = srv.connection((i + 1) as _).unwrap().identity.unwrap();
            w.human_history
                .insert(w.sessions[&n].user.clone().unwrap(), [role; 5]);
        }
        w.assign_roles(&mut srv);
        for (&id, session) in &w.sessions {
            let history = w.human_history[session.user.as_ref().unwrap()];
            assert_ne!(history[3], history[4]);
            assert_eq!(history[4], w.current_role(id).unwrap().role);
        }
        net.stop();
    }

    #[tokio::test]
    async fn refresh_falls_back_to_local_and_responses_require_a_matching_definition() {
        let (net, _events) = NetManager::start(NetConfig {
            port: 0,
            bind_v4: std::net::Ipv4Addr::LOCALHOST,
            bind_v6: None,
            ..Default::default()
        })
        .await
        .unwrap();
        let mut srv = Server::new(net.clone(), Default::default());
        let mut w=World::new(sl_config::GameConfig{online_mode:false,..Default::default()},Default::default(),Default::default())
            .with_roles(&sl_config::YamlConfig::from_text("Roles: [mod]\nmod_color: red\nmod_badge: Moderator\nmod_kick_power: 4\nmod_required_kick_power: 5\nMembers:\n - a: mod\nPermissions:\n - GameplayData: [mod]\n - AdminChat: [mod]"));
        srv.on_transport_connected(0, "127.0.0.1:2222".parse().unwrap(), &mut w);
        let response = sl_mirror::message_id("UserSettings.ServerSpecific.SSSClientResponse");
        let send = |w: &mut World, s: &mut Server, bytes: &[u8]| {
            Game::on_message(w, s, 1, response, &mut NetworkReader::new(bytes))
        };
        w.define_setting(1, 42, 0);
        let valid = [1, 42, 0, 0, 0, 1, 0, 0, 0, 1];
        send(&mut w, &mut srv, &valid).unwrap();
        Game::on_add_player(&mut w, &mut srv, 1);
        let n = srv.connection(1).unwrap().identity.unwrap();
        assert!(w.setting(n, 1, 42).is_none());
        send(&mut w, &mut srv, &valid).unwrap();
        assert_eq!(
            w.setting(n, 1, 42),
            Some(&crate::SettingValue::Keybind(true))
        );
        assert!(send(&mut w, &mut srv, &[1, 42, 0, 0, 0, 0, 0, 0, 0]).is_err());
        w.sessions.get_mut(&n).unwrap().user = Some("a".into());
        let refresh = |w: &mut World, s: &mut Server, preference: i32| {
            let mut body = NetworkWriter::new();
            for v in [preference, 1, 1] {
                body.write_i32(v);
            }
            body.write_bool(true);
            Game::on_command(w, s, 1, n, 0, (-1971566213_i32) as u16, body.as_slice());
        };
        refresh(&mut w, &mut srv, 1);
        assert_eq!(
            w.get::<ServerRoles>(n, 0).unwrap().text.0.as_deref(),
            Some("Moderator")
        );
        assert!(w.sessions[&n].admin_chat && w.sessions[&n].commands_synced);
        assert!(!w.sessions[&n].real_ids);
        w.sessions.get_mut(&n).unwrap().badge = Some(Signed {
            token: "Global".into(),
            signature: "signature".into(),
        });
        refresh(&mut w, &mut srv, 1);
        assert_eq!(
            w.get::<ServerRoles>(n, 0).unwrap().badge.0.as_deref(),
            Some("Global")
        );
        refresh(&mut w, &mut srv, 2);
        assert!(w.get::<ServerRoles>(n, 0).unwrap().badge.0.is_none());
        w.sessions.get_mut(&n).unwrap().permissions |= 1;
        assert!(!w.can_kick(n, n));
        w.sessions.get_mut(&n).unwrap().global_kick = true;
        assert!(w.can_kick(n, n));
        let player = w.get::<ReferenceHub>(n, 16).unwrap().id.0;
        srv.connection_mut(1).unwrap().is_ready = true;
        for query in [
            format!("ban {player}. 0"),
            format!("ban {player}. 0\treason"),
        ] {
            w.process_query(&mut srv, n, &query);
            assert!(srv.connection(1).unwrap().is_ready);
        }
        w.process_query(&mut srv, n, &format!("ban {player}. 0 reason"));
        assert!(!srv.connection(1).unwrap().is_ready);
        w.refresh_local(&mut srv, n, true);
        assert_eq!(w.sessions[&n].hidden, Some((false, "Moderator".into())));
        let role = w.get::<ServerRoles>(n, 0).unwrap();
        assert!(role.text.0.is_none() && role.color.0.is_none() && role.signature.0.is_none());
        net.stop();
    }

    #[tokio::test]
    async fn host_offline_join_and_online_timeout() {
        let (net, _events) = NetManager::start(NetConfig {
            port: 0,
            bind_v4: std::net::Ipv4Addr::LOCALHOST,
            bind_v6: None,
            ..Default::default()
        })
        .await
        .unwrap();
        let mut srv = Server::new(net.clone(), Default::default());
        let mut cfg = sl_config::GameConfig::from_yaml(&Default::default(), &Default::default(), 0);
        cfg.online_mode = false;
        let mut w = World::new(cfg, Default::default(), Default::default());
        let host = w.spawn_host(&mut srv);
        assert_eq!(w.spawn_host(&mut srv), host);
        assert_eq!(
            w.edit::<PlayerAuthenticationManager>(host, 7, 0)
                .user_id
                .0
                .as_deref(),
            Some("ID_Dedicated")
        );
        let addr = "127.0.0.1:2222".parse().unwrap();
        srv.on_transport_connected(0, addr, &mut w);
        App::on_ready(&mut w, &mut srv, 1);
        Game::on_add_player(&mut w, &mut srv, 1);
        let n = srv.connection(1).unwrap().identity.unwrap();
        assert!(srv.identity(host).unwrap().is_observed_by(1));
        assert!(w.has_changes(n, 7));
        let privacy = sl_mirror::message_id("VoiceChat.VoiceChatPrivacySettings+VcPrivacyMessage");
        Game::on_message(&mut w, &mut srv, 1, privacy, &mut NetworkReader::new(&[7])).unwrap();
        assert_eq!(w.sessions[&n].settings.privacy, Some(7));
        assert!(
            Game::on_message(&mut w, &mut srv, 1, privacy, &mut NetworkReader::new(&[])).is_err()
        );
        assert_eq!(
            w.edit::<PlayerAuthenticationManager>(n, 7, 0)
                .user_id
                .0
                .as_ref()
                .unwrap()
                .len(),
            128
        );
        let mut nick = NetworkWriter::new();
        nick.write_string(Some("[Jo]")).unwrap();
        Game::on_command(
            &mut w,
            &mut srv,
            1,
            n,
            3,
            (-1313630199_i32) as u16,
            nick.as_slice(),
        );
        assert_eq!(
            w.edit::<NicknameSync>(n, 3, 0).nick.0.as_deref(),
            Some("(Jo)")
        );
        srv.on_transport_disconnected(0, &mut w);
        assert_eq!(w.hub_count(), 1);
        w.auth.config.online_mode = true;
        w.auth.config.authentication_timeout = 2;
        srv.on_transport_connected(1, addr, &mut w);
        Game::on_add_player(&mut w, &mut srv, 2);
        let n = srv.connection(2).unwrap().identity.unwrap();
        assert!(w.sessions[&n].challenge.is_none());
        assert!(!w.has_changes(n, 19));
        srv.connection_mut(2).unwrap().is_ready = false;
        w.update(&mut srv, 0.5);
        assert!(w.sessions[&n].challenge.is_none());
        assert_eq!(
            w.sessions[&n].unverified_seconds,
            Some((0..25).fold(0., |t, _| t + FIXED_STEP))
        );
        assert!(w.pending_start.is_empty());
        for id in [n, host] {
            let mut delta = NetworkWriter::new();
            w.serialize(id, 19, &mut delta, false).unwrap();
            let mut reader = NetworkReader::new(delta.as_slice());
            assert_eq!(reader.read_u64().unwrap(), 0);
            assert_eq!(reader.read_u64().unwrap(), 30);
            for expected in [1., f32::MAX, 1., 1.] {
                assert_eq!(reader.read_f32().unwrap(), expected);
            }
            w.clear_changes(id, 19);
        }
        srv.connection_mut(2).unwrap().is_ready = true;
        w.update(&mut srv, 1.5);
        assert!(!w.has_changes(n, 19));
        assert!(w.sessions[&n].challenge.is_some());
        assert!(srv.connection(2).unwrap().is_ready);
        w.update(&mut srv, 0.1);
        assert!(!srv.connection(2).unwrap().is_ready);
        assert_eq!(w.edit::<ServerTime>(host, 14, 0).seconds, 2);
        net.stop();
    }
}
