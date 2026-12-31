//! Modules and attachments that mostly inform clients: ImpactEffectsModule,
//! ClutterDroppingModule, AnimatorSpectatorSyncModule, FlashlightAttachment,
//! ReflexSightAttachment and A7BurnEffectModule.
use super::{animator::Animator, definition, holds, Condition, Ctx, Gun, ImpactSettings, World, FLASHLIGHT, REFLEX};
use crate::{
    blockers::blocked::ITEM_USAGE,
    inventory::{effects::index::BURNED, ItemType},
    movement::ballistics::Impact,
    roles::RoleTypeId as Role,
};
use rapier3d::prelude::Vector;
use serde::Deserialize;
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, NetworkWriter, WireWrite};

pub(super) const SPECTATOR: &str = "AnimatorSpectatorSyncModule";
const IMPACT: &str = "ImpactEffectsModule";
/// AnimatorSpectatorSyncModule.MaxUpdatesPerFrame.
const SNAPSHOTS: usize = 3;

const RESERVE_AMMO: &str = "InventorySystem.Items.Firearms.Ammo.ReserveAmmoSync+ReserveAmmoMessage";

/// ReserveAmmoSync.ReserveAmmoMessage.
fn reserve_message(owner: i32, ammo: ItemType, amount: u16) -> NetworkWriter {
    let mut w = NetworkWriter::new();
    w.write_u16(const { message_id(RESERVE_AMMO) });
    w.write_i8(ammo as i8);
    w.write_u8(amount.min(255) as u8);
    crate::state::PlayerId(owner).write_to(&mut w).unwrap();
    w
}

/// ImpactEffectsModule: BaseSettings and AttachmentOverrides.
#[derive(Deserialize)]
pub(super) struct Impacts {
    base: ImpactSettings,
    overrides: Vec<(u8, ImpactSettings)>,
}

/// A ClutterDroppingModule and its SyncId.
#[derive(Deserialize)]
pub(super) struct Clutter {
    module: u8,
    /// DroppedClutter that only drops from an empty magazine.
    empty_only: bool,
    overrides: Vec<ClutterOverride>,
}
/// ClutterDroppingModule.TemplateConditionalOverride.
#[derive(Deserialize)]
struct ClutterOverride {
    any: bool,
    empty_only: bool,
    attachments: Vec<Condition>,
    other: Vec<u8>,
}
impl ClutterOverride {
    /// ConditionalEvaluator.Evaluate on a server instance.
    fn evaluate(&self, code: u32, ready: bool) -> bool {
        let attachments = self.attachments.iter().map(|&c| holds(code, c));
        // OtherCondition.Equipped; an item instance is never a pickup,
        // a thirdperson model or, on the server, a viewmodel.
        let mut conditions = attachments.chain(self.other.iter().map(|&o| o == 0 && ready));
        if self.attachments.is_empty() && self.other.is_empty() {
            true
        } else if self.any {
            conditions.any(|c| c)
        } else {
            conditions.all(|c| c)
        }
    }
}

/// ImpactEffectsModule with the first enabled override.
pub(super) fn impact(gun: &Gun) -> Option<Impact> {
    let def = definition(gun.kind)?;
    let impacts = def.impact.as_ref()?;
    let found = impacts.overrides.iter().position(|(a, _)| gun.code & (1 << a) != 0);
    Some(Impact {
        serial: gun.serial,
        kind: gun.kind,
        module: def.index(IMPACT)?,
        override_id: found.map(|i| i as u8),
        settings: found.map_or(&impacts.base, |i| &impacts.overrides[i].1),
    })
}

impl World {
    /// FlashlightAttachment, NightVisionScopeAttachment and DisruptorAdsModule.
    pub(in crate::inventory) fn firearm_emits_light(&self, serial: u16) -> bool {
        const ADS_THRESHOLD: f32 = 0.6;
        let guns = &self.inventory.guns;
        let Some((gun, def)) = guns.by_serial.get(&serial).and_then(|g| Some((g, definition(g.kind)?))) else {
            return false;
        };
        let enabled = |name| def.attachments_of(name).any(|(a, _)| gun.code & (1 << a) != 0);
        let aiming = || guns.active.get(&serial).is_some_and(|e| e.ads_amount() > ADS_THRESHOLD);
        enabled(FLASHLIGHT) && !gun.dark
            || (gun.kind == super::ItemType::ParticleDisruptor || enabled("NightVisionScopeAttachment")) && aiming()
    }
}

impl Ctx<'_> {
    pub(super) fn impact(&self) -> Option<Impact> {
        impact(&self.gun())
    }

    /// ClutterDroppingModule.ServerDropClutter.
    pub(super) fn drop_clutter(&mut self, index: usize, ready: bool) {
        let Some(clutter) = self.def.clutter.get(index) else {
            return;
        };
        let gun = self.gun();
        let found = clutter.overrides.iter().find(|o| o.evaluate(gun.code, ready));
        if found.map_or(clutter.empty_only, |o| o.empty_only) && gun.stored() > 0 {
            return;
        }
        let mut w = NetworkWriter::new();
        if let Some(position) = self.srv.identity(self.id).map(|i| i.position).filter(|_| self.world.movement.active(self.id)) {
            crate::movement::write_hub(self.world, &mut w, Some(self.id));
            self.world.layout.relative(position, 0.).unwrap_or_default().write_position(&mut w);
        }
        self.send_index_if(clutter.module, w.as_slice(), |_, _| true);
    }

    /// FlashlightAttachment.ServerSendStatus.
    pub(super) fn send_light(&mut self, index: u8, on: bool) {
        self.edit().dark = !on;
        self.send_index_if(index, &[u8::from(!on)], |_, _| true);
    }
    /// FlashlightAttachment.ServerProcessCmd.
    pub(super) fn toggle_light(&mut self, index: u8) {
        const COOLDOWN: f64 = 0.5;
        let now = self.srv.local_time();
        let attachment = self.def.attachments_of(FLASHLIGHT).find(|a| a.1 == index).map(|a| a.0);
        let enabled = attachment.is_some_and(|a| self.gun().code & (1 << a) != 0);
        if enabled && !self.blocked(ITEM_USAGE) && now >= self.instance().light {
            let (player, item, _) = self.handles();
            let enabled = self.gun().dark;
            let Some(asked) = ask!(self.world, self.srv, PlayerTogglingWeaponLight { player, item, enabled }) else {
                return;
            };
            self.instance().light = now + COOLDOWN;
            self.send_light(index, asked.enabled);
            tell!(self.world, self.srv, PlayerToggledWeaponLight { player, item, enabled: asked.enabled });
        }
    }

    /// ReflexSightAttachment.ServerSendData: a client keeps the values of a
    /// serial, so the owner only needs them once.
    fn send_reflex(&mut self, index: u8, value: u16, spectators: bool) {
        let owner = self.id;
        self.send_index_if(index, &value.to_le_bytes(), |world, id| {
            !spectators && id == owner || world.deaths.spectating.get(&id) == Some(&owner)
        });
    }
    /// ReflexSightAttachment.ServerProcessCmd.
    pub(super) fn reflex_command(&mut self, index: u8, data: &[u8]) {
        let &[change, lo, hi] = data else {
            return;
        };
        let attachment = self.def.attachments_of(REFLEX).find(|a| a.1 == index).unwrap().0;
        let change = change != 0;
        if change {
            if !self.world.any_workstation_nearby(self.srv, self.id) {
                return;
            }
        } else {
            let instance = self.instance();
            if !instance.personal || instance.prefs & (1 << attachment) != 0 {
                return;
            }
            instance.prefs |= 1 << attachment;
        }
        let value = u16::from_le_bytes([lo, hi]);
        self.world.inventory.guns.reflex.insert((self.serial, attachment), value);
        self.send_reflex(index, value, change);
    }
    fn reflex(&self, index: u8) -> (u8, Option<u16>) {
        let attachment = self.def.attachments_of(REFLEX).find(|a| a.1 == index).unwrap().0;
        (attachment, self.world.inventory.guns.reflex.get(&(self.serial, attachment)).copied())
    }
    /// ReflexSightAttachment.OnAdded: the owner of a found firearm learns its values.
    pub(super) fn reflex_added(&mut self, index: u8) {
        if !self.instance().personal {
            let value = self.reflex(index).1.unwrap_or(0);
            self.send_reflex(index, value, false);
        }
    }
    /// ReflexSightAttachment.OnEquipped.
    pub(super) fn reflex_equipped(&mut self, index: u8) {
        if let (attachment, Some(value)) = self.reflex(index) {
            if self.gun().code & (1 << attachment) != 0 {
                self.send_reflex(index, value, true);
            }
        }
    }

    /// AnimatorSpectatorSyncModule.OnEquipped.
    pub(super) fn spectator_equipped(&mut self, anim: &Animator) {
        if !self.world.inventory.guns.spectator_queue.contains(&self.serial) {
            self.send_snapshot(anim);
            self.world.inventory.guns.spectator_queue.push_back(self.serial);
        }
    }
    fn send_snapshot(&mut self, anim: &Animator) {
        let bytes = snapshot(anim);
        self.send_if(SPECTATOR, &bytes, |world, id| {
            world.current_role(id).is_some_and(|r| matches!(r.role, Role::Spectator | Role::Overwatch))
        });
    }

    /// A7BurnEffectModule.OnFired.
    pub(super) fn burn(&mut self) {
        let Some([max, per_shot, offset, radius]) = self.def.burn else {
            return;
        };
        let (Some(position), Some((_, rotation)), Some(role)) = (
            self.srv.identity(self.id).map(|i| Vector::from(i.position)),
            self.world.camera_pose(self.srv, self.id),
            self.world.current_role(self.id).map(|r| r.role),
        ) else {
            return;
        };
        let center = position + rotation * Vector::z() * offset;
        for hub in self.world.hub_ids() {
            let near = self.srv.identity(hub).is_some_and(|i| (center - Vector::from(i.position)).norm_squared() <= radius * radius);
            let target = self.world.current_role(hub).map(|r| r.role);
            if hub == self.id
                || !near
                || !self.world.movement.active(hub)
                || !target.is_some_and(|t| self.world.role_damageable(role, t))
            {
                continue;
            }
            let left = self.world.get::<crate::state::PlayerEffectsController>(hub, 2).map_or(0., |e| e.time_left(BURNED));
            let duration = per_shot.min(max - left);
            if duration > 0. {
                self.world.enable_effect(hub, BURNED, duration);
            }
        }
    }
}

fn snapshot(anim: &Animator) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (hash, time) in anim.snapshot() {
        bytes.extend(hash.to_le_bytes());
        bytes.push(time);
    }
    bytes
}

impl World {
    /// AnimatorSpectatorSyncModule.UpdateInstances.
    pub(super) fn update_spectator_queue(&mut self, srv: &mut Server) {
        for _ in 0..SNAPSHOTS.min(self.inventory.guns.spectator_queue.len()) {
            let serial = self.inventory.guns.spectator_queue.pop_front().unwrap();
            // An unequipped firearm leaves the queue.
            let Some(state) = self.inventory.guns.active.remove(&serial) else {
                continue;
            };
            let owner = self.inventory.guns.instances.get(&serial).map_or(0, |i| i.owner);
            if let Some(mut c) = self.firearm_ctx(srv, owner, serial) {
                c.send_snapshot(&state.anim);
            }
            self.inventory.guns.active.insert(serial, state);
            self.inventory.guns.spectator_queue.push_back(serial);
        }
    }

    /// ReserveAmmoSync.TryUnpack of every owned firearm: owner, ammo and amount.
    fn reserve_ammo(&self) -> Vec<(i32, ItemType, u16)> {
        let guns = &self.inventory.guns;
        let mut owned: Vec<_> = guns.instances.iter().map(|(&serial, i)| (serial, i.owner)).collect();
        owned.sort_unstable();
        let unpack = |(serial, owner)| {
            let ammo = super::primary_ammo(guns.by_serial.get(&serial)?.kind)?;
            let reserve = &self.inventory(owner)?.ammo;
            Some((self.player_id(owner)?, ammo, reserve.iter().find(|a| a.0 == ammo).map_or(0, |a| a.1)))
        };
        owned.into_iter().filter_map(unpack).collect()
    }

    /// ReserveAmmoSync's ReferenceHub.OnPlayerRemoved.
    pub(crate) fn reserve_ammo_left(&mut self, id: u32) {
        if let Some(player) = self.player_id(id) {
            self.inventory.guns.reserves.remove(&player);
        }
    }

    /// ReserveAmmoSync.UpdateDelta.
    pub(super) fn update_reserve_ammo(&mut self, srv: &mut Server) {
        if self.inventory.guns.instances.is_empty() {
            return;
        }
        for (owner, ammo, amount) in self.reserve_ammo() {
            if self.inventory.guns.reserves.insert(owner, (ammo, amount)) == Some((ammo, amount)) {
                continue;
            }
            let message = reserve_message(owner, ammo, amount);
            for (&id, session) in &self.sessions {
                if self.current_role(id).is_some_and(|r| matches!(r.role, Role::Spectator | Role::Overwatch)) {
                    srv.send_bytes(session.conn, message.as_slice(), RELIABLE);
                }
            }
        }
    }

    /// OnServerRoleSet of AnimatorSpectatorSyncModule and OnRoleChanged of
    /// ReflexSightAttachment for a hub that starts to spectate.
    pub(crate) fn firearms_role_set(&mut self, srv: &mut Server, id: u32, role: Role) {
        let Some(conn) = self.sessions.get(&id).map(|s| s.conn).filter(|_| !role.is_alive()) else {
            return;
        };
        for (owner, ammo, amount) in self.reserve_ammo() {
            srv.send_bytes(conn, reserve_message(owner, ammo, amount).as_slice(), RELIABLE);
        }
        let guns = &self.inventory.guns;
        let mut messages = Vec::new();
        let mut serials: Vec<_> = guns.instances.keys().copied().collect();
        serials.sort_unstable();
        for serial in serials {
            let gun = &guns.by_serial[&serial];
            let def = definition(gun.kind).unwrap();
            if let (Some(state), Some(index)) = (guns.active.get(&serial), def.index(SPECTATOR)) {
                messages.push(super::autosync(serial, gun.kind, index, &snapshot(&state.anim)));
            }
            if matches!(role, Role::Spectator | Role::Overwatch) {
                for (attachment, sync) in def.attachments_of(REFLEX) {
                    if let Some(value) = guns.reflex.get(&(serial, attachment)).filter(|_| gun.code & (1 << attachment) != 0) {
                        messages.push(super::autosync(serial, gun.kind, sync, &value.to_le_bytes()));
                    }
                }
            }
        }
        for m in messages {
            srv.send_bytes(conn, m.as_slice(), RELIABLE);
        }
    }
}
