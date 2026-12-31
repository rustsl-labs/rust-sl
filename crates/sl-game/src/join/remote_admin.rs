//! QueryProcessor and the server side of RemoteAdmin.Communication.
mod commands;
mod audit;
mod console;
pub(crate) use console::DrawableLines;
mod dummies;
mod groups;
mod isrust;
mod moderation;
pub(crate) use commands::{require, role_name};
pub(crate) use moderation::attachment_name;
pub use moderation::parse_color;
mod reload;
mod server;
pub(crate) use server::BUILD_TIMESTAMP;
mod shared;
mod stripdown;
pub(crate) use stripdown::Stripdown;

#[cfg(test)]
mod tests;

use super::{ban_arguments, Session};
use crate::{
    permissions,
    roles::RoleTypeId as Role,
    state::{NicknameSync, ServerRoles},
    stats::{admin, StatId},
    World,
};
use sl_core::Server;
use std::fmt::Write;

impl Session {
    fn panel(&mut self, srv: &mut Server, log: bool, text: &str) {
        self.channel
            .ra_response(srv, self.conn, true, log, text, "");
    }
    fn list_prefix(&self, viewer: u64) -> &'static str {
        // RaPlayerList.GetPrefix uses the opposite visibility pair from RaPlayer.
        if self.dummy {
            "[<color=#fcba03>\u{1f4bb}</color>] "
        } else if self.hidden.as_ref().is_some_and(|(global, badge)| {
            !badge.is_empty() && !permissions::view_hidden(viewer, !global)
        }) {
            ""
        } else if self.global_kick {
            "<link=RA_RaEverywhere><color=white>[<color=#EFC01A>\u{f3ed}</color><color=white>]</color></link> "
        } else if self.staff {
            "<link=RA_StudioStaff><color=white>[<color=#005EBC>\u{f0ad}</color><color=white>]</color></link> "
        } else if permissions::access(self.permissions).0 {
            "<link=RA_Admin><color=white>[\u{f406}]</color></link> "
        } else {
            ""
        }
    }
}

impl NicknameSync {
    /// MyNick.
    pub(crate) fn name(&self) -> &str {
        self.nick.0.as_deref().unwrap_or("(null)")
    }
    /// _cleanDisplayName, from UpdateCustomName.
    fn custom(&self) -> Option<String> {
        let name = self.display.0.as_deref().filter(|s| !s.trim().is_empty())?;
        let clean = ["\n", "\r", "<", "\\u003c", ">", "\\u003e"].iter().fold(name.to_owned(), |s, tag| s.replace(tag, ""));
        let units: Vec<u16> = clean.trim().encode_utf16().take(48).collect();
        Some(String::from_utf16_lossy(&units) + "<color=#855439>*</color>")
    }
    /// NicknameSync.DisplayName.
    pub(crate) fn shown(&self) -> String {
        self.custom().unwrap_or_else(|| self.name().to_owned())
    }
    /// CombinedName.
    pub(crate) fn combined(&self) -> String {
        match self.custom() {
            Some(custom) => format!("{custom} ({})", self.name()),
            None => self.name().into(),
        }
    }
}

/// ServerRoleColors.Entries (resources.assets 77717): ColorHex and Restricted.
fn color_hex(name: &str) -> Option<(&'static str, bool)> {
    Some(match name {
        "pink" => ("FF96DE", false),
        "red" => ("C50000", false),
        "default" => ("FFFFFF", false),
        "brown" => ("944710", false),
        "silver" => ("A0A0A0", false),
        "light_green" => ("32CD32", false),
        "crimson" => ("DC143C", false),
        "cyan" => ("00B7EB", false),
        "aqua" => ("00FFFF", false),
        "deep_pink" => ("FF1493", false),
        "tomato" => ("FF6448", false),
        "yellow" => ("FAFF86", false),
        "magenta" => ("FF0090", false),
        "blue_green" => ("4DFFB8", false),
        "orange" => ("FF9966", false),
        "lime" => ("BFFF00", false),
        "green" => ("228B22", false),
        "emerald" => ("50C878", false),
        "carmine" => ("960018", false),
        "nickel" => ("727472", false),
        "mint" => ("98FB98", false),
        "army_green" => ("4B5320", false),
        "pumpkin" => ("EE7600", false),
        "gold" => ("EFC01A", true),
        "teal" => ("008080", true),
        "blue" => ("005EBC", true),
        "purple" => ("8137CE", true),
        "light_red" => ("FD8272", true),
        "silver_blue" => ("666699", true),
        "police_blue" => ("002DB3", true),
        _ => return None,
    })
}

// Restricted colors need a signed global badge.
fn role_string(role: &ServerRoles) -> String {
    let (Some(color), Some(text)) = (
        role.color.0.as_deref(),
        role.text.0.as_deref().filter(|s| !s.is_empty()),
    ) else {
        return String::new();
    };
    match color_hex(color) {
        Some((hex, false)) => format!("<color=#{hex}>{text}</color>"),
        _ => String::new(),
    }
}

impl World {
    fn ra_role(&self, id: u32) -> Role {
        self.current_role(id).map_or(Role::None, |r| r.role)
    }
    pub(crate) fn ra_nick(&self, id: u32) -> &NicknameSync {
        static NOBODY: std::sync::OnceLock<NicknameSync> = std::sync::OnceLock::new();
        self.get(id, 3).unwrap_or_else(|| NOBODY.get_or_init(NicknameSync::default))
    }
    pub(crate) fn ra_targets(&self, args: &[&str]) -> (Vec<u32>, Vec<String>) {
        if args.is_empty() {
            return Default::default();
        }
        let players: Vec<_> = self
            .hub_ids()
            .into_iter()
            .filter(|id| self.sessions.get(id).is_some_and(|s| s.user.is_some()))
            .map(|id| (id, self.player_id(id).unwrap(), self.ra_nick(id).name()))
            .collect();
        ban_arguments(args, &players)
    }

    pub(super) fn panel_query(&mut self, srv: &mut Server, n: u32, request: &str) {
        let Some((number, data)) = request.split_once(' ') else {
            return;
        };
        let viewer = &self.sessions[&n];
        match number.parse::<i32>() {
            Ok(0) => {
                let Some((text, log)) = self.player_list(viewer.permissions, data) else {
                    return;
                };
                self.sessions.get_mut(&n).unwrap().panel(srv, log, &text);
            }
            Ok(1) => self.player_info(srv, n, data),
            Ok(3) if viewer.global_kick || viewer.permissions & (1 << 20) != 0 => self.player_auth(srv, n, data),
            Ok(5) if viewer.global_kick => self.global_ban_token(srv, n, data),
            Ok(7) => {
                // RaClientDataRequest writes its prefix twice.
                let text = format!(
                    "$7 $7 {},{},{},{},{},",
                    self.round.round_lock as u8,
                    self.round.lobby_lock as u8,
                    self.warhead.locked as u8,
                    self.auth.config.friendly_fire as u8,
                    self.auth.config.spawn_protect_enabled as u8
                );
                self.sessions.get_mut(&n).unwrap().panel(srv, false, &text);
            }
            Ok(8) => {
                let data = self.waves.team_status();
                self.sessions.get_mut(&n).unwrap().panel(srv, false, &data);
            }
            // RaDummyActions: nothing marks a receiver as up to date, so every
            // request gets the full list.
            Ok(9) => {
                if let Some(text) = self.dummy_actions_panel() {
                    self.sessions.get_mut(&n).unwrap().panel(srv, false, &text);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn player_list(&self, bits: u64, data: &str) -> Option<(String, bool)> {
        let mut fields = data.split(' ');
        let log = fields.next()?.parse::<i32>().ok()? != 1;
        let order = fields.next()?.parse::<i32>().ok()?;
        let desc = fields.next()? == "1";
        if fields.next().is_some() || !(0..=3).contains(&order) {
            return None;
        }
        let mut ids = self.hub_ids();
        ids.retain(|id| self.sessions.get(id).is_some_and(|s| s.user.is_some()));
        ids.sort_by(|&a, &b| {
            let name = |id| self.ra_nick(id).shown();
            let role = |id| {
                let r = self.ra_role(id);
                (r.team() as u8, r as i8)
            };
            let cmp = match order {
                1 => name(a).cmp(&name(b)),
                2 => role(a).cmp(&role(b)),
                3 => role(a).0.cmp(&role(b).0),
                _ => self.player_id(a).cmp(&self.player_id(b)),
            };
            if desc {
                cmp.reverse()
            } else {
                cmp
            }
        });
        let mut text = String::from("$0 \n");
        for id in ids {
            let session = &self.sessions[&id];
            text.push_str(session.list_prefix(bits));
            if self.ra_role(id) == Role::Overwatch {
                text.push_str("<link=RA_OverwatchEnabled><color=white>[</color><color=#03f8fc>\u{f06e}</color><color=white>]</color></link> ");
            }
            if session.mutes.blocks(false) {
                text.push_str(
                    "<link=RA_Muted><color=white>[</color>🔇<color=white>]</color></link> ",
                );
            }
            if session.hidden_spectatable {
                text.push_str("<link=RA_HiddenSpectatable><color=white>[</color>👓<color=white>]</color></link> ");
            }
            // The client resolves this placeholder against the synced player ID and role.
            let name = self
                .ra_nick(id)
                .combined()
                .replace('\n', "")
                .replace("RA_", "");
            writeln!(
                text,
                "<color={{RA_ClassColor}}>({}) {name}</color>",
                self.player_id(id)?
            )
            .unwrap();
        }
        Some((text, log))
    }

    fn player_info(&mut self, srv: &mut Server, n: u32, data: &str) {
        let Some((mode, selection)) = data.split_once(' ') else {
            return;
        };
        let Ok(mode) = mode.parse::<i32>() else {
            return;
        };
        if selection.contains(' ') {
            return;
        }
        let (ids, _) = self.ra_targets(&[selection]);
        if ids.is_empty() {
            self.sessions.get_mut(&n).unwrap().panel(srv, true, "$1 ");
            return;
        }
        let viewer = &self.sessions[&n];
        let bits = viewer.permissions;
        let ips = mode != 1;
        if ips && !(viewer.global_kick || viewer.bypass_bans || bits & (1 << 20) != 0) {
            return;
        }
        let users = permissions::real_ids(bits, viewer.staff);
        let multi = ids.len() > 1;
        let mut accessed = Vec::new();
        let mut clip = [String::new(), String::new(), String::new()];
        for &id in &ids {
            let session = &self.sessions[&id];
            write!(clip[2], "{}", self.player_id(id).unwrap()).unwrap();
            if ips {
                if let Some(c) = srv.connection(session.conn) {
                    clip[0].push_str(&c.address());
                    accessed.push(id);
                }
            }
            if users {
                clip[1].push_str(session.user.as_deref().unwrap_or_default());
            }
            if multi {
                for (v, show) in clip.iter_mut().zip([ips, users, true]) {
                    if show {
                        v.push_str(", ")
                    }
                }
            }
        }
        for id in accessed {
            let text = format!(
                "{} accessed IP address of player {} ({}).",
                self.sender_name(Some(n)),
                self.player_id(id).unwrap_or_default(),
                self.ra_nick(id).name()
            );
            self.log(crate::server_logs::Module::DataAccess, crate::server_logs::Type::Misc, &text);
        }
        let mut text = String::from("$1 <color=white>");
        const CP_ID: &str = "<color=green><link=CP_ID>\u{f0c5}</link></color>";
        const CP_IP: &str = "<color=green><link=CP_IP>\u{f0c5}</link></color>";
        const CP_USERID: &str = "<color=green><link=CP_USERID>\u{f0c5}</link></color>";
        if multi {
            write!(
                text,
                "Multiple players selected:\nPlayer ID: {CP_ID}\nIP Address: {}\nUser ID: {}",
                if ips { CP_IP } else { "[REDACTED]" },
                if users { CP_USERID } else { "[REDACTED]" }
            )
            .unwrap();
        } else {
            let id = ids[0];
            let session = &self.sessions[&id];
            write!(
                text,
                "Nickname: {}\nPlayer ID: {} {CP_ID}\nIP Address: ",
                self.ra_nick(id).combined(),
                clip[2]
            )
            .unwrap();
            match srv.connection(session.conn) {
                None => text.push_str("null"),
                Some(_) if !ips => text.push_str("[REDACTED]"),
                Some(c) => {
                    write!(text, "{} ", clip[0]).unwrap();
                    if c.ip_override.is_some() {
                        write!(text, " [routed via {}]", c.addr.ip()).unwrap();
                    }
                    write!(text, " {CP_IP}").unwrap();
                }
            }
            text.push_str("\nUser ID: ");
            if !users {
                text.push_str("<color=#D4AF37>INSUFFICIENT PERMISSIONS</color>");
            } else if clip[1].is_empty() {
                text.push_str("(none)");
            } else {
                write!(text, "{} {CP_USERID}", clip[1]).unwrap();
            }
            self.player_details(srv, bits, id, &mut text);
        }
        text.push_str("</color>");
        let s = self.sessions.get_mut(&n).unwrap();
        for i in [2, 0, 1] {
            s.panel(srv, false, &format!("$6 {i} {}", clip[i]));
        }
        s.panel(srv, true, &text);
        if !multi {
            s.panel(srv, false, &format!("$2 0 {}", clip[1]));
        }
    }

    fn auth_token(&self, id: u32) -> Option<String> {
        Some(self.sessions.get(&id)?.identity.as_ref()?.token())
    }
    /// RaPlayerAuth: the signed token of one player, shown as a QR code.
    fn player_auth(&mut self, srv: &mut Server, n: u32, data: &str) {
        let (targets, _) = self.ra_targets(&data.split(' ').collect::<Vec<_>>());
        let &[id] = targets.as_slice() else { return };
        let Some(token) = self.auth_token(id) else {
            let s = self.sessions.get_mut(&n).unwrap();
            let text = "PlayerInfo#Can't obtain auth token. Is server using offline mode or you selected the host?";
            s.channel.ra_response(srv, s.conn, false, true, text, "PlayerInfo");
            return;
        };
        let text = format!(
            "{} accessed authentication token of player {} ({}).",
            self.sender_name(Some(n)),
            self.player_id(id).unwrap_or_default(),
            self.ra_nick(id).name()
        );
        self.log(crate::server_logs::Module::DataAccess, crate::server_logs::Type::Misc, &text);
        let text = format!(
            "PlayerInfo#<color=white>Displayed Authentication token of player {}</color>",
            self.logged_name(id)
        );
        let s = self.sessions.get_mut(&n).unwrap();
        s.channel.ra_response(srv, s.conn, true, true, &text, "null");
        s.panel(srv, false, &format!("$2 1 {token}"));
    }
    /// RaGlobalBan: the clients of the global banning team ask for the signed
    /// token of the player they are about to report to the central servers.
    fn global_ban_token(&mut self, srv: &mut Server, n: u32, data: &str) {
        let Some((Ok(mode), target)) = data.split_once(' ').map(|(mode, target)| (mode.parse::<i32>(), target)) else {
            return;
        };
        let found = self.hub_ids().into_iter().find(|&id| {
            if mode == 1 {
                self.player_id(id).is_some_and(|player| player.to_string() == target)
            } else {
                self.ra_nick(id).name().to_uppercase() == target.to_uppercase()
            }
        });
        let text = match found.and_then(|id| self.auth_token(id)) {
            Some(token) => format!("$5 1 {token}"),
            None => "$5 0".into(),
        };
        self.sessions.get_mut(&n).unwrap().panel(srv, false, &text);
    }

    fn player_details(&self, srv: &Server, bits: u64, id: u32, text: &mut String) {
        let session = &self.sessions[&id];
        write!(
            text,
            "\nServer role: {}",
            role_string(self.get::<ServerRoles>(id, 0).unwrap())
        )
        .unwrap();
        let visible = session.hidden.as_ref().is_none_or(|(global, badge)| {
            badge.is_empty() || permissions::view_hidden(bits, *global)
        });
        if visible {
            if let Some((global, badge)) = session.hidden.as_ref().filter(|(_, b)| !b.is_empty()) {
                write!(text,"\n<color=#DC143C>Hidden role: </color>{badge}\n<color=#DC143C>Hidden role type: </color>{}",if *global {"GLOBAL"}else{"LOCAL"}).unwrap();
            }
            if session.global_kick {
                text.push_str("\nStudio Status: <color=#BCC6CC>Studio GLOBAL Staff (management or global moderation)</color>");
            } else if session.staff {
                text.push_str("\nStudio Status: <color=#94B9CF>Studio Staff</color>");
            }
        }
        if session.mutes.0 != 0 {
            text.push_str("\nMUTE STATUS:");
            for (i, name) in [
                "LocalRegular",
                "LocalIntercom",
                "GlobalRegular",
                "GlobalIntercom",
            ]
            .iter()
            .enumerate()
            {
                if session.mutes.0 & (1 << i) != 0 {
                    write!(text, " <color=#F70D1A>{name}</color>").unwrap();
                }
            }
        }
        text.push_str("\nActive flag(s):");
        let stats = self.stats(id).unwrap();
        if stats.has_flag(admin::GOD_MODE) {
            text.push_str(" <color=#659EC7>[GOD MODE]</color>");
        }
        if stats.has_flag(admin::NOCLIP) {
            text.push_str(" <color=#DC143C>[NOCLIP ENABLED]</color>");
        } else if self.movement.permitted.contains(&id) {
            text.push_str(" <color=#E52B50>[NOCLIP UNLOCKED]</color>");
        }
        if session.do_not_track {
            text.push_str(" <color=#BFFF00>[DO NOT TRACK]</color>");
        }
        if self.doors.bypass.contains(&id) {
            text.push_str(" <color=#BFFF00>[BYPASS MODE]</color>");
        }
        if visible && permissions::access(session.permissions).0 {
            text.push_str(" <color=#43C6DB>[RA AUTHENTICATED]</color>");
        }
        let role = self.ra_role(id);
        if role == Role::Overwatch {
            text.push_str(" <color=#008080>[OVERWATCH MODE]</color>");
        } else if permissions::access(bits).1 {
            let rounded = |stat| (stats.cur(stat) * 100.).round_ties_even() / 100.;
            let [x, y, z] = srv.identity(id).map_or([0.; 3], |i| i.position);
            write!(text,"\nClass: {role:?} <color=#fcff99>[HP: {}]</color> <color=green>[AHP: {}]</color> <color=#977dff>[HS: {}]</color>\nPosition: [{x:.3}, {y:.3}, {z:.3}]",rounded(StatId::Health),rounded(StatId::Ahp),rounded(StatId::HumeShield)).unwrap();
        } else {
            text.push_str("\n<color=#D4AF37>Some fields were hidden. GameplayData permission required.</color>");
        }
    }
}
