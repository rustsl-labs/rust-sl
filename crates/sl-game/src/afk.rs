//! AFKManager: kicks players that never moved since their role changed.
use crate::HashMap;
use crate::{roles::RoleTypeId as Role, World};
use sl_core::Server;

/// PlayerPermissions.AFKImmunity.
const IMMUNITY: u64 = 1 << 22;
/// FpcStandardRoleBase.IsAFK compares sqrMagnitude with this.
const MOVED: f32 = 1.25;

/// The entry of a hub in AFKManager.AFKTimers and the _lastPos of its role.
#[derive(Default)]
struct Timer {
    /// Stopwatch.Elapsed; None while it isn't running.
    elapsed: Option<f32>,
    /// FpcStandardRoleBase._lastPos or Scp079Role._lastAFKCamPos; zero is None.
    last: Option<[f32; 3]>,
}
#[derive(Default)]
pub(crate) struct Afk {
    timers: HashMap<u32, Timer>,
}

impl World {
    /// AFKManager.AddPlayer.
    pub(crate) fn afk_added(&mut self, id: u32) {
        if self.auth.config.afk_time > 0. && self.host != Some(id) && !self.afk_immune(id) {
            self.afk.timers.entry(id).or_insert(Timer { elapsed: Some(0.), last: None });
        }
    }

    pub(crate) fn afk_left(&mut self, id: u32) {
        self.afk.timers.remove(&id);
    }

    fn afk_immune(&self, id: u32) -> bool {
        self.sessions.get(&id).is_some_and(|s| s.permissions & IMMUNITY != 0)
    }

    /// AFKManager.RoleChange.
    pub(crate) fn afk_role_changed(&mut self, id: u32) {
        if self.auth.config.afk_time <= 0. {
            return;
        }
        if self.afk_immune(id) {
            self.afk.timers.remove(&id);
        } else if let Some(timer) = self.afk.timers.get_mut(&id) {
            *timer = Timer { elapsed: Some(0.), last: None };
        }
    }

    /// AFKManager.OnUpdate.
    pub(crate) fn update_afk(&mut self, srv: &mut Server, dt: f32) {
        let limit = self.auth.config.afk_time;
        if limit <= 0. {
            return;
        }
        for id in self.hub_ids() {
            let computer = self.current_role(id).is_some_and(|r| r.role == Role::Scp079);
            let at = match computer {
                true => self.camera_position(id),
                false if self.movement.active(id) => srv.identity(id).map(|i| i.position),
                false => None,
            };
            let Some(timer) = self.afk.timers.get_mut(&id) else { continue };
            let Some(elapsed) = timer.elapsed.as_mut() else { continue };
            *elapsed += dt;
            let elapsed = *elapsed;
            let Some(at) = at else { continue };
            let last = *timer.last.get_or_insert(at);
            let still = match computer {
                true => last == at,
                false => last.iter().zip(at).map(|(a, b)| (a - b) * (a - b)).sum::<f32>() < MOVED,
            };
            if !still {
                timer.last = Some(at);
                timer.elapsed = self.auth.config.constantly_check_afk.then_some(0.);
            } else if elapsed >= limit {
                timer.elapsed = None;
                if self.sessions.get(&id).is_some_and(|s| !s.dummy) {
                    let message = self.auth.config.afk_kick_message.clone();
                    self.kick_player(srv, None, id, &message);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Lobby;

    fn running(l: &Lobby, id: u32) -> Option<f32> {
        l.world.afk.timers.get(&id).and_then(|t| t.elapsed)
    }

    #[tokio::test]
    async fn only_players_that_never_moved_are_kicked() {
        let mut l = Lobby::new(3, Default::default()).await;
        let [still, moved, immune] = [l.players[0], l.players[1], l.players[2]];
        l.world.sessions.get_mut(&immune).unwrap().permissions = IMMUNITY;
        for id in [still, moved, immune] {
            assert!(running(&l, id).is_some());
            l.set_role(id, Role::ClassD);
        }
        assert!(running(&l, immune).is_none());
        l.world.update_afk(&mut l.server, 1.);
        l.server.identity_mut(moved).unwrap().position[0] += 1.2;
        l.world.update_afk(&mut l.server, 88.);
        // Without constantly_check_afk one move stops the timer for the whole life.
        assert_eq!((running(&l, still), running(&l, moved)), (Some(89.), None));
        l.world.update_afk(&mut l.server, 1.);
        assert_eq!(running(&l, still), None);
        l.set_role(moved, Role::Scientist);
        assert_eq!(running(&l, moved), Some(0.));
        // Spectators are no IAFKRole, their timer runs on but never kicks.
        l.set_role(moved, Role::Spectator);
        l.world.update_afk(&mut l.server, 500.);
        assert_eq!(running(&l, moved), Some(500.));
    }

    #[tokio::test]
    async fn constant_checks_restart_the_timer_and_a_zero_time_disables_it() {
        let config = |time| sl_config::GameConfig { afk_time: time, constantly_check_afk: true, ..Default::default() };
        let mut l = Lobby::new(1, config(10.)).await;
        let id = l.players[0];
        l.set_role(id, Role::ClassD);
        l.world.update_afk(&mut l.server, 1.);
        l.server.identity_mut(id).unwrap().position[2] += 2.;
        l.world.update_afk(&mut l.server, 1.);
        assert_eq!(running(&l, id), Some(0.));
        l.world.update_afk(&mut l.server, 10.);
        assert_eq!(running(&l, id), None);
        let l = Lobby::new(1, config(0.)).await;
        assert!(l.world.afk.timers.is_empty());
    }
}
