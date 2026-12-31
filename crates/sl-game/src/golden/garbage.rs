//! A round in which clients send garbage and sensible messages, the same for every version of the server. So this file stays as it
//! is; `hostile.rs`, where it comes from, looks for more.
use crate::{
    inventory::ItemType,
    permissions,
    roles::{PlayerRoleManager, RoleTypeId as Role},
    test_support::Lobby,
    Game,
};
use super::{seed, setting, Trace};
use rand::{rngs::StdRng, seq::SliceRandom, Rng, SeedableRng};
use sl_mirror::{message_id, rpc::function_hash, NetworkReader};

const ROLES: [Role; 23] = [
    Role::Scp173, Role::ClassD, Role::Spectator, Role::Scp106, Role::NtfSpecialist, Role::Scp049, Role::Scientist,
    Role::Scp079, Role::ChaosConscript, Role::Scp096, Role::Scp0492, Role::NtfCaptain, Role::Tutorial,
    Role::FacilityGuard, Role::Scp939, Role::ChaosRepressor, Role::Overwatch, Role::Filmmaker, Role::Scp3114,
    Role::Flamingo, Role::AlphaFlamingo, Role::Scp953, Role::ZombieFlamingo,
];

/// What the hostile client knows about the server.
struct Known {
    nets: Vec<u32>,
    serials: Vec<u16>,
    players: usize,
}

/// Bytes that read as plausible fields as often as nonsense.
fn soup(rng: &mut StdRng, known: &Known, fields: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for _ in 0..rng.gen_range(0..=fields) {
        match rng.gen_range(0..10) {
            0 => out.push(rng.gen()),
            1 | 2 => out.push(rng.gen_range(0..12)),
            3 => out.extend(known.serials.choose(rng).copied().unwrap_or(1).to_le_bytes()),
            4 | 5 => out.extend(known.nets.choose(rng).copied().unwrap_or(1).to_le_bytes()),
            6 => {
                let value = [0., -0., 1., -1., 1e9, -1e30, f32::NAN, f32::INFINITY, f32::MIN_POSITIVE, rng.gen()];
                out.extend(value.choose(rng).unwrap().to_le_bytes());
            }
            7 => out.extend([0, 1, -1, i32::MIN, i32::MAX, 255, 65536].choose(rng).unwrap().to_le_bytes()),
            8 => {
                // A Mirror string: the length plus one, then UTF-8.
                let text = text(rng);
                out.extend((text.len() as u16 + 1).to_le_bytes());
                out.extend(text.bytes());
            }
            _ => out.extend((0..rng.gen_range(0..24)).map(|_| rng.gen::<u8>())),
        }
    }
    out
}

fn text(rng: &mut StdRng) -> String {
    let parts = ["", " ", "é", "🦩", "<size=99>", "%", "{0}", "\0", "\n", "a", "9", "-1", "@", "$", "\"", "\\", "ß", "İ"];
    (0..rng.gen_range(0..6)).map(|_| *parts.choose(rng).unwrap()).collect()
}

/// An argument of a command.
fn argument(rng: &mut StdRng, known: &Known) -> String {
    let id = |rng: &mut StdRng| rng.gen_range(0..known.players + 3).to_string();
    match rng.gen_range(0..14) {
        0..=3 => id(rng) + ".",
        4 => (0..3).map(|_| id(rng) + ".").collect(),
        5 => rng.gen_range(-3..90).to_string(),
        6 => number(rng),
        7 => ["*", "**", "all", "me", "@me", "**.", "enable", "disable", "true", "1", "0", "list", "help", "?"].choose(rng).unwrap().to_string(),
        8 => ["LCZ", "HCZ", "EZ", "GATE_A", "173", "049", "914", "NUKE", "SURFACE", "ALL"].choose(rng).unwrap().to_string(),
        9 => ["ClassD", "Scp173", "GunE11SR", "KeycardO5", "SCP330", "NineTailedFox", "red", "#ff0000", "#12"].choose(rng).unwrap().to_string(),
        10 => format!("{}.{}", rng.gen_range(0..80), rng.gen_range(0..80)),
        11 => known.nets.choose(rng).copied().unwrap_or(0).to_string(),
        _ => text(rng),
    }
}

fn number(rng: &mut StdRng) -> String {
    let extremes = ["99999999999", "-2147483648", "2147483647", "NaN", "Infinity", "1e30", "-3e38", "-0.5", "65536", "256", "1e-40"];
    if rng.gen_bool(0.5) { extremes.choose(rng).unwrap().to_string() } else { rng.gen_range(-3..30).to_string() }
}

/// A command of the Remote Admin panel with the arguments its usage asks for.
fn usual_line(rng: &mut StdRng, known: &Known) -> String {
    // The start of a name is enough.
    const EFFECTS: [&str; 38] = [
        "Am", "Ano", "Bar", "Bec", "Bl", "Bu", "Ca", "Cor", "Da", "Ens", "Fa", "Fog", "Gr", "Hex", "Hyp", "Inv", "Invis",
        "Mar", "Met", "Mov", "Pit", "Poc", "Pr", "Ra", "Rap", "Scp1344", "Scp1576", "Scp207", "Scp559", "Scp956", "Sev",
        "Sin", "Slo", "Str", "Sug", "Te", "Tr", "Wh",
    ];
    const TOYS: [&str; 6] = ["primitiveobject", "interactable", "waypoint", "targetsport", "camerahcz", "lightsource"];
    let command = permissions::catalog().choose(rng).unwrap();
    let mut line = command.command.clone();
    for usage in command.usage.iter().flatten() {
        let argument = match usage.as_str() {
            "%player%" => format!("{}.{}.", rng.gen_range(1..known.players + 2), rng.gen_range(1..known.players + 2)),
            "%item%" => rng.gen_range(-1..80).to_string(),
            "%role%" => rng.gen_range(-1..33).to_string(),
            "EffectName" => EFFECTS.choose(rng).unwrap().to_string(),
            "Intensity" => rng.gen::<u8>().to_string(),
            toy if toy.starts_with("Target toy") => {
                let [a, b, c] = [(); 3].map(|_| number(rng));
                format!("{} {} {a} {b} {c}", TOYS.choose(rng).unwrap(), rng.gen_range(0..12))
            }
            _ if rng.gen_bool(0.7) => number(rng),
            _ => argument(rng, known),
        };
        line = line + " " + &argument;
    }
    line
}

fn command_line(rng: &mut StdRng, known: &Known, nodes: &[permissions::Node]) -> String {
    let mut node = nodes.choose(rng).unwrap();
    let mut line = node.command.clone();
    while let Some(sub) = node.commands.as_deref().filter(|c| !c.is_empty() && rng.gen_bool(0.9)) {
        node = sub.choose(rng).unwrap();
        line = line + " " + &node.command;
    }
    for _ in 0..rng.gen_range(0..6) {
        line = line + " " + &argument(rng, known);
    }
    line
}

fn commands() -> Vec<(u8, u16)> {
    [
        (0, "System.Void ServerRoles::CmdSetLocalTagPreferences(ServerRoles/BadgePreferences,ServerRoles/BadgeVisibilityPreferences,ServerRoles/BadgeVisibilityPreferences,System.Boolean)"),
        (3, "System.Void NicknameSync::CmdSetNick(System.String)"),
        (7, "System.Void CentralAuth.PlayerAuthenticationManager::CmdHandlePasswordAuthentication(System.String,System.Byte[],System.String)"),
        (12, "System.Void CheaterReport::CmdReport(System.UInt32,System.String,System.Byte[],System.Boolean)"),
        (17, "System.Void AspectRatioSync::CmdSetAspectRatio(System.Single)"),
        (18, "System.Void Interactables.InteractionCoordinator::CmdServerInteract(Mirror.NetworkIdentity,System.Byte)"),
        (19, "System.Void InventorySystem.Inventory::CmdSelectItem(System.UInt16)"),
        (19, "System.Void InventorySystem.Inventory::CmdConfirmAcquisition(System.UInt16[])"),
        (19, "System.Void InventorySystem.Inventory::CmdDropItem(System.UInt16,System.Boolean)"),
        (19, "System.Void InventorySystem.Inventory::CmdDropAmmo(System.Byte,System.UInt16)"),
    ]
    .map(|(component, name)| (component, function_hash(name)))
    .into()
}

struct Hostile {
    /// What was sent since the last frame, printed after a panic.
    sent: Vec<String>,
    lobby: Lobby,
    rng: StdRng,
    known: Known,
    messages: Vec<u16>,
    commands: Vec<(u8, u16)>,
}

impl Hostile {
    async fn new(seed: u64, config: sl_config::GameConfig) -> Self {
        let rng = StdRng::seed_from_u64(seed);
        let mut lobby = Lobby::new(ROLES.len(), sl_config::GameConfig { max_players: 60, map_seed: 1 + (seed % 1000) as i32, ..config }).await;
        let holiday = [crate::Holiday::None, crate::Holiday::Christmas, crate::Holiday::Halloween][seed as usize % 3];
        lobby.world.holiday = holiday;
        for id in lobby.world.hub_ids() {
            lobby.world.edit::<crate::state::PlayerEffectsController>(id, 2, 0).holiday = holiday;
        }
        lobby.world.spawn_host(&mut lobby.server);
        for id in lobby.players.clone() {
            let conn = lobby.conn(id);
            lobby.server.connection_mut(conn).unwrap().is_ready = true;
        }
        let known = Known { nets: Vec::new(), serials: Vec::new(), players: ROLES.len() };
        let messages = crate::incoming::handlers().into_iter().map(|(id, _)| id).collect();
        let mut this = Self { sent: Vec::new(), lobby, rng, known, messages, commands: commands() };
        this.respawn();
        this
    }

    /// Gives everyone a class and a full inventory again.
    fn respawn(&mut self) {
        let l = &mut self.lobby;
        for (i, id) in l.players.clone().into_iter().enumerate().filter(|(_, id)| l.world.sessions.contains_key(id)).collect::<Vec<_>>() {
            let role = if self.rng.gen_bool(0.8) { ROLES[i % ROLES.len()] } else { *ROLES.choose(&mut self.rng).unwrap() };
            let point = l.world.layout.spawn(role).map(|(_, point)| point).unwrap_or_default();
            l.world.server_set_role(&mut l.server, id, PlayerRoleManager { role, point, ..Default::default() });
            for _ in 0..8 {
                let kind = std::iter::repeat_with(|| ItemType::from_i32(self.rng.gen_range(0..80))).flatten().next().unwrap();
                l.world.server_add_item(&mut l.server, id, kind);
            }
        }
    }

    fn connected(&self) -> usize {
        self.lobby.players.iter().filter(|&id| self.lobby.world.sessions.contains_key(id)).count()
    }

    fn learn(&mut self) {
        self.known.nets = self.lobby.server.spawned().keys().copied().chain([0, 999_999]).collect();
        self.known.serials = self.lobby.world.inventory.users.values().flat_map(|u| u.items.iter().map(|(serial, _)| serial)).chain([0, 65535]).collect();
    }

    /// One message, command or console line of a random player.
    fn act(&mut self) {
        let Self { sent, lobby: l, rng, known, messages, commands } = self;
        let id = *l.players.choose(rng).unwrap();
        let Some(conn) = l.world.sessions.get(&id).map(|s| s.conn) else { return };
        let mut receive = |l: &mut Lobby, message: u16, body: &[u8]| {
            // An error disconnects the client.
            sent.push(format!("{id}: {message} {body:?}"));
            let _ = l.world.on_message(&mut l.server, conn, message, &mut NetworkReader::new(body));
        };
        match rng.gen_range(0..15) {
            0 | 1 => receive(l, *messages.choose(rng).unwrap(), &soup(rng, known, 8)),
            2 | 3 => {
                // An ability of the current role.
                let role = l.world.current_role(id).map_or(Role::None, |r| r.role);
                let count = crate::templates::template(role, l.world.holiday).map_or(1, |t| t.subroutines.len());
                let payload = soup(rng, known, 6);
                let mut body = vec![rng.gen_range(0..=count as u8 + 1), id.min(254) as u8, role as i8 as u8];
                body.push(payload.len().min(200) as u8);
                body.extend(&payload[..payload.len().min(200)]);
                receive(l, message_id("PlayerRoles.Subroutines.SubroutineMessage"), &body);
            }
            4 | 5 => {
                // An action of an item in the inventory, held or not.
                let Some(inv) = l.world.inventory(id) else { return };
                let items: Vec<_> = inv.items.iter().map(|(serial, item)| (serial, item.kind)).collect();
                let Some(&(serial, kind)) = items.choose(rng) else { return };
                let select = commands[6];
                l.world.on_command(&mut l.server, conn, id, select.0, select.1, &serial.to_le_bytes());
                for _ in 0..rng.gen_range(1..4) {
                    let payload = soup(rng, known, 5);
                    let mut body = serial.to_le_bytes().to_vec();
                    body.extend([kind as u8, payload.len().min(200) as u8]);
                    body.extend(&payload[..payload.len().min(200)]);
                    receive(l, message_id(crate::inventory::AUTOSYNC), &body);
                }
                let mut usable = vec![rng.gen_range(0..3)];
                usable.extend(serial.to_le_bytes());
                receive(l, message_id("InventorySystem.Items.Usables.StatusMessage"), &usable);
            }
            6 | 7 => {
                let &(component, hash) = commands.choose(rng).unwrap();
                let body = soup(rng, known, 5);
                sent.push(format!("{id}: cmd {component} {hash} {body:?}"));
                l.world.on_command(&mut l.server, conn, id, component, hash, &body);
            }
            8 => {
                let mut body = known.nets.choose(rng).unwrap().to_le_bytes().to_vec();
                body.push(rng.gen_range(0..14));
                l.world.on_command(&mut l.server, conn, id, commands[5].0, commands[5].1, &body);
            }
            9 => {
                let position: [i16; 3] = std::array::from_fn(|_| rng.gen());
                let mut body = vec![rng.gen(), rng.gen()];
                body.extend(position.into_iter().flat_map(i16::to_le_bytes));
                body.extend(rng.gen::<[u8; 4]>());
                receive(l, message_id("PlayerRoles.FirstPersonControl.NetworkMessages.FpcFromClientMessage"), &body);
            }
            10 => {
                let line = command_line(rng, known, &permissions::handlers().client);
                sent.push(format!("{id}: .{line}"));
                l.world.client_command(&mut l.server, id, &line);
            }
            11 => {
                // A control of the active server-specific settings.
                let mut defined: Vec<_> = l.world.defined_settings.keys().copied().collect();
                defined.sort_unstable();
                let Some(&(code, setting)) = defined.choose(rng) else { return };
                let payload = soup(rng, known, 3);
                let mut body = vec![code];
                body.extend(setting.to_le_bytes());
                body.extend((payload.len() as i32).to_le_bytes());
                body.extend(payload);
                receive(l, message_id("UserSettings.ServerSpecific.SSSClientResponse"), &body);
            }
            12 => {
                let line = command_line(rng, known, &permissions::handlers().console);
                sent.push(format!("console: {line}"));
                l.world.console_command(&mut l.server, &line);
            }
            _ => {
                let line = if rng.gen_bool(0.5) {
                    usual_line(rng, known)
                } else if rng.gen_bool(0.9) {
                    command_line(rng, known, &permissions::handlers().ra)
                } else {
                    format!("${} {} {}", rng.gen_range(-1..12), argument(rng, known), argument(rng, known))
                };
                l.world.sessions.get_mut(&id).unwrap().permissions = u32::MAX.into();
                sent.push(format!("{id}: {line}"));
                l.world.process_query(&mut l.server, id, &line);
            }
        }
    }
}

/// Everything random comes from `SEED`.
#[tokio::test]
#[ignore = "compares versions"]
async fn golden_hostile() {
    let (rounds, number) = (setting("ROUNDS", 300), setting("SEED", 0u64));
    seed(number);
    let mut hostile = Hostile::new(number, Default::default()).await;
    let mut trace = Trace::new("golden_hostile");
    let mut lobbies = 1;
    for round in 0..rounds {
        if hostile.connected() < ROLES.len() / 2 {
            hostile = Hostile::new(number + (lobbies << 32), Default::default()).await;
            lobbies += 1;
        } else if round % 100 == 99 {
            hostile.respawn();
        }
        hostile.learn();
        hostile.known.serials.sort_unstable();
        for _ in 0..40 {
            hostile.act();
        }
        let dt = *[1. / 60., 1. / 60., 0.1, 1.].choose(&mut hostile.rng).unwrap();
        let l = &mut hostile.lobby;
        trace.begin(&mut l.server, dt);
        l.world.update(&mut l.server, dt);
        l.server.late_update(&mut l.world);
        trace.end(&mut l.server);
        hostile.sent.clear();
    }
    eprintln!("{lobbies} lobbies, {} bytes", trace.bytes);
}
