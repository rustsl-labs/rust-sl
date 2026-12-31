//! CommandSystem.Commands.RemoteAdmin player commands.
use super::*;
use crate::{
    damage::{translations, DamageHandler},
    inventory::{AddReason, ItemType},
    roles::{PlayerRoleManager, RoleChangeReason},
    round::CommandSender,
    state::Text,
};
use sl_plugin::{api::Player, events::{PlayerChangingGroup, PlayerChangingNickname}};

pub(super) type Reply = Result<String, String>;

pub(crate) fn require(bits: u64, permissions: &[usize]) -> Result<(), String> {
    if permissions.iter().any(|&i| bits & (1 << i) != 0) {
        return Ok(());
    }
    let names = permissions
        .iter()
        .map(|&i| permissions::NAMES[i])
        .collect::<Vec<_>>()
        .join(", ");
    let kind = if permissions.len() == 1 {
        "Required permission"
    } else {
        "You need at least one of following permissions"
    };
    Err(format!(
        "You don't have permissions to execute this command.\n{kind}: {names}"
    ))
}

pub(super) fn affected(count: usize) -> String {
    format!(
        "Done! The request affected {count} player{}!",
        if count == 1 { "" } else { "s" }
    )
}
pub(super) fn usage(name: &str, count: usize, description: &str) -> String {
    format!(
        "To execute this command provide at least {count} argument{}!\nUsage: {name} {description}",
        if count == 1 { "" } else { "s" }
    )
}

// RoleTranslations.GetRoleName, Translations/en/Class_Names.txt.
pub(crate) fn role_name(role: Role) -> String {
    const NAMES: &[&str] = &[
        "SCP-173",
        "Class-D Personnel",
        "Spectator",
        "SCP-106",
        "Nine-Tailed Fox Specialist",
        "SCP-049",
        "Scientist",
        "SCP-079",
        "Chaos Insurgency Conscript",
        "SCP-096",
        "SCP-049-2",
        "Nine-Tailed Fox Sergeant",
        "Nine-Tailed Fox Captain",
        "Nine-Tailed Fox Private",
        "Tutorial",
        "Facility Guard",
        "SCP-939",
        "-",
        "Chaos Insurgency Rifleman",
        "Chaos Insurgency Marauder",
        "Chaos Insurgency Repressor",
        "Overwatch",
        "Filmmaker",
        "SCP-3114",
        "Destroyed",
        "SCP-1507",
        "SCP-1507-Alpha",
        "SCP-1507-049",
        "Nine-Tailed Flamingo",
        "Chaos Insurgency Flamingo",
        "SCP-953",
    ];
    NAMES
        .get(role as i8 as usize)
        .map_or_else(|| format!("{role:?}"), |s| s.to_string())
}
fn parse_role(arg: &str) -> Option<Role> {
    if let Ok(id) = arg.parse::<i8>() {
        return Role::from_i8(id);
    }
    (-1..=31).filter_map(Role::from_i8).find(|&r| {
        format!("{r:?}").eq_ignore_ascii_case(arg)
            || role_name(r).replace(' ', "").eq_ignore_ascii_case(arg)
    })
}

impl World {
    pub(crate) fn player_command(
        &mut self,
        srv: &mut Server,
        sender: CommandSender,
        name: &str,
        args: &[&str],
    ) -> Option<(bool, String)> {
        let n = match sender {
            CommandSender::Player(id) => Some(id),
            CommandSender::Console => None,
        };
        let bits = self.sender_permissions(n);
        let lower = name.to_ascii_lowercase();
        let command = permissions::command(name);
        let canonical = command.map_or(lower.as_str(), |c| c.command.as_str());
        let description = || {
            command
                .and_then(|c| c.usage.as_ref())
                .map(|s| s.join(" "))
                .unwrap_or_default()
        };
        let reply: Reply = match canonical {
            "spawntoy" | "destroytoy" | "visualizecolliders" => self.toy_command(srv, sender, canonical, args),
            "gift" | "tptree" => require(bits, &[6]).and_then(|_| {
                if args.is_empty() {
                    return Err(usage(name, 1, &description()));
                }
                let (targets, rest) = self.ra_targets(args);
                if canonical == "tptree" {
                    return self.tree_command(srv, &targets);
                }
                self.gift_command(srv, &targets, rest.first().map(String::as_str))
            }),
            "sssimplementationexample" => self.settings_example_command(srv, bits, args),
            "icom" | "speak" => require(bits, &[19]).and_then(|_| {
                if args.is_empty() {
                    let id = n.ok_or("You must be in-game to use this command!")?;
                    let voice = &mut self.sessions.get_mut(&id).unwrap().voice;
                    voice.global = !voice.global;
                    let state = if voice.global { "on" } else { "off" };
                    return Ok(format!(
                        "Done! Global voice over the intercom toggled {state}."
                    ));
                }
                let (targets, rest) = self.ra_targets(args);
                let state = rest
                    .first()
                    .ok_or("Invalid argument, state was not defined.")?;
                for id in &targets {
                    let voice = &mut self.sessions.get_mut(id).unwrap().voice;
                    voice.global = match state.to_ascii_lowercase().as_str() {
                        "enabled" | "enable" | "true" | "1" => true,
                        "disabled" | "disable" | "false" | "0" => false,
                        _ => !voice.global,
                    };
                }
                Ok(affected(targets.len()))
            }),
            "cassie" | "cassie_silent" | "cassieadvanced" | "clearcassie" => {
                require(bits, &[25]).and_then(|_| self.cassie_command(srv, canonical, name, args))
            }
            "cassiewords" => self.cassie_command(srv, canonical, name, args),
            "intercom-reset" => require(bits, &[9, 13, 14])
                .and_then(|_| self.intercom_command(srv, canonical, args)),
            "intercom-timeout" => require(bits, &[0, 1, 2, 9, 13, 14])
                .and_then(|_| self.intercom_command(srv, canonical, args)),
            "intercomtext" => require(bits, &[19]).and_then(|_| self.intercom_command(srv, canonical, args)),
            "addexperience" | "setexperience" | "setlevel" => require(bits, &[14]).and_then(|_| {
                if args.len() < 2 {
                    return Err(usage(name, 2, &description()));
                }
                let value: u32 = args[args.len() - 1]
                    .parse()
                    .map_err(|_| format!("Value argument must be a valid number.\nUsage: {name} {}", description()))?;
                let (targets, _) = self.ra_targets(args);
                let count = targets
                    .into_iter()
                    .filter(|&id| self.experience_command(srv, id, canonical, value as i32))
                    .count();
                Ok(affected(count))
            }),
            "pocketdimension" => require(bits, &[14]).and_then(|_| self.pocket_command(n, canonical, args)),
            "micromovementeffect" => require(bits, &[11]).and_then(|_| self.micro_movement_command(srv, args)),
            "pddebug" => require(bits, &[9]).and_then(|_| self.pocket_command(n, canonical, args)),
            "forcerole" => self.force_role(srv, n, bits, name, args),
            "warhead" => self.ra_warhead(srv, args, bits),
            "deadmanswitch" => self.ra_deadman(srv, args, bits),
            "wave" => require(bits, &[8]).and_then(|_| self.wave_command(srv, args)),
            "overcharge" => require(bits, &[9]).and_then(|_| self.overcharge(name, args)),
            "dummies" => self.dummies_command(srv, n, bits, args),
            "ridlist" => self.room_list(),
            "roomtp" => n
                .ok_or_else(|| "Only players can run this command.".to_owned())
                .and_then(|id| {
                    require(bits, &[14])?;
                    let room = args.first().ok_or_else(|| usage(name, 1, "RoomID"))?;
                    self.teleport_to_room(srv, id, room)
                }),
            "scp3114history" => require(bits, &[14])
                .map(|_| self.skin_history(srv.local_time(), args.first().copied())),
            "infiniteessence" | "longergrapple" => {
                require(bits, &[14]).and_then(|_| self.fox_command(canonical, args))
            }
            "096state" => require(bits, &[3, 5]).and_then(|_| {
                let id = n.ok_or("Only players can run this command.")?;
                if self.ra_role(id) != Role::Scp096 {
                    return Err("You must be SCP-096 to use this command.".into());
                }
                Ok(self.scp096_admin_state(id))
            }),
            "cleanup" => self.cleanup(srv, args, bits),
            "effect" | "cleareffects" => {
                require(bits, &[26]).and_then(|_| self.ra_effect(canonical, args))
            }
            "broadcast" | "playerbroadcast" | "clearbroadcasts" => require(bits, &[19])
                .and_then(|_| self.ra_broadcast(srv, canonical, name, args, &description())),
            "god" | "bypass" | "noclip" | "overwatch" => {
                self.ra_toggle(srv, n, bits, canonical, args)
            }
            "customkeycard" | "ckeycard" => require(bits, &[6]).and_then(|_| {
                if args.is_empty() {
                    return Err("Please provide players to give the keycard to.".into());
                }
                let (targets, rest) = self.ra_targets(args);
                self.custom_keycard(srv, &targets, &rest).map(affected)
            }),
            "disarm" | "release" => require(bits, &[14]).and_then(|_| {
                if args.is_empty() {
                    return Err(usage(name, 1, &description()));
                }
                let (targets, _) = self.ra_targets(args);
                Ok(self.disarm_command(srv, &targets, canonical == "disarm"))
            }),
            "friendlyfiredetector" => {
                if args.is_empty() {
                    Err(usage(name, 1, &description()))
                } else {
                    require(bits, &[14]).and_then(|_| {
                        let (targets, _) = self.ra_targets(args);
                        self.ff_detector_command(args[0], &targets)
                    })
                }
            }
            "setspectatable" => self.spectatable_command(srv, bits, args),
            "setgravity" | "scalechange" => self.vector_command(srv, canonical, name, args),
            "strip" | "playerinventory" | "forceequip" | "removeitem" | "giveloadout" | "give"
            | "kill" | "heal" | "hp" | "maxhp" | "goto" | "bring" | "tp" | "name" | "setname"
            | "setgroup" | "mute" | "imute" | "unmute" | "iunmute" | "kick" => {
                let required: &[usize] = match canonical {
                    "give" | "forceequip" | "removeitem" | "giveloadout" => &[6],
                    "setgroup" => &[10],
                    "mute" | "imute" | "unmute" | "iunmute" => &[1, 2, 14],
                    "kick" => &[0, 1, 2],
                    _ => &[14],
                };
                let min = if matches!(
                    canonical,
                    "give" | "removeitem" | "giveloadout" | "hp" | "maxhp" | "setgroup"
                ) {
                    2
                } else {
                    1
                };
                require(bits, required).and_then(|_| {
                    if matches!(canonical, "goto" | "bring" | "tp") && n.is_none() {
                        return Err("You must be in-game to use this command!".into());
                    }
                    if args.len() < min {
                        return Err(usage(
                            name,
                            min,
                            &if canonical == "kill" {
                                "System.String[]".into()
                            } else {
                                description()
                            },
                        ));
                    }
                    let (targets, rest) = self.ra_targets(args);
                    self.ra_action(srv, n, canonical, &targets, &rest, args[0])
                })
            }
            _ => {
                if let Some(reply) = self.moderation_command(srv, n, canonical, name, args, &description()) {
                    reply
                } else if let Some(reply) = self.server_command(srv, n, canonical, args) {
                    reply
                } else if let Some(reply) = self.remote_server_command(srv, n, canonical, args) {
                    reply
                } else {
                    self.shared_command(srv, n, canonical, args, false)?
                }
            }
        };
        Some(match reply {
            Ok(s) => (true, s),
            Err(s) => (false, s),
        })
    }

    fn force_role(
        &mut self,
        srv: &mut Server,
        n: Option<u32>,
        bits: u64,
        name: &str,
        args: &[&str],
    ) -> Reply {
        if self.host.is_none() {
            return Err("You are not connected to a server.".into());
        }
        if args.len() < 2 {
            return Err(usage(name, 2, "%player% %role%"));
        }
        let (targets, params) = self.ra_targets(args);
        let own = targets.len() == 1 && n == targets.first().copied();
        let role = params
            .first()
            .and_then(|v| parse_role(v))
            .filter(|&r| crate::templates::template(r, self.holiday).is_some())
            .ok_or("Invalid role ID / name.")?;
        match role {
            Role::Spectator if own => require(bits, &[5, 4, 3, 12])?,
            Role::Spectator => require(bits, &[5, 4])?,
            Role::Overwatch => {
                require(bits, &[12])?;
                if !own {
                    require(bits, &[5, 4])?
                }
            }
            _ if own => require(bits, &[5, 3])?,
            _ => require(bits, &[5])?,
        }
        let flags = params.get(1).and_then(|v| v.parse().ok()).unwrap_or(255);
        let skip = targets
            .iter()
            .any(|&id| self.ra_role(id) != Role::Overwatch);
        let mut count = 0;
        for id in targets {
            if skip && self.ra_role(id) == Role::Overwatch {
                continue;
            }
            self.server_set_role(
                srv,
                id,
                PlayerRoleManager {
                    role,
                    reason: RoleChangeReason::RemoteAdmin,
                    flags,
                    ..Default::default()
                },
            );
            count += 1;
        }
        Ok(format!(
            "Done! Changed role of {count} player{} to {role:?}!",
            if count == 1 { "" } else { "s" }
        ))
    }

    fn ra_toggle(
        &mut self,
        srv: &mut Server,
        n: Option<u32>,
        bits: u64,
        command: &str,
        args: &[&str],
    ) -> Reply {
        let permission = match command {
            "god" => 14,
            "bypass" => 13,
            "noclip" => 21,
            _ => 12,
        };
        require(bits, &[permission])?;
        let (targets, rest) = if let Some(sender) =
            n.filter(|_| args.is_empty() || (args.len() == 1 && !args[0].contains(['.', '@'])))
        {
            // God and Bypass discard a lone argument in the self-target branch.
            let mode = if command == "noclip" {
                args.iter().map(|s| s.to_string()).collect()
            } else {
                Vec::new()
            };
            (vec![sender], mode)
        } else {
            self.ra_targets(args)
        };
        let mode=match rest.first(){
            None=>None,
            Some(v)=>Some(crate::round::command_mode(v).ok_or_else(||format!("Invalid option {v} - leave null for toggle or use 1/0, true/false, enable/disable or on/off."))?),
        };
        let sender = self.sender_name(n);
        let name = if command == "noclip" { command.to_string() } else { format!("{command} mode") };
        let state = |on: bool| if on { "enabled" } else { "disabled" };
        let mut changed = Vec::new();
        for id in targets {
            let active = match command {
                "god" => self.stats(id).unwrap().has_flag(admin::GOD_MODE),
                "bypass" => self.doors.bypass.contains(&id),
                "noclip" => self.movement.permitted.contains(&id),
                _ => self.ra_role(id) == Role::Overwatch,
            };
            if mode == Some(active) {
                continue;
            }
            match command {
                "god" => self.stats_mut(id).set_flag(admin::GOD_MODE, !active),
                "bypass" => {
                    if active {
                        self.doors.bypass.remove(&id);
                    } else {
                        self.doors.bypass.insert(id);
                    }
                    self.stats_mut(id).set_flag(admin::BYPASS_MODE, !active);
                }
                "noclip" => self.permit_noclip(srv, id, Some(!active)),
                _ => {
                    if self.sessions[&id].bypass_bans
                        && bits & (1 << 15) == 0
                        && n.is_some_and(|s| !self.sessions[&s].staff)
                    {
                        continue;
                    }
                    self.set_overwatch(srv, id, !active);
                }
            }
            changed.push(self.logged_name(id));
            if mode.is_none() {
                // NoclipCommand reads BypassMode for this text.
                let on = if command == "noclip" { self.doors.bypass.contains(&id) } else { !active };
                let target = self.logged_name(id);
                let text = format!("{sender} {} {name} for player {target} using {name} toggle command.", state(on));
                self.log(crate::server_logs::Module::Administrative, crate::server_logs::Type::GameChanging, &text);
            }
        }
        if let Some(on) = mode.filter(|_| !changed.is_empty()) {
            let plural = if changed.len() == 1 { " " } else { "s " };
            let text = format!("{sender} {} {name} for player{plural}{}.", state(on), changed.join(", "));
            self.log(crate::server_logs::Module::Administrative, crate::server_logs::Type::GameChanging, &text);
        }
        Ok(affected(changed.len()))
    }

    fn ra_action(
        &mut self,
        srv: &mut Server,
        n: Option<u32>,
        command: &str,
        targets: &[u32],
        rest: &[String],
        first: &str,
    ) -> Reply {
        let arg = rest.first().map_or("", String::as_str);
        match command {
            "setgroup" => return self.assign_group(srv, targets, arg),
            "give" | "removeitem" => {
                return self.change_items(srv, targets, arg, command == "give")
            }
            "strip" | "playerinventory" | "forceequip" | "giveloadout" => {
                return self.inventory_command(srv, command, targets, rest, first)
            }
            "name" => {
                if let [id] = targets {
                    return Ok(format!(
                        "Player {first}'s name is: {}",
                        self.ra_nick(*id).combined()
                    ));
                }
                let mut text = "Display names of specified players:\n".to_string();
                for &id in targets {
                    write!(text, " - {}\"", self.ra_nick(id).combined()).unwrap();
                }
                return Ok(text);
            }
            "setname" => {
                if targets.is_empty() {
                    return Err("Cannot find player(s) using the arguments provided!".into());
                }
                let value = (!rest.is_empty()).then(|| rest.join(" "));
                let mut text = String::new();
                for &id in targets {
                    let old = format!(
                        "{} ({})",
                        self.ra_nick(id).combined(),
                        self.sessions[&id].user.as_deref().unwrap_or("null")
                    );
                    if let Some(value) = &value {
                        writeln!(text, "Set {old}'s display name to: {value}").unwrap();
                    } else {
                        writeln!(text, "Reset {old}'s display name.").unwrap();
                    }
                    self.change_display_name(srv, id, value.clone());
                }
                return Ok(text.trim().into());
            }
            "goto" | "tp" | "bring" => {
                let sender = n.ok_or("You must be in-game to use this command!")?;
                if !self.ra_role(sender).is_alive() {
                    return Err("Command disabled when you are not alive!".into());
                }
                if command != "bring" {
                    let [target] = targets else {
                        return Err(
                            "This commands you to specify exactly one specific player!".into()
                        );
                    };
                    let p = srv.identity(*target).unwrap().position;
                    return if self.override_position(srv, sender, p) {
                        Ok("Done!".into())
                    } else {
                        Err("Your current role does not support this operation.".into())
                    };
                }
                let p = srv.identity(sender).unwrap().position;
                return Ok(affected(
                    targets
                        .iter()
                        .filter(|&&id| {
                            self.ra_role(id).is_alive() && self.override_position(srv, id, p)
                        })
                        .count(),
                ));
            }
            "kick" => {
                let reason = rest.join(" ");
                let mut failures = 0;
                for &id in targets {
                    if n.is_some_and(|issuer| !self.can_kick(issuer, id)) {
                        failures += 1;
                        continue;
                    }
                    self.kick_player(srv, n, id, &reason);
                }
                if failures > 0 {
                    return Err(format!("Failed to execute the command! Failures: {failures}\nLast error log:\nInsufficient kick power."));
                }
                return Ok(format!(
                    "Done! Kicked {} player{}!",
                    targets.len(),
                    if targets.len() == 1 { "" } else { "s" }
                ));
            }
            _ => {}
        }
        let mut count = 0;
        for &id in targets {
            match command {
                "kill" => {
                    if !self.deal_damage(
                        srv,
                        id,
                        DamageHandler::universal(-1., translations::UNKNOWN),
                    ) {
                        continue;
                    }
                }
                "hp" | "heal" => {
                    let amount = arg.parse::<i32>().unwrap_or(0);
                    let stats = self.stats_mut(id);
                    let max = stats.max(StatId::Health);
                    let value = if amount <= 0 {
                        max
                    } else if command == "heal" {
                        let cap = rest
                            .get(1)
                            .and_then(|v| v.parse::<f32>().ok())
                            .filter(|v| v.is_finite())
                            .unwrap_or(1.)
                            .clamp(0., 1.);
                        (stats.cur(StatId::Health) + amount as f32).min(max * cap)
                    } else {
                        amount as f32
                    };
                    stats.set(StatId::Health, value, srv.local_time());
                }
                "maxhp" => {
                    let amount = arg
                        .parse::<f32>()
                        .ok()
                        .filter(|v| v.is_finite())
                        .unwrap_or(0.);
                    let value = if amount < 0. {
                        self.max_health(self.current_role(id).unwrap())
                    } else {
                        amount
                    };
                    self.stats_mut(id)
                        .set_max(StatId::Health, value, srv.local_time());
                }
                "mute" | "unmute" | "imute" | "iunmute" => {
                    let intercom = command.starts_with('i');
                    self.set_mute(srv, id, intercom, !command.contains("unmute"), true)?;
                }
                _ => unreachable!(),
            }
            count += 1;
        }
        Ok(affected(count))
    }

    fn change_items(&mut self, srv: &mut Server, targets: &[u32], arg: &str, add: bool) -> Reply {
        if arg.is_empty() {
            return Err("You must specify item(s) to give.".into());
        }
        let items = arg
            .split('.')
            .filter_map(|s| s.parse().ok())
            .filter_map(|id| {
                if id == -1 {
                    Some(ItemType::None)
                } else {
                    ItemType::from_i32(id)
                }
            })
            .collect::<Vec<_>>();
        if items.is_empty() {
            return Err("You didn't input any items.".into());
        }
        let mut failures = 0;
        let mut error = String::new();
        for &id in targets {
            for &kind in &items {
                if !add {
                    // RemoveItem indexes AvailableItems directly.
                    if !crate::inventory::available(kind, self.holiday) {
                        failures += 1;
                        error = format!("The given key '{kind:?}' was not present in the dictionary.");
                        break;
                    }
                    if let Some(ammo) =
                        crate::inventory::template(kind).and_then(|t| t.ammo.as_ref())
                    {
                        self.server_add_ammo(id, kind, -i32::from(ammo.saved));
                    } else if let Some(serial) = self.find_item_serial(id, kind) {
                        self.server_remove_item(srv, id, serial);
                    }
                    continue;
                }
                if kind == ItemType::None
                    || self
                        .server_add_item_reason(srv, id, kind, AddReason::AdminCommand, 0)
                        .is_none()
                {
                    failures += 1;
                    error = format!(
                        "Could not add {kind:?}. Inventory is full or the item is not defined."
                    );
                    break;
                }
            }
        }
        if failures > 0 {
            return Ok(format!(
                "Failed to execute the command! Failures: {failures}\nLast error log:\n{error}"
            ));
        }
        Ok(affected(targets.len()))
    }

    fn assign_group(&mut self, srv: &mut Server, targets: &[u32], group: &str) -> Reply {
        if group != "-1" && self.permissions.named(group).is_none() {
            return Err(
                "Requested group doesn't exist! Use group \"-1\" to remove user group.".into(),
            );
        }
        let mut failures = 0;
        let mut error = String::new();
        for &id in targets {
            if self.sessions[&id].channel.key.is_none() {
                failures += 1;
                writeln!(error,"Empty encryption key of player {}. Make sure to use online mode or ask that player to use RA password before changing the role.",self.ra_nick(id).name()).unwrap();
                continue;
            }
            self.change_group(srv, id, group);
            if group == "-1" {
                self.game_console(
                    srv,
                    id,
                    "Your local permissions has been revoked by server administrator.",
                    "red",
                )
            }
        }
        if failures != 0 {
            return Err(format!(
                "Failed to execute the command! Failures: {failures}\nError log:\n{error}"
            ));
        }
        Ok(affected(targets.len()))
    }

    /// Gives a player a group of the Remote Admin config, or none ("-1").
    pub(crate) fn change_group(&mut self, srv: &mut Server, id: u32, group: &str) {
        let (player, group) = (Player(id), Some(group.to_owned()).filter(|g| g != "-1"));
        let Some(PlayerChangingGroup { group, .. }) = ask!(self, srv, PlayerChangingGroup { player, group }) else {
            return;
        };
        let Some(session) = self.sessions.get_mut(&id) else { return };
        session.group_override = Some(group.clone().unwrap_or_else(|| "-1".into()));
        self.renew_group(srv, id, false, true);
    }
    /// VoiceChatMutes.IssueLocalMute and RevokeLocalMute.
    pub(crate) fn set_mute(
        &mut self,
        srv: &mut Server,
        id: u32,
        intercom: bool,
        muted: bool,
        lasting: bool,
    ) -> Result<(), String> {
        let player = Player(id);
        let allowed = if muted {
            allowed!(self, srv, PlayerMuting { player, intercom })
        } else {
            allowed!(self, srv, PlayerUnmuting { player, intercom })
        };
        let Some(s) = self.sessions.get_mut(&id).filter(|_| allowed) else { return Ok(()) };
        if let (true, Some(store), Some(user)) = (lasting, &self.auth.moderation, &s.user) {
            store.set_muted(user, intercom, muted).map_err(|e| e.to_string())?;
        }
        let flag = if intercom { 2 } else { 1 };
        s.mutes.0 = if muted { s.mutes.0 | flag } else { s.mutes.0 & !flag };
        srv.send_bytes(s.conn, crate::wire::mute_message(s.mutes.0).as_slice(), sl_core::RELIABLE);
        if muted {
            tell!(self, srv, PlayerMuted { player, intercom });
        } else {
            tell!(self, srv, PlayerUnmuted { player, intercom });
        }
        Ok(())
    }
    /// NicknameSync.DisplayName.
    pub(crate) fn change_display_name(&mut self, srv: &mut Server, id: u32, name: Option<String>) {
        let player = Player(id);
        let old = self.get::<NicknameSync>(id, 3).and_then(|n| n.display.0.clone());
        let asked = ask!(self, srv, PlayerChangingNickname { player, old: old.clone(), name });
        let Some(PlayerChangingNickname { name, .. }) = asked else { return };
        self.edit::<NicknameSync>(id, 3, 16).display = Text(name.clone());
        tell!(self, srv, PlayerChangedNickname { player, old, name });
    }
    /// Whether spectators can watch a player.
    pub(crate) fn hide_from_spectators(&mut self, srv: &mut Server, id: u32, hidden: bool) {
        let Some(session) = self.sessions.get_mut(&id) else { return };
        session.hidden_spectatable = hidden;
        let packet = self.spectatable_packet(id, hidden);
        for session in self.sessions.values().filter(|s| s.user.is_some()) {
            srv.send_bytes(session.conn, packet.as_slice(), sl_core::RELIABLE);
        }
    }

    fn spectatable_packet(&self, id: u32, hidden: bool) -> sl_mirror::NetworkWriter {
        use sl_mirror::WireWrite;
        let mut w = sl_mirror::NetworkWriter::new();
        w.write_u16(sl_mirror::message_id(
            "PlayerRoles.Spectating.SpectatableVisibilityMessages+SpectatableVisibilityMessage",
        ));
        crate::state::PlayerId(self.player_id(id).unwrap())
            .write_to(&mut w)
            .unwrap();
        w.write_bool(hidden);
        w
    }

    pub(crate) fn send_hidden_spectatables(&self, srv: &mut Server, conn: sl_core::ConnId) {
        for (&id, _) in self.sessions.iter().filter(|(_, s)| s.hidden_spectatable) {
            srv.send_bytes(
                conn,
                self.spectatable_packet(id, true).as_slice(),
                sl_core::RELIABLE,
            );
        }
    }

    fn spectatable_command(&mut self, srv: &mut Server, bits: u64, args: &[&str]) -> Reply {
        if bits & (1 << 31) == 0 {
            return Err("You don't have enough permissions to run this command!".into());
        }
        let [_, option] = args else {
            return Err("Please enter all required arguments!".into());
        };
        let hidden = option
            .to_ascii_lowercase()
            .parse::<bool>()
            .map_err(|_| "Please provide visibility option as true/false")?;
        let (targets, _) = self.ra_targets(args);
        for id in &targets {
            self.hide_from_spectators(srv, *id, hidden);
        }
        Ok(format!(
            "Set new hidden state of {} players to {}",
            targets.len(),
            if hidden { "True" } else { "False" }
        ))
    }
}

impl World {
    fn cleanup(&mut self, srv: &mut Server, args: &[&str], bits: u64) -> Reply {
        let sub = args
            .first()
            .map_or(String::new(), |s| s.to_ascii_lowercase());
        let amount = args
            .get(1)
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(i32::MAX);
        let kind =
            match sub.as_str() {
                "blood" | "bl" => "blood",
                "bulletholes" | "bh" | "bullets" => "bullets",
                "corpses" | "corpse" | "ragdolls" | "ragdoll" | "r" | "c" | "0" => "ragdolls",
                "items" | "item" | "i" | "1" => "items",
                _ => return Err(
                    "Please specify a valid subcommand (ragdolls/items/decals/blood/bulletholes)."
                        .into(),
                ),
            };
        require(bits, &[13])?;
        if matches!(kind, "blood" | "bullets") {
            let pools: &[u8] = if kind == "blood" { &[2] } else { &[1, 3, 4] };
            for &pool in pools {
                let mut w = sl_mirror::NetworkWriter::new();
                w.write_u16(sl_mirror::message_id(
                    "CommandSystem.Commands.RemoteAdmin.Cleanup.DecalCleanupMessage",
                ));
                w.write_u8(pool);
                w.write_i32(amount);
                self.send_authenticated(srv, &w);
            }
            return Ok(if kind == "blood" {
                "Cleaned up blood!"
            } else {
                "Cleaned up bullet holes!"
            }
            .into());
        }
        let ids = if kind == "items" {
            let mut ids = self
                .inventory
                .pickups
                .bodies
                .keys()
                .copied()
                .collect::<Vec<_>>();
            ids.sort_unstable();
            ids
        } else {
            let mut ids = self.deaths.ragdolls.keys().copied().collect::<Vec<_>>();
            ids.sort_by(|a, b| {
                self.deaths.ragdolls[b]
                    .creation
                    .total_cmp(&self.deaths.ragdolls[a].creation)
                    .then(b.cmp(a))
            });
            ids
        };
        let count = amount.min(ids.len() as i32);
        for id in ids.into_iter().take(count.max(0) as usize) {
            if kind == "items" {
                self.destroy_pickup(srv, id)
            } else {
                srv.destroy(id, self)
            }
        }
        Ok(format!("{count} {kind} have been deleted."))
    }

    pub(crate) fn clear_broadcasts(&self, srv: &mut Server) {
        let hash = sl_mirror::rpc::function_hash("System.Void Broadcast::RpcClearElements()");
        if let Some(host) = self.host {
            srv.send_rpc(host, 10, hash, &[], sl_core::RELIABLE, true);
        }
    }
    fn ra_broadcast(
        &self,
        srv: &mut Server,
        command: &str,
        name: &str,
        args: &[&str],
        description: &str,
    ) -> Reply {
        use sl_core::RELIABLE;
        use sl_mirror::{rpc::function_hash, NetworkWriter};
        let host = self.host.ok_or("You are not connected to a server.")?;
        if command == "clearbroadcasts" {
            self.clear_broadcasts(srv);
            return Ok("All broadcasts cleared.".into());
        }
        if args.len() < 2 {
            return Err(usage(name, 2, description));
        }
        let player = command == "playerbroadcast";
        let (targets, params) = if player {
            self.ra_targets(args)
        } else {
            (vec![], args.iter().map(|s| s.to_string()).collect())
        };
        if params.len() < 2 {
            return Err(usage(name, 3, description));
        }
        let duration = params[0]
            .parse::<u16>()
            .ok()
            .filter(|&d| d != 0)
            .ok_or_else(|| {
                format!(
                    "Invalid argument for duration: {} Usage: {name} {description}",
                    params[0]
                )
            })?;
        let flags = if params.len() < 3 {
            None
        } else {
            match params[1].to_ascii_lowercase().as_str() {
                "normal" => Some(0),
                "truncated" => Some(1),
                "adminchat" => Some(2),
                _ => None,
            }
        };
        let text = params[1 + usize::from(flags.is_some())..].join(" ");
        let mut w = NetworkWriter::new();
        w.write_string(Some(&text)).map_err(|e| e.to_string())?;
        w.write_u16(duration);
        w.write_u8(flags.unwrap_or(0));
        if player {
            let hash=function_hash("System.Void Broadcast::TargetAddElement(Mirror.NetworkConnection,System.String,System.UInt16,Broadcast/BroadcastFlags)");
            for id in &targets {
                srv.send_target_rpc(
                    Some(self.sessions[id].conn),
                    host,
                    10,
                    hash,
                    w.as_slice(),
                    RELIABLE,
                );
            }
            Ok(format!("Broadcast sent to {} players.", targets.len()))
        } else {
            let hash=function_hash("System.Void Broadcast::RpcAddElement(System.String,System.UInt16,Broadcast/BroadcastFlags)");
            srv.send_rpc(host, 10, hash, w.as_slice(), RELIABLE, true);
            Ok("Global broadcast sent.".into())
        }
    }
}

// PlayerEffectsController 88114, resources.assets: the base effects, then the
// 17 IHolidayEffect components (state.rs). Matching uses the GameObject name.
const EFFECTS: [&str; 78] = [
    "Scp1853",
    "AmnesiaVision",
    "AmnesiaItems",
    "Asphyxiated",
    "Scp1344",
    "Scp1344Detected",
    "Bleeding",
    "Blurred",
    "Burned",
    "Concussed",
    "Corroding",
    "PocketCorroding",
    "Deafened",
    "Decontaminating",
    "Disabled",
    "Ensnared",
    "Exhausted",
    "Flashed",
    "Hemorrhage",
    "Hypothermia",
    "Invigorated",
    "Poisoned",
    "Scp207",
    "Invisible",
    "Sinkhole",
    "Stained",
    "SeveredHands",
    "RainbowTaste",
    "BodyshotReduction",
    "DamageReduction",
    "MovementBoost",
    "Vitality",
    "Traumatized",
    "CardiacArrest",
    "SoundtrackMute",
    "SpawnProtected",
    "InsufficientLighting",
    "Scanned",
    "Strangled",
    "Ghostly",
    "SilentWalk",
    "FogControl",
    "Slowness",
    "Blindness",
    "SeveredEyes",
    "PitDeath",
    "Scp1576",
    "Fade",
    "Lightweight",
    "HeavyFooted",
    "Scp1509Resurrected",
    "NightVision",
    "FocusedVision",
    "AnomalousRegeneration",
    "AnomalousTarget",
    "MouseLock",
    "Hexed",
    "Grappled",
    "BarbedWire",
    "AntiScp207",
    "Rappelling",
    "MarshmallowEffect",
    "BecomingFlamingo",
    "Scp559Effect",
    "Scp956Target",
    "Snowed",
    "SugarRush",
    "Spicy",
    "Prismatic",
    "Metal",
    "SugarHigh",
    "SugarCrave",
    "OrangeCandy",
    "OrangeWitness",
    "TraumatizedByEvil",
    "WhiteCandy",
    "SlowMetabolism",
    "TemporaryBypass",
];

impl World {
    fn ra_effect(&mut self, command: &str, args: &[&str]) -> Reply {
        use crate::state::PlayerEffectsController;
        if command == "cleareffects" {
            if args.is_empty() {
                return Err("To execute this command provide at least 1 arguments!\nUsage: cleareffects %player%".into());
            }
            let (ids, _) = self.ra_targets(args);
            for &id in &ids {
                self.deaths.protection.remove(&id);
                let controller = self.edit::<PlayerEffectsController>(id, 2, 1);
                for i in 0..controller.values.len() {
                    controller.change(i, 0)
                }
            }
            return Ok(affected(ids.len()));
        }
        const USAGE: &str = "EffectName Intensity Duration %player%";
        let [name, intensity, duration, _, ..] = args else {
            return Err(usage("effect", 4, USAGE));
        };
        let value = intensity.parse::<u8>().map_err(|_| {
            format!("Effect intensity must be a byte value between 0-255.\nUsage: effect {USAGE}'")
        })?;
        let seconds = duration
            .parse::<f32>()
            .ok()
            .filter(|t| t.is_finite())
            .ok_or_else(|| {
                format!("Effect duration must be a valid float value.\nUsage: effect {USAGE}'")
            })?;
        let (ids, _) = self.ra_targets(&args[3..]);
        if ids.is_empty() {
            return Err("Couldn't find any player(s) using the specified arguments.".into());
        }
        // AllEffects order decides between names with the same prefix.
        let matching = (0..EFFECTS.len()).filter(|&i| {
            crate::state::effect_available(i, self.holiday)
                && EFFECTS[i].get(..name.len()).is_some_and(|p| p.eq_ignore_ascii_case(name))
        });
        let Some(index) = matching.min_by_key(|&i| crate::state::effect_position(i, self.holiday)) else {
            return Ok(affected(0));
        };
        let value = value.min(match index {
            0 => 20,
            41 => 13,
            _ => 255,
        });
        for &id in &ids {
            if index == crate::damage::SPAWN_PROTECTED {
                self.deaths.protection.remove(&id);
            }
            self.edit::<PlayerEffectsController>(id, 2, 1)
                .timed_state(index, value, seconds);
        }
        Ok(affected(ids.len()))
    }
}

impl World {
    fn find_item_serial(&self, id: u32, kind: ItemType) -> Option<u16> {
        self.inventory(id)?
            .items
            .iter()
            .find(|(_, item)| item.kind == kind)
            .map(|(serial, _)| serial)
    }
    fn inventory_command(
        &mut self,
        srv: &mut Server,
        command: &str,
        targets: &[u32],
        rest: &[String],
        first: &str,
    ) -> Reply {
        let arg = rest.first().map_or("", String::as_str);
        match command {
            "giveloadout" => {
                if self.host.is_none() {
                    return Err("You are not connected to a server.".into());
                }
                if !self.round_started() {
                    return Err("Please start round before using this command.".into());
                }
                let role = parse_role(arg)
                    .filter(|&r| crate::templates::template(r, self.holiday).is_some())
                    .ok_or("Invalid role ID / name.")?;
                if crate::inventory::loadout(role).is_none() {
                    return Err("Specified role does not have a defined inventory.".into());
                }
                let reset = rest
                    .get(1)
                    .and_then(|v| v.parse::<u8>().ok())
                    .unwrap_or(255)
                    & 1
                    != 0;
                for &id in targets {
                    self.server_grant_loadout(srv, id, role, reset)
                }
                Ok(format!(
                    "Done! Given {}'s loadout to {} player{}!",
                    role_name(role),
                    targets.len(),
                    if targets.len() == 1 { "" } else { "s" }
                ))
            }
            "forceequip" => {
                let kind = arg
                    .split('.')
                    .next()
                    .and_then(|s| s.parse().ok())
                    .and_then(ItemType::from_i32);
                let mut count = 0;
                for &id in targets {
                    if let Some(kind) = kind {
                        if let Some(serial) = self.find_item_serial(id, kind) {
                            self.server_select_item(srv, id, serial);
                            count += 1;
                        }
                    } else {
                        // ForceEquipCommand.TryHolster returns false even on a successful holster.
                        self.server_select_item(srv, id, 0);
                    }
                }
                Ok(affected(count))
            }
            "strip" => {
                for &id in targets {
                    while let Some((serial, _)) =
                        self.inventory(id).and_then(|inv| inv.items.iter().next())
                    {
                        self.server_remove_item(srv, id, serial);
                    }
                    if let Some(inv) = self.inventory.users.get_mut(&id) {
                        inv.ammo.clear();
                        inv.send_ammo = true;
                    }
                }
                Ok(affected(targets.len()))
            }
            _ => {
                if targets.is_empty() {
                    return Err(format!("Cannot find player with id or name: {first}"));
                }
                let mut out = String::new();
                for &id in targets {
                    writeln!(
                        out,
                        "Inventory of {} ({}):",
                        self.ra_nick(id).combined(),
                        self.sessions[&id].user.as_deref().unwrap_or("null")
                    )
                    .unwrap();
                    if let Some(inv) = self.inventory(id) {
                        for (_, item) in inv.items.iter() {
                            writeln!(out, " - {:?}", item.kind).unwrap();
                        }
                    }
                }
                Ok(out.trim().into())
            }
        }
    }

    fn vector_command(
        &mut self,
        srv: &mut Server,
        command: &str,
        name: &str,
        args: &[&str],
    ) -> Reply {
        let scale = command == "scalechange";
        if args.len() < 4 && scale {
            return Err("Please enter 4 arguments.".into());
        }
        let (ids, rest) = self.ra_targets(args);
        if ids.is_empty() && scale {
            return Err("No player(s) found".into());
        }
        if ids.is_empty() || rest.len() != 3 {
            return Err(format!(
                "To execute this command provide 4 arguments!\nUsage: {name} %player% X Y Z"
            ));
        }
        let mut v = [0.; 3];
        for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
            v[i] = rest[i]
                .parse::<f32>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or_else(|| {
                    if scale {
                        format!("Unable to parse {} for {axis} scale", rest[i])
                    } else {
                        format!(
                            "Unable to parse {} to a decimal number for {axis} value",
                            rest[i]
                        )
                    }
                })?;
        }
        let count = ids.len();
        let mut changed = 0;
        for id in ids {
            if scale {
                changed += usize::from(self.set_fpc_scale(srv, id, v));
            } else {
                self.set_fpc_gravity(srv, id, v);
            }
        }
        let suffix = if count == 1 { "" } else { "s" };
        let [x, y, z] = v;
        if scale {
            Ok(format!(
                "Sucessfully scaled {changed}/{count} player{suffix}"
            ))
        } else {
            Ok(format!(
                "Set gravity of {count} player{suffix} to ({x:.2}, {y:.2}, {z:.2})"
            ))
        }
    }
}
