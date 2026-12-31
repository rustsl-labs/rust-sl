//! Scp106Attack (server side): Corroding, the pocket dimension capture and the
//! hit cooldown. Serialized fields from resources.assets 85095/89289.
use super::{MovementEffect, Role, StatId, World};
use crate::{
    damage::{translations, DamageHandler, KILL},
    layout::geometry,
    roles::is_enemy,
    subroutines::Recipients,
    templates::{evaluate, Curve},
};
use rapier3d::prelude::Vector;
use sl_core::Server;
use sl_mirror::NetworkReader;
use sl_plugin::api::Player;
use std::sync::OnceLock;

pub(super) const ATTACK: &str = "Scp106Attack";
const TARGET_TRACE_TIME: f32 = 0.35;
const VIGOR_CAPTURE_REWARD: f32 = 0.3;
const COOLDOWN_REDUCTION: f64 = 5.;
pub(crate) const CORRODING_TIME: f32 = 20.;
pub(super) const MAX_RANGE_SQR: f32 = 2.1;
const HIT_COOLDOWN: f32 = 1.25;
const MISS_COOLDOWN: f32 = 0.;
const DAMAGE: f32 = 40.;

/// `_dotOverDistance` keys: time, value, inSlope, outSlope.
fn dot_over_distance() -> &'static Curve {
    static CURVE: OnceLock<Curve> = OnceLock::new();
    CURVE.get_or_init(|| {
        [
            (0., 0., 2.096_574_3),
            (0.09, 0.63, 4.321_428_3),
            (0.23, 0.86, 0.221_968_6),
            (1., 0.96, 0.036_551_666),
            (2.1, 0.975, 0.002_418_175_6),
            (3.72, 0.98, 0.003_086_416_5),
        ]
        .into_iter()
        .map(|(t, v, s)| (t, v, Some(s), Some(s)))
        .collect()
    })
}

impl World {
    /// Scp106Attack.ServerProcessCmd.
    pub(crate) fn scp106_attack(&mut self, srv: &mut Server, id: u32, r: &mut NetworkReader<'_>) {
        let now = srv.local_time();
        let Some(m) = self.movement.motors.get(&id) else { return };
        if m.sinkhole.next_attack > now || m.sinkhole.submerged || m.sinkhole.animating() {
            return;
        }
        let Ok(Some(target)) = self.read_hub(r) else { return };
        let Some(claimed_target) = self.read_position(r) else { return };
        let rotation = (|| -> sl_mirror::Result<[f32; 4]> {
            Ok([r.read_f32()?, r.read_f32()?, r.read_f32()?, r.read_f32()?])
        })();
        let Ok([x, y, z, w]) = rotation else { return };
        let Some(claimed_owner) = self.read_position(r) else { return };
        let enemy = self
            .current_role(target)
            .is_some_and(|t| is_enemy(Role::Scp106.team(), t.role.team()));
        if !enemy {
            return;
        }
        let rotation = rapier3d::na::UnitQuaternion::from_quaternion(rapier3d::na::Quaternion::new(w, x, y, z));
        if let Some(hit) = self.scp106_verify(srv, id, target, claimed_owner, claimed_target, rotation) {
            if hit {
                self.scp106_shoot(srv, id, target);
            } else {
                self.scp106_cooldown(srv, id, MISS_COOLDOWN);
            }
        }
    }

    /// Scp106Attack.VerifyShot: `None` rejects silently, `Some(false)` is a miss.
    fn scp106_verify(
        &self,
        srv: &Server,
        id: u32,
        target: u32,
        claimed_owner: [f32; 3],
        claimed_target: [f32; 3],
        rotation: rapier3d::na::UnitQuaternion<f32>,
    ) -> Option<bool> {
        self.movement.motors.get(&target)?;
        // FpcBacktracker for the owner (claimed pose) and the target (0.35 s trace).
        let owner = self.backtracked_position(srv, id, claimed_owner, 0.4, 0., false)?;
        let victim = self.backtracked_position(srv, target, claimed_target, TARGET_TRACE_TIME, 0., false)?;
        let mut delta = Vector::from(victim) - Vector::from(owner);
        let sqr = delta.norm_squared();
        if sqr > MAX_RANGE_SQR {
            return None;
        }
        let mut forward = rotation * Vector::z();
        forward.y = 0.;
        delta.y = 0.;
        if self.layout.scene.obstructed(owner, victim, geometry::ATTACK) {
            return None;
        }
        let dot = delta.try_normalize(0.).zip(forward.try_normalize(0.)).map_or(0., |(a, b)| a.dot(&b));
        Some(evaluate(dot_over_distance(), sqr) <= dot)
    }

    /// Scp106Attack.SendCooldown.
    fn scp106_cooldown(&mut self, srv: &mut Server, id: u32, cooldown: f32) {
        if cooldown <= 0. {
            return;
        }
        let now = srv.local_time();
        let Some(m) = self.movement.motors.get_mut(&id) else { return };
        m.sinkhole.next_attack = now + f64::from(cooldown);
        let next = m.sinkhole.next_attack;
        // Owner and spectators of the owner.
        let mut audience: Vec<sl_core::ConnId> = Vec::new();
        for (&observer, session) in &self.sessions {
            if observer == id || self.deaths.spectating.get(&observer) == Some(&id) {
                audience.push(session.conn);
            }
        }
        for conn in audience {
            self.server_send_rpc(srv, id, ATTACK, Recipients::Conn(conn), |w| w.write_f64(next));
        }
    }

    /// Scp106Attack.ReduceSinkholeCooldown: Scp106SinkholeController.ModifyCooldown(-5).
    fn scp106_reduce_sinkhole(&mut self, srv: &mut Server, id: u32) {
        let Some(m) = self.movement.motors.get_mut(&id) else { return };
        m.sinkhole.cooldown.next_use -= COOLDOWN_REDUCTION;
        self.disclose_106(srv, id, "Scp106SinkholeController", Recipients::Ready);
    }

    fn scp106_vigor(&mut self, srv: &Server, id: u32) {
        let now = srv.local_time();
        let stats = self.stats_mut(id);
        let vigor = (stats.cur(StatId::Vigor) + VIGOR_CAPTURE_REWARD).clamp(0., 1.);
        stats.set(StatId::Vigor, vigor, now);
    }

    /// Scp106Attack.ServerShoot after VerifyShot.
    fn scp106_shoot(&mut self, srv: &mut Server, id: u32, target: u32) {
        let effect = |w: &World, e: MovementEffect| w.effect(target, e as usize) != 0;
        let traumatized = effect(self, MovementEffect::Traumatized);
        let corroding = self.effect(target, crate::pocket::CORRODING) != 0;
        let attacker = self.footprint(id);
        let (player, hub) = (Player(id), Player(target));
        if !allowed!(self, srv, Scp106Attacking { player, target: hub }) {
            return;
        }
        if traumatized {
            let handler = DamageHandler::scp(attacker, KILL, translations::POCKET_DECAY);
            if self.deal_damage(srv, target, handler) {
                self.scp106_vigor(srv, id);
                self.scp106_cooldown(srv, id, HIT_COOLDOWN);
                self.scp106_reduce_sinkhole(srv, id);
                self.sized_hitmarker(srv, id, 1., true);
                tell!(self, srv, Scp106Attacked { player, target: hub });
            }
            return;
        }
        if !corroding {
            let handler = DamageHandler::scp(attacker.clone(), DAMAGE, translations::POCKET_DECAY);
            if !self.deal_damage(srv, target, handler) {
                return;
            }
            self.enable_corroding(target, attacker, CORRODING_TIME);
        } else {
            // ReferenceHub.IsLastScpTarget.
            if self.movement.last_human
                && self.deal_damage(srv, target, DamageHandler::scp(attacker, KILL, translations::POCKET_DECAY))
            {
                tell!(self, srv, Scp106Attacked { player, target: hub });
                return;
            }
            if !allowed!(self, srv, Scp106Teleporting { player, target: hub }) {
                tell!(self, srv, Scp106Attacked { player, target: hub });
                return;
            }
            self.enable_pocket_corroding(target);
            tell!(self, srv, Scp106Teleported { player, target: hub });
            // Scp106Attack.OnPlayerTeleported: TerminationRewards treats the
            // capture as a PocketDecay ScpDamageHandler termination.
            let handler = DamageHandler::scp(self.footprint(id), KILL, translations::POCKET_DECAY);
            self.computer_reward(srv, target, &handler);
            self.achievements_teleported(srv, id, target);
            self.scp106_vigor(srv, id);
        }
        self.scp106_cooldown(srv, id, HIT_COOLDOWN);
        self.scp106_reduce_sinkhole(srv, id);
        self.sized_hitmarker(srv, id, 1., true);
        tell!(self, srv, Scp106Attacked { player, target: hub });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Lobby;

    #[test]
    fn dot_curve_matches_the_asset_keys() {
        assert_eq!(evaluate(dot_over_distance(), 0.), 0.);
        assert!((evaluate(dot_over_distance(), 0.09) - 0.63).abs() < 1e-6);
        assert!((evaluate(dot_over_distance(), 2.1) - 0.975).abs() < 1e-6);
    }

    #[tokio::test]
    async fn corrode_then_capture_into_the_pocket() {
        let mut l = Lobby::new(2, Default::default()).await;
        l.world.generate_layout(&mut l.server, 1);
        let [scp, human] = l.players[..] else { unreachable!() };
        l.set_role(scp, Role::Scp106);
        l.set_role(human, Role::ClassD);
        let (w, srv) = (&mut l.world, &mut l.server);
        let hp = |w: &World| w.stats(human).unwrap().cur(StatId::Health);
        let full = hp(w);
        w.scp106_shoot(srv, scp, human);
        assert_eq!(full - hp(w), DAMAGE);
        assert_ne!(w.effect(human, crate::pocket::CORRODING), 0);
        assert!(w.movement.motors[&scp].sinkhole.next_attack > srv.local_time());
        w.scp106_shoot(srv, scp, human);
        assert_ne!(w.effect(human, crate::pocket::POCKET_CORRODING), 0);
        w.update_pocket(srv, 0.);
        let p = srv.identity(human).unwrap().position;
        assert!(w.in_pocket(p));
    }
}
