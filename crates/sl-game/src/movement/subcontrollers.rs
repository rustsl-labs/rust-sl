//! SubcontrollerRpcMessage: the server side of the networked subcontrollers of
//! character models (hurt, slash and pick up animations, vulpine traits).
use crate::HashMap;
use crate::{
    damage::DamageHandler,
    stats::StatId,
    voice_lines::assets,
    World,
};
use sl_core::Server;
use sl_mirror::{message_id, NetworkWriter};
use std::sync::OnceLock;

const MESSAGE: &str =
    "PlayerRoles.FirstPersonControl.Thirdperson.Subcontrollers.SubcontrollerRpcHandler+SubcontrollerRpcMessage";
/// OverlayAnimationsSubcontroller index of SearchCompleteAnimation.
const SEARCH_COMPLETE: u8 = 1;
/// VulpineTraitsManagerSubcontroller.StartShowingTraitsTime.
const SHOW_TRAITS: f32 = 50.;
/// DamagedEffectSubcontroller of every prefab.
const COOLDOWN: f64 = 3.;
const HEAVY_COOLDOWN: f64 = 10.;
const HEAVY_THRESHOLD: f32 = 90.;
const HEAVY_DECAY: f32 = 80.;

/// Subcontroller state of one hub's character model.
#[derive(Default)]
pub(super) struct Subcontrollers {
    /// DamagedEffectSubcontroller: _lastTriggered restarts with a new owner.
    triggered: Option<f64>,
    damage: f32,
    /// DamagedAnimation._healthAlreadyDroppedBelowThld.
    low_health: bool,
    /// SlashAnimation._slashSide.
    slash_side: bool,
    /// VulpineTraitsManagerSubcontroller._startFadeTimestamp.
    traits: Option<f64>,
}

impl World {
    /// CharacterModel.AllSubcontrollers index in the model that others see.
    fn subcontroller(&self, id: u32, class: &str) -> Option<u8> {
        static DATA: OnceLock<HashMap<String, Vec<String>>> = OnceLock::new();
        let data = DATA.get_or_init(|| {
            serde_json::from_str(include_str!("../../../../data/subcontrollers.json")).unwrap()
        });
        let current = self.current_role(id).filter(|_| self.movement.active(id))?;
        let name = super::hitboxes::model_name(current.disguise.unwrap_or(current.role), self.holiday)?;
        data.get(name)?.iter().position(|c| c == class).map(|i| i as u8)
    }
    /// SubcontrollerRpcHandler.ServerSendRpc.
    fn subcontroller_rpc(&self, srv: &mut Server, id: u32, class: &'static str, payload: &[u8]) {
        let Some(index) = self.subcontroller(id, class) else {
            return;
        };
        self.animation_cue(super::bodies::Cue::Subcontroller(id, class, payload.first().copied().unwrap_or(0)));
        let mut w = NetworkWriter::new();
        w.write_u16(const { message_id(MESSAGE) });
        super::scp939::write_hub(self, &mut w, Some(id));
        w.write_u8(self.current_role(id).unwrap().role as i8 as u8);
        w.write_u8(index);
        w.write_u8(payload.len() as u8);
        w.write_bytes(payload);
        self.send_to_ready(srv, w.as_slice());
    }

    /// SearchCompleteAnimation.OnSearchCompleted.
    pub(crate) fn search_animation(&self, srv: &mut Server, id: u32) {
        self.subcontroller_rpc(srv, id, "OverlayAnimationsSubcontroller", &[SEARCH_COMPLETE]);
    }

    /// SlashAnimation.ServerOnSlash.
    pub(super) fn slash_animation(&mut self, srv: &mut Server, id: u32) {
        if self.subcontroller(id, "SlashAnimation").is_some() {
            let state = self.movement.subcontrollers.entry(id).or_default();
            state.slash_side = !state.slash_side;
            let side = u8::from(state.slash_side);
            self.subcontroller_rpc(srv, id, "SlashAnimation", &[side]);
        }
    }

    /// CharacterModel.OnReassigned after a new disguise.
    pub(super) fn model_reassigned(&mut self, id: u32, now: f64) {
        if let Some(state) = self.movement.subcontrollers.get_mut(&id) {
            state.triggered = state.triggered.map(|_| now);
            (state.low_health, state.traits) = (false, None);
        }
    }

    /// The model returns to its pool.
    pub(crate) fn reset_subcontrollers(&mut self, id: u32) {
        self.movement.subcontrollers.remove(&id);
    }

    /// DamagedEffectSubcontroller.OnAnyPlayerDamaged.
    pub(crate) fn hurt_animation(&mut self, srv: &mut Server, id: u32, h: &DamageHandler) {
        let fox = self.subcontroller(id, "DamagedAnimation").is_some();
        if !h.kind.has_attacker() || !fox && self.subcontroller(id, "DamagedEffectSubcontroller").is_none() {
            return;
        }
        let Some(stats) = self.stats(id) else {
            return;
        };
        let (health, hume) = (stats.cur(StatId::Health), stats.cur(StatId::HumeShield));
        if health <= 0. {
            return;
        }
        let now = srv.local_time();
        let state = self.movement.subcontrollers.entry(id).or_default();
        let since = now - *state.triggered.get_or_insert(now);
        state.damage += h.dealt_health + h.absorbed_ahp + h.absorbed_hume;
        if since < COOLDOWN {
            return;
        }
        let lines = &assets().scp953;
        let previous = health + h.dealt_health;
        let mut pain: Option<&[u16]> = None;
        let heavy = since > HEAVY_COOLDOWN && state.damage >= HEAVY_THRESHOLD;
        let threshold = self.max_health(self.current_role(id).unwrap()) * lines.health_threshold;
        let state = self.movement.subcontrollers.get_mut(&id).unwrap();
        // TryPlayHealthDamage.
        let mut play = heavy;
        if fox && !state.low_health && health <= threshold && previous > threshold {
            (state.low_health, play, pain) = (true, true, Some(lines.health.as_slice()));
        } else if heavy {
            pain = Some(&lines.generic);
        }
        if !play {
            // TryPlayHumeDamage; the original evaluates the curve with the
            // absolute health.
            let previous: f32 = hume + h.absorbed_hume;
            let max: f32 = self.hume_module(id).map_or(0., |m| crate::templates::evaluate(&m.curve, health + h.dealt_health));
            let broken = h.absorbed_hume > 0. && hume == 0.;
            let approximately = (max - previous).abs() < (1e-6_f32 * max.abs().max(previous.abs())).max(f32::EPSILON * 8.);
            play = (approximately || broken) && !(fox && self.fox_disguised(id));
            pain = Some(if hume <= 0. && previous > 0. { &lines.hume } else { &lines.generic });
        }
        if play {
            if let Some(lines) = pain.filter(|_| fox) {
                self.fox_pain(srv, id, lines);
            }
            let variant = crate::unity_random::stream().int(0, 255) as u8;
            let class = if fox { "DamagedAnimation" } else { "DamagedEffectSubcontroller" };
            self.subcontroller_rpc(srv, id, class, &[variant]);
            self.movement.subcontrollers.get_mut(&id).unwrap().triggered = Some(now);
        }
    }

    /// Update of the damage effects and LateUpdate of the vulpine traits.
    pub(crate) fn update_subcontrollers(&mut self, srv: &mut Server, dt: f32) {
        for state in self.movement.subcontrollers.values_mut() {
            state.damage = (state.damage - dt * HEAVY_DECAY).clamp(0., HEAVY_THRESHOLD);
        }
        let now = srv.local_time();
        for id in self.fox_ids() {
            if self.subcontroller(id, "VulpineTraitsManagerSubcontroller").is_none() {
                continue;
            }
            let show = self.stats(id).is_some_and(|s| s.essence_time_since_full(now) > SHOW_TRAITS);
            let state = self.movement.subcontrollers.entry(id).or_default();
            if show != state.traits.is_some() {
                state.traits = show.then_some(now);
                self.sync_traits(srv, id);
            }
        }
    }
    /// VulpineTraitsManagerSubcontroller.ServerResync.
    fn sync_traits(&self, srv: &mut Server, id: u32) {
        let mut w = NetworkWriter::new();
        let start = self.movement.subcontrollers.get(&id).and_then(|s| s.traits);
        w.write_bool(start.is_some());
        if let Some(start) = start {
            w.write_f64(start);
        }
        self.subcontroller_rpc(srv, id, "VulpineTraitsManagerSubcontroller", w.as_slice());
    }
    /// VulpineTraitsManagerSubcontroller.OnNewPlayerConnected.
    pub(crate) fn traits_player_joined(&self, srv: &mut Server) {
        for id in self.fox_ids() {
            if self.movement.subcontrollers.get(&id).is_some_and(|s| s.traits.is_some()) {
                self.sync_traits(srv, id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        damage::{Kind, Scp096Attack},
        roles::RoleTypeId as Role,
        test_support::Lobby,
    };

    #[test]
    fn every_human_model_plays_the_pick_up_animation() {
        for role in [Role::ClassD, Role::Scientist, Role::NtfPrivate, Role::ChaosRifleman, Role::FacilityGuard, Role::Tutorial] {
            assert!(super::super::hitboxes::model_name(role, Default::default()).is_some(), "{role:?}");
        }
    }

    #[tokio::test]
    async fn heavy_hits_play_the_hurt_animation_of_scp939() {
        let _ = Kind::Scp096(Scp096Attack::GateKill);
        let config = sl_config::GameConfig { spawn_protect_enabled: false, ..Default::default() };
        let mut l = Lobby::new(2, config).await;
        let (a, b) = (l.players[0], l.players[1]);
        l.set_role(a, Role::Scp939);
        l.set_role(b, Role::ClassD);
        let hit = |l: &mut Lobby, amount| {
            let h = DamageHandler::new(Kind::Scp096(Scp096Attack::GateKill), amount, l.world.footprint(b));
            l.world.deal_damage(&mut l.server, a, h);
        };
        // The first hit only starts the stopwatch.
        hit(&mut l, 1.);
        l.drain();
        hit(&mut l, 100.);
        assert!(l.outgoing(b, MESSAGE).is_empty());
        l.world.movement.subcontrollers.get_mut(&a).unwrap().triggered = Some(-20.);
        hit(&mut l, 100.);
        let sent = l.outgoing(b, MESSAGE);
        let player = l.world.player_id(a).unwrap() as u8;
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0][2..6], [player, Role::Scp939 as u8, 3, 1]);
    }
}
