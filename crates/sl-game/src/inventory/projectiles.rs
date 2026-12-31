//! ThrownProjectile subclasses: TimeGrenade fuses, EffectGrenade explosion
//! effects, ExplosionGrenade.Explode, FlashbangGrenade, Scp018Projectile with
//! Scp018Physics, Scp2176Projectile and the TimedGrenadePickup chain reaction.
use super::{
    pickups::{Extra, Info},
    throwables::{throwable, Explosion, Projectile},
    ItemType, World,
};
use crate::{
    damage::Footprint,
    layout::doors::lock::{LOCKDOWN_079, LOCKDOWN_2176, REGULAR_079, WARHEAD},
    layout::geometry::ATTACK,
    roles::{is_enemy, RoleTypeId as Role, Team},
    stats::StatId,
    templates::evaluate,
};
use rapier3d::prelude::{Ball, Vector};
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, rpc::function_hash, NetworkWriter};
use sl_plugin::api::{self, ExplosionKind, Player};
use std::collections::VecDeque;

const EXPLOSION: &str = "Utils.ExplosionUtils+GrenadeExplosionMessage";
pub(crate) const SCP018_PHYSICS_RPC: &str = "System.Void InventorySystem.Items.ThrowableProjectiles.Scp018Projectile::SendPhysicsModuleRpc(System.ArraySegment`1<System.Byte>)";
const SCP018_BOUNCE_RPC: &str =
    "System.Void InventorySystem.Items.ThrowableProjectiles.Scp018Projectile::RpcPlayBounce(System.Single)";
const SCP2176_SOUND_RPC: &str =
    "System.Void InventorySystem.Items.ThrowableProjectiles.Scp2176Projectile::RpcMakeSound()";
/// ExplosionType.
pub(crate) const GRENADE: u8 = 0;
pub(crate) const SCP018: u8 = 1;
/// PlayerEffectsController indices.
const BLURRED: usize = 7;
const BURNED: usize = 8;
const CONCUSSED: usize = 9;
const DEAFENED: usize = 12;
const FLASHED: usize = 17;
/// Physics.gravity.y.
const GRAVITY: f32 = -9.81;
/// Scp2176Projectile shatter and activation thresholds (squared velocities).
const SHATTER_SQR: f32 = 8.5 * 8.5;
const ACTIVATE_SQR: f32 = 6.5 * 6.5;
/// TimedGrenadePickup.ActivationRange.
const CHAIN_RANGE: f32 = 0.4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Class {
    Explosion,
    Flash,
    Scp018,
    Scp2176,
    /// FlybyDetectorProjectile and its subclasses.
    Flyby,
}

/// Scp018Physics.BounceData.
#[derive(Clone, Copy, Debug)]
struct Bounce {
    vertical: f32,
    position: Vector<f32>,
    time: f64,
}

/// Scp018Physics with the Scp018Projectile hitreg state.
#[derive(Clone, Debug)]
pub(crate) struct BallPhysics {
    buffer: VecDeque<Bounce>,
    last_velocity: Vector<f32>,
    last_position: Vector<f32>,
    last_safe: Option<Vector<f32>>,
    last_time: f64,
    out_of_bounds: bool,
    prev: Bounce,
    next: Bounce,
    /// Scp018Projectile._lastVelocity (speed of the last bounce segment).
    speed: f32,
    activation: f64,
    damaged: Vec<u32>,
    prev_flyby: Option<(Vector<f32>, f64)>,
}

/// A spawned ThrownProjectile.
#[derive(Clone, Debug)]
pub(crate) struct Live {
    pub kind: ItemType,
    pub class: Class,
    pub owner: Footprint,
    /// TimeGrenade.TargetTime on the throwable clock.
    target: Option<f64>,
    /// Scp2176Projectile._playedDropSound.
    played: bool,
    ball: Option<BallPhysics>,
    pub(super) flight: Option<super::snowballs::Flight>,
}

pub(super) fn projectile(kind: ItemType) -> Option<&'static Projectile> {
    throwable(kind)?.projectile.as_ref()
}
pub(super) fn class_of(cls: &str) -> Option<Class> {
    Some(match cls.rsplit('.').next()? {
        "ExplosionGrenade" => Class::Explosion,
        "FlashbangGrenade" => Class::Flash,
        "Scp018Projectile" => Class::Scp018,
        "Scp2176Projectile" => Class::Scp2176,
        "FlybyDetectorProjectile" | "SnowballProjectile" | "Scp2536Projectile" => Class::Flyby,
        _ => return None,
    })
}
/// The HE grenade projectile settings used by ExplosionUtils.ServerExplode.
fn he_settings() -> Option<&'static Explosion> {
    projectile(ItemType::GrenadeHE)?.explosion.as_ref()
}

impl World {
    /// Registers a spawned ThrownProjectile prefab (thrown or dropped as a pickup).
    pub(super) fn register_projectile(&mut self, net: u32, class: &str, kind: ItemType) {
        let Some(class) = class_of(class) else {
            return;
        };
        let data = projectile(kind);
        if let Some(body) = self.inventory.pickups.bodies.get_mut(&net) {
            if class == Class::Scp018 {
                // The physical child is a scaled unit sphere. The rounded 0.0467
                // radius in Scp018Physics is only for prediction after activation.
                body.radius = 0.046656;
            } else if let Some(radius) = data.and_then(|p| p.collider) {
                body.radius = radius;
            }
            body.projectile = Some(class);
            body.kinematic = class == Class::Flyby;
            if class == Class::Scp018 {
                body.rpc = function_hash(SCP018_PHYSICS_RPC);
            }
        }
        self.inventory.throwables.projectiles.insert(
            net,
            Live {
                kind,
                class,
                owner: Footprint::default(),
                target: None,
                played: false,
                ball: None,
                flight: None,
            },
        );
    }

    /// ThrownProjectile.PreviousOwner alone.
    pub(super) fn set_projectile_owner(&mut self, net: u32, owner: Footprint) {
        if let Some(live) = self.inventory.throwables.projectiles.get_mut(&net) {
            live.owner = owner;
        }
    }

    /// ThrownProjectile.PreviousOwner, ServerOnThrown and ServerActivate after ServerThrow.
    pub(super) fn projectile_thrown(&mut self, srv: &mut Server, net: u32, owner: Footprint) {
        self.set_projectile_owner(net, owner);
        self.projectile_activate(srv, net);
    }

    /// TimeGrenade.ServerActivate (plus the Scp2176Projectile lock).
    fn projectile_activate(&mut self, srv: &mut Server, net: u32) {
        let Some(live) = self.inventory.throwables.projectiles.get(&net) else {
            return;
        };
        let (kind, class) = (live.kind, live.class);
        // ServerActivate is empty.
        if class == Class::Flyby {
            return;
        }
        self.set_fuse(srv, net, projectile(kind).and_then(|p| p.fuse).unwrap_or(0.));
        if class == Class::Scp2176 {
            self.lock_pickup(net);
        }
    }
    /// TimeGrenade.TargetTime.
    pub(super) fn set_fuse(&mut self, srv: &Server, net: u32, seconds: f32) {
        let now = self.inventory.throwables.time;
        let Some(live) = self.inventory.throwables.projectiles.get_mut(&net).filter(|l| l.class != Class::Flyby) else {
            return;
        };
        live.target = Some(now + f64::from(seconds));
        let synced = srv.local_time() + f64::from(seconds);
        let extra = if live.class == Class::Scp2176 { Extra::Scp2176(synced, live.played) } else { Extra::Timed(synced) };
        self.set_pickup_extra(net, extra);
    }

    fn lock_pickup(&mut self, net: u32) {
        if let Some(mut info) = self.pickup(net).map(|p| p.info) {
            info.flags |= Info::LOCKED;
            self.set_pickup_info(net, info);
        }
    }

    /// Forget a destroyed projectile.
    pub(super) fn forget_projectile(&mut self, net: u32) {
        self.inventory.throwables.projectiles.remove(&net);
        self.inventory.throwables.chain.retain(|c| c.0 != net);
    }

    /// The clock offset turning throwable time into NetworkTime.time.
    pub(super) fn network_time(&self, srv: &Server, time: f64) -> f64 {
        time - self.inventory.throwables.time + srv.local_time()
    }

    /// Projectile updates after the pickup physics step: collisions, Scp018Physics and fuses.
    pub(crate) fn update_projectiles(&mut self, srv: &mut Server) {
        self.process_unlocks();
        let chain = std::mem::take(&mut self.inventory.throwables.chain);
        for (pickup, attacker) in chain {
            self.replace_timed_pickup(srv, pickup, attacker);
        }
        let mut nets: Vec<u32> = self
            .inventory
            .throwables
            .projectiles
            .keys()
            .copied()
            .collect();
        nets.sort_unstable();
        for net in nets {
            let bodies = &mut self.inventory.pickups.bodies;
            let impacts = if bodies.get(&net).is_none_or(|b| b.impacts.is_empty()) {
                Vec::new()
            } else {
                std::mem::take(&mut bodies.get_mut(&net).unwrap().impacts)
            };
            for sqr in impacts {
                if !self.inventory.throwables.projectiles.contains_key(&net) {
                    break;
                }
                self.projectile_collision(srv, net, sqr);
            }
            let now = self.inventory.throwables.time;
            let Some(live) = self.inventory.throwables.projectiles.get(&net) else {
                continue;
            };
            if live.target.is_some_and(|t| now >= t) {
                self.fuse_end(srv, net);
            } else if live.ball.is_some() {
                self.update_ball(srv, net);
            } else if live.flight.is_some() {
                self.update_flight(srv, net);
            }
        }
    }

    /// CollisionDetectionPickup.ProcessCollision overrides.
    fn projectile_collision(&mut self, srv: &mut Server, net: u32, sqr: f32) {
        let live = &self.inventory.throwables.projectiles[&net];
        match live.class {
            Class::Scp018 if live.ball.is_none() => {
                let mut w = NetworkWriter::with_capacity(4);
                w.write_f32(sqr);
                srv.send_rpc(
                    net,
                    0,
                    function_hash(SCP018_BOUNCE_RPC),
                    w.as_slice(),
                    RELIABLE,
                    true,
                );
                let activation = projectile(live.kind)
                    .and_then(|p| p.scp018.as_ref())
                    .map_or(f32::MAX, |s| s.activation);
                if sqr >= activation {
                    self.setup_ball(net);
                    self.projectile_activate(srv, net);
                    self.lock_pickup(net);
                }
            }
            Class::Scp2176 if sqr >= ACTIVATE_SQR => {
                self.projectile_activate(srv, net);
                if sqr >= SHATTER_SQR {
                    self.fuse_end(srv, net);
                } else if !self.inventory.throwables.projectiles[&net].played {
                    let live = self.inventory.throwables.projectiles.get_mut(&net).unwrap();
                    live.played = true;
                    let target = match self.pickup(net).map(|p| p.extra) {
                        Some(Extra::Scp2176(t, _)) => t,
                        _ => 0.,
                    };
                    self.set_pickup_extra(net, Extra::Scp2176(target, true));
                    srv.send_rpc(
                        net,
                        0,
                        function_hash(SCP2176_SOUND_RPC),
                        &[],
                        RELIABLE,
                        true,
                    );
                }
            }
            _ => {}
        }
    }

    /// Whether a fuse burns.
    pub(crate) fn projectile_live(&self, net: u32) -> bool {
        self.inventory.throwables.projectiles.get(&net).is_some_and(|live| live.target.is_some())
    }

    /// Scp2176Projectile.ServerImmediatelyShatter.
    pub(crate) fn immediately_shatter(&mut self, srv: &mut Server, net: u32) {
        self.projectile_activate(srv, net);
        self.fuse_end(srv, net);
    }

    /// TimeGrenade.ServerFuseEnd and the subclass overrides.
    fn fuse_end(&mut self, srv: &mut Server, net: u32) {
        let Some(live) = self.inventory.throwables.projectiles.get(&net).cloned() else {
            return;
        };
        let Some(position) = self.projectile_position(net) else {
            return;
        };
        let (kind, player) = (live.kind, live.owner.hub.map(Player));
        let position = <[f32; 3]>::from(position).into();
        let pickup = api::Pickup(net);
        let Some(asked) = ask!(self, srv, ProjectileExploding { pickup, kind, player, position }) else {
            // It stays as a dud.
            if let Some(live) = self.inventory.throwables.projectiles.get_mut(&net) {
                live.target = None;
            }
            return;
        };
        let position = Vector::from(crate::plugins::point(asked.position));
        match live.class {
            Class::Explosion => {
                self.spawn_explosion_effect(srv, position, live.kind);
                self.destroy_pickup(srv, net);
                if let Some(settings) = projectile(live.kind).and_then(|p| p.explosion.as_ref()) {
                    self.explode(srv, &live.owner, position, settings, GRENADE);
                }
            }
            Class::Flash => {
                self.spawn_explosion_effect(srv, position, live.kind);
                self.destroy_pickup(srv, net);
                if live.owner.role.team() != Team::Scps {
                    self.flash(srv, &live.owner, position, live.kind);
                }
            }
            Class::Scp2176 => {
                self.spawn_explosion_effect(srv, position, live.kind);
                self.destroy_pickup(srv, net);
                self.shatter(srv, &live.owner, position, live.kind);
            }
            Class::Scp018 => {
                self.server_explode(srv, position, &live.owner, SCP018);
                self.destroy_pickup(srv, net);
            }
            Class::Flyby => {}
        }
        tell!(self, srv, ProjectileExploded { kind, player, position: asked.position });
    }

    fn projectile_position(&self, net: u32) -> Option<Vector<f32>> {
        self.inventory.pickups.bodies.get(&net).map(|b| b.position)
    }

    /// ExplosionUtils.ServerSpawnEffect.
    pub(crate) fn spawn_explosion_effect(
        &self,
        srv: &mut Server,
        position: Vector<f32>,
        kind: ItemType,
    ) {
        let mut w = NetworkWriter::with_capacity(10);
        w.write_u16(const { message_id(EXPLOSION) });
        w.write_u8(kind as i32 as u8);
        self.layout
            .relative(position.into(), 0.)
            .unwrap_or_default()
            .write_position(&mut w);
        self.send_authenticated(srv, &w);
    }

    /// ExplosionUtils.ServerExplode with the HE grenade settings.
    pub(crate) fn server_explode(
        &mut self,
        srv: &mut Server,
        position: Vector<f32>,
        attacker: &Footprint,
        kind: u8,
    ) {
        let Some(settings) = he_settings() else {
            return;
        };
        self.spawn_explosion_effect(srv, position, ItemType::GrenadeHE);
        self.explode(srv, attacker, position, settings, kind);
    }

    /// HitboxIdentity.IsDamageable(RoleTypeId, RoleTypeId).
    pub(crate) fn role_damageable(&self, attacker: Role, victim: Role) -> bool {
        self.auth.config.friendly_fire || is_enemy(attacker.team(), victim.team())
    }

    /// ExplosionGrenade.Explode.
    pub(crate) fn explode(
        &mut self,
        srv: &mut Server,
        attacker: &Footprint,
        position: Vector<f32>,
        settings: &Explosion,
        kind: u8,
    ) {
        let player = attacker.hub.map(Player);
        let shown = ExplosionKind::from_index(kind.into()).unwrap_or(ExplosionKind::Custom);
        let position = <[f32; 3]>::from(position).into();
        let Some(asked) = ask!(self, srv, ExplosionSpawning { player, position, kind: shown }) else {
            return;
        };
        let position = Vector::from(crate::plugins::point(asked.position));
        // ExplosionGrenade.OnExploded subscribers.
        self.hazards_exploded(srv, position.into());
        let radius = settings.radius;
        self.scp244_exploded(position, |distance| evaluate(&settings.damage, distance), radius);
        // IDestructible hitboxes, one per player. OverlapSphere has no defined
        // order, so prefab order picks the hitbox.
        let mut ids = self.hub_ids();
        ids.sort_unstable();
        for id in ids {
            let Some(role) = self.current_role(id).map(|r| r.role) else {
                continue;
            };
            if !self.movement.active(id) {
                continue;
            }
            let Some(center) = srv.identity(id).map(|i| Vector::from(i.position)) else {
                continue;
            };
            let Some(boxes) = self.hitboxes(id, center) else {
                continue;
            };
            // The first hitbox with a clear line to its CenterOfMass is used.
            let hit = boxes.overlap_sphere(position, radius).into_iter().find(|&i| {
                !self
                    .layout
                    .scene
                    .obstructed(boxes.center(i).into(), position.into(), ATTACK)
            });
            let Some(hit) = hit else {
                continue;
            };
            let offset = boxes.center(hit) - position;
            let magnitude = offset.norm();
            let dir = if magnitude > 1e-6 {
                offset / magnitude
            } else {
                Vector::zeros()
            };
            let mut damage = evaluate(&settings.damage, magnitude);
            if role.team() == Team::Scps {
                damage *= settings.scp;
                let hume = self.stats(id).map_or(0., |s| s.cur(StatId::HumeShield));
                if hume > 0. || self.stats(id).is_some() {
                    damage = if damage * settings.hume < hume {
                        damage * settings.hume
                    } else {
                        damage + hume / settings.hume
                    };
                }
            }
            let force =
                dir * ((1. - magnitude / radius) * settings.force) + Vector::y() * settings.lift;
            if damage <= 0. {
                continue;
            }
            let mut handler =
                self.explosion_damage(id, attacker.clone(), force.into(), damage, 50, kind);
            handler.hitbox = boxes.kind(hit);
            if !self.deal_damage(srv, id, handler) {
                continue;
            }
            let duration = evaluate(&settings.effect, magnitude);
            let own = attacker.hub == Some(id);
            let victim = self.current_role(id).map_or(Role::None, |r| r.role);
            if duration > 0.
                && victim.is_alive()
                && (own || self.role_damageable(attacker.role, victim))
            {
                let minimal = settings.minimal;
                for (effect, scale) in [
                    (BURNED, settings.burned),
                    (DEAFENED, settings.deafened),
                    (CONCUSSED, settings.concussed),
                ] {
                    let time = duration * scale;
                    if time >= minimal {
                        self.enable_effect(id, effect, time);
                    }
                }
            }
            if let Some(hub) = attacker
                .hub
                .filter(|&h| !own && self.sessions.contains_key(&h))
            {
                self.sized_hitmarker(srv, hub, 1., true);
            }
        }
        // ExplodeDestructible for BreakableGlass: no effects and no hitmarker.
        let mut panes = self.layout.scene.glass_in_sphere(position, radius);
        panes.retain(|p| !self.layout.scene.obstructed(p.center.into(), position.into(), ATTACK));
        panes.dedup_by_key(|p| p.window);
        for pane in panes {
            let damage = evaluate(&settings.damage, (pane.center - position).norm());
            if damage > 0. {
                self.damage_window(srv, pane.window, damage, Some(attacker));
            }
        }
        // ExplodeDestructible for a ShootingTarget.
        for net in self.targets_in_sphere(position, radius) {
            let Some(center) = self.target_center(net) else {
                continue;
            };
            let distance = (center - position).norm();
            let damage = evaluate(&settings.damage, distance);
            if damage > 0. && !self.layout.scene.obstructed(center.into(), position.into(), ATTACK) {
                let push = (center - position) / distance * ((1. - distance / radius) * settings.force);
                let force = push + Vector::y() * settings.lift;
                let handler = self.explosion_damage(net, attacker.clone(), force.into(), damage, 50, kind);
                self.damage_target(srv, net, &handler, center);
            }
        }
        // InteractableCollider doors.
        for door in self.doors_in_sphere(position.into(), radius) {
            let distance = (Vector::from(self.door_position(door)) - position).norm();
            let damage = evaluate(&settings.door, distance);
            if damage > 0. {
                self.damage_door(
                    srv,
                    door,
                    damage,
                    crate::layout::doors::damage::GRENADE,
                    attacker.hub,
                );
            }
        }
        // IExplosionTrigger (TimedGrenadePickup) and attached rigidbodies.
        let mut nets: Vec<u32> = self.inventory.pickups.bodies.keys().copied().collect();
        nets.sort_unstable();
        for net in nets {
            let Some(body) = self.inventory.pickups.bodies.get(&net) else {
                continue;
            };
            let at = body.position;
            let distance = (at - position).norm();
            if distance > radius {
                continue;
            }
            let blocked = self
                .layout
                .scene
                .obstructed(at.into(), position.into(), ATTACK);
            let timed = !self.inventory.throwables.projectiles.contains_key(&net)
                && self.pickup(net).is_some_and(|p| {
                    projectile(p.info.kind).is_some_and(|d| {
                        matches!(class_of(&d.cls), Some(Class::Explosion | Class::Flash))
                    })
                });
            if timed && distance / radius <= CHAIN_RANGE && !blocked {
                self.inventory
                    .throwables
                    .chain
                    .push((net, attacker.clone()));
            }
            let weight = self.pickup(net).map_or(1., |p| p.info.weight);
            let body = self.inventory.pickups.bodies.get_mut(&net).unwrap();
            if body.kinematic || blocked {
                continue;
            }
            // Rigidbody.AddExplosionForce with ForceMode.VelocityChange.
            let mass = (((weight - 0.5) / (10. - 0.5)).clamp(0., 1.)) * 3. + 1.;
            let origin = position - Vector::y() * (settings.lift / mass);
            let dir = (at - origin).try_normalize(1e-6).unwrap_or_else(Vector::y);
            body.velocity += dir * (settings.force / mass) * (1. - distance / radius);
            body.wake();
        }
        tell!(self, srv, ExplosionSpawned { player, position: asked.position, kind: shown });
    }

    /// StatusEffectBase.ServerSetState through EnableEffect(duration, addDuration: true).
    pub(crate) fn enable_effect(&mut self, id: u32, effect: usize, duration: f32) {
        let Some(current) = self.get::<crate::state::PlayerEffectsController>(id, 2) else {
            return;
        };
        let intensity = current.values[effect].max(1);
        self.edit::<crate::state::PlayerEffectsController>(id, 2, 1)
            .add_duration(effect, intensity, duration);
    }

    fn log_flash(&mut self, id: u32, what: &str, owner: &Footprint) {
        let text = format!(
            "{} has been {what} by {} using a flashbang grenade.",
            self.logged_name(id),
            self.footprint_name(owner)
        );
        self.log(crate::server_logs::Module::Throwable, crate::server_logs::Type::GameEvent, &text);
    }

    /// FlashbangGrenade.ServerFuseEnd after the SCP owner check.
    fn flash(
        &mut self,
        srv: &mut Server,
        owner: &Footprint,
        position: Vector<f32>,
        kind: ItemType,
    ) {
        let Some(settings) = projectile(kind).and_then(|p| p.flash.as_ref()) else {
            return;
        };
        let range = settings.blinding.last().map_or(0., |k| k.0);
        let mut hits = 0;
        let mut ids = self.hub_ids();
        ids.sort_unstable();
        for id in ids {
            let Some(role) = self.current_role(id).map(|r| r.role) else {
                continue;
            };
            let Some(at) = srv.identity(id).map(|i| Vector::from(i.position)) else {
                continue;
            };
            if (position - at).norm_squared() > range * range
                || owner.hub == Some(id)
                || !self.role_damageable(owner.role, role)
            {
                continue;
            }
            // IFlashbangImmunityRole: SCP-106 while stalking and SCP-953 while
            // its essence does not regenerate.
            if (role == Role::Scp106 && self.motor_stalking(id))
                || (role == Role::Scp953 && !self.essence_regen_allowed(id))
            {
                continue;
            }
            let Some((camera, rotation)) = self.camera_pose(srv, id) else {
                continue;
            };
            if self.layout.scene.obstructed(
                position.into(),
                camera.into(),
                crate::layout::geometry::VISION,
            ) {
                continue;
            }
            let offset = position - camera;
            let mut distance = offset.norm();
            if self.layout.room_zone(at.into()) == Some(4) {
                distance /= settings.surface;
            }
            let forward = rotation * Vector::z();
            let facing =
                forward.dot(&offset.try_normalize(1e-6).unwrap_or_else(Vector::zeros)) >= 0.5;
            let blinding = if facing {
                evaluate(&settings.blinding, distance)
            } else {
                evaluate(&settings.away, distance)
            };
            let blur = if facing {
                blinding
            } else {
                evaluate(&settings.away_deafen, distance)
            };
            let deafen = if facing {
                evaluate(&settings.deafen, distance)
            } else {
                blur * settings.blind
            };
            if deafen > settings.minimal {
                self.enable_effect(id, DEAFENED, deafen);
                self.log_flash(id, "deafened", owner);
            }
            let flashed = self
                .get::<crate::state::PlayerEffectsController>(id, 2)
                .is_some_and(|e| e.values[FLASHED] != 0);
            if blinding > settings.minimal && !flashed {
                hits += 1;
                self.enable_effect(id, FLASHED, blinding * settings.blind);
                self.log_flash(id, "flashed", owner);
            }
            if distance <= 10. {
                self.enable_effect(id, BLURRED, blur * settings.blind + settings.blur * blur);
                self.log_flash(id, "blinded", owner);
            }
        }
        if let Some(hub) = owner
            .hub
            .filter(|&h| hits > 0 && self.sessions.contains_key(&h))
        {
            self.sized_hitmarker(srv, hub, hits as f32, true);
        }
    }

    /// TimedGrenadePickup.Update: replace an exploded-near pickup with a live projectile.
    fn replace_timed_pickup(&mut self, srv: &mut Server, pickup: u32, attacker: Footprint) {
        let Some(info) = self.pickup(pickup).map(|p| p.info) else {
            return;
        };
        let Some(data) = projectile(info.kind) else {
            return;
        };
        let Some(body) = self.inventory.pickups.bodies.get(&pickup).cloned() else {
            return;
        };
        let info = Info {
            flags: info.flags | Info::LOCKED,
            ..info
        };
        let rotation = super::pickups::components(&body.rotation);
        let Some(net) = self.spawn_pickup_prefab(
            srv,
            data.asset,
            info,
            body.position.into(),
            rotation,
            |_| {},
        ) else {
            return;
        };
        if let Some(new) = self.inventory.pickups.bodies.get_mut(&net) {
            new.velocity = body.velocity;
            new.angular = body.angular;
            new.previous_owner = attacker.hub;
            new.wake();
        }
        if let Some(live) = self.inventory.throwables.projectiles.get_mut(&net) {
            live.owner = attacker;
        }
        self.projectile_activate(srv, net);
        self.destroy_pickup(srv, pickup);
    }

    /// Scp2176Projectile.ServerShatter.
    fn shatter(
        &mut self,
        srv: &mut Server,
        owner: &Footprint,
        position: Vector<f32>,
        kind: ItemType,
    ) {
        if owner.is_set && owner.role.team() == Team::Scps {
            return;
        }
        let Some(room) = self.layout.room_at(position.into()) else {
            return;
        };
        // SignalLostHandler: SCP-079 is looking through one of the room's cameras.
        let watching = |id: &u32| self.computer_camera(*id).is_some_and(|c| c.room == room);
        if let Some(hub) = owner.hub.filter(|_| owner.is_set && self.computers.keys().any(watching)) {
            self.achieve(srv, hub, crate::achievements::Name::SignalLost);
        }
        self.shatter_camera(srv, room);
        let lockdown = projectile(kind).and_then(|p| p.lockdown).unwrap_or(13.);
        let gate = self
            .teslas
            .gates
            .iter()
            .position(|g| self.layout.room_at(g.position) == Some(room));
        if let Some(index) = gate {
            self.tesla_overload(srv, index, lockdown);
        }
        self.shatter_lights(
            room,
            if gate.is_some() {
                lockdown - 1.
            } else {
                lockdown
            },
        );
        let in_progress = self.warhead_in_progress();
        for door in self.doors_in_room(room) {
            let d = &self.doors.list[door];
            if d.ignore_lockdowns() {
                continue;
            }
            let locks = d.vars.locks;
            if !d.vars.target && locks & (LOCKDOWN_079 | LOCKDOWN_2176 | REGULAR_079) != 0 {
                self.unlock_later(door, 0., LOCKDOWN_2176);
                if !self.door_bypass_2176(door) {
                    self.door_set_target(door, true);
                }
                continue;
            }
            let mode = crate::layout::doors::lock_mode(locks);
            use crate::layout::doors::mode::{CAN_CLOSE, SCP_OVERRIDE};
            if mode & (CAN_CLOSE | SCP_OVERRIDE) != 0 {
                self.door_change_lock(door, LOCKDOWN_2176, true);
                self.unlock_later(door, lockdown, LOCKDOWN_2176);
                if !in_progress || locks & WARHEAD == 0 {
                    self.door_set_target(door, false);
                }
            }
        }
    }

    /// DoorVariant.UnlockLater.
    fn unlock_later(&mut self, door: usize, delay: f32, reason: u16) {
        let at = self.inventory.throwables.time + f64::from(delay);
        self.inventory
            .throwables
            .unlocks
            .retain(|&(i, _, r)| i != door || r != reason);
        self.inventory.throwables.unlocks.push((door, at, reason));
    }
    fn process_unlocks(&mut self) {
        let now = self.inventory.throwables.time;
        let (due, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.inventory.throwables.unlocks)
            .into_iter()
            .partition(|u| u.1 <= now);
        self.inventory.throwables.unlocks = rest;
        for (door, _, reason) in due {
            self.door_change_lock(door, reason, false);
        }
    }

    /// Scp018Projectile.SetupModule: Scp018Physics replaces PickupStandardPhysics.
    fn setup_ball(&mut self, net: u32) {
        let now = self.inventory.throwables.time;
        let Some(body) = self.inventory.pickups.bodies.get_mut(&net) else {
            return;
        };
        body.kinematic = true;
        let velocity = body.velocity;
        let raw = body.position;
        let position = self.quantize(raw);
        let start = Bounce {
            vertical: velocity.y,
            position,
            time: now,
        };
        let mut ball = BallPhysics {
            buffer: VecDeque::new(),
            last_velocity: velocity,
            last_position: position,
            last_safe: None,
            last_time: now,
            out_of_bounds: false,
            prev: start,
            next: start,
            speed: 0.,
            activation: now,
            damaged: Vec::new(),
            prev_flyby: None,
        };
        let Some(settings) = self.ball_settings(net) else {
            return;
        };
        ball.next = self.precompute_bounce(&mut ball, settings);
        self.inventory
            .throwables
            .projectiles
            .get_mut(&net)
            .unwrap()
            .ball = Some(ball);
    }

    fn ball_settings(&self, net: u32) -> Option<&'static super::throwables::Scp018> {
        projectile(self.inventory.throwables.projectiles.get(&net)?.kind)?
            .scp018
            .as_ref()
    }

    /// `new RelativePosition(p).Position`: the 1/256 m waypoint grid.
    fn quantize(&self, p: Vector<f32>) -> Vector<f32> {
        self.layout
            .relative(p.into(), 0.)
            .and_then(|r| {
                let q = r.relative.map(|v| (v * 256.) as i16 as f32 / 256.);
                self.layout.absolute(r.waypoint, q)
            })
            .map_or(p, Vector::from)
    }
    fn out_of_range(&self, p: Vector<f32>) -> bool {
        self.layout.relative(p.into(), 0.).is_none_or(|r| {
            r.relative
                .iter()
                .any(|v| !(f32::from(i16::MIN)..=f32::from(i16::MAX)).contains(&(v * 256.)))
        })
    }

    /// Scp018Physics.PrecomputeNextBounce.
    fn precompute_bounce(
        &mut self,
        ball: &mut BallPhysics,
        settings: &super::throwables::Scp018,
    ) -> Bounce {
        loop {
            let magnitude = ball.last_velocity.norm();
            let max = magnitude * 0.1;
            let (hit, point, distance, normal) = self.sphere_cast(ball, settings.radius, max);
            // Check the unsaturated coordinates. Conversion to i16 clamps them
            // at the waypoint limit, which would predict free fall forever.
            ball.out_of_bounds = self.out_of_range(point);
            ball.last_position = self.quantize(point);
            if hit && magnitude > 0. {
                // Coincident surfaces can report repeated zero-time impacts.
                ball.last_time += f64::from((distance / magnitude).max(0.001));
                // BounceTrajectory.
                let v = ball.last_velocity;
                let reflected = v - normal * 2. * v.dot(&normal);
                let speed = reflected.norm();
                if speed > 0. {
                    ball.last_velocity =
                        reflected / speed * (speed + settings.bounce).min(settings.max);
                }
                break;
            }
            ball.last_time += f64::from(0.1f32);
            ball.last_velocity += Vector::y() * GRAVITY * 0.1;
            if ball.out_of_bounds {
                break;
            }
        }
        Bounce {
            vertical: ball.last_velocity.y,
            position: ball.last_position,
            time: ball.last_time,
        }
    }

    /// Scp018Physics.TrySphereCast.
    fn sphere_cast(
        &mut self,
        ball: &mut BallPhysics,
        radius: f32,
        max: f32,
    ) -> (bool, Vector<f32>, f32, Vector<f32>) {
        let mut origin = ball.last_position;
        let mut dir = ball
            .last_velocity
            .try_normalize(1e-9)
            .unwrap_or_else(Vector::zeros);
        if self.layout.scene.check_sphere(origin.into(), radius) {
            if let Some(safe) = ball.last_safe {
                origin = safe;
                dir = crate::unity_random::stream().inside_unit_sphere();
            }
        }
        let length = max + 0.04;
        let shape = Ball::new(radius);
        let hit = self.inventory.pickups.scratch.sweep(
            &self.layout.scene,
            &shape,
            origin,
            dir * length,
            0.,
        );
        match hit {
            Some(hit) if dir.norm_squared() > 0. => {
                let distance = length * hit.fraction.clamp(0., 1.);
                let normal = hit.normal.try_normalize(1e-6).unwrap_or_else(Vector::y);
                let point = origin + dir * (distance - 0.04) + normal * hit.recovery;
                ball.last_safe = Some(origin);
                (true, point, distance, normal)
            }
            _ => (false, origin + dir * max, max, Vector::y()),
        }
    }

    /// Scp018Physics.ServerUpdatePrediction, then Scp018Projectile.Update.
    fn update_ball(&mut self, srv: &mut Server, net: u32) {
        let Some(settings) = self.ball_settings(net) else {
            return;
        };
        let Some(mut ball) = self
            .inventory
            .throwables
            .projectiles
            .get_mut(&net)
            .and_then(|l| l.ball.take())
        else {
            return;
        };
        let now = self.inventory.throwables.time;
        while !ball.out_of_bounds && ball.last_time - f64::from(0.2f32) < now {
            let data = self.precompute_bounce(&mut ball, settings);
            ball.buffer.push_back(data);
            let mut w = NetworkWriter::with_capacity(19);
            w.write_f64(self.network_time(srv, data.time));
            self.layout
                .relative(data.position.into(), 0.)
                .unwrap_or_default()
                .write_position(&mut w);
            w.write_f32(data.vertical);
            let mut payload = NetworkWriter::new();
            payload
                .write_array_segment_and_size(Some(w.as_slice()))
                .ok();
            srv.send_rpc(
                net,
                0,
                function_hash(SCP018_PHYSICS_RPC),
                payload.as_slice(),
                RELIABLE,
                true,
            );
        }
        // Scp018Physics.Position.
        let mut bounced = false;
        let mut position = None;
        while now > ball.next.time {
            let Some(data) = ball.buffer.pop_front() else {
                position = Some(ball.next.position);
                break;
            };
            ball.prev = ball.next;
            ball.next = data;
            bounced = true;
        }
        let position = position.unwrap_or_else(|| {
            let (p0, p1) = (ball.prev.position, ball.next.position);
            let t = (now - ball.prev.time) as f32;
            let total = ((ball.next.time - ball.prev.time) as f32).max(1e-6);
            if bounced {
                let velocity = (p1 - p0).norm() / total;
                ball.speed = velocity;
                self.register_bounce(srv, &mut ball, net, settings, p0);
            }
            let fall = |e: f32| ball.prev.vertical * e + GRAVITY / 2. * e * e;
            let correction = p1.y - p0.y - fall(total);
            let s = t / total;
            let y = p0.y + fall(t) + correction * s;
            let (mut a, mut b) = (p0, p1);
            a.y = y;
            b.y = y;
            a + (b - a) * s
        });
        if let Some(body) = self.inventory.pickups.bodies.get_mut(&net) {
            body.position = position;
        }
        if let Some(identity) = srv.identity_mut(net) {
            identity.position = position.into();
        }
        // Flyby hitreg along the segment since the last frame.
        if let Some((prev, last_time)) = ball.prev_flyby.filter(|(_, t)| now > *t) {
            let motion = position - prev;
            let velocity = motion / (now - last_time) as f32;
            let damage = evaluate(&settings.damage, ball.speed);
            let ignore_ff = !self.inventory.throwables.projectiles[&net].owner.is_set
                || now > ball.activation + f64::from(settings.ff);
            let owner = self.inventory.throwables.projectiles[&net].owner.clone();
            let mut ids = self.hub_ids();
            ids.sort_unstable();
            for id in ids {
                if ball.damaged.contains(&id) || damage <= 0. {
                    continue;
                }
                let Some(center) = srv.identity(id).map(|i| Vector::from(i.position)) else {
                    continue;
                };
                let Some(boxes) = self.hitboxes(id, center) else {
                    continue;
                };
                let touched = boxes.overlap_capsule(prev, position, settings.flyby);
                let Some(&touched) = touched.last() else {
                    continue;
                };
                ball.damaged.push(id);
                let scp = self
                    .current_role(id)
                    .is_some_and(|r| r.role.team() == Team::Scps);
                let amount = if scp { damage * settings.scp } else { damage };
                let mut handler = crate::damage::DamageHandler::new(
                    crate::damage::Kind::Scp018 {
                        ball_velocity: velocity.into(),
                    },
                    amount,
                    owner.clone(),
                );
                // Scp018DamageHandler with IgnoreFriendlyFire forces full friendly fire.
                handler.force_full_friendly_fire = ignore_ff;
                handler.hitbox = boxes.kind(touched);
                self.deal_damage(srv, id, handler);
            }
        }
        ball.prev_flyby = Some((position, now));
        if let Some(live) = self.inventory.throwables.projectiles.get_mut(&net) {
            live.ball = Some(ball);
        }
    }

    /// Scp018Projectile.RegisterBounce: glass and doors inside the bounce hitreg sphere.
    fn register_bounce(
        &mut self,
        srv: &mut Server,
        ball: &mut BallPhysics,
        net: u32,
        settings: &super::throwables::Scp018,
        point: Vector<f32>,
    ) {
        let damage = evaluate(&settings.damage, ball.speed);
        let attacker = self.inventory.throwables.projectiles[&net].owner.clone();
        let owner = attacker.hub;
        for pane in self.layout.scene.glass_in_sphere(point, settings.hitreg) {
            self.damage_window(srv, pane.window, damage, Some(&attacker));
        }
        for door in self.doors_in_sphere(point.into(), settings.hitreg) {
            self.damage_door(
                srv,
                door,
                damage * settings.door,
                crate::layout::doors::damage::GRENADE,
                owner,
            );
        }
        ball.damaged.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::throwables::tests::{holding, tick};

    fn spawn(l: &mut crate::test_support::Lobby, kind: ItemType, at: Vector<f32>) -> u32 {
        let info = Info {
            kind,
            serial: 900,
            weight: 0.5,
            flags: 0,
        };
        let asset = projectile(kind).unwrap().asset;
        l.world
            .spawn_pickup_prefab(
                &mut l.server,
                asset,
                info,
                at.into(),
                [0., 0., 0., 1.],
                |_| {},
            )
            .unwrap()
    }

    #[test]
    fn prefab_settings_and_message_ids() {
        let he = he_settings().unwrap();
        assert_eq!((he.radius, he.scp, he.burned), (9., 3., 15.));
        assert_eq!(evaluate(&he.damage, 2.), 300.);
        assert_eq!(evaluate(&he.damage, 9.), 0.);
        let flash = projectile(ItemType::GrenadeFlash).unwrap();
        assert_eq!(flash.fuse, Some(2.8));
        assert_eq!(flash.flash.as_ref().unwrap().blind, 6.);
        let ball = projectile(ItemType::SCP018).unwrap();
        assert_eq!((ball.asset, ball.fuse), (3525743409, Some(80.)));
        assert_eq!(ball.scp018.as_ref().unwrap().activation, 16.);
        assert_eq!(projectile(ItemType::SCP2176).unwrap().lockdown, Some(13.));
        assert_eq!(function_hash(SCP018_BOUNCE_RPC), -734142472i32 as u16);
        assert_eq!(function_hash(SCP018_PHYSICS_RPC), 1041392993i32 as u16);
        assert_eq!(function_hash(SCP2176_SOUND_RPC), 1009999061i32 as u16);
    }

    #[tokio::test]
    async fn explosions_bounces_and_impacts_break_glass() {
        let (mut l, a, _, _) = holding(ItemType::GrenadeHE).await;
        l.world.generate_layout(&mut l.server, 1);
        let owner = l.world.footprint(a);
        let settings = he_settings().unwrap();
        // Covered by the wall line of sight out of range, broken next to it.
        let (window, from, dir) = l.world.exposed_window();
        l.world.explode(&mut l.server, &owner, from - dir * 60., settings, GRENADE);
        assert!(l.world.window_health(window) > 0.);
        l.world.explode(&mut l.server, &owner, from, settings, GRENADE);
        assert!(l.world.window_health(window) <= 0.);
        // Scp018Projectile.RegisterBounce.
        let (window, from, dir) = l.world.exposed_window();
        let net = spawn(&mut l, ItemType::SCP018, from);
        l.world.projectile_thrown(&mut l.server, net, owner);
        l.world.setup_ball(net);
        let mut ball = l.world.inventory.throwables.projectiles[&net].ball.clone().unwrap();
        ball.speed = 30.;
        let ball_settings = l.world.ball_settings(net).unwrap();
        l.world.register_bounce(&mut l.server, &mut ball, net, ball_settings, from + dir * 0.45);
        assert!(l.world.window_health(window) <= 0.);
        l.world.destroy_pickup(&mut l.server, net);
        // CollisionDetectionPickup: 0.5 kg at 10 m/s carry 25 J, 10 damage.
        let (window, from, dir) = l.world.exposed_window();
        let health = l.world.window_health(window);
        let net = spawn(&mut l, ItemType::GrenadeHE, from);
        l.world.inventory.pickups.bodies.get_mut(&net).unwrap().velocity = dir * 10.;
        for _ in 0..5 {
            l.world.update_pickups(&mut l.server, 0.02);
        }
        let damage = health - l.world.window_health(window);
        assert!((9. ..10.5).contains(&damage), "{damage}");
    }

    #[tokio::test]
    async fn explosion_damages_through_armor_applies_effects_and_hitmarks() {
        let (mut l, a, b, _) = holding(ItemType::GrenadeHE).await;
        let at = Vector::from(l.server.identity(b).unwrap().position);
        let mut settings: Explosion = serde_json::from_str(
            r#"{"radius":9,"scp":3,"damage":[[0,10,0,0],[9,10,0,0]],"effect":[[0,1,0,0],[9,1,0,0]],
            "door":[[0,0,0,0]],"burned":15,"deafened":1,"concussed":0.5,"minimal":0.8,"force":9,"lift":1,"hume":2}"#,
        )
        .unwrap();
        let mut owner = l.world.footprint(a);
        // Class-D on Class-D is friendly fire, disabled by default.
        owner.role = Role::NtfSergeant;
        let hp = l.world.stats(b).unwrap().cur(StatId::Health);
        l.drain();
        l.world.explode(
            &mut l.server,
            &owner,
            at + Vector::y() * 0.5,
            &settings,
            GRENADE,
        );
        let after = l.world.stats(b).unwrap().cur(StatId::Health);
        assert!((hp - after - 10.).abs() < 1e-3, "{hp} {after}");
        let fx = &l
            .world
            .get::<crate::state::PlayerEffectsController>(b, 2)
            .unwrap()
            .values;
        assert_eq!((fx[BURNED], fx[DEAFENED], fx[CONCUSSED]), (1, 1, 0));
        // The thrower took the same self damage and gets a hitmarker for b only.
        assert!(!l.outgoing(a, "Hitmarker+HitmarkerMessage").is_empty());
        // The real curve kills an unarmored Class-D at point blank.
        settings = serde_json::from_str(
            &serde_json::to_string(&serde_json::json!({
            "radius":9,"scp":3,"damage":[[0,300,0,0]],"effect":[[0,0,0,0]],"door":[[0,0,0,0]],
            "burned":15,"deafened":1,"concussed":8,"minimal":0.8,"force":9,"lift":1,"hume":2}))
            .unwrap(),
        )
        .unwrap();
        l.world.explode(
            &mut l.server,
            &owner,
            at + Vector::y() * 0.5,
            &settings,
            GRENADE,
        );
        assert_eq!(l.world.current_role(b).unwrap().role, Role::Spectator);
    }

    #[tokio::test]
    async fn flashbang_blinds_a_facing_enemy_but_not_the_thrower() {
        let (mut l, a, b, _) = holding(ItemType::GrenadeFlash).await;
        let (camera, rotation) = l.world.camera_pose(&l.server, b).unwrap();
        let at = camera + rotation * Vector::z() * 1.5;
        let mut owner = l.world.footprint(a);
        // Class-D on Class-D is friendly: only enemies are flashed.
        owner.role = Role::NtfSergeant;
        l.drain();
        l.world
            .flash(&mut l.server, &owner, at, ItemType::GrenadeFlash);
        let fx = l
            .world
            .get::<crate::state::PlayerEffectsController>(b, 2)
            .unwrap()
            .values
            .clone();
        assert_eq!((fx[FLASHED], fx[BLURRED], fx[DEAFENED]), (1, 1, 1));
        let own = l
            .world
            .get::<crate::state::PlayerEffectsController>(a, 2)
            .unwrap();
        assert_eq!(own.values[FLASHED], 0);
        assert_eq!(l.outgoing(a, "Hitmarker+HitmarkerMessage").len(), 1);
        // SCP owners never flash anyone.
        owner.role = Role::Scp173;
        let projectile = spawn(&mut l, ItemType::GrenadeFlash, at);
        let live = l
            .world
            .inventory
            .throwables
            .projectiles
            .get_mut(&projectile)
            .unwrap();
        live.owner = owner;
        live.target = Some(0.);
        l.world
            .edit::<crate::state::PlayerEffectsController>(b, 2, 1)
            .change(FLASHED, 0);
        tick(&mut l, 0.02);
        assert!(l.server.identity(projectile).is_none());
        let fx = &l
            .world
            .get::<crate::state::PlayerEffectsController>(b, 2)
            .unwrap()
            .values;
        assert_eq!(fx[FLASHED], 0);
    }

    #[tokio::test]
    async fn explosions_chain_nearby_grenade_pickups_next_frame() {
        let (mut l, a, _, _) = holding(ItemType::GrenadeHE).await;
        let at = Vector::from(l.server.identity(a).unwrap().position) + Vector::y();
        let info = Info {
            kind: ItemType::GrenadeHE,
            serial: 77,
            weight: 0.5,
            flags: 0,
        };
        let pickup = l
            .world
            .spawn_pickup(&mut l.server, info, at.into(), [0., 0., 0., 1.], |_| {})
            .unwrap();
        assert!(!l
            .world
            .inventory
            .throwables
            .projectiles
            .contains_key(&pickup));
        let owner = l.world.footprint(a);
        l.world.explode(
            &mut l.server,
            &owner,
            at + Vector::x() * 0.5,
            he_settings().unwrap(),
            GRENADE,
        );
        l.world.update_projectiles(&mut l.server);
        assert!(l.server.identity(pickup).is_none());
        let (_, live) = l
            .world
            .inventory
            .throwables
            .projectiles
            .iter()
            .next()
            .unwrap();
        assert_eq!((live.class, live.owner.hub), (Class::Explosion, Some(a)));
    }

    #[tokio::test]
    async fn facility_floor_stops_grenades_and_activates_scp018() {
        let (mut l, a, _, _) = holding(ItemType::GrenadeHE).await;
        // HczTesla from sharedassets2, with the same mesh and layers used by the map.
        let origin = l.server.identity(a).unwrap().position;
        l.world.layout.scene = crate::layout::geometry::Scene::room(429455, origin);
        let at = Vector::from(origin) + Vector::y() * 1.6;
        let he = spawn(&mut l, ItemType::GrenadeHE, at);
        let flash = spawn(&mut l, ItemType::GrenadeFlash, at);
        let ball = spawn(&mut l, ItemType::SCP018, at);
        tick(&mut l, 0.8);
        for net in [he, flash, ball] {
            let body = &l.world.inventory.pickups.bodies[&net];
            assert!(body.position.y >= origin[1] - 0.1, "{body:?}");
        }
        assert!(l.world.inventory.throwables.projectiles[&ball]
            .ball
            .is_some());
        assert!(l.world.inventory.pickups.bodies[&ball].position.y > origin[1] + 0.5);
    }

    #[tokio::test]
    async fn wall_blocks_flash_and_frag_damage() {
        let (mut l, a, b, _) = holding(ItemType::GrenadeFlash).await;
        let (camera, _) = l.world.camera_pose(&l.server, b).unwrap();
        let at = camera + Vector::z() * 2.;
        let scene = &mut l.world.layout.scene;
        scene.colliders.insert(
            rapier3d::prelude::ColliderBuilder::cuboid(2., 2., 0.1)
                .translation(camera + Vector::z())
                .user_data(crate::layout::geometry::DEFAULT_LAYER),
        );
        scene.queries.update(&scene.colliders);
        let mut owner = l.world.footprint(a);
        owner.role = Role::NtfSergeant;
        l.world
            .flash(&mut l.server, &owner, at, ItemType::GrenadeFlash);
        let fx = l
            .world
            .get::<crate::state::PlayerEffectsController>(b, 2)
            .unwrap();
        assert_eq!(
            (fx.values[FLASHED], fx.values[BLURRED], fx.values[DEAFENED]),
            (0, 0, 0)
        );
        l.world
            .explode(&mut l.server, &owner, at, he_settings().unwrap(), GRENADE);
        assert_eq!(l.world.stats(b).unwrap().cur(StatId::Health), 100.);
    }

    #[tokio::test]
    async fn scp018_activates_on_a_fast_bounce_and_streams_bounce_predictions() {
        let (mut l, a, b, _) = holding(ItemType::SCP018).await;
        let at = Vector::from(l.server.identity(a).unwrap().position) + Vector::y() * 1.5;
        let scene = &mut l.world.layout.scene;
        for (center, half) in [
            (at - Vector::y() * 2., [10., 0.5, 10.]),
            (at + Vector::x() * 2., [0.1, 3., 10.]),
        ] {
            scene.colliders.insert(
                rapier3d::prelude::ColliderBuilder::cuboid(half[0], half[1], half[2])
                    .translation(center)
                    .user_data(crate::layout::geometry::MOVEMENT),
            );
        }
        scene.queries.update(&scene.colliders);
        let net = spawn(&mut l, ItemType::SCP018, at);
        assert_eq!(
            l.world.inventory.pickups.bodies[&net].rpc,
            function_hash(SCP018_PHYSICS_RPC)
        );
        // A slow bounce only plays the sound.
        l.world
            .inventory
            .pickups
            .bodies
            .get_mut(&net)
            .unwrap()
            .impacts
            .push(4.);
        l.drain();
        l.world.update_projectiles(&mut l.server);
        assert!(l.world.inventory.throwables.projectiles[&net]
            .ball
            .is_none());
        let rpcs = l.outgoing(b, "Mirror.RpcMessage");
        assert_eq!(
            u16::from_le_bytes([rpcs[0][7], rpcs[0][8]]),
            function_hash(SCP018_BOUNCE_RPC)
        );
        l.world
            .inventory
            .pickups
            .bodies
            .get_mut(&net)
            .unwrap()
            .velocity = Vector::new(9., -10., 0.);
        tick(&mut l, 0.16);
        assert!(l.world.inventory.throwables.projectiles[&net]
            .ball
            .is_some());
        assert!(l.world.inventory.pickups.bodies[&net].kinematic);
        assert_ne!(l.world.pickup(net).unwrap().info.flags & Info::LOCKED, 0);
        let start = l.world.inventory.pickups.bodies[&net].position;
        assert!(start.y >= at.y - 1.5);
        let ball = l.world.inventory.throwables.projectiles[&net]
            .ball
            .as_ref()
            .unwrap();
        assert!(ball.prev.vertical > 0.);
        assert!(ball.last_velocity.x < 0.);
        // The wall reflection sends the next segment back through the victim.
        let before = l.world.stats(b).unwrap().cur(StatId::Health);
        l.server.identity_mut(b).unwrap().position = ball.next.position.into();
        tick(&mut l, 0.3);
        assert!(l.world.stats(b).unwrap().cur(StatId::Health) < before);
        let rpcs = l.outgoing(b, "Mirror.RpcMessage");
        let physics: Vec<_> = rpcs
            .iter()
            .filter(|m| u16::from_le_bytes([m[7], m[8]]) == function_hash(SCP018_PHYSICS_RPC))
            .collect();
        assert!(!physics.is_empty());
        // ArraySegmentAndSize of the 19-byte Scp018Physics.RpcSize payload.
        // The first RPC is the 36-byte standard rigidbody sync before impact.
        let prediction = physics.last().unwrap();
        let tail = &prediction[prediction.len() - 23..];
        assert_eq!(&tail[..4], &20u32.to_le_bytes());
        tick(&mut l, 0.7);
        assert!((l.world.inventory.pickups.bodies[&net].position - start).norm() > 0.5);
        assert!(l.world.inventory.pickups.bodies[&net].position.y >= at.y - 1.5);
    }

    #[tokio::test]
    async fn scp2176_overloads_a_tesla_room_and_releases_the_lockdown() {
        let mut l = crate::test_support::Lobby::new(1, Default::default()).await;
        l.world.generate_layout(&mut l.server, 1);
        let gate = &l.world.teslas.gates[0];
        let (at, net, component) = (gate.position, gate.net_id, gate.component);
        let room = l.world.layout.room_at(at).unwrap();
        let door = l
            .world
            .doors_in_room(room)
            .into_iter()
            .find(|&i| {
                let d = &l.world.doors.list[i];
                !d.ignore_lockdowns() && d.vars.locks == 0
            })
            .unwrap();
        l.world.door_set_target(door, true);
        l.world.shatter(
            &mut l.server,
            &Footprint::default(),
            at.into(),
            ItemType::SCP2176,
        );
        assert!(l.world.is_in_darkened_room(at));
        assert_eq!(
            l.world
                .get::<crate::tesla::TeslaState>(net, component)
                .unwrap()
                .inactive_time,
            12.
        );
        assert_eq!(l.world.doors.list[door].vars.locks, LOCKDOWN_2176);
        assert!(!l.world.doors.list[door].vars.target);
        l.world.update_lights(12.);
        assert!(!l.world.is_in_darkened_room(at));
        l.world.inventory.throwables.time += 13.;
        l.world.process_unlocks();
        assert_eq!(l.world.doors.list[door].vars.locks, 0);
    }

    #[tokio::test]
    async fn scp2176_shatters_on_a_hard_impact() {
        let (mut l, a, b, _) = holding(ItemType::SCP2176).await;
        let at = Vector::from(l.server.identity(a).unwrap().position) + Vector::y();
        let net = spawn(&mut l, ItemType::SCP2176, at);
        l.world
            .inventory
            .pickups
            .bodies
            .get_mut(&net)
            .unwrap()
            .impacts
            .push(50.);
        l.drain();
        l.world.update_projectiles(&mut l.server);
        assert!(matches!(
            l.world.pickup(net).unwrap().extra,
            Extra::Scp2176(_, true)
        ));
        assert_ne!(l.world.pickup(net).unwrap().info.flags & Info::LOCKED, 0);
        l.world
            .inventory
            .pickups
            .bodies
            .get_mut(&net)
            .unwrap()
            .impacts
            .push(80.);
        l.world.update_projectiles(&mut l.server);
        assert!(l.server.identity(net).is_none());
        let effect = l.outgoing(b, "Utils.ExplosionUtils+GrenadeExplosionMessage");
        assert_eq!(effect[0][2], ItemType::SCP2176 as u8);
    }
}
