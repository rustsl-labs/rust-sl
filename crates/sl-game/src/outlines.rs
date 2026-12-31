//! Effects.Outlines: the player outlines the server hands out for status
//! effects, the detonated warhead and the `outline` command.
use crate::HashMap;
use crate::{
    inventory::effects::index::{CARDIAC_ARREST, CORRODING, HEXED, TRAUMATIZED},
    roles::{RoleTypeId as Role, Team},
    World,
};
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, stable_hash, NetworkWriter};
use std::collections::BTreeMap;

/// Who sees an outline: the OutlineEffect subclass.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Audience {
    /// OutlineEffect.
    Everyone,
    /// TeamBasedOutlineEffect without excluded roles.
    Team(Team),
    /// RoleBasedOutlineEffect with one role.
    Role(Role),
}

/// OutlineEffect.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Outline {
    audience: Audience,
    priority: i32,
    color: [f32; 4],
    thickness: f32,
    shrink: f32,
    see_through_walls: bool,
    fill: bool,
    /// DistanceBasedOutlineModifier: MinimumDistance, CloseFadeStart,
    /// SeeDistance and FadeStart, in wire order.
    distance: Option<[f32; 4]>,
}

/// The _outlineEffect of the status effects (player prefab).
const fn role_outline(role: Role, [r, g, b]: [f32; 3], thickness: f32, see_through_walls: bool, distance: f32) -> Outline {
    Outline {
        audience: Audience::Role(role),
        priority: 0,
        color: [r, g, b, 1.],
        thickness,
        shrink: 0.,
        see_through_walls,
        fill: false,
        distance: Some([0.5, 1., distance, 10.]),
    }
}
const EFFECTS: [(usize, Outline); 4] = [
    (CORRODING, role_outline(Role::Scp106, [0.33163, 0.21898, 0.34906], 10., false, 25.)),
    (TRAUMATIZED, role_outline(Role::Scp106, [0.29717, 0.87169, 1.], 10., true, 15.)),
    (CARDIAC_ARREST, role_outline(Role::Scp049, [0.33333, 0.21961, 0.34902], 10., false, 25.)),
    (HEXED, role_outline(Role::Scp953, [0.81569, 0.86275, 0.08235], 17., true, 25.)),
];
/// AlphaWarheadController.OutlineEffectTemplate (Facility scene). Clone copies
/// SeeDistance but leaves FadeStart at its type default.
const WARHEAD: Outline = Outline {
    audience: Audience::Team(Team::Scps),
    priority: 1000,
    color: [1., 0., 0., 1.],
    thickness: 8.,
    shrink: 0.,
    see_through_walls: true,
    fill: false,
    distance: Some([0.5, 1., 90., 0.]),
};

impl Outline {
    /// AddOutlineCommand.
    pub(crate) fn everyone(priority: i32, color: [f32; 4], thickness: f32, shrink: f32, see: bool, fill: bool) -> Self {
        Self {
            audience: Audience::Everyone,
            priority,
            color,
            thickness,
            shrink,
            see_through_walls: see,
            fill,
            distance: None,
        }
    }

    /// OutlineAddMessage.
    fn message(&self, target: u32, id: i32) -> NetworkWriter {
        let mut w = NetworkWriter::new();
        w.write_u16(const { message_id("Effects.Outlines.OutlineAddMessage") });
        w.write_i32(stable_hash(match self.audience {
            Audience::Everyone => "Effects.Outlines.OutlineEffect",
            Audience::Team(_) => "Effects.Outlines.TeamBasedOutlineEffect",
            Audience::Role(_) => "Effects.Outlines.RoleBasedOutlineEffect",
        }));
        w.write_i32(id);
        w.write_u32(target);
        w.write_i32(self.priority);
        for value in self.color.into_iter().chain([self.thickness, self.shrink]) {
            w.write_f32(value);
        }
        w.write_bool(self.see_through_walls);
        w.write_bool(self.fill);
        w.write_i32(self.distance.is_some().into());
        if let Some(distance) = self.distance {
            w.write_i32(stable_hash("Effects.Outlines.OutlineModifiers.DistanceBasedOutlineModifier"));
            for value in distance {
                w.write_f32(value);
            }
        }
        match self.audience {
            Audience::Everyone => {}
            Audience::Team(team) => {
                w.write_u8(team as u8);
                w.write_i32(0);
            }
            Audience::Role(role) => {
                w.write_i32(1);
                w.write_i8(role as i8);
            }
        }
        w
    }
}

/// OutlineEffectController of one character model.
#[derive(Default)]
struct Controller {
    /// _activeOutlines, a SortedSet comparing priorities only: a second
    /// outline of the same priority is not kept.
    active: BTreeMap<i32, i32>,
    /// _allOutlines.
    all: Vec<(i32, Outline)>,
    /// The ids of the status effect outlines on this model.
    effects: HashMap<usize, i32>,
}
impl Controller {
    fn active(&self) -> impl Iterator<Item = (i32, &Outline)> {
        self.active.values().filter_map(|&id| self.all.iter().find(|o| o.0 == id).map(|o| (id, &o.1)))
    }
}

#[derive(Default)]
pub(crate) struct Outlines {
    controllers: HashMap<u32, Controller>,
    /// OutlineEffect._serverIdCounter, static for the process lifetime.
    next: i32,
}
impl Outlines {
    /// The outlines of the next round's facility.
    pub(crate) fn carry(&self) -> Self {
        Self { next: self.next, ..Default::default() }
    }
}

impl World {
    /// OutlineEffect.IsVisibleFor; spectators see what their target sees.
    fn outline_visible(&self, outline: &Outline, viewer: u32) -> bool {
        let Some(role) = self.current_role(viewer).map(|r| r.role) else {
            return false;
        };
        match outline.audience {
            Audience::Everyone => true,
            _ if matches!(role, Role::Spectator | Role::Overwatch) => {
                let target = self.deaths.spectating.get(&viewer).copied();
                target.is_some_and(|t| {
                    let spectator = |r: &crate::roles::PlayerRoleManager| matches!(r.role, Role::Spectator | Role::Overwatch);
                    self.current_role(t).is_some_and(|r| !spectator(r)) && self.outline_visible(outline, t)
                })
            }
            Audience::Team(team) => role.team() == team,
            Audience::Role(target) => role == target,
        }
    }

    /// OutlineEffect.CanBeSentTo for a ReadyClient other than the target.
    fn outline_receivers(&self, outline: &Outline, target: u32) -> Vec<sl_core::ConnId> {
        let sessions = self.sessions.iter().filter(|(&id, s)| id != target && s.user.is_some() && !s.dummy);
        sessions.filter(|(&id, _)| self.outline_sent_to(outline, id)).map(|(_, s)| s.conn).collect()
    }
    fn outline_sent_to(&self, outline: &Outline, viewer: u32) -> bool {
        self.current_role(viewer).is_some_and(|r| matches!(r.role, Role::Spectator | Role::Overwatch))
            || self.outline_visible(outline, viewer)
    }

    /// OutlineEffectExtensions.TryAddOutlineEffect: the new OutlineId.
    pub(crate) fn add_outline(&mut self, srv: &mut Server, target: u32, outline: Outline) -> Option<i32> {
        if !self.movement.active(target) {
            return None;
        }
        let id = self.outlines.next;
        self.outlines.next = id.wrapping_add(1);
        let controller = self.outlines.controllers.entry(target).or_default();
        controller.all.push((id, outline));
        controller.active.entry(outline.priority).or_insert(id);
        let message = outline.message(target, id);
        for conn in self.outline_receivers(&outline, target) {
            srv.send_bytes(conn, message.as_slice(), RELIABLE);
        }
        Some(id)
    }

    /// OutlineEffectController.TryRemoveOutline.
    pub(crate) fn remove_outline(&mut self, srv: &mut Server, target: u32, id: i32) -> bool {
        let controller = self.outlines.controllers.get(&target);
        let Some(outline) = controller.and_then(|c| c.all.iter().find(|o| o.0 == id)).map(|o| o.1) else {
            return false;
        };
        let mut w = NetworkWriter::new();
        w.write_u16(const { message_id("Effects.Outlines.OutlineRemoveMessage") });
        w.write_u32(target);
        w.write_i32(id);
        for conn in self.outline_receivers(&outline, target) {
            srv.send_bytes(conn, w.as_slice(), RELIABLE);
        }
        let controller = self.outlines.controllers.get_mut(&target).unwrap();
        // The set removes whichever outline has that priority.
        let removed = controller.active.remove(&outline.priority).is_some();
        if removed {
            controller.all.retain(|o| o.0 != id);
        }
        removed
    }

    /// OutlineEffectController.ClearAllOutlines.
    pub(crate) fn clear_outlines(&mut self, srv: &mut Server, target: u32) {
        let Some(controller) = self.outlines.controllers.get(&target) else {
            return;
        };
        for id in controller.active.values().copied().collect::<Vec<_>>() {
            self.remove_outline(srv, target, id);
        }
        self.outlines.controllers.remove(&target);
    }

    /// The Enabled and Disabled hooks of the effects with an outline.
    pub(crate) fn effect_outline(&mut self, srv: &mut Server, target: u32, index: usize, enabled: bool) {
        let Some((_, outline)) = EFFECTS.iter().find(|e| e.0 == index) else {
            return;
        };
        if !self.current_role(target).is_some_and(|r| r.role.is_alive()) {
            return;
        }
        if enabled {
            if let Some(id) = self.add_outline(srv, target, *outline) {
                self.outlines.controllers.get_mut(&target).unwrap().effects.insert(index, id);
            }
            return;
        }
        let controller = self.outlines.controllers.get_mut(&target);
        if let Some(id) = controller.and_then(|c| c.effects.remove(&index)) {
            self.remove_outline(srv, target, id);
        }
    }

    /// AlphaWarheadController.TryAddWarheadOutline.
    pub(crate) fn add_warhead_outline(&mut self, srv: &mut Server, id: u32) {
        if self.current_role(id).is_some_and(|r| r.role.team() != Team::Scps) {
            self.add_outline(srv, id, WARHEAD);
        }
    }

    /// PlayerRoleManager.OnServerRoleSetFinalize: the new character model has
    /// no outlines and the player receives those of the others.
    pub(crate) fn outline_role_changed(&mut self, srv: &mut Server, id: u32) {
        self.outlines.controllers.remove(&id);
        let Some(conn) = self.sessions.get(&id).filter(|s| s.user.is_some() && !s.dummy).map(|s| s.conn) else {
            return;
        };
        for (&target, controller) in &self.outlines.controllers {
            for (outline_id, outline) in controller.active() {
                if self.outline_sent_to(outline, id) {
                    srv.send_bytes(conn, outline.message(target, outline_id).as_slice(), RELIABLE);
                }
            }
        }
    }

    /// Somebody may see an outline of this player.
    pub(crate) fn has_outlines(&self, target: u32) -> bool {
        self.outlines.controllers.get(&target).is_some_and(|c| c.active().next().is_some())
    }
    /// OutlineEffectExtensions.CanSeeAnyOutline.
    pub(crate) fn sees_outline(&self, viewer: u32, target: u32) -> bool {
        let controller = self.outlines.controllers.get(&target);
        controller.is_some_and(|c| c.active().any(|(_, outline)| self.outline_visible(outline, viewer)))
    }

    pub(crate) fn any_scp106(&self, except: Option<u32>) -> bool {
        let hubs = self.sessions.keys().filter(|&&id| Some(id) != except);
        hubs.filter_map(|&id| self.current_role(id)).any(|r| r.role == Role::Scp106)
    }

    /// Traumatized.OnServerRoleChanged: the last SCP-106 died.
    pub(crate) fn traumatized_role_changed(&mut self, id: u32) {
        if self.any_scp106(Some(id)) {
            return;
        }
        for hub in self.sessions.keys().copied().collect::<Vec<_>>() {
            self.server_set_effect(hub, TRAUMATIZED, 0);
        }
    }

    pub(crate) fn forget_outlines(&mut self, id: u32) {
        self.outlines.controllers.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Lobby;

    const ADD: &str = "Effects.Outlines.OutlineAddMessage";
    const REMOVE: &str = "Effects.Outlines.OutlineRemoveMessage";

    #[tokio::test]
    async fn hexed_players_glow_for_scp953_and_its_spectators() {
        let mut l = Lobby::new(4, Default::default()).await;
        l.world.spawn_host(&mut l.server);
        let [victim, fox, human, ghost] = l.players[..] else { unreachable!() };
        l.set_role(victim, Role::ClassD);
        l.set_role(fox, Role::Scp953);
        l.set_role(human, Role::Scientist);
        l.set_role(ghost, Role::Spectator);
        l.drain();
        l.world.server_set_effect(victim, HEXED, 1);
        l.world.update_item_effects(&mut l.server, 0.02);
        let sent = l.outgoing(fox, ADD);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0][2..], l.world.outlines.controllers[&victim].all[0].1.message(victim, 0).as_slice()[2..]);
        assert_eq!(l.outgoing(ghost, ADD).len(), 1);
        assert!(l.outgoing(human, ADD).is_empty() && l.outgoing(victim, ADD).is_empty());
        assert!(l.world.sees_outline(fox, victim) && !l.world.sees_outline(human, victim));
        assert!(!l.world.sees_outline(ghost, victim));
        l.world.deaths.spectating.insert(ghost, fox);
        assert!(l.world.sees_outline(ghost, victim));

        // A second effect of the same priority is sent but not tracked as active.
        l.world.server_set_effect(victim, CARDIAC_ARREST, 1);
        l.world.update_item_effects(&mut l.server, 0.02);
        assert_eq!(l.outgoing(ghost, ADD).len(), 1);
        assert_eq!(l.world.outlines.controllers[&victim].active.len(), 1);

        // A player becoming SCP-953 receives the outlines already active.
        l.set_role(human, Role::Scp953);
        assert_eq!(l.outgoing(human, ADD).len(), 1);
        l.drain();
        l.world.server_set_effect(victim, HEXED, 0);
        l.world.update_item_effects(&mut l.server, 0.02);
        assert_eq!(l.outgoing(fox, REMOVE).len(), 1);
        l.world.server_set_effect(victim, HEXED, 1);
        l.world.update_item_effects(&mut l.server, 0.02);
        l.set_role(victim, Role::ClassD);
        assert!(!l.world.outlines.controllers.contains_key(&victim));
    }

    #[tokio::test]
    async fn traumatized_ends_with_the_last_scp106() {
        let mut l = Lobby::new(2, Default::default()).await;
        l.world.spawn_host(&mut l.server);
        let [victim, larry] = l.players[..] else { unreachable!() };
        l.set_role(victim, Role::ClassD);
        l.world.server_set_effect(victim, TRAUMATIZED, 1);
        l.world.update_item_effects(&mut l.server, 0.02);
        assert_eq!(l.world.effect(victim, TRAUMATIZED), 0);
        l.set_role(larry, Role::Scp106);
        l.world.server_set_effect(victim, TRAUMATIZED, 1);
        l.world.update_item_effects(&mut l.server, 0.02);
        assert_eq!(l.world.effect(victim, TRAUMATIZED), 1);
        assert!(l.world.sees_outline(larry, victim));
        l.world.server_set_role(
            &mut l.server,
            larry,
            crate::roles::PlayerRoleManager {
                role: Role::Spectator,
                reason: crate::roles::RoleChangeReason::Died,
                ..Default::default()
            },
        );
        assert_eq!(l.world.effect(victim, TRAUMATIZED), 0);
    }
}
