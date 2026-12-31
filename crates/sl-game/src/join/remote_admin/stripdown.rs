//! StripdownCommand and StripdownProcessor.
//!
//! The types, members and component lists come from reflection.json; the
//! objects are the networked ones this server spawned. Members whose value
//! only the C# object holds say so instead of printing a made-up value.
use crate::HashMap;
use super::*;
use sl_core::Identity;
use sl_mirror::{NetworkReader, NetworkWriter};
use std::sync::OnceLock;

const NULL_REFERENCE: &str = "Object reference not set to an instance of an object";
/// SelectValues of a null selection, thrown by FieldInfo.GetValue.
const NULL_TARGET: &str = "Non-static method requires a target.";
const TRANSFORM: &str = "UnityEngine.Transform";
const GAME_OBJECT: &str = "UnityEngine.GameObject";

/// Name, type, whether it is private and, for fields, whether it is a SyncVar.
#[derive(serde::Deserialize)]
struct Field(String, String, u8, u8);
#[derive(serde::Deserialize)]
struct Property(String, String, u8);
#[derive(serde::Deserialize)]
struct Class {
    #[serde(default)]
    base: Option<String>,
    /// Whether Northwood.SCPSL defines it.
    #[serde(default)]
    game: bool,
    fields: Vec<Field>,
    properties: Vec<Property>,
}
#[derive(serde::Deserialize)]
struct Enum {
    base: String,
    flags: bool,
    values: HashMap<String, String>,
}
/// A GameObject: its name, then the class of each component with its index in
/// NetworkIdentity.NetworkBehaviours or -1.
#[derive(serde::Deserialize)]
struct Node(String, Vec<(usize, i32)>);
#[derive(serde::Deserialize)]
struct Reflection {
    types: HashMap<String, Class>,
    names: Vec<String>,
    enums: HashMap<String, Enum>,
    structs: HashMap<String, Class>,
    classes: Vec<String>,
    objects: HashMap<u64, Vec<Node>>,
}
fn reflection() -> &'static Reflection {
    static DATA: OnceLock<Reflection> = OnceLock::new();
    DATA.get_or_init(|| serde_json::from_str(include_str!("../../../../../data/reflection.json")).unwrap())
}

impl Reflection {
    /// A class and its base classes.
    fn bases<'a>(&'a self, name: &'a str) -> impl Iterator<Item = (&'a str, &'a Class)> {
        let class = |n: &'a str| Some((n, self.types.get(n).or_else(|| self.structs.get(n))?));
        std::iter::successors(class(name), move |(_, c)| class(c.base.as_deref()?))
    }
    fn derives(&self, name: &str, base: &str) -> bool {
        self.bases(name).any(|(n, _)| n == base)
    }
    /// Type.GetType with throwOnError and ignoreCase.
    fn find(&self, name: &str) -> Result<&str, String> {
        let (class, assembly) = match name.split_once(',') {
            Some((class, assembly)) => (class.trim(), assembly.split(',').next().unwrap().trim()),
            None => (name, "Northwood.SCPSL"),
        };
        let game = assembly.eq_ignore_ascii_case("Northwood.SCPSL");
        let here = |n: &str, c: &Class| {
            c.game == game && (game || n.split('.').next().is_some_and(|root| assembly.to_ascii_lowercase().starts_with(&root.to_ascii_lowercase())))
        };
        let types = self.types.iter().filter(|(n, c)| here(n, c)).map(|(n, _)| n);
        let others = self.names.iter().filter(|_| game);
        // Two types may differ only in case: the exact name wins.
        types
            .chain(others)
            .filter(|n| n.eq_ignore_ascii_case(class))
            .max_by_key(|n| *n == class)
            .map(String::as_str)
            .ok_or_else(|| format!("Could not load type '{class}' from assembly '{assembly}'."))
    }
}

/// A field or property and the class that declares it.
#[derive(Clone, Copy)]
struct Member {
    class: &'static str,
    name: &'static str,
    kind: &'static str,
    property: bool,
}
/// StripdownProcessor.GetValueMemberByName.
fn member(class: &str, name: &str) -> Result<Member, String> {
    let data = reflection();
    let mut fields = Vec::new();
    let mut properties = Vec::new();
    for (i, (class, c)) in data.bases(data.types.get_key_value(class).or_else(|| data.structs.get_key_value(class))
        .ok_or_else(|| format!("The members of type {class} are not tracked by this server."))?.0).enumerate()
    {
        // Reflection leaves the private members of base classes out.
        let visible = |private: u8| i == 0 || private == 0;
        fields.extend(c.fields.iter().filter(|f| visible(f.2)).map(|f| Member { class, name: &f.0, kind: &f.1, property: false }));
        for p in c.properties.iter().filter(|p| visible(p.2)) {
            // An override hides the property it overrides.
            if !properties.iter().any(|m: &Member| m.name == p.0) {
                properties.push(Member { class, name: &p.0, kind: &p.1, property: true });
            }
        }
    }
    fields.append(&mut properties);
    if let Some(m) = fields.iter().find(|m| m.name == name) {
        return Ok(*m);
    }
    let list = fields.iter().map(|m| format!("{}\n", m.name)).collect::<String>();
    Err(format!("Value {name} not found. Available values:{list}"))
}

/// A GameObject, or one of its components.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Object {
    net: u32,
    node: usize,
    component: Option<usize>,
}
#[derive(Clone, Debug)]
enum Value {
    Null,
    /// Full type name and ToString.
    Plain(&'static str, String),
    Object(Object),
    /// Type, ToString, and the members known here.
    Struct(&'static str, String, Vec<(&'static str, Value)>),
    /// A value this server doesn't hold.
    Unknown,
}

/// StripdownProcessor's static fields.
#[derive(Default)]
pub(crate) struct Stripdown {
    selections: Option<Vec<Value>>,
    selected: Option<&'static str>,
}

/// Single.ToString and Double.ToString of Mono: 7 or 15 significant digits.
fn number(v: f64, digits: usize) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v > 0. { "Infinity" } else { "-Infinity" }.into();
    }
    if v == 0. {
        return "0".into();
    }
    let text = format!("{v:.*e}", digits - 1);
    let (mantissa, exponent) = text.split_once('e').unwrap();
    let exponent: i32 = exponent.parse().unwrap();
    if (-4..digits as i32).contains(&exponent) {
        return text.parse::<f64>().unwrap().to_string();
    }
    let mantissa = if mantissa.contains('.') { mantissa.trim_end_matches('0').trim_end_matches('.') } else { mantissa };
    format!("{mantissa}E{}{:02}", if exponent < 0 { '-' } else { '+' }, exponent.abs())
}
fn float(v: f32) -> Value {
    Value::Plain("System.Single", number(v.into(), 7))
}
fn boolean(v: bool) -> Value {
    Value::Plain("System.Boolean", if v { "True" } else { "False" }.into())
}
fn text(v: Option<&str>) -> Value {
    v.map_or(Value::Null, |v| Value::Plain("System.String", v.into()))
}
/// A Unity struct of floats, printed with a fixed number of decimals.
fn floats(class: &'static str, names: [&'static str; 4], values: &[f32], decimals: usize) -> Value {
    let list = values.iter().map(|v| format!("{v:.decimals$}")).collect::<Vec<_>>().join(", ");
    let prefix = if class == "UnityEngine.Color" { "RGBA" } else { "" };
    Value::Struct(class, format!("{prefix}({list})"), names.into_iter().zip(values.iter().map(|&v| float(v))).collect())
}
fn vector(v: [f32; 3]) -> Value {
    floats("UnityEngine.Vector3", ["x", "y", "z", "w"], &v, 2)
}
fn quaternion(v: [f32; 4]) -> Value {
    floats("UnityEngine.Quaternion", ["x", "y", "z", "w"], &v, 5)
}
/// Enum.ToString.
fn enum_value(class: &str, v: i64) -> Value {
    let (class, e) = reflection().enums.get_key_value(class).expect("exported enum");
    let name = |v: i64| e.values.get(&v.to_string()).cloned();
    let flags = || {
        let mut bits: Vec<i64> = e.values.keys().map(|k| k.parse().unwrap()).filter(|&k| k > 0).collect();
        bits.sort_unstable_by(|a, b| b.cmp(a));
        let mut left = v;
        let mut names = Vec::new();
        for bit in bits {
            if left & bit == bit {
                left &= !bit;
                names.insert(0, name(bit).unwrap());
            }
        }
        (e.flags && v != 0 && left == 0).then(|| names.join(", "))
    };
    Value::Plain(class, name(v).or_else(flags).unwrap_or_else(|| v.to_string()))
}

/// The Mirror reader of a SyncVar type.
fn read(kind: &str, r: &mut NetworkReader<'_>) -> sl_mirror::Result<Value> {
    macro_rules! integer {
        ($class:literal, $read:ident) => {
            Value::Plain($class, r.$read()?.to_string())
        };
    }
    /// A struct that keeps Object.ToString: the type name.
    fn plain(class: &'static str, members: Vec<(&'static str, Value)>) -> Value {
        Value::Struct(class, class.into(), members)
    }
    Ok(match kind {
        "bool" => boolean(r.read_bool()?),
        "byte" => integer!("System.Byte", read_u8),
        "sbyte" => integer!("System.SByte", read_i8),
        "short" => integer!("System.Int16", read_i16),
        "ushort" => integer!("System.UInt16", read_u16),
        "int" => integer!("System.Int32", read_i32),
        "uint" => integer!("System.UInt32", read_u32),
        "float" => float(r.read_f32()?),
        "double" => Value::Plain("System.Double", number(r.read_f64()?, 15)),
        "string" => text(r.read_string()?),
        "UnityEngine.Vector2" => floats("UnityEngine.Vector2", ["x", "y", "z", "w"], &[r.read_f32()?, r.read_f32()?], 2),
        "UnityEngine.Vector3" => vector(r.read_vector3()?),
        "UnityEngine.Quaternion" => quaternion(r.read_quaternion()?),
        "UnityEngine.Color" => {
            let color = [r.read_f32()?, r.read_f32()?, r.read_f32()?, r.read_f32()?];
            floats("UnityEngine.Color", ["r", "g", "b", "a"], &color, 3)
        }
        "System.Nullable`1[UnityEngine.Vector3]" => {
            if r.read_bool()? {
                vector(r.read_vector3()?)
            } else {
                Value::Null
            }
        }
        "RecyclablePlayerId" => {
            let mut id = 0;
            loop {
                let part = r.read_u8()?;
                id += i32::from(part);
                if part != 255 {
                    break;
                }
            }
            plain("RecyclablePlayerId", vec![("Value", Value::Plain("System.Int32", id.to_string()))])
        }
        "RelativePositioning.RelativePosition" => {
            let waypoint = r.read_u8()?;
            let mut members = vec![("WaypointId", Value::Plain("System.Byte", waypoint.to_string()))];
            for name in ["PositionX", "PositionY", "PositionZ"] {
                let part = if waypoint > 0 { r.read_i16()? } else { 0 };
                members.push((name, Value::Plain("System.Int16", part.to_string())));
            }
            plain("RelativePositioning.RelativePosition", members)
        }
        "AlphaWarheadSyncInfo" => {
            let start = r.read_f64()?;
            let (id, scenario) = if start != 0. { (r.read_u8()?, r.read_u8()?) } else { (0, 0) };
            plain("AlphaWarheadSyncInfo", vec![
                ("StartTime", Value::Plain("System.Double", number(start, 15))),
                ("InProgress", boolean(start != 0.)),
                ("ScenarioId", Value::Plain("System.Byte", id.to_string())),
                ("ScenarioType", enum_value("WarheadScenarioType", scenario.into())),
            ])
        }
        "InventorySystem.Items.Identifiers.ItemIdentifier" => {
            let kind = enum_value("InventorySystem.Items.ItemType", r.read_i32()?.into());
            let serial = r.read_u16()?;
            let Value::Plain(_, name) = &kind else { unreachable!() };
            let text = format!("ItemIdentifier (type={name} serial={serial})");
            let members = vec![("TypeId", kind), ("SerialNumber", Value::Plain("System.UInt16", serial.to_string()))];
            Value::Struct("InventorySystem.Items.Identifiers.ItemIdentifier", text, members)
        }
        "InventorySystem.Items.Pickups.PickupSyncInfo" => {
            let kind = enum_value("InventorySystem.Items.ItemType", r.read_i8()?.into());
            let serial = Value::Plain("System.UInt16", r.read_u16()?.to_string());
            let weight = float(r.read_f32()?);
            let flags = r.read_u8()?;
            plain("InventorySystem.Items.Pickups.PickupSyncInfo", vec![
                ("ItemId", kind),
                ("Serial", serial),
                ("WeightKg", weight),
                ("_flags", enum_value("InventorySystem.Items.Pickups.PickupSyncInfo+PickupFlags", flags.into())),
                ("SyncedFlags", Value::Plain("System.Byte", flags.to_string())),
                ("Locked", boolean(flags & 1 != 0)),
                ("InUse", boolean(flags & 2 != 0)),
            ])
        }
        // The damage handler that follows has no fixed size, but it is the
        // last SyncVar of a ragdoll.
        "PlayerRoles.Ragdolls.RagdollData" => {
            let role = r.read_u8()? as i8;
            plain("PlayerRoles.Ragdolls.RagdollData", vec![
                ("RoleType", enum_value("PlayerRoles.RoleTypeId", role.into())),
                ("Nickname", text(r.read_string()?)),
            ])
        }
        "MapGeneration.RoomIdentifier" => {
            let coords = r.read_bool()?;
            r.read_bytes(if coords { 3 } else { 2 })?;
            Value::Unknown
        }
        _ => {
            let Some(e) = reflection().enums.get(kind) else {
                return Err(sl_mirror::Error::Invalid("SyncVar type"));
            };
            let v = match e.base.as_str() {
                "sbyte" => r.read_i8()?.into(),
                "byte" => r.read_u8()?.into(),
                "short" => r.read_i16()?.into(),
                "ushort" => r.read_u16()?.into(),
                _ => r.read_i32()?.into(),
            };
            enum_value(kind, v)
        }
    })
}

fn nodes(id: &Identity) -> &'static [Node] {
    let key = if id.scene_id != 0 { id.scene_id } else { id.asset_id.into() };
    reflection().objects.get(&key).map_or(&[], Vec::as_slice)
}
impl Object {
    fn node(&self, id: &Identity) -> &'static Node {
        &nodes(id)[self.node]
    }
    /// Object.GetType.
    fn class(&self, id: &Identity) -> &'static str {
        self.component.map_or(GAME_OBJECT, |c| &reflection().classes[self.node(id).1[c].0])
    }
}

impl World {
    /// Object.name.
    fn object_name(&self, id: &Identity, object: Object) -> String {
        let name = &object.node(id).0;
        if object.node != 0 || id.scene_id != 0 {
            return name.clone();
        }
        if id.asset_id == crate::player::ASSET_ID && !self.is_dummy(id.net_id) {
            // NetworkManager.OnServerAddPlayer.
            return format!("{name} [connId={}]", id.owner().unwrap_or(0));
        }
        format!("{name}(Clone)")
    }

    /// The SyncVars of a NetworkBehaviour, from the bytes it spawns with.
    fn sync_vars(&mut self, id: &Identity, class: &str, index: usize) -> Vec<(&'static str, Value)> {
        let mut w = NetworkWriter::new();
        if let Some(info) = self.deaths.ragdolls.get(&id.net_id).filter(|_| index == 0) {
            info.write(&mut w, &|hub| self.player_id(hub));
        }
        let written = self.component(id.net_id, index).and_then(|c| c.behaviour.serialize(&mut w, true, u64::MAX));
        if written.is_err() {
            return Vec::new();
        }
        let data = reflection();
        let Some((class, _)) = data.types.get_key_value(class) else {
            return Vec::new();
        };
        let mut classes: Vec<_> = data.bases(class).collect();
        classes.reverse();
        let mut r = NetworkReader::new(w.as_slice());
        let mut vars = Vec::new();
        for f in classes.iter().flat_map(|(_, c)| &c.fields).filter(|f| f.3 != 0) {
            let Ok(value) = read(&f.1, &mut r) else {
                break;
            };
            vars.push((f.0.as_str(), value));
        }
        vars
    }

    /// FieldInfo.GetValue and PropertyInfo.GetValue.
    fn member_value(&mut self, srv: &Server, target: &Value, m: Member) -> Result<Value, String> {
        let unknown = || format!("{}.{} is not tracked by this server.", m.class, m.name);
        let object = match target {
            Value::Null => return Err(NULL_TARGET.into()),
            Value::Struct(class, _, members) if *class == m.class => {
                return members.iter().find(|(name, _)| *name == m.name).map(|(_, v)| v.clone()).ok_or_else(unknown);
            }
            Value::Object(object) => *object,
            _ => return Err(unknown()),
        };
        let id = srv.identity(object.net).ok_or("The object has been destroyed but you are still trying to access it.")?;
        let class = object.class(id);
        if !reflection().derives(class, m.class) {
            return Err(if m.property {
                "Object does not match target type.".into()
            } else {
                format!("Field {} defined on type {} is not a field on the target object which is of type {class}.", m.name, m.class)
            });
        }
        let value = match m.class {
            "UnityEngine.Object" | "UnityEngine.Component" | GAME_OBJECT | TRANSFORM => self.unity_value(id, object, m.name),
            "Mirror.NetworkBehaviour" | "Mirror.NetworkIdentity" => self.mirror_value(id, object, m.name),
            _ => self.game_value(id, object, class, m),
        };
        match value {
            Value::Unknown => Err(unknown()),
            value => Ok(value),
        }
    }
    fn unity_value(&self, id: &Identity, object: Object, name: &str) -> Value {
        let root = object.node == 0;
        match name {
            "name" => text(Some(&self.object_name(id, object))),
            "gameObject" => Value::Object(Object { component: None, ..object }),
            "transform" => Value::Object(Object { component: Some(0), ..object }),
            "active" | "activeSelf" | "activeInHierarchy" if root => boolean(id.active),
            "position" if root && id.scene_id == 0 => vector(id.position),
            "localPosition" if root => vector(id.position),
            "rotation" if root && id.scene_id == 0 => quaternion(id.rotation),
            "localRotation" if root => quaternion(id.rotation),
            "localScale" if root => vector(id.scale),
            _ => Value::Unknown,
        }
    }
    fn mirror_value(&self, id: &Identity, object: Object, name: &str) -> Value {
        let name = name.trim_start_matches('<').trim_end_matches(">k__BackingField");
        let component = object.component.map(|c| object.node(id).1[c].1).and_then(|i| usize::try_from(i).ok());
        let meta = component.and_then(|i| Some((i, id.components.get(i)?)));
        match (name, meta) {
            ("netId", _) => Value::Plain("System.UInt32", id.net_id.to_string()),
            // The dedicated server runs as a host: NetworkClient is active too,
            // and only its own hub is local.
            ("isServer" | "isClient", _) => boolean(true),
            ("isServerOnly" | "isClientOnly", _) => boolean(false),
            ("isLocalPlayer" | "isOwned" | "hasAuthority", _) => boolean(self.host == Some(id.net_id)),
            ("netIdentity" | "_identityCache", Some(_)) => {
                let find = |(node, n): (usize, &Node)| {
                    let component = n.1.iter().position(|c| reflection().classes[c.0] == "Mirror.NetworkIdentity")?;
                    Some(Object { net: id.net_id, node, component: Some(component) })
                };
                nodes(id).iter().enumerate().find_map(find).map_or(Value::Unknown, Value::Object)
            }
            ("ComponentIndex", Some((i, _))) => Value::Plain("System.Byte", i.to_string()),
            ("syncInterval", Some((_, m))) => float(m.sync_interval),
            ("syncMode", Some((_, m))) => enum_value("Mirror.SyncMode", m.owner_only.into()),
            ("syncDirection", Some((_, m))) => enum_value("Mirror.SyncDirection", m.client_to_server.into()),
            ("sceneId", None) => Value::Plain("System.UInt64", id.scene_id.to_string()),
            ("assetId" | "_assetId", None) => Value::Plain("System.UInt32", id.asset_id.to_string()),
            ("serverOnly", None) => boolean(id.server_only),
            _ => Value::Unknown,
        }
    }
    fn game_value(&mut self, id: &Identity, object: Object, class: &str, m: Member) -> Value {
        let data = reflection();
        let components = &object.node(id).1;
        // The components of a hub refer to each other.
        if id.asset_id == crate::player::ASSET_ID && m.kind != TRANSFORM && data.types.contains_key(m.kind) {
            let component = components.iter().position(|c| data.derives(&data.classes[c.0], m.kind));
            return component.map_or(Value::Unknown, |c| Value::Object(Object { component: Some(c), ..object }));
        }
        match (m.class, m.name) {
            ("ReferenceHub", "IsDummy") => return boolean(self.is_dummy(id.net_id)),
            ("ReferenceHub", "IsHost") => return boolean(self.host == Some(id.net_id)),
            _ => {}
        }
        let index = object.component.map_or(-1, |c| components[c].1);
        let Ok(index) = usize::try_from(index) else {
            return Value::Unknown;
        };
        let vars = self.sync_vars(id, class, index);
        let var = |name: &str| vars.iter().find(|(n, _)| *n == name).map_or(Value::Unknown, |(_, v)| v.clone());
        match (m.class, m.name) {
            ("ReferenceHub", "PlayerId") => match var("_playerId") {
                Value::Struct(_, _, mut members) => members.remove(0).1,
                _ => Value::Unknown,
            },
            ("NicknameSync", "MyNick") => match var("_myNickSync") {
                Value::Null => text(Some("(null)")),
                nick => nick,
            },
            ("NicknameSync", "CustomPlayerInfo") => var("_customPlayerInfoString"),
            ("NicknameSync", "ShownPlayerInfo") => var("_playerInfoToShow"),
            (_, name) => {
                // The SyncVar itself, the Network property of the weaver, or
                // the property around an automatic field.
                let network = name.strip_prefix("Network").filter(|_| m.property);
                let matches = |field: &str| {
                    let auto = field.strip_prefix('<').and_then(|f| f.strip_suffix(">k__BackingField"));
                    field == name || network == Some(field) || m.property && auto.is_some_and(|a| a == name || network == Some(a))
                };
                vars.iter().find(|(n, _)| matches(n)).map_or(Value::Unknown, |(_, v)| v.clone())
            }
        }
    }

    /// Object.ToString.
    fn value_text(&self, srv: &Server, value: &Value) -> Result<String, String> {
        match value {
            Value::Null => Err(NULL_REFERENCE.into()),
            Value::Plain(_, text) | Value::Struct(_, text, _) => Ok(text.clone()),
            Value::Object(object) => Ok(match srv.identity(object.net) {
                Some(id) => format!("{} ({})", self.object_name(id, *object), object.class(id)),
                None => "null".into(),
            }),
            Value::Unknown => Err("The value is not tracked by this server.".into()),
        }
    }

    /// StripdownProcessor.SelectUnityObjects.
    fn select_objects(&mut self, srv: &Server, name: &str) -> Result<usize, String> {
        let data = reflection();
        let class = data.find(name)?;
        self.stripdown.selected = Some(data.types.get_key_value(class).map_or(class, |(n, _)| n));
        if !data.types.contains_key(class) {
            return Err(format!("The type has to be derived from UnityEngine.Object. Type is {class}."));
        }
        // Only networked objects exist here, so any other type can't be counted.
        if class != "Mirror.NetworkIdentity" && !data.derives(class, "Mirror.NetworkBehaviour") {
            return Err(format!("Objects of type {class} are not tracked by this server."));
        }
        let mut found = Vec::new();
        for id in srv.spawned().values().filter(|id| id.active) {
            for (node, n) in nodes(id).iter().enumerate() {
                for (component, c) in n.1.iter().enumerate() {
                    if data.derives(&data.classes[c.0], class) {
                        found.push(Value::Object(Object { net: id.net_id, node, component: Some(component) }));
                    }
                }
            }
        }
        let count = found.len();
        self.stripdown.selections = Some(found);
        Ok(count)
    }
    /// StripdownProcessor.SelectComponent.
    fn select_component(&mut self, srv: &Server, name: &str) -> Result<(), String> {
        let old = self.stripdown.selections.take().ok_or(NULL_REFERENCE)?;
        let mut new = vec![Value::Null; old.len()];
        let result = old.iter().zip(&mut new).try_for_each(|(value, new)| {
            let object = match value {
                Value::Object(object) => object,
                Value::Null | Value::Unknown => return Err(NULL_REFERENCE.into()),
                Value::Plain(class, _) | Value::Struct(class, ..) => {
                    return Err(format!("Currently selected object type ({class}) does not support GetComponent."));
                }
            };
            let id = srv.identity(object.net).ok_or(NULL_REFERENCE)?;
            let short = |c: &(usize, i32)| reflection().classes[c.0].rsplit(['.', '+']).next().unwrap();
            let components = &object.node(id).1;
            let Some(component) = components.iter().position(|c| short(c) == name) else {
                let list = components.iter().map(|c| format!("{}\n", short(c))).collect::<String>();
                let object = self.object_name(id, *object);
                return Err(format!("GameObject {object} does not have a {name} component.List of compoenents:\n{list}"));
            };
            *new = Value::Object(Object { component: Some(component), ..*object });
            Ok(())
        });
        self.stripdown.selections = Some(new);
        result
    }
    /// StripdownProcessor.SelectValues.
    fn select_values(&mut self, srv: &Server, name: &str) -> Result<(), String> {
        let m = member(self.stripdown.selected.ok_or(NULL_REFERENCE)?, name)?;
        let old = self.stripdown.selections.take().ok_or(NULL_REFERENCE)?;
        self.stripdown.selected = Some(m.kind);
        let mut new = vec![Value::Null; old.len()];
        let result = old.iter().zip(&mut new).try_for_each(|(value, new)| {
            *new = self.member_value(srv, value, m)?;
            Ok(())
        });
        self.stripdown.selections = Some(new);
        result
    }
    /// StripdownProcessor.Print.
    fn print_values(&mut self, srv: &Server, names: &str) -> Result<Vec<String>, String> {
        let selections = self.stripdown.selections.clone().filter(|s| !s.is_empty()).ok_or("No objects selected!")?;
        let selected = self.stripdown.selected.ok_or(NULL_REFERENCE)?;
        let members = names.split(' ').map(|n| member(selected, n)).collect::<Result<Vec<_>, _>>()?;
        let mut print = |value: &Value| {
            if let Value::Null = value {
                return Ok("null".into());
            }
            let mut line = String::new();
            for &m in &members {
                let value = self.member_value(srv, value, m)?;
                write!(line, "{}=\"{}\"; ", m.name, self.value_text(srv, &value)?).unwrap();
            }
            Ok(line)
        };
        Ok(selections.iter().map(|v| print(v).unwrap_or_else(|message: String| message)).collect())
    }

    /// StripdownCommand and StripdownInstructionBase.Execute. The stack trace
    /// that follows an exception's message has no counterpart.
    pub(super) fn stripdown_command(&mut self, srv: &mut Server, n: Option<u32>, args: &[&str]) -> Result<String, String> {
        let commands = permissions::node(&permissions::handlers().ra, "stripdown").and_then(|n| n.commands.as_deref());
        let commands = commands.unwrap_or_default();
        let Some((command, rest)) = args.split_first().and_then(|(name, rest)| Some((permissions::node(commands, name)?, rest)))
        else {
            let list = commands.iter().map(|c| format!("\n{} - {}", c.command, c.description)).collect::<String>();
            return Err(format!("Please specify a valid subcommand:{list}"));
        };
        let text = rest.join(" ");
        let (what, result) = match command.command.as_str() {
            "object" => {
                let result = self.select_objects(srv, &text);
                ("select objects", result.map(|num| format!("Selected {num} objects of type {text}")))
            }
            "component" => {
                let result = self.select_component(srv, &text);
                ("get components", result.map(|_| format!("Component '{text}' selected on each object.")))
            }
            "print" => {
                let result = self.print_values(srv, &text).map(|lines| {
                    match n.and_then(|id| self.sessions.get(&id)) {
                        Some(session) => {
                            srv.send_bytes(session.conn, response(&lines).as_slice(), sl_core::RELIABLE);
                        }
                        None => lines.iter().for_each(|line| tracing::info!("{line}")),
                    }
                    "Values printed into the debug console (or saved into a game data file).".into()
                });
                ("print value", result)
            }
            _ => {
                let result = self.select_values(srv, &text);
                ("select value", result.map(|_| format!("Value '{text}' selected on each object.")))
            }
        };
        Ok(result.unwrap_or_else(|message| format!("Failed to {what}. Exception: {message};")))
    }
}

/// StripdownNetworking.StripdownResponse.
fn response(lines: &[String]) -> NetworkWriter {
    let mut w = NetworkWriter::new();
    w.write_u16(const { sl_mirror::message_id("CommandSystem.Commands.RemoteAdmin.Stripdown.StripdownNetworking+StripdownResponse") });
    w.write_i32(lines.len() as i32);
    for line in lines {
        // WriteString refuses longer texts; the original would throw here.
        if w.write_string(Some(line)).is_err() {
            w.write_string(None).unwrap();
        }
    }
    w
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Lobby;

    fn run(l: &mut Lobby, line: &str) -> String {
        let n = l.players[0];
        l.world.stripdown_command(&mut l.server, Some(n), &line.split(' ').collect::<Vec<_>>()).unwrap()
    }
    fn print(l: &mut Lobby, names: &str) -> Vec<String> {
        let n = l.players[0];
        l.outgoing(n, "CommandSystem.Commands.RemoteAdmin.Stripdown.StripdownNetworking+StripdownResponse");
        assert_eq!(run(l, &format!("print {names}")), "Values printed into the debug console (or saved into a game data file).");
        let sent = l.outgoing(n, "CommandSystem.Commands.RemoteAdmin.Stripdown.StripdownNetworking+StripdownResponse");
        let mut r = NetworkReader::new(&sent[0][2..]);
        (0..r.read_i32().unwrap()).map(|_| r.read_string().unwrap().unwrap().to_string()).collect()
    }

    #[tokio::test]
    async fn selects_and_prints_the_hubs() {
        let mut l = Lobby::new(2, Default::default()).await;
        assert_eq!(run(&mut l, "print name"), "Failed to print value. Exception: No objects selected!;");
        assert_eq!(run(&mut l, "value name"), format!("Failed to select value. Exception: {NULL_REFERENCE};"));
        assert_eq!(
            run(&mut l, "object Hub"),
            "Failed to select objects. Exception: Could not load type 'Hub' from assembly 'Northwood.SCPSL'.;"
        );
        assert_eq!(run(&mut l, "object referencehub"), format!("Selected {} objects of type referencehub", l.players.len()));
        let (id, conn) = (l.players[1], l.conn(l.players[1]));
        let player = l.world.player_id(id).unwrap();
        assert_eq!(
            print(&mut l, "netId PlayerId _playerId nicknameSync IsHost")[1],
            format!("netId=\"{id}\"; PlayerId=\"{player}\"; _playerId=\"RecyclablePlayerId\"; nicknameSync=\"Player [connId={conn}] (NicknameSync)\"; IsHost=\"False\"; ")
        );
        assert_eq!(print(&mut l, "Mode")[1], "ReferenceHub.Mode is not tracked by this server.");
        let missing = run(&mut l, "print nope");
        assert!(missing.starts_with("Failed to print value. Exception: Value nope not found. Available values:_playerId\nPlayerCameraReference\n"), "{missing}");
        // GetComponent keeps the selected type, so its members don't fit.
        assert_eq!(run(&mut l, "component NicknameSync"), "Component 'NicknameSync' selected on each object.");
        assert_eq!(
            print(&mut l, "nicknameSync")[0],
            "Field nicknameSync defined on type ReferenceHub is not a field on the target object which is of type NicknameSync."
        );
        assert_eq!(print(&mut l, "syncInterval syncMode")[0], "syncInterval=\"0.1\"; syncMode=\"Observers\"; ");
        run(&mut l, "object NicknameSync");
        l.world.edit::<NicknameSync>(id, 3, 1).custom = crate::state::Text(Some("Custom".into()));
        l.world.edit::<NicknameSync>(id, 3, 2).areas = 5;
        assert_eq!(
            print(&mut l, "_customPlayerInfoString Network_playerInfoToShow ViewRange")[1],
            "_customPlayerInfoString=\"Custom\"; Network_playerInfoToShow=\"Nickname, CustomInfo\"; ViewRange=\"10\"; "
        );
        assert_eq!(print(&mut l, "_customPlayerInfoString")[0], NULL_REFERENCE);
        assert_eq!(run(&mut l, "value _hub"), "Value '_hub' selected on each object.");
        assert_eq!(run(&mut l, "value _playerId"), "Value '_playerId' selected on each object.");
        assert_eq!(print(&mut l, "Value")[1], format!("Value=\"{player}\"; "));
        assert_eq!(
            run(&mut l, "component Transform"),
            "Failed to get components. Exception: Currently selected object type (RecyclablePlayerId) does not support GetComponent.;"
        );
        assert_eq!(print(&mut l, "Value")[1], "null");
    }

    #[tokio::test]
    async fn every_sync_var_of_the_map_decodes() {
        let mut l = Lobby::new(1, Default::default()).await;
        let ids: Vec<u32> = l.server.spawned().keys().copied().collect();
        let data = reflection();
        let mut missing = std::collections::BTreeSet::new();
        for net in ids {
            let id = l.server.identity(net).unwrap();
            assert!(!nodes(id).is_empty(), "{} {} {}", id.name, id.asset_id, id.scene_id);
            for (class, index) in nodes(id).iter().flat_map(|n| &n.1) {
                let (class, Ok(index)) = (&data.classes[*class], usize::try_from(*index)) else {
                    continue;
                };
                let expected = data.bases(class).flat_map(|(_, c)| &c.fields).filter(|f| f.3 != 0).count();
                let found = l.world.sync_vars(id, class, index).len();
                if found != expected {
                    missing.insert(format!("{class} {found}/{expected}"));
                }
            }
        }
        assert!(missing.is_empty(), "{missing:#?}");
    }

    #[test]
    fn numbers_follow_mono() {
        assert_eq!(number(0.1f32.into(), 7), "0.1");
        assert_eq!(number(1e7, 7), "1E+07");
        assert_eq!(number(1234567.9, 7), "1234568");
        assert_eq!(number(0.00001234, 7), "1.234E-05");
        assert_eq!(number(-2.5e20, 15), "-2.5E+20");
    }
}
