//! VoiceLineManagerSubroutine of SCP-953 with its triggers.
use crate::{
    damage::{DamageHandler, Kind},
    layout::geometry::VISION,
    roles::RoleTypeId as Role,
    subroutines::Recipients,
    voice_lines::{assets, random_item, Candidate, Preventers},
    World,
};
use rapier3d::prelude::Vector;
use rand::Rng;
use sl_core::Server;

const MANAGER_CLASS: &str = "VoiceLineManagerSubroutine";
/// KillVoiceLineCandidate.Condition.
const POUNCE_ONLY: u8 = 2;
const SLASH_ONLY: u8 = 4;
const HOLDS_ITEM: u8 = 8;
const SPECIFIC_ROLE: u8 = 16;
const SPECIFIC_TEAM: u8 = 32;
/// Scp953DamageType.
const SLASH: u8 = 1;
const POUNCE: u8 = 2;
const GRAPPLED: u8 = 3;

/// The triggers of one SCP-953.
#[derive(Default)]
pub(super) struct Voice {
    /// Scp953VoiceLinePrevalidator._cooldown.
    ready_at: f64,
    /// Scp953RoundStartTrigger._remainingDelay.
    spawn: f32,
    ntf_played: bool,
    warhead_played: bool,
    interactions: Vec<Interaction>,
    last_damage: f64,
}
impl Voice {
    /// SpawnObject of every trigger.
    pub fn new() -> Self {
        let lines = &assets().scp953;
        let interactions = lines.teammates.iter();
        Self {
            spawn: lines.spawn_delay,
            interactions: interactions
                .map(|(_, lines)| Interaction { line: random_item(lines).unwrap(), ..Default::default() })
                .collect(),
            ..Default::default()
        }
    }
}

/// Scp953TeammateInteractionTrigger.TeammateInteraction.
#[derive(Default)]
struct Interaction {
    line: u16,
    accumulator: f32,
    elapsed: f32,
    stopped: bool,
}

/// State of the pooled role object and of the line assets.
#[derive(Default)]
pub(super) struct Lines {
    preventers: Preventers,
    /// AnnouncementLine._nextIndex by first line.
    next: crate::HashMap<u16, u16>,
    /// Scp953GrappleTrigger._nextLine.
    grapple: usize,
}

impl Candidate {
    /// Evaluate, without the chance that stops the next candidates.
    fn matches(&self, role: Role, item: i32, kind: u8) -> bool {
        let has = |flag| self.conditions & flag != 0;
        !(has(POUNCE_ONLY) && kind != POUNCE
            || has(SLASH_ONLY) && kind != SLASH
            || self.roles.contains(&(role as i8)) != has(SPECIFIC_ROLE)
            || self.teams.contains(&(role.team() as u8)) != has(SPECIFIC_TEAM)
            || self.items.contains(&item) != has(HOLDS_ITEM))
    }
}

impl World {
    fn fox_can_speak(&self, id: u32, now: f64) -> bool {
        self.movement.foxes.get(&id).is_some_and(|f| now >= f.voice.ready_at)
    }
    /// ServerSendVoiceLine with Scp953VoiceLinePrevalidator.
    fn fox_say(&mut self, srv: &mut Server, id: u32, trigger: &str, line: u16) {
        let now = srv.local_time();
        let lines = &assets().scp953;
        let pain = trigger == "Scp953PainTrigger";
        if !pain && !self.fox_can_speak(id, now) {
            return;
        }
        let cooldown = if pain {
            lines.lines[usize::from(line)].1.iter().copied().fold(0., f32::max)
        } else {
            lines.cooldown
        };
        self.fox_line(srv, id, trigger, line);
        if let Some(f) = self.movement.foxes.get_mut(&id) {
            f.voice.ready_at = now + f64::from(cooldown);
        }
    }
    /// VoiceLineManagerSubroutine.ServerSendVoiceLine; returns the take.
    pub(super) fn fox_line(&mut self, srv: &mut Server, id: u32, trigger: &str, line: u16) -> u8 {
        let lines = &assets().scp953;
        let take = self.movement.den.lines.preventers.take(line);
        self.server_send_rpc(srv, id, MANAGER_CLASS, Recipients::Ready, |w| {
            w.write_u8(lines.trigger(trigger));
            w.write_u8(0);
            w.write_u16(line);
            w.write_u8(take);
        });
        take
    }

    /// AnnouncementLine.Line.
    fn next_line(&mut self, choices: &'static [u16]) -> u16 {
        let lines = &mut self.movement.den.lines;
        let preventers = &mut lines.preventers;
        *lines.next.entry(choices[0]).or_insert_with(|| preventers.line(choices))
    }
    /// Scp953CassieAnnouncementTrigger.TryPlayLine.
    fn fox_comment(&mut self, srv: &mut Server, id: u32, choices: &'static [u16]) -> bool {
        let line = self.next_line(choices);
        if !self.fox_can_speak(id, srv.local_time()) {
            return false;
        }
        self.fox_say(srv, id, "Scp953CassieAnnouncementTrigger", line);
        self.movement.den.lines.next.remove(&choices[0]);
        true
    }
    pub(in crate::movement) fn fox_ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.movement.foxes.keys().copied().collect();
        ids.sort_unstable();
        ids
    }
    /// OnWaveFinishedPlaying, for NtfSpawnWave and NtfMiniWave.
    pub(crate) fn foxes_ntf_announced(&mut self, srv: &mut Server) {
        for id in self.fox_ids() {
            if !self.movement.foxes[&id].voice.ntf_played && self.fox_comment(srv, id, &assets().scp953.ntf) {
                self.movement.foxes.get_mut(&id).unwrap().voice.ntf_played = true;
            }
        }
    }
    /// OnScpAnnouncementFinishedPlaying.
    pub(crate) fn foxes_termination_announced(&mut self, srv: &mut Server) {
        for id in self.fox_ids() {
            self.fox_comment(srv, id, &assets().scp953.termination);
        }
    }

    /// Scp953GrappleTrigger.OnPounceStateChanged.
    pub(super) fn fox_grappled(&mut self, srv: &mut Server, id: u32) {
        let lines = &assets().scp953.grapple;
        let next = &mut self.movement.den.lines.grapple;
        let line = lines[*next % lines.len()];
        *next += 1;
        self.fox_say(srv, id, "Scp953GrappleTrigger", line);
    }

    /// Scp953KillHumanTrigger.OnAnyPlayerDied; it never compares the attacker.
    pub(super) fn foxes_kill_line(&mut self, srv: &mut Server, victim: u32, h: &DamageHandler) {
        let Kind::Scp953 { kind, .. } = h.kind else {
            return;
        };
        if kind == GRAPPLED {
            return;
        }
        let role = self.current_role(victim).map_or(Role::None, |r| r.role);
        let item = self.held_item(victim).map_or(-1, |i| i.0 as i32);
        for id in self.fox_ids() {
            let mut found = Vec::new();
            for candidate in assets().scp953.kill.iter().filter(|c| c.matches(role, item, kind)) {
                found.push(candidate);
                if crate::chance::Chance.gen::<f32>() < candidate.prevent {
                    break;
                }
            }
            if let Some(candidate) = random_item(&found) {
                let line = self.movement.den.lines.preventers.line(&candidate.lines);
                self.fox_say(srv, id, "Scp953KillHumanTrigger", line);
            }
        }
    }

    /// Scp953TeammateInteractionTrigger.ServerOnAnyPlayerDamaged.
    pub(super) fn fox_voice_damaged(&mut self, srv: &Server, id: u32, h: &DamageHandler) {
        let now = srv.local_time();
        if let Some(f) = self.movement.foxes.get_mut(&id) {
            if h.kind.has_attacker() && !f.fully_disguised() {
                f.voice.last_damage = now;
            }
        }
    }
    /// Scp953PainTrigger.OnLineRequested with DamagedAnimation.RequestLine.
    pub(in crate::movement) fn fox_pain(&mut self, srv: &mut Server, id: u32, lines: &[u16]) {
        let line = self.movement.den.lines.preventers.line(lines);
        self.fox_say(srv, id, "Scp953PainTrigger", line);
    }

    /// Update of the triggers.
    pub(super) fn tick_fox_voice(&mut self, srv: &mut Server, id: u32, dt: f32, ids: &[u32]) {
        self.fox_teammates(srv, id, dt, ids);
        let warhead = self.warhead_announced(srv.local_time());
        let f = self.movement.foxes.get_mut(&id).unwrap();
        if warhead && !std::mem::replace(&mut f.voice.warhead_played, true) {
            let line = self.next_line(&assets().scp953.warhead);
            self.fox_say(srv, id, "Scp953CassieAnnouncementTrigger", line);
            self.movement.den.lines.next.remove(&assets().scp953.warhead[0]);
        }
        let f = self.movement.foxes.get_mut(&id).unwrap();
        if f.voice.spawn > 0. {
            f.voice.spawn -= dt;
            if f.voice.spawn <= 0. {
                let line = random_item(&assets().scp953.spawn).unwrap();
                self.fox_say(srv, id, "Scp953RoundStartTrigger", line);
            }
        }
    }

    /// Scp953TeammateInteractionTrigger.CheckLineOfSight.
    fn fox_sees(&self, srv: &Server, id: u32, camera: Vector<f32>, hub: u32) -> Option<f32> {
        let target = self.camera_pose(srv, hub)?.0;
        let distance = (camera - target).norm();
        let range = assets().scp953.radius;
        self.vision(srv, id, target, 0., range, false, Some(VISION), false).then_some(distance)
    }
    fn fox_teammates(&mut self, srv: &mut Server, id: u32, dt: f32, ids: &[u32]) {
        let lines = &assets().scp953;
        let Some((camera, _)) = self.camera_pose(srv, id) else {
            return;
        };
        for (i, (role, _)) in lines.teammates.iter().enumerate() {
            if self.movement.foxes[&id].voice.interactions[i].stopped {
                continue;
            }
            let team = ids.iter().filter(|&&hub| self.current_role(hub).is_some_and(|r| r.role as i8 == *role));
            let nearest = team.filter_map(|&hub| self.fox_sees(srv, id, camera, hub)).reduce(f32::min);
            let Some(nearest) = nearest else {
                continue;
            };
            let interaction = &mut self.movement.foxes.get_mut(&id).unwrap().voice.interactions[i];
            if interaction.accumulator < 1. {
                let [near, far] = lines.speed;
                let speed = near + (far - near) * (nearest / lines.radius);
                interaction.accumulator = (interaction.accumulator + dt * speed).clamp(0., 1.);
            } else {
                interaction.elapsed += dt;
                interaction.stopped = interaction.elapsed >= lines.invalidation;
            }
            if interaction.accumulator >= 1. {
                self.fox_greet(srv, id, i, camera, ids);
            }
        }
    }
    /// TryPlayInteractionLine.
    fn fox_greet(&mut self, srv: &mut Server, id: u32, interaction: usize, camera: Vector<f32>, ids: &[u32]) {
        let now = srv.local_time();
        let f = &self.movement.foxes[&id];
        if !self.fox_can_speak(id, now) || now - f.voice.last_damage < assets().scp953.damage_cooldown {
            return;
        }
        let human = |hub: u32| self.current_role(hub).is_some_and(|r| r.role.is_human());
        if !f.fully_disguised() && ids.iter().any(|&hub| human(hub) && self.fox_sees(srv, id, camera, hub).is_some()) {
            return;
        }
        let interaction = &mut self.movement.foxes.get_mut(&id).unwrap().voice.interactions[interaction];
        interaction.stopped = true;
        let line = interaction.line;
        self.fox_say(srv, id, "Scp953TeammateInteractionTrigger", line);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{frames, hunt, tick};
    use super::*;
    use crate::damage::Kind;

    fn say(l: &mut crate::test_support::Lobby, id: u32, trigger: &str) -> Vec<u16> {
        let index = assets().scp953.trigger(trigger);
        let sent = frames(l, id, MANAGER_CLASS);
        assert!(sent.iter().all(|f| f.len() == 5 && f[0] == index && f[1] == 0), "{sent:?}");
        sent.iter().map(|f| u16::from_le_bytes([f[2], f[3]])).collect()
    }

    #[tokio::test]
    async fn scp953_speaks_after_the_spawn_delay_and_once_per_cooldown() {
        let (mut l, a, b) = hunt(&[Role::Scp953, Role::Spectator]).await;
        let lines = &assets().scp953;
        l.drain();
        tick(&mut l, a, lines.spawn_delay - 0.1);
        assert!(say(&mut l, b, "Scp953RoundStartTrigger").is_empty());
        tick(&mut l, a, 0.2);
        let sent = say(&mut l, b, "Scp953RoundStartTrigger");
        assert!(sent.len() == 1 && lines.spawn.contains(&sent[0]));
        // The shared cooldown drops the announcement comment.
        l.world.foxes_ntf_announced(&mut l.server);
        assert!(say(&mut l, b, "Scp953CassieAnnouncementTrigger").is_empty());
        l.world.movement.foxes.get_mut(&a).unwrap().voice.ready_at = 0.;
        l.world.foxes_ntf_announced(&mut l.server);
        let sent = say(&mut l, b, "Scp953CassieAnnouncementTrigger");
        assert!(sent.len() == 1 && lines.ntf.contains(&sent[0]));
        // One comment on the NTF per life.
        l.world.movement.foxes.get_mut(&a).unwrap().voice.ready_at = 0.;
        l.world.foxes_ntf_announced(&mut l.server);
        assert!(say(&mut l, b, "Scp953CassieAnnouncementTrigger").is_empty());
        l.world.foxes_termination_announced(&mut l.server);
        let sent = say(&mut l, b, "Scp953CassieAnnouncementTrigger");
        assert!(sent.len() == 1 && lines.termination.contains(&sent[0]));
    }

    #[tokio::test]
    async fn scp953_comments_on_slash_kills_but_not_on_grapples() {
        let (mut l, a, b) = hunt(&[Role::Scp953, Role::ClassD]).await;
        for (kind, expected) in [(GRAPPLED, 0), (SLASH, 1)] {
            l.set_role(b, Role::ClassD);
            l.drain();
            let h = DamageHandler::new(Kind::Scp953 { kind, rotation: 0 }, -1., l.world.footprint(a));
            l.world.foxes_kill_line(&mut l.server, b, &h);
            assert_eq!(say(&mut l, b, "Scp953KillHumanTrigger").len(), expected, "{kind}");
        }
    }

    #[tokio::test]
    async fn scp953_greets_a_visible_teammate_once() {
        let (mut l, a, b) = hunt(&[Role::Scp953, Role::Scp049]).await;
        let voice = &mut l.world.movement.foxes.get_mut(&a).unwrap().voice;
        (voice.spawn, voice.last_damage) = (0., -100.);
        let at = l.world.camera_pose(&l.server, b).unwrap().0;
        l.look_along(a, at - Vector::z() * 0.5, Vector::z());
        l.drain();
        for _ in 0..200 {
            tick(&mut l, a, 0.1);
        }
        let sent = say(&mut l, b, "Scp953TeammateInteractionTrigger");
        let (_, lines) = assets().scp953.teammates.iter().find(|t| t.0 == Role::Scp049 as i8).unwrap();
        assert!(sent.len() == 1 && lines.contains(&sent[0]), "{sent:?}");
    }
}
