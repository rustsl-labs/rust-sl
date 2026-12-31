//! Commands registered only by GameConsoleCommandHandler, and the drawable lines.
use super::{
    commands::{require, Reply},
    *,
};
use crate::{inventory::effects::index::POCKET_CORRODING, round::RoundEvent};
use rapier3d::prelude::Vector;
use sl_mirror::{message_id, NetworkWriter};

/// PlayerPermissions.ServerConsoleCommands.
const CONSOLE: usize = 16;
/// LineTestCommand.DefaultDuration.
const TEST_DURATION: f32 = 6.5;

/// DrawableLines, static for the process lifetime.
#[derive(Default)]
pub(crate) struct DrawableLines {
    /// IsDebugModeEnabled.
    enabled: bool,
    /// DurationOverride.
    duration: Option<f32>,
}

/// PrrCommand.
fn flood(args: &[&str]) -> Reply {
    let kind = args.first().map(|a| a.to_lowercase()).unwrap_or_default();
    match (kind.as_str(), args) {
        ("flood", [_, count]) if count.parse::<u32>().is_ok() => {
            for i in 0..count.parse::<u32>().unwrap() {
                tracing::info!("Flood message #{i}.");
            }
            Ok("Printed".into())
        }
        ("flood", _) => Err("Syntax error: prr flood <amount of messages>".into()),
        ("long", [_, length]) if length.parse::<u64>().is_ok() => {
            let blocks = length.parse::<u64>().unwrap() / 10000;
            if blocks == 0 {
                return Err("Syntax error: too small length".into());
            }
            let length = usize::try_from(blocks * 10000).unwrap_or(usize::MAX).min(1 << 30);
            tracing::info!("{}", "a".repeat(length));
            Ok("Printed".into())
        }
        ("long", _) => Err("Syntax error: prr long <length>".into()),
        _ => Err("Syntax error: prr <long/flood>".into()),
    }
}

impl World {
    /// Commands registered only by GameConsoleCommandHandler.
    pub(super) fn console_only_command(&mut self, srv: &mut Server, n: Option<u32>, command: &str, args: &[&str]) -> Option<Reply> {
        let bits = self.sender_permissions(n);
        Some(match command {
            "idle" => require(bits, &[CONSOLE]).and_then(|_| self.idle_command(args)),
            "itemlist" => {
                let items = crate::inventory::ItemType::all().filter(|&t| crate::inventory::available(t, self.holiday)).map(|t| format!("ITEM#{:03} : {t:?}\n", t as i32));
                Ok(format!("<size=25>Item List:</size>\n{}", items.collect::<String>()))
            }
            "rolelist" => {
                let mut text = "<size=25>List of role:</size>\n".to_string();
                for role in (-1..=31).filter_map(Role::from_i8) {
                    // DestroyedRole is the only IHiddenRole.
                    if role != Role::Destroyed && crate::templates::template(role, self.holiday).is_some() {
                        writeln!(text, "Role #{:03} : {role:?} - \"{}\"", role as i8, role_name(role)).unwrap();
                    }
                }
                Ok(text)
            }
            "lenny" => Ok("<size=200>( \u{361}° \u{35c}ʖ \u{361}°)</size>".into()),
            "seed" => Ok(format!("Map seed is: {}", self.seed.unwrap_or_default())),
            "id" => self
                .host
                .and_then(|id| self.player_id(id))
                .map(|id| format!("Your Player ID on the current server: {id}"))
                .ok_or_else(|| "You must join a server to execute this command.".into()),
            "help" => self.help_command(args, &permissions::handlers().console, false),
            "line" => self.line_command(srv, n, args),
            // SrvCfgCommand of the console types ".srvcfg" on a client.
            "srvcfg" => return self.shared_command(srv, n, command, args, false),
            "buffer" => require(bits, &[CONSOLE]).and_then(|_| {
                let [rx, tx, given_rx, given_tx] = self.tcp_console.ok_or("Current ServerOutput is not TcpConsole!")?;
                Ok(format!(
                    "RX Buffer Size: {rx}\nTX Buffer Size: {tx}\n\nSpecified RX Buffer Size: {given_rx}\nSpecified TX Buffer Size: {given_tx}\n\n\
                     Default RX Buffer Size: 25000\nDefault TX Buffer Size: 200000"
                ))
            }),
            "prr" => require(bits, &[CONSOLE]).and_then(|_| flood(args)),
            "query" => require(bits, &[CONSOLE]).and_then(|_| self.query_admin(args)),
            "accuracystats" => {
                self.accuracy_stats = !self.accuracy_stats;
                let state = if self.accuracy_stats { "Enabled" } else { "Disabled" };
                Ok(format!("Accuracy stats crosshair status: {state}\nIf changes aren't applied automatically, re-equip your firearm."))
            }
            "args" => require(bits, &[CONSOLE]).map(|_| {
                std::env::args().fold("Startup args:\n".into(), |text, arg| format!("{text}- {arg}\n"))
            }),
            "disconnect" if self.query_leave() => Ok(String::new()),
            "disconnect" => Err("This command can be only executed on a game client or server query client!".into()),
            "httpinfo" => Ok("HTTP client: HttpClient\nEncryption: Tls12, Tls13\nWeak Security: False".into()),
            "ip" => require(bits, &[CONSOLE]).map(|_| {
                self.round.events.push(RoundEvent::PublicIp);
                "Requesting IP...".into()
            }),
            // A dedicated server has no NetworkClient; DirectIpConnector only runs in the menu.
            "networkstatus" => Ok(format!(
                "Client active: False\nClient ready: False\nConnecting: False\nConnected: False\n\
                 Current scene operation: None\nNext scene operation: None\nNetworkManager IP: {}, Port: {}\n\
                 Last input: ''\nParse result: 'null - 0' - invalid",
                srv.cfg.bind_address.ip(),
                srv.cfg.bind_address.port()
            )),
            // CullingCamera has no instance on a dedicated server.
            "pauseculling" => Ok("Culling system unpaused or failed to pause. This feature is unavailable when playing on a server with active enemies.".into()),
            "reloadtranslations" => require(bits, &[CONSOLE])
                .map(|_| "Translations have been reloaded! Some elements may require full level reload.".into()),
            "1509" => {
                let mut text = "[1509] Start\n".to_string();
                for (serial, can) in self.resurrect_statuses() {
                    writeln!(text, "{serial}:{}", if *can { "True" } else { "False" }).unwrap();
                }
                Ok(text + "[1509] End\n")
            }
            "pocketdimension" => require(bits, &[14]).and_then(|_| {
                if !self.round_started() {
                    return Err("Please start round before using this command.".into());
                }
                let id = n.ok_or("Only players can run this command.")?;
                let current = self.effect_intensity(id, POCKET_CORRODING);
                self.server_set_effect(id, POCKET_CORRODING, current.max(1));
                Ok("You banished yourself to the Pocket Dimension!".into())
            }),
            _ => return None,
        })
    }
    /// IdleCommand from the server console, which gets no response text.
    fn idle_command(&mut self, args: &[&str]) -> Reply {
        let active = self.round.idle;
        let Some(arg) = args.first() else {
            let not = if active { "" } else { "**NOT** " };
            return Ok(format!("Server is {not}currently in idle mode."));
        };
        let state = match arg.to_ascii_uppercase().as_str() {
            _ if active && matches!(arg.to_ascii_uppercase().as_str(), "E" | "-E" | "ENABLE" | "F" | "-F" | "FORCE") => {
                return Err("Server is already in the idle mode.".into());
            }
            "E" | "-E" | "ENABLE" if self.sessions.values().any(|s| s.user.is_some() && !s.dummy) => {
                return Err("You can't enable the idle mode when players are connected to the server.".into());
            }
            "E" | "-E" | "ENABLE" | "F" | "-F" | "FORCE" => true,
            "D" | "-D" | "DISABLE" if !active => return Err("Server isn't in idle mode.".into()),
            "D" | "-D" | "DISABLE" => false,
            _ => return Err("Unknown subcommand.\nUsage: idle Enable/Disable/ForceEnable (Optional).".into()),
        };
        self.round.events.push(RoundEvent::Idle(state));
        Ok(String::new())
    }

    /// LineCommand.
    pub(super) fn line_command(&mut self, srv: &mut Server, n: Option<u32>, args: &[&str]) -> Reply {
        let sub = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
        match sub.as_str() {
            "setduration" | "setdur" | "duration" | "dur" | "d" => {
                let bits = self.sender_permissions(n);
                require(bits, &[15])?;
                let value = args.get(1).and_then(|v| v.parse::<f32>().ok());
                if value.is_none() && self.lines.duration.is_none() {
                    return Err("You must specify a valid duration!".into());
                }
                self.lines.duration = value.filter(|&v| v > 0.);
                Ok(match self.lines.duration {
                    Some(v) => format!("<color=white>The drawable line system now has a default duration of <b>{v:.2}s</b>.</color>"),
                    None => "Duration override value has been reset.".into(),
                })
            }
            "help" | "h" => Ok(LINE_HELP.into()),
            "toggle" | "tg" => {
                self.lines.enabled = !self.lines.enabled;
                let state = if self.lines.enabled { "<color=green>enabled</color>" } else { "<color=red>disabled</color>" };
                Ok(format!("<color=white>The drawable line system is now <b>{state}</b>.</color>"))
            }
            "test" | "t" => {
                let id = n.or(self.host).ok_or("You must be a player in order to execute this command.")?;
                let (mut at, rotation) = self.camera_pose(srv, id).unwrap_or_else(|| {
                    let position = srv.identity(id).map_or([0.; 3], |i| i.position);
                    (position.into(), Default::default())
                });
                let mut points = vec![at];
                {
                    let mut random = crate::unity_random::stream();
                    let count = random.int(3, 7);
                    for i in 1..count {
                        at += rotation * Vector::z() * random.float(0.85, 2.);
                        if i > 1 {
                            for axis in [Vector::y(), Vector::x()] {
                                let sign = if random.int(0, 2) == 0 { -1. } else { 1. };
                                at += rotation * axis * random.float(0.85, 2.) * sign;
                            }
                        }
                        points.push(at);
                    }
                }
                self.generate_line(srv, TEST_DURATION, &points);
                let text = |v: &Vector<f32>| format!("({:.2}, {:.2}, {:.2})", v.x, v.y, v.z);
                Ok(format!(
                    "Drawn a line between {} and {}, with {} segments.",
                    text(&points[0]),
                    text(&points[points.len() - 1]),
                    points.len() - 1
                ))
            }
            _ => Err("Unknown subcommand.\nUsage: line help/toggle/test/duration [value].".into()),
        }
    }

    /// DrawableLines.ServerGenerateLine in ServerDefaultColor.
    fn generate_line(&self, srv: &mut Server, duration: f32, points: &[Vector<f32>]) {
        if !self.lines.enabled {
            return;
        }
        let mut w = NetworkWriter::new();
        w.write_u16(const { message_id("DrawableLine.DrawableLineMessage") });
        w.write_bool(true);
        w.write_f32(self.lines.duration.unwrap_or(duration));
        w.write_bool(true);
        for value in [1., 0., 0., 1.] {
            w.write_f32(value);
        }
        w.write_i32(points.len() as i32);
        for point in points {
            w.write_vector3((*point).into());
        }
        self.send_authenticated(srv, &w);
    }
}

/// LineHelpCommand.
const LINE_HELP: &str = "<color=#5399FA>Welcome to the Drawable Lines system.</color>\n\n<b><color=#5399FA>Here is an overview of each possible subcommand:</color></b>\n\t<color=#e9d2f4>-</color> <color=#f3d34a>Toggle</color> <color=#e9d2f4>—</color> <color=#f3d34a>\"Enables or disables the line system. Server and clients may toggle this setting independently.\"</color>\n\t<color=#e9d2f4>-</color> <color=#f3d34a>Duration</color> <color=#e9d2f4>—</color> <color=#f3d34a>\"Forces the duration of all new lines to a new specific value. Input a non-value like a word or symbol to reset.\"</color>\n\t<color=#e9d2f4>-</color> <color=#f3d34a>Test</color> <color=#e9d2f4>—</color> <color=#f3d34a>\"Creates a new test line. Depending on which console it was sent through, may originate from the client or server.\"</color>\n\t<color=#e9d2f4>-</color> <color=#f3d34a>Help</color> <color=#e9d2f4>—</color> <color=#f3d34a>\"Displays the information/introduction guide on drawable lines.\"</color>\n\n<b><color=#5399FA>F.A.Q:</color></b>\n<color=#e5625e>Q: What do the line colors indicate?</color>\n<color=#39cc74>A: The colors are selected arbitrarily by the developer making them. However, by default, server will create red lines, while clients will create green lines.</color>\n\n<color=#e5625e>Q: Can I safely set the duration of lines to an absurd level?</color>\n<color=#39cc74>A: Setting the duration to a lower value than originally input, so if you set it to 10s, then 1s, all existing lines with a duration longer than 10s will be lowered to 1 second.</color>\n\n<color=#e5625e>Q: Why do most things not draw lines?</color>\n<color=#39cc74>A: This supposed to be a debugging system, for developers. An in-game alternative to Gizmos. So lines may be added if needed.</color>\n\n<color=#e5625e>Q: Why is the toggle different for servers and clients?</color>\n<color=#39cc74>A: Using the toggle command will, by default, enable lines based on where it was input. Enabling lines on the server will enable server-based lines. Some scripts are client-sided, therefor any lines generated by them, may only generate if the client has debug lines enabled. Same goes for the server.</color>\n";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{roles::RoleTypeId, test_support::Lobby, Game};

    #[tokio::test]
    async fn drawable_lines_and_console_only_commands() {
        let mut l = Lobby::new(1, Default::default()).await;
        l.world.spawn_host(&mut l.server);
        let a = l.players[0];
        l.set_role(a, RoleTypeId::ClassD);
        const LINE: &str = "DrawableLine.DrawableLineMessage";
        let mut run = |line: &str| {
            let text = l.world.console_command(&mut l.server, line).unwrap();
            (text, l.outgoing(a, LINE))
        };
        assert!(run("line test").1.is_empty());
        assert!(run("lines tg").0.contains("enabled"));
        assert_eq!(run("line d x").0, "You must specify a valid duration!");
        assert!(run("line d 4").0.contains("<b>4.00s</b>"));
        let (text, sent) = run("line t");
        assert!(text.starts_with("Drawn a line between (") && sent.len() == 1);
        assert_eq!(sent[0][2..7], [&[1][..], &4f32.to_le_bytes()].concat());
        assert_eq!((sent[0].len() - 28) % 12, 0);
        assert_eq!(run("line d x").0, "Duration override value has been reset.");
        assert!(run("/line help").0.contains("Drawable Lines system"));
        assert_eq!(run("dc").0, "This command can be only executed on a game client or server query client!");
        assert_eq!(run("shadowrealm").0, "Please start round before using this command.");
        assert_eq!(run("1509").0, "[1509] Start\n[1509] End\n");
        assert_eq!(run("prr long 5").0, "Syntax error: too small length");
        assert!(run("help line dur").0.starts_with("line setduration - Overrides"));
        assert_eq!(run("wiki").0, "Command wiki does not exist!");
        assert_eq!(run("ip").0, "Requesting IP...");
        assert_eq!(l.world.take_round_events(), [RoundEvent::PublicIp]);
    }
}
