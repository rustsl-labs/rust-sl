//! Clients that send whatever they like. A panic ends the process in a release build, so nothing
//! a client or an admin sends may cause one. `ROUNDS` and `SEED` widen the search.
use crate::{
    inventory::ItemType,
    permissions,
    roles::{PlayerRoleManager, RoleTypeId as Role},
    test_support::Lobby,
    Game,
};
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
    /// Whether some of what was sent is only for admins.
    admins: bool,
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
        let mut this = Self { sent: Vec::new(), lobby, rng, known, messages, commands: commands(), admins: false };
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
        let what = self.rng.gen_range(0..15);
        self.admins = true;
        self.act_as(what);
    }
    /// The same without what admins and the owner of the server do.
    fn act_as_player(&mut self) {
        let what = self.rng.gen_range(0..12);
        self.act_as(what);
    }
    fn act_as(&mut self, what: u32) {
        let Self { sent, lobby: l, rng, known, messages, commands, .. } = self;
        let id = *l.players.choose(rng).unwrap();
        let Some(conn) = l.world.sessions.get(&id).map(|s| s.conn) else { return };
        let mut receive = |l: &mut Lobby, message: u16, body: &[u8]| {
            // An error disconnects the client.
            sent.push(format!("{id}: {message} {body:?}"));
            let _ = l.world.on_message(&mut l.server, conn, message, &mut NetworkReader::new(body));
        };
        match what {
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

    fn frame(&mut self) {
        let l = &mut self.lobby;
        // Long frames bring the timers forward.
        let dt = *[1. / 60., 1. / 60., 0.1, 1.].choose(&mut self.rng).unwrap();
        l.server.begin_frame();
        l.world.update(&mut l.server, dt);
        l.server.late_update(&mut l.world);
        for id in l.players.clone() {
            if let Some(conn) = l.world.sessions.get(&id).map(|s| s.conn) {
                while l.server.pop_outgoing(conn, sl_core::RELIABLE).is_some() {}
            }
        }
        for (id, identity) in l.server.spawned() {
            assert!(identity.position.iter().all(|v| v.is_finite()), "{id}, a {}, left the world", identity.asset_id);
        }
        self.sound();
        self.sent.clear();
    }
}
impl Hostile {
    /// What has to be true after every frame, whatever anybody sent.
    fn sound(&self) {
        let world = &self.lobby.world;
        let mut owners = crate::HashMap::<u16, String>::default();
        let mut own = |serial: u16, owner: String| {
            if let Some(other) = owners.insert(serial, owner.clone()) {
                panic!("item {serial} belongs to {other} and to {owner}");
            }
        };
        for (id, inventory) in &world.inventory.users {
            let count = inventory.items.len();
            assert!(count <= crate::inventory::MAX_SLOTS, "{id} carries {count} items");
            for (serial, item) in inventory.items.iter() {
                own(serial, format!("player {id} as {:?}", item.kind));
            }
        }
        for &id in world.sessions.keys() {
            let held = world.held_serial(id);
            assert!(held == 0 || world.inventory(id).is_some_and(|i| i.items.get(held).is_some()), "{id} holds {held}, which is not in the inventory");
            let Some(stats) = world.stats(id) else { continue };
            use crate::stats::StatId;
            for stat in [StatId::Health, StatId::Ahp, StatId::Stamina, StatId::HumeShield, StatId::Vigor] {
                let value = stats.cur(stat);
                assert!(value.is_finite() && value >= -0.001, "{id} has {value} of {stat:?}");
                // Admins can give as much as they like.
                assert!(self.admins || value <= 20_000., "{id} has {value} of {stat:?}");
            }
            if let Some(by) = world.disarmed_by(id) {
                assert!(world.sessions.contains_key(&by) || Some(by) == world.host || by == 0, "{id} is cuffed by {by}, who is gone");
            }
        }
        for net in world.inventory.pickups.bodies.keys() {
            let Some(pickup) = world.get::<crate::inventory::pickups::Pickup>(*net, 0) else { continue };
            // Ammo and plain decoration have no serial.
            if pickup.info.serial != 0 && self.lobby.server.identity(*net).is_some() {
                own(pickup.info.serial, format!("pickup {net} as {:?}", pickup.info.kind));
            }
        }
    }
}
impl Drop for Hostile {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("sent in the last frame:\n{}", self.sent.join("\n"));
        }
    }
}

#[tokio::test]
async fn nothing_a_client_sends_ends_the_process() {
    let setting = |name: &str, default| std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(default);
    let (rounds, seed) = (setting("ROUNDS", 300), setting("SEED", 0));
    let mut hostile = Hostile::new(seed, Default::default()).await;
    let mut lobbies = 1;
    for round in 0..rounds {
        // Kicks and round restarts empty the server.
        if hostile.connected() < ROLES.len() / 2 {
            hostile = Hostile::new(seed + (lobbies << 32), Default::default()).await;
            lobbies += 1;
        } else if round % 100 == 99 {
            hostile.respawn();
        }
        hostile.learn();
        for _ in 0..40 {
            hostile.act();
        }
        hostile.frame();
    }
    eprintln!("{lobbies} lobbies");
}

#[tokio::test]
async fn players_cannot_make_what_should_not_exist() {
    let setting = |name: &str, default| std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(default);
    let (rounds, seed) = (setting("ROUNDS", 200), setting("SEED", 0));
    let mut hostile = Hostile::new(seed ^ 0x5ca1ab1e, Default::default()).await;
    for round in 0..rounds {
        if hostile.connected() < ROLES.len() / 2 {
            hostile = Hostile::new((seed ^ 0x5ca1ab1e) + ((round + 1) << 32), Default::default()).await;
        } else if round % 40 == 39 {
            hostile.respawn();
        }
        hostile.learn();
        for _ in 0..60 {
            hostile.act_as_player();
        }
        hostile.frame();
    }
}

/// Players who do everything at once with their items, next to each other: using, throwing, dropping, picking up, reloading, cuffing
/// and dying at the worst moments.
struct Jugglers {
    l: Lobby,
    rng: StdRng,
    log: Vec<String>,
}
impl Jugglers {
    const ITEMS: [ItemType; 30] = {
        use ItemType::*;
        [
            GrenadeHE, GrenadeFlash, SCP018, SCP2176, Medkit, Painkillers, Adrenaline, SCP500, SCP207, AntiSCP207, SCP268, SCP1576, SCP1344,
            SCP244a, SCP244b, SCP1853, GunCOM15, GunCOM18, GunE11SR, GunShotgun, GunRevolver, GunCrossvec, GunLogicer, GunCom45, MicroHID,
            Jailbird, Radio, Coin, KeycardO5, ArmorHeavy,
        ]
    };
    async fn new(seed: u64) -> Self {
        let mut l = Lobby::new(4, sl_config::GameConfig { friendly_fire: true, map_seed: 7, ..Default::default() }).await;
        l.world.spawn_host(&mut l.server);
        for id in l.players.clone() {
            let conn = l.conn(id);
            l.server.connection_mut(conn).unwrap().is_ready = true;
        }
        l.world.force_round_start(&mut l.server);
        l.world.round.round_lock = true;
        let mut this = Self { l, rng: StdRng::seed_from_u64(seed), log: Vec::new() };
        // Everything the round itself puts somewhere comes first.
        this.l.world.place_spawnables(&mut this.l.server);
        for _ in 0..200 {
            this.frame();
        }
        for i in 0..4 {
            this.equip(i);
        }
        this
    }
    fn equip(&mut self, i: usize) {
        let id = self.l.players[i];
        if self.l.world.inventory.pickups.bodies.len() > 500 {
            self.l.world.console_command(&mut self.l.server, "/cleanup items");
            self.log.push("the floor is cleaned".into());
        }
        let role = [Role::NtfCaptain, Role::ChaosRepressor, Role::Scientist, Role::ClassD][i];
        let (_, point) = self.l.world.layout.spawn(Role::NtfCaptain).unwrap();
        self.l.world.server_set_role(&mut self.l.server, id, PlayerRoleManager { role, point, ..Default::default() });
        for _ in 0..8 {
            let kind = *Self::ITEMS.choose(&mut self.rng).unwrap();
            self.l.world.server_add_item(&mut self.l.server, id, kind);
        }
        self.log.push(format!("{id} gets a new life"));
    }
    /// All items by their serials, with who has them, and how much ammo there is.
    fn wealth(&self) -> (std::collections::BTreeMap<u16, String>, i64) {
        let world = &self.l.world;
        let mut owners = std::collections::BTreeMap::new();
        let mut ammo = 0i64;
        let mut one = |serial: u16, what: String| {
            if let Some(other) = owners.insert(serial, what.clone()) {
                panic!("{serial} is there twice: {other} and {what}");
            }
            let (stored, chambered) = world.firearm_rounds(serial).unwrap_or_default();
            i64::from(stored + chambered)
        };
        for (id, user) in &world.inventory.users {
            for (serial, item) in user.items.iter() {
                ammo += one(serial, format!("{:?} of {id}", item.kind));
            }
            ammo += user.ammo.iter().map(|a| i64::from(a.1)).sum::<i64>();
        }
        for (&net, body) in world.inventory.pickups.bodies.iter() {
            let Some(pickup) = world.get::<crate::inventory::pickups::Pickup>(net, 0) else { continue };
            // Something thrown is still in the hand until the animation is over.
            let thrown = pickup.info.flags & crate::inventory::pickups::Info::LOCKED != 0
                && body.previous_owner.and_then(|id| world.inventory(id)).is_some_and(|i| i.items.get(pickup.info.serial).is_some());
            match pickup.extra {
                crate::inventory::pickups::Extra::Ammo(count) => ammo += i64::from(count),
                // SCP-244 leaves its fog behind.
                _ if thrown || world.scp244_model_destroyed(net) => {}
                _ if pickup.info.serial != 0 => ammo += one(pickup.info.serial, format!("pickup {net} {:?} {:?}", pickup.info, body.previous_owner)),
                _ => {}
            }
        }
        (owners, ammo)
    }
    fn step(&mut self) {
        let Self { l, rng, log } = self;
        let i = rng.gen_range(0..4);
        let id = l.players[i];
        let conn = l.world.sessions[&id].conn;
        let items: Vec<(u16, ItemType)> = l.world.inventory(id).map(|v| v.items.iter().map(|(s, item)| (s, item.kind)).collect()).unwrap_or_default();
        // Mostly the item in the hand, sometimes another one or one that is gone.
        let held = l.world.held_serial(id);
        let serial = match rng.gen_range(0..10) {
            0..=5 if held != 0 => held,
            9 => rng.gen_range(1..60),
            _ => items.choose(rng).map_or(0, |i| i.0),
        };
        let kind = items.iter().find(|i| i.0 == serial).map_or(ItemType::Coin, |i| i.1);
        let commands = commands();
        let message = |l: &mut Lobby, id: u16, body: &[u8]| {
            let _ = l.world.on_message(&mut l.server, conn, id, &mut NetworkReader::new(body));
        };
        let what = rng.gen_range(0..18);
        log.push(format!("{id} does {what} with {serial} ({kind:?}), holding {held}"));
        match what {
            0..=2 => {
                let next = if rng.gen_bool(0.2) { 0 } else { items.choose(rng).map_or(0, |i| i.0) };
                l.world.on_command(&mut l.server, conn, id, commands[6].0, commands[6].1, &next.to_le_bytes());
            }
            3 | 4 => {
                let [a, b] = serial.to_le_bytes();
                message(l, message_id("InventorySystem.Items.Usables.StatusMessage"), &[u8::from(rng.gen_bool(0.2)), a, b]);
            }
            5..=7 => {
                let request = rng.gen_range(0..4);
                let mut body = serial.to_le_bytes().to_vec();
                body.push(request);
                if matches!(request, 1 | 2) {
                    body.extend([0, 0, 0, 127, 0]);
                    body.extend([0; 12]);
                }
                message(l, message_id("InventorySystem.Items.ThrowableProjectiles.ThrowableNetworkHandler+ThrowableItemRequestMessage"), &body);
            }
            8 | 9 => {
                let [a, b] = serial.to_le_bytes();
                l.world.on_command(&mut l.server, conn, id, commands[8].0, commands[8].1, &[a, b, u8::from(rng.gen_bool(0.5))]);
            }
            10 => {
                let kinds = [ItemType::Ammo9x19, ItemType::Ammo556x45, ItemType::Ammo762x39, ItemType::Ammo12gauge, ItemType::Ammo44cal];
                let amount = [0u16, 1, 7, 60, 9999].choose(rng).unwrap().to_le_bytes();
                l.world.on_command(&mut l.server, conn, id, commands[9].0, commands[9].1, &[*kinds.choose(rng).unwrap() as u8, amount[0], amount[1]]);
            }
            11 | 12 => {
                let nets: Vec<u32> = l.world.inventory.pickups.bodies.keys().copied().collect();
                let Some(&net) = nets.choose(rng) else { return };
                // Players can walk to it.
                if let Some(at) = l.server.identity(net).map(|p| p.position) {
                    l.server.identity_mut(id).unwrap().position = at;
                }
                let now = l.server.local_time();
                let mut body = vec![rng.gen()];
                body.extend(net.to_le_bytes());
                body.extend(now.to_le_bytes());
                body.extend((now + 0.1).to_le_bytes());
                message(l, message_id("InventorySystem.Searching.SearchRequest"), &body);
            }
            13 | 14 => {
                // Modules of a gun: triggers, reloading, unloading, inspecting.
                for _ in 0..rng.gen_range(1..4) {
                    let mut body = serial.to_le_bytes().to_vec();
                    let payload: Vec<u8> = (0..rng.gen_range(1..4)).map(|_| rng.gen_range(0..12)).collect();
                    body.extend([kind as u8, payload.len() as u8]);
                    body.extend(payload);
                    message(l, message_id(crate::inventory::AUTOSYNC), &body);
                }
            }
            15 => {
                let target = l.world.player_id(l.players[rng.gen_range(0..4)]).unwrap();
                let mut body = target.to_le_bytes().to_vec();
                body.push(rng.gen_range(0..2));
                message(l, message_id("InventorySystem.Disarming.DisarmMessage"), &body);
            }
            16 => {
                let [a, b] = serial.to_le_bytes();
                message(l, message_id("InventorySystem.Items.Usables.Scp330.SelectScp330Message"), &[a, b, 0, u8::from(rng.gen_bool(0.5))]);
            }
            _ => {
                let body = soup(rng, &Known { nets: vec![id], serials: vec![serial], players: 4 }, 4);
                let id = *crate::incoming::handlers().choose(rng).map(|(id, _)| id).unwrap();
                message(l, id, &body);
            }
        }
    }
    fn frame(&mut self) {
        let dt = *[1. / 60., 1. / 60., 0.1, 0.4, 1.5].choose(&mut self.rng).unwrap();
        self.log.push(format!("{dt} s pass, it is {:.1}, {} pickups", self.l.server.local_time(), self.l.world.inventory.pickups.bodies.len()));
        self.l.server.begin_frame();
        self.l.world.update(&mut self.l.server, dt);
        self.l.server.late_update(&mut self.l.world);
        self.l.drain();
    }
}
impl Drop for Jugglers {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let from = self.log.len().saturating_sub(40);
            eprintln!("{}", self.log[from..].join("\n"));
        }
    }
}

#[tokio::test]
async fn items_and_ammo_only_change_hands() {
    let setting = |name: &str, default| std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(default);
    let (rounds, seed) = (setting("ROUNDS", 1500), setting("SEED", 0));
    let mut j = Jugglers::new(seed).await;
    let mut before = j.wealth();
    let lives = |j: &Jugglers| j.l.players.iter().map(|&id| j.l.world.current_role(id).map(|r| r.life)).collect::<Vec<_>>();
    let mut living = lives(&j);
    let mut check = |j: &Jugglers| {
        let now = j.wealth();
        // Whoever escapes gets new things, too.
        let new_life = std::mem::replace(&mut living, lives(j)) != living;
        let made: Vec<_> = now.0.iter().filter(|(serial, _)| !new_life && !before.0.contains_key(serial)).take(12).collect();
        // Behind doors that nobody opened yet are more.
        let new_life = new_life || !made.is_empty() && made.iter().all(|m| m.1.ends_with(" None"));
        let made = if new_life { Vec::new() } else { made };
        assert!(made.is_empty(), "out of nothing, with {} instead of {} ammo: {made:#?}", now.1, before.1);
        assert!(new_life || now.1 <= before.1, "{} ammo became {}", before.1, now.1);
        before = now;
    };
    for round in 0..rounds {
        j.step();
        check(&j);
        if j.rng.gen_bool(0.3) {
            j.frame();
            check(&j);
        }
        for i in 0..4 {
            let id = j.l.players[i];
            if round % 400 == i as u64 * 100 || !j.l.world.current_role(id).is_some_and(|r| r.role.is_human()) {
                j.equip(i);
                check(&j);
            }
        }
    }
}

/// How long the server is busy with what a single client can send, by kind: what takes long could stop everybody else.
/// Run it with `--release --ignored --nocapture`.
#[tokio::test]
#[ignore = "measures"]
async fn cost_of_messages() {
    let setting = |name: &str, default| std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(default);
    let (rounds, seed) = (setting("ROUNDS", 400), setting("SEED", 0));
    let mut hostile = Hostile::new(seed, Default::default()).await;
    let mut costs: std::collections::BTreeMap<String, Vec<u64>> = Default::default();
    let mut slowest: std::collections::HashMap<String, (u64, String)> = Default::default();
    // Like the server does before anybody joins.
    crate::prepare();
    for round in 0..rounds {
        if hostile.connected() < ROLES.len() / 2 {
            hostile = Hostile::new(seed + 1000 + round, Default::default()).await;
        } else if round % 50 == 49 {
            hostile.respawn();
        }
        hostile.learn();
        for _ in 0..200 {
            hostile.sent.clear();
            // Whoever asks first in a frame has the moved doors sorted in, which is not the fault of a message.
            hostile.lobby.world.layout.scene.obstructed([0.; 3], [0., 1., 0.], crate::layout::geometry::VISION);
            let start = std::time::Instant::now();
            hostile.act_as_player();
            let took = start.elapsed().as_nanos() as u64;
            // By the first words, without who sent it. Of abilities and items also by the role and the kind.
            let Some(sent) = hostile.sent.first() else { continue };
            let words: Vec<_> = sent.split(' ').skip(1).collect();
            let what = match words[0] {
                "cmd" => words[..3].join(" "),
                id if id.parse() == Ok(message_id("PlayerRoles.Subroutines.SubroutineMessage")) => [&words[..words.len().min(2)], words.get(3..4).unwrap_or_default()].concat().join(" "),
                id if id.parse() == Ok(message_id(crate::inventory::AUTOSYNC)) => [&words[..1], words.get(3..4).unwrap_or_default()].concat().join(" "),
                id if id.parse::<u16>().is_ok() || id.starts_with('.') => id.to_owned(),
                _ => continue,
            };
            let took = took / hostile.sent.len() as u64;
            let slow = slowest.entry(what.clone()).or_default();
            if costs.contains_key(&what) && took > slow.0 {
                *slow = (took, hostile.sent.join(" / "));
            }
            costs.entry(what).or_default().push(took);
        }
        hostile.frame();
    }
    let mut table: Vec<_> = costs.into_iter().map(|(what, mut c)| {
        c.sort_unstable();
        // The first of its kind may have to read a file.
        (c[c.len().saturating_sub(3)], c[c.len() * 99 / 100], c[c.len() / 2], c.len(), what)
    }).collect();
    table.sort_unstable_by(|a, b| b.cmp(a));
    let names: std::collections::HashMap<u16, usize> = crate::incoming::handlers().into_iter().enumerate().map(|(i, (id, _))| (id, i)).collect();
    for (max, late, middle, count, what) in table.iter().take(setting("LINES", 60) as usize) {
        let kind = what.split(' ').next().and_then(|n| n.parse().ok()).and_then(|id| names.get(&id)).map_or(String::new(), |i| format!("[{i}]"));
        println!("{:>9.1} us third {:>8.1} us p99 {:>7.1} us middle {count:>6} x {kind} {what}", *max as f64 / 1e3, *late as f64 / 1e3, *middle as f64 / 1e3);
        if *max > 200_000 {
            println!("          {}", slowest[what].1);
        }
    }
}

/// Which events hostile players bring about, all of them in one of these roles and far away from everything if `apart`.
async fn events_of(roles: &[Role], apart: bool, rounds: u64, seed: u64) -> std::collections::BTreeMap<&'static str, usize> {
    let mut hostile = Hostile::new(seed, Default::default()).await;
    let spy = crate::plugins::tests::Spy::new(&mut hostile.lobby);
    let mut counts = std::collections::BTreeMap::new();
    for round in 0..rounds {
        let l = &mut hostile.lobby;
        l.world.round.round_lock = true;
        for (i, id) in l.players.clone().into_iter().enumerate() {
            let role = roles[i % roles.len()];
            if round % 40 == 0 || l.world.current_role(id).is_none_or(|r| r.role != role) {
                l.set_role(id, role);
                if role.is_alive() {
                    for _ in 0..8 {
                        let kind = std::iter::repeat_with(|| ItemType::from_i32(hostile.rng.gen_range(0..80))).flatten().next().unwrap();
                        l.world.server_add_item(&mut l.server, id, kind);
                    }
                }
            }
            if apart && role.is_alive() {
                l.server.identity_mut(id).unwrap().position = [500. * (i as f32 - 11.), 4000., 0.];
            }
        }
        spy.names();
        hostile.learn();
        for _ in 0..60 {
            hostile.act_as_player();
        }
        // What they did, without what the game does on its own later.
        hostile.lobby.world.run_plugin_jobs(&mut hostile.lobby.server);
        for name in spy.names() {
            *counts.entry(name).or_default() += 1;
        }
        hostile.frame();
    }
    counts
}
/// What reaches across the map or from the dead is a hole. The names are those of the events that plugins see.
#[tokio::test]
async fn nobody_reaches_what_is_far_away() {
    use Role::*;
    // Of their own: what they hold, say or are.
    let own = |name: &str| {
        ["Command", "PlayerJoined", "PlayerBanning", "BanIssuing", "PlayerChangingBadge", "PlayerChangedBadge", "PickupCreated", "PlayerAimed"].iter().any(|n| name.starts_with(n))
            || ["Item", "Radio", "Coin", "Ammo", "Reload", "Weapon", "Voice", "Spectator", "Flashlight", "Setting"].iter().any(|n| name.contains(n))
    };
    let mut found: Vec<_> = events_of(&[Spectator, Filmmaker, None, Destroyed], false, 150, 1).await.into_keys().filter(|n| !own(n)).collect();
    found.extend(events_of(&[ClassD, Scientist, FacilityGuard, NtfCaptain, ChaosRepressor, Tutorial], true, 150, 2).await.into_keys().filter(|n| !own(n)));
    let abilities = ["Scp049UsedCall", "Scp049UsingCall", "Scp049UsedSense", "Scp049UsingSense", "Scp3114Danced", "Scp939PlacingCloud", "Scp939PlacedCloud"];
    let scps = events_of(&[Scp173, Scp106, Scp049, Scp096, Scp0492, Scp939, Scp3114, Scp953, AlphaFlamingo], true, 150, 3).await;
    found.extend(scps.into_keys().filter(|n| !own(n) && !abilities.contains(n)));
    assert!(found.is_empty(), "{found:?}");
}

#[tokio::test]
#[ignore = "for a look"]
async fn what_hostile_players_can_do() {
    use Role::*;
    let rounds = std::env::var("ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(2000);
    println!("dead: {:?}", events_of(&[Spectator, Overwatch, Filmmaker, None, Destroyed], false, rounds, 1).await);
    println!("people apart: {:?}", events_of(&[ClassD, Scientist, FacilityGuard, NtfCaptain, ChaosRepressor, Tutorial], true, rounds, 2).await);
    println!("SCPs apart: {:?}", events_of(&[Scp173, Scp106, Scp049, Scp096, Scp0492, Scp939, Scp3114, Scp953, AlphaFlamingo], true, rounds, 3).await);
    println!("computers: {:?}", events_of(&[Scp079], false, rounds, 4).await);
}

/// Players come, do whatever they like and leave again. Little may stay of them until the next round, which starts with nothing.
#[tokio::test]
async fn players_leave_nothing_behind() {
    let mut hostile = Hostile::new(5, Default::default()).await;
    let mut kept = Vec::new();
    let mut peer = 1000;
    let rounds = std::env::var("ROUNDS").ok().and_then(|n| n.parse().ok()).unwrap_or(60);
    for round in 0..rounds {
        let measured = allocation_counter::measure(|| {
            hostile.learn();
            for _ in 0..200 {
                hostile.act_as_player();
            }
            hostile.frame();
            let l = &mut hostile.lobby;
            for id in std::mem::take(&mut l.players) {
                if let Some(conn) = l.world.sessions.get(&id).map(|s| s.conn) {
                    l.server.on_transport_disconnected(conn - 1, &mut Leaving(&mut l.world));
                }
            }
            for net in l.world.inventory.pickups.bodies.keys().copied().collect::<Vec<_>>() {
                l.world.destroy_pickup(&mut l.server, net);
            }
            for _ in 0..ROLES.len() {
                peer += 1;
                l.server.on_transport_connected(peer, "127.0.0.1:2222".parse().unwrap(), &mut Leaving(&mut l.world));
                l.world.on_add_player(&mut l.server, peer + 1);
                let id = l.server.connection(peer + 1).unwrap().identity.unwrap();
                l.server.connection_mut(peer + 1).unwrap().is_ready = true;
                l.players.push(id);
            }
            hostile.respawn();
            hostile.frame();
        });
        if round >= 20 {
            kept.push(measured.bytes_current);
        }
    }
    // For a heap profiler, which then sees what is left.
    if std::env::var_os("HOLD").is_some() {
        std::mem::forget(hostile);
        std::process::exit(0);
    }
    let each = kept.iter().sum::<i64>() / kept.len() as i64;
    println!("{each} bytes stay of {} players, {kept:?}", ROLES.len());
    let objects = hostile.lobby.server.spawned().len();
    assert!(each < 512 * 1024 && objects < 1000, "{each} bytes stay of {} players and {objects} objects: {kept:?}", ROLES.len());
}
/// The part of the server that tells the game who came and left.
struct Leaving<'a>(&'a mut crate::World);
impl sl_core::EntityStore for Leaving<'_> {
    fn on_spawned(&mut self, identity: &sl_core::Identity) {
        self.0.on_spawned(identity)
    }
    fn has_changes(&self, n: u32, c: usize) -> bool {
        self.0.has_changes(n, c)
    }
    fn serialize(&mut self, n: u32, c: usize, w: &mut sl_mirror::NetworkWriter, initial: bool) -> sl_mirror::Result<()> {
        self.0.serialize(n, c, w, initial)
    }
    fn clear_changes(&mut self, n: u32, c: usize) {
        self.0.clear_changes(n, c)
    }
    fn deserialize_client(&mut self, n: u32, c: usize, r: &mut NetworkReader<'_>) -> sl_mirror::Result<()> {
        self.0.deserialize_client(n, c, r)
    }
    fn mark_dirty(&mut self, n: u32, c: usize) {
        self.0.mark_dirty(n, c)
    }
    fn on_destroyed(&mut self, n: u32) {
        self.0.on_destroyed(n)
    }
}
impl sl_core::App for Leaving<'_> {
    fn on_disconnected(&mut self, srv: &mut sl_core::Server, conn: &mut sl_core::Connection) {
        self.0.on_leaving(srv, conn, false);
        srv.destroy_player_for(conn, self);
    }
}
