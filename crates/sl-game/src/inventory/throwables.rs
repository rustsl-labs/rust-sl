//! ThrowableItem and ThrowableNetworkHandler: begin, cancel and confirm
//! requests, ServerThrow with the camera-relative launch vector, the throw
//! audio broadcast and the pulled-pin drop in OnRemoved.
use crate::HashMap;
use crate::movement::bodies::Cue;
use super::{pickups::Info, template, ItemType, World, INVENTORY};
use crate::templates::Curve;
use rapier3d::{
    na::{Quaternion, UnitQuaternion},
    prelude::Vector,
};
use serde::Deserialize;
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, NetworkReader, NetworkWriter};
use sl_plugin::api::{self, Pickup, Player};

const AUDIO: &str =
    "InventorySystem.Items.ThrowableProjectiles.ThrowableNetworkHandler+ThrowableItemAudioMessage";
const CANCELLATION: &str = "InventorySystem.Items.ThrowableProjectiles.ThrowableNetworkHandler+ThrowableItemCancellationMessage";
/// ThrowableItem.ServerTimeTolerance for remote owners.
const TOLERANCE: f64 = 0.8;
/// ThrowableNetworkHandler.MaxPlayerSpeed.
const MAX_PLAYER_SPEED: f32 = 10.;

/// ThrowableNetworkHandler.RequestType.
pub(crate) mod request {
    pub const BEGIN: u8 = 0;
    pub const WEAK: u8 = 1;
    pub const FULL: u8 = 2;
    pub const CANCEL: u8 = 3;
    #[allow(dead_code)]
    pub const INSPECT: u8 = 4;
}

/// ThrowableItem.ProjectileSettings.
#[derive(Deserialize, Clone, Copy)]
pub(crate) struct Settings {
    pub velocity: f32,
    pub upwards: f32,
    #[allow(dead_code)]
    pub trigger: f32,
    pub torque: [f32; 3],
}

#[derive(Deserialize)]
pub(crate) struct Explosion {
    pub radius: f32,
    pub scp: f32,
    pub damage: Curve,
    pub effect: Curve,
    pub door: Curve,
    pub burned: f32,
    pub deafened: f32,
    pub concussed: f32,
    pub minimal: f32,
    pub force: f32,
    pub lift: f32,
    pub hume: f32,
}

#[derive(Deserialize)]
pub(crate) struct Flash {
    pub blind: f32,
    pub blinding: Curve,
    pub away: Curve,
    pub deafen: Curve,
    pub away_deafen: Curve,
    pub surface: f32,
    pub blur: f32,
    pub minimal: f32,
}

#[derive(Deserialize)]
pub(crate) struct Scp018 {
    pub radius: f32,
    pub max: f32,
    pub bounce: f32,
    pub activation: f32,
    pub damage: Curve,
    pub door: f32,
    pub scp: f32,
    pub ff: f32,
    pub hitreg: f32,
    pub flyby: f32,
}

/// The ThrownProjectile prefab referenced by ThrowableItem.Projectile.
#[derive(Deserialize)]
pub(crate) struct Projectile {
    pub cls: String,
    pub asset: u32,
    pub collider: Option<f32>,
    pub fuse: Option<f32>,
    pub explosion: Option<Explosion>,
    pub flash: Option<Flash>,
    pub scp018: Option<Scp018>,
    pub lockdown: Option<f32>,
    pub flyby: Option<super::snowballs::Flyby>,
}

#[derive(Deserialize)]
pub(crate) struct Throwable {
    pub weak: Settings,
    pub full: Settings,
    /// SnowballItem._cookedSettings.
    pub cooked: Option<Settings>,
    pub anim: f32,
    pub cancel: f32,
    pub pin: f32,
    pub post: f32,
    pub repickupable: bool,
    #[allow(dead_code)]
    pub inspect: bool,
    pub projectile: Option<Projectile>,
}

pub(crate) fn throwable(kind: ItemType) -> Option<&'static Throwable> {
    template(kind)?.throwable.as_ref()
}

/// ThrowableItemRequestMessage.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Request {
    pub serial: u16,
    pub kind: u8,
    pub rotation: [i8; 4],
    /// RelativePosition waypoint and axes.
    pub position: (u8, [i16; 3]),
    pub velocity: [f32; 3],
}

/// ThrowableNetworkHandler.DeserializeRequestMsg.
pub(crate) fn read_request(r: &mut NetworkReader<'_>) -> sl_mirror::Result<Request> {
    let serial = r.read_u16()?;
    let kind = r.read_u8()?;
    let mut msg = Request {
        serial,
        kind,
        rotation: [0; 4],
        position: (0, [0; 3]),
        velocity: [0.; 3],
    };
    if matches!(kind, request::WEAK | request::FULL) {
        for c in &mut msg.rotation {
            *c = r.read_i8()?;
        }
        let waypoint = r.read_u8()?;
        let mut axes = [0; 3];
        if waypoint != 0 {
            for a in &mut axes {
                *a = r.read_i16()?;
            }
        }
        msg.position = (waypoint, axes);
        for v in &mut msg.velocity {
            *v = r.read_f32()?;
        }
    }
    Ok(msg)
}

/// Per-instance ThrowableItem state.
#[derive(Default, Clone, Copy, Debug)]
pub(crate) struct State {
    /// ThrowStopwatch start while running.
    throw: Option<f64>,
    /// CancelStopwatch start while running.
    cancel: Option<f64>,
    /// _alreadyFired.
    fired: bool,
    /// _destroyTime (zero while not pending removal).
    destroy: f64,
}

#[derive(Default)]
pub(crate) struct Throwables {
    pub(super) items: HashMap<u16, State>,
    /// Live ThrownProjectile instances by net id.
    pub(super) projectiles: HashMap<u32, super::projectiles::Live>,
    /// TimedGrenadePickup._replaceNextFrame with the triggering attacker.
    pub(super) chain: Vec<(u32, crate::damage::Footprint)>,
    /// DoorVariant.UnlockLater: door, due time and DoorLockReason.
    pub(super) unlocks: Vec<(usize, f64, u16)>,
    /// Time.timeSinceLevelLoad, advanced by the throwable update.
    pub(super) time: f64,
    /// SnowballItem.StartCookingTimes and ThrownCooked, by serial.
    pub(super) cooking: HashMap<u16, f64>,
    pub(super) cooked: crate::HashSet<u16>,
}

/// ThrowableNetworkHandler.GetLimitedVelocity.
fn limited(v: Vector<f32>) -> Vector<f32> {
    let m = v.norm();
    if m > MAX_PLAYER_SPEED {
        v / m * MAX_PLAYER_SPEED
    } else {
        v
    }
}

fn finite(v: [f32; 3]) -> Option<Vector<f32>> {
    v.iter().all(|c| c.is_finite()).then(|| Vector::from(v))
}

impl World {
    fn throw_state(&self, serial: u16) -> State {
        self.inventory
            .throwables
            .items
            .get(&serial)
            .copied()
            .unwrap_or_default()
    }
    fn scaled_elapsed(&self, id: u32, start: Option<f64>) -> f64 {
        let intensity = self
            .get::<crate::state::PlayerEffectsController>(id, 2)
            .map_or(0, |e| e.values[super::SCP1853]);
        // Scp1853.ItemUsageSpeedMultiplier, with a maximum 40% boost.
        let speed = if intensity == 0 {
            1.
        } else {
            let danger = (intensity / 4).saturating_sub(1);
            1. + (0.2 + f64::from(danger) * 0.1).min(0.4)
        };
        start.map_or(0., |s| (self.inventory.throwables.time - s) * speed)
    }
    /// ThrowableItem.ReadyToThrow for a remote owner.
    fn ready_to_throw(&self, id: u32, serial: u16, data: &Throwable) -> bool {
        self.scaled_elapsed(id, self.throw_state(serial).throw) >= TOLERANCE * f64::from(data.anim)
    }
    fn ready_to_cancel(&self, id: u32, serial: u16, data: &Throwable) -> bool {
        self.scaled_elapsed(id, self.throw_state(serial).cancel)
            >= TOLERANCE * f64::from(data.cancel)
    }

    /// ThrowableItem.PendingRemoval.
    pub(super) fn throwable_pending_removal(&self, serial: u16) -> bool {
        self.throw_state(serial).destroy > 0.
    }

    /// ThrowableItem.AllowHolster.
    pub(super) fn throwable_allow_holster(&self, id: u32, serial: u16, kind: ItemType) -> bool {
        let Some(data) = throwable(kind) else {
            return true;
        };
        let state = self.throw_state(serial);
        if state.throw.is_some() {
            return false;
        }
        state.cancel.is_none() || self.ready_to_cancel(id, serial, data)
    }

    fn throw_audio(&self, srv: &mut Server, serial: u16, kind: u8) {
        self.animation_cue(Cue::Throw(serial, kind));
        let mut w = NetworkWriter::with_capacity(5);
        w.write_u16(const { message_id(AUDIO) });
        w.write_u16(serial);
        w.write_u8(kind);
        self.send_authenticated(srv, &w);
    }

    /// ThrowableNetworkHandler.ServerProcessRequest.
    pub(crate) fn receive_throwable(&mut self, srv: &mut Server, id: u32, msg: Request) {
        if self
            .current_role(id)
            .is_some_and(|r| r.role == crate::roles::RoleTypeId::Scp3114)
        {
            return;
        }
        let held = self
            .get::<super::Inventory>(id, INVENTORY as usize)
            .map_or(0, |i| i.item.1);
        if held != msg.serial || msg.serial == 0 {
            return;
        }
        let Some(item) = self
            .inventory(id)
            .and_then(|inv| inv.items.get(msg.serial))
            .copied()
        else {
            return;
        };
        let Some(data) = throwable(item.kind) else {
            return;
        };
        match msg.kind {
            request::BEGIN => self.throw_initiation(srv, id, msg.serial, item.kind),
            request::CANCEL => self.throw_cancellation(srv, id, msg.serial, item.kind),
            request::WEAK | request::FULL => {
                self.throw_confirmation(srv, id, msg, item.kind, data);
            }
            _ => {}
        }
        self.cook_snowball(msg.serial, item.kind, msg.kind);
    }

    /// ThrowableItem.ServerProcessCancellation.
    pub(crate) fn throw_cancellation(&mut self, srv: &mut Server, id: u32, serial: u16, kind: ItemType) {
        let Some(data) = throwable(kind) else {
            return;
        };
        let state = self.throw_state(serial);
        if !self.ready_to_throw(id, serial, data) || state.fired || state.cancel.is_some() || data.cancel <= 0. {
            return;
        }
        let now = self.inventory.throwables.time;
        let state = self.inventory.throwables.items.entry(serial).or_default();
        state.cancel = Some(now);
        state.throw = None;
        self.cook_snowball(serial, kind, request::CANCEL);
        self.throw_audio(srv, serial, request::CANCEL);
    }

    /// ThrowableItem.ServerProcessInitiation.
    fn throw_initiation(&mut self, srv: &mut Server, id: u32, serial: u16, kind: ItemType) {
        if !self.throwable_allow_holster(id, serial, kind)
            || self.has_block(id, crate::blockers::blocked::ITEM_PRIMARY_ACTION)
            || self.item_speed_multiplier(id, kind) <= 0.
        {
            return;
        }
        let now = self.inventory.throwables.time;
        let state = self.inventory.throwables.items.entry(serial).or_default();
        state.throw.get_or_insert(now);
        state.cancel = None;
        self.throw_audio(srv, serial, request::BEGIN);
    }

    /// ThrowableItem.ServerProcessThrowConfirmation.
    fn throw_confirmation(
        &mut self,
        srv: &mut Server,
        id: u32,
        msg: Request,
        kind: ItemType,
        data: &'static Throwable,
    ) {
        if self.throw_state(msg.serial).fired || !self.ready_to_throw(id, msg.serial, data) {
            return;
        }
        let Some((camera, _)) = self.camera_pose(srv, id) else {
            return;
        };
        // Owner.GenerateTracerBounds(0.1) encapsulating the camera 0.2 s ahead.
        let ahead = camera + self.hub_velocity(id) * 0.2;
        let (mut lo, mut hi) = self.tracer_bounds(srv, id, 0.1);
        for p in [camera, ahead] {
            for i in 0..3 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        let claim = self
            .layout
            .absolute(msg.position.0, msg.position.1.map(|v| f32::from(v) / 256.))
            .map_or(camera, Vector::from);
        let start: Vector<f32> =
            Vector::from(std::array::from_fn(|i| crate::clamp(claim[i], lo[i], hi[i])));
        let [x, y, z, w] = msg.rotation.map(|c| f32::from(c) / 127.);
        let q = Quaternion::new(w, x, y, z);
        let rotation = if q.norm_squared() > 1e-8 {
            UnitQuaternion::new_normalize(q)
        } else {
            UnitQuaternion::identity()
        };
        let (player, item) = (Player(id), api::Item(msg.serial.into()));
        let full_force = msg.kind == request::FULL;
        let Some(asked) = ask!(self, srv, PlayerThrowingProjectile { player, item, kind, full_force }) else {
            self.deny_throw(srv, id, msg.serial);
            return;
        };
        let full = asked.full_force;
        let cooked = data.cooked.filter(|_| self.throws_cooked(self.throw_state(msg.serial).throw));
        let settings = if full { cooked.unwrap_or(data.full) } else { data.weak };
        let velocity = limited(finite(msg.velocity).unwrap_or_else(Vector::zeros));
        let thrown = self.server_throw(
            srv,
            id,
            msg.serial,
            kind,
            (start, rotation),
            settings.velocity,
            settings.upwards,
            Vector::from(settings.torque),
            velocity,
        );
        let Some(net) = thrown else {
            self.deny_throw(srv, id, msg.serial);
            return;
        };
        self.throw_audio(srv, msg.serial, if full { request::FULL } else { request::WEAK });
        tell!(self, srv, PlayerThrewProjectile { player, pickup: Pickup(net), kind, full_force: full });
    }

    /// ThrowableItem.ServerThrow.
    #[allow(clippy::too_many_arguments)]
    fn server_throw(
        &mut self,
        srv: &mut Server,
        id: u32,
        serial: u16,
        kind: ItemType,
        (position, rotation): (Vector<f32>, UnitQuaternion<f32>),
        force: f32,
        upwards: f32,
        torque: Vector<f32>,
        start_velocity: Vector<f32>,
    ) -> Option<u32> {
        let data = throwable(kind)?;
        let now = self.inventory.throwables.time;
        if self.throw_state(serial).fired {
            return None;
        }
        let projectile = data.projectile.as_ref()?;
        let info = Info {
            kind,
            serial,
            weight: template(kind).map_or(1., |t| t.weight),
            flags: if data.repickupable { 0 } else { Info::LOCKED },
        };
        let net = self.spawn_pickup_prefab(
            srv,
            projectile.asset,
            info,
            position.into(),
            super::pickups::components(&rotation),
            |_| {},
        )?;
        let state = self.inventory.throwables.items.entry(serial).or_default();
        state.destroy = now + f64::from(data.post);
        state.fired = true;
        // GetCameraVector: forward plus the upward factor scaled by how level the camera is.
        let forward = rotation * Vector::z();
        let up = rotation * Vector::y();
        let level = 1. - forward.dot(&Vector::y()).abs();
        let velocity = (forward + up * upwards * level) * force + start_velocity;
        let owner = self.footprint(id);
        if let Some(body) = self.inventory.pickups.bodies.get_mut(&net) {
            body.previous_owner = Some(id);
            body.velocity = velocity;
            body.angular = torque;
            body.wake();
        }
        self.launch(srv, net, velocity);
        self.projectile_thrown(srv, net, owner);
        let text = format!("{} threw {kind:?}.", self.logged_name(id));
        self.log(crate::server_logs::Module::Throwable, crate::server_logs::Type::GameEvent, &text);
        Some(net)
    }

    /// A projectile that flies without anybody throwing it.
    pub(crate) fn throw_projectile(
        &mut self,
        srv: &mut Server,
        (kind, serial): (ItemType, u16),
        position: [f32; 3],
        velocity: Vector<f32>,
        owner: Option<u32>,
        fuse: Option<f32>,
    ) -> Option<u32> {
        let data = throwable(kind)?;
        let asset = data.projectile.as_ref()?.asset;
        let flags = if data.repickupable { 0 } else { Info::LOCKED };
        let info = Info { kind, serial, weight: template(kind).map_or(1., |t| t.weight), flags };
        let net = self.spawn_pickup_prefab(srv, asset, info, position, [0., 0., 0., 1.], |_| {})?;
        if let Some(body) = self.inventory.pickups.bodies.get_mut(&net) {
            body.previous_owner = owner;
            body.velocity = velocity;
            body.wake();
        }
        self.launch(srv, net, velocity);
        let footprint = owner.map_or_else(crate::damage::Footprint::default, |id| self.footprint(id));
        self.projectile_thrown(srv, net, footprint);
        if let Some(seconds) = fuse {
            self.set_fuse(srv, net, seconds);
        }
        Some(net)
    }

    /// ThrowableItem.OnRemoved: a pulled pin turns the dropped pickup into a live projectile.
    /// Returns true when the pickup was replaced.
    pub(super) fn throwable_removed(
        &mut self,
        srv: &mut Server,
        id: u32,
        serial: u16,
        kind: ItemType,
        pickup: u32,
    ) -> bool {
        let Some(data) = throwable(kind) else {
            return false;
        };
        let state = self.throw_state(serial);
        if state.fired {
            return false;
        }
        if self.scaled_elapsed(id, state.throw) < f64::from(data.pin) {
            // Thrown projectile pickups (SCP-018, SCP-2176) inherit the owner velocity.
            let velocity = self.hub_velocity(id);
            let owner = self.footprint(id);
            if let Some(live) = self.inventory.throwables.projectiles.get_mut(&pickup) {
                live.owner = owner;
                if let Some(body) = self.inventory.pickups.bodies.get_mut(&pickup) {
                    body.velocity = velocity;
                }
            }
            return false;
        }
        let velocity = self.hub_velocity(id);
        let pose = self
            .camera_pose(srv, id)
            .unwrap_or_else(|| (Vector::zeros(), UnitQuaternion::identity()));
        // ServerThrow(0, 0, velocity, zero): the owner velocity lands in the torque slot.
        self.server_throw(
            srv,
            id,
            serial,
            kind,
            pose,
            0.,
            0.,
            velocity,
            Vector::zeros(),
        );
        let mut info = self.pickup(pickup).map(|p| p.info);
        if let Some(info) = info.as_mut() {
            info.flags |= Info::LOCKED;
            self.set_pickup_info(pickup, *info);
        }
        self.destroy_pickup(srv, pickup);
        true
    }

    /// ThrowableItem.UpdateServer for equipped throwables pending removal.
    pub(crate) fn update_throwables(&mut self, srv: &mut Server, ids: &[u32], dt: f32) {
        self.inventory.throwables.time += f64::from(dt);
        if self.inventory.throwables.items.is_empty() {
            return;
        }
        let now = self.inventory.throwables.time;
        for &id in ids {
            let held = self
                .get::<super::Inventory>(id, INVENTORY as usize)
                .map_or(0, |i| i.item.1);
            let destroy = self
                .inventory
                .throwables
                .items
                .get(&held)
                .map_or(0., |s| s.destroy);
            if destroy != 0. && now >= destroy {
                self.server_remove_item(srv, id, held);
            }
        }
    }

    /// The instance left the inventory: its stopwatches go with it.
    pub(super) fn forget_throwable(&mut self, serial: u16) {
        self.inventory.throwables.items.remove(&serial);
    }

    /// Writes ThrowableItemCancellationMessage (LabApi denial hook).
    fn deny_throw(&self, srv: &mut Server, id: u32, serial: u16) {
        if let Some(session) = self.sessions.get(&id) {
            let mut w = NetworkWriter::with_capacity(4);
            w.write_u16(const { message_id(CANCELLATION) });
            w.write_u16(serial);
            srv.send_bytes(session.conn, w.as_slice(), RELIABLE);
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{roles::RoleTypeId, test_support::Lobby};

    pub(crate) async fn holding(kind: ItemType) -> (Lobby, u32, u32, u16) {
        let mut l = Lobby::new(
            2,
            sl_config::GameConfig {
                spawn_protect_enabled: false,
                ..Default::default()
            },
        )
        .await;
        let (a, b) = (l.players[0], l.players[1]);
        l.set_role(a, RoleTypeId::ClassD);
        l.set_role(b, RoleTypeId::ClassD);
        let serial = l.world.server_add_item(&mut l.server, a, kind).unwrap();
        l.world.cmd_select_item(&mut l.server, a, serial);
        l.drain();
        (l, a, b, serial)
    }

    pub(crate) fn tick(l: &mut Lobby, seconds: f32) {
        let ids = l.world.hub_ids();
        for _ in 0..(seconds / 0.02).round() as usize {
            l.world.update_throwables(&mut l.server, &ids, 0.02);
            l.world.update_pickups(&mut l.server, 0.02);
            l.world.update_projectiles(&mut l.server);
        }
    }

    pub(crate) fn confirm(l: &Lobby, id: u32, serial: u16, kind: u8) -> Request {
        let (camera, rotation) = l.world.camera_pose(&l.server, id).unwrap();
        let point = l.world.layout.relative(camera.into(), 0.).unwrap();
        let q = rotation.quaternion();
        Request {
            serial,
            kind,
            rotation: [q.i, q.j, q.k, q.w].map(|c| (c * 127.) as i8),
            position: (point.waypoint, point.relative.map(|v| (v * 256.) as i16)),
            velocity: [0.; 3],
        }
    }

    fn begin(serial: u16) -> Request {
        Request {
            serial,
            kind: request::BEGIN,
            rotation: [0; 4],
            position: (0, [0; 3]),
            velocity: [0.; 3],
        }
    }

    #[test]
    fn request_decodes_the_additional_throw_data() {
        assert!(matches!(
            read_request(&mut NetworkReader::new(&[7, 0, 0])),
            Ok(Request {
                serial: 7,
                kind: 0,
                ..
            })
        ));
        let mut bytes = vec![7, 0, 2, 0, 0, 0, 127, 33, 0, 1, 255, 255, 0, 2];
        for v in [1f32, 2., 3.] {
            bytes.extend(v.to_le_bytes());
        }
        let msg = read_request(&mut NetworkReader::new(&bytes)).unwrap();
        assert_eq!(msg.rotation, [0, 0, 0, 127]);
        assert_eq!(msg.position, (33, [256, -1, 512]));
        assert_eq!(msg.velocity, [1., 2., 3.]);
        assert!(read_request(&mut NetworkReader::new(&bytes[..12])).is_err());
    }

    #[tokio::test]
    async fn grenade_throw_spawns_a_fused_projectile_and_removes_the_item() {
        let (mut l, a, b, serial) = holding(ItemType::GrenadeHE).await;
        l.world.receive_throwable(&mut l.server, a, begin(serial));
        let [lo, hi] = serial.to_le_bytes();
        assert_eq!(&l.outgoing(b, AUDIO)[0][2..], &[lo, hi, 0]);
        // Too early: ReadyToThrow needs 0.8 × 1.1 s.
        let full = confirm(&l, a, serial, request::FULL);
        l.world.receive_throwable(&mut l.server, a, full);
        assert!(l.world.inventory.throwables.projectiles.is_empty());
        // Holstering is refused while the throw stopwatch runs.
        l.world.cmd_select_item(&mut l.server, a, 0);
        assert_eq!(
            l.world
                .get::<crate::state::Inventory>(a, 19)
                .unwrap()
                .item
                .1,
            serial
        );
        tick(&mut l, 0.9);
        l.drain();
        let full = confirm(&l, a, serial, request::FULL);
        l.world.receive_throwable(&mut l.server, a, full);
        let (&net, live) = l
            .world
            .inventory
            .throwables
            .projectiles
            .iter()
            .next()
            .unwrap();
        assert_eq!(live.owner.hub, Some(a));
        assert_eq!(l.server.identity(net).unwrap().asset_id, 427210814);
        let body = &l.world.inventory.pickups.bodies[&net];
        assert!(body.velocity.norm() > 10., "{body:?}");
        let pickup = l.world.pickup(net).unwrap();
        assert_eq!(
            (pickup.info.serial, pickup.info.weight, pickup.info.flags),
            (serial, 0.5, Info::LOCKED)
        );
        assert!(
            matches!(pickup.extra, super::super::pickups::Extra::Timed(t) if (t - l.server.local_time() - 3.5).abs() < 1e-6)
        );
        assert_eq!(&l.outgoing(b, AUDIO)[0][2..], &[lo, hi, 2]);
        // A second confirmation is ignored: one projectile only.
        let full = confirm(&l, a, serial, request::FULL);
        l.world.receive_throwable(&mut l.server, a, full);
        assert_eq!(l.world.inventory.throwables.projectiles.len(), 1);
        // _postThrownAnimationTime removes the item, the fuse detonates at 3.5 s.
        tick(&mut l, 0.72);
        assert!(l.world.inventory(a).unwrap().items.get(serial).is_none());
        l.drain();
        tick(&mut l, 2.8);
        assert!(l.world.inventory.throwables.projectiles.is_empty());
        assert!(l.server.identity(net).is_none());
        let effect = l.outgoing(b, "Utils.ExplosionUtils+GrenadeExplosionMessage");
        assert_eq!(effect.len(), 1);
        assert_eq!(effect[0][2], ItemType::GrenadeHE as u8);
    }

    #[tokio::test]
    async fn weak_flash_uses_camera_rotation_and_limited_velocity() {
        let (mut l, a, _, serial) = holding(ItemType::GrenadeFlash).await;
        l.world.receive_throwable(&mut l.server, a, begin(serial));
        tick(&mut l, 0.9);
        let mut msg = confirm(&l, a, serial, request::WEAK);
        msg.rotation = [0, 90, 0, 90];
        msg.velocity = [0., 0., 50.];
        l.world.receive_throwable(&mut l.server, a, msg);
        let (&net, body) = l.world.inventory.pickups.bodies.iter().next().unwrap();
        assert_eq!(l.server.identity(net).unwrap().asset_id, 2409733045);
        assert!((body.velocity - Vector::new(4., 2.8, 10.)).norm() < 0.001);
        assert_eq!(body.angular, Vector::new(-5., 0., 0.));
    }

    #[tokio::test]
    async fn cancelling_allows_holstering_after_the_cancel_animation() {
        let (mut l, a, b, serial) = holding(ItemType::GrenadeFlash).await;
        l.world.receive_throwable(&mut l.server, a, begin(serial));
        tick(&mut l, 0.9);
        l.drain();
        l.world.receive_throwable(
            &mut l.server,
            a,
            Request {
                kind: request::CANCEL,
                ..begin(serial)
            },
        );
        assert_eq!(l.outgoing(b, AUDIO)[0][4], request::CANCEL);
        l.world.cmd_select_item(&mut l.server, a, 0);
        assert_eq!(
            l.world
                .get::<crate::state::Inventory>(a, 19)
                .unwrap()
                .item
                .1,
            serial
        );
        tick(&mut l, 1.62);
        l.world.cmd_select_item(&mut l.server, a, 0);
        assert_eq!(
            l.world
                .get::<crate::state::Inventory>(a, 19)
                .unwrap()
                .item
                .1,
            0
        );
    }

    #[tokio::test]
    async fn dying_with_a_cooked_grenade_throws_it_with_zero_force() {
        let (mut l, a, _, serial) = holding(ItemType::GrenadeHE).await;
        l.world.receive_throwable(&mut l.server, a, begin(serial));
        tick(&mut l, 0.2);
        // AllowDropping refuses while equipped; death drops everything.
        l.world.cmd_drop_item(&mut l.server, a, serial, false);
        assert!(l.world.inventory(a).unwrap().items.get(serial).is_some());
        l.world
            .kill_player(&mut l.server, a, crate::damage::DamageHandler::warhead());
        assert!(l.world.inventory(a).unwrap().items.get(serial).is_none());
        let (&net, _) = l
            .world
            .inventory
            .throwables
            .projectiles
            .iter()
            .next()
            .unwrap();
        assert_eq!(l.world.inventory.pickups.bodies.len(), 1);
        assert_eq!(l.server.identity(net).unwrap().asset_id, 427210814);
        assert_eq!(l.world.inventory.pickups.bodies[&net].velocity.norm(), 0.);
    }
}
