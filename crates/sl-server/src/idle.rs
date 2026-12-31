//! `IdleMode`: drops the tick rate when the server is empty.
use crate::localadmin;
use std::time::Instant;
use tracing::info;

pub struct IdleMode {
    pub enabled: bool,
    /// `idle_mode_time` (ms).
    pub idle_time: u32,
    /// `idle_mode_preauth_time` (ms).
    pub preauth_time: u32,
    /// `idle_mode_tickrate`.
    pub tickrate: i16,
    pub active: bool,
    pause: bool,
    stopwatch: Option<Instant>,
    preauth_stopwatch: Option<Instant>,
    /// How many hubs there were a frame ago, and none after a break.
    hubs: usize,
}

impl IdleMode {
    pub fn new(enabled: bool, idle_time: u32, preauth_time: u32, tickrate: i16) -> Self {
        Self {
            enabled,
            idle_time,
            preauth_time,
            tickrate: if tickrate < -1 || tickrate == 0 { 1 } else { tickrate },
            active: false,
            pause: true,
            stopwatch: None,
            preauth_stopwatch: None,
            hubs: 0,
        }
    }

    /// `PauseIdleMode` setter.
    pub fn set_pause(&mut self, v: bool) {
        if self.pause == v {
            return;
        }
        self.pause = v;
        if v {
            self.set(false, true);
            self.stopwatch = None;
            self.preauth_stopwatch = None;
            // Those who go now do so because of the restart.
            self.hubs = 0;
            if self.enabled {
                info!("Idle mode is now temporarily blocked.");
            }
        } else if self.enabled {
            info!("Idle mode is now available.");
            self.stopwatch = Some(Instant::now());
            self.preauth_stopwatch = Some(Instant::now());
        }
    }

    /// `OnSceneLoaded` for the facility scene.
    pub fn on_facility_loaded(&mut self) {
        self.stopwatch = (!self.pause && self.enabled).then(Instant::now);
    }

    /// `FixedUpdate`. `hubs` = `ReferenceHub.AllHubs.Count` (includes the host hub).
    pub fn fixed_update(&mut self, hubs: usize, server_active: bool) {
        // `Start`: OnPlayerAdded wakes it up, and OnPlayerRemoved lets it sleep once the last one is gone.
        let before = std::mem::replace(&mut self.hubs, hubs);
        if hubs > before {
            self.set(false, server_active);
        } else if hubs < before && hubs <= 1 {
            self.set(true, server_active);
        }
        let elapsed = |s: Option<Instant>| s.map_or(0, |t| t.elapsed().as_millis() as u64);
        let preauth_ok = self.preauth_stopwatch.is_none() || elapsed(self.preauth_stopwatch) >= self.preauth_time as u64;
        if elapsed(self.stopwatch) >= self.idle_time as u64 && !self.pause && preauth_ok {
            self.stopwatch = None;
            self.preauth_stopwatch = None;
            if hubs <= 1 {
                self.set(true, server_active);
            }
        }
    }

    /// `PreauthDisableIdleMode`.
    pub fn preauth_disable(&mut self, server_active: bool) {
        if self.active {
            self.preauth_stopwatch = Some(Instant::now());
            self.set(false, server_active);
        }
    }

    /// `SetIdleMode(state)`.
    pub fn set(&mut self, state: bool, server_active: bool) {
        if server_active && (!state || !self.pause) && state != self.active && (!state || self.enabled) {
            if state {
                info!("Server has entered the idle mode.");
                localadmin::add_code(localadmin::code::IDLE_ENTER);
            } else {
                info!("Server has exited the idle mode.");
                localadmin::add_code(localadmin::code::IDLE_EXIT);
            }
            self.active = state;
        }
    }

    /// Unity `Time.timeScale` while idle.
    pub fn time_scale(&self) -> f32 {
        if self.active { 0.01 } else { 1.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleeps_when_the_last_one_leaves_and_wakes_for_the_next() {
        let mut idle = IdleMode::new(true, 5000, 30000, 1);
        idle.set_pause(false);
        let there = |idle: &mut IdleMode, hubs| {
            idle.fixed_update(hubs, true);
            idle.active
        };
        // The host alone, and two players of whom one leaves.
        assert_eq!([1, 3, 2, 2].map(|n| there(&mut idle, n)), [false; 4]);
        assert!(there(&mut idle, 1) && there(&mut idle, 1));
        assert!(!there(&mut idle, 2));
        // In a restart everybody goes, and comes back.
        idle.set_pause(true);
        idle.set_pause(false);
        assert_eq!([1, 1].map(|n| there(&mut idle, n)), [false; 2]);
    }
}
