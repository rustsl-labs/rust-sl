//! SearchCoordinator, SearchSessionPipe, the SearchRequest/SearchSession/
//! SearchInvalidation messages and the pickup search completors.
use crate::HashMap;
use super::{
    pickups::{Extra, Info},
    template, AddReason, World, CATEGORY_AMMO, CATEGORY_ARMOR, MAX_SLOTS,
};
use crate::hints::Hint;
use sl_core::{Server, RELIABLE};
use sl_mirror::{message_id, NetworkWriter};
use sl_plugin::api::{self, Pickup, Player, Toy};

pub const SESSION: &str = "InventorySystem.Searching.SearchSession";
pub const INVALIDATION: &str = "InventorySystem.Searching.SearchInvalidation";
/// SearchCoordinator component index on the player prefab.
const COORDINATOR: usize = 20;
/// SearchCoordinator._serverRayDistanceThreshold.
const RAY_THRESHOLD: f32 = 1.2;
/// SearchCoordinator._serverDelayThreshold.
const DELAY_THRESHOLD: f64 = 1.399999976158142;
/// The ping in milliseconds that a search makes up for at most.
const MOST_PING: i32 = 250;
/// ItemPickupBase.MinimalPickupTime and WeightToTime.
const MINIMAL_TIME: f32 = 0.245;
const WEIGHT_TO_TIME: f32 = 0.175;

/// SearchSession: the target pickup's net id (0 for null) and its times.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Session {
    pub target: u32,
    pub initial: f64,
    pub finish: f64,
}
impl Session {
    fn write(&self, w: &mut NetworkWriter) {
        w.write_u32(self.target);
        w.write_f64(self.initial);
        w.write_f64(self.finish);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Request {
    pub id: u8,
    pub body: Session,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Status {
    #[default]
    Idle,
    Requested,
    Promised,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Completor {
    Item,
    Ammo,
    Armor,
    /// Scp330SearchCompletor.
    Scp330,
    /// Scp244SearchCompletor.
    Scp244,
    /// InvisibleInteractableToy.InteractableToySearchCompletor.
    Toy,
}

/// Security.RateLimit for the "playerInteract" limit.
#[derive(Default)]
struct RateLimit {
    usages: u32,
    time: f32,
}
impl RateLimit {
    fn can_execute(&mut self, now: f32, allowed: u32, window: u32) -> bool {
        // The threshold is stored as an int and negative ones never limit.
        if allowed > i32::MAX as u32 {
            return true;
        }
        if now - self.time > window as f32 {
            self.usages = 1;
            self.time = now;
            return true;
        }
        if self.usages >= allowed {
            return false;
        }
        self.usages += 1;
        true
    }
}

#[derive(Default)]
struct Pipe {
    status: Status,
    request: Request,
    session: Session,
    completor: Option<(Completor, u32, f32)>,
    limit: RateLimit,
}

#[derive(Default)]
pub(crate) struct Searches {
    pipes: HashMap<u32, Pipe>,
}

/// ItemPickupBase.GetPickupSearchCompletor.
fn completor(kind: super::ItemType) -> Completor {
    match template(kind).map_or(0, |t| t.category) {
        CATEGORY_AMMO => Completor::Ammo,
        CATEGORY_ARMOR => Completor::Armor,
        _ if kind == super::ItemType::SCP330 => Completor::Scp330,
        _ if matches!(kind, super::ItemType::SCP244a | super::ItemType::SCP244b) => Completor::Scp244,
        _ => Completor::Item,
    }
}

impl World {
    fn search_message(&self, srv: &mut Server, id: u32, name: &str, body: impl FnOnce(&mut NetworkWriter)) {
        if let Some(session) = self.sessions.get(&id) {
            let mut w = NetworkWriter::with_capacity(24);
            w.write_u16(message_id(name));
            body(&mut w);
            srv.send_bytes(session.conn, w.as_slice(), RELIABLE);
        }
    }

    /// ISearchable.ServerHandleAbort.
    fn handle_abort(&mut self, srv: &mut Server, id: u32, net: u32) {
        if self.searchable_toy(net).is_some() {
            self.toy_event(srv, id, net, "OnSearchAborted");
            tell!(self, srv, PlayerAbortedToy { player: Player(id), toy: Toy(net) });
        }
        self.release_pickup(net);
    }

    /// ItemPickupBase.ServerHandleAbort.
    fn release_pickup(&mut self, net: u32) {
        if let Some(info) = self.pickup(net).map(|p| p.info) {
            self.set_pickup_info(net, Info { flags: info.flags & !Info::IN_USE, ..info });
        }
    }

    /// SearchSessionPipe.Invalidate.
    fn invalidate_search(&mut self, srv: &mut Server, id: u32) {
        let pipe = self.inventory.searches.pipes.entry(id).or_default();
        let (target, request) = (pipe.request.body.target, pipe.request.id);
        pipe.status = Status::Idle;
        self.handle_abort(srv, id, target);
        self.search_message(srv, id, INVALIDATION, |w| w.write_u8(request));
    }

    /// ItemPickupBase.SearchTimeForPlayer.
    fn search_time(&self, id: u32, net: u32) -> f32 {
        // InvisibleInteractableToy.SearchTimeForPlayer.
        if let Some((duration, _)) = self.searchable_toy(net) {
            return duration;
        }
        let mut time = MINIMAL_TIME + WEIGHT_TO_TIME * self.pickup(net).map_or(0., |p| p.info.weight);
        // ISearchTimeModifier effects in controller order; no item implements it.
        if self.effect(id, super::effects::index::SCP1853) != 0 {
            time /= 1.5;
        }
        self.hypothermia_search_time(id, time) + self.scp244_search_time(net)
    }

    fn max_search_distance(&self, id: u32) -> f32 {
        let ray = self
            .get::<crate::state::SearchCoordinator>(id, COORDINATOR)
            .map_or(3., |s| s.distance);
        ray * ray * RAY_THRESHOLD
    }

    /// PickupSearchCompletor.ValidateAny and the completor overrides.
    fn search_valid(&self, srv: &mut Server, id: u32, completor: Completor, net: u32, max: f32) -> bool {
        if completor != Completor::Toy && !self.search_allowed(id, net) {
            return false;
        }
        if let Some(hint) = self.search_overload(id, completor, net) {
            self.show_hint(srv, id, hint);
            return false;
        }
        if completor == Completor::Scp244 && self.scp244_model_destroyed(net) {
            return false;
        }
        // FirearmSearchCompletor.ValidateAny.
        if self.disruptor_locked(net) {
            return false;
        }
        self.search_near(srv, id, net, max)
    }
    /// PickupSearchCompletor.ValidateDistance.
    fn search_near(&self, srv: &Server, id: u32, net: u32, max: f32) -> bool {
        let distance = match (srv.identity(net), srv.identity(id)) {
            (Some(p), Some(h)) => {
                let d: [f32; 3] = std::array::from_fn(|i| p.position[i] - h.position[i]);
                d[0] * d[0] + d[1] * d[1] + d[2] * d[2]
            }
            _ => f32::INFINITY,
        };
        distance <= max && self.current_role(id).is_some_and(|r| r.role.is_alive())
    }

    /// PickupSearchCompletor.ValidateAny.
    fn search_allowed(&self, id: u32, net: u32) -> bool {
        let Some(pickup) = self.pickup(net) else {
            return false;
        };
        if self.is_disarmed(id) || self.has_block(id, crate::blockers::blocked::GRAB_ITEMS) || pickup.info.flags & Info::LOCKED != 0 {
            return false;
        }
        // Scp3114Inventory only permits grabbing items while disguised.
        self.current_role(id).is_some_and(|r| {
            r.role.is_human()
                // Scp953Role.CanPickupItem.
                || (r.role == crate::roles::RoleTypeId::Scp953
                    && r.disguise.is_some_and(|d| d.is_human())
                    && crate::movement::scp953::fox_item(pickup.info.kind))
                || (r.role == crate::roles::RoleTypeId::Scp3114
                    && r.disguise.is_some()
                    && !matches!(
                        pickup.info.kind,
                        super::ItemType::KeycardO5 | super::ItemType::KeycardFacilityManager
                    )
                    && template(pickup.info.kind).is_some_and(|t| !matches!(t.category, 6 | 7)))
        })
    }

    /// ItemSearchCompletor.CategoryCount.
    fn category_count(&self, id: u32, category: u8) -> usize {
        // Scp330Bag is the only item outside of the category limits.
        self.inventory(id).map_or(0, |inv| {
            let counted = |i: &super::Stored| {
                i.kind != super::ItemType::SCP330 && template(i.kind).is_some_and(|t| t.category == category)
            };
            inv.items.iter().filter(|(_, i)| counted(i)).count()
        })
    }

    /// The limits in the ValidateAny overrides and the hint each one shows.
    fn search_overload(&self, id: u32, completor: Completor, net: u32) -> Option<Hint> {
        let kind = self.pickup(net)?.info.kind;
        let inv = self.inventory(id)?;
        let full = inv.items.len() >= MAX_SLOTS;
        let slots = Hint::ItemsFull(MAX_SLOTS as u8);
        match completor {
            Completor::Item | Completor::Scp244 => {
                if full {
                    return Some(slots);
                }
                let category = template(kind).map_or(0, |t| t.category);
                let max = self.category_limit(id, category).unsigned_abs();
                (category != 0 && self.category_count(id, category) >= usize::from(max))
                    .then_some(Hint::CategoryFull(category, max))
            }
            Completor::Ammo => {
                let max = self.ammo_limit(id, kind);
                (inv.cur_ammo(kind) >= max).then_some(Hint::AmmoFull(kind, max))
            }
            Completor::Armor => (full && self.armor_serial(id).is_none()).then_some(slots),
            Completor::Scp330 => self.candy_overload(id),
            Completor::Toy => None,
        }
    }

    /// ItemSearchCompletor.CheckCategoryLimitHint.
    fn category_limit_hint(&self, srv: &mut Server, id: u32, kind: super::ItemType) {
        let category = template(kind).map_or(0, |t| t.category);
        let limit = self.category_limit(id, category);
        if category != 0 && limit >= 0 && self.category_count(id, category) >= limit as usize {
            self.show_hint(srv, id, Hint::CategoryFilled(category, limit as u8));
        }
    }

    fn armor_serial(&self, id: u32) -> Option<u16> {
        self.inventory(id)?
            .items
            .iter()
            .find(|(_, i)| template(i.kind).is_some_and(|t| t.armor.is_some()))
            .map(|(s, _)| s)
    }

    /// SearchSessionPipe.ReceiveRequest, HandleRequest and
    /// SearchCoordinator.ReceiveRequestUnsafe.
    pub(crate) fn receive_search(&mut self, srv: &mut Server, id: u32, request: Request) {
        let net = request.body.target;
        let now = self.uptime;
        let config = &self.auth.config;
        let (allowed, window) = (config.ratelimit_player_interact_threshold, config.ratelimit_player_interact_window);
        let pipe = self.inventory.searches.pipes.entry(id).or_default();
        // This comes before anything happens to the pickup.
        if !pipe.limit.can_execute(now, allowed, window) {
            if config.ratelimit_kick {
                if let Some(s) = self.sessions.get(&id) {
                    srv.kick(s.conn, "Reason: Exceeding rate limit.");
                }
            }
            return;
        }
        let toy = self.searchable_toy(net);
        // Neither the pickup nor the plugins notice somebody who is too far away.
        let max = self.max_search_distance(id);
        if (toy.is_some() || self.pickup(net).is_some()) && !self.search_near(srv, id, net, max) {
            // The game refuses this one by its number, and forgets the one before.
            if self.inventory.searches.pipes.get(&id).is_some_and(|p| p.status != Status::Idle) {
                self.invalidate_search(srv, id);
            }
            self.search_message(srv, id, INVALIDATION, |w| w.write_u8(request.id));
            return;
        }
        let completor = match (toy, self.pickup(net).map(|p| p.info)) {
            // InvisibleInteractableToy.ServerValidateRequest.
            (Some((duration, locked)), _) => {
                if locked
                    || duration.is_nan()
                    || duration <= 0.
                    || !allowed!(self, srv, PlayerInteractingToy { player: Player(id), toy: Toy(net) })
                {
                    self.invalidate_search(srv, id);
                    return;
                }
                Completor::Toy
            }
            (None, None) => {
                self.invalidate_search(srv, id);
                self.game_console(srv, id, "Search request rejected - target is null.", "red");
                return;
            }
            (None, Some(info)) if info.flags & Info::LOCKED != 0 => {
                self.invalidate_search(srv, id);
                self.game_console(srv, id, "Pickup request rejected - target is locked.", "red");
                return;
            }
            (None, Some(info)) if info.flags & Info::IN_USE != 0 => {
                self.invalidate_search(srv, id);
                self.game_console(srv, id, "Pickup request rejected - target is in use.", "red");
                return;
            }
            (None, Some(info)) => {
                if !allowed!(self, srv, PlayerSearchingPickup { player: Player(id), pickup: Pickup(net), kind: info.kind }) {
                    self.invalidate_search(srv, id);
                    return;
                }
                self.set_pickup_info(net, Info { flags: info.flags | Info::IN_USE, ..info });
                completor(info.kind)
            }
        };
        let pipe = self.inventory.searches.pipes.entry(id).or_default();
        pipe.request = request;
        pipe.status = Status::Requested;
        if completor == Completor::Toy {
            self.toy_event(srv, id, net, "OnSearching");
        }
        if !self.search_valid(srv, id, completor, net, max) {
            self.inventory.searches.pipes.get_mut(&id).unwrap().completor = None;
            self.invalidate_search(srv, id);
            return;
        }
        let mut body = request.body;
        let time = srv.local_time();
        let elapsed = time - request.body.initial;
        let ping = self
            .sessions
            .get(&id)
            .and_then(|s| srv.connection(s.conn))
            .and_then(|c| srv.net().peer_ping(c.peer))
            .unwrap_or(0)
            .min(MOST_PING);
        let threshold = f64::from(ping) * 0.001 * DELAY_THRESHOLD;
        let duration = f64::from(self.search_time(id, net));
        if elapsed < 0. || threshold < elapsed {
            body.initial = time - threshold;
            body.finish = body.initial + duration;
        } else if (body.finish - body.initial - duration).abs() > 0.001 {
            body.finish = body.initial + duration;
        }
        let pipe = self.inventory.searches.pipes.get_mut(&id).unwrap();
        pipe.completor = Some((completor, net, max));
        if body != pipe.session {
            pipe.session = body;
            pipe.status = Status::Promised;
            self.search_message(srv, id, SESSION, |w| body.write(w));
        }
    }

    /// SearchSessionPipe.HandleAbort.
    pub(crate) fn abort_search(&mut self, srv: &mut Server, id: u32, request: u8) {
        let Some(pipe) = self.inventory.searches.pipes.get_mut(&id) else {
            return;
        };
        if pipe.request.id != request {
            return;
        }
        let target = pipe.request.body.target;
        pipe.status = Status::Idle;
        pipe.request = Request::default();
        pipe.session = Session::default();
        self.handle_abort(srv, id, target);
    }

    /// SearchCoordinator.Update: ContinuePickupServer, then SearchSessionPipe.Update.
    pub(crate) fn update_searches(&mut self, srv: &mut Server, ids: &[u32]) {
        let now = srv.local_time();
        for &id in ids {
            let Some(pipe) = self.inventory.searches.pipes.get(&id) else {
                continue;
            };
            if pipe.status == Status::Promised {
                let Some((completor, net, max)) = pipe.completor else {
                    self.invalidate_search(srv, id);
                    continue;
                };
                let finish = pipe.session.finish;
                if self.search_valid(srv, id, completor, net, max) {
                    if now >= finish {
                        self.complete_search(srv, id, completor, net);
                    }
                } else {
                    self.invalidate_search(srv, id);
                }
            }
            let Some(pipe) = self.inventory.searches.pipes.get_mut(&id) else {
                continue;
            };
            loop {
                let next = match pipe.status {
                    Status::Promised if now >= pipe.session.finish => Status::Requested,
                    Status::Requested if now >= pipe.request.body.finish => Status::Idle,
                    s => s,
                };
                if next == pipe.status {
                    break;
                }
                pipe.status = next;
            }
        }
    }

    /// GetPickupSearchCompletor(..).Complete() without a search.
    pub(crate) fn complete_pickup(&mut self, srv: &mut Server, id: u32, net: u32) {
        if let Some(kind) = self.pickup(net).map(|p| p.info.kind) {
            self.complete_search(srv, id, completor(kind), net);
        }
    }

    /// InventoryItemProvider.SpawnPreviousInventoryPickups: collects the items
    /// kept through an escape, or moves them to the new position.
    pub(super) fn collect_kept(&mut self, srv: &mut Server, id: u32, pickups: Vec<u32>) {
        self.inventory.collecting = Some(id);
        for net in pickups {
            let Some(info) = self.pickup(net).map(|p| p.info).filter(|i| i.flags & Info::LOCKED == 0) else {
                continue;
            };
            let completor = completor(info.kind);
            // ArmorSearchCompletor.AllowPickupUponEscape.
            let (player, pickup) = (Player(id), Pickup(net));
            if completor != Completor::Armor
                && self.search_valid(srv, id, completor, net, f32::MAX)
                && allowed!(self, srv, PlayerSearchingPickup { player, pickup, kind: info.kind })
            {
                self.complete(srv, id, completor, net, false);
            } else if let Some(position) = srv.identity(id).map(|i| i.position) {
                self.move_pickup(srv, net, position);
            }
        }
        self.inventory.collecting = None;
    }

    /// The Scp914ItemProcessor.UpgradeInventoryItem loop: an upgraded pickup
    /// returns to the inventory, or drops at the owner when it does not fit.
    pub(crate) fn return_upgraded(&mut self, srv: &mut Server, id: u32, net: u32) {
        let Some((info, extra)) = self.pickup(net).map(|p| (p.info, p.extra)) else {
            return;
        };
        if !self.search_valid(srv, id, completor(info.kind), net, f32::MAX) {
            if let Some(position) = srv.identity(id).map(|i| i.position) {
                self.move_pickup(srv, net, position);
            }
            return;
        }
        if let Extra::Ammo(saved) = extra {
            // AmmoItem.OnAdded.
            self.server_add_ammo(id, info.kind, i32::from(saved));
            self.destroy_pickup(srv, net);
            return;
        }
        self.take_pickup(srv, id, net, info, extra, AddReason::Scp914Upgrade);
    }

    /// ScpItemPickupObjective.OnItemAdded for an actual source pickup.
    pub(super) fn add_from_pickup(&mut self, srv: &mut Server, id: u32, info: Info, reason: AddReason) {
        use super::ItemType::*;
        if self.server_add_item_reason(srv, id, info.kind, reason, info.serial).is_none()
            || reason == AddReason::Scp914Upgrade
            || info.kind == SCP330
            || template(info.kind).is_none_or(|t| t.category != 6)
            || !self.inventory.pickups.blacklisted.insert(info.serial)
        {
            return;
        }
        self.pickup_objective(srv, id, info.kind);
    }

    /// ServerAddItem with a source pickup, whose state ItemBase.OnAdded copies.
    fn take_pickup(&mut self, srv: &mut Server, id: u32, net: u32, info: Info, extra: Extra, reason: AddReason) {
        self.add_from_pickup(srv, id, info, reason);
        // ParticleDisruptor.OnAdded with a pickup inside a Locker.
        if info.kind == super::ItemType::ParticleDisruptor && self.inventory.lockers.contains(net) {
            self.server_select_item(srv, id, info.serial);
        }
        if info.kind == super::ItemType::GunSCP127 && self.inventory.lockers.contains(net) {
            self.scp127_from_locker(srv, id, info.serial);
        }
        if matches!(extra, Extra::Jailbird(_)) && self.inventory.lockers.contains(net) {
            self.jailbird_from_locker(srv, id, info.serial);
        }
        if let Extra::Radio(enabled, range) = extra {
            if let Some(r) = self.inventory.radios.get_mut(&info.serial) {
                r.enabled = enabled;
                r.range = range;
                r.battery = self.inventory.pickups.bodies.get(&net).map_or(100., |b| b.radio_battery);
            }
        }
        if let Extra::Horn(horn) = extra {
            // Scp1576Item.OnAdded(pickup).
            self.scp1576_added(info.serial, Some(horn));
        }
        self.destroy_pickup(srv, net);
    }

    /// ISearchCompletor.Complete.
    fn complete_search(&mut self, srv: &mut Server, id: u32, completor: Completor, net: u32) {
        if !self.complete(srv, id, completor, net, true) {
            self.invalidate_search(srv, id);
        }
    }
    /// False if a plugin does not let `id` have it.
    fn complete(&mut self, srv: &mut Server, id: u32, completor: Completor, net: u32, by_hand: bool) -> bool {
        let (player, pickup) = (Player(id), Pickup(net));
        let info = self.pickup(net).map(|p| p.info);
        if let Some(Info { kind, .. }) = info {
            if !allowed!(self, srv, PlayerPickingUp { player, pickup, kind }) {
                self.release_pickup(net);
                return false;
            }
        }
        self.run_completor(srv, id, completor, net);
        if by_hand {
            self.search_animation(srv, id);
        }
        if let Some(Info { kind, serial, .. }) = info {
            let got = self.inventory(id).is_some_and(|i| i.items.get(serial).is_some());
            tell!(self, srv, PlayerPickedUp { player, item: got.then_some(api::Item(serial.into())), kind });
        }
        true
    }
    fn run_completor(&mut self, srv: &mut Server, id: u32, completor: Completor, net: u32) {
        if completor == Completor::Toy {
            self.toy_event(srv, id, net, "OnSearched");
            tell!(self, srv, PlayerInteractedToy { player: Player(id), toy: Toy(net) });
            return;
        }
        let Some(pickup) = self.pickup(net) else {
            return;
        };
        let (info, extra) = (pickup.info, pickup.extra);
        match completor {
            Completor::Item => {
                self.take_pickup(srv, id, net, info, extra, AddReason::PickedUp);
                self.category_limit_hint(srv, id, info.kind);
            }
            Completor::Armor => {
                if let Some(current) = self.armor_serial(id) {
                    self.server_drop_item(srv, id, current);
                }
                self.server_add_item_reason(srv, id, info.kind, AddReason::PickedUp, info.serial);
                self.inventory.armor_dirty.push(id);
                self.destroy_pickup(srv, net);
            }
            Completor::Scp330 => self.scp330_search_complete(srv, id, net),
            Completor::Toy => {}
            Completor::Scp244 => {
                self.scp244_search_complete(srv, id, net, info);
                self.category_limit_hint(srv, id, info.kind);
            }
            Completor::Ammo => {
                let Extra::Ammo(saved) = extra else {
                    return;
                };
                let current = self.inventory(id).map_or(0, |i| i.cur_ammo(info.kind));
                let max = self.ammo_limit(id, info.kind);
                let amount = (u32::from(current) + u32::from(saved)).min(u32::from(max))
                    .saturating_sub(u32::from(current)) as u16;
                if amount >= saved {
                    self.destroy_pickup(srv, net);
                } else {
                    self.set_pickup_extra(net, Extra::Ammo(saved - amount));
                    self.release_pickup(net);
                    self.show_hint(srv, id, Hint::AmmoFilled(info.kind, max));
                }
                self.server_set_ammo(id, info.kind, i32::from(current) + i32::from(amount));
            }
        }
    }
}

/// Reads SearchRequest: id, then the SearchSession body.
pub(crate) fn read_request(r: &mut sl_mirror::NetworkReader<'_>) -> sl_mirror::Result<Request> {
    Ok(Request {
        id: r.read_u8()?,
        body: Session {
            target: r.read_network_identity()?.unwrap_or(0),
            initial: r.read_f64()?,
            finish: r.read_f64()?,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{inventory::ItemType, roles::RoleTypeId, test_support::Lobby};

    #[tokio::test]
    async fn search_promises_completes_and_rejects_in_use_targets() {
        let mut l = Lobby::new(2, Default::default()).await;
        let (a, b) = (l.players[0], l.players[1]);
        l.set_role(a, RoleTypeId::NtfSergeant);
        l.set_role(b, RoleTypeId::ClassD);
        let pos = l.server.identity(a).unwrap().position;
        l.server.identity_mut(b).unwrap().position = pos;
        l.world.cmd_drop_item(&mut l.server, a, 2, false);
        let (&net, _) = l.world.inventory.pickups.bodies.iter().next().unwrap();
        l.drain();
        let now = l.server.local_time();
        let request = Request {
            id: 7,
            body: Session { target: net, initial: now, finish: now + 0.1 },
        };
        l.world.receive_search(&mut l.server, b, request);
        assert_eq!(l.world.pickup(net).unwrap().info.flags, Info::IN_USE);
        // The weight-based duration replaces the client's 0.1 s claim.
        let promise = l.outgoing(b, SESSION);
        assert_eq!(promise.len(), 1);
        assert_eq!(&promise[0][2..6], &net.to_le_bytes());
        let finish = f64::from_le_bytes(promise[0][14..22].try_into().unwrap());
        let weight = l.world.pickup(net).unwrap().info.weight;
        assert!((finish - now - f64::from(MINIMAL_TIME + WEIGHT_TO_TIME * weight)).abs() < 1e-3);
        // A second searcher is told the pickup is in use.
        l.world.receive_search(&mut l.server, a, Request { id: 1, ..request });
        assert_eq!(l.outgoing(a, INVALIDATION).len(), 1);
        // Completing before the finish time does nothing; afterwards the gun moves.
        l.world.update_searches(&mut l.server, &[b]);
        assert!(l.world.pickup(net).is_some());
        let pipe = l.world.inventory.searches.pipes.get_mut(&b).unwrap();
        pipe.session.finish = now - 1.;
        l.world.update_searches(&mut l.server, &[b]);
        assert!(l.world.pickup(net).is_none());
        let inv = l.world.inventory(b).unwrap();
        assert_eq!(inv.items.get(2).map(|i| i.kind), Some(ItemType::GunE11SR));
    }

    #[tokio::test]
    async fn nobody_blocks_a_pickup_from_afar() {
        use sl_plugin::events::PlayerSearchingPickup;
        let mut l = Lobby::new(2, Default::default()).await;
        let (a, b) = (l.players[0], l.players[1]);
        l.set_role(a, RoleTypeId::NtfSergeant);
        l.set_role(b, RoleTypeId::ClassD);
        l.world.cmd_drop_item(&mut l.server, a, 2, false);
        let (&net, _) = l.world.inventory.pickups.bodies.iter().next().unwrap();
        let spy = crate::plugins::tests::Spy::new(&mut l);
        let at = l.server.identity(net).unwrap().position;
        let search = |l: &mut Lobby| {
            let now = l.server.local_time();
            l.world.receive_search(&mut l.server, b, Request { id: 3, body: Session { target: net, initial: now, finish: now + 5. } });
            (l.world.pickup(net).unwrap().info.flags & Info::IN_USE != 0, spy.took::<PlayerSearchingPickup>().len())
        };
        l.server.identity_mut(b).unwrap().position = [at[0] + 9., at[1], at[2]];
        l.drain();
        assert_eq!(search(&mut l), (false, 0));
        // He learns which of his requests that was.
        let refusals = l.outgoing(b, INVALIDATION);
        assert_eq!(refusals.iter().map(|m| &m[2..]).collect::<Vec<_>>(), [&[3][..]]);
        l.server.identity_mut(b).unwrap().position = at;
        assert_eq!(search(&mut l), (true, 1));
        l.world.abort_search(&mut l.server, b, 3);
        // More requests than anybody makes do nothing at all.
        for _ in 0..5 * l.world.auth.config.ratelimit_player_interact_threshold {
            search(&mut l);
            l.world.abort_search(&mut l.server, b, 3);
        }
        assert_eq!(search(&mut l), (false, 0));
        l.set_role(b, RoleTypeId::Spectator);
        l.world.uptime += 100.;
        l.server.identity_mut(b).unwrap().position = at;
        assert_eq!(search(&mut l), (false, 0));
    }

    #[tokio::test]
    async fn full_inventories_get_hints_and_kept_items_drop_at_the_new_place() {
        use crate::roles::{PlayerRoleManager, RoleChangeReason, RoleTypeId as Role};
        const HINT: &str = "Hints.HintMessage";
        let mut l = Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.set_role(a, Role::Scientist);
        l.world.server_add_item(&mut l.server, a, ItemType::GunCOM15);
        l.world.server_add_item(&mut l.server, a, ItemType::Coin);
        let at = l.server.identity(a).unwrap().position;
        let drop = |l: &mut Lobby, kind| {
            let serial = l.world.inventory.next_serial();
            let info = Info { kind, serial, weight: 1., flags: 0 };
            l.world.spawn_pickup(&mut l.server, info, at, [0., 0., 0., 1.], |_| {}).unwrap()
        };
        let gun = drop(&mut l, ItemType::GunCOM18);
        l.drain();
        assert!(!l.world.search_valid(&mut l.server, a, Completor::Item, gun, 10.));
        // MaxItemCategoryAlreadyReached: the firearms and their limit of one.
        let hint = l.outgoing(a, HINT).remove(0);
        assert_eq!(hint[hint.len() - 8..], [4, 4, 0, 0, 0, 5, 1, 4]);
        let reason = RoleChangeReason::Escaped;
        let role = PlayerRoleManager { role: Role::NtfSpecialist, reason, ..Default::default() };
        l.world.server_set_role(&mut l.server, a, role);
        let new = [at[0], at[1] + 50., at[2]];
        l.server.identity_mut(a).unwrap().position = new;
        assert_eq!(l.world.inventory.previous[&a].len(), 4);
        l.drain();
        l.world.update_kept_items(&mut l.server, 0.);
        assert!(l.outgoing(a, HINT).is_empty());
        // The second pistol doesn't fit the limit of the new loadout.
        let left: Vec<_> = l.world.inventory.pickups.bodies.iter()
            .filter(|(&net, b)| net != gun && <[f32; 3]>::from(b.position) == new)
            .map(|(&net, _)| l.world.pickup(net).unwrap().info.kind)
            .collect();
        assert!(left.contains(&ItemType::GunCOM15), "{left:?}");
        assert_eq!(l.world.inventory(a).unwrap().items.len() + left.len(), 4 + 7);
    }

    #[test]
    fn rate_limits_follow_the_config() {
        let mut limit = RateLimit::default();
        assert!((0..3).all(|_| limit.can_execute(9., 3, 5)));
        assert!(!limit.can_execute(13., 3, 5) && limit.can_execute(14.1, 3, 5));
        assert!((0..99).all(|_| limit.can_execute(9., u32::MAX, 5)));
    }

    #[tokio::test]
    async fn ammo_search_respects_limits_and_leaves_the_rest() {
        let mut l = Lobby::new(1, Default::default()).await;
        let a = l.players[0];
        l.set_role(a, RoleTypeId::ClassD);
        let at = l.server.identity(a).unwrap().position;
        let net = l
            .world
            .spawn_pickup(
                &mut l.server,
                Info { kind: ItemType::Ammo44cal, serial: 900, weight: 0.3, flags: 0 },
                at,
                [0., 0., 0., 1.],
                |e| *e = Extra::Ammo(24),
            )
            .unwrap();
        l.world.receive_search(&mut l.server, a, Request {
            id: 1,
            body: Session { target: net, initial: 0., finish: 0. },
        });
        l.world.inventory.searches.pipes.get_mut(&a).unwrap().session.finish = -1.;
        l.world.update_searches(&mut l.server, &[a]);
        // Class-D without armor: the .44 limit is 18 and six rounds stay behind.
        assert_eq!(l.world.inventory(a).unwrap().cur_ammo(ItemType::Ammo44cal), 18);
        let pickup = l.world.pickup(net).unwrap();
        assert_eq!((pickup.extra, pickup.info.flags), (Extra::Ammo(6), 0));
    }
}
