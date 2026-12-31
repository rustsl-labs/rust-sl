//! SCP-106's pocket dimension: PocketCorroding, Corroding, PocketDimensionTeleport,
//! PocketDimensionGenerator, Scp106PocketExitFinder and Scp106PocketItemManager.
use crate::{HashMap, HashSet};
use crate::{
    damage::{translations, DamageHandler, Footprint, KILL},
    layout::{doors::Kind, geometry},
    roles::{RoleTypeId as Role, Team},
    state::PlayerEffectsController,
    World,
};
use sl_core::Server;
use sl_mirror::{message_id, NetworkWriter};
use sl_plugin::api::Player;

type Vec3 = [f32; 3];

/// PlayerEffectsController indices (see movement::providers::MovementEffect).
pub(crate) const CORRODING: usize = 10;
pub(crate) const POCKET_CORRODING: usize = 11;
const DISABLED: usize = 14;
const VITALITY: usize = 31;
const TRAUMATIZED: usize = 32;

/// RoomName.Pocket.
pub(crate) const POCKET_ROOM: u8 = 36;
/// The PocketDimensionTeleport SphereCollider: radius 3 under a 0.7274 lossy scale.
pub(crate) const TRIGGER_RADIUS: f32 = 3. * 0.727_449;
const DISABLED_DURATION: f32 = 10.;
const MIN_ALIVE_DURATION: f32 = 1.;
// PocketCorroding.
const STARTING_DAMAGE: f32 = 1.;
const DAMAGE_SCALING: f32 = 0.15;
const SPAWN_HEIGHT_OFFSET: f32 = 1.5;
pub(crate) const NON_TELEPORT_INTENSITY: u8 = 106;
// Corroding.
const CORRODING_DAMAGE: f32 = 2.1;
// Scp106PocketItemManager.
const RECYCLE_CHANCES: [f32; 3] = [0.5, 0.7, 1.];
const TIMER_RANGE: (f32, f32) = (90., 240.);
const WARNING_TIME: f64 = 3.;
const ROOF_RANGE: f32 = 30.;
const WARNING: &str = "PlayerRoles.PlayableScps.Scp106.Scp106PocketItemManager+WarningMessage";
// Scp106PocketExitFinder.
const MAX_DISTANCE_SQR: f32 = 750.;
const ZOMBIE_SQR_MODIFIER: f32 = 0.3;

pub(crate) struct Teleport {
    pub position: Vec3,
    pub exit: bool,
}

#[derive(Clone, Copy)]
struct Ticking {
    /// TickingEffectBase._timeTillTick.
    till_tick: f32,
    /// PocketCorroding._damagePerTick.
    damage: f32,
}

struct PocketItem {
    trigger: f64,
    remove: bool,
    warned: bool,
    drop: Vec3,
}

pub(crate) struct Pocket {
    pub teleports: Vec<Teleport>,
    /// PocketDimensionTeleport.DebugBool.
    pub debug: bool,
    pocket: HashMap<u32, Ticking>,
    /// PocketCorroding.CapturePosition.
    capture: HashMap<u32, Vec3>,
    /// PocketCorroding.ServerOverrideCapturePosition before Enabled runs here.
    capture_override: HashMap<u32, Vec3>,
    corroding: HashMap<u32, Ticking>,
    /// Corroding.AttackerHub.
    attackers: HashMap<u32, Footprint>,
    inside: HashSet<(u32, usize)>,
    items: HashMap<u32, PocketItem>,
    /// The version of the pickups that were last searched for new ones, and where the pocket was then.
    searched: Option<(u64, Option<Vec3>)>,
    /// PlayerRoleBase.ActiveTime.
    active: HashMap<u32, f32>,
    /// Scp106PocketItemManager.ValidPositionsNonAlloc keeps stale entries.
    valid: [Vec3; 64],
}
/// The pocket is the only room 200 m below the facility floors.
const POCKET_REACH: f32 = 50.;
impl Default for Pocket {
    fn default() -> Self {
        Self {
            teleports: Vec::new(),
            debug: false,
            pocket: HashMap::default(),
            capture: HashMap::default(),
            capture_override: HashMap::default(),
            corroding: HashMap::default(),
            attackers: HashMap::default(),
            inside: HashSet::default(),
            items: HashMap::default(),
            searched: None,
            active: HashMap::default(),
            valid: [[0.; 3]; 64],
        }
    }
}

fn sqr(a: Vec3, b: Vec3) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum()
}

/// Distance from a sphere center to the player's capsule axis.
fn touches(center: Vec3, mut position: Vec3, (height, radius, offset): (f32, f32, f32)) -> bool {
    position[1] -= offset;
    let half = (height - radius).max(0.);
    let y = crate::clamp(center[1], position[1] - half, position[1] + half);
    sqr(center, [position[0], y, position[2]]) < (TRIGGER_RADIUS + radius).powi(2)
}

impl Pocket {
    /// PocketCorroding.CapturePosition.
    pub(crate) fn capture_position(&self, id: u32) -> Option<Vec3> {
        self.capture.get(&id).copied()
    }
    pub(crate) fn override_capture(&mut self, id: u32, position: Vec3) {
        self.capture_override.insert(id, position);
    }
}

impl World {
    pub(crate) fn effect_intensity(&self, id: u32, index: usize) -> u8 {
        self.get::<PlayerEffectsController>(id, 2).map_or(0, |e| e.values[index])
    }

    fn set_effect(&mut self, id: u32, index: usize, intensity: u8) {
        if self.get::<PlayerEffectsController>(id, 2).is_some_and(|e| e.values[index] != intensity) {
            self.edit::<PlayerEffectsController>(id, 2, 1).change(index, intensity);
        }
    }

    /// `EnableEffect<T>()` without a duration: at least intensity 1, no timer.
    fn enable_permanent(&mut self, id: u32, index: usize) {
        let current = self.effect_intensity(id, index);
        self.set_effect(id, index, current.max(1));
    }

    /// Corroding with its AttackerHub, enabled for `duration` seconds.
    pub(crate) fn enable_corroding(&mut self, id: u32, attacker: Footprint, duration: f32) {
        self.pocket.attackers.insert(id, attacker);
        if let Some(e) = self.get::<PlayerEffectsController>(id, 2) {
            let intensity = e.values[CORRODING].max(1);
            self.edit::<PlayerEffectsController>(id, 2, 1).timed_state(CORRODING, intensity, duration);
        }
    }

    pub(crate) fn enable_pocket_corroding(&mut self, id: u32) {
        self.enable_permanent(id, POCKET_CORRODING);
    }

    /// The Pocket room (zone Other), placed once per map.
    pub(crate) fn pocket_origin(&self) -> Option<Vec3> {
        self.layout.room_position(POCKET_ROOM)
    }

    /// RoomUtils.TryGetRoom(...).Name == RoomName.Pocket.
    pub(crate) fn in_pocket(&self, position: Vec3) -> bool {
        self.pocket_origin().is_some_and(|o| (position[1] - o[1]).abs() < POCKET_REACH)
    }

    fn fpc_position(&self, srv: &Server, id: u32) -> Option<Vec3> {
        self.movement.active(id).then(|| srv.identity(id).map(|i| i.position)).flatten()
    }

    /// PocketCorroding.OnRoleChanged and PlayerRoleBase.ActiveTime reset.
    pub(crate) fn pocket_role_changed(&mut self, srv: &Server, id: u32) {
        self.pocket.active.insert(id, 0.);
        self.pocket.pocket.remove(&id);
        self.pocket.corroding.remove(&id);
        self.pocket.inside.retain(|&(p, _)| p != id);
        if let Some(position) = self.fpc_position(srv, id) {
            if self.in_pocket(position) {
                self.set_effect(id, POCKET_CORRODING, NON_TELEPORT_INTENSITY);
            }
        }
    }

    pub(crate) fn pocket_left(&mut self, id: u32) {
        let p = &mut self.pocket;
        p.active.remove(&id);
        p.pocket.remove(&id);
        p.capture.remove(&id);
        p.capture_override.remove(&id);
        p.corroding.remove(&id);
        p.attackers.remove(&id);
        p.inside.retain(|&(h, _)| h != id);
    }

    /// PocketCorroding.Enabled on the server.
    fn pocket_enabled(&mut self, srv: &mut Server, id: u32, intensity: u8) {
        self.pocket.pocket.insert(id, Ticking { till_tick: 1., damage: STARTING_DAMAGE });
        let (Some(position), Some(origin)) = (self.fpc_position(srv, id), self.pocket_origin()) else {
            return;
        };
        let player = Player(id);
        if !allowed!(self, srv, PlayerEnteringPocket { player }) {
            self.set_effect(id, POCKET_CORRODING, 0);
            self.pocket.pocket.remove(&id);
            self.pocket.capture_override.remove(&id);
            return;
        }
        let capture = self.pocket.capture_override.remove(&id).unwrap_or(position);
        self.pocket.capture.insert(id, capture);
        if intensity < NON_TELEPORT_INTENSITY {
            let target = [origin[0], origin[1] + SPAWN_HEIGHT_OFFSET, origin[2]];
            self.override_position(srv, id, target);
        }
        tell!(self, srv, PlayerEnteredPocket { player });
    }

    /// The effect Update loops of PocketCorroding and Corroding, the teleport
    /// triggers and Scp106PocketItemManager.Update.
    pub(crate) fn update_pocket(&mut self, srv: &mut Server, dt: f32) {
        for id in self.hub_ids() {
            if let Some(t) = self.pocket.active.get_mut(&id) {
                *t += dt;
            }
            self.tick_pocket_corroding(srv, id, dt);
            self.tick_corroding(srv, id, dt);
            self.pocket_triggers(srv, id);
        }
        self.update_pocket_items(srv);
    }

    fn tick_pocket_corroding(&mut self, srv: &mut Server, id: u32, dt: f32) {
        let intensity = self.effect_intensity(id, POCKET_CORRODING);
        let tracked = self.pocket.pocket.contains_key(&id);
        if intensity == 0 {
            if tracked {
                self.pocket.pocket.remove(&id);
            }
            return;
        }
        if !tracked {
            self.pocket_enabled(srv, id, intensity);
            return;
        }
        let t = self.pocket.pocket.get_mut(&id).unwrap();
        t.till_tick -= dt;
        if t.till_tick > 0. {
            return;
        }
        t.till_tick += 1.;
        let damage = t.damage;
        let in_pocket = srv.identity(id).is_some_and(|i| self.in_pocket(i.position));
        if in_pocket {
            self.deal_damage(srv, id, DamageHandler::universal(damage, translations::POCKET_DECAY));
            if let Some(t) = self.pocket.pocket.get_mut(&id) {
                t.damage += DAMAGE_SCALING;
            }
        } else {
            self.set_effect(id, POCKET_CORRODING, 0);
            self.pocket.pocket.remove(&id);
        }
    }

    fn tick_corroding(&mut self, srv: &mut Server, id: u32, dt: f32) {
        if self.effect_intensity(id, CORRODING) == 0 {
            self.pocket.corroding.remove(&id);
            return;
        }
        let t = self.pocket.corroding.entry(id).or_insert(Ticking { till_tick: 1., damage: 0. });
        t.till_tick -= dt;
        if t.till_tick > 0. {
            return;
        }
        t.till_tick += 1.;
        // `AttackerHub == null` once the attacker disconnected.
        let Some(attacker) = self.pocket.attackers.get(&id).cloned() else { return };
        if !attacker.hub.is_some_and(|h| self.sessions.contains_key(&h)) {
            return;
        }
        if self.effect_intensity(id, VITALITY) != 0 {
            return;
        }
        self.deal_damage(srv, id, DamageHandler::scp(attacker, CORRODING_DAMAGE, translations::POCKET_DECAY));
    }

    /// PocketDimensionTeleport.OnTriggerEnter.
    fn pocket_triggers(&mut self, srv: &mut Server, id: u32) {
        let alive = self.current_role(id).is_some_and(|r| r.role.is_alive());
        let position = if alive { self.fpc_position(srv, id) } else { None };
        let at = position.and_then(|p| Some((p, self.hub_body(id)?)));
        for i in 0..self.pocket.teleports.len() {
            let inside = at.is_some_and(|(p, body)| touches(self.pocket.teleports[i].position, p, body));
            let entered = if inside { self.pocket.inside.insert((id, i)) } else {
                // Nobody is in one of them nearly all the time.
                if !self.pocket.inside.is_empty() {
                    self.pocket.inside.remove(&(id, i));
                }
                false
            };
            if !entered || self.pocket.active.get(&id).copied().unwrap_or(0.) < MIN_ALIVE_DURATION {
                continue;
            }
            let exit = self.pocket.teleports[i].exit;
            let success = exit && !self.warhead.detonated || self.pocket.debug;
            let Some(asked) = ask!(self, srv, PlayerLeavingPocket { player: Player(id), success }) else {
                return;
            };
            if asked.success {
                self.pocket_exit(srv, id);
            } else {
                self.pocket_kill(srv, id);
            }
            tell!(self, srv, PlayerLeftPocket { player: Player(id), success: asked.success });
            return;
        }
    }

    /// PocketDimensionTeleport.Kill.
    fn pocket_kill(&mut self, srv: &mut Server, id: u32) {
        self.deal_damage(srv, id, DamageHandler::universal(KILL, translations::POCKET_DECAY));
    }

    /// PocketDimensionTeleport.Exit.
    pub(crate) fn pocket_exit(&mut self, srv: &mut Server, id: u32) {
        if !self.movement.active(id) {
            return;
        }
        let target = self.pocket_exit_position(srv, id);
        self.override_position(srv, id, target);
        self.enable_effect(id, DISABLED, DISABLED_DURATION);
        self.enable_permanent(id, TRAUMATIZED);
        self.set_effect(id, POCKET_CORRODING, 0);
        self.set_effect(id, CORRODING, 0);
        self.pocket.pocket.remove(&id);
        self.pocket.corroding.remove(&id);
        self.randomize_teleports();
        self.achieve(srv, id, crate::achievements::Name::HeWillBeBack);
        // SpawnablesDistributorBase.OnPlayerEscapePocketDimension.
        if let Some(room) = srv.identity(id).and_then(|p| self.layout.room_at(p.position)) {
            let doors = self.doors_in_room(room);
            self.inventory.distributor.opened.extend(doors);
            self.spawn_for_opened_doors(srv);
        }
    }

    /// PocketDimensionGenerator.RandomizeTeleports.
    pub(crate) fn randomize_teleports(&mut self) {
        // Misc.CreateRandom seeds System.Random from a cryptographic source,
        // so the shared Unity stream is left untouched.
        // System.Random takes Math.Abs(seed), with Int32.MinValue as MaxValue.
        let seed = crate::chance::random::<i32>().checked_abs().unwrap_or(i32::MAX);
        let mut random = crate::layout::Random::new(seed);
        let count = self.auth.config.pd_exit_count;
        let tps = &mut self.pocket.teleports;
        for t in tps.iter_mut() {
            t.exit = false;
        }
        let has_killer = |tps: &[Teleport]| tps.iter().any(|t| !t.exit);
        for _ in 0..count {
            if !has_killer(tps) {
                break;
            }
            let mut index: i32 = -1;
            while (index < 0 || tps[index as usize].exit) && has_killer(tps) {
                index = random.index(tps.len()) as i32;
            }
            let clamped = index.clamp(0, tps.len() as i32 - 1) as usize;
            tps[clamped].exit = true;
        }
    }

    /// Scp106PocketExitFinder.GetBestExitPosition.
    fn pocket_exit_position(&mut self, srv: &Server, id: u32) -> Vec3 {
        let fallback = srv.identity(id).map_or([0.; 3], |i| i.position);
        let capture = self.pocket.capture.get(&id).copied().unwrap_or(fallback);
        let Some(zone) = self.layout.room_zone(capture) else {
            return capture;
        };
        let poses = self.pocket_exit_poses(zone);
        if poses.is_empty() {
            return capture;
        }
        let pose = self.pocket_random_pose(srv, &poses);
        let range = if zone == 4 { 45. } else { 11. };
        self.safe_position(id, pose, range)
    }

    /// TeleportOutcome.GetBestExitPosition after choosing the zone.
    pub(crate) fn zone_exit_position(&mut self, srv: &Server, id: u32, zone: u8) -> Vec3 {
        let fallback = srv.identity(id).map_or([0.; 3], |i| i.position);
        let poses = self.pocket_exit_poses(zone);
        if poses.is_empty() {
            return fallback;
        }
        let pose = self.pocket_random_pose(srv, &poses);
        let range = if zone == 4 { 45. } else { 11. };
        self.safe_position(id, pose, range)
    }

    /// Scp106PocketExitFinder.GetPosesForZone.
    fn pocket_exit_poses(&self, zone: u8) -> Vec<(Vec3, Vec3)> {
        let blacklisted = self.doors.named("ESCAPE_FINAL");
        // Scp106PocketExitFinder.BlacklistedRooms.
        let allowed = |r: usize| !matches!(self.layout.room_name(r), 1 | 3 | 4 | 13 | 18 | 25);
        let doors = self
            .doors
            .list
            .iter()
            .enumerate()
            .filter(|&(i, d)| {
                matches!(d.kind, Kind::Breakable | Kind::Pryable | Kind::NonInteractable)
                    && Some(i) != blacklisted
                    && d.policy.required == 0
                    && d.interactable_colliders() >= 2
                    && !d.zones.is_empty()
                    && d.zones.iter().all(|&z| z == zone)
                    && d.rooms.iter().all(|&r| allowed(r))
            })
            .map(|(_, d)| (d.position.coords.into(), d.forward.into()));
        let connection = |rooms: [usize; 2]| rooms.iter().all(|&r| self.layout.zone_of(r) == zone && allowed(r));
        self.layout.safe_locations(connection, doors)
    }

    /// Scp106PocketExitFinder.GetRandomPose.
    fn pocket_random_pose(&self, srv: &Server, poses: &[(Vec3, Vec3)]) -> (Vec3, Vec3) {
        let scps: Vec<(Vec3, bool)> = self
            .hub_ids()
            .into_iter()
            .filter_map(|h| {
                let role = self.current_role(h)?.role;
                (role.team() == Team::Scps && self.movement.active(h))
                    .then(|| Some((srv.identity(h)?.position, role == Role::Scp0492)))
                    .flatten()
            })
            .take(64)
            .collect();
        let mut rng = crate::unity_random::stream();
        if scps.is_empty() {
            return poses[rng.int(0, poses.len() as i32) as usize];
        }
        let mut best: Option<(Vec3, Vec3)> = None;
        let mut best_sum = f32::MAX;
        let mut far = Vec::new();
        for &pose in poses {
            let mut sum = 0.;
            let mut ok = true;
            for &(p, zombie) in &scps {
                let mut d = sqr(pose.0, p);
                if zombie {
                    d *= ZOMBIE_SQR_MODIFIER;
                }
                if d < MAX_DISTANCE_SQR {
                    ok = false;
                }
                sum += d;
            }
            if ok {
                far.push(pose);
            }
            if sum < best_sum {
                best = Some(pose);
                best_sum = sum;
            }
        }
        if !far.is_empty() {
            return far[rng.int(0, far.len() as i32) as usize];
        }
        best.unwrap_or_else(|| poses[rng.int(0, poses.len() as i32) as usize])
    }

    /// SafeLocationFinder.GetSafePositionForPose with randomizeDir.
    fn safe_position(&self, id: u32, (position, forward): (Vec3, Vec3), range: f32) -> Vec3 {
        let mut rng = crate::unity_random::stream();
        let mut dir = forward;
        if rng.value() > 0.5 {
            dir = dir.map(|v| -v);
        }
        self.safe_position_towards(id, position, dir, range)
    }

    /// SafeLocationFinder.GetSafePosition with the hub's CharacterController.
    pub(crate) fn safe_position_towards(&self, id: u32, position: Vec3, dir: Vec3, range: f32) -> Vec3 {
        let mut rng = crate::unity_random::stream();
        let yaw = rng.float(-30., 30.).to_radians();
        let (s, c) = yaw.sin_cos();
        // Quaternion.Euler(0, yaw, 0) * direction.
        let dir = [dir[0] * c + dir[2] * s, dir[1], -dir[0] * s + dir[2] * c];
        let Some((half, radius, offset)) = self.hub_body(id) else { return position };
        let distance = radius + (range - radius) * rng.value();
        let start = [position[0], position[1] - offset + 0.25 + radius, position[2]];
        let at = |d: f32| std::array::from_fn::<f32, 3, _>(|i| start[i] + dir[i] * d);
        let motion = rapier3d::prelude::Vector::from(dir) * (distance + radius);
        // The sphere center at contact is hit.point + hit.normal * radius.
        let travel = self.layout.scene.sphere_cast(start, radius, motion, geometry::MOVEMENT as u32)
            .map_or(distance, |hit| hit.distance);
        let p = at(travel);
        [p[0], p[1] + half, p[2]]
    }

    /// Hit distance of a ray, by bisection over Scene::obstructed.
    fn ray_distance(&self, start: Vec3, dir: Vec3, max: f32) -> f32 {
        let (mut lo, mut hi) = (0., max);
        for _ in 0..20 {
            let mid = (lo + hi) / 2.;
            let end = std::array::from_fn(|i| start[i] + dir[i] * mid);
            if self.layout.scene.obstructed(start, end, geometry::MOVEMENT) {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        hi
    }

    /// Scp106PocketItemManager.TryGetRoofPosition.
    fn roof_position(&self, point: Vec3) -> Option<Vec3> {
        let end = [point[0], point[1] + ROOF_RANGE, point[2]];
        if !self.layout.scene.obstructed(point, end, geometry::MOVEMENT) {
            return None;
        }
        let d = self.ray_distance(point, [0., 1., 0.], ROOF_RANGE);
        Some([point[0], point[1] + d - 0.3, point[2]])
    }

    /// Scp106PocketItemManager.GetRandomValidSpawnPosition.
    fn pocket_drop_position(&mut self, srv: &Server) -> Vec3 {
        let mut count = 0;
        for id in self.hub_ids() {
            let Some(p) = self.fpc_position(srv, id) else { continue };
            if self.in_pocket(p) {
                continue;
            }
            if let Some(roof) = self.roof_position(p) {
                self.pocket.valid[count] = roof;
                count += 1;
                if count >= 64 {
                    break;
                }
            }
        }
        if count == 0 {
            for i in 0..self.layout.room_count() {
                let (zone, origin) = self.layout.room_info(i);
                if !matches!(zone, 2 | 3) {
                    continue;
                }
                if let Some(roof) = self.roof_position(origin).filter(|r| !self.in_pocket(*r)) {
                    self.pocket.valid[count] = roof;
                    count += 1;
                    if count >= 64 {
                        break;
                    }
                }
            }
        }
        // Random.Range(0, num + 1) may return the stale slot after the last valid one.
        let index = crate::unity_random::stream().int(0, count as i32 + 1) as usize;
        self.pocket.valid[index.min(63)]
    }

    /// Scp106PocketItemManager.Update with OnAdded for pickups spawned inside.
    fn update_pocket_items(&mut self, srv: &mut Server) {
        let now = srv.local_time();
        let bodies = &self.inventory.pickups.bodies;
        let origin = self.pocket_origin();
        let state = Some((bodies.version(), origin));
        // Items only come here when they move or appear.
        let mut nets: Vec<u32> = Vec::new();
        if self.pocket.searched != state {
            let inside = |body: &crate::inventory::pickups::Body| origin.is_some_and(|o| (body.position.y - o[1]).abs() < POCKET_REACH);
            let new = bodies.iter().filter(|(net, body)| inside(body) && !self.pocket.items.contains_key(net));
            nets.extend(new.map(|(&net, _)| net));
            nets.sort_unstable();
            self.pocket.searched = state;
        }
        for net in nets {
            let Some(template) = self.pickup(net).and_then(|p| crate::inventory::template(p.info.kind)) else {
                self.pocket.searched = None;
                continue;
            };
            let rarity = template.pocket_rarity();
            let (remove, timer) = {
                let mut rng = crate::unity_random::stream();
                (rng.value() > RECYCLE_CHANCES[rarity], rng.float(TIMER_RANGE.0, TIMER_RANGE.1))
            };
            let drop = self.pocket_drop_position(srv);
            self.pocket.items.insert(net, PocketItem { trigger: now + f64::from(timer), remove, warned: false, drop });
        }
        let tracked: Vec<u32> = {
            let mut v: Vec<u32> = self.pocket.items.keys().copied().collect();
            v.sort_unstable();
            v
        };
        for net in tracked {
            let Some(body) = self.inventory.pickups.bodies.get(&net) else {
                self.pocket.items.remove(&net);
                continue;
            };
            if !self.in_pocket(body.position.into()) {
                self.pocket.items.remove(&net);
                self.pocket.searched = None;
                continue;
            }
            let item = &self.pocket.items[&net];
            let left = item.trigger - now;
            if left > WARNING_TIME {
                continue;
            }
            if !item.remove && !item.warned {
                let drop = item.drop;
                let mut w = NetworkWriter::new();
                w.write_u16(const { message_id(WARNING) });
                self.write_relative_position(&mut w, drop);
                self.send_to_ready(srv, w.as_slice());
                self.pocket.items.get_mut(&net).unwrap().warned = true;
            }
            if left > 0. {
                continue;
            }
            let item = &self.pocket.items[&net];
            let (remove, drop) = (item.remove, item.drop);
            if remove {
                self.destroy_pickup(srv, net);
            } else if let Some(body) = self.inventory.pickups.bodies.get_mut(&net) {
                let mut rng = crate::unity_random::stream();
                let (x, z) = (rng.float(-0.2, 0.2), rng.float(-0.2, 0.2));
                body.velocity = [x, -9.81, z].into();
                body.position = drop.into();
                body.wake();
            }
            let timer = crate::unity_random::stream().float(TIMER_RANGE.0, TIMER_RANGE.1);
            if let Some(item) = self.pocket.items.get_mut(&net) {
                item.trigger = now + f64::from(timer);
            }
        }
    }

    /// RelativePosition: waypoint, then the 1/256 m axes for non-zero waypoints.
    pub(crate) fn write_relative_position(&self, w: &mut NetworkWriter, position: Vec3) {
        match self.layout.relative(position, 0.) {
            Some(p) if p.waypoint != 0 => {
                w.write_u8(p.waypoint);
                for v in p.relative {
                    w.write_i16((v * 256.) as i16);
                }
            }
            _ => w.write_u8(0),
        }
    }

    /// PocketDimensionCommand and PocketDimensionDebug.
    pub(crate) fn pocket_command(&mut self, sender: Option<u32>, canonical: &str, args: &[&str]) -> Result<String, String> {
        if canonical == "pddebug" {
            if let Some(mode) = args.first().and_then(|a| crate::round::command_mode(a)) {
                self.pocket.debug = mode;
                return Ok(format!("Pocket Dimension debug set to {}", if self.pocket.debug { "enabled!" } else { "disabled!" }));
            }
            self.pocket.debug = !self.pocket.debug;
            return Ok(format!("Pocket Dimension debug is now {}", if self.pocket.debug { "enabled!" } else { "disabled!" }));
        }
        if self.host.is_none() {
            return Err("You are not connected to a local server.".into());
        }
        if !self.round_started() {
            return Err("Please start round before using this command.".into());
        }
        let id = sender.ok_or("Only players can run this command.")?;
        self.enable_pocket_corroding(id);
        Ok("You banished yourself to the Pocket Dimension!".into())
    }
}

#[cfg(test)]
mod tests;
