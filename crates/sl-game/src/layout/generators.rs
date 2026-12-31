//! MapGeneration.Distributors.GeneratorBase, Scp079Generator and EmergencyGenerator.
use super::{
    doors::{lock, permissions::Requester, Policy},
    Part, Spawn, Vec3, World,
};
use crate::{
    cassie::{subtitle, Announcement, Part as Subtitle, Payload},
    damage::{translations::RECONTAINED, DamageHandler, Footprint},
    roles::{RoleTypeId as Role, Team},
    state::Generator,
};
use rapier3d::prelude::Point;
use serde::Deserialize;
use sl_core::{Server, RELIABLE};
use sl_mirror::{rpc::function_hash, NetworkReader};
use sl_plugin::api::{self, Player};

const DENIED: &str = "System.Void MapGeneration.Distributors.GeneratorBase::RpcDenied(Interactables.Interobjects.DoorUtils.DoorPermissionFlags)";
const UNLOCKED: u8 = 2;
const OPEN: u8 = 4;
const ACTIVATING: u8 = 8;
const ENGAGED: u8 = 16;
// Scp079Recontainer._containmentGates, including the armory, in all three
// sharedassets2 variants of the room.
pub(super) const GATES: [&str; 3] = ["079_FIRST", "079_SECOND", "079_ARMORY"];

#[derive(Deserialize)]
pub(super) struct Settings {
    permission: u16,
    denied: f32,
    toggle: f32,
    unlock: f32,
    lever_delay: f32,
}

#[derive(Deserialize)]
pub(super) struct Emergency {
    post_warhead: f32,
    wave_delay: f32,
    /// `_cassieAnnouncement` (formatted with 60) and `_cassieEngagedAnnouncement`.
    activation: String,
    engagement: String,
}

pub(super) struct Controller {
    net: u32,
    component: usize,
    points: Vec<(u8, Vec3)>,
    config: &'static Settings,
    emergency: Option<&'static Emergency>,
    flags: u8,
    last_activator: Footprint,
    unlock_after: f64,
    /// How long it is busy after something was tried, even in vain.
    cooldown: f32,
    deny_after: f64,
    lever_at: f64,
    current: f32,
    total: f32,
    dropdown: f32,
    post_time: Option<f32>,
    forced: bool,
    /// EmergencyGenerator._wasActivated.
    was_activated: bool,
}

/// What a generator is doing, for plugins.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Status {
    pub net: u32,
    pub unlocked: bool,
    pub open: bool,
    pub activating: bool,
    pub engaged: bool,
    /// The seconds to go.
    pub left: f32,
}

impl Generator {
    pub(super) fn from_prefab(part: &Part) -> Self {
        let mut r = NetworkReader::new(&part.initial);
        Self {
            activation: r.read_f32().unwrap(),
            deactivation: r.read_f32().unwrap(),
            flags: r.read_u8().unwrap(),
            remaining: r.read_i16().unwrap(),
        }
    }
}

impl Controller {
    fn can_switch(&self, scp: bool, detonated: bool) -> bool {
        if self.flags & ENGAGED != 0 || self.forced {
            return false;
        }
        let active = self.flags & ACTIVATING != 0;
        if self.emergency.is_some() {
            detonated && (scp == active)
        } else {
            !scp || active
        }
    }

    /// ServerUpdate publishes the integral countdown before advancing time.
    /// Keep the lever delay separate from the frame delta that drives the gauge.
    fn advance(&mut self, now: f64, dt: f32) -> (Option<i16>, bool) {
        let full = self.current >= self.total;
        let remaining = (!full).then(|| (self.total - self.current).floor() as i16);
        if self.flags & ACTIVATING != 0 && now - self.lever_at > f64::from(self.config.lever_delay)
        {
            if full && self.flags & ENGAGED == 0 {
                self.flags |= ENGAGED;
                return (remaining, true);
            }
            self.current = (self.current + dt).min(self.total);
        } else if !full && self.current > 0. {
            self.current = (self.current - self.dropdown * dt).max(0.);
        }
        if let (Some(cfg), Some(mut elapsed)) = (self.emergency, self.post_time) {
            elapsed += dt;
            if elapsed >= cfg.post_warhead {
                self.post_time = None;
                self.forced = true;
                self.flags |= ACTIVATING;
                self.lever_at = now;
            } else {
                self.post_time = Some(elapsed);
            }
        }
        (remaining, false)
    }
}

impl World {
    pub(super) fn bind_generator(
        &mut self,
        srv: &Server,
        net: u32,
        component: usize,
        part: &'static Part,
        spawn: &Spawn,
    ) {
        let config = part.generator.as_ref().unwrap();
        let data = self.get::<Generator>(net, component).unwrap();
        let dropdown = if part.emergency.is_some() {
            0.
        } else {
            data.activation / data.deactivation
        };
        self.layout.generators.push(Controller {
            net,
            component,
            config,
            emergency: part.emergency.as_ref(),
            points: part
                .colliders
                .iter()
                .map(|&(i, p)| (i, (spawn.room_pose * Point::from(p)).coords.into()))
                .collect(),
            flags: data.flags,
            last_activator: Footprint::default(),
            unlock_after: 0.,
            cooldown: 0.,
            deny_after: srv.local_time() + f64::from(config.denied),
            lever_at: 0.,
            current: 0.,
            total: data.activation,
            dropdown,
            post_time: None,
            forced: false,
            was_activated: false,
        });
    }

    fn sync_generator(&mut self, i: usize, remaining: Option<i16>) {
        let g = &self.layout.generators[i];
        let (net, component, flags) = (g.net, g.component, g.flags);
        let Some(sync) = self.get::<Generator>(net, component) else {
            return;
        };
        let remaining = remaining.unwrap_or(sync.remaining);
        let dirty =
            (u64::from(sync.flags != flags) << 2) | (u64::from(sync.remaining != remaining) << 3);
        if dirty != 0 {
            let sync = self.edit::<Generator>(net, component, dirty);
            sync.remaining = remaining;
            sync.flags = flags;
        }
    }

    pub(crate) fn interact_generator(
        &mut self,
        srv: &mut Server,
        player: u32,
        net: u32,
        collider: u8,
    ) -> bool {
        let Some(i) = self.layout.generators.iter().position(|g| g.net == net) else {
            return false;
        };
        let g = &self.layout.generators[i];
        let Some(&(_, point)) = g.points.iter().rev().find(|p| p.0 == collider) else {
            return true;
        };
        if !self.verify_facility_interaction(srv, player, point) {
            return true;
        }
        let g = &self.layout.generators[i];
        let now = srv.local_time();
        if now < g.unlock_after || (collider != 0 && g.flags & OPEN == 0) {
            return true;
        }
        // EmergencyGenerator, which nobody unlocks.
        if g.emergency.is_some() && collider == 0 && g.flags & UNLOCKED == 0 {
            return true;
        }
        let (by, generator, lever) = (Player(player), api::Generator(i as u32), collider == 1);
        if !allowed!(self, srv, PlayerInteractingGenerator { player: by, generator, lever }) {
            self.generator_busy(i, now, None);
            return true;
        }
        let before = self.layout.generators[i].flags;
        let g = &self.layout.generators[i];
        // What it is busy with now, or nothing if that was in vain.
        let delay = match collider {
            0 if g.flags & UNLOCKED != 0 => {
                let allowed = if g.flags & OPEN == 0 {
                    allowed!(self, srv, PlayerOpeningGenerator { player: by, generator })
                } else {
                    allowed!(self, srv, PlayerClosingGenerator { player: by, generator })
                };
                let g = &mut self.layout.generators[i];
                allowed.then(|| {
                    g.flags ^= OPEN;
                    g.config.toggle
                })
            }
            0 => {
                let (flags, callback) = self.facility_permissions(player);
                let policy = Policy {
                    required: g.config.permission,
                    require_all: false,
                    bypass_2176: false,
                };
                let (ok, heard) = (policy.check(flags), now >= g.deny_after);
                // Nobody hears of another try while the last one is still being refused.
                let can_open = if ok || heard {
                    ask!(self, srv, PlayerUnlockingGenerator { player: by, generator, can_open: ok }).map(|e| e.can_open)
                } else {
                    None
                };
                // Scp079Generator RequesterLogSignature.
                let requester = Requester { required: policy.required, signature: "GEN_EMERGENCY_POWER_STATION".into() };
                match can_open {
                    Some(true) => {
                        self.permission_used(srv, callback, true, &requester);
                        let g = &mut self.layout.generators[i];
                        g.flags |= UNLOCKED;
                        Some(g.config.unlock)
                    }
                    Some(false) if heard => {
                        let g = &mut self.layout.generators[i];
                        g.deny_after = now + f64::from(g.config.denied);
                        let component = g.component as u8;
                        self.permission_used(srv, callback, false, &requester);
                        srv.send_rpc(net, component, function_hash(DENIED), &flags.to_le_bytes(), RELIABLE, true);
                        None
                    }
                    _ => None,
                }
            }
            1 => {
                let scp = self
                    .current_role(player)
                    .is_some_and(|r| r.role.team() == Team::Scps);
                if !g.can_switch(scp, self.warhead.detonated) {
                    return true;
                }
                let allowed = if g.flags & ACTIVATING == 0 {
                    allowed!(self, srv, PlayerActivatingGenerator { player: by, generator })
                } else {
                    allowed!(self, srv, PlayerDeactivatingGenerator { player: by, generator })
                };
                let activator = if self.layout.generators[i].flags & ACTIVATING == 0 {
                    self.footprint(player)
                } else {
                    Footprint::default()
                };
                let g = &mut self.layout.generators[i];
                allowed.then(|| {
                    g.last_activator = activator;
                    g.flags ^= ACTIVATING;
                    g.lever_at = now;
                    g.config.toggle
                })
            }
            _ => Some(1.),
        };
        self.generator_busy(i, now, delay);
        self.sync_generator(i, None);
        self.emergency_activating(i);
        let flags = self.layout.generators[i].flags;
        match (before ^ flags, flags) {
            (UNLOCKED, _) => tell!(self, srv, PlayerUnlockedGenerator { player: by, generator }),
            (OPEN, f) if f & OPEN != 0 => tell!(self, srv, PlayerOpenedGenerator { player: by, generator }),
            (OPEN, _) => tell!(self, srv, PlayerClosedGenerator { player: by, generator }),
            (ACTIVATING, f) if f & ACTIVATING != 0 => tell!(self, srv, PlayerActivatedGenerator { player: by, generator }),
            (ACTIVATING, _) => tell!(self, srv, PlayerDeactivatedGenerator { player: by, generator }),
            _ => {}
        }
        if delay.is_some() {
            tell!(self, srv, PlayerInteractedGenerator { player: by, generator, lever });
        }
        true
    }
    /// Nobody can use a generator for a while. Without a new `delay` that is as long as the last time.
    fn generator_busy(&mut self, i: usize, now: f64, delay: Option<f32>) {
        let g = &mut self.layout.generators[i];
        g.cooldown = delay.unwrap_or(g.cooldown);
        g.unlock_after = now + f64::from(g.cooldown);
    }

    pub(crate) fn generator_count(&self) -> usize {
        self.layout.generators.len()
    }
    pub(crate) fn generator(&self, i: usize) -> Status {
        let g = &self.layout.generators[i];
        let on = |flag| g.flags & flag != 0;
        Status {
            net: g.net,
            unlocked: on(UNLOCKED),
            open: on(OPEN),
            activating: on(ACTIVATING),
            engaged: on(ENGAGED),
            left: if on(ENGAGED) { 0. } else { (g.total - g.current).max(0.) },
        }
    }
    /// Changes the state of a generator without anybody at its panel.
    pub(crate) fn change_generator(&mut self, srv: &Server, i: usize, change: impl FnOnce(&mut Status)) {
        let old = self.generator(i);
        let mut new = old;
        change(&mut new);
        if old.engaged {
            return;
        }
        let g = &mut self.layout.generators[i];
        for (flag, on) in [(UNLOCKED, new.unlocked), (OPEN, new.open), (ACTIVATING, new.activating)] {
            g.flags = if on { g.flags | flag } else { g.flags & !flag };
        }
        if old.activating != new.activating {
            g.lever_at = srv.local_time();
            g.last_activator = Footprint::default();
        }
        if old.left != new.left {
            g.current = (g.total - new.left).clamp(0., g.total);
        }
        self.sync_generator(i, None);
        self.emergency_activating(i);
    }
    /// Lets the next frame engage a generator.
    pub(crate) fn finish_generator(&mut self, i: usize) {
        let g = &mut self.layout.generators[i];
        g.flags |= ACTIVATING;
        (g.current, g.lever_at) = (g.total, f64::NEG_INFINITY);
        self.sync_generator(i, None);
        self.emergency_activating(i);
    }

    /// EmergencyGenerator.Activating setter: the first activation is announced.
    fn emergency_activating(&mut self, i: usize) {
        let g = &mut self.layout.generators[i];
        let Some(cfg) = g.emergency else { return };
        if g.flags & ACTIVATING == 0 || g.was_activated {
            return;
        }
        g.was_activated = true;
        let text = cfg.activation.replace("{0}", "60");
        let part = Subtitle::with(subtitle::EMERGENCY_GENERATOR_START, "60");
        self.cassie_queue(Announcement::new(Payload::translated(text, vec![part]), 0., 1.));
    }

    /// Scp079Recontainer.AllGenerators: the engaged Scp079Generators.
    pub(super) fn engaged_generators(&self) -> usize {
        let g = &self.layout.generators;
        g.iter().filter(|g| g.emergency.is_none() && g.flags & ENGAGED != 0).count()
    }

    pub(super) fn scp079_generator_count(&self) -> usize {
        self.layout.generators.iter().filter(|g| g.emergency.is_none()).count()
    }

    /// `allGenerator.Engaged = true` for every Scp079Generator.
    pub(super) fn engage_all_generators(&mut self, _srv: &mut Server) {
        for i in 0..self.layout.generators.len() {
            if self.layout.generators[i].emergency.is_none() {
                self.layout.generators[i].flags |= ENGAGED;
                self.sync_generator(i, None);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn force_engaged(&mut self, count: usize) {
        let ids: Vec<usize> = (0..self.layout.generators.len())
            .filter(|&i| self.layout.generators[i].emergency.is_none())
            .take(count)
            .collect();
        for i in ids {
            self.layout.generators[i].flags |= ENGAGED;
            self.sync_generator(i, None);
        }
    }

    pub(super) fn containment_gates(&mut self, open: bool, locked: bool) {
        for name in GATES {
            if let Some(i) = self.doors.named(name) {
                self.door_set_target(i, open);
                self.door_change_lock(i, lock::SPECIAL_DOOR_FEATURE, locked);
            }
        }
    }

    pub(crate) fn update_generators(&mut self, srv: &mut Server, dt: f32) {
        for i in 0..self.layout.generators.len() {
            let (remaining, engaged) = self.layout.generators[i].advance(srv.local_time(), dt);
            let generator = api::Generator(i as u32);
            let engaged = engaged && {
                let allowed = allowed!(self, srv, GeneratorEngaging { generator });
                if !allowed {
                    self.layout.generators[i].flags &= !(ENGAGED | ACTIVATING);
                }
                allowed
            };
            self.sync_generator(i, remaining);
            self.emergency_activating(i);
            if !engaged {
                continue;
            }
            let computer = self.has_computer();
            let activator = self.layout.generators[i].last_activator.clone();
            self.generator_objective(srv, &activator, computer);
            // Scp079Recontainer.RefreshAmount reacts to Scp079Generator engagement.
            if self.layout.generators[i].emergency.is_some() {
                self.engage_emergency(srv, i);
            }
            tell!(self, srv, GeneratorEngaged { generator });
        }
    }

    fn has_computer(&self) -> bool {
        self.sessions.keys().any(|&id| {
            self.current_role(id)
                .is_some_and(|r| r.role == Role::Scp079)
        })
    }

    pub(crate) fn unlock_emergency(&mut self) {
        let force = self.has_computer();
        for i in 0..self.layout.generators.len() {
            let g = &mut self.layout.generators[i];
            if g.emergency.is_some() {
                g.flags |= UNLOCKED;
                if force {
                    g.post_time = Some(0.);
                }
                self.sync_generator(i, None);
            }
        }
    }

    fn engage_emergency(&mut self, srv: &mut Server, i: usize) {
        for door in 0..self.doors.list.len() {
            if self.doors.list[door].in_zone(4) {
                self.door_set_target(door, true);
                self.door_change_lock(door, lock::NO_POWER, true);
            }
        }
        self.dim_surface();
        let activator = self.layout.generators[i].last_activator.clone();
        for id in self.hub_ids() {
            if self
                .current_role(id)
                .is_some_and(|r| r.role == Role::Scp079)
            {
                let handler = if activator.is_set {
                    DamageHandler::recontainment(activator.clone())
                } else {
                    DamageHandler::universal(-1., RECONTAINED)
                };
                self.deal_damage(srv, id, handler);
            }
        }
        let faction = if activator.is_set {
            activator.role.team().faction()
        } else {
            crate::roles::Faction::FoundationStaff
        };
        let cfg = self.layout.generators[i].emergency.unwrap();
        self.wave_bonus(srv, faction, cfg.wave_delay);
        let part = Subtitle::new(subtitle::EMERGENCY_GENERATOR_ENGAGED);
        self.cassie_queue(Announcement::new(Payload::translated(cfg.engagement.clone(), vec![part]), 0., 1.));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{test_support::Lobby, world::Behaviour};
    use sl_mirror::NetworkWriter;

    #[test]
    fn generated_fields_and_denied_rpc_match_the_weaver() {
        assert_eq!(function_hash(DENIED), -1104737267i32 as u16);
        let state = Generator {
            activation: 125.,
            deactivation: 125.,
            flags: 14,
            remaining: 112,
        };
        let mut w = NetworkWriter::new();
        state.serialize(&mut w, true, 0).unwrap();
        assert_eq!(w.as_slice(), &[0, 0, 250, 66, 0, 0, 250, 66, 14, 112, 0]);
        let mut d = NetworkWriter::new();
        state.serialize(&mut d, false, 12).unwrap();
        assert_eq!(d.as_slice(), &[12, 0, 0, 0, 0, 0, 0, 0, 14, 112, 0]);
    }

    #[tokio::test]
    async fn locked_door_switch_delay_drain_and_engagement() {
        let mut l = Lobby::new(1, Default::default()).await;
        let id = l.players[0];
        l.world.generate_layout(&mut l.server, 1);
        l.set_role(id, Role::ClassD);
        let (w, srv) = (&mut l.world, &mut l.server);
        w.layout.structures.started -= 1.;
        w.update_structures(srv);
        w.update_generators(srv, 0.);
        let i = w
            .layout
            .generators
            .iter()
            .position(|g| g.emergency.is_none())
            .unwrap();
        let g = &w.layout.generators[i];
        let (net, c) = (g.net, g.component);
        assert_eq!(w.get::<Generator>(net, c).unwrap().remaining, 125);
        let point = g.points.iter().rev().find(|p| p.0 == 0).unwrap().1;
        srv.identity_mut(id).unwrap().position = point;
        w.interact_generator(srv, id, net, 0);
        assert_eq!(w.layout.generators[i].flags, 0);
        w.doors.bypass.insert(id);
        w.interact_generator(srv, id, net, 0);
        w.interact_generator(srv, id, net, 0);
        assert_eq!(w.layout.generators[i].flags, UNLOCKED);
        w.layout.generators[i].unlock_after = 0.;
        w.interact_generator(srv, id, net, 0);
        assert_eq!(w.layout.generators[i].flags, UNLOCKED | OPEN);
        w.layout.generators[i].unlock_after = 0.;
        w.interact_generator(srv, id, net, 1);
        let g = &mut w.layout.generators[i];
        assert!(g.can_switch(true, false));
        assert_eq!(g.advance(g.lever_at + 0.25, 0.25), (Some(125), false));
        assert_eq!(g.current, 0.);
        g.advance(g.lever_at + 1., 10.);
        assert_eq!(g.current, 10.);
        g.flags &= !ACTIVATING;
        assert!(!g.can_switch(true, false));
        assert_eq!(g.advance(g.lever_at + 12., 3.), (Some(115), false));
        assert_eq!(g.current, 7.);
        for g in &mut w.layout.generators {
            if g.emergency.is_none() {
                g.flags |= ACTIVATING;
                g.current = g.total;
                g.lever_at = -2.;
            }
        }
        w.update_generators(srv, 0.02);
        w.update_recontainer(0.02);
        assert_eq!(
            w.get::<Generator>(net, c).unwrap().flags,
            UNLOCKED | OPEN | ACTIVATING | ENGAGED
        );
        for name in GATES {
            let d = &w.doors.list[w.doors.named(name).unwrap()];
            assert!(d.vars.target);
            assert_eq!(d.vars.locks & lock::SPECIAL_DOOR_FEATURE, 0);
        }
    }

    #[tokio::test]
    async fn plugins_decide_who_uses_the_door_and_the_lever() {
        use crate::plugins::tests::Spy;
        use sl_plugin::events::*;
        let mut l = Lobby::new(1, Default::default()).await;
        let id = l.players[0];
        l.world.generate_layout(&mut l.server, 1);
        l.set_role(id, Role::ClassD);
        l.world.layout.structures.started -= 1.;
        l.world.update_structures(&mut l.server);
        let spy = Spy::new(&mut l);
        let i = l.world.layout.generators.iter().position(|g| g.emergency.is_none()).unwrap();
        let press = |l: &mut Lobby, collider: u8| {
            let g = &mut l.world.layout.generators[i];
            (g.unlock_after, g.deny_after) = (0., 0.);
            let (net, point) = (g.net, g.points.iter().rev().find(|p| p.0 == collider).unwrap().1);
            l.server.identity_mut(id).unwrap().position = point;
            l.interact(id, net, collider);
            l.world.layout.generators[i].flags
        };
        let (player, generator) = (Player(id), api::Generator(i as u32));
        spy.on(|e: &mut PlayerUnlockingGenerator| e.can_open = true);
        assert_eq!(press(&mut l, 0), UNLOCKED);
        assert_eq!(press(&mut l, 0), UNLOCKED | OPEN);
        assert_eq!(press(&mut l, 1), UNLOCKED | OPEN | ACTIVATING);

        spy.on(|e: &mut PlayerDeactivatingGenerator| e.cancel());
        assert_eq!(press(&mut l, 1), UNLOCKED | OPEN | ACTIVATING);
        assert!(spy.took::<PlayerDeactivatedGenerator>().is_empty());
        spy.on(|_: &mut PlayerDeactivatingGenerator| {});
        assert_eq!(press(&mut l, 1), UNLOCKED | OPEN);
        let e = spy.took::<PlayerDeactivatedGenerator>();
        assert_eq!((e.len(), e[0].player, e[0].generator), (1, player, generator));

        spy.on(|e: &mut PlayerClosingGenerator| e.cancel());
        assert_eq!(press(&mut l, 0), UNLOCKED | OPEN);
        assert!(spy.took::<PlayerClosedGenerator>().is_empty());
        spy.on(|_: &mut PlayerClosingGenerator| {});
        assert_eq!(press(&mut l, 0), UNLOCKED);
        assert_eq!(spy.took::<PlayerClosedGenerator>()[0].generator, generator);
        spy.on(|e: &mut PlayerInteractingGenerator| e.cancel());
        assert_eq!(press(&mut l, 0), UNLOCKED);
    }

    #[tokio::test]
    async fn emergency_is_unlocked_on_detonation_and_cannot_lose_progress() {
        let mut l = Lobby::new(1, Default::default()).await;
        let (w, srv) = (&mut l.world, &mut l.server);
        w.generate_layout(srv, 1);
        let i = w
            .layout
            .generators
            .iter()
            .position(|g| g.emergency.is_some())
            .unwrap();
        assert!(!w.layout.generators[i].can_switch(false, false));
        w.warhead.detonated = true;
        w.unlock_emergency();
        let g = &mut w.layout.generators[i];
        assert_eq!(g.flags, UNLOCKED);
        assert!(g.can_switch(false, true));
        assert!(!g.can_switch(true, true));
        g.current = 10.;
        g.post_time = Some(0.);
        g.advance(90., 90.);
        assert_eq!(g.current, 10.);
        assert!(g.forced);
        assert!(!g.can_switch(true, true));
        g.current = g.total;
        g.lever_at = -2.;
        w.update_generators(srv, 0.1);
        assert!(w
            .doors
            .list
            .iter()
            .filter(|d| d.in_zone(4))
            .all(|d| d.vars.target && d.vars.locks & lock::NO_POWER != 0));
    }
}
