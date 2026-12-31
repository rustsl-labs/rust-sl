//! PlayerStats.KillPlayer in stock order: ragdoll, inventory drop, the
//! Spectator transition with its death screen, and the console notice. Also
//! the spectator target sync, Overwatch and persistent Overwatch tracking.
use crate::{HashMap, HashSet};
use crate::{
    damage::DamageHandler,
    roles::{PlayerRoleManager, RoleChangeReason, RoleTypeId as Role, SpawnPoint},
    stats::StatId,
    world::{Behaviour, Component},
    World,
};
use sl_core::{ComponentMeta, Identity, Server};
use sl_mirror::{NetworkWriter, Result, WireWrite};
use sl_plugin::{api::{self, Player}, events::{PlayerDying, RagdollSpawning}};
pub(crate) mod ragdolls;

/// BasicRagdoll.ClientFreezeRpc. Only plugins invoke it in the stock server.
#[allow(dead_code)]
pub const FREEZE_RPC: &str = "System.Void PlayerRoles.Ragdolls.BasicRagdoll::ClientFreezeRpc()";
/// SpectatorRole.SpawnHeight.
pub const SPAWN_HEIGHT: f32 = 6000.;

/// Per-hub death and spectator state that lives on SpectatorRole in C#.
#[derive(Default)]
pub(crate) struct Deaths {
    /// SpectatorRole._damageHandler, encoded with WriteDeathScreen for the owner.
    screens: HashMap<u32, Vec<u8>>,
    /// SpectatorRole.DeathPosition, restored by DisableRole.
    pub(crate) positions: HashMap<u32, SpawnPoint>,
    /// SpectatorRole.SyncedSpectatedNetId.
    pub spectating: HashMap<u32, u32>,
    /// OverwatchHitRegModule._lastStartPos and _lastEndPos.
    pub overwatch_lines: HashMap<u32, [[f32; 3]; 2]>,
    /// PersistentOverwatchTracker.TrackedOverwatchUsers.
    pub overwatch_users: HashSet<String>,
    /// RagdollSerialGenerator._lastGenerated.
    ragdoll_serial: u16,
    /// The name on the next body, if it is not the owner's.
    body_name: Option<String>,
    pub(crate) skeleton_bodies: bool,
    pub(crate) units: HashMap<u32, u8>,
    /// Spawned ragdolls by net id with their RagdollData.
    pub ragdolls: HashMap<u32, RagdollData>,
    /// The simulated parts of the DynamicRagdolls among them.
    pub(crate) rigs: crate::touched::Touched<ragdolls::Rigs>,
    /// Bound to the net id in on_spawned, before the first observer is added.
    pub pending: Option<RagdollData>,
    /// SpawnProtected durations: NetworkTime when the effect ends.
    pub(crate) protection: HashMap<u32, f64>,
}

/// RagdollData keeps hub references until an observer needs its spawn data.
#[derive(Clone, Debug, PartialEq)]
pub struct RagdollData {
    /// Server-only identity and damage metadata. PlayerId can be recycled.
    pub hub: u32,
    pub consumed: bool,
    pub role: Role,
    pub nickname: Option<String>,
    pub point: SpawnPoint,
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub creation: f64,
    pub serial: u16,
    pub handler: DamageHandler,
}
impl RagdollData {
    /// RagdollDataReaderWriter.WriteRagdollData.
    pub fn write(&self, w: &mut NetworkWriter, player_id: &dyn Fn(u32) -> Option<i32>) {
        w.write_u8(self.role as i8 as u8);
        w.write_string(self.nickname.as_deref()).unwrap();
        self.handler.write(w, player_id);
        self.point.write_position(w);
        // LowPrecisionQuaternion truncates each component times sbyte.MaxValue.
        for v in self.rotation {
            w.write_i8((v * 127.) as i8);
        }
        for v in self.scale {
            w.write_f32(v);
        }
        w.write_f64(self.creation);
        w.write_u16(self.serial);
        crate::state::PlayerId(player_id(self.hub).unwrap_or(0))
            .write_to(w)
            .unwrap();
    }
}

/// Extra SyncVars that ragdoll subclasses append after BasicRagdoll.Info.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Extra {
    None,
    /// Scp3114Ragdoll._disguiseRole set by ServerInstantiateSelf.
    Scp3114(Role),
    /// Scp1507Ragdoll: revival progress, already revived, last reset time.
    Scp1507(Revival),
}

/// The SyncVars of Scp1507Ragdoll.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Revival {
    pub progress: f32,
    pub already_revived: bool,
    pub last_reset: f64,
}

struct Ragdoll {
    extra: Extra,
}
impl Behaviour for Ragdoll {
    fn serialize(&self, w: &mut NetworkWriter, initial: bool, dirty: u64) -> Result<()> {
        // World writes BasicRagdoll.Info before any subclass fields.
        if initial {
            // World writes BasicRagdoll.Info first, resolving both hub references.
            match self.extra {
                Extra::None => {}
                Extra::Scp3114(role) => w.write_i8(role as i8),
                Extra::Scp1507(r) => {
                    w.write_f32(r.progress);
                    w.write_bool(r.already_revived);
                    w.write_f64(r.last_reset);
                }
            }
        } else {
            // Each class of the hierarchy writes the whole mask.
            if dirty & 1 == 0 {
                w.write_u64(dirty);
            }
            if self.extra != Extra::None {
                w.write_u64(dirty);
            }
            if let Extra::Scp1507(r) = self.extra {
                if dirty & 2 != 0 {
                    w.write_f32(r.progress);
                }
                if dirty & 4 != 0 {
                    w.write_bool(r.already_revived);
                }
                if dirty & 8 != 0 {
                    w.write_f64(r.last_reset);
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn prepare() {
    prefab(0);
    ragdolls::prepare();
}
fn prefab(asset: u32) -> Option<&'static serde_json::Value> {
    static PREFABS: std::sync::OnceLock<serde_json::Value> = std::sync::OnceLock::new();
    let data = PREFABS
        .get_or_init(|| serde_json::from_str(include_str!("../../../data/prefabs.json")).unwrap());
    data.as_array()?.iter().find(|p| p["assetId"] == asset)
}

/// Component metadata, the first behaviour class and the prefab name.
pub(crate) fn prefab_info(asset: u32) -> Option<(Vec<ComponentMeta>, String, &'static str)> {
    let (meta, class) = prefab_meta(asset)?;
    Some((meta, class, prefab(asset)?["name"].as_str()?))
}

/// The prefab root's local rotation `[x, y, z, w]`.
pub(crate) fn prefab_rotation(asset: u32) -> Option<[f32; 4]> {
    let r = &prefab(asset)?["transform"]["localRotation"];
    Some(["x", "y", "z", "w"].map(|k| r[k].as_f64().unwrap_or(0.) as f32))
}

pub(crate) fn prefab_meta(asset: u32) -> Option<(Vec<ComponentMeta>, String)> {
    let prefab = prefab(asset)?;
    let meta = prefab["behaviours"]
        .as_array()?
        .iter()
        .map(|b| ComponentMeta {
            owner_only: b["syncMode"] == 1,
            client_to_server: b["syncDirection"] == 1,
            sync_interval: b["syncInterval"].as_f64().unwrap_or(0.) as f32,
        })
        .collect();
    let class = prefab["behaviours"][0]["class"].as_str()?.to_owned();
    Some((meta, class))
}

fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let [ax, ay, az, aw] = a;
    let [bx, by, bz, bw] = b;
    [
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by + ay * bw + az * bx - ax * bz,
        aw * bz + az * bw + ax * by - ay * bx,
        aw * bw - ax * bx - ay * by - az * bz,
    ]
}
fn yaw_quat(yaw: f32) -> [f32; 4] {
    let (s, c) = (yaw.to_radians() * 0.5).sin_cos();
    [0., s, 0., c]
}

impl World {
    /// PlayerStats.KillPlayer.
    pub(crate) fn kill_player(
        &mut self,
        srv: &mut Server,
        id: u32,
        handler: DamageHandler,
    ) -> bool {
        let Some(old) = self.current_role(id).map(|r| r.role) else {
            return false;
        };
        let (player, attacker) = (Player(id), handler.source());
        if self.wants::<PlayerDying>()
            && !allowed!(self, srv, PlayerDying { player, attacker, damage: handler.describe() })
        {
            let now = srv.local_time();
            let stats = self.stats_mut(id);
            if stats.cur(StatId::Health) < 1. {
                stats.set(StatId::Health, 1., now);
            }
            return false;
        }
        let position = srv.identity(id).map(|i| i.position).unwrap_or_default();
        // PlayerStats.OnAnyPlayerDied.
        self.log_death(id, &handler);
        self.metrics_death(id, &handler);
        self.achievements_died(srv, id, &handler);
        self.round_on_died(&handler);
        self.kill_objective(srv, id, &handler);
        self.friendly_fire(srv, id, &handler, true);
        self.recorders_died(srv, id, &handler);
        self.foxes_player_died(srv, id, &handler);
        if let (crate::damage::Kind::Scp(_), Some(attacker)) = (&handler.kind, handler.attacker.hub) {
            self.tantrum_kill_reward(srv, id, attacker);
        }
        self.computer_reward(srv, id, &handler);
        self.cassie_scp_termination(srv, id, &handler);
        self.scp127_player_died(srv, id, &handler);
        self.scp_items_player_died(srv, id);
        self.alarm_player_died(srv, id, &handler);
        if !handler.prevents_ragdoll() {
            self.spawn_ragdoll(srv, id, &handler);
        }
        if !handler.prevents_drop() {
            self.server_drop_everything(srv, id);
        }
        // SpectatorRole.ServerSetData runs in beforeSend, read by WritePrivateSpawnData.
        let mut screen = NetworkWriter::new();
        handler.write_death_screen(&mut screen, &|net| self.player_id(net));
        self.deaths.screens.insert(id, screen.as_slice().to_vec());
        self.server_set_role(
            srv,
            id,
            PlayerRoleManager {
                role: Role::Spectator,
                reason: RoleChangeReason::Died,
                ..Default::default()
            },
        );
        let text = format!("You died. Reason: {}", handler.logs_text());
        self.game_console(srv, id, &text, "yellow");
        tell!(self, srv, PlayerDied { player, attacker, damage: handler.describe(), old, position: position.into() });
        true
    }

    /// The owner's death screen, consumed by the first private spawn data write.
    pub(crate) fn take_death_screen(&mut self, id: u32) -> Option<Vec<u8>> {
        self.deaths.screens.remove(&id)
    }

    /// RagdollManager.ServerSpawnRagdoll for the hub's current IRagdollRole.
    pub(crate) fn spawn_ragdoll(
        &mut self,
        srv: &mut Server,
        id: u32,
        handler: &DamageHandler,
    ) -> Option<u32> {
        let role = self.current_role(id)?.role;
        let template = crate::templates::template(role, self.holiday)?
            .ragdoll
            .as_ref()?;
        let player = Player(id);
        if self.wants::<RagdollSpawning>()
            && !allowed!(self, srv, RagdollSpawning { player, role, damage: handler.describe() })
        {
            return None;
        }
        let identity = srv.identity(id)?;
        let world: [f32; 3] = std::array::from_fn(|i| identity.position[i] + template.position[i]);
        let rotation = quat_mul(identity.rotation, template.rotation);
        let net = self.spawn_body(srv, id, role, handler, (world, rotation, 1.), false)?;
        let serial = self.deaths.ragdoll_serial;
        self.fox_ragdoll(srv, id, role.is_human(), serial);
        tell!(self, srv, RagdollSpawned { player, ragdoll: api::Ragdoll(net), damage: handler.describe() });
        Some(net)
    }

    pub(crate) fn spawn_starting_bodies(&mut self, srv: &mut Server, id: u32) {
        if self.deaths.skeleton_bodies {
            return;
        }
        for (role, x, [pitch, yaw, roll]) in [
            (Role::Scientist, 2.05, [25.5f32, -35.5, -9.4]),
            (Role::ClassD, 2.9, [22.2, -1.3, 11.8]),
        ] {
            let Some((pos, room_yaw)) = self.layout.skeleton_chamber([x, 12.5, 1.74]) else {
                return;
            };
            if self.layout.relative(pos, 0.).is_none() {
                continue;
            }
            let (a, b) = (pitch.to_radians() * 0.5).sin_cos();
            let (c, d) = (roll.to_radians() * 0.5).sin_cos();
            let rot = quat_mul(
                yaw_quat(room_yaw + yaw),
                quat_mul([a, 0., 0., b], [0., 0., c, d]),
            );
            let handler = DamageHandler::new(
                crate::damage::Kind::Scp3114 {
                    kind: crate::damage::Scp3114Attack::Slap,
                    starting_ragdoll: true,
                },
                0.,
                Default::default(),
            );
            self.spawn_body(srv, id, role, &handler, (pos, rot, 1.), true);
        }
        self.deaths.skeleton_bodies = true;
    }

    pub(crate) fn steal_skin(&mut self, net: u32) {
        let body = self.deaths.ragdolls.get_mut(&net).unwrap();
        let starting_ragdoll = matches!(
            body.handler.kind,
            crate::damage::Kind::Scp3114 {
                starting_ragdoll: true,
                ..
            }
        );
        body.handler = DamageHandler::new(
            crate::damage::Kind::Scp3114 {
                kind: crate::damage::Scp3114Attack::SkinSteal(Box::new(body.handler.clone())),
                starting_ragdoll,
            },
            0.,
            Default::default(),
        );
        self.edit::<Ragdoll>(net, 0, 1);
        self.deaths.rigs.convert(net);
    }

    /// RagdollManager.ServerCreateRagdoll without an owner, named after a player.
    pub(crate) fn spawn_loose_body(
        &mut self,
        srv: &mut Server,
        id: u32,
        role: Role,
        handler: &DamageHandler,
        (world, rotation): ([f32; 3], [f32; 4]),
        size: f32,
    ) -> Option<u32> {
        self.spawn_body(srv, id, role, handler, (world, rotation, size), true)
    }
    /// The body of somebody who never was here.
    pub(crate) fn spawn_unknown_body(
        &mut self,
        srv: &mut Server,
        role: Role,
        nickname: &str,
        handler: &DamageHandler,
        (world, rotation): ([f32; 3], [f32; 4]),
    ) -> Option<u32> {
        self.deaths.body_name = Some(nickname.to_owned());
        let host = self.host.unwrap_or_default();
        let net = self.spawn_body(srv, host, role, handler, (world, rotation, 1.), true);
        self.deaths.body_name = None;
        net
    }

    fn spawn_body(
        &mut self,
        srv: &mut Server,
        id: u32,
        role: Role,
        handler: &DamageHandler,
        (world, rotation, size): ([f32; 3], [f32; 4], f32),
        starting: bool,
    ) -> Option<u32> {
        let template = crate::templates::template(role, self.holiday)?
            .ragdoll
            .as_ref()?;
        let asset = template.asset;
        let (meta, class) = prefab_meta(asset)?;
        // RelativePosition and WaypointBase.GetRelativeRotation.
        let point = self.layout.relative(world, 0.).unwrap_or_default();
        let anchor = self.layout.anchor_rotation(point.waypoint);
        let relative_rotation = quat_mul(anchor.inverse().coords.into(), rotation);
        let quantized = point.relative.map(|v| f32::from((v * 256.) as i16) / 256.);
        let position = self
            .layout
            .absolute(point.waypoint, quantized)
            .unwrap_or(world);
        let shown = |world: &Self| world.get::<crate::state::NicknameSync>(id, 3).map(|n| n.shown());
        let nick = self.deaths.body_name.take().or_else(|| shown(self));
        self.deaths.ragdoll_serial = self.deaths.ragdoll_serial.checked_add(1).unwrap_or(1);
        let scale = template.scale.map(|v| v * size);
        let data = RagdollData {
            hub: if starting { 0 } else { id },
            consumed: false,
            role,
            nickname: nick,
            point: SpawnPoint {
                relative: quantized,
                ..point
            },
            rotation: relative_rotation,
            scale,
            creation: srv.local_time(),
            serial: self.deaths.ragdoll_serial,
            handler: handler.clone(),
        };
        let extra = match class.as_str() {
            "PlayerRoles.PlayableScps.Scp3114.Scp3114Ragdoll" => {
                Extra::Scp3114(self.current_role(id)?.disguise.unwrap_or(Role::None))
            }
            "PlayerRoles.PlayableScps.Scp1507.Scp1507Ragdoll" => Extra::Scp1507(Revival {
                // ServerOnRagdollCreated copies Scp1507Role.AlreadyRevived.
                already_revived: self.current_role(id)?.reason == RoleChangeReason::Revived,
                last_reset: srv.local_time(),
                progress: 0.,
            }),
            _ => Extra::None,
        };
        self.deaths.pending = Some(data);
        self.layout.pending = Some(vec![Component::new(Ragdoll { extra })]);
        // The Info hook moves the instance to the decoded pose before NetworkServer.Spawn.
        let mut identity = Identity::new(template.asset, 0, meta)
            .with_transform(position, quat_mul(anchor.coords.into(), relative_rotation))
            .named(&template.name);
        identity.scale = scale;
        let net = srv.spawn(identity, None, self);
        self.create_rig(srv, net, asset);
        if !starting {
            self.deaths.units.insert(net, self.current_role(id)?.unit);
        }
        Some(net)
    }

    /// The revival state of an Scp1507Ragdoll.
    pub(crate) fn flamingo_revival(&self, net: u32) -> Option<Revival> {
        match self.get::<Ragdoll>(net, 0)?.extra {
            Extra::Scp1507(r) => Some(r),
            _ => None,
        }
    }

    /// One vocalization on an Scp1507Ragdoll; returns the new progress.
    pub(crate) fn add_revival_progress(&mut self, net: u32, amount: f32, now: f64) -> f32 {
        let Extra::Scp1507(r) = &mut self.edit::<Ragdoll>(net, 0, 2 | 8).extra else {
            return 0.;
        };
        r.last_reset = now;
        r.progress += amount;
        r.progress
    }

    /// BasicRagdoll.ClientFreezeRpc.
    #[allow(dead_code)]
    pub(crate) fn freeze_ragdoll(&self, srv: &mut Server, net: u32) {
        if self.deaths.ragdolls.contains_key(&net) {
            let hash = sl_mirror::rpc::function_hash(FREEZE_RPC);
            srv.send_rpc(net, 0, hash, &[], sl_core::RELIABLE, true);
        }
    }

    /// SpectatorRole.DisableRole: forget the handler and restore the death position.
    pub(crate) fn spectator_disable(&mut self, srv: &mut Server, id: u32, prev: Role) {
        if !matches!(prev, Role::Spectator | Role::Overwatch) {
            return;
        }
        self.deaths.spectating.remove(&id);
        if let Some(point) = self.deaths.positions.remove(&id) {
            let position = self.layout.absolute(point.waypoint, point.relative);
            if let (Some(position), Some(identity)) = (position, srv.identity_mut(id)) {
                identity.position = position;
            }
        }
    }

    /// SpectatorRole.SpawnObject: remember the death position and park the hub.
    pub(crate) fn spectator_spawn(&mut self, srv: &mut Server, id: u32, next: Role) {
        if !matches!(next, Role::Spectator | Role::Overwatch) {
            return;
        }
        if let Some(identity) = srv.identity_mut(id) {
            let point = self
                .layout
                .relative(identity.position, 0.)
                .unwrap_or_default();
            self.deaths.positions.insert(id, point);
            identity.position = [0., SPAWN_HEIGHT, 0.];
        }
        self.deaths.spectating.insert(id, 0);
        self.deaths.overwatch_lines.remove(&id);
        self.send_resurrect_lists(srv, id);
        if let Some(session) = self.sessions.get(&id) {
            let audience = crate::subroutines::Recipients::Conn(session.conn);
            for &other in self.sessions.keys() {
                if self
                    .current_role(other)
                    .is_some_and(|r| r.role == Role::Scp106)
                {
                    self.send_stalk(srv, other, audience);
                }
            }
        }
    }

    /// PlayerEffectsController.OnRoleChanged: every effect's OnDeath or OnRoleChanged.
    pub(crate) fn effects_role_changed(
        &mut self,
        srv: &mut Server,
        id: u32,
        prev: Role,
        next: Role,
    ) {
        use crate::roles::Team;
        let death = prev.team() != Team::Dead && next.team() == Team::Dead;
        let effects = self.edit::<crate::state::PlayerEffectsController>(id, 2, 1);
        for index in 0..effects.values.len() {
            if index == crate::MovementEffect::Rappelling as usize && prev == Role::Spectator {
                continue;
            }
            // BecomingFlamingo.OnRoleChanged and OnDeath.
            let flock = crate::movement::visibility::flamingo(next);
            if index == crate::inventory::effects::index::BECOMING_FLAMINGO && (death || !flock) {
                continue;
            }
            effects.change(index, 0);
        }
        // PocketCorroding.OnRoleChanged after every effect is reset.
        self.pocket_role_changed(srv, id);
        self.deaths.protection.remove(&id);
        if !death {
            self.try_give_protection(srv, id, next, None);
        }
    }

    /// SpawnProtected.TryGiveProtection.
    pub(crate) fn try_give_protection(
        &mut self,
        srv: &mut Server,
        id: u32,
        role: Role,
        duration: Option<f32>,
    ) -> bool {
        let config = &self.auth.config;
        if !config.spawn_protect_enabled {
            return false;
        }
        // Only IHealthbarRole roles qualify; of the dead roles only spectators have
        // one, and Team.Dead is never protected by default.
        let team = role.team();
        let healthbar = role.is_alive() || matches!(role, Role::Spectator | Role::Overwatch);
        let protected = if config.spawn_protect_team.is_empty() {
            matches!(
                team,
                crate::roles::Team::FoundationForces | crate::roles::Team::ChaosInsurgency
            )
        } else {
            config.spawn_protect_team.contains(&(team as i32))
        };
        if !healthbar || !protected {
            return false;
        }
        let duration = duration.unwrap_or(config.spawn_protect_time);
        self.edit::<crate::state::PlayerEffectsController>(id, 2, 1)
            .change(crate::damage::SPAWN_PROTECTED, 1);
        self.deaths
            .protection
            .insert(id, srv.local_time() + f64::from(duration));
        true
    }

    /// StatusEffectBase.Update for the timed spawn protection.
    pub(crate) fn tick_spawn_protection(&mut self, srv: &Server) {
        let now = srv.local_time();
        let expired: Vec<u32> = self
            .deaths
            .protection
            .iter()
            .filter(|(_, &end)| end <= now)
            .map(|(&id, _)| id)
            .collect();
        for id in expired {
            self.deaths.protection.remove(&id);
            if self.current_role(id).is_some() {
                self.edit::<crate::state::PlayerEffectsController>(id, 2, 1)
                    .change(crate::damage::SPAWN_PROTECTED, 0);
            }
        }
    }

    /// SpectatorNetworking's SpectatedNetIdSyncMessage handler.
    pub(crate) fn spectate(&mut self, id: u32, target: u32) {
        let Some(role) = self.current_role(id).map(|r| r.role) else {
            return;
        };
        if !matches!(role, Role::Spectator | Role::Overwatch) {
            return;
        }
        if role != Role::Overwatch && self.sessions.get(&target).is_some_and(|s| s.hidden_spectatable) {
            return;
        }
        self.deaths.spectating.insert(id, target);
    }

    /// PersistentOverwatchTracker.OnRoleChanged.
    pub(crate) fn track_overwatch(&mut self, id: u32, prev: Role, next: &PlayerRoleManager) {
        if !self.permissions.persistent_overwatch {
            return;
        }
        let Some(user) = self.sessions.get(&id).and_then(|s| s.user.clone()) else {
            return;
        };
        if prev == Role::Overwatch && !matches!(next.role, Role::None | Role::Destroyed) {
            self.deaths.overwatch_users.remove(&user);
            return;
        }
        if next.role == Role::Overwatch && next.reason != RoleChangeReason::RoundStart {
            self.deaths.overwatch_users.insert(user);
        }
    }

    /// PersistentOverwatchTracker.SetOverwatches: returns the hubs it moved.
    pub(crate) fn set_overwatches(&mut self, srv: &mut Server, players: &[u32]) -> Vec<u32> {
        if !self.permissions.persistent_overwatch {
            return Vec::new();
        }
        let moved: Vec<u32> = players
            .iter()
            .copied()
            .filter(|id| {
                self.sessions[id]
                    .user
                    .as_ref()
                    .is_some_and(|u| self.deaths.overwatch_users.contains(u))
            })
            .collect();
        for &id in &moved {
            self.server_set_role(
                srv,
                id,
                PlayerRoleManager {
                    role: Role::Overwatch,
                    reason: RoleChangeReason::RoundStart,
                    ..Default::default()
                },
            );
        }
        moved
    }

    /// ServerRoles.IsInOverwatch setter.
    pub(crate) fn set_overwatch(&mut self, srv: &mut Server, id: u32, enable: bool) {
        let current = self
            .current_role(id)
            .is_some_and(|r| r.role == Role::Overwatch);
        if current == enable {
            return;
        }
        self.server_set_role(
            srv,
            id,
            PlayerRoleManager {
                role: if enable {
                    Role::Overwatch
                } else {
                    Role::Spectator
                },
                reason: RoleChangeReason::RemoteAdmin,
                ..Default::default()
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{damage::translations, test_support::Lobby};

    #[test]
    fn ragdoll_data_fixture() {
        let data = RagdollData {
            hub: 7,
            consumed: false,
            role: Role::ClassD,
            nickname: Some("Al".into()),
            point: SpawnPoint {
                waypoint: 40,
                relative: [1., -0.5, 0.25],
                yaw: 0.,
            },
            rotation: [0., 1., 0., 0.],
            scale: [1.02; 3],
            creation: 2.5,
            serial: 7,
            handler: DamageHandler::warhead(),
        };
        let mut w = NetworkWriter::new();
        data.write(&mut w, &|id| (id == 7).then_some(3));
        let mut expected = vec![1, 3, 0, b'A', b'l', 2, 0, 0, 0, 0, 0, 0, 40];
        expected.extend([0, 1, 128, 255, 64, 0]);
        expected.extend([0, 127, 0, 0]);
        for _ in 0..3 {
            expected.extend(1.02f32.to_le_bytes());
        }
        expected.extend(2.5f64.to_le_bytes());
        expected.extend([7, 0, 3]);
        assert_eq!(w.as_slice(), expected);
        assert_eq!(
            sl_mirror::rpc::function_hash(FREEZE_RPC),
            866326727u32 as u16
        );
    }

    #[tokio::test]
    async fn late_observers_resolve_ragdoll_hubs_independently() {
        use sl_core::EntityStore;
        let mut l = Lobby::new(2, Default::default()).await;
        let [owner, attacker] = [l.players[0], l.players[1]];
        l.set_role(owner, Role::ClassD);
        l.set_role(attacker, Role::Scp173);
        let handler = DamageHandler::scp(
            l.world.footprint(attacker),
            crate::damage::KILL,
            translations::SCP173,
        );
        let net = l
            .world
            .spawn_ragdoll(&mut l.server, owner, &handler)
            .unwrap();
        let snapshot = |world: &mut World| {
            let mut w = NetworkWriter::new();
            world.serialize(net, 0, &mut w, true).unwrap();
            w.as_slice().to_vec()
        };
        let mut expected = snapshot(&mut l.world);
        let name = u16::from_le_bytes([expected[1], expected[2]]).saturating_sub(1);
        let offset = 3 + usize::from(name) + 7;
        assert_eq!(expected[offset], l.world.player_id(attacker).unwrap() as u8);
        assert_eq!(
            *expected.last().unwrap(),
            l.world.player_id(owner).unwrap() as u8
        );
        l.server.destroy(attacker, &mut l.world);
        expected[offset] = 0;
        assert_eq!(snapshot(&mut l.world), expected);
        l.server.destroy(owner, &mut l.world);
        *expected.last_mut().unwrap() = 0;
        assert_eq!(snapshot(&mut l.world), expected);
    }

    #[tokio::test]
    async fn kill_spawns_ragdoll_and_sends_the_death_screen() {
        let mut l = Lobby::new(2, Default::default()).await;
        let [a, b] = [l.players[0], l.players[1]];
        l.set_role(a, Role::ClassD);
        l.set_role(b, Role::Scp173);
        let before = l.server.identity(a).unwrap().position;
        l.drain();
        let handler = DamageHandler::scp(
            l.world.footprint(b),
            crate::damage::KILL,
            translations::SCP173,
        );
        assert!(l.world.deal_damage(&mut l.server, a, handler));
        assert_eq!(l.world.current_role(a).unwrap().role, Role::Spectator);
        assert_eq!(
            l.server.identity(a).unwrap().position,
            [0., SPAWN_HEIGHT, 0.]
        );

        let (&net, data) = l.world.deaths.ragdolls.iter().next().unwrap();
        let ragdoll = l.server.identity(net).unwrap();
        assert_eq!(ragdoll.asset_id, 1548138668);
        assert_eq!(ragdoll.scale, [1.02; 3]);
        assert!((ragdoll.position[1] - (before[1] - 0.1)).abs() < 1. / 256. + 1e-4);
        assert_eq!((data.role, data.serial, data.hub), (Role::ClassD, 1, a));
        // Handler: Scp(4), zero velocity, attacker id, SCP-173 translation.
        let attacker = l.world.player_id(b).unwrap() as u8;
        let mut w = NetworkWriter::new();
        data.handler.write(&mut w, &|net| l.world.player_id(net));
        assert_eq!(w.as_slice(), [4, 0, 0, 0, 0, 0, 0, attacker, 16]);

        // Only the owner's RoleSyncInfo carries the KilledByPlayer death screen.
        let sync = l.outgoing(a, "PlayerRoles.RoleSyncInfo");
        let own = sync.iter().find(|m| m[2..6] == a.to_le_bytes()).unwrap();
        let mut screen = vec![Role::Spectator as u8, 255, 1];
        screen.extend(b.to_le_bytes());
        // A nickname that was never set reads "(null)".
        screen.extend(*b"\x07\0(null)");
        screen.push(Role::Scp173 as u8);
        assert_eq!(own[6..], screen);
        let other = l.outgoing(b, "PlayerRoles.RoleSyncInfo");
        assert_eq!(
            other.iter().find(|m| m[2..6] == a.to_le_bytes()).unwrap()[6..],
            [Role::Spectator as u8]
        );

        // Respawning restores the death position before the new role spawns.
        l.world.spectate(a, b);
        assert_eq!(l.world.deaths.spectating[&a], b);
        l.world.spectate(b, a);
        assert!(!l.world.deaths.spectating.contains_key(&b));
        l.world.server_set_role(
            &mut l.server,
            a,
            PlayerRoleManager {
                role: Role::Tutorial,
                flags: 0,
                ..Default::default()
            },
        );
        assert!((l.server.identity(a).unwrap().position[1] - before[1]).abs() < 0.01);
        assert!(!l.world.deaths.spectating.contains_key(&a));
    }

    #[tokio::test]
    async fn a_round_starts_with_someone_in_overwatch() {
        let mut l = Lobby::new(3, Default::default()).await;
        let [a, b, c] = l.players[..] else { panic!() };
        l.world.set_overwatch(&mut l.server, a, true);
        for id in [a, b, c] {
            l.set_role(id, Role::None);
        }
        // Placing the overwatch draws random numbers in the middle of the assignment.
        l.world.assign_roles(&mut l.server);
        let role = |id| l.world.current_role(id).unwrap().role;
        assert_eq!(role(a), Role::Overwatch);
        assert!([b, c].into_iter().all(|id| !matches!(role(id), Role::None | Role::Overwatch)));
    }

    #[tokio::test]
    async fn spawn_protection_overwatch_and_persistence() {
        let mut l = Lobby::new(2, Default::default()).await;
        let [a, b] = [l.players[0], l.players[1]];
        l.set_role(a, Role::NtfPrivate);
        let effects = |l: &Lobby| {
            l.world
                .get::<crate::state::PlayerEffectsController>(a, 2)
                .unwrap()
                .values[crate::damage::SPAWN_PROTECTED]
        };
        assert_eq!(effects(&l), 1);
        assert!(!l
            .world
            .deal_damage(&mut l.server, a, DamageHandler::warhead()));
        l.world
            .try_give_protection(&mut l.server, a, Role::NtfPrivate, Some(0.));
        l.world.tick_spawn_protection(&l.server);
        assert_eq!(effects(&l), 0);
        l.set_role(a, Role::ClassD);
        assert_eq!(effects(&l), 0);

        l.world.sessions.get_mut(&b).unwrap().user = Some("b@steam".into());
        l.world.set_overwatch(&mut l.server, b, true);
        assert_eq!(l.world.current_role(b).unwrap().role, Role::Overwatch);
        assert!(l.world.deaths.overwatch_users.contains("b@steam"));
        // A round restart resets the role to None without forgetting the user.
        l.set_role(b, Role::None);
        assert!(l.world.deaths.overwatch_users.contains("b@steam"));
        assert_eq!(l.world.set_overwatches(&mut l.server, &[a, b]), [b]);
        assert_eq!(
            l.world.current_role(b).unwrap().reason,
            RoleChangeReason::RoundStart
        );
        assert!(l.world.deaths.overwatch_users.contains("b@steam"));
        l.world.set_overwatch(&mut l.server, b, false);
        assert_eq!(l.world.current_role(b).unwrap().role, Role::Spectator);
        assert!(!l.world.deaths.overwatch_users.contains("b@steam"));
    }
}
