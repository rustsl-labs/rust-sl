//! KeycardDetailSynchronizer. The first item or pickup for a serial owns its
//! details for the round, including after it is dropped or changes hands.
//!
//! KeycardItem's commands and RPCs: inspecting, and the Chaos card's snake.
use crate::HashMap;
use super::{firearms::autosync, snake::Snakes, AddReason, ItemType, World};
use crate::{
    layout::doors::permissions::{keycard_levels, Callback, Requester},
    state::{NicknameSync, PlayerAuthenticationManager},
};
use rand::seq::SliceRandom;
use serde::Deserialize;
use sl_core::{ConnId, Server, RELIABLE};
use sl_mirror::{message_id, NetworkReader, NetworkWriter};
use sl_plugin::api::{self, Player};
use std::{
    collections::BTreeMap,
    sync::OnceLock,
};

const MESSAGE: &str = "InventorySystem.Items.Keycards.KeycardDetailSynchronizer+DetailsSyncMsg";

/// KeycardItem.MsgType.
mod msg {
    pub const CUSTOM: u8 = 0;
    pub const USED: u8 = 1;
    pub const INSPECT: u8 = 2;
    pub const FULL_RESYNC: u8 = 3;
}
/// ChaosKeycardItem.ChaosMsgType.
mod chaos {
    pub const SNAKE_SYNC: u8 = 0;
    pub const FULL_SYNC: u8 = 1;
    pub const MOVEMENT: u8 = 2;
    pub const USE_DETAILS: u8 = 3;
}

/// KeycardItem and its subclasses.
pub(crate) fn is_keycard(kind: ItemType) -> bool {
    super::template(kind).is_some_and(|t| t.cls.ends_with("KeycardItem"))
}
/// KeycardItem._allowInspect: every prefab but the surface pass.
fn allow_inspect(kind: ItemType) -> bool {
    kind != ItemType::SurfaceAccessPass
}

#[derive(Deserialize)]
struct Assets {
    cards: HashMap<i32, Card>,
    words: HashMap<u32, Vec<String>>,
}
#[derive(Deserialize)]
struct Card {
    custom: bool,
    details: Vec<Detail>,
}
#[derive(Deserialize)]
#[serde(tag = "kind")]
enum Detail {
    Nametag {
        people: u32,
        machine: u32,
        fallback: Option<u32>,
        roles: Vec<(Vec<i32>, Option<u32>)>,
    },
    SerialNumber {
        length: u32,
        suffix: u32,
    },
    CustomItemName,
    CustomLabel,
    CustomPerms,
    CustomRank {
        count: u32,
    },
    CustomSerialNumber,
    CustomTint,
    CustomWear,
    PredefinedRank,
    PredefinedPerms,
    PredefinedTint,
    PredefinedWear,
    TranslatedLabel,
}
pub(super) fn prepare() {
    assets();
}
fn assets() -> &'static Assets {
    static DATA: OnceLock<Assets> = OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(include_str!("../../../../data/keycards.json")).unwrap()
    })
}

#[derive(Default)]
pub(super) struct Database {
    messages: Vec<Vec<u8>>,
    permissions: HashMap<u16, u16>,
    duplicates: HashMap<u64, u32>,
    words: HashMap<u32, (Vec<usize>, usize)>,
    custom: Custom,
    /// KeycardItem.StartInspectTimes, kept by the host client of the server.
    inspecting: BTreeMap<u16, f64>,
    /// ChaosKeycardItem.SnakeSessions.
    pub(super) snakes: Snakes,
}
#[derive(Default, Clone)]
struct Custom {
    name: Option<String>,
    label: Option<String>,
    holder: Option<String>,
    serial: Option<String>,
    label_color: [u8; 4],
    tint: [u8; 4],
    perms: u16,
    color: Option<[u8; 4]>,
    rank: u32,
    wear: u8,
}

fn number(user: &str, synced: &str, length: u32) -> u64 {
    match user {
        "jamie@northwood" => 1,
        "hubert@northwood" => 77_777_777_777_777_777,
        _ => {
            synced.encode_utf16().fold(1128889u64, |n, c| {
                let c = i32::from(c);
                n.wrapping_mul(571).wrapping_add(c.wrapping_mul(c) as u64)
            }) % 10u64.pow(length)
        }
    }
}

impl Database {
    fn word(&mut self, id: u32) -> &'static str {
        let words = &assets().words[&id];
        let (order, next) = self.words.entry(id).or_insert_with(|| {
            let mut order: Vec<_> = (0..words.len()).collect();
            order.shuffle(&mut crate::chance::Chance);
            (order, 0)
        });
        let word = &words[order[*next]];
        *next = (*next + 1) % order.len();
        word
    }
}

impl World {
    pub(crate) fn custom_permissions(&self, serial: u16) -> u16 {
        self.inventory
            .cards
            .permissions
            .get(&serial)
            .copied()
            .unwrap_or(0)
    }
    pub(crate) fn send_keycards(&self, srv: &mut Server, c: ConnId) {
        for msg in &self.inventory.cards.messages {
            srv.send_bytes(c, msg, RELIABLE);
        }
    }

    /// KeycardItem.ServerOnNewPlayerConnected and the Chaos override. Every
    /// card template sends the same inspections, so one of them is enough.
    pub(crate) fn send_inspections(&self, srv: &mut Server, c: ConnId) {
        let cards = &self.inventory.cards;
        if !cards.inspecting.is_empty() {
            let mut w = NetworkWriter::new();
            for (&serial, &time) in &cards.inspecting {
                w.write_u16(serial);
                w.write_f64(time);
            }
            let message = autosync(0, ItemType::KeycardJanitor, msg::FULL_RESYNC, w.as_slice());
            srv.send_bytes(c, message.as_slice(), RELIABLE);
        }
        let mut payload = vec![chaos::FULL_SYNC];
        payload.extend(cards.snakes.full_sync());
        let message = autosync(0, ItemType::KeycardChaosInsurgency, msg::CUSTOM, &payload);
        srv.send_bytes(c, message.as_slice(), RELIABLE);
    }

    /// KeycardItem.WriteInspect to everyone, and what the host's
    /// ClientProcessRpcTemplate makes of it.
    pub(super) fn keycard_inspect(&mut self, srv: &mut Server, serial: u16, kind: ItemType, state: bool) {
        let inspecting = &mut self.inventory.cards.inspecting;
        if state && allow_inspect(kind) {
            inspecting.insert(serial, srv.local_time());
        } else {
            inspecting.remove(&serial);
        }
        self.send_to_ready(srv, autosync(serial, kind, msg::INSPECT, &[state.into()]).as_slice());
    }

    /// Asks the plugins if a player may look at an item, and tells them.
    pub(super) fn may_inspect(&mut self, srv: &mut Server, id: u32, serial: u16) -> bool {
        let (player, item) = (Player(id), api::Item(serial.into()));
        let allowed = allowed!(self, srv, PlayerInspectingItem { player, item });
        if allowed {
            tell!(self, srv, PlayerInspectedItem { player, item });
        }
        allowed
    }

    /// KeycardItem.ServerProcessCmd.
    pub(super) fn keycard_command(&mut self, srv: &mut Server, id: u32, serial: u16, kind: ItemType, payload: &[u8]) {
        match *payload {
            [msg::CUSTOM, ref custom @ ..] if kind == ItemType::KeycardChaosInsurgency => {
                self.chaos_command(srv, serial, custom);
            }
            [msg::INSPECT, state, ..]
                if state == 0
                    || (!self.inventory.cards.inspecting.contains_key(&serial) && self.may_inspect(srv, id, serial)) =>
            {
                self.keycard_inspect(srv, serial, kind, state != 0);
            }
            _ => {}
        }
    }

    /// ChaosKeycardItem.ServerProcessCustomCmd.
    fn chaos_command(&mut self, srv: &mut Server, serial: u16, payload: &[u8]) {
        match *payload {
            [chaos::SNAKE_SYNC, ref message @ ..] => {
                let Some(relayed) = self.inventory.cards.snakes.process(serial, &mut NetworkReader::new(message)) else {
                    return;
                };
                let mut data = vec![chaos::SNAKE_SYNC];
                data.extend(relayed);
                self.send_to_ready(srv, autosync(serial, ItemType::KeycardChaosInsurgency, msg::CUSTOM, &data).as_slice());
            }
            [chaos::MOVEMENT, x, y, ..] => {
                let data = [chaos::MOVEMENT, x, y];
                self.send_to_ready(srv, autosync(serial, ItemType::KeycardChaosInsurgency, msg::CUSTOM, &data).as_slice());
            }
            _ => {}
        }
    }

    /// KeycardItem.OnUsed and its overrides.
    pub(crate) fn permission_used(&mut self, srv: &mut Server, callback: Callback, success: bool, requester: &Requester) {
        let Some((kind, serial)) = callback else {
            return;
        };
        self.animation_cue(crate::movement::bodies::Cue::Keycard(serial));
        self.inventory.cards.inspecting.remove(&serial);
        self.send_to_ready(srv, autosync(serial, kind, msg::USED, &[success.into()]).as_slice());
        if kind == ItemType::KeycardChaosInsurgency {
            let mut w = NetworkWriter::new();
            w.write_u8(chaos::USE_DETAILS);
            w.write_u16(requester.required);
            w.write_string(Some(&requester.signature)).unwrap();
            self.send_to_ready(srv, autosync(serial, kind, msg::CUSTOM, w.as_slice()).as_slice());
        }
        if success && kind == ItemType::SurfaceAccessPass {
            self.single_use_card_used(serial);
        }
    }
    pub(super) fn process_card(
        &mut self,
        srv: &mut Server,
        kind: ItemType,
        serial: u16,
        owner: Option<u32>,
        position: Option<[f32; 3]>,
    ) {
        use Detail::*;
        let Some(card) = assets().cards.get(&(kind as i32)) else {
            return;
        };
        if self.inventory.cards.permissions.contains_key(&serial) {
            return;
        }
        let mut payload = NetworkWriter::new();
        let custom = self.inventory.cards.custom.clone();
        for detail in &card.details {
            match detail {
                Nametag {
                    people,
                    machine,
                    fallback,
                    roles,
                } => {
                    if card.custom
                        && (owner.is_some()
                            || custom.holder.as_ref().is_some_and(|s| !s.is_empty()))
                    {
                        payload.write_string(custom.holder.as_deref()).unwrap();
                        continue;
                    }
                    if position
                        .and_then(|p| self.layout.room_at(p))
                        .is_some_and(|i| {
                            Some(self.layout.room_info(i).1) == self.layout.room_position(10)
                        })
                    {
                        payload
                            .write_string(Some(self.inventory.cards.word(*machine)))
                            .unwrap();
                        continue;
                    }
                    let role = owner
                        .and_then(|n| self.current_role(n))
                        .map_or(-1, |r| r.role as i32);
                    let name = if let Some(n) = owner {
                        self.get::<NicknameSync>(n, 3).map(|s| s.shown()).unwrap_or_default()
                    } else {
                        self.inventory.cards.word(*people).to_owned()
                    };
                    let prefix = roles
                        .iter()
                        .find(|(r, _)| r.contains(&role))
                        .map_or(*fallback, |r| r.1);
                    if let Some(id) = prefix {
                        let prefix = assets().words[&id].choose(&mut crate::chance::Chance).unwrap();
                        payload
                            .write_string(Some(&format!("{prefix} {name}")))
                            .unwrap();
                    } else {
                        payload.write_string(Some(&name)).unwrap();
                    }
                }
                SerialNumber { length, suffix } => {
                    let value = if let Some(n) = owner {
                        let user = self
                            .sessions
                            .get(&n)
                            .and_then(|s| s.user.as_deref())
                            .unwrap_or_default();
                        let synced = self
                            .get::<PlayerAuthenticationManager>(n, 7)
                            .and_then(|s| s.user_id.0.as_deref())
                            .unwrap_or_default();
                        number(user, synced, *length)
                    } else {
                        (crate::chance::random::<f64>() * 18446744073709551616.) as u64
                    };
                    let count = self.inventory.cards.duplicates.entry(value).or_default();
                    payload.write_u64(value);
                    payload.write_u8((*count % 10u32.pow(*suffix)) as u8);
                    *count += 1;
                }
                CustomItemName => payload.write_string(custom.name.as_deref()).unwrap(),
                CustomSerialNumber => payload.write_string(custom.serial.as_deref()).unwrap(),
                CustomPerms => {
                    payload.write_u16(custom.perms);
                    payload.write_bool(custom.color.is_some());
                    if let Some(color) = custom.color {
                        payload.write_bytes(&color);
                    }
                }
                CustomRank { count } => payload.write_u8((custom.rank % count) as u8),
                CustomTint => payload.write_bytes(&custom.tint),
                CustomWear => payload.write_u8(custom.wear),
                CustomLabel => {
                    payload.write_string(custom.label.as_deref()).unwrap();
                    payload.write_bytes(&custom.label_color);
                }
                PredefinedRank | PredefinedPerms | PredefinedTint | PredefinedWear
                | TranslatedLabel => {}
            }
        }
        let mut w = NetworkWriter::new();
        w.write_u16(const { message_id(MESSAGE) });
        w.write_u16(serial);
        w.write_array_segment(payload.as_slice()).unwrap();
        self.inventory
            .cards
            .permissions
            .insert(serial, if card.custom { custom.perms } else { 0 });
        self.inventory.cards.messages.push(w.as_slice().to_vec());
        for c in srv.connections().map(|c| c.id).collect::<Vec<_>>() {
            srv.send_bytes(c, w.as_slice(), RELIABLE);
        }
    }

    pub(crate) fn custom_keycard(
        &mut self,
        srv: &mut Server,
        targets: &[u32],
        args: &[String],
    ) -> Result<usize, String> {
        let kinds = || {
            ItemType::ALL
                .iter()
                .copied()
                .filter(|k| assets().cards.get(&(*k as i32)).is_some_and(|c| c.custom))
        };
        let kind = kinds()
            .find(|k| {
                args.first().is_some_and(|s| {
                    format!("{k:?}").eq_ignore_ascii_case(s) || s.parse::<i32>() == Ok(*k as i32)
                })
            })
            .ok_or_else(|| {
                format!(
                    "Please choose one of the following options as your second argument: {}.",
                    kinds()
                        .map(|k| format!("{k:?}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                )
            })?;
        let card = &assets().cards[&(kind as i32)];
        let usage: Vec<_> = card.details.iter().flat_map(Detail::arguments).collect();
        if args.len() <= usage.len() {
            return Err(format!(
                "{kind:?} requires: \n- {}",
                usage.into_iter().copied().collect::<Vec<_>>().join("\n- ")
            ));
        }
        let mut args = args[1..].iter().map(String::as_str);
        let mut custom = self.inventory.cards.custom.clone();
        for detail in &card.details {
            use Detail::*;
            let mut next = || args.next().unwrap();
            let label = |text: &str| {
                Some(String::from_utf16_lossy(
                    &text
                        .replace('_', " ")
                        .encode_utf16()
                        .take(100)
                        .collect::<Vec<_>>(),
                ))
            };
            let parse = |s: &str| s.parse::<i32>().map_err(|_| format!("Invalid number: {s}"));
            match detail {
                CustomItemName => custom.name = label(next()),
                Nametag { .. } => custom.holder = label(next()),
                CustomLabel => {
                    custom.label = label(next());
                    custom.label_color = color(next()).unwrap_or([255; 4]);
                }
                CustomPerms => {
                    custom.perms = keycard_levels(parse(next())?, parse(next())?, parse(next())?);
                    custom.color = color(next());
                }
                CustomSerialNumber => {
                    let serial = next();
                    if serial.len() > 800 {
                        return Err("Serial number too long.".into());
                    }
                    custom.serial = Some(serial.into());
                }
                CustomTint => custom.tint = color(next()).unwrap_or([255; 4]),
                CustomRank { .. } => custom.rank = parse(next())?.unsigned_abs(),
                CustomWear => custom.wear = next().parse().map_err(|_| "Invalid wear level.")?,
                _ => {}
            }
        }
        self.inventory.cards.custom = custom;
        let failures = targets
            .iter()
            .filter(|&&id| {
                self.server_add_item_reason(srv, id, kind, AddReason::AdminCommand, 0)
                    .is_none()
            })
            .count();
        if failures != 0 {
            return Err(format!("Failed to execute the command! Failures: {failures}\nLast error log:\nCould not add {kind:?}. Inventory is full or the item is not defined."));
        }
        Ok(targets.len())
    }
}

impl Detail {
    fn arguments(&self) -> &'static [&'static str] {
        use Detail::*;
        match self {
            CustomItemName => &["Inventory item name (use '_' instead of spaces)"],
            CustomPerms => &[
                "Containment level (0-3)",
                "Armory level (0-3)",
                "Admin level (0-3)",
                "Permission color (hex, name, or 'default')",
            ],
            CustomTint => &["Primary tint color (hex or name)"],
            CustomLabel => &[
                "Label (use '_' instead of spaces)",
                "Label text color (hex or name)",
            ],
            Nametag { .. } => &["Card holder name (use '_' instead of spaces)"],
            CustomSerialNumber => &["Serial number"],
            CustomRank { .. } => &["Rank detail option (index)"],
            CustomWear => &["Wear level (index)"],
            _ => &[],
        }
    }
}

fn color(s: &str) -> Option<[u8; 4]> {
    let rgb: u32 = match s {
        "red" => 0xff0000,
        "cyan" | "aqua" => 0x00ffff,
        "blue" => 0x0000ff,
        "darkblue" => 0x00008b,
        "lightblue" => 0xadd8e6,
        "purple" => 0x800080,
        "yellow" => 0xffff00,
        "lime" => 0x00ff00,
        "fuchsia" | "magenta" => 0xff00ff,
        "white" => 0xffffff,
        "silver" => 0xc0c0c0,
        "gray" | "grey" => 0x808080,
        "black" => 0,
        "orange" => 0xffa500,
        "brown" => 0xa52a2a,
        "maroon" => 0x800000,
        "green" => 0x008000,
        "olive" => 0x808000,
        "navy" => 0x000080,
        "teal" => 0x008080,
        _ => {
            let hex = s.strip_prefix('#').unwrap_or(s);
            let mut rgba = [255; 4];
            for (i, byte) in rgba
                .iter_mut()
                .enumerate()
                .take(if hex.len() >= 8 { 4 } else { 3 })
            {
                *byte = u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok()?;
            }
            return Some(rgba);
        }
    };
    Some(((rgb << 8) | 255).to_be_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::AUTOSYNC;
    use crate::{roles::RoleTypeId as Role, state::Text, test_support::Lobby, Game};
    #[tokio::test]
    async fn creation_broadcasts_once_and_join_replays_even_empty_details() {
        let mut l = Lobby::new(2, Default::default()).await;
        let [a, b] = [l.players[0], l.players[1]];
        l.set_role(a, Role::ClassD);
        l.world.edit::<NicknameSync>(a, 3, 8).nick = Text(Some("Ada".into()));
        l.drain();
        let s = l
            .world
            .server_add_item(&mut l.server, a, ItemType::KeycardScientist)
            .unwrap();
        l.world
            .server_add_item(&mut l.server, a, ItemType::KeycardO5)
            .unwrap();
        let messages = l.outgoing(a, MESSAGE);
        assert_eq!(messages, l.outgoing(b, MESSAGE));
        assert_eq!(messages.len(), 2);
        assert_eq!(&messages[0][2..4], &s.to_le_bytes());
        assert_eq!(&messages[0][4..], b"\x09\0\0\0\x08\0Dr. Ada");
        assert_eq!(&messages[1][4..], &[0; 4]);
        l.world.server_drop_item(&mut l.server, a, s).unwrap();
        assert!(l.outgoing(b, MESSAGE).is_empty());
        l.server
            .on_transport_connected(2, "127.0.0.1:2222".parse().unwrap(), &mut l.world);
        l.world.on_add_player(&mut l.server, 3);
        assert_eq!(
            messages,
            crate::movement::tests::outgoing(&mut l.server, 3, MESSAGE)
        );
        l.world.reset_round();
        assert!(l.world.inventory.cards.messages.is_empty());
    }
    #[tokio::test]
    async fn serial_suffix_and_custom_permissions_follow_prefab_order() {
        let mut l = Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.drain();
        for _ in 0..2 {
            l.world
                .server_add_item(&mut l.server, a, ItemType::KeycardMTFPrivate)
                .unwrap();
        }
        let messages = l.outgoing(a, MESSAGE);
        assert_eq!(messages[0].last(), Some(&0));
        assert_eq!(messages[1].last(), Some(&1));
        let args = "KeycardCustomTaskForce Foo_Bar 3 3 3 default #11223344 Doc 123 -5"
            .split_whitespace()
            .map(String::from)
            .collect::<Vec<_>>();
        l.world.custom_keycard(&mut l.server, &[a], &args).unwrap();
        let msg = &l.outgoing(a, MESSAGE)[0];
        assert_eq!(
            &msg[8..],
            b"\x08\0Foo Bar\xff\x03\0\x11\x22\x33\x44\x04\0Doc\x04\x00123\x01"
        );
        assert_eq!(
            l.world
                .custom_permissions(u16::from_le_bytes([msg[2], msg[3]])),
            0x3ff
        );
    }

    /// An AutosyncMessage as the client frames it, through the message handler.
    fn command(l: &mut Lobby, id: u32, serial: u16, kind: ItemType, payload: &[u8]) {
        let message = autosync(serial, kind, payload[0], &payload[1..]);
        let conn = l.conn(id);
        l.world
            .on_message(&mut l.server, conn, message_id(AUTOSYNC), &mut NetworkReader::new(&message.as_slice()[2..]))
            .unwrap();
    }
    /// The payloads of one item's AutosyncRpcs queued for a player.
    fn sent(l: &mut Lobby, id: u32, serial: u16) -> Vec<Vec<u8>> {
        let messages = l.outgoing(id, AUTOSYNC);
        messages.into_iter().filter(|m| m[2..4] == serial.to_le_bytes()).map(|m| m[6..].to_vec()).collect()
    }

    #[tokio::test]
    async fn every_keycard_can_be_inspected_and_stops_when_holstered_or_used() {
        let mut l = Lobby::new(2, Default::default()).await;
        let [a, b] = [l.players[0], l.players[1]];
        l.set_role(a, Role::ClassD);
        for kind in ItemType::ALL.iter().copied().filter(|&k| is_keycard(k)) {
            let serial = l.world.server_add_item(&mut l.server, a, kind).unwrap();
            l.world.cmd_select_item(&mut l.server, a, serial);
            l.drain();
            command(&mut l, a, serial, kind, &[2, 1]);
            assert_eq!(sent(&mut l, a, serial), [[2, 1]], "{kind:?}");
            assert_eq!(sent(&mut l, b, serial), [[2, 1]]);
            // Only the surface pass has _allowInspect off: the client ignores the RPC.
            command(&mut l, a, serial, kind, &[2, 1]);
            assert_eq!(sent(&mut l, b, serial).len(), usize::from(kind == ItemType::SurfaceAccessPass));
            // The client cancels, inspects again, then holsters the card.
            command(&mut l, a, serial, kind, &[2, 0]);
            command(&mut l, a, serial, kind, &[2, 1]);
            l.world.cmd_select_item(&mut l.server, a, 0);
            assert_eq!(sent(&mut l, b, serial), [[2, 0], [2, 1], [2, 0]]);
            // Using the card ends the inspection.
            l.world.cmd_select_item(&mut l.server, a, serial);
            command(&mut l, a, serial, kind, &[2, 1]);
            let requester = Requester { required: 1, signature: "Door_X".into() };
            l.world.permission_used(&mut l.server, Some((kind, serial)), false, &requester);
            assert!(l.world.inventory.cards.inspecting.is_empty());
            let messages = sent(&mut l, b, serial);
            assert_eq!(messages[1], [1, 0]);
            assert_eq!(messages.get(2).is_some(), kind == ItemType::KeycardChaosInsurgency);
            if let Some(details) = messages.get(2) {
                assert_eq!(details[..], *b"\0\x03\x01\0\x07\0Door_X");
            }
            l.world.server_remove_item(&mut l.server, a, serial);
        }
    }

    #[tokio::test]
    async fn new_players_learn_the_inspections_and_the_snake_games() {
        let mut l = Lobby::new(2, Default::default()).await;
        let [a, b] = [l.players[0], l.players[1]];
        l.set_role(a, Role::ClassD);
        let kind = ItemType::KeycardChaosInsurgency;
        let serial = l.world.server_add_item(&mut l.server, a, kind).unwrap();
        l.world.cmd_select_item(&mut l.server, a, serial);
        l.drain();
        command(&mut l, a, serial, kind, &[2, 1]);
        // NewReset with food at (12, 5), four moves right, food eaten, then up.
        command(&mut l, a, serial, kind, &[0, 0, 11, 0, 0, 12, 5]);
        for _ in 0..3 {
            command(&mut l, a, serial, kind, &[0, 0, 1, 1, 0]);
        }
        command(&mut l, a, serial, kind, &[0, 0, 3, 1, 0, 127]);
        command(&mut l, a, serial, kind, &[0, 2, 0, 1]);
        command(&mut l, a, serial, kind, &[0, 0, 1, 0, 1]);
        // A full resync from a client is not relayed.
        command(&mut l, a, serial, kind, &[0, 0, 2, 0, 0, 127, 0]);
        let messages = sent(&mut l, b, serial);
        assert_eq!(messages.len(), 8);
        assert_eq!(messages[1], [0, 0, 11, 0, 0, 12, 5]);
        assert_eq!(messages[5], [0, 0, 3, 1, 0, 127]);
        assert_eq!(messages[6], [0, 2, 0, 1]);

        l.server.on_transport_connected(2, "127.0.0.1:2222".parse().unwrap(), &mut l.world);
        l.world.on_add_player(&mut l.server, 3);
        let joined = crate::movement::tests::outgoing(&mut l.server, 3, AUTOSYNC);
        let templates: Vec<_> = joined.iter().filter(|m| m[2..4] == [0, 0] && [0, 10].contains(&m[4])).collect();
        assert_eq!(templates[0][6], 3);
        assert_eq!(templates[0][7..9], serial.to_le_bytes());
        assert_eq!(templates[0].len(), 17);
        let [lo, hi] = serial.to_le_bytes();
        assert_eq!(templates[1][6..], [0, 1, lo, hi, 2, 0, 0, 127, 6, 12, 6, 12, 5, 11, 5, 10, 5, 9, 5, 8, 5]);

        l.world.server_remove_item(&mut l.server, a, serial);
        assert!(l.world.inventory.cards.snakes.full_sync().is_empty());
        assert!(l.world.inventory.cards.inspecting.is_empty());
    }
}
