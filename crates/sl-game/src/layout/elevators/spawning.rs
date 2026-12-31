//! ConditionalSpawnpointHandler and ElevatorSpawnSequenceHandler.
use super::{tables, Chamber, ChamberState, SpawnPoint, Vec3, World};
use crate::{
    damage::{translations, DamageHandler, KILL},
    layout::Random,
    roles::{Faction, RoleChangeReason, RoleTypeId},
};
use rapier3d::prelude::{Point, Vector};
use serde::Deserialize;
use sl_core::Server;

#[derive(Deserialize)]
pub(in crate::layout) struct Conditional {
    elevators: Vec<i32>,
    bulkheads: Vec<String>,
    helicopter: bool,
}

#[derive(Default)]
pub(super) struct Spawning {
    local: Vec<Vec3>,
    cursor: usize,
    active: Option<Sequence>,
    returning: bool,
}

struct Sequence {
    faction: Faction,
    start: f64,
    invalidated: bool,
    protected: bool,
}

/// ElevatorSpawnpoints.GenerateSpawnpoints. ShuffleList uses its own
/// System.Random, independent of the UnityEngine.Random selection draws.
fn generate(half: Vec3, radius: f32, height: f32, rng: &mut Random) -> Vec<Vec3> {
    let [x, _, z] = half;
    let (width, depth) = (x - radius, z - radius);
    let mut positions = Vec::new();
    let mut row = -depth;
    let mut offset = 0.;
    let mut max = [-width, -depth];
    while row <= depth {
        let mut col = -width + offset;
        while col <= width {
            positions.push([col, height, row]);
            max[0] = max[0].max(col);
            max[1] = max[1].max(row);
            col += radius;
        }
        row += radius * 0.866;
        offset = radius * 0.5 - offset;
    }
    for p in &mut positions {
        p[0] += (width - max[0]) * 0.5;
        p[2] += (depth - max[1]) * 0.5;
    }
    for i in (1..positions.len()).rev() {
        positions.swap(i, rng.index(i + 1));
    }
    positions
}

impl Chamber {
    fn next_spawn(&mut self) -> Option<Vec3> {
        if self.spawning.local.is_empty() {
            let radius = self.prefab.padding.filter(|v| *v > 0.)?;
            self.spawning.local = generate(
                self.extents(),
                radius,
                self.prefab.height_offset?,
                &mut Random::new(crate::chance::random::<i32>() & i32::MAX),
            );
        }
        let s = &mut self.spawning;
        let point = *s.local.get(s.cursor)?;
        s.cursor = (s.cursor + 1) % s.local.len();
        let center = Point::from(self.prefab.center);
        Some((self.pose * (center + Vector::from(point))).coords.into())
    }

    fn contains(&self, position: Vec3) -> bool {
        let local = self.pose.inverse_transform_point(&Point::from(position))
            - Point::from(self.prefab.center);
        let half = self.extents();
        (0..3).all(|i| local[i].abs() < half[i])
    }
}

impl World {
    /// WaveManager.OnWaveTrigger invalidates the previous group for this faction.
    pub fn begin_miniwave(&mut self, faction: Faction) {
        if faction == Faction::FoundationStaff {
            self.invalidate_helicopter();
        }
        for c in &mut self.layout.elevators {
            if let Some(s) = &mut c.spawning.active {
                s.invalidated |= s.faction == faction;
            }
        }
    }

    fn spawn_priority(&self, srv: &Server, id: u32, faction: Faction, c: &Chamber) -> f32 {
        if let Some(s) = &c.spawning.active {
            return if !s.invalidated && s.faction == faction {
                f32::MAX
            } else {
                f32::MIN
            };
        }
        if c.elapsed.is_some() {
            return f32::MIN;
        }
        let destination = c.stops.last().unwrap().target.translation.vector;
        let room = self.layout.room_at(destination.into());
        let mut distance = 0.;
        let mut total = 0;
        for &other in self.sessions.keys() {
            if other == id
                || self
                    .current_role(other)
                    .is_none_or(|r| r.role.team().faction() == faction)
            {
                continue;
            }
            let Some(identity) = srv.identity(other) else {
                continue;
            };
            if room.is_some() && self.layout.room_at(identity.position) == room {
                distance += (Vector::from(identity.position) - destination).norm();
                total += 1;
            }
        }
        if total == 0 {
            0.
        } else {
            distance / total as f32
        }
    }

    pub(crate) fn conditional_spawn(
        &mut self,
        srv: &mut Server,
        id: u32,
        role: RoleTypeId,
        reason: RoleChangeReason,
    ) -> Option<(Vec3, SpawnPoint)> {
        let options = tables()
            .conditional
            .get(&(role as i8))?
            .get(&(reason as u8))?;
        if options.helicopter {
            return self.helicopter_spawn(srv, srv.local_time(), id);
        }
        if !options.bulkheads.is_empty() {
            // No prefab assigns a door to BulkheadRoleSpawnpoint.
            return None;
        }
        let faction = role.team().faction();
        let mut best = f32::MIN;
        let mut eligible = Vec::new();
        let mut oldest: Option<(usize, f64)> = None;
        for &group in &options.elevators {
            let Some(index) = self.layout.elevators.iter().position(|c| c.group == group) else {
                continue;
            };
            let c = &self.layout.elevators[index];
            let start = c.spawning.active.as_ref().map_or(0., |s| s.start);
            if oldest.is_none_or(|(_, t)| start < t) {
                oldest = Some((index, start));
            }
            let priority = self.spawn_priority(srv, id, faction, c);
            if priority > best {
                best = priority;
                eligible.clear();
            }
            if priority == best {
                eligible.push(index);
            }
        }
        let index = if best == f32::MIN {
            let (index, _) = oldest?;
            self.force_reset_chamber(srv, index);
            index
        } else {
            eligible[crate::unity_random::stream().index(eligible.len())]
        };
        let c = &mut self.layout.elevators[index];
        let position = c.next_spawn()?;
        let point = c.relative(position, 0.)?;
        if c.spawning.active.is_none() {
            let level = c.prefab.arrival_level?;
            for other in self.hub_ids() {
                if other != id {
                    self.kill_occupant(srv, index, other);
                }
            }
            self.move_chamber(index, level);
            let s = &mut self.layout.elevators[index].spawning;
            s.active = Some(Sequence {
                faction,
                start: srv.local_time(),
                invalidated: false,
                protected: false,
            });
            s.returning = false;
        }
        Some((position, point))
    }

    fn kill_occupant(&mut self, srv: &mut Server, index: usize, id: u32) {
        if self.current_role(id).is_some_and(|r| r.role.is_alive())
            && srv
                .identity(id)
                .is_some_and(|i| self.layout.elevators[index].contains(i.position))
        {
            self.deal_damage(
                srv,
                id,
                DamageHandler::universal(KILL, translations::UNKNOWN),
            );
        }
    }

    fn force_reset_chamber(&mut self, srv: &mut Server, index: usize) {
        let c = &mut self.layout.elevators[index];
        let reset = c.prefab.reset_level.unwrap();
        let (net, component) = (c.net, c.component);
        let hash = sl_mirror::rpc::function_hash("System.Void Interactables.Interobjects.ElevatorChamber::ServerSetDestinationInstantly(System.Int32)");
        srv.send_rpc(
            net,
            component as u8,
            hash,
            &(reset as i32).to_le_bytes(),
            sl_core::RELIABLE,
            true,
        );
        let old = c.anchor();
        c.spawning.active = None;
        c.elapsed = None;
        c.phase = super::Phase::Starting;
        c.queued = None;
        c.from = reset;
        c.to = reset;
        c.pose = c.stops[reset].target;
        let delta = c.anchor() * old.inverse();
        c.delta = None;
        if let Some(identity) = srv.identity_mut(net) {
            identity.position = c.pose.translation.vector.into();
            identity.rotation = c.pose.rotation.coords.into();
        }
        self.layout.scene.relocate(
            c.prefab.geometry_key.unwrap_or(c.prefab.asset),
            &c.handles,
            c.pose,
        );
        c.set_inner(false);
        if let Some(inner) = &mut c.inner {
            inner.posed = false;
        }
        let waypoint = c.waypoint;
        for &hub in self.sessions.keys() {
            if self
                .current_role(hub)
                .is_some_and(|r| r.point.waypoint == waypoint)
            {
                if let Some(body) = srv.identity_mut(hub) {
                    body.position = (delta * Point::from(body.position)).coords.into();
                }
            }
        }
        for level in 0..self.layout.elevators[index].stops.len() {
            self.set_stop(index, level, level == reset);
        }
        self.edit::<ChamberState>(net, component, 2).destination = reset as u8;
        if self.layout.elevators[index].dynamic_lock {
            self.update_dynamic_lock(index);
        }
    }

    /// Runs after riders have followed the chamber's anchor for this frame.
    pub(crate) fn update_spawn_sequences(&mut self, srv: &mut Server, ids: &[u32]) {
        for index in 0..self.layout.elevators.len() {
            let c = &mut self.layout.elevators[index];
            let Some(active) = &mut c.spawning.active else {
                if c.spawning.returning
                    && (c.elapsed.is_none()
                        || !matches!(c.phase, super::Phase::Starting | super::Phase::Closing))
                {
                    c.spawning.returning = false;
                    for &id in ids {
                        self.kill_occupant(srv, index, id);
                    }
                }
                continue;
            };
            if c.elapsed.is_some() && c.phase != super::Phase::Opening {
                continue;
            }
            let protect = !active.protected;
            active.protected = true;
            if !protect && c.elapsed.is_some() {
                continue;
            }
            let mut occupied = false;
            for &id in ids {
                if !srv
                    .identity(id)
                    .is_some_and(|i| self.layout.elevators[index].contains(i.position))
                {
                    continue;
                }
                if let Some(role) = self
                    .current_role(id)
                    .map(|r| r.role)
                    .filter(|r| r.is_alive())
                {
                    occupied = true;
                    if protect {
                        self.try_give_protection(srv, id, role, Some(5.));
                    }
                }
            }
            let c = &mut self.layout.elevators[index];
            if c.elapsed.is_none() && !occupied {
                c.spawning.active = None;
                c.spawning.returning = true;
                let reset = c.prefab.reset_level.unwrap();
                self.move_chamber(index, reset);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{roles::PlayerRoleManager, test_support::Lobby};

    #[test]
    fn conditional_handlers_and_centered_hexagonal_spots() {
        let t = tables();
        for id in [4, 8, 11, 12, 13, 18, 19, 20] {
            let by_reason = &t.conditional[&id];
            for reason in [RoleChangeReason::Escaped, RoleChangeReason::RespawnMiniwave] {
                assert_eq!(by_reason[&(reason as u8)].elevators, [14, 15, 16, 17, 18]);
            }
            assert_eq!(
                by_reason
                    .get(&(RoleChangeReason::Respawn as u8))
                    .is_some_and(|s| s.helicopter),
                matches!(id, 4 | 11 | 12 | 13)
            );
        }
        let grid = generate([1.55, 1., 1.55], 0.55, 0.1, &mut Random::new(10));
        assert_eq!(grid.len(), 20);
        for (i, &p) in grid.iter().enumerate() {
            assert_eq!(p[1], 0.1);
            for &q in &grid[..i] {
                assert!((Vector::from(p) - Vector::from(q)).norm() > 0.5499);
            }
        }
        for axis in [0, 2] {
            let limit = |sign: f32| grid.iter().map(|p| p[axis] * sign).fold(f32::MIN, f32::max);
            assert!((limit(1.) - limit(-1.)).abs() < 1e-5);
        }
    }

    #[tokio::test]
    async fn wave_uses_one_chamber_then_protects_and_resets_at_arrival() {
        let mut l = Lobby::new(
            4,
            sl_config::GameConfig {
                spawn_protect_enabled: true,
                ..Default::default()
            },
        )
        .await;
        l.world.generate_layout(&mut l.server, 1);
        let [first, second, enemy, following] = l.players[..] else {
            unreachable!()
        };
        let spawn = |l: &mut Lobby, id, role| {
            l.world.server_set_role(
                &mut l.server,
                id,
                PlayerRoleManager {
                    role,
                    reason: RoleChangeReason::RespawnMiniwave,
                    ..Default::default()
                },
            );
            l.world.current_role(id).unwrap().point
        };
        let p = spawn(&mut l, first, RoleTypeId::NtfCaptain);
        let q = spawn(&mut l, second, RoleTypeId::NtfPrivate);
        assert!(p.waypoint > 0 && p.waypoint < 32);
        assert_eq!(p.waypoint, q.waypoint);
        assert_ne!(p.relative, q.relative);
        let wave = l.world.layout.elevator(p.waypoint).unwrap();
        assert_eq!(wave.to, 1);
        assert_eq!(wave.elapsed, Some(wave.prefab.close));
        assert_ne!(
            spawn(&mut l, enemy, RoleTypeId::ChaosMarauder).waypoint,
            p.waypoint
        );
        l.world.begin_miniwave(Faction::FoundationStaff);
        assert_ne!(
            spawn(&mut l, following, RoleTypeId::NtfPrivate).waypoint,
            p.waypoint
        );
        for _ in 0..82 {
            l.world.update_movement(&mut l.server, 0.05);
        }
        let wave = l.world.layout.elevator(p.waypoint).unwrap();
        assert!(wave.spawning.active.as_ref().unwrap().protected);
        for id in [first, second] {
            assert!(l.world.spawn_protected(id));
            assert!(wave.contains(l.server.identity(id).unwrap().position));
        }
        for id in [first, second] {
            l.set_role(id, RoleTypeId::Spectator);
        }
        for _ in 0..76 {
            l.world.update_movement(&mut l.server, 0.05);
        }
        let wave = l.world.layout.elevator(p.waypoint).unwrap();
        assert!(wave.spawning.active.is_none());
        assert_eq!(wave.to, 0);
        assert!(wave.spawning.returning);
    }
}
