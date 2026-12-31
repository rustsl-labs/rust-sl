//! Respawning.WaveManager, WaveTimer, WaveSpawner and the two faction pools.
mod commands;
mod objectives;

use crate::{HashMap, HashSet};
use crate::{
    roles::{Faction, PlayerRoleManager, RoleChangeReason, RoleTypeId as Role, Team},
    World,
};
use sl_core::{ConnId, Server, RELIABLE};
use sl_mirror::{message_id, NetworkWriter};
use sl_plugin::{api::Player, events::WaveRespawning, types::WaveKind};
use std::fmt::Write;

const TIMER: u8 = 1;
const PAUSE: u8 = 2;
const TRIGGER: u8 = 4;
const TOKENS: u8 = 8;
const SPAWN: u8 = 16;
const MAX: u8 = 32;
const MILESTONES: [f32; 4] = [40., 80., 150., 200.];
const ANIMATION: [f32; 4] = [14.1, 15.5, 17.95, 13.49];
const INTERVAL: [f32; 4] = [330., 330., 150., 150.];
const WAVE_MSG: &str = "Respawning.WaveUpdateMessage";
const INFLUENCE_MSG: &str = "Respawning.InfluenceUpdateMessage";
const UNIT_MSG: &str = "Respawning.NamingRules.UnitNameMessage";

#[derive(Default)]
struct Wave {
    tokens: i32,
    spawned: u32,
    interval: f32,
    elapsed: f32,
    pause_until: f32,
    forced: bool,
}
impl Wave {
    fn remaining(&self) -> f32 {
        self.interval - self.elapsed
    }
    fn paused(&self, now: f32, deadman: bool) -> bool {
        self.pause_until > now || self.tokens <= 0 || deadman
    }
    fn message(&self, index: usize, flags: u8, now: f32) -> NetworkWriter {
        let mut w = NetworkWriter::with_capacity(24);
        w.write_u16(const { message_id(WAVE_MSG) });
        w.write_i32(index as i32);
        w.write_u8(flags);
        if flags & TOKENS != 0 {
            w.write_i32(self.tokens);
        }
        if flags & TIMER != 0 {
            w.write_f32(self.interval);
            w.write_f32(self.elapsed);
        }
        if flags & PAUSE != 0 {
            w.write_f32((self.pause_until - now).max(0.));
        }
        w.write_bool(self.forced);
        w
    }
}

#[derive(Default)]
struct Mini {
    baseline: f32,
    expires: Option<f32>,
    failed: bool,
}

enum Queue {
    Idle,
    Selected(usize),
    Spawning(usize, f32),
}

pub(crate) struct Manager {
    waves: [Wave; 4],
    mini: [Mini; 2],
    influence: [f32; 5],
    next_threshold: [usize; 2],
    available: i32,
    queue: Queue,
    pub(crate) spectators: HashMap<u32, (f32, Team)>,
    units: Vec<[u8; 2]>,
    shuffle: crate::layout::Random,
    /// HumanDamageObjective.HealthTracker.
    pub(crate) health_tracker: HashMap<u32, i32>,
}

impl Default for Manager {
    fn default() -> Self {
        let mut manager = Self {
            waves: std::array::from_fn(|i| Wave {
                tokens: i32::from(i < 2),
                interval: INTERVAL[i],
                ..Default::default()
            }),
            mini: Default::default(),
            influence: [0.; 5],
            next_threshold: [0; 2],
            available: 2,
            queue: Queue::Idle,
            spectators: HashMap::default(),
            units: Vec::new(),
            shuffle: crate::layout::Random::new(crate::chance::random::<i32>() & i32::MAX),
            health_tracker: HashMap::default(),
        };
        manager.new_unit(&mut crate::unity_random::stream());
        manager
    }
}

impl Manager {
    pub(crate) fn exhausted(&self) -> bool {
        self.waves[0].tokens <= 0 && self.waves[1].tokens <= 0
    }
    pub(crate) fn full_count(&self) -> u32 {
        self.waves[0].spawned + self.waves[1].spawned
    }
    pub(crate) fn team_status(&self) -> String {
        let mut data = String::from("$8 $8 ");
        for (i, w) in self.waves.iter().enumerate() {
            let side = i % 2;
            let total = self.influence[side + 1];
            let (points, threshold) = if i >= 2 {
                (total - self.mini[side].baseline, 10.)
            } else {
                (
                    total,
                    MILESTONES.into_iter().find(|&m| m > total).unwrap_or(-1.),
                )
            };
            write!(
                data,
                "{},{points},{threshold},{},{};",
                w.tokens,
                w.remaining(),
                w.forced as u8
            )
            .unwrap();
        }
        data
    }

    /// Generated NTF unit names in UnitNameId order, as [nato, number].
    pub(crate) fn units(&self) -> &[[u8; 2]] {
        &self.units
    }

    fn new_unit(&mut self, rng: &mut crate::unity_random::UnityRandom<impl crate::unity_random::Source>) -> [u8; 2] {
        // The client indexes unit names with one byte. Reuse the last id if
        // administrative respawns reach the limit within one round.
        if self.units.len() >= 256 {
            return self.units[255];
        }
        loop {
            let unit = [rng.int(0, 26) as u8, rng.int(1, 20) as u8];
            if !self.units.contains(&unit) {
                self.units.push(unit);
                return unit;
            }
        }
    }
}

fn influence_message(index: usize, points: f32) -> NetworkWriter {
    let mut w = NetworkWriter::with_capacity(7);
    w.write_u16(const { message_id(INFLUENCE_MSG) });
    w.write_u8(index as u8);
    w.write_f32(points);
    w
}

fn unit_message([nato, number]: [u8; 2]) -> NetworkWriter {
    let mut w = NetworkWriter::with_capacity(5);
    w.write_u16(const { message_id(UNIT_MSG) });
    w.write_bytes(&[1, nato, number]);
    w
}

fn roles(index: usize, count: usize) -> impl Iterator<Item = Role> {
    use Role::*;
    let (n1, n2, a, b, c) = match index {
        0 => (
            (count as f32 * 0.125) as usize,
            (count as f32 * 0.3) as usize,
            NtfCaptain,
            NtfSergeant,
            NtfPrivate,
        ),
        1 => (
            (count as f32 * 0.2) as usize,
            (count as f32 * 0.3) as usize,
            ChaosRepressor,
            ChaosMarauder,
            ChaosRifleman,
        ),
        2 => (1, 0, NtfSergeant, NtfPrivate, NtfPrivate),
        _ => (1, 0, ChaosMarauder, ChaosRifleman, ChaosRifleman),
    };
    (0..count).map(move |i| {
        if i < n1 {
            a
        } else if i < n1 + n2 {
            b
        } else {
            c
        }
    })
}

impl World {
    /// The seconds until a wave may come, and its tokens.
    pub(crate) fn wave_state(&self, i: usize) -> (f32, i32) {
        (self.waves.waves[i].remaining(), self.waves.waves[i].tokens)
    }
    pub(crate) fn set_wave_time(&mut self, srv: &mut Server, i: usize, seconds: f32) {
        let wave = &mut self.waves.waves[i];
        wave.elapsed = wave.interval - seconds;
        self.wave_update(srv, i, TIMER);
    }
    pub(crate) fn set_wave_tokens(&mut self, srv: &mut Server, i: usize, tokens: i32) {
        self.waves.waves[i].tokens = tokens;
        self.wave_update(srv, i, TOKENS);
    }
    /// Lets a wave set off, if none is on its way.
    pub(crate) fn call_wave(&mut self, i: usize) {
        if self.waves_idle() {
            self.waves.queue = Queue::Selected(i);
        }
    }
    pub(crate) fn influence(&self, faction: Faction) -> f32 {
        side_of(faction).map_or(0., |side| self.waves.influence[side + 1])
    }

    fn wave_update(&self, srv: &mut Server, i: usize, flags: u8) {
        self.send_authenticated(srv, &self.waves.waves[i].message(i, flags, self.uptime));
    }

    pub(crate) fn sync_waves(&self, srv: &mut Server, conn: ConnId, history: bool) {
        if history {
            for &unit in &self.waves.units {
                srv.send_bytes(conn, unit_message(unit).as_slice(), RELIABLE);
            }
        }
        for (i, w) in self.waves.waves.iter().enumerate() {
            let pause = w.paused(
                self.uptime,
                self.warhead.deadman_active && !self.warhead.detonated,
            );
            // WaveManager.SyncValues re-broadcasts the wave timers; influence
            // and naming history are sent only to the joining connection.
            self.wave_update(srv, i, TIMER | TOKENS | if pause { PAUSE } else { 0 });
        }
        for (i, &amount) in self.waves.influence.iter().enumerate() {
            srv.send_bytes(conn, influence_message(i, amount).as_slice(), RELIABLE);
        }
    }

    pub(crate) fn wave_role_changed(
        &mut self,
        srv: &mut Server,
        id: u32,
        prev: Role,
        next: Role,
        reason: RoleChangeReason,
    ) {
        if reason == RoleChangeReason::Died {
            self.wave_death(srv, prev);
        }
        if next == Role::Spectator {
            self.waves.spectators.insert(id, (self.uptime, prev.team()));
            if let Some(s) = self.sessions.get(&id) {
                self.sync_waves(srv, s.conn, false);
            }
        } else {
            self.waves.spectators.remove(&id);
        }
    }

    pub(crate) fn spectators(&self) -> impl Iterator<Item = u32> + '_ {
        self.waves
            .spectators
            .keys()
            .copied()
            .filter(|id| self.sessions.get(id).is_some_and(|s| s.user.is_some()))
    }

    fn wave_cap(&self, index: usize) -> usize {
        let multiplier = if index >= 2 {
            0.25
        } else {
            self.auth.config.wave_size[index]
        };
        ((self.sessions.len() + usize::from(self.host.is_some())) as f32 * multiplier).ceil()
            as usize
    }

    fn eligible_wave_players(&mut self, index: usize) -> Vec<u32> {
        let side = index % 2;
        let team = if side == 0 {
            Team::FoundationForces
        } else {
            Team::ChaosInsurgency
        };
        let cap = self.wave_cap(index);
        let mut players = self.available_players(team);
        players.truncate(cap);
        for i in (1..players.len()).rev() {
            let j = self.waves.shuffle.index(i + 1);
            players.swap(i, j);
        }
        players
    }

    /// WaveSpawner.GetAvailablePlayers.
    pub(crate) fn available_players(&self, team: Team) -> Vec<u32> {
        let mut eligible: Vec<_> = self.spectators().collect();
        eligible.sort_unstable();
        let mut scores = Vec::with_capacity(eligible.len());
        {
            let mut rng = crate::unity_random::stream();
            for id in eligible {
                let (since, previous) = self.waves.spectators[&id];
                let mut priority = rng.float(0., 0.25) + (self.uptime - since) / 15.;
                if previous == team {
                    priority += 3.;
                }
                scores.push((id, priority));
            }
        }
        scores.sort_by(|a, b| b.1.total_cmp(&a.1));
        scores.into_iter().map(|(id, _)| id).collect()
    }

    pub(crate) fn update_waves(&mut self, srv: &mut Server, dt: f32) {
        if !self.round_started() {
            return;
        }
        let now = self.uptime;
        let deadman = self.warhead.deadman_active && !self.warhead.detonated;
        for wave in &mut self.waves.waves {
            if !wave.forced && (!wave.paused(now, deadman) || wave.remaining() > 30.) {
                wave.elapsed += dt;
            }
        }
        for side in 0..2 {
            let mini = &mut self.waves.mini[side];
            if mini.expires.is_some_and(|t| t <= now)
                && !mini.failed
                && self.waves.waves[side + 2].tokens <= 0
            {
                mini.failed = true;
                self.unlock_mini(srv, side ^ 1);
            }
        }
        match self.waves.queue {
            Queue::Idle => {
                if let Some(i) = self.waves.waves.iter().enumerate().position(|(i, w)| {
                    self.auth.config.wave_enabled[i]
                        && w.remaining() <= 0.
                        && !w.paused(now, deadman)
                }) {
                    self.waves.queue = Queue::Selected(i);
                }
            }
            Queue::Selected(i) if self.spectators().next().is_some() => {
                let wave = WaveKind::ALL[i];
                if !allowed!(self, srv, WaveArriving { wave }) {
                    self.waves.queue = Queue::Idle;
                    self.reset_timer(srv, i, true);
                    return;
                }
                self.waves.queue = Queue::Spawning(i, now + ANIMATION[i]);
                if i == 0 {
                    self.start_ntf_arrival(srv);
                } else if i == 1 {
                    self.play_chaos_car();
                }
                if i >= 2 {
                    self.begin_miniwave(if i == 2 {
                        Faction::FoundationStaff
                    } else {
                        Faction::FoundationEnemy
                    });
                }
                self.deadman_wave_trigger(i >= 2);
                for j in 0..4 {
                    self.waves.waves[j].pause_until = now + ANIMATION[i];
                    self.wave_update(srv, j, PAUSE);
                }
                self.wave_update(srv, i, TRIGGER);
                tell!(self, srv, WaveArrived { wave });
            }
            Queue::Spawning(i, end) if now >= end && self.spectators().next().is_some() => {
                self.spawn_wave(srv, i);
            }
            _ => {}
        }
    }

    fn unlock_mini(&mut self, srv: &mut Server, side: usize) {
        if self.auth.config.wave_enabled[side + 2] {
            self.waves.waves[side + 2].tokens = 1;
            self.wave_update(srv, side + 2, TOKENS);
        }
    }

    /// WaveManager.State is Idle.
    pub(crate) fn waves_idle(&self) -> bool {
        matches!(self.waves.queue, Queue::Idle)
    }

    /// Scp1507Spawner.UpdateWaitForRespawnCycle: WaveTimer.Reset restores the
    /// default interval over the 240 seconds assigned right before it.
    pub(crate) fn reset_wave_timers(&mut self, srv: &mut Server) {
        for i in 0..self.waves.waves.len() {
            self.reset_timer(srv, i, true);
        }
    }

    fn reset_timer(&mut self, srv: &mut Server, i: usize, reset_interval: bool) {
        let w = &mut self.waves.waves[i];
        w.elapsed = 0.;
        if reset_interval {
            w.interval = INTERVAL[i];
        }
        self.wave_update(srv, i, TIMER);
    }

    pub(crate) fn spawn_wave(&mut self, srv: &mut Server, i: usize) {
        if i < 2 {
            for j in 0..4 {
                self.reset_timer(srv, j, j == i);
            }
        }
        let wave = WaveKind::ALL[i];
        let mut players = self.eligible_wave_players(i);
        let mut respawns = !players.is_empty();
        if respawns && self.wants::<WaveRespawning>() {
            let asked = ask!(self, srv, WaveRespawning { wave, players: players.iter().copied().map(Player).collect() });
            respawns = asked.is_some();
            players = asked.map_or_else(Vec::new, |e| e.players.into_iter().map(|p| p.0).collect());
            let mut seen = HashSet::default();
            players.retain(|id| self.sessions.contains_key(id) && seen.insert(*id));
            players.truncate(self.wave_cap(i));
        }
        let count = players.len();
        if i.is_multiple_of(2) && count > 0 && self.waves.units.len() < 256 {
            let unit = self.waves.new_unit(&mut crate::unity_random::stream());
            self.send_authenticated(srv, &unit_message(unit));
        }
        let reason = if i >= 2 {
            RoleChangeReason::RespawnMiniwave
        } else {
            RoleChangeReason::Respawn
        };
        for (&id, role) in players.iter().zip(roles(i, count)) {
            let flags = if i == 0 && self.ntf_rope_deployed(srv) {
                !4
            } else {
                255
            };
            let unit = if i.is_multiple_of(2) {
                (self.waves.units.len() - 1) as u8
            } else {
                0
            };
            self.server_set_role(
                srv,
                id,
                PlayerRoleManager {
                    role,
                    reason,
                    unit,
                    flags,
                    ..Default::default()
                },
            );
        }
        for (&id, role) in players.iter().zip(roles(i, count)) {
            let text = format!("Player {} respawned as {role:?}.", self.logged_name(id));
            self.log(crate::server_logs::Module::ClassChange, crate::server_logs::Type::GameEvent, &text);
        }
        self.unlock_disguises(&players);
        if count > 0 {
            let team = ["FoundationForces", "ChaosInsurgency"][i % 2];
            let text = format!("WaveSpawner has successfully spawned {count} players as {team}!");
            self.log(crate::server_logs::Module::ClassChange, crate::server_logs::Type::GameEvent, &text);
            // WaveSpawner: IAnnouncedWave.Announcement.PlayAnnouncement.
            let unit = self.waves.units.len().checked_sub(1).and_then(|u| self.unit_name(u as u8));
            self.cassie_wave(i, count, unit);
        }
        if i < 2 {
            self.waves.waves[i].interval += count as f32 * 10.;
            self.wave_update(srv, i, TIMER | SPAWN);
        }
        for side in 0..2 {
            self.waves.mini[side].expires = None;
            if i == side + 2 {
                self.unlock_mini(srv, side);
                self.waves.waves[side].elapsed -= 60.;
                self.wave_update(srv, side, TIMER);
                continue;
            }
            self.reset_timer(srv, side + 2, true);
            if i == side {
                let remaining = self.spectators().count();
                self.waves.mini[side] = Mini {
                    baseline: self.waves.influence[side + 1] - 2. * remaining as f32,
                    expires: Some(self.uptime + 150.),
                    failed: false,
                };
            } else {
                self.waves.waves[side + 2].tokens = 0;
                self.wave_update(srv, side + 2, TOKENS);
            }
        }
        let w = &mut self.waves.waves[i];
        w.tokens -= 1;
        w.spawned += 1;
        self.wave_update(srv, i, TOKENS);
        self.waves.queue = Queue::Idle;
        if respawns {
            tell!(self, srv, WaveRespawned { wave, players: players.into_iter().map(Player).collect() });
        }
    }

    pub(crate) fn wave_detonated(&mut self, srv: &mut Server) {
        for i in 0..4 {
            if self.waves.waves[i].remaining() < 60. {
                self.waves.waves[i].interval = 60.;
                self.reset_timer(srv, i, false);
            }
        }
    }

    pub(crate) fn wave_bonus(&mut self, srv: &mut Server, faction: Faction, delay: f32) {
        let Some(side) = side_of(faction) else { return };
        let wave = &mut self.waves.waves[side];
        wave.tokens += 1;
        wave.elapsed = wave.interval - delay;
        self.wave_update(srv, side, TOKENS);
        self.wave_update(srv, side, TIMER);
        self.waves.waves[side ^ 1].pause_until = self.uptime + delay;
        self.wave_update(srv, side ^ 1, PAUSE);
    }

    pub(crate) fn wave_death(&mut self, srv: &mut Server, role: Role) {
        let Some(side) = side_of(role.team().faction()) else {
            return;
        };
        let i = side + 2;
        if self.waves.mini[side].expires.is_some() && self.waves.waves[i].remaining() > 120. {
            self.waves.waves[i].elapsed += 5.;
            self.wave_update(srv, i, TIMER);
        }
    }

    pub(crate) fn wave_reward(
        &mut self,
        srv: &mut Server,
        faction: Faction,
        points: f32,
        seconds: f32,
    ) {
        self.wave_influence_add(srv, faction, points);
        if seconds != 0. {
            self.wave_advance(srv, faction, seconds);
        }
    }

    /// WaveManager.AdvanceTimer.
    fn wave_advance(&mut self, srv: &mut Server, faction: Faction, seconds: f32) {
        let Some(side) = side_of(faction) else { return };
        if !self.waves.waves[side].forced {
            self.waves.waves[side].elapsed += seconds.abs();
            self.wave_update(srv, side, TIMER);
        }
    }

    #[cfg(test)]
    pub(crate) fn wave_influence(&self, role: Role) -> f32 {
        self.waves.influence[side_of(role.team().faction()).unwrap() + 1]
    }

    /// FactionInfluenceManager.Add.
    pub(crate) fn wave_influence_add(&mut self, srv: &mut Server, faction: Faction, points: f32) {
        let Some(side) = side_of(faction) else { return };
        let Some(points) = ask!(self, srv, InfluenceChanging { faction, amount: points }).map(|e| e.amount) else {
            return;
        };
        let value = self.waves.influence[side + 1] + points;
        self.waves.influence[side + 1] = value;
        if self.waves.available > 0 {
            while MILESTONES
                .get(self.waves.next_threshold[side])
                .is_some_and(|&m| m <= value)
            {
                self.waves.next_threshold[side] += 1;
                self.waves.waves[side].tokens += 1;
                self.waves.available -= 1;
                self.wave_update(srv, side, TOKENS);
                if self.waves.available == 0 {
                    self.wave_update(srv, 0, MAX);
                    self.wave_update(srv, 1, MAX);
                    break;
                }
            }
            self.wave_update(srv, side, TOKENS);
        }
        let mini = &self.waves.mini[side];
        if mini.expires.is_some_and(|t| self.uptime < t) && value - mini.baseline >= 10. {
            self.unlock_mini(srv, side);
        }
        self.send_to_ready(srv, influence_message(side + 1, value).as_slice());
        tell!(self, srv, InfluenceChanged { faction, influence: value });
    }
}

fn side_of(faction: Faction) -> Option<usize> {
    match faction {
        Faction::FoundationStaff => Some(0),
        Faction::FoundationEnemy => Some(1),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::{state::RoundStart, test_support::Lobby};

    #[test]
    fn update_message_flags_and_panel_order() {
        let mut m = Manager::default();
        assert_eq!(
            m.team_status(),
            "$8 $8 1,0,40,330,0;1,0,40,330,0;0,0,10,150,0;0,0,10,150,0;"
        );
        let w = &mut m.waves[2];
        w.elapsed = 10.;
        w.pause_until = 9.;
        w.forced = true;
        let b = w.message(2, TIMER | PAUSE | TOKENS, 5.);
        assert_eq!(
            &b.as_slice()[2..],
            &[2, 0, 0, 0, 11, 0, 0, 0, 0, 0, 0, 22, 67, 0, 0, 32, 65, 0, 0, 128, 64, 1]
        );
        assert_eq!(
            &w.message(2, TRIGGER, 5.).as_slice()[2..],
            &[2, 0, 0, 0, 4, 1]
        );
        assert_eq!(&unit_message([12, 19]).as_slice()[2..], &[1, 12, 19]);
        assert_eq!(
            &influence_message(2, 40.).as_slice()[2..],
            &[2, 0, 0, 32, 66]
        );
    }

    #[test]
    fn role_splits_and_unit_names() {
        let ntf: Vec<_> = roles(0, 10).collect();
        assert_eq!(ntf.iter().filter(|&&r| r == Role::NtfCaptain).count(), 1);
        assert_eq!(ntf.iter().filter(|&&r| r == Role::NtfSergeant).count(), 3);
        assert_eq!(
            roles(1, 10).filter(|&r| r == Role::ChaosRepressor).count(),
            2
        );
        assert_eq!(
            roles(2, 2).collect::<Vec<_>>(),
            [Role::NtfSergeant, Role::NtfPrivate]
        );
        assert_eq!(roles(3, 1).next(), Some(Role::ChaosMarauder));
        let mut m = Manager::default();
        let mut rng = crate::unity_random::UnityRandom::seed(10);
        for _ in 0..100 {
            let unit = m.new_unit(&mut rng);
            assert!(unit[0] < 26 && (1..=19).contains(&unit[1]));
            assert_eq!(m.units.iter().filter(|&&u| u == unit).count(), 1);
        }
    }

    #[tokio::test]
    async fn influence_awards_share_the_global_pool_and_unlock_mini() {
        let mut l = Lobby::new(1, Default::default()).await;
        let (w, srv) = (&mut l.world, &mut l.server);
        w.waves.mini[0].expires = Some(w.uptime + 150.);
        w.wave_reward(srv, Faction::FoundationStaff, 40., 10.);
        assert_eq!(w.waves.waves[0].tokens, 2);
        assert_eq!(w.waves.waves[2].tokens, 1);
        assert_eq!(w.waves.waves[0].remaining(), 320.);
        w.wave_reward(srv, Faction::FoundationEnemy, 155., 0.);
        assert_eq!(w.waves.waves[1].tokens, 2);
        assert_eq!(w.waves.available, 0);
        w.wave_reward(srv, Faction::FoundationStaff, 200., 0.);
        assert_eq!(w.waves.waves[0].tokens, 2);
        w.wave_bonus(srv, Faction::FoundationStaff, 30.);
        assert_eq!(w.waves.waves[0].remaining(), 30.);
        assert_eq!(w.waves.waves[1].pause_until, w.uptime + 30.);
        w.wave_detonated(srv);
        assert_eq!(w.waves.waves[0].remaining(), 60.);
    }

    #[tokio::test]
    async fn selection_waits_for_spectators_then_plays_arrival_and_spawns() {
        let mut l = Lobby::new(
            3,
            sl_config::GameConfig {
                map_seed: 1,
                ..Default::default()
            },
        )
        .await;
        l.world.spawn_host(&mut l.server);
        l.server.begin_frame();
        for &id in &l.players.clone() {
            l.set_role(id, Role::ClassD);
        }
        let (w, srv) = (&mut l.world, &mut l.server);
        let lobby = w.lobby.as_ref().unwrap().net_id;
        w.edit::<RoundStart>(lobby, 0, 1).timer = -1;
        w.waves.waves[0].elapsed = 330.;
        w.update_waves(srv, 0.);
        assert!(matches!(w.waves.queue, Queue::Selected(0)));
        w.update_waves(srv, 0.);
        assert!(matches!(w.waves.queue, Queue::Selected(0)));
        let id = l.players[0];
        w.server_set_role(
            srv,
            id,
            PlayerRoleManager {
                role: Role::Spectator,
                ..Default::default()
            },
        );
        w.update_waves(srv, 0.);
        assert!(matches!(w.waves.queue, Queue::Spawning(0, _)));
        w.uptime += 14.;
        w.update_waves(srv, 14.);
        assert_eq!(w.current_role(id).unwrap().role, Role::Spectator);
        w.uptime += 0.2;
        w.update_waves(srv, 0.2);
        let r = w.current_role(id).unwrap();
        assert_eq!(
            (r.role, r.reason, r.unit),
            (Role::NtfPrivate, RoleChangeReason::Respawn, 1)
        );
        assert_eq!(w.waves.waves[0].remaining(), 340.);
        assert_eq!(w.waves.waves[0].tokens, 0);
        assert_eq!(w.waves.full_count(), 1);
        w.waves.waves[1].tokens = 0;
        w.warhead.deadman_left = 0.1;
        w.tick_deadman(srv, 0.2);
        assert!(w.warhead.deadman_active);
    }
}
