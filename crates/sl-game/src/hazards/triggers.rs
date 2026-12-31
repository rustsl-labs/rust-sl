//! Trigger colliders that act on whoever enters them: PitKiller with
//! PitDeath and ElevatorSquish, BarbedWireHazard, MetalGateHazard and
//! DoorCrusherExtension.
use crate::HashMap;
use crate::{
    damage::{translations, DamageHandler, KILL},
    inventory::{template, ItemType},
    layout::{doors::Crusher, geometry::{self, Pose}},
    roles::{RoleTypeId as Role, Team},
    stats::admin,
    world::World,
};
use crate::inventory::effects::index::BARBED_WIRE;
use crate::inventory::effects::index::PIT_DEATH;
use rapier3d::{
    parry::query::intersection_test,
    prelude::{Capsule, ColliderHandle, Cuboid, Vector},
};
use sl_core::{Server, RELIABLE};
use sl_mirror::rpc::function_hash;

const SQUISH: &str = "System.Void Interactables.Interobjects.ElevatorSquish::PlaySquishSound(UnityEngine.Vector3)";
const ALARM: &str = "System.Void Hazards.MetalGateHazard::RpcTriggerAlarm()";
/// PitDeath.MinAliveDuration and FallbackMaxDelay.
const MIN_ALIVE: f32 = 1.;
const MAX_FALL: f32 = 1.2;
/// BarbedWireHazard.EffectDuration.
const WIRE_DURATION: f32 = 0.05;
/// MetalGateHazard.LateUpdate forgets a pickup after five seconds.
const PICKUP_MEMORY: f64 = 5.;
/// ItemFlags.Metal.
const METAL_ITEM: u64 = 0x8000;

struct Volume {
    pose: Pose,
    half: Vector<f32>,
}
impl Volume {
    fn holds(&self, center: Vector<f32>, half: f32, radius: f32) -> bool {
        // Nearly everybody is far from all of them.
        let reach = self.half.norm() + half.max(radius) + 0.1;
        if (self.pose.translation.vector - center).norm_squared() > reach * reach {
            return false;
        }
        let capsule = Capsule::new_y((half - radius).max(0.), radius);
        let at = Pose::translation(center.x, center.y, center.z);
        intersection_test(&at, &capsule, &self.pose, &Cuboid::new(self.half)).unwrap_or(false)
    }
}
struct Gate {
    net: u32,
    component: usize,
    volume: Volume,
    players: Vec<u32>,
    pickups: Vec<u32>,
    /// The version of the items that `pickups` is of.
    seen: Option<u64>,
    /// _pickupsEntered.
    entered: HashMap<u16, f64>,
}
/// The DeathCollider of a DoorCrusherExtension.
struct DoorCrusher {
    door: usize,
    volume: Volume,
    /// ScpCrushDamage and IgnoreScps.
    scp_damage: f32,
    ignore_scps: bool,
    /// Whoever is inside while the collider is enabled.
    players: Vec<u32>,
}
#[derive(Default)]
pub(crate) struct Triggers {
    crushers: Vec<DoorCrusher>,
    wires: Vec<Volume>,
    gates: Vec<Gate>,
    /// The pits every player is inside of.
    inside: HashMap<u32, Vec<ColliderHandle>>,
    /// PitDeath._activeElapsed.
    falling: HashMap<u32, f32>,
}
impl Triggers {
    /// A BarbedWireHazard, or the MetalGateHazard component `gate`.
    pub(crate) fn add(&mut self, pose: Pose, half: Vector<f32>, gate: Option<(u32, usize)>) {
        let volume = Volume { pose, half };
        match gate {
            Some((net, component)) => self.gates.push(Gate {
                net,
                component,
                volume,
                players: Vec::new(),
                pickups: Vec::new(),
                seen: None,
                entered: HashMap::default(),
            }),
            None => self.wires.push(volume),
        }
    }
    pub(crate) fn add_crusher(&mut self, door: usize, root: &Pose, crusher: Crusher) {
        let Crusher(_, _, scp_damage, ignore, (center, rotation, half)) = crusher;
        self.crushers.push(DoorCrusher {
            door,
            volume: Volume { pose: root * geometry::pose(center, rotation), half: half.into() },
            scp_damage,
            ignore_scps: ignore != 0,
            players: Vec::new(),
        });
    }
}

impl World {
    /// Scp173MovementModule.IsHazardousCollider around a landing point.
    pub(crate) fn hazardous(&self, point: [f32; 3], radius: f32) -> bool {
        !self.layout.scene.pits(point, radius, radius).is_empty()
            || self.hazards.triggers.wires.iter().any(|w| w.holds(point.into(), radius, radius))
    }

    /// PitDeath.ValidatePlayer.
    fn pit_valid(&self, id: u32, active_time: f32) -> bool {
        let spared = |s: &crate::stats::PlayerStats| s.has_flag(admin::NOCLIP) || s.has_flag(admin::GOD_MODE);
        active_time >= MIN_ALIVE && !self.stats(id).is_none_or(spared)
    }

    pub(super) fn update_triggers(&mut self, srv: &mut Server, ids: &[u32], dt: f32) {
        let triggers = &mut self.hazards.triggers;
        triggers.inside.retain(|id, _| ids.contains(id));
        triggers.falling.retain(|id, _| ids.contains(id));
        for &id in ids {
            let capsule = self.motor_capsule(id).filter(|_| self.movement.active(id));
            let (Some((half, radius, grounded, alive)), Some(at)) = (capsule, srv.identity(id).map(|i| i.position)) else {
                self.hazards.triggers.inside.remove(&id);
                self.hazards.triggers.falling.remove(&id);
                continue;
            };
            self.enter_pits(srv, id, at, (half, radius), alive);
            self.fall_to_death(srv, id, grounded, alive, dt);
            if self.hazards.triggers.wires.iter().any(|w| w.holds(at.into(), half, radius)) && !self.ignores_wire(id) {
                let intensity = self.effect(id, BARBED_WIRE).max(1);
                self.set_timed_effect(id, BARBED_WIRE, intensity, WIRE_DURATION);
            }
        }
        self.update_metal_gates(srv, ids);
        self.update_crushers(srv, ids);
    }

    /// DoorCrusherExtension.Update and OnTriggerEnter. Enabling the collider
    /// also enters everyone already standing in it.
    fn update_crushers(&mut self, srv: &mut Server, ids: &[u32]) {
        for c in 0..self.hazards.triggers.crushers.len() {
            let door = self.hazards.triggers.crushers[c].door;
            if !self.doors.crushing(door) {
                self.hazards.triggers.crushers[c].players.clear();
                continue;
            }
            for &id in ids {
                let crusher = &self.hazards.triggers.crushers[c];
                let capsule = self.motor_capsule(id).filter(|_| self.movement.active(id)).zip(srv.identity(id));
                let inside = capsule
                    .is_some_and(|((half, radius, ..), i)| crusher.volume.holds(i.position.into(), half, radius));
                let before = crusher.players.contains(&id);
                let (scp_damage, ignore_scps) = (crusher.scp_damage, crusher.ignore_scps);
                let players = &mut self.hazards.triggers.crushers[c].players;
                if !inside {
                    players.retain(|&p| p != id);
                    continue;
                }
                if before {
                    continue;
                }
                players.push(id);
                let Some(role) = self.current_role(id).map(|r| r.role) else {
                    continue;
                };
                let scp = role.team() == Team::Scps;
                if role == Role::Scp106 || (ignore_scps && scp) {
                    continue;
                }
                let damage = if scp { scp_damage } else { KILL };
                self.deal_damage(srv, id, DamageHandler::universal(damage, translations::CRUSHED));
            }
        }
    }

    /// PitKiller.OnTriggerEnter.
    fn enter_pits(&mut self, srv: &mut Server, id: u32, at: [f32; 3], (half, radius): (f32, f32), alive: f32) {
        let mut pits = self.layout.scene.pits(at, half, radius);
        // ElevatorSquish switches the killer below its chamber on and off.
        pits.retain(|&p| self.squisher(p).is_none_or(|(active, ..)| active));
        let before = self.hazards.triggers.inside.insert(id, pits.clone()).unwrap_or_default();
        for pit in pits {
            if before.contains(&pit) || !self.pit_valid(id, alive) || self.effect(id, PIT_DEATH) != 0 {
                continue;
            }
            if let Some((_, net, Some(component))) = self.squisher(pit) {
                let payload: Vec<u8> = at.iter().flat_map(|c| c.to_le_bytes()).collect();
                srv.send_rpc(net, component, function_hash(SQUISH), &payload, RELIABLE, true);
            }
            self.server_set_effect(id, PIT_DEATH, 1);
        }
    }

    /// PitDeath.OnEffectUpdate.
    fn fall_to_death(&mut self, srv: &mut Server, id: u32, grounded: bool, alive: f32, dt: f32) {
        if self.effect(id, PIT_DEATH) == 0 {
            self.hazards.triggers.falling.remove(&id);
            return;
        }
        let elapsed = self.hazards.triggers.falling.entry(id).or_default();
        *elapsed += dt;
        let elapsed = *elapsed;
        if !self.pit_valid(id, alive) {
            self.server_set_effect(id, PIT_DEATH, 0);
        } else if elapsed > MAX_FALL || grounded {
            self.deal_damage(srv, id, DamageHandler::universal(KILL, translations::CRUSHED));
        }
    }

    /// BarbedWireHazard.OnTriggerStay spares charging SCP-096 and Jailbirds.
    fn ignores_wire(&self, id: u32) -> bool {
        self.scp096_charging(id) || self.jailbird_charging(self.held_serial(id))
    }

    fn update_metal_gates(&mut self, srv: &mut Server, ids: &[u32]) {
        let now = self.inventory.usables.time;
        for g in 0..self.hazards.triggers.gates.len() {
            let gate = &self.hazards.triggers.gates[g];
            let players: Vec<u32> = ids
                .iter()
                .copied()
                .filter(|&id| {
                    let capsule = self.motor_capsule(id).zip(srv.identity(id));
                    capsule.is_some_and(|((half, radius, ..), i)| gate.volume.holds(i.position.into(), half, radius))
                })
                .collect();
            let bodies = &self.inventory.pickups.bodies;
            // Those inside only change when an item moves, appears or goes.
            let seen = Some(bodies.version());
            if players.is_empty() && gate.players.is_empty() && gate.seen == seen && gate.entered.is_empty() {
                continue;
            }
            let pickups: Vec<u32> = if gate.seen == seen {
                gate.pickups.clone()
            } else {
                let held = |b: &crate::inventory::pickups::Body| gate.volume.holds(b.position, 0.1, 0.1);
                bodies.iter().filter(|(_, b)| held(b)).map(|(&n, _)| n).collect()
            };
            let entering = players.iter().filter(|id| !gate.players.contains(id));
            let mut alarms = entering.filter(|&&id| self.sets_off_gate(id)).count();
            let mut entered = Vec::new();
            for net in pickups.iter().filter(|n| !gate.pickups.contains(n)) {
                let Some(info) = self.pickup(*net).map(|p| p.info) else {
                    continue;
                };
                if gate.entered.get(&info.serial).is_none_or(|t| now - t >= PICKUP_MEMORY) {
                    entered.push(info.serial);
                    alarms += usize::from(is_metal(info.kind));
                }
            }
            let gate = &mut self.hazards.triggers.gates[g];
            gate.players = players;
            gate.pickups = pickups;
            gate.seen = seen;
            gate.entered.retain(|_, t| now - *t < PICKUP_MEMORY);
            gate.entered.extend(entered.into_iter().map(|serial| (serial, now)));
            let (net, component) = (gate.net, gate.component as u8);
            for _ in 0..alarms {
                srv.send_rpc(net, component, function_hash(ALARM), &[], RELIABLE, true);
            }
        }
    }

    /// MetalGateHazard.OnPlayerDetected.
    fn sets_off_gate(&self, id: u32) -> bool {
        let Some(current) = self.current_role(id) else {
            return false;
        };
        let disguised = current.disguise.filter(|_| current.role != Role::Scp953 || self.fox_disguised(id));
        let role = disguised.unwrap_or(current.role);
        matches!(role.team(), Team::ChaosInsurgency | Team::FoundationForces)
            || role == Role::Scp173
            || self.inventory(id).is_some_and(|inv| {
                inv.items.iter().any(|(_, item)| is_metal(item.kind)) || inv.ammo.iter().any(|a| a.1 > 0)
            })
    }
}
fn is_metal(kind: ItemType) -> bool {
    template(kind).is_some_and(|t| t.flags & METAL_ITEM != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{inventory::pickups::Info, test_support::Lobby};

    async fn lobby(role: Role) -> (Lobby, u32) {
        let mut l = Lobby::new(1, Default::default()).await;
        l.world.generate_layout(&mut l.server, 1);
        let a = l.players[0];
        l.set_role(a, role);
        (l, a)
    }
    fn step(l: &mut Lobby, seconds: f32) {
        let ids = l.world.hub_ids();
        for _ in 0..(seconds / 0.05).round() as usize {
            l.world.update_triggers(&mut l.server, &ids, 0.05);
        }
    }

    #[tokio::test]
    async fn a_pit_kills_after_the_fall_but_spares_fresh_spawns() {
        let (mut l, a) = lobby(Role::ClassD).await;
        let pits = l.world.layout.scene.pit_centers();
        let pit = pits.iter().find(|p| l.world.squisher(p.0).is_none()).unwrap().1;
        l.server.identity_mut(a).unwrap().position = pit;
        step(&mut l, 0.1);
        assert_eq!(l.world.effect(a, PIT_DEATH), 0);
        l.world.age_motor(a, 2., false);
        // The trigger only reacts to an entrance.
        step(&mut l, 0.1);
        assert_eq!(l.world.effect(a, PIT_DEATH), 0);
        l.server.identity_mut(a).unwrap().position = [0., 5000., 0.];
        step(&mut l, 0.1);
        l.server.identity_mut(a).unwrap().position = pit;
        step(&mut l, 0.1);
        assert_eq!(l.world.effect(a, PIT_DEATH), 1);
        step(&mut l, 1.);
        assert_eq!(l.world.current_role(a).unwrap().role, Role::ClassD);
        step(&mut l, 0.2);
        assert_eq!(l.world.current_role(a).unwrap().role, Role::Spectator);
    }

    /// Every PitKiller of the map, entered from above the way a client falls
    /// into the incinerator, an endless pit or the void around a tunnel: it
    /// keeps reporting its own fall and never lands.
    #[tokio::test]
    async fn every_pit_kills_a_falling_client_of_any_role() {
        const DT: f32 = 1. / 60.;
        let mut failures = Vec::new();
        let mut kills = 0;
        // Roles with stamina, without any, and with their own.
        for role in [Role::ClassD, Role::Scp049, Role::Scp939] {
            let (mut l, a) = lobby(role).await;
            let pits = l.world.layout.scene.pit_centers();
            for (pit, center) in pits {
                if l.world.squisher(pit).is_some() {
                    continue;
                }
                if l.world.current_role(a).unwrap().role != role {
                    l.set_role(a, role);
                }
                // PitDeath spares whoever has been alive for less than a second.
                for _ in 0..4 {
                    l.world.update_movement(&mut l.server, 0.3);
                }
                let top = l.world.layout.scene.colliders[pit].compute_aabb().maxs.y;
                let mut at = [center[0], top + 1.2, center[2]];
                l.world.override_position(&mut l.server, a, at);
                let mut falling = 0.;
                let mut dead = None;
                for tick in 0..240 {
                    falling -= 19.6 * DT;
                    at[1] += falling * DT;
                    l.walk(a, at, 2, false);
                    l.world.update_movement(&mut l.server, DT);
                    if l.world.current_role(a).unwrap().role == Role::Spectator {
                        dead = Some(tick);
                        kills += 1;
                        break;
                    }
                }
                l.drain();
                let now = l.server.identity(a).unwrap().position;
                // Three boxes of the surface lie under a solid floor.
                if dead.is_none() && now[1] < top {
                    let room = l.world.layout.room_at(center).map(|r| l.world.layout.room_key(r));
                    failures.push(format!("{role:?} {room:?} pit {center:?} top {top}: {now:?} {}", l.world.effect(a, PIT_DEATH)));
                }
            }
        }
        assert!(kills > 150, "{kills}");
        assert!(failures.is_empty(), "{} alive:\n{}", failures.len(), failures.join("\n"));
    }

    #[tokio::test]
    async fn an_arriving_elevator_squishes_whoever_stands_below() {
        let (mut l, a) = lobby(Role::ClassD).await;
        l.world.age_motor(a, 2., true);
        let pits = l.world.layout.scene.pit_centers();
        let (pit, below) = pits.into_iter().find(|p| l.world.squisher(p.0).is_some()).unwrap();
        // The killer stays off while the chamber rests.
        l.server.identity_mut(a).unwrap().position = below;
        step(&mut l, 0.1);
        assert_eq!(l.world.effect(a, PIT_DEATH), 0);
        l.world.arrive_at_bottom(pit);
        assert!(l.world.squisher(pit).unwrap().2.is_some());
        step(&mut l, 0.05);
        assert_eq!(l.world.current_role(a).unwrap().role, Role::Spectator);
    }

    #[tokio::test]
    async fn wire_and_metal_gates_react_to_their_visitors() {
        let (mut l, a) = lobby(Role::ClassD).await;
        assert_eq!((l.world.hazards.triggers.wires.len(), l.world.hazards.triggers.gates.len()), (1, 2));
        let center = |v: &Volume| <[f32; 3]>::from(v.pose.translation.vector);
        l.server.identity_mut(a).unwrap().position = center(&l.world.hazards.triggers.wires[0]);
        step(&mut l, 0.05);
        assert_eq!(l.world.effect(a, BARBED_WIRE), 1);
        assert!(l.world.hazardous(center(&l.world.hazards.triggers.wires[0]), 0.3));
        assert!(!l.world.sets_off_gate(a));
        l.world.server_add_item(&mut l.server, a, ItemType::GunCOM15);
        assert!(l.world.sets_off_gate(a));
        // A pickup sets the gate off once while it is remembered.
        let gate = center(&l.world.hazards.triggers.gates[0].volume);
        let info = Info { kind: ItemType::GunCOM15, serial: 900, weight: 1., flags: 0 };
        l.world.spawn_pickup(&mut l.server, info, gate, [0., 0., 0., 1.], |_| {}).unwrap();
        l.server.identity_mut(a).unwrap().position = [0., 5000., 0.];
        step(&mut l, 0.05);
        assert!(l.world.hazards.triggers.gates[0].entered.contains_key(&900));
        assert_eq!(l.world.hazards.triggers.gates[0].pickups.len(), 1);
    }
}
