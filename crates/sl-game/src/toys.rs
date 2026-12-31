//! AdminToys: the objects placed with `spawntoy`, their colliders and
//! interactions, and VisualizeCollidersCommand.
use crate::HashMap;
use crate::{
    damage::DamageHandler,
    join::{parse_color, require},
    layout::geometry::{Pose, HITREG, INTERACTABLE, MOVEMENT},
    round::CommandSender,
    server_logs::{Module, Type},
    world::{Behaviour, Component},
    World,
};
use rapier3d::prelude::*;
use serde::Deserialize;
use sl_core::{Identity, Server, RELIABLE};
use sl_mirror::{rpc::function_hash, sync, NetworkWriter, Result as Wire, WireWrite};
use sl_plugin::api::{self, Player};
use std::{
    collections::BTreeMap,
    sync::OnceLock,
};

type Vec3 = [f32; 3];
type Reply = Result<String, String>;

const PRIMITIVE: u32 = 1321952889;
/// WaypointToy.MaxBounds.
const MAX_BOUNDS: f32 = 255.9961;
/// PlayerPermissions.FacilityManagement.
const FACILITY_MANAGEMENT: usize = 13;
const RECEIVE_DATA: &str = "System.Void AdminToys.ShootingTarget::TargetRpcReceiveData(Mirror.NetworkConnection,System.Single,System.Single,UnityEngine.Vector3,PlayerStatsSystem.DamageHandlerBase)";
const SEND_INFO: &str = "System.Void AdminToys.ShootingTarget::RpcSendInfo(System.Int32,System.Int32)";

/// toys.json: an AdminToyBase prefab.
#[derive(Deserialize)]
struct Prefab {
    class: String,
    name: String,
    /// CommandName of the targets and cameras.
    command: Option<String>,
    colliders: Vec<(Vec3, [f32; 4], Shape, usize, usize)>,
    /// InteractableCollider.ColliderId with its verification point.
    buttons: BTreeMap<u8, Vec3>,
    /// ShootingTarget._bullsEye.
    bullseye: Option<Vec3>,
    /// Scp079Camera.Label.
    label: Option<String>,
    /// Constraints of the vertical, horizontal and zoom axes.
    constraints: Option<[[f32; 2]; 3]>,
}
#[derive(Deserialize)]
enum Shape {
    Box(Vec3),
    Sphere(f32),
    Capsule(usize, f32, f32),
    Hull(Vec<Vec3>),
}
impl Shape {
    fn cook(&self) -> Option<SharedShape> {
        Some(match self {
            Self::Box([x, y, z]) => SharedShape::cuboid(*x, *y, *z),
            Self::Sphere(r) => SharedShape::ball(*r),
            &Self::Capsule(axis, half, r) => {
                let end = Vector::ith(axis, half);
                SharedShape::capsule((-end).into(), end.into(), r)
            }
            Self::Hull(points) => return hull(&points.iter().copied().map(Point::from).collect::<Vec<_>>()),
        })
    }
}
/// Whether a collider can have this point, in meters. The trees of much larger ones overflow, and
/// building them never ends.
fn in_reach(p: &Point<f32>) -> bool {
    p.coords.iter().all(|v| v.abs() < 1e5)
}
/// `SharedShape::convex_hull`, which panics when the points are too close together.
fn hull(points: &[Point<f32>]) -> Option<SharedShape> {
    if !points.iter().all(in_reach) {
        return None;
    }
    let (points, faces) = rapier3d::parry::transformation::try_convex_hull(points).ok()?;
    SharedShape::convex_mesh(points, &faces)
}
/// PrimitiveToyMeshPair.Mesh: vertices and triangles.
type Mesh = (Vec<Vec3>, Vec<[u32; 3]>);
#[derive(Deserialize)]
struct Data {
    toys: HashMap<u32, Prefab>,
    meshes: HashMap<i32, Mesh>,
}
pub(crate) fn prepare() {
    data();
}
fn data() -> &'static Data {
    static DATA: OnceLock<Data> = OnceLock::new();
    DATA.get_or_init(|| serde_json::from_str(include_str!("../../../data/toys.json")).unwrap())
}

/// The toys in NetworkClient.prefabs order, NetFastResources._resources.
const ORDER: [u32; 15] = [
    1824808402, 3375932423, 144958943, 2026969629, 1734743361, 3087007600, 359728307, 3956448839, PRIMITIVE,
    3613149668, 858699872, 1704345398, 712426663, 162530276, 3938583646,
];
/// AdminToyBase.CommandName.
fn command_name(asset: u32) -> &'static str {
    let prefab = &data().toys[&asset];
    match prefab.class.as_str() {
        "CapybaraToy" => "Capybara",
        "InvisibleInteractableToy" => "Interactable",
        "LightSourceToy" => "LightSource",
        "PrimitiveObjectToy" => "PrimitiveObject",
        "SpeakerToy" => "Speaker",
        "TextToy" => "Text",
        "WaypointToy" => "Waypoint",
        _ => prefab.command.as_deref().unwrap(),
    }
}

/// The LightSourceToy SyncVars.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LightVars {
    pub intensity: f32,
    pub range: f32,
    pub color: [f32; 4],
    /// UnityEngine.LightShadows, LightType and LightShape.
    pub shadows: i32,
    pub strength: f32,
    pub kind: i32,
    pub shape: i32,
    pub spot: f32,
    pub inner: f32,
}
/// The prefab: a white point light with hard shadows.
const LIGHT_VARS: LightVars = LightVars {
    intensity: 1.,
    range: 10.,
    color: [1.; 4],
    shadows: 1,
    strength: 0.,
    kind: 2,
    shape: 0,
    spot: 30.,
    inner: 0.,
};
/// The toys the server-specific settings examples spawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Spawnable {
    Primitive,
    Light,
}

/// The SyncVars of the toy classes, declared from bit 5 on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Kind {
    Primitive { shape: i32, color: [f32; 4], flags: u8 },
    Light(LightVars),
    Target { sync: bool },
    Interactable { shape: i32, duration: f32, locked: bool },
    Speaker { controller: u8, spatial: bool, volume: f32, distance: [f32; 2] },
    Capybara { collisions: bool },
    Camera { label: String, room: Option<[i32; 3]>, constraints: [[f32; 2]; 3], id: u16 },
    Text { size: [f32; 2], format: Option<String> },
    Waypoint { visualize: bool, priority: f32, bounds: Vec3, id: u8 },
}
impl Kind {
    /// The SyncVar count of the class.
    fn vars(&self) -> u64 {
        match self {
            Self::Primitive { .. } | Self::Interactable { .. } | Self::Waypoint { .. } => 3,
            Self::Light(_) => 9,
            Self::Target { .. } | Self::Capybara { .. } => 1,
            Self::Speaker { .. } | Self::Camera { .. } => 5,
            Self::Text { .. } => 2,
        }
    }
    fn write(&self, i: usize, w: &mut NetworkWriter) -> Wire<()> {
        match (self, i) {
            (Self::Primitive { shape, .. } | Self::Interactable { shape, .. }, 0) => shape.write_to(w),
            (Self::Primitive { color, .. }, 1) => color.write_to(w),
            (Self::Primitive { flags, .. }, _) => flags.write_to(w),
            (Self::Light(l), 0) => l.intensity.write_to(w),
            (Self::Light(l), 1) => l.range.write_to(w),
            (Self::Light(l), 2) => l.color.write_to(w),
            (Self::Light(l), 3) => l.shadows.write_to(w),
            (Self::Light(l), 4) => l.strength.write_to(w),
            (Self::Light(l), 5) => l.kind.write_to(w),
            (Self::Light(l), 6) => l.shape.write_to(w),
            (Self::Light(l), 7) => l.spot.write_to(w),
            (Self::Light(l), _) => l.inner.write_to(w),
            (Self::Target { sync }, _) => sync.write_to(w),
            (Self::Interactable { duration, .. }, 1) => duration.write_to(w),
            (Self::Interactable { locked, .. }, _) => locked.write_to(w),
            (Self::Speaker { controller, .. }, 0) => controller.write_to(w),
            (Self::Speaker { spatial, .. }, 1) => spatial.write_to(w),
            (Self::Speaker { volume, .. }, 2) => volume.write_to(w),
            (Self::Speaker { distance, .. }, i) => distance[i - 3].write_to(w),
            (Self::Capybara { collisions }, _) => collisions.write_to(w),
            (Self::Camera { label, .. }, 0) => w.write_string(Some(label)),
            // RoomReaderWriters.WriteRoomIdentifier with MainCoords.
            (Self::Camera { room, .. }, 1) => {
                room.is_some().write_to(w)?;
                room.unwrap_or_default().iter().try_for_each(|&v| (v as i8).write_to(w))
            }
            (Self::Camera { constraints, .. }, i) => constraints[i - 2].iter().try_for_each(|v| v.write_to(w)),
            (Self::Text { size, .. }, 0) => size.iter().try_for_each(|v| v.write_to(w)),
            (Self::Text { format, .. }, _) => w.write_string(format.as_deref()),
            (Self::Waypoint { visualize, .. }, 0) => visualize.write_to(w),
            (Self::Waypoint { priority, .. }, 1) => priority.write_to(w),
            (Self::Waypoint { bounds, .. }, _) => bounds.write_to(w),
        }
    }
}
/// The SpeakerToy prefab.
const SPEAKER: Kind = Kind::Speaker { controller: 0, spatial: true, volume: 1., distance: [1., 15.] };
/// First SyncVar bit of the classes derived from AdminToyBase.
const DERIVED: usize = 5;

/// AdminToyBase.
#[derive(Clone)]
pub(crate) struct Toy {
    pub position: Vec3,
    pub rotation: [f32; 4],
    pub scale: Vec3,
    /// MovementSmoothing.
    pub smoothing: u8,
    pub kind: Kind,
}
impl Behaviour for Toy {
    fn serialize_objects(&self, w: &mut NetworkWriter, initial: bool) -> Wire<()> {
        // `_playerInteractionDuration` and TextToy.Arguments stay empty.
        match self.kind {
            Kind::Interactable { .. } | Kind::Text { .. } if initial => sync::write_snapshot::<u32>(w, &[], 0),
            _ if !initial => 0u64.write_to(w),
            _ => Ok(()),
        }
    }
    fn serialize(&self, w: &mut NetworkWriter, initial: bool, dirty: u64) -> Wire<()> {
        sync::write_sync_vars(w, initial, (1 << DERIVED) - 1, dirty, |i, w| match i {
            0 => self.position.write_to(w),
            1 => {
                w.write_quaternion(self.rotation);
                Ok(())
            }
            2 => self.scale.write_to(w),
            3 => self.smoothing.write_to(w),
            // IsStatic.
            _ => false.write_to(w),
        })?;
        let fields = ((1 << self.kind.vars()) - 1) << DERIVED;
        sync::write_sync_vars(w, initial, fields, dirty, |i, w| self.kind.write(i - DERIVED, w))?;
        if initial {
            // ServerParentId: toys have no parent.
            w.write_u32(0);
            match self.kind {
                Kind::Camera { id, .. } => w.write_u16(id),
                Kind::Waypoint { id, .. } => w.write_u8(id),
                _ => {}
            }
        }
        Ok(())
    }
}

/// Server state of a spawned toy.
struct Live {
    asset: u32,
    pose: Pose,
    handles: Vec<ColliderHandle>,
    /// The admin whose console reports the interactions.
    admin: u32,
    /// ShootingTarget._maxHp and _autoDestroyTime.
    target: (i32, i32),
}
#[derive(Default)]
pub(crate) struct Toys {
    live: HashMap<u32, Live>,
    /// VisualizeCollidersCommand.ActiveInstances: room and toy.
    visualized: Vec<(usize, u32)>,
    /// Console lines sent to the admins.
    #[cfg(test)]
    events: Vec<String>,
}

/// Enum.TryParse(ignoreCase) with names or an integer.
fn parse_enum(arg: &str, names: &[&str]) -> Option<i32> {
    let arg = arg.trim();
    let named = names.iter().position(|n| n.eq_ignore_ascii_case(arg)).map(|i| i as i32);
    named.or_else(|| arg.parse().ok())
}
/// Enum.TryParse of the PrimitiveFlags, a list of names or a byte.
fn parse_flags(arg: &str) -> Option<u8> {
    arg.trim().parse().ok().or_else(|| {
        arg.split(',').try_fold(0, |all, name| {
            Some(all | parse_enum(name, &["None", "Collidable", "Visible"]).filter(|v| (0..3).contains(v))? as u8)
        })
    })
}
/// ColorUtility.TryParseHtmlString.
fn html_color(arg: &str) -> Option<[f32; 4]> {
    let Some(hex) = arg.strip_prefix('#') else {
        let name = arg.to_ascii_lowercase();
        let word = name.bytes().all(|b| b.is_ascii_lowercase()) && !name.bytes().all(|b| b.is_ascii_hexdigit());
        return parse_color(&name).filter(|_| word && name != "gray");
    };
    // The short forms repeat each digit.
    let long: String = match hex.len() {
        3 | 4 => hex.chars().flat_map(|c| [c, c]).collect(),
        6 | 8 => hex.into(),
        _ => return None,
    };
    parse_color(&long)
}
/// float.TryParse of an optional argument.
fn number(arg: Option<&&str>, default: f32) -> f32 {
    arg.and_then(|a| crate::cassie::parse_float(a)).unwrap_or(default)
}
/// bool.TryParse of an optional argument.
fn boolean(arg: Option<&&str>) -> Option<bool> {
    match arg?.trim() {
        s if s.eq_ignore_ascii_case("true") => Some(true),
        s if s.eq_ignore_ascii_case("false") => Some(false),
        _ => None,
    }
}

/// PrimitiveToyType.
pub(crate) const PRIMITIVES: [&str; 11] = [
    "Sphere", "Capsule", "Cylinder", "Cube", "Plane", "Quad", "Cone", "Triangle", "TriangleSolid", "Triangle90",
    "Triangle90Solid",
];
const CUBE: i32 = 3;
/// PrimitiveObjectToy.SetPrimitive: a BoxCollider or the scaled mesh.
fn primitive_shape(kind: i32, [x, y, z]: Vec3) -> Option<SharedShape> {
    let (vertices, faces) = data().meshes.get(&kind)?;
    if kind == CUBE {
        return Some(SharedShape::cuboid(x.abs() / 2., y.abs() / 2., z.abs() / 2.));
    }
    let points: Vec<_> = vertices.iter().map(|&[a, b, c]| point![a * x, b * y, c * z]).collect();
    // Planes, quads and flat triangles are not convex.
    if matches!(kind, 4 | 5 | 7 | 9) {
        points.iter().all(in_reach).then(|| SharedShape::trimesh(points, faces.clone()))
    } else {
        hull(&points)
    }
}

impl World {
    pub(crate) fn toy_command(&mut self, srv: &mut Server, sender: CommandSender, name: &str, args: &[&str]) -> Reply {
        let id = match sender {
            CommandSender::Player(id) => Some(id),
            CommandSender::Console => None,
        };
        require(self.sender_permissions(id), &[FACILITY_MANAGEMENT])?;
        match name {
            "destroytoy" => self.destroy_toy(srv, id, args),
            "visualizecolliders" => self.visualize_colliders(srv, id),
            _ => self.spawn_toy_command(srv, id, args),
        }
    }

    /// SpawnToyCommand.
    fn spawn_toy_command(&mut self, srv: &mut Server, id: Option<u32>, args: &[&str]) -> Reply {
        let admin = id.ok_or("Only players can run this command.")?;
        let wanted = args.first().copied().unwrap_or("list");
        if wanted == "list" {
            return Ok(ORDER.iter().fold("List of toys:".into(), |all, &a| all + "\n- " + command_name(a)));
        }
        let asset = ORDER
            .into_iter()
            .find(|&a| command_name(a).eq_ignore_ascii_case(wanted))
            .ok_or_else(|| format!("Toy \"{wanted}\" not found!"))?;
        let net = self.spawn_admin_toy(srv, admin, asset, &args[1..]).ok_or("Toy has no prefab.")?;
        let name = command_name(asset);
        Ok(format!("Toy \"{name}\" placed! You can remove it by using \"DESTROYTOY {net}\" command."))
    }

    /// The OnSpawned overrides.
    fn spawn_admin_toy(&mut self, srv: &mut Server, admin: u32, asset: u32, args: &[&str]) -> Option<u32> {
        let prefab = &data().toys[&asset];
        let body = srv.identity(admin)?;
        let (position, facing) = (Vector::from(body.position), body.rotation);
        let facing = crate::inventory::pickups::quaternion(facing);
        let forward = facing * Vector::z();
        let yaw = forward.x.atan2(forward.z).to_degrees();
        let upright = |yaw: f32| Rotation::from_axis_angle(&Vector::y_axis(), yaw.to_radians());
        let (camera, look) = self.camera_pose(srv, admin).unwrap_or((position, facing));
        let camera = Pose::from_parts(camera.into(), look);
        let ground = |from: Vector<f32>| {
            let hit = self.layout.scene.raycast_hit(from.into(), Vector::y() * -2., HITREG | MOVEMENT | INTERACTABLE);
            hit.map(|h| h.point)
        };
        let mut scale = 1.;
        let (kind, pose) = match prefab.class.as_str() {
            "PrimitiveObjectToy" => {
                scale = number(args.get(2), 1.);
                let kind = Kind::Primitive {
                    shape: args.first().and_then(|a| parse_enum(a, &PRIMITIVES)).unwrap_or(0),
                    color: args.get(1).and_then(|a| html_color(a)).unwrap_or([0.5, 0.5, 0.5, 1.]),
                    flags: args.get(3).and_then(|a| parse_flags(a)).unwrap_or(u8::MAX),
                };
                (kind, camera)
            }
            "LightSourceToy" => (Kind::Light(LIGHT_VARS), Pose::from_parts(camera.translation, Rotation::identity())),
            "SpeakerToy" => (SPEAKER, Pose::from_parts(camera.translation, Rotation::identity())),
            "ShootingTarget" => {
                let turn = ((yaw.rem_euclid(360.) + 90.) / 10.).round_ties_even() * 10.;
                let placed = ground(position - forward).map(|p| Pose::from_parts(p.into(), upright(turn)));
                (Kind::Target { sync: false }, placed.unwrap_or_default())
            }
            "InvisibleInteractableToy" => {
                scale = number(args.get(2), 1.);
                let kind = Kind::Interactable {
                    shape: args.first().and_then(|a| parse_enum(a, &["Box", "Sphere", "Capsule"])).unwrap_or(0),
                    duration: number(args.get(1), 0.),
                    locked: false,
                };
                (kind, camera)
            }
            "CapybaraToy" => {
                let at = ground(position).filter(|_| self.movement.active(admin)).unwrap_or(position);
                let kind = Kind::Capybara { collisions: boolean(args.first()).unwrap_or(true) };
                (kind, Pose::from_parts(at.into(), upright(yaw)))
            }
            "Scp079CameraToy" => {
                scale = number(args.first(), 1.);
                (self.camera_toy(prefab, camera.translation.vector.into(), prefab.label.clone()?)?, camera)
            }
            "TextToy" => {
                let format = (!args.is_empty()).then(|| args.join(" "));
                (Kind::Text { size: [200., 50.], format }, Pose::from_parts(position.into(), upright(yaw)))
            }
            _ => {
                let bounds = std::array::from_fn(|i| number(args.get(i), MAX_BOUNDS).min(MAX_BOUNDS).abs());
                let priority = number(args.get(3), 0.);
                let id = self.layout.add_toy_waypoint(camera, bounds, priority);
                let visualize = boolean(args.get(4)).unwrap_or(false);
                (Kind::Waypoint { visualize, priority, bounds, id }, camera)
            }
        };
        let net = self.spawn_toy(srv, admin, asset, kind, pose, [scale; 3])?;
        let name = command_name(asset);
        let text = format!("{} spawned an admin toy: {name} with NetID {net}.", self.logged_name(admin));
        self.logs.add(Module::Administrative, Type::GameChanging, &text);
        Some(net)
    }

    fn camera_toy(&mut self, prefab: &Prefab, position: Vec3, label: String) -> Option<Kind> {
        let constraints = prefab.constraints?;
        let (id, room) = self.layout.add_camera(position, label.clone().into());
        let room = Some(crate::layout::room_coords(self.layout.room_info(room).1));
        Some(Kind::Camera { label, room, constraints, id })
    }

    pub(crate) fn toy(&self, net: u32) -> Option<&Toy> {
        self.toys.live.get(&net)?;
        self.get(net, 0)
    }
    /// CommandName of a toy.
    pub(crate) fn toy_name(&self, net: u32) -> Option<&'static str> {
        self.toys.live.get(&net).map(|t| command_name(t.asset))
    }
    pub(crate) fn toy_ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.toys.live.keys().copied().collect();
        ids.sort_unstable();
        ids
    }
    /// Places a toy without an admin, by its CommandName.
    pub(crate) fn place_toy(&mut self, srv: &mut Server, name: &str, kind: Kind, pose: Pose, scale: Vec3) -> Option<u32> {
        let asset = ORDER.into_iter().find(|&a| command_name(a) == name)?;
        let kind = match kind {
            Kind::Camera { label, .. } => self.camera_toy(&data().toys[&asset], pose.translation.vector.into(), label)?,
            kind => kind,
        };
        self.spawn_toy(srv, self.host.unwrap_or_default(), asset, kind, pose, scale)
    }
    /// Changes the SyncVars of a toy, and its colliders and camera with them.
    pub(crate) fn change_toy(&mut self, srv: &mut Server, net: u32, change: impl FnOnce(&mut Toy)) {
        let Some(old) = self.toy(net).cloned() else { return };
        let mut new = old.clone();
        change(&mut new);
        if std::mem::discriminant(&old.kind) != std::mem::discriminant(&new.kind) {
            return;
        }
        let wire = |kind: &Kind, i| {
            let mut w = NetworkWriter::new();
            kind.write(i, &mut w).is_ok().then(|| w.as_slice().to_vec())
        };
        let mut dirty = u64::from(old.position != new.position)
            | u64::from(old.rotation != new.rotation) << 1
            | u64::from(old.scale != new.scale) << 2
            | u64::from(old.smoothing != new.smoothing) << 3;
        for i in 0..new.kind.vars() as usize {
            dirty |= u64::from(wire(&old.kind, i) != wire(&new.kind, i)) << (DERIVED + i);
        }
        if dirty == 0 {
            return;
        }
        let pose = Pose::from_parts(new.position.into(), crate::inventory::pickups::quaternion(new.rotation));
        let Some(live) = self.toys.live.get_mut(&net) else { return };
        live.pose = pose;
        let (asset, handles) = (live.asset, std::mem::take(&mut live.handles));
        let shapes = (new.scale, &new.kind) != (old.scale, &old.kind);
        if !handles.is_empty() || shapes {
            self.layout.scene.remove(&handles);
            let (shapes, interactable) = self.toy_shapes(&data().toys[&asset], &new.kind, pose, new.scale);
            let handles = self.layout.scene.insert_shapes(shapes, interactable);
            if let Some(live) = self.toys.live.get_mut(&net) {
                live.handles = handles;
            }
        }
        match &new.kind {
            Kind::Camera { id, label, .. } => self.layout.change_camera(*id, new.position, label),
            Kind::Waypoint { id, priority, bounds, .. } => self.layout.change_toy_waypoint(*id, pose, *bounds, *priority),
            _ => {}
        }
        if let Some(identity) = srv.identity_mut(net) {
            (identity.position, identity.rotation, identity.scale) = (new.position, new.rotation, new.scale);
        }
        *self.edit::<Toy>(net, 0, dirty) = new;
    }

    /// SSPrimitiveSpawnerExample.SpawnPrimitive: the SyncVars change after the
    /// toy has spawned with its defaults.
    pub(crate) fn spawn_primitive(
        &mut self,
        srv: &mut Server,
        admin: u32,
        shape: i32,
        color: [f32; 4],
        flags: u8,
        scale: Vec3,
    ) -> Option<u32> {
        let net = self.spawn_admin_toy(srv, admin, PRIMITIVE, &[])?;
        let kind = Kind::Primitive { shape, color, flags };
        self.change_toy(srv, net, |toy| (toy.kind, toy.scale) = (kind, scale));
        Some(net)
    }
    /// SSLightSpawnerExample.SpawnLight.
    pub(crate) fn spawn_light(&mut self, srv: &mut Server, admin: u32, light: LightVars) -> Option<u32> {
        let asset = ORDER.into_iter().find(|&a| command_name(a) == "LightSource")?;
        let net = self.spawn_admin_toy(srv, admin, asset, &[])?;
        self.edit::<Toy>(net, 0, 0x1ff << DERIVED).kind = Kind::Light(light);
        Some(net)
    }
    pub(crate) fn toy_is(&self, net: u32, kind: Spawnable) -> bool {
        match self.get::<Toy>(net, 0).map(|t| &t.kind) {
            Some(Kind::Primitive { .. }) => kind == Spawnable::Primitive,
            Some(Kind::Light(_)) => kind == Spawnable::Light,
            _ => false,
        }
    }

    fn spawn_toy(&mut self, srv: &mut Server, admin: u32, asset: u32, kind: Kind, pose: Pose, scale: Vec3) -> Option<u32> {
        let (meta, _) = crate::death::prefab_meta(asset)?;
        let prefab = &data().toys[&asset];
        let (shapes, interactable) = self.toy_shapes(prefab, &kind, pose, scale);
        let handles = self.layout.scene.insert_shapes(shapes, interactable);
        let (position, rotation) = (pose.translation.vector.into(), pose.rotation.coords.into());
        self.layout.pending = Some(vec![Component::new(Toy { position, rotation, scale, smoothing: 0, kind })]);
        let mut identity = Identity::new(asset, 0, meta)
            .with_transform(position, rotation)
            .named(format!("{}(Clone)", prefab.name));
        identity.scale = scale;
        let net = srv.spawn(identity, None, self);
        self.toys.live.insert(net, Live { asset, pose, handles, admin, target: (10, 0) });
        Some(net)
    }

    /// The colliders of a toy with their layers, and whether they carry an
    /// InteractableCollider.
    fn toy_shapes(&self, prefab: &Prefab, kind: &Kind, root: Pose, scale: Vec3) -> (Vec<(Pose, SharedShape, usize)>, bool) {
        const INTERACTABLE_LAYER: usize = 9;
        let [x, y, z] = scale.map(f32::abs);
        let mut shapes: Vec<(Pose, SharedShape, usize)> = match *kind {
            Kind::Primitive { shape, flags, .. } if flags & 1 != 0 => {
                primitive_shape(shape, scale).map(|s| (root, s, 0)).into_iter().collect()
            }
            Kind::Interactable { shape, .. } => {
                let shape = match shape {
                    0 => SharedShape::cuboid(x / 2., y / 2., z / 2.),
                    1 => SharedShape::ball(x.max(y).max(z) / 2.),
                    2 => {
                        let r = x.max(z) / 2.;
                        SharedShape::capsule_y((y - r).max(0.), r)
                    }
                    _ => return (Vec::new(), true),
                };
                let mut shapes = vec![(root, shape, INTERACTABLE_LAYER)];
                retain_in_reach(&mut shapes);
                return (shapes, true);
            }
            Kind::Capybara { collisions: false } => Vec::new(),
            _ => prefab
                .colliders
                .iter()
                .filter_map(|(at, turn, shape, layer, _)| {
                    let local = crate::layout::geometry::pose(at.map(|v| v * scale[0]), *turn);
                    Some((root * local, scaled(shape, scale[0]).cook()?, *layer))
                })
                .collect(),
        };
        retain_in_reach(&mut shapes);
        (shapes, false)
    }

    /// DestroyToyCommand.
    fn destroy_toy(&mut self, srv: &mut Server, id: Option<u32>, args: &[&str]) -> Reply {
        let net: u32 = args
            .first()
            .and_then(|a| a.trim().parse().ok())
            .ok_or("Failed to parse NetID of the toy to destroy.")?;
        let toy = self.toys.live.get(&net).ok_or_else(|| format!("{net} is not a valid toy NetID."))?;
        let name = command_name(toy.asset);
        let sender = self.sender_name(id);
        let text = format!("{sender} removed admin toy: {name} ({net}).");
        self.logs.add(Module::Administrative, Type::GameChanging, &text);
        srv.destroy(net, self);
        Ok(format!("Toy {net} successfully removed."))
    }

    /// The colliders, 079 camera and waypoint of a destroyed toy.
    pub(crate) fn toy_destroyed(&mut self, net: u32) {
        let Some(toy) = self.toys.live.remove(&net) else {
            return;
        };
        self.layout.scene.remove(&toy.handles);
        self.toys.visualized.retain(|v| v.1 != net);
        match self.get::<Toy>(net, 0).map(|t| &t.kind) {
            Some(&Kind::Camera { id, .. }) => self.layout.remove_camera(id),
            Some(&Kind::Waypoint { id, .. }) => self.layout.remove_toy_waypoint(id),
            _ => {}
        }
    }

    /// VisualizeCollidersCommand.
    fn visualize_colliders(&mut self, srv: &mut Server, id: Option<u32>) -> Reply {
        let id = id.ok_or("You must be in-game to use this command!")?;
        if !self.current_role(id).is_some_and(|r| r.role.is_alive()) {
            return Err("You need to be alive to run this command!".into());
        }
        let position = srv.identity(id).map(|i| i.position).unwrap_or_default();
        let room = self.layout.room_at(position).ok_or("Current room not found.")?;
        let shown: Vec<u32> = self.toys.visualized.iter().filter(|v| v.0 == room).map(|v| v.1).collect();
        if !shown.is_empty() {
            for net in shown {
                srv.destroy(net, self);
            }
            return Ok("Colliders visualization turned off.".into());
        }
        let boxes = self.layout.scene.room_boxes(room);
        let count = boxes.len();
        for (layer, pose, size) in boxes {
            // LayerToColor.
            let [r, g, b] = match layer {
                0 => [1., 0., 0.],
                16 => [0., 1., 0.],
                14 => [0., 0., 1.],
                29 => [0., 1., 1.],
                1 => [0.; 3],
                _ => [1.; 3],
            };
            let kind = Kind::Primitive { shape: CUBE, color: [r, g, b, 0.7], flags: 2 };
            if let Some(net) = self.spawn_toy(srv, id, PRIMITIVE, kind, pose, size) {
                self.toys.visualized.push((room, net));
            }
        }
        Ok(format!("Successfully visualized {count} box colliders."))
    }

    /// The ShootingTarget whose IDestructible owns a collider.
    /// Mice count as targets.
    pub(crate) fn target_of(&self, collider: ColliderHandle) -> Option<u32> {
        if let Some(mouse) = self.mouse.as_ref().filter(|m| m.collider == collider) {
            return Some(mouse.net);
        }
        // The root BoxCollider is the first of the prefab.
        let mut live = self.toys.live.iter().filter(|(_, t)| t.handles.first() == Some(&collider));
        live.find(|(_, t)| data().toys[&t.asset].bullseye.is_some()).map(|(&net, _)| net)
    }
    /// ShootingTarget.CenterOfMass.
    pub(crate) fn target_center(&self, net: u32) -> Option<Vector<f32>> {
        let toy = self.toys.live.get(&net)?;
        Some((toy.pose * Point::from(data().toys[&toy.asset].bullseye?)).coords)
    }
    /// Shooting targets whose root collider is within `radius` of a point.
    pub(crate) fn targets_in_sphere(&self, center: Vector<f32>, radius: f32) -> Vec<u32> {
        let near = |handle: &ColliderHandle| {
            let c = &self.layout.scene.colliders[*handle];
            c.shape().distance_to_point(c.position(), &center.into(), true) <= radius
        };
        let targets = self.toys.live.iter().filter(|(net, _)| self.target_center(**net).is_some());
        let mut nets: Vec<u32> =
            targets.filter(|(_, t)| t.handles.first().is_some_and(near)).map(|(&net, _)| net).collect();
        nets.sort_unstable();
        nets
    }

    /// ShootingTarget.Damage.
    pub(crate) fn damage_target(&mut self, srv: &mut Server, net: u32, handler: &DamageHandler, hit: Vector<f32>) -> bool {
        if self.mouse.as_ref().is_some_and(|m| m.net == net) {
            return self.hit_mouse(srv, handler.attacker.hub.filter(|_| handler.kind.has_attacker()));
        }
        let Some(center) = self.target_center(net) else {
            return false;
        };
        let attacker = handler.attacker.hub.filter(|_| handler.kind.has_attacker());
        let Some((attacker, position)) = attacker.and_then(|id| Some((id, srv.identity(id)?.position))) else {
            return false;
        };
        let (player, toy) = (Player(attacker), api::Toy(net));
        let asked = ask!(self, srv, ShootingTargetDamaging { player, toy, amount: handler.damage });
        let Some(amount) = asked.map(|e| e.amount) else { return false };
        let handler = &DamageHandler { damage: amount, ..handler.clone() };
        let mut w = NetworkWriter::new();
        w.write_f32(handler.damage);
        w.write_f32((Vector::from(position) - center).norm());
        w.write_vector3(hit.into());
        handler.write(&mut w, &|hub| self.player_id(hub));
        let everyone = self.get::<Toy>(net, 0).is_some_and(|t| t.kind == Kind::Target { sync: true });
        let hash = function_hash(RECEIVE_DATA);
        for (&id, session) in &self.sessions {
            if everyone || id == attacker {
                srv.send_target_rpc(Some(session.conn), net, 0, hash, w.as_slice(), RELIABLE);
            }
        }
        tell!(self, srv, ShootingTargetDamaged { player, toy, amount });
        true
    }

    /// The ServerInteract overrides.
    pub(crate) fn interact_toy(&mut self, srv: &mut Server, id: u32, net: u32, collider: u8) -> bool {
        const REMOVE: u8 = 5;
        const GLOBAL_RESULTS: u8 = 6;
        let Some(toy) = self.toys.live.get(&net) else {
            return false;
        };
        let Some(&button) = data().toys[&toy.asset].buttons.get(&collider) else {
            return true;
        };
        let point = toy.pose * Point::from(button);
        if !self.verify_facility_interaction(srv, id, point.coords.into()) {
            return true;
        }
        match self.get::<Toy>(net, 0).map(|t| t.kind.clone()) {
            Some(Kind::Interactable { duration, .. }) => {
                // `!(InteractionDuration > 0f)`, true for NaN.
                let (player, toy) = (Player(id), api::Toy(net));
                if duration.partial_cmp(&0.) != Some(std::cmp::Ordering::Greater)
                    && allowed!(self, srv, PlayerInteractingToy { player, toy })
                {
                    self.toy_event(srv, id, net, "OnInteraction");
                    tell!(self, srv, PlayerInteractedToy { player, toy });
                }
            }
            Some(Kind::Target { sync }) if self.sessions[&id].permissions & (1 << FACILITY_MANAGEMENT) != 0 => {
                match collider {
                    REMOVE => srv.destroy(net, self),
                    GLOBAL_RESULTS => self.edit::<Toy>(net, 0, 1 << DERIVED).kind = Kind::Target { sync: !sync },
                    _ if sync => self.target_button(srv, net, collider),
                    _ => {}
                }
            }
            _ => {}
        }
        true
    }

    /// ShootingTarget.UseButton and RpcSendInfo.
    fn target_button(&mut self, srv: &mut Server, net: u32, button: u8) {
        let (hp, reset) = &mut self.toys.live.get_mut(&net).unwrap().target;
        match button {
            0 => *hp = (*hp * 2).clamp(1, 256),
            1 => *hp /= 2,
            2 => *reset = (*reset + 1).min(10),
            3 => *reset = (*reset - 1).max(0),
            _ => {}
        }
        let mut w = NetworkWriter::new();
        w.write_i32(*hp);
        w.write_i32(*reset);
        srv.send_rpc(net, 0, function_hash(SEND_INFO), w.as_slice(), RELIABLE, true);
    }

    /// The handlers InvisibleInteractableToy.OnSpawned subscribes.
    pub(crate) fn toy_event(&mut self, srv: &mut Server, id: u32, net: u32, event: &str) {
        let Some(admin) = self.toys.live.get(&net).map(|t| t.admin) else {
            return;
        };
        let name = srv.identity(id).map_or("", |i| i.name.as_str());
        let player = self.player_id(id).unwrap_or_default();
        let text = format!("ReferenceHub (Name='{name}', NetID='{id}', PlayerID='{player}') triggered {event}");
        #[cfg(test)]
        self.toys.events.push(text.clone());
        self.game_console(srv, admin, &text, "green");
    }
    /// InvisibleInteractableToy: the search time and whether it is locked.
    pub(crate) fn searchable_toy(&self, net: u32) -> Option<(f32, bool)> {
        match self.get::<Toy>(net, 0)?.kind {
            Kind::Interactable { duration, locked, .. } => Some((duration, locked)),
            _ => None,
        }
    }
}

/// Leaves out the colliders that an extreme scale made too large.
fn retain_in_reach(shapes: &mut Vec<(Pose, SharedShape, usize)>) {
    shapes.retain(|(at, shape, _)| {
        let bounds = shape.compute_aabb(at);
        in_reach(&bounds.mins) && in_reach(&bounds.maxs)
    });
}

/// Uniformly scaled prefab shapes.
fn scaled(shape: &Shape, scale: f32) -> Shape {
    match shape {
        Shape::Box(half) => Shape::Box(half.map(|v| v * scale.abs())),
        Shape::Sphere(r) => Shape::Sphere(r * scale.abs()),
        Shape::Capsule(axis, half, r) => Shape::Capsule(*axis, half * scale.abs(), r * scale.abs()),
        Shape::Hull(points) => Shape::Hull(points.iter().map(|p| p.map(|v| v * scale)).collect()),
    }
}

#[cfg(test)]
mod tests;
