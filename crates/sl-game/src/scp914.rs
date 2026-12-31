//! Scp914Controller, Scp914Upgrader and the Scp914.Processors recipes.
use crate::HashMap;
use crate::{
    inventory::{
        pickups::{Extra, Info},
        primary_ammo, template, ItemType,
    },
    layout::{doors::ObjectKey, geometry},
    roles::RoleTypeId,
    World,
};
use rapier3d::prelude::{Point, Vector};
use serde::Deserialize;
use sl_core::{Server, RELIABLE};
use sl_mirror::rpc::function_hash;
use sl_plugin::{
    api::{Item, Pickup, Player},
    types::KnobSetting,
};
use std::sync::OnceLock;

const PLAY_SOUND: &str = "System.Void Scp914.Scp914Controller::RpcPlaySound(System.Byte)";
/// Scp914InteractCode.
const CHANGE_MODE: u8 = 0;
const ACTIVATE: u8 = 1;
/// Scp914Sound.
const KNOB_CHANGE: u8 = 0;
const UPGRADING: u8 = 1;
/// Scp914KnobSetting.
const ROUGH: u8 = 0;
const COARSE: u8 = 1;
const ONE_TO_ONE: u8 = 2;
const FINE: u8 = 3;
const VERY_FINE: u8 = 4;
/// Scp914Mode flags.
const DROPPED: i32 = 1;
const INVENTORY: i32 = 2;
const HELD: i32 = 6;
/// Scp2176ItemProcessor.NumOfCoins and FlashlightChance.
const COINS: usize = 12;
const FLASHLIGHT_CHANCE: f32 = 0.2;
/// ItemCategory.Keycard.
const KEYCARD: u8 = 1;
/// RoomName.Lcz914.
const LCZ_914: u8 = 10;

/// Serialized Scp914Controller fields.
#[derive(Deserialize)]
pub(crate) struct Settings {
    intake: ([f32; 3], [f32; 4]),
    output: ([f32; 3], [f32; 4]),
    size: [f32; 3],
    pub doors: [u32; 2],
    cooldown: f32,
    duration: f32,
    close: f32,
    upgrade: f32,
    open: f32,
}


pub(crate) struct Controller {
    pub net: u32,
    pub component: usize,
    data: &'static Settings,
    doors: [ObjectKey; 2],
    points: Vec<(u8, [f32; 3])>,
    pub intake: Vector<f32>,
    pub output: Vector<f32>,
    /// IntakeChamberSize, used as half extents.
    extents: Vector<f32>,
    upgrading: bool,
    remaining: f32,
    upgraded: bool,
}

#[derive(Deserialize)]
struct FirearmOutput {
    #[serde(rename = "Chance")]
    chance: f32,
    #[serde(rename = "TargetItems")]
    items: Vec<i32>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Outputs {
    Items([Vec<i32>; 5]),
    Firearms([Vec<FirearmOutput>; 5]),
}
/// One Scp914ItemProcessor, extracted by tools/asset-dump/scp914.py.
#[derive(Deserialize)]
struct Processor {
    kind: String,
    outputs: Option<Outputs>,
    /// `_fireUpgradeTrigger`.
    #[serde(default)]
    trigger: bool,
    /// AmmoItem.UnitPrice and `_previousAmmo`, `_oneToOne`, `_nextAmmo`.
    price: Option<i32>,
    ammo: Option<[i32; 3]>,
}

fn processor(kind: ItemType) -> Option<&'static Processor> {
    static DATA: OnceLock<HashMap<i32, Processor>> = OnceLock::new();
    DATA.get_or_init(|| serde_json::from_str(include_str!("../../../data/scp914.json")).unwrap())
        .get(&(kind as i32))
}

/// AmmoItemProcessor.ExchangeAmmo: the exchanged amount and the change.
fn exchange_ammo(from: ItemType, to: ItemType, amount: i32) -> (i32, i32) {
    let price = |kind| processor(kind).and_then(|p| p.price);
    let (Some(from), Some(to)) = (price(from), price(to)) else {
        return (0, amount);
    };
    let (mut exchanged, mut change, mut paid) = (0, 0, 0);
    for _ in 0..amount {
        paid += from;
        change += 1;
        if paid % to == 0 {
            exchanged += paid / to;
            (change, paid) = (0, 0);
        }
    }
    (exchanged, change)
}

impl World {
    pub(crate) fn bind_scp914(
        &mut self,
        net: u32,
        component: usize,
        data: &'static Settings,
        doors: [ObjectKey; 2],
        colliders: &[(u8, [f32; 3])],
        room: rapier3d::prelude::Isometry<f32>,
    ) {
        let intake = room * geometry::pose(data.intake.0, data.intake.1);
        let output = room * geometry::pose(data.output.0, data.output.1);
        let size = intake.rotation * Vector::from(data.size) / 2.;
        self.scp914 = Some(Controller {
            net,
            component,
            data,
            doors,
            points: colliders
                .iter()
                .map(|&(id, p)| (id, (room * Point::from(p)).coords.into()))
                .collect(),
            intake: intake.translation.vector,
            output: output.translation.vector,
            extents: Vector::new(size.z.abs(), size.y.abs(), size.x.abs()),
            upgrading: false,
            remaining: 0.,
            upgraded: false,
        });
    }

    pub(crate) fn set_knob(&mut self, srv: &mut Server, knob: KnobSetting) {
        if let Some((net, component)) = self.scp914.as_ref().map(|c| (c.net, c.component)) {
            self.edit::<crate::state::Scp914Controller>(net, component, 1).knob = knob as u8;
            self.scp914_sound(srv, KNOB_CHANGE);
        }
    }
    /// Scp914Controller.Upgrade.
    pub(crate) fn activate_scp914(&mut self, srv: &mut Server, player: Option<u32>) {
        let (player, knob) = (player.map(Player), self.knob());
        let Some(asked) = ask!(self, srv, Scp914Activating { player, knob }) else { return };
        if asked.knob != knob {
            self.set_knob(srv, asked.knob);
        }
        let Some(c) = &mut self.scp914 else { return };
        c.remaining = c.data.duration;
        c.upgrading = true;
        c.upgraded = false;
        self.scp914_sound(srv, UPGRADING);
        tell!(self, srv, Scp914Activated { player, knob: asked.knob });
    }
    pub(crate) fn scp914_running(&self) -> bool {
        self.scp914.as_ref().is_some_and(|c| c.remaining > 0.)
    }
    pub(crate) fn knob(&self) -> KnobSetting {
        KnobSetting::from_index(self.knob_setting().into()).unwrap_or_default()
    }
    fn knob_setting(&self) -> u8 {
        self.scp914
            .as_ref()
            .and_then(|c| self.get::<crate::state::Scp914Controller>(c.net, c.component))
            .map_or(0, |c| c.knob)
    }

    fn scp914_sound(&self, srv: &mut Server, sound: u8) {
        if let Some(c) = &self.scp914 {
            srv.send_rpc(c.net, c.component as u8, function_hash(PLAY_SOUND), &[sound], RELIABLE, true);
        }
    }

    /// Scp914Controller.ServerInteract. False when the target is another interactable.
    pub(crate) fn interact_scp914(&mut self, srv: &mut Server, player: u32, target: u32, collider: u8) -> bool {
        let Some(c) = self.scp914.as_ref().filter(|c| c.net == target) else {
            return false;
        };
        // InteractableCollider.AllInstances keeps the last collider per id.
        let Some(&(_, point)) = c.points.iter().rev().find(|p| p.0 == collider) else {
            return true;
        };
        if !self.verify_facility_interaction(srv, player, point) {
            return true;
        }
        let c = self.scp914.as_mut().unwrap();
        if c.remaining > 0. {
            return true;
        }
        match collider {
            CHANGE_MODE => {
                let (player, old) = (Player(player), self.knob());
                let knob = KnobSetting::from_index(old as usize + 1).unwrap_or(KnobSetting::Rough);
                let asked = ask!(self, srv, Scp914KnobChanging { player, old, knob });
                if let Some(knob) = asked.map(|e| e.knob) {
                    if let Some(c) = &mut self.scp914 {
                        c.remaining = c.data.cooldown;
                    }
                    self.set_knob(srv, knob);
                    tell!(self, srv, Scp914KnobChanged { player, old, knob });
                }
            }
            ACTIVATE => self.activate_scp914(srv, Some(player)),
            _ => {}
        }
        true
    }

    /// Scp914Controller.UpdateServerside.
    pub(crate) fn update_scp914(&mut self, srv: &mut Server, dt: f32) {
        let Some(c) = &self.scp914 else {
            return;
        };
        if c.upgrading {
            let elapsed = c.data.duration - c.remaining;
            let doors = c.doors.map(|key| self.doors.find_object(&key));
            let open = doors[0].is_some_and(|i| self.doors.list[i].vars.target);
            if elapsed >= c.data.close && elapsed < c.data.open && open {
                self.set_scp914_doors(doors, false);
            } else if elapsed >= c.data.upgrade && !c.upgraded {
                self.scp914.as_mut().unwrap().upgraded = true;
                self.scp914_upgrade(srv);
            } else if elapsed >= c.data.open && !open {
                self.set_scp914_doors(doors, true);
            }
        }
        if let Some(c) = &mut self.scp914 {
            if c.remaining >= 0. {
                c.remaining -= dt;
                if c.remaining < 0. {
                    c.upgrading = false;
                }
            }
        }
    }

    fn set_scp914_doors(&mut self, doors: [Option<usize>; 2], open: bool) {
        for door in doors.into_iter().flatten() {
            self.door_set_target(door, open);
        }
    }

    /// Scp914Upgrader.Upgrade over Physics.OverlapBox at the intake.
    fn scp914_upgrade(&mut self, srv: &mut Server) {
        let Some((center, extents)) = self.scp914.as_ref().map(|c| (c.intake, c.extents)) else {
            return;
        };
        let mode = self.auth.config.scp914_mode;
        let setting = self.knob_setting();
        let gap = |p: Vector<f32>| (p - center).abs() - extents;
        let players: Vec<u32> = self
            .hub_ids()
            .into_iter()
            .filter(|&id| {
                let (Some((half, radius, offset)), Some(identity)) = (self.hub_body(id), srv.identity(id)) else {
                    return false;
                };
                // The capsule segment spans half - radius above and below the center.
                let mut d = gap(Vector::from(identity.position) - Vector::y() * offset);
                d.y -= half - radius;
                d.map(|v| v.max(0.)).norm() <= radius
            })
            .collect();
        let mut pickups: Vec<u32> = self
            .inventory
            .pickups
            .bodies
            .iter()
            .filter(|(_, b)| b.overlaps_intake(center, extents))
            .map(|(&net, _)| net)
            .collect();
        pickups.sort_unstable();
        for id in players {
            self.scp914_player(srv, id, mode, setting);
        }
        for net in pickups {
            if mode & DROPPED == DROPPED
                && self.pickup(net).is_some_and(|p| p.info.flags & Info::LOCKED == 0)
            {
                self.pickup_friendship(srv, net);
                self.upgrade_loose_pickup(srv, net, setting);
            }
        }
    }

    fn upgrade_loose_pickup(&mut self, srv: &mut Server, net: u32, setting: u8) {
        let Some(kind) = self.pickup(net).map(|p| p.info.kind) else { return };
        let knob = KnobSetting::from_index(setting.into()).unwrap_or_default();
        let at = self.inventory.pickups.bodies.get(&net).map_or(Vector::zeros(), |b| b.position);
        let out: [f32; 3] = (at + self.scp914_offset()).into();
        let asked = ask!(self, srv, Scp914ProcessingPickup { pickup: Pickup(net), kind, knob, position: out.into() });
        let Some(asked) = asked else { return };
        let results = self.upgrade_pickup(srv, net, asked.knob as u8);
        let moved = Vector::from(<[f32; 3]>::from(asked.position)) - Vector::from(out);
        if moved.norm_squared() > 0. && moved.iter().all(|v| v.is_finite()) {
            for &net in &results {
                let at = self.inventory.pickups.bodies.get(&net).map(|b| b.position + moved);
                if let Some(at) = at {
                    self.move_pickup(srv, net, at.into());
                }
            }
        }
        self.scp914_created(srv, &results);
        let pickups = results.into_iter().map(Pickup).collect();
        tell!(self, srv, Scp914ProcessedPickup { old: kind, pickups, knob: asked.knob });
    }

    fn scp914_offset(&self) -> Vector<f32> {
        self.scp914.as_ref().map_or(Vector::zeros(), |c| c.output - c.intake)
    }

    /// Scp914Upgrader.ProcessPlayer.
    fn scp914_player(&mut self, srv: &mut Server, id: u32, mode: i32, setting: u8) {
        let Some(position) = srv.identity(id).map(|i| i.position) else {
            return;
        };
        let Some(intake) = self.scp914.as_ref().map(|c| c.intake) else {
            return;
        };
        if self
            .layout
            .scene
            .obstructed(position, intake.into(), geometry::VISION)
        {
            return;
        }
        let (player, knob) = (Player(id), KnobSetting::from_index(setting.into()).unwrap_or_default());
        let out: [f32; 3] = (Vector::from(position) + self.scp914_offset()).into();
        let asked = ask!(self, srv, Scp914ProcessingPlayer { player, knob, position: out.into() });
        let Some(asked) = asked else { return };
        self.override_position(srv, id, asked.position.into());
        tell!(self, srv, Scp914ProcessedPlayer { player, knob });
        let setting = asked.knob as u8;
        if mode & INVENTORY != INVENTORY {
            return;
        }
        let held_only = mode & HELD == HELD;
        let held = self.held_serial(id);
        let serials: Vec<(u16, ItemType)> = self
            .inventory(id)
            .map(|inv| inv.items.iter().map(|(serial, item)| (serial, item.kind)).collect())
            .unwrap_or_default();
        for (serial, kind) in serials {
            if (!held_only || serial == held)
                && self.inventory(id).is_some_and(|inv| inv.items.get(serial).is_some())
            {
                self.upgrade_inventory_item(srv, id, serial, kind, setting);
            }
        }
        self.inventory.armor_dirty.push(id);
    }

    /// Scp914ItemProcessor.UpgradeInventoryItem.
    /// The source pickup is only visible here until it is replaced or returned;
    /// C# leaves it unspawned.
    fn upgrade_inventory_item(&mut self, srv: &mut Server, id: u32, serial: u16, kind: ItemType, setting: u8) {
        let Some(processor) = processor(kind) else {
            return;
        };
        self.friendship(srv, id, kind);
        match processor.kind.as_str() {
            "Ammo" => return,
            // UsableItemProcessor.UpgradeInventoryItem.
            "Usable" | "Scp244" if self.usable_in_use(id, serial) => return,
            _ => {}
        }
        let (player, knob) = (Player(id), KnobSetting::from_index(setting.into()).unwrap_or_default());
        let asked = ask!(self, srv, Scp914ProcessingItem { player, item: Item(serial.into()), kind, knob });
        let Some(knob) = asked.map(|e| e.knob) else { return };
        let setting = knob as u8;
        // AllowHolster turns false while the pin is pulled or a cancellation runs.
        self.throw_cancellation(srv, id, serial, kind);
        let Some(source) = self.server_drop_item(srv, id, serial) else {
            return;
        };
        let results = self.upgrade_pickup(srv, source, setting);
        if !results.contains(&source) {
            self.destroy_pickup(srv, source);
        }
        self.scp914_created(srv, &results);
        let first = results.first().and_then(|net| self.pickup(*net)).map(|p| p.info.serial);
        for net in results {
            self.return_upgraded(srv, id, net);
        }
        let item = first.filter(|s| self.inventory(id).is_some_and(|inv| inv.items.get(*s).is_some()));
        tell!(self, srv, Scp914ProcessedItem { player, item: item.map(|s| Item(s.into())), old: kind, knob });
    }

    /// SubcomponentBase.ServerProcessScp914Creation: MagazineModule fills disruptors.
    fn scp914_created(&mut self, srv: &mut Server, results: &[u32]) {
        for &net in results {
            let Some(info) = self.pickup(net).map(|p| p.info) else { continue };
            self.inventory.pickups.blacklisted.insert(info.serial);
            if info.kind == ItemType::ParticleDisruptor {
                self.fill_firearm(srv, info.serial, info.kind);
            }
        }
    }

    /// InventoryExtensions.ServerCreatePickup with a new serial.
    fn scp914_spawn(&mut self, srv: &mut Server, kind: ItemType, at: Vector<f32>, rotation: [f32; 4]) -> Option<u32> {
        let weight = template(kind)?.weight;
        let serial = self.inventory.next_serial();
        self.spawn_pickup(srv, Info { kind, serial, weight, flags: 0 }, at.into(), rotation, |_| {})
    }

    /// Scp914ItemProcessor.UpgradePickup: Scp914Result.ResultingPickups.
    fn upgrade_pickup(&mut self, srv: &mut Server, net: u32, setting: u8) -> Vec<u32> {
        let Some(info) = self.pickup(net).map(|p| p.info) else {
            return Vec::new();
        };
        let Some(body) = self.inventory.pickups.bodies.get(&net) else {
            return Vec::new();
        };
        let position = body.position + self.scp914_offset();
        let rotation = crate::inventory::pickups::components(&body.rotation);
        let Some(processor) = processor(info.kind) else {
            return Vec::new();
        };
        // Items spawned together replace the source.
        let replace: &[ItemType] = match (processor.kind.as_str(), setting) {
            ("Ammo", _) => return self.upgrade_ammo(srv, net, info, processor, position, setting),
            ("Firearm", _) => return self.upgrade_firearm(srv, net, info, processor, position, setting),
            ("Disruptor", ROUGH..=ONE_TO_ONE) => {
                let kind = [ItemType::Flashlight, ItemType::GunE11SR, ItemType::Jailbird][usize::from(setting)];
                self.destroy_pickup(srv, net);
                return self
                    .scp914_spawn(srv, kind, position, Self::pickup_rotation(kind))
                    .into_iter()
                    .collect();
            }
            ("Disruptor", _) => {
                self.fill_firearm(srv, info.serial, info.kind);
                self.move_pickup(srv, net, position.into());
                return vec![net];
            }
            ("Scp1344", ONE_TO_ONE) => &[ItemType::GrenadeFlash, ItemType::Adrenaline],
            ("Scp1344", VERY_FINE) => &[ItemType::Adrenaline, ItemType::Adrenaline, ItemType::SCP2176],
            ("Scp2176", ROUGH) => {
                self.immediately_shatter(srv, net);
                return Vec::new();
            }
            ("Scp2176", ONE_TO_ONE) => &[ItemType::Coin; COINS],
            ("Scp2176", VERY_FINE) => {
                if crate::unity_random::stream().value() < FLASHLIGHT_CHANCE {
                    return Vec::new();
                }
                &[ItemType::Flashlight]
            }
            ("Scp244", _) if self.scp244_model_destroyed(net) => return vec![net],
            // MicroHidItemProcessor changes the serial through the item template.
            ("MicroHid", COARSE | FINE | VERY_FINE) => {
                let broken = self.micro_broken(info.serial);
                match setting {
                    COARSE if broken => {
                        let energy = crate::unity_random::stream().value();
                        self.micro_set_energy(srv, 0, info.serial, energy);
                    }
                    COARSE => self.micro_set_broken(srv, 0, info.serial, true),
                    _ => {
                        if setting == VERY_FINE && broken {
                            self.micro_set_broken(srv, 0, info.serial, false);
                        }
                        self.micro_set_energy(srv, 0, info.serial, 1.);
                    }
                }
                self.move_pickup(srv, net, position.into());
                return vec![net];
            }
            _ => return self.upgrade_standard(srv, net, info, processor, position, setting),
        };
        let spawned = replace
            .iter()
            .filter_map(|&kind| self.scp914_spawn(srv, kind, position, rotation))
            .collect();
        self.destroy_pickup(srv, net);
        spawned
    }

    /// StandardItemProcessor.UpgradePickup.
    fn upgrade_standard(
        &mut self,
        srv: &mut Server,
        net: u32,
        info: Info,
        processor: &Processor,
        position: Vector<f32>,
        setting: u8,
    ) -> Vec<u32> {
        let Some(Outputs::Items(outputs)) = &processor.outputs else {
            return Vec::new();
        };
        let outputs = &outputs[usize::from(setting)];
        if outputs.is_empty() {
            return Vec::new();
        }
        let output = outputs[crate::unity_random::stream().index(outputs.len())];
        let vase = processor.kind == "Scp244";
        if output == -1 {
            if vase {
                self.scp244_ground(net);
            } else {
                self.destroy_pickup(srv, net);
            }
            return Vec::new();
        }
        let kind = ItemType::from_i32(output).filter(|&k| k != info.kind && template(k).is_some());
        let Some(kind) = kind else {
            self.move_pickup(srv, net, position.into());
            if processor.trigger {
                // IUpgradeTrigger.ServerOnUpgraded.
                match self.pickup(net).map(|p| p.extra) {
                    Some(Extra::Radio(..)) => {
                        if let Some(body) = self.inventory.pickups.bodies.get_mut(&net) {
                            body.radio_battery = 100.;
                        }
                    }
                    Some(Extra::Jailbird(_)) => self.jailbird_upgraded(net, setting == COARSE),
                    _ => {}
                }
            }
            return vec![net];
        };
        let spawned = self.scp914_spawn(srv, kind, position, Self::pickup_rotation(kind));
        if vase {
            self.scp244_replaced(srv, net);
        } else {
            self.destroy_pickup(srv, net);
        }
        spawned.into_iter().collect()
    }

    /// AmmoItemProcessor.CreateAmmoPickup.
    fn create_ammo_pickup(&mut self, srv: &mut Server, kind: ItemType, bullets: i32, at: Vector<f32>) -> Option<u32> {
        if bullets <= 0 {
            return None;
        }
        let net = self.scp914_spawn(srv, kind, at, Self::pickup_rotation(kind))?;
        self.set_pickup_extra(net, Extra::Ammo(bullets as u16));
        Some(net)
    }

    /// AmmoItemProcessor.UpgradePickup.
    fn upgrade_ammo(
        &mut self,
        srv: &mut Server,
        net: u32,
        info: Info,
        processor: &Processor,
        position: Vector<f32>,
        setting: u8,
    ) -> Vec<u32> {
        let (Some([previous, same, next]), Some(Extra::Ammo(saved))) = (processor.ammo, self.pickup(net).map(|p| p.extra)) else {
            return Vec::new();
        };
        let Some(target) = ItemType::from_i32(match setting {
            ROUGH | COARSE => previous,
            ONE_TO_ONE => same,
            _ => next,
        }) else {
            return Vec::new();
        };
        self.move_pickup(srv, net, position.into());
        let (exchanged, change) = exchange_ammo(info.kind, target, i32::from(saved));
        if change == 0 {
            self.destroy_pickup(srv, net);
        } else {
            self.set_pickup_extra(net, Extra::Ammo(change as u16));
        }
        self.create_ammo_pickup(srv, target, exchanged, position).into_iter().collect()
    }

    /// FirearmItemProcessor.UpgradePickup.
    fn upgrade_firearm(
        &mut self,
        srv: &mut Server,
        net: u32,
        info: Info,
        processor: &Processor,
        position: Vector<f32>,
        setting: u8,
    ) -> Vec<u32> {
        let own = [info.kind as i32];
        // FirearmItemProcessor.GetItems.
        let outputs: &[i32] = match &processor.outputs {
            Some(Outputs::Firearms(all)) if !all[usize::from(setting)].is_empty() => {
                let roll = crate::unity_random::stream().value();
                let mut sum = 0.;
                all[usize::from(setting)]
                    .iter()
                    .find(|o| {
                        sum += o.chance;
                        sum >= roll
                    })
                    .map_or(&[-1], |o| &o.items)
            }
            _ => &own,
        };
        let rotation = self
            .inventory
            .pickups
            .bodies
            .get(&net)
            .map_or([0., 0., 0., 1.], |b| crate::inventory::pickups::components(&b.rotation));
        let mut results = Vec::new();
        let mut destroyed = false;
        for &output in outputs {
            if output == -1 {
                destroyed = true;
                continue;
            }
            let Some(kind) = ItemType::from_i32(output).filter(|&k| template(k).is_some()) else {
                self.move_pickup(srv, net, position.into());
                results.push(net);
                continue;
            };
            if kind == info.kind {
                self.randomize_firearm(srv, info.serial, kind);
                self.move_pickup(srv, net, position.into());
                results.push(net);
                continue;
            }
            // HandleOldFirearm runs for every output.
            if let Some((old, stored)) = self.stored_ammo(info.serial, info.kind) {
                if let Some(new) = primary_ammo(kind) {
                    let (exchanged, change) = exchange_ammo(old, new, stored);
                    results.extend(self.create_ammo_pickup(srv, old, change, position));
                    results.extend(self.create_ammo_pickup(srv, new, exchanged, position));
                } else {
                    results.extend(self.create_ammo_pickup(srv, old, stored, position));
                }
            }
            results.extend(self.scp914_spawn(srv, kind, position, rotation));
            destroyed = true;
        }
        // Object.Destroy takes effect after the loop.
        if destroyed {
            self.destroy_pickup(srv, net);
            results.retain(|&r| r != net);
        }
        results
    }

    /// Scp914UpgradeHandler: a scientist upgrades a keycard near a Class-D.
    fn friendship(&mut self, srv: &mut Server, id: u32, kind: ItemType) {
        if template(kind).is_none_or(|t| t.category != KEYCARD)
            || self.current_role(id).is_none_or(|r| r.role != RoleTypeId::Scientist)
        {
            return;
        }
        let room = self.layout.room_position(LCZ_914);
        let class_d = self.hub_ids().into_iter().any(|h| {
            self.current_role(h).is_some_and(|r| r.role == RoleTypeId::ClassD)
                && srv
                    .identity(h)
                    .and_then(|i| self.layout.room_at(i.position))
                    .is_some_and(|i| Some(self.layout.room_info(i).1) == room)
        });
        if class_d {
            self.achieve(srv, id, crate::achievements::Name::Friendship);
        }
    }
    fn pickup_friendship(&mut self, srv: &mut Server, net: u32) {
        let owner = self.inventory.pickups.bodies.get(&net).and_then(|b| b.previous_owner);
        if let (Some(owner), Some(kind)) = (owner, self.pickup(net).map(|p| p.info.kind)) {
            self.friendship(srv, owner, kind);
        }
    }
}

#[cfg(test)]
mod tests;
