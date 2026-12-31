//! ShotBacktrackData and the hitscan hitreg modules: single bullets, buckshot
//! and disruptor beams with their ImpactEffectsModule RPCs.
use super::{SpawnPoint, World};
use crate::{
    blockers::blocked::ITEM_CONSUMPTION,
    damage::{DamageHandler, Firearm, Footprint, Kind},
    inventory::{firearms::autosync, ItemType},
    layout::geometry::HITREG,
    roles::{is_enemy, Team},
};
use rapier3d::{
    na::{Quaternion, UnitQuaternion},
    prelude::*,
};
use serde::Deserialize;
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, NetworkReader, NetworkWriter};

pub(crate) const INDICATOR: &str =
    "InventorySystem.Items.Firearms.BasicMessages.DamageIndicatorMessage";

#[derive(Clone, Copy)]
pub(crate) struct Shot {
    when: f64,
    pub(crate) owner: SpawnPoint,
    pub(crate) rotation: UnitQuaternion<f32>,
    target: Option<(u32, SpawnPoint)>,
}

/// DisruptorHitregModule: LastFiringState and `_serverPenetrations`.
#[derive(Clone, Copy)]
pub(crate) struct Beam {
    pub state: u8,
    pub penetrations: i32,
}
/// DisruptorActionModule.FiringState.FiringSingle.
const FIRING_SINGLE: u8 = 2;
/// `_singleShotThickness` and `_singleShotDivisionPerTarget`.
const BEAM_THICKNESS: f32 = 0.3;
const BEAM_DIVISION: f32 = 1.45;
/// DisruptorHitregModule.ExplosionOffset.
const EXPLOSION_OFFSET: f32 = 0.15;

/// Collider kinds behind a RaycastHit of HitregMask.
#[derive(Clone, Copy, PartialEq)]
enum Struck {
    /// A HitboxIdentity: the hub and its hitbox index.
    Player(u32, usize),
    Window(usize),
    /// A ShootingTarget by net id.
    Target(u32),
    Solid(Option<usize>),
}

/// RaycastHit.
#[derive(Clone, Copy)]
struct Hit {
    distance: f32,
    point: Vector<f32>,
    struck: Struck,
}

/// ImpactEffectsModule.ImpactEffectsSettings.
#[derive(Deserialize)]
pub(crate) struct ImpactSettings {
    bullet: u8,
    glass: u8,
    bleeds: bool,
    /// Whether a TracerPrefab is set.
    #[serde(default, deserialize_with = "is_some")]
    tracer: bool,
}
fn is_some<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(Option::<String>::deserialize(d)?.is_some())
}

/// ImpactEffectsModule of the firearm that shoots.
#[derive(Clone, Copy)]
pub(crate) struct Impact {
    pub serial: u16,
    pub kind: ItemType,
    pub module: u8,
    /// The first enabled AttachmentOverride.
    pub override_id: Option<u8>,
    pub settings: &'static ImpactSettings,
}

/// BuckshotSettings of the active pattern.
#[derive(Deserialize)]
pub(crate) struct Pattern {
    pellets: Vec<[f32; 2]>,
    hits: i32,
    pub randomness: f32,
    pub scale: f32,
}

/// BuckshotHitreg: the pattern with its attachment modifiers applied.
#[derive(Clone, Copy)]
pub(crate) struct Buckshot {
    pub pattern: &'static Pattern,
    pub randomness: f32,
    pub scale: f32,
}

#[derive(Clone, Copy)]
pub(crate) struct Bullet<'a> {
    pub beam: Option<Beam>,
    pub buckshot: Option<Buckshot>,
    pub impact: Option<Impact>,
    /// CustomReasonFirearmDamageHandler instead of FirearmDamageHandler.
    pub reason: Option<u8>,
    pub weapon: i8,
    pub ammo: i8,
    pub damage: f32,
    pub penetration: f32,
    pub full: f32,
    pub falloff: f32,
    pub inaccuracy: f32,
    pub running: f32,
    pub count: u8,
    pub barrels: &'a [[f32; 4]],
}

impl Bullet<'_> {
    fn damage_at(&self, d: f32) -> f32 {
        if d <= self.full {
            self.damage
        } else {
            self.damage * (1. - (d - self.full) / self.falloff).clamp(0., 1.)
        }
    }
    fn range(&self) -> f32 {
        self.full + self.falloff
    }
    fn handler(&self, aim: &Aim, damage: f32) -> DamageHandler {
        let firearm = Firearm {
            penetration: self.penetration,
            use_human_hitboxes: self.buckshot.is_none(),
            weapon: self.weapon,
            ammo: self.ammo,
            direction_x: (aim.forward.x * 127.).round_ties_even() as i8,
            direction_z: (aim.forward.z * 127.).round_ties_even() as i8,
        };
        let kind = match self.reason {
            Some(translation) => Kind::CustomReasonFirearm { translation, firearm },
            None => Kind::Firearm(firearm),
        };
        DamageHandler::new(kind, damage, aim.attacker.clone())
    }
}

/// The owner and backtracked world of one HitscanHitregModuleBase.Fire.
struct Aim {
    /// Hub without hitboxes during the shot.
    id: Option<u32>,
    attacker: Footprint,
    team: Team,
    /// Position reported by DamageIndicatorMessage.
    owner: [f32; 3],
    forward: Vector<f32>,
    primary: Option<u32>,
    targets: Vec<(u32, super::hitboxes::Posed)>,
}

/// HitscanResult.
#[derive(Default)]
struct Scan {
    /// Hits with the origin of their ray.
    destructibles: Vec<(Hit, Vector<f32>)>,
    obstacles: Vec<(Hit, Vector<f32>)>,
    damaged: usize,
    /// Damaged players that CheckHitmarkerPerms rejects.
    hidden: usize,
    /// CountDamage of each damaged hub.
    players: Vec<(u32, f32)>,
    /// The scheduled hitmarker damage.
    marker: f32,
}

/// HitscanResult.Destructibles and Obstacles.
type Shown = [Vec<(Hit, Vector<f32>)>; 2];
impl Scan {
    fn shown(&self) -> Shown {
        [self.destructibles.clone(), self.obstacles.clone()]
    }
}

fn relative(reader: &mut NetworkReader<'_>) -> Option<SpawnPoint> {
    let waypoint = reader.read_u8().ok()?;
    let mut relative = [0.; 3];
    if waypoint != 0 {
        for v in &mut relative {
            *v = f32::from(reader.read_i16().ok()?) / 256.;
        }
    }
    Some(SpawnPoint {
        waypoint,
        relative,
        yaw: 0.,
    })
}

fn spread(angle: f32, forward: Vector<f32>) -> Vector<f32> {
    let mut rng = crate::unity_random::stream();
    let scale = rng.value().max(rng.value()) * angle.to_radians();
    let v = rng.inside_unit_sphere() * scale;
    // Quaternion.Euler applies Z, then X, then Y.
    UnitQuaternion::from_axis_angle(&Vector::y_axis(), v.y)
        * UnitQuaternion::from_axis_angle(&Vector::x_axis(), v.x)
        * UnitQuaternion::from_axis_angle(&Vector::z_axis(), v.z)
        * forward
}

/// Where the rays of a shot can go: their common origin, the center direction and
/// how far they stray from it, as a fraction of the distance.
struct Cone {
    origin: Vector<f32>,
    dir: Vector<f32>,
    stray: f32,
    range: f32,
}
impl Cone {
    /// Whether a ray can come within `radius` of `center`.
    fn reaches(&self, center: Vector<f32>, radius: f32) -> bool {
        let d = center - self.origin;
        let along = d.dot(&self.dir);
        let aside = (d.norm_squared() - along * along).max(0.).sqrt();
        along >= -radius && along <= self.range + radius && aside <= radius + self.stray * (along.max(0.) + radius)
    }
}

impl World {
    pub(crate) fn read_shot(&self, srv: &Server, id: u32, reader: &mut NetworkReader<'_>) -> Option<Shot> {
        let owner = relative(reader)?;
        let [x, y, z, w] = reader.read_quaternion().ok()?;
        let q = Quaternion::new(w, x, y, z);
        if !q.norm_squared().is_finite() || q.norm_squared() < 1e-8 {
            return None;
        }
        let target = self.read_hub(reader).ok()?;
        let point = relative(reader)?;
        Some(Shot {
            when: self.attack_time(srv, id),
            owner,
            rotation: UnitQuaternion::new_normalize(q),
            target: target.map(|id| (id, point)),
        })
    }

    pub(crate) fn current_shot(&self, srv: &Server, id: u32) -> Option<Shot> {
        let owner = self.layout.relative(srv.identity(id)?.position, 0.)?;
        let (_, rotation) = self.camera_pose(srv, id)?;
        let anchor = self.layout.anchor_rotation(owner.waypoint);
        Some(Shot {when: srv.local_time(), owner, rotation: anchor.inverse() * rotation, target: None})
    }

    pub(crate) fn shot_valid(&self, shot: &Shot) -> bool {
        self.layout
            .absolute(shot.owner.waypoint, shot.owner.relative)
            .is_some()
    }

    /// HitscanHitregModuleBase.Fire. A single disruptor shot returns its new
    /// `_serverPenetrations`.
    pub(crate) fn hitscan(&mut self, srv: &mut Server, id: u32, shot: &Shot, bullet: Bullet<'_>) -> Option<i32> {
        let m = self.movement.motors.get(&id)?;
        let claim = self.layout.absolute(shot.owner.waypoint, shot.owner.relative)?;
        let owner = self.backtracked_position(srv, id, claim, 0.1, 0.15, true)?;
        let camera = Vector::from(owner) + Vector::y() * m.camera_height();
        let rotation = self.layout.anchor_rotation(shot.owner.waypoint) * shot.rotation;
        let forward = rotation * Vector::z();
        let running = if !m.grounded {
            bullet.running + 7.
        } else {
            let speed = m.velocity[0].hypot(m.velocity[2]);
            let sneak = m.speeds[1] * 1.1;
            let sprint = m.speeds[3].max(0.01);
            let t = if speed < sprint - 1. {
                speed.min(sneak)
            } else {
                speed
            } / sprint;
            let t = t.clamp(0., 1.);
            bullet.running
                * if t < 0.5 {
                    4. * t * t * t
                } else {
                    1. - (-2. * t + 2.).powi(3) / 2.
                }
        };
        let base = spread(bullet.inaccuracy + running, forward);
        let primary = shot.target.and_then(|(target, point)| {
            let pos = self.layout.absolute(point.waypoint, point.relative)?;
            Some((
                target,
                Vector::from(self.backtracked_position(srv, target, pos, 0.4, 0., true)?),
            ))
        });
        // Barrels are centimeters apart, and pellets stray by `scale` degrees.
        let stray = match &bullet.buckshot {
            Some(b) => {
                let widest = b.pattern.pellets.iter().map(|p| p[0].hypot(p[1])).fold(1., f32::max);
                (widest * b.scale * 1.5).to_radians().tan()
            }
            None => bullet.barrels.iter().map(|b| b[2].hypot(b[3]) * 2.).fold(0., f32::max),
        };
        let cone = Cone { origin: camera, dir: base.normalize(), stray, range: bullet.range() };
        let cone = bullet.beam.is_none().then_some(cone);
        let mut aim = Aim {
            id: Some(id),
            attacker: self.footprint(id),
            team: self.current_role(id)?.role.team(),
            owner,
            forward,
            primary: primary.map(|p| p.0),
            targets: self.backtracked_targets(srv, id, shot, primary, cone),
        };
        if let Some(beam) = bullet.beam {
            return self.fire_disruptor(srv, &aim, camera, base, beam, &bullet);
        }
        if let Some(buckshot) = bullet.buckshot {
            self.fire_buckshot(srv, &aim, camera, (base, rotation), buckshot, &bullet);
            return None;
        }
        // MultiBarrelHitscan shares one randomized ray between its barrels.
        for barrel in 0..usize::from(bullet.count) {
            let [x, y, dx, dy] = bullet.barrels.get(barrel).copied().unwrap_or_default();
            let origin = camera + rotation * Vector::new(x, y, 0.);
            let direction = (base + Vector::new(dx, dy, 0.)).normalize();
            let mut scan = Scan::default();
            self.append_prescan(&aim, origin, direction, bullet.range(), &mut scan);
            let shown = scan.shown();
            self.apply_damage_scan(srv, &aim, &bullet, &mut scan, bullet.damage, i32::MAX);
            if barrel + 1 == usize::from(bullet.count) {
                self.overwatch_shot(srv, id, &aim, &shown);
            }
            let size = scan.marker / bullet.damage;
            let size = if bullet.barrels.is_empty() { size } else { size.clamp(0., 1.) };
            if size > 0. {
                self.sized_hitmarker(srv, id, size, true);
            }
            // Later barrels cannot hit a hub without hitboxes.
            aim.targets.retain(|t| self.movement.motors.contains_key(&t.0));
        }
        None
    }

    /// BuckshotHitreg.Fire, ServerSendAllIndicators and HitmarkerSizeAtDamage.
    fn fire_buckshot(
        &mut self,
        srv: &mut Server,
        aim: &Aim,
        camera: Vector<f32>,
        (base, rotation): (Vector<f32>, UnitQuaternion<f32>),
        buckshot: Buckshot,
        bullet: &Bullet<'_>,
    ) {
        let axis = |v: Vector<f32>| rapier3d::na::Unit::new_normalize(rotation * v);
        let (up, right) = (axis(Vector::y()), axis(Vector::x()));
        let mut scan = Scan::default();
        for pellet in &buckshot.pattern.pellets {
            let random = crate::unity_random::stream().inside_unit_circle();
            let [x, y] = std::array::from_fn(|i| {
                (pellet[i] + (random[i] - pellet[i]) * buckshot.randomness.clamp(0., 1.)) * buckshot.scale
            });
            let direction = UnitQuaternion::from_axis_angle(&up, x.to_radians()) * base;
            let direction = UnitQuaternion::from_axis_angle(&right, y.to_radians()) * direction;
            self.append_prescan(aim, camera, direction, bullet.range(), &mut scan);
        }
        let max = buckshot.pattern.hits;
        let undamaged = scan.destructibles.len();
        let shown = scan.shown();
        self.apply_damage_scan(srv, aim, bullet, &mut scan, bullet.damage / max as f32, max);
        if let Some(id) = aim.id {
            self.overwatch_shot(srv, id, aim, &shown);
        }
        let misses = scan.obstacles.len() + (undamaged - scan.damaged) + scan.hidden;
        if misses >= buckshot.pattern.pellets.len() {
            return;
        }
        // `_noMissesHitmarker` also covers pellets that hit nothing at all.
        let size = if misses == 0 { 1.7 } else { 1. - misses as f32 / max as f32 + 0.4 };
        if let (Some(id), true) = (aim.id, size > 0.) {
            self.sized_hitmarker(srv, id, size, true);
        }
    }

    /// OverwatchHitRegModule.OnAnyFired: the hit log and lines of everyone
    /// watching the shooter from Overwatch.
    fn overwatch_shot(&mut self, srv: &mut Server, shooter: u32, aim: &Aim, [destructibles, obstacles]: &Shown) {
        const HIT: u8 = b'X';
        const HEADSHOT: u8 = b'H';
        const MISS: u8 = b'O';
        let observers: Vec<u32> = self.deaths.spectating.iter().filter(|s| *s.1 == shooter).map(|s| *s.0).collect();
        for id in observers {
            if self.current_role(id).is_none_or(|r| r.role != crate::roles::RoleTypeId::Overwatch) {
                continue;
            }
            // A shot that hits nothing repeats the last line.
            if destructibles.is_empty() && obstacles.is_empty() {
                self.overwatch_line(srv, id, MISS, None);
            }
            for (hit, origin) in destructibles {
                if let Struck::Player(target, index) = hit.struck {
                    let boxes = aim.targets.iter().find(|t| t.0 == target);
                    let head = boxes.is_some_and(|t| t.1.kind(index) == crate::damage::Hitbox::Headshot);
                    self.overwatch_line(srv, id, if head { HEADSHOT } else { HIT }, Some((*origin, hit.point)));
                }
            }
            for (hit, origin) in obstacles {
                self.overwatch_line(srv, id, MISS, Some((*origin, hit.point)));
            }
        }
    }

    fn overwatch_line(&mut self, srv: &mut Server, id: u32, mark: u8, line: Option<(Vector<f32>, Vector<f32>)>) {
        let last = self.deaths.overwatch_lines.entry(id).or_default();
        if let Some((start, end)) = line {
            *last = [start.into(), end.into()];
        }
        let line = *last;
        self.server_send_rpc(srv, id, "OverwatchHitRegModule", crate::subroutines::Recipients::Owner, |w| {
            w.write_char(u16::from(mark));
            for p in line {
                w.write_vector3(p);
            }
        });
    }

    /// HitscanHitregModuleBase.ServerAppendPrescan with ValidateTarget.
    fn append_prescan(&self, aim: &Aim, origin: Vector<f32>, dir: Vector<f32>, range: f32, scan: &mut Scan) {
        let Some(hit) = self.trace(aim, origin, dir, range) else {
            return;
        };
        match hit.struck {
            Struck::Solid(_) => scan.obstacles.push((hit, origin)),
            Struck::Player(target, _) if !self.valid_target(aim, target) => {}
            _ => scan.destructibles.push((hit, origin)),
        }
    }

    /// HitscanHitregModuleBase.ValidateTarget: no bystander teammates.
    fn valid_target(&self, aim: &Aim, target: u32) -> bool {
        aim.primary.is_none_or(|p| p == target)
            || self.current_role(target).is_some_and(|r| is_enemy(aim.team, r.role.team()))
    }

    /// TryGetComponent<IDestructible> on a map collider.
    fn struck(&self, touch: &sl_physics::Touch) -> Struck {
        if let Some(window) = self.layout.scene.window_of(touch.collider) {
            Struck::Window(window)
        } else if let Some(net) = self.target_of(touch.collider) {
            Struck::Target(net)
        } else {
            Struck::Solid(self.hit_door(touch))
        }
    }

    /// Physics.Raycast against HitregMask.
    fn trace(&self, aim: &Aim, origin: Vector<f32>, dir: Vector<f32>, range: f32) -> Option<Hit> {
        let mut distance = range;
        let mut struck = None;
        for (target, boxes) in &aim.targets {
            if let Some((d, i)) = boxes.raycast(origin, dir, distance) {
                distance = d;
                struck = Some(Struck::Player(*target, i));
            }
        }
        if let Some(touch) = self.layout.scene.raycast_hit(origin.into(), dir * distance, HITREG) {
            distance = touch.distance;
            struck = Some(self.struck(&touch));
        }
        Some(Hit { distance, point: origin + dir * distance, struck: struck? })
    }

    /// HitscanHitregModuleBase.ServerApplyDamage and ServerSendAllIndicators.
    /// `max` is BuckshotSettings.MaxHits and `damage` the share of one pellet.
    fn apply_damage_scan(
        &mut self,
        srv: &mut Server,
        aim: &Aim,
        bullet: &Bullet<'_>,
        scan: &mut Scan,
        damage: f32,
        max: i32,
    ) {
        let mut counts: Vec<(Struck, i32)> = Vec::new();
        for (hit, origin) in std::mem::take(&mut scan.destructibles) {
            let key = match hit.struck {
                Struck::Player(target, _) => Struck::Player(target, 0),
                other => other,
            };
            let count = match counts.iter_mut().find(|c| c.0 == key) {
                Some(c) => &mut c.1,
                None => {
                    counts.push((key, 0));
                    &mut counts.last_mut().unwrap().1
                }
            };
            if *count >= max {
                continue;
            }
            *count += 1;
            if aim.id.is_some_and(|id| self.has_block(id, ITEM_CONSUMPTION)) {
                continue;
            }
            let damage = damage * bullet.damage_at(hit.distance) / bullet.damage;
            match hit.struck {
                Struck::Window(window) => {
                    if self.damage_window(srv, window, damage, Some(&aim.attacker)) {
                        scan.damaged += 1;
                        scan.marker += damage;
                        self.impact(srv, aim, bullet, &hit, origin, false);
                    }
                }
                Struck::Target(net) => {
                    let h = bullet.handler(aim, damage);
                    if self.damage_target(srv, net, &h, hit.point) {
                        scan.damaged += 1;
                        scan.marker += damage;
                        self.impact(srv, aim, bullet, &hit, origin, false);
                    }
                }
                Struck::Player(target, index) => {
                    let mut h = bullet.handler(aim, damage);
                    if let Some((_, boxes)) = aim.targets.iter().find(|t| t.0 == target) {
                        h.hitbox = boxes.kind(index);
                    }
                    // Pellets that reach a hub killed by an earlier one count as damage.
                    let alive = self.current_role(target).is_some_and(|r| r.role.is_alive());
                    if alive && !self.deal_damage(srv, target, h.clone()) {
                        continue;
                    }
                    let allowed = self.hitmarker_allowed(&h, target);
                    if alive {
                        self.impact(srv, aim, bullet, &hit, origin, damage > 0. && allowed);
                    }
                    self.register_damage(scan, target, damage, allowed);
                }
                Struck::Solid(_) => {}
            }
        }
        for (hit, origin) in &scan.obstacles {
            self.impact(srv, aim, bullet, hit, *origin, false);
        }
        self.send_indicators(srv, aim, scan);
    }

    /// HitscanResult.RegisterDamage of a HitboxIdentity.
    fn register_damage(&self, scan: &mut Scan, target: u32, damage: f32, allowed: bool) {
        scan.damaged += 1;
        match scan.players.iter_mut().find(|p| p.0 == target) {
            Some(p) => p.1 += damage,
            None => scan.players.push((target, damage)),
        }
        if allowed {
            scan.marker += damage;
        } else {
            scan.hidden += 1;
        }
    }

    fn send_indicators(&self, srv: &mut Server, aim: &Aim, scan: &Scan) {
        for &(target, damage) in &scan.players {
            self.damage_indicator(srv, target, damage, aim.owner);
        }
    }

    /// ImpactEffectsModule.ServerProcessHit: tracers, bullet holes and blood.
    fn impact(&self, srv: &mut Server, aim: &Aim, bullet: &Bullet<'_>, hit: &Hit, origin: Vector<f32>, blood: bool) {
        const DECAL: u8 = 0;
        const TRACER_DEFAULT: u8 = 1;
        const TRACER_OVERRIDE: u8 = 2;
        const PLAYER_HIT: u8 = 3;
        const TRACER_HEIGHT: f32 = 0.6;
        let Some(impact) = bullet.impact else {
            return;
        };
        let send = |srv: &mut Server, header: &[u8], points: [Vector<f32>; 2], tail: &[u8]| {
            let mut w = NetworkWriter::new();
            w.write_bytes(header);
            for point in points {
                self.layout.relative(point.into(), 0.).unwrap_or_default().write_position(&mut w);
            }
            w.write_bytes(tail);
            let m = autosync(impact.serial, impact.kind, impact.module, w.as_slice());
            self.send_to_ready(srv, m.as_slice());
        };
        if impact.settings.tracer {
            // HitscanBulletTracer and DisruptorTracer.ServerWriteExtraData.
            let extra = bullet.beam.map_or(aim.team as u8, |b| b.state);
            let points = [hit.point, origin + Vector::y() * TRACER_HEIGHT];
            match impact.override_id {
                Some(id) => send(srv, &[TRACER_OVERRIDE, id], points, &[extra]),
                None => send(srv, &[TRACER_DEFAULT], points, &[extra]),
            }
        }
        let start = |from: Vector<f32>| hit.point + (from - hit.point).try_normalize(1e-5).unwrap_or_default();
        match hit.struck {
            Struck::Window(_) => {
                for from in [origin, hit.point * 2. - origin] {
                    send(srv, &[DECAL, impact.settings.glass], [hit.point, start(from)], &[]);
                }
            }
            Struck::Solid(_) => send(srv, &[DECAL, impact.settings.bullet], [hit.point, start(origin)], &[]),
            Struck::Player(target, index) if blood && impact.settings.bleeds => {
                let mut header = NetworkWriter::new();
                header.write_u8(PLAYER_HIT);
                super::scp939::write_hub(self, &mut header, Some(target));
                let role = self.current_role(target).map_or(-1, |r| r.role as i8);
                send(srv, header.as_slice(), [hit.point, start(origin)], &[index as u8, role as u8]);
            }
            Struck::Player(..) | Struck::Target(_) => {}
        }
    }

    /// Hitboxes of the other players at the poses this shot was aimed at, without
    /// the ones out of reach of `cone`.
    fn backtracked_targets(
        &self,
        srv: &Server,
        id: u32,
        shot: &Shot,
        primary: Option<(u32, Vector<f32>)>,
        cone: Option<Cone>,
    ) -> Vec<(u32, super::hitboxes::Posed)> {
        let others = self.movement.motors.iter().filter(|(&target, _)| target != id);
        others
            .filter_map(|(&target, motor)| {
                let position = srv.identity(target)?.position;
                let center = primary.filter(|(n, _)| *n == target).map_or_else(
                    || motor.trace.rewind(shot.when, srv.local_time(), position.into()),
                    |(_, v)| v,
                );
                let reach = self.hitbox_reach(target, motor.scale);
                if cone.as_ref().is_some_and(|cone| !cone.reaches(center, reach)) {
                    return None;
                }
                Some((target, self.hitboxes(target, center)?))
            })
            .collect()
    }

    /// HitscanHitregModuleBase.SendDamageIndicator.
    fn damage_indicator(&self, srv: &mut Server, target: u32, damage: f32, owner: [f32; 3]) {
        let Some(point) = self.layout.relative(owner, 0.) else {
            return;
        };
        let mut w = NetworkWriter::with_capacity(10);
        w.write_u16(const { message_id(INDICATOR) });
        w.write_u8(damage.round_ties_even().clamp(1., 255.) as u8);
        point.write_position(&mut w);
        for (&observer, session) in &self.sessions {
            if observer == target || self.deaths.spectating.get(&observer) == Some(&target) {
                srv.send_bytes(session.conn, w.as_slice(), RELIABLE);
            }
        }
    }

    /// DisruptorHitregModule.TemplateSimulateShot from the barrel of a pickup.
    pub(crate) fn simulate_disruptor(
        &mut self,
        srv: &mut Server,
        attacker: Footprint,
        (origin, dir): (Vector<f32>, Vector<f32>),
        beam: Beam,
        bullet: &Bullet<'_>,
    ) -> Option<i32> {
        let shooter = attacker.hub.and_then(|h| srv.identity(h));
        let shot = Shot {
            when: srv.local_time(),
            owner: SpawnPoint::default(),
            rotation: UnitQuaternion::identity(),
            target: None,
        };
        let aim = Aim {
            id: attacker.hub,
            team: attacker.role.team(),
            owner: shooter.map_or([0.; 3], |i| i.position),
            forward: dir,
            primary: None,
            // No owner loses its hitboxes, not even the one that dropped it.
            targets: self.backtracked_targets(srv, 0, &shot, None, None),
            attacker,
        };
        self.fire_disruptor(srv, &aim, origin, dir, beam, bullet)
    }

    /// DisruptorHitregModule.Fire: PrescanSingle or ServerAppendPrescan, then
    /// ServerApplyDamage.
    fn fire_disruptor(
        &mut self,
        srv: &mut Server,
        aim: &Aim,
        camera: Vector<f32>,
        dir: Vector<f32>,
        beam: Beam,
        bullet: &Bullet<'_>,
    ) -> Option<i32> {
        let single = beam.state == FIRING_SINGLE;
        let mut scan = Scan::default();
        let mut count = -1;
        if single {
            let range = bullet.range();
            let mut hits: Vec<Hit> = Vec::new();
            for (target, boxes) in &aim.targets {
                for (distance, i) in boxes.sphere_cast(camera, dir, BEAM_THICKNESS, range) {
                    let point = if distance > 0. { boxes.closest(i, camera + dir * distance) } else { Vector::zeros() };
                    hits.push(Hit { distance, point, struck: Struck::Player(*target, i) });
                }
            }
            let scene = &self.layout.scene;
            for touch in scene.sphere_cast_all(camera.into(), BEAM_THICKNESS, dir * range, HITREG as u32) {
                let struck = self.struck(&touch);
                hits.push(Hit { distance: touch.distance, point: touch.point, struck });
            }
            hits.sort_by(|a, b| a.distance.total_cmp(&b.distance));
            let mut last = None;
            for hit in hits {
                last = Some(hit.point);
                match hit.struck {
                    Struck::Solid(None) => break,
                    Struck::Solid(_) => scan.obstacles.push((hit, camera)),
                    // ValidateTarget: one hit per net id.
                    struck => {
                        let known = scan.destructibles.iter().any(|(d, _)| match (d.struck, struck) {
                            (Struck::Player(a, _), Struck::Player(b, _)) => a == b,
                            (a, b) => a == b,
                        });
                        let valid = !matches!(struck, Struck::Player(t, _) if !self.valid_target(aim, t));
                        if valid && !known {
                            scan.destructibles.push((hit, camera));
                            count += 1;
                        }
                    }
                }
            }
            if let Some(point) = last {
                self.disruptor_explosion(srv, point - dir * EXPLOSION_OFFSET);
            }
        } else {
            self.append_prescan(aim, camera, dir, bullet.range(), &mut scan);
        }
        let penetrations = if single { count } else { beam.penetrations };
        let shown = scan.shown();
        for (hit, origin) in std::mem::take(&mut scan.destructibles) {
            let damage = bullet.damage_at(hit.distance) * BEAM_DIVISION.recip().powi(penetrations);
            if aim.id.is_some_and(|id| self.has_block(id, ITEM_CONSUMPTION)) {
                break;
            }
            match hit.struck {
                Struck::Target(net) => {
                    let h = DamageHandler::new(Kind::Disruptor { state: beam.state }, damage, aim.attacker.clone());
                    if self.damage_target(srv, net, &h, hit.point) {
                        scan.marker += damage;
                        self.impact(srv, aim, bullet, &hit, origin, false);
                    }
                }
                Struck::Player(target, _) => {
                    let mut h = DamageHandler::new(Kind::Disruptor { state: beam.state }, damage, aim.attacker.clone());
                    let flat = Vector::new(dir.x, 0., dir.z).try_normalize(1e-5).unwrap_or_default();
                    h.start_velocity = [flat.x * 15., 2., flat.z * 15.];
                    if !self.deal_damage(srv, target, h.clone()) {
                        continue;
                    }
                    let allowed = self.hitmarker_allowed(&h, target);
                    self.register_damage(&mut scan, target, damage, allowed);
                    self.impact(srv, aim, bullet, &hit, origin, allowed);
                }
                Struck::Window(window) => {
                    if self.damage_window(srv, window, damage, Some(&aim.attacker)) {
                        scan.marker += damage;
                        self.impact(srv, aim, bullet, &hit, origin, false);
                    }
                }
                Struck::Solid(_) => {}
            }
        }
        for (hit, origin) in std::mem::take(&mut scan.obstacles) {
            self.impact(srv, aim, bullet, &hit, origin, false);
            if let Struck::Solid(Some(door)) = hit.struck {
                let kind = crate::layout::doors::damage::PARTICLE_DISRUPTOR;
                if self.damage_door(srv, door, bullet.damage, kind, aim.id) {
                    scan.marker += bullet.damage;
                }
            }
        }
        self.send_indicators(srv, aim, &scan);
        if let (Some(id), true) = (aim.id, scan.marker > 0.) {
            self.sized_hitmarker(srv, id, scan.marker / bullet.damage, true);
        }
        if let Some(id) = aim.id {
            self.overwatch_shot(srv, id, aim, &shown);
        }
        single.then_some(count)
    }

    /// ExplosionGrenade.Explode with `_singleShotExplosionSettings`.
    /// ParticleDisruptorExplosionSettings serializes an empty DetectionMask and
    /// a MaxRadius of zero, so its OverlapSphere never finds a target, door or
    /// rigidbody. Only the OnExploded subscribers react.
    fn disruptor_explosion(&mut self, srv: &mut Server, position: Vector<f32>) {
        self.hazards_exploded(srv, position.into());
    }
}
