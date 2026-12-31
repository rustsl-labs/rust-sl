//! PlayerRoleManager, RoleSyncInfo and RoleAssigner.
use crate::HashSet;
use crate::unity_random::UnityRandom;
use crate::{world::Behaviour, World};
use rand::seq::SliceRandom;
use sl_core::Server;
use sl_plugin::{api::Player, types::SpawnFlags};
use sl_mirror::{message_id, NetworkWriter};
use std::time::Instant;

// Plugins use the same types.
pub use sl_plugin::types::{Faction, RoleChangeReason, RoleTypeId, Team};
use RoleTypeId as Role;

/// HitboxIdentity.IsEnemy(Team, Team).
pub fn is_enemy(attacker: Team, victim: Team) -> bool {
    if attacker == Team::Dead || victim == Team::Dead {
        return false;
    }
    if attacker == Team::Scps && victim == Team::Scps {
        return false;
    }
    attacker.faction() != victim.faction()
}

#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub struct SpawnPoint {
    pub waypoint: u8,
    pub relative: [f32; 3],
    pub yaw: f32,
}
impl SpawnPoint {
    pub(crate) fn write_position(&self, w: &mut NetworkWriter) {
        w.write_u8(self.waypoint);
        if self.waypoint != 0 {
            for axis in self.relative {
                w.write_i16((axis * 256.) as i16);
            }
        }
    }
    pub(crate) fn horizontal(&self) -> u16 {
        (self.yaw.rem_euclid(360.) / 360. * 65535.).round_ties_even() as u16
    }
    fn write(&self, w: &mut NetworkWriter) {
        self.write_position(w);
        w.write_u16(self.horizontal());
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PlayerRoleManager {
    /// UniqueLifeIdentifier, assigned with the role.
    pub life: u32,
    pub role: Role,
    pub reason: RoleChangeReason,
    pub flags: u8,
    pub point: SpawnPoint,
    pub disguise: Option<Role>,
    pub unit: u8,
    pub zombie_health: u16,
    pub confirm_revive: bool,
}
impl Default for PlayerRoleManager {
    fn default() -> Self {
        Self {
            life: 0,
            role: Role::None,
            reason: RoleChangeReason::None,
            flags: 255,
            point: SpawnPoint::default(),
            disguise: None,
            unit: 0,
            zombie_health: 400,
            confirm_revive: true,
        }
    }
}
impl Behaviour for PlayerRoleManager {}
impl PlayerRoleManager {
    pub(crate) fn write(&self, w: &mut NetworkWriter, id: u32, owner: bool, gameplay: bool) {
        w.write_u32(id);
        w.write_i8(self.visible_role(owner, gameplay) as i8);
        self.write_spawn_data(w, owner, &[]);
    }
    /// Whether CurrentRole is an IInventoryRole.
    pub(crate) fn has_inventory(&self) -> bool {
        self.role.is_human() || matches!(self.role, Role::Scp3114 | Role::Scp953)
    }
    pub(crate) fn visible_role(&self, owner: bool, gameplay: bool) -> Role {
        if self.role == Role::Overwatch && !owner && !gameplay {
            Role::Spectator
        } else {
            self.role
        }
    }
    /// `HumanRole.UsesUnitNames`.
    fn uses_units(&self) -> bool {
        use Role::*;
        matches!(self.role, NtfSpecialist | NtfSergeant | NtfCaptain | NtfPrivate | FacilityGuard)
    }
    pub(crate) fn write_spawn_data(&self, w: &mut NetworkWriter, owner: bool, extra: &[u8]) {
        use Role::*;
        if owner {
            w.write_u8(self.flags);
        }
        w.write_bytes(extra);
        match self.role {
            None | Destroyed | Filmmaker | Scp079 | DrivableChaosCar | CustomRole => return,
            Spectator | Overwatch => {
                if owner {
                    w.write_u8(0);
                } // SpectatorSpawnReason.None
                return;
            }
            _ if self.uses_units() => w.write_u8(self.unit),
            Scp0492 => {
                w.write_u16(self.zombie_health);
                w.write_bool(self.confirm_revive);
            }
            Flamingo | AlphaFlamingo | ZombieFlamingo | NtfFlamingo | ChaosFlamingo => {
                w.write_u8(self.reason as u8)
            }
            _ => {}
        }
        self.point.write(w);
    }
}

// Scp953DisguiseBase entries with _isDefaultOption enabled, in registry order.
const DISGUISES: [Role; 3] = [Role::ClassD, Role::FacilityGuard, Role::Scientist];
// RandomElement.RandomItem(predicate) samples each eligible item in order.
fn default_disguise(rng: &mut UnityRandom<impl crate::unity_random::Source>) -> Role {
    let mut chosen = DISGUISES[0];
    for (i, &role) in DISGUISES.iter().enumerate() {
        if rng.index(i + 1) == 0 {
            chosen = role;
        }
    }
    chosen
}

pub(crate) const MANAGER: usize = 23;
impl World {
    pub fn current_role(&self, id: u32) -> Option<&PlayerRoleManager> {
        self.get(id, MANAGER)
    }
    pub fn server_set_role(&mut self, srv: &mut Server, id: u32, mut role: PlayerRoleManager) {
        let Some(old) = self.current_role(id).map(|r| r.role) else {
            return;
        };
        let player = Player(id);
        if self.sessions.contains_key(&id) {
            let flags = SpawnFlags(role.flags & SpawnFlags::ALL.0);
            let event = ask!(self, srv, PlayerChangingRole { player, old, role: role.role, reason: role.reason, flags });
            let Some(asked) = event else { return };
            // A plugin may have taken a dummy away.
            if self.current_role(id).is_none() {
                return;
            }
            (role.role, role.reason) = (asked.role, asked.reason);
            role.flags = role.flags & !SpawnFlags::ALL.0 | asked.flags.0;
        }
        if role.role == Role::CustomRole {
            role.role = Role::None;
        }
        // HumanRole.Init: everybody belongs to the last unit. A wave gives them its own.
        if role.uses_units() && !matches!(role.reason, RoleChangeReason::Respawn | RoleChangeReason::RespawnMiniwave) {
            role.unit = self.waves.units().len().saturating_sub(1).min(255) as u8;
        }
        // PlayerRoleManager.OnServerRoleSet, before InitializeNewRole.
        self.round_on_role_set(id, role.role, role.reason);
        self.escape_objective(srv, id, role.role, role.reason);
        self.achievements_role_set(srv, id, role.role, role.reason);
        self.afk_role_changed(id);
        self.chaos_car_role(id, role.role);
        self.waves.health_tracker.remove(&id);
        self.recontainer_role_set(srv, id, role.role);
        self.scp1509_role_set(id);
        self.scp127_role_set(id);
        self.firearms_role_set(srv, id, role.role);
        let PlayerRoleManager { role: prev, life: prev_life, .. } = *self.current_role(id).unwrap();
        self.remember_role(id);
        if prev == Role::Scp106 && role.role == Role::Spectator && role.reason == RoleChangeReason::Died {
            self.traumatized_role_changed(id);
        }
        self.reset_subcontrollers(id);
        self.wave_role_changed(srv, id, prev, role.role, role.reason);
        self.reset_appearance(srv, id);
        self.doctor_role_change(id, prev, &mut role);
        self.skeleton_change(srv, id, role.role);
        self.reset_subroutines(id);
        self.stop_computer(id);
        if role.role == Role::Scp079 {
            self.start_computer(srv, id);
        }
        // InitializeNewRole: the old role's DisableRole runs before any spawnpoint.
        self.spectator_disable(srv, id, prev);
        // RoleSpawnpointManager evaluates the handler before UseSpawnpoint.
        // Scp953SpawnpointHandler draws a disguise on every TryGetSpawnpoint.
        if role.role == Role::Scp953 {
            role.disguise = Some(default_disguise(&mut crate::unity_random::stream()));
        }
        let spawn = self
            .conditional_spawn(srv, id, role.role, role.reason)
            .or_else(|| self.layout.spawn(role.disguise.unwrap_or(role.role)))
            .filter(|_| role.flags & 2 != 0 && role.point.waypoint == 0)
            // Scp1507Role.SpawnpointHandler is null after a revival.
            .filter(|_| !(role.reason == RoleChangeReason::Revived && crate::movement::visibility::flamingo(role.role)));
        let spawn = spawn.and_then(|(position, point)| {
            let yaw = self.layout.world_yaw(point.waypoint, point.yaw);
            let asked = ask!(self, srv, PlayerSpawning { player, role: role.role, position: position.into(), yaw })?;
            if asked.position == position.into() && asked.yaw == yaw {
                return Some((position, point));
            }
            let position = crate::plugins::point(asked.position);
            Some((position, self.layout.relative(position, crate::plugins::finite(asked.yaw))?))
        });
        if let Some((position, point)) = spawn {
            if let Some(identity) = srv.identity_mut(id) {
                identity.position = position;
            }
            role.point = point;
        }
        // Applying the initial disguise samples one priority per verified hub
        // after the spawn handler has finished, even without a stolen name.
        self.fox_role_change(id, &mut role);
        self.reset_movement(srv, id, &mut role);
        role.life = self.metrics.next_life();
        *self.edit::<PlayerRoleManager>(id, MANAGER, 0) = role;
        // Scp914UpgradeHandler checks PreviousOwner.LifeIdentifier, even on
        // a respawn into the same role. Discard expired pickup ownership.
        for body in self.inventory.pickups.bodies.values_mut() {
            if body.previous_owner == Some(id) {
                body.previous_owner = None;
            }
        }
        self.metrics.role_changed(prev_life, role.life, role.role, role.reason);
        self.hazards_role_changed(id);
        self.clouds_role_changed(id);
        self.scp939_role_change(id, role.role);
        if let Some(session) = self.sessions.get_mut(&id) {
            session.voice.begin();
        }
        self.scp173_role_change(srv, id, role.role);
        self.scp1507_role_change(id, role.role);
        self.scanner_role_changed(srv, id, prev, role.role);
        self.protection_role_changed(id, prev, role.role);
        // SpawnObject seeds the hume controller and parks spectators, then the
        // OnRoleChanged subscribers run in registration order.
        self.spectator_spawn(srv, id, role.role);
        self.spawn_hume(srv, id, role.role);
        self.stats_role_changed(srv, id, &role);
        self.effects_role_changed(srv, id, prev, role.role);
        self.settings_role_changed(id);
        self.inventory.gifts.role_changed(id);
        self.reset_usables(srv, id);
        self.track_overwatch(id, prev, &role);
        self.disarmed_role_changed(srv, id, prev);
        self.inventory_role_changed(srv, id, role.role, role.reason, role.flags);
        role.point.yaw = self.layout.world_yaw(role.point.waypoint, role.point.yaw);
        for receiver in self.sessions.keys().copied().collect::<Vec<_>>() {
            self.initial_role(srv, receiver, id, role);
        }
        self.fox_spawned(srv, id);
        self.fox_menus_role_changed(srv);
        // A death screen nobody consumed (no owner connection) is dropped.
        self.take_death_screen(id);
        self.outline_role_changed(srv, id);
        self.warhead_role_changed(srv, id);
        if let Some((position, _)) = spawn {
            tell!(self, srv, PlayerSpawned { player, role: role.role, position: position.into(), yaw: role.point.yaw });
        }
        if self.sessions.contains_key(&id) {
            let flags = SpawnFlags(role.flags & SpawnFlags::ALL.0);
            tell!(self, srv, PlayerChangedRole { player, old, role: role.role, reason: role.reason, flags });
        }
    }
    pub(crate) fn role_pack(&mut self, srv: &Server, receiver: u32) -> NetworkWriter {
        let ids = self.hub_ids();
        let mut w = NetworkWriter::new();
        w.write_u16(const { message_id("PlayerRoles.RoleSyncInfoPack") });
        w.write_u16(ids.len() as u16);
        let gameplay = self.sessions[&receiver].permissions & 0x800 != 0;
        for id in ids {
            let role = self.live_role(srv, id);
            self.cache_role(receiver, id, role.visible_role(id == receiver, gameplay));
            role.write(&mut w, id, id == receiver, gameplay);
        }
        w
    }
    fn spawn_role(&mut self, srv: &mut Server, id: u32, role: Role, reason: RoleChangeReason) {
        self.server_set_role(
            srv,
            id,
            PlayerRoleManager {
                role,
                reason,
                ..Default::default()
            },
        );
    }
    pub(crate) fn late_join(&mut self, srv: &mut Server, id: u32) {
        let Some(assignment) = self.assignment.as_mut() else {
            return;
        };
        let Some(user) = self.sessions[&id].user.as_ref() else {
            return;
        };
        let role = if assignment.spawned.insert(user.clone())
            && assignment.start.elapsed().as_secs_f64()
                <= f64::from(self.auth.config.late_join_time)
        {
            assignment.next_human()
        } else {
            Role::Spectator
        };
        self.spawn_role(srv, id, role, RoleChangeReason::LateJoin);
    }
    fn choose_players(
        &self,
        players: &mut Vec<u32>,
        count: usize,
        rng: &mut UnityRandom<impl crate::unity_random::Source>,
    ) -> Vec<u32> {
        let now = crate::chance::utc().unix_timestamp();
        // Hold a stable sidecar lock across the ticket file replacement.
        let locked = self
            .ticket_path
            .as_deref()
            .and_then(|path| match lock_tickets(path) {
                Ok(lock) => Some((path, lock)),
                Err(e) => {
                    eprintln!("Could not lock SCP tickets: {e}");
                    None
                }
            });
        let path = locked.as_ref().map(|(path, _)| *path);
        let data = match path.map(std::fs::read_to_string) {
            Some(Ok(data)) => Some(data),
            Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => {
                eprintln!("Could not load SCP tickets: {e}");
                None
            }
            _ => Some(String::new()),
        };
        let mut tickets = parse_tickets(data.as_deref().unwrap_or_default(), now);
        let user = |id: &u32| self.sessions[id].user.as_deref().unwrap();
        let opted_out = |id: &u32| {
            self.sessions[id]
                .settings
                .spawn
                .as_ref()
                .is_some_and(|p| p.0)
        };
        let mut values: Vec<_> = players
            .iter()
            .map(|id| {
                if opted_out(id) {
                    0
                } else {
                    tickets.get(user(id)).map_or(10, |v| v.0)
                }
            })
            .collect();
        pick_tickets(players, &mut values, count, rng);
        let humans = players.split_off(count);
        for id in &humans {
            if !opted_out(id) {
                let entry = tickets.entry(user(id)).or_insert((10, now));
                *entry = (entry.0.saturating_add(2), now);
            }
        }
        for id in players {
            tickets.insert(user(id), (10, now));
        }
        if let Some(path) = path.filter(|_| data.is_some()) {
            let mut text = String::new();
            use std::fmt::Write;
            for (name, (count, last)) in tickets {
                if !name.contains([';', '\n', '\r']) {
                    writeln!(text, "{name};{count};{last}").unwrap();
                }
            }
            if let Err(e) = save_tickets(path, text.as_bytes()) {
                eprintln!("Could not save SCP tickets: {e}");
            }
        }
        humans
    }
    pub(crate) fn round_seconds(&self) -> f64 {
        self.assignment.as_ref().map_or(0., |a| a.start.elapsed().as_secs_f64())
    }

    pub(crate) fn assign_roles(&mut self, srv: &mut Server) {
        let mut rng = crate::unity_random::stream();
        let mut players: Vec<_> = self
            .sessions
            .iter()
            .filter_map(|(&id, s)| {
                (s.user.is_some()
                    && matches!(self.current_role(id)?.role, Role::None | Role::Spectator))
                .then_some(id)
            })
            .collect();
        players.sort_unstable();
        let (mut assignment, count, overflow) = Assignment::new(&self.auth.config, players.len());
        self.scp_overflow = overflow;
        // PersistentOverwatchTracker.SetOverwatches; CheckPlayer then skips them.
        let overwatch = self.set_overwatches(srv, &players);
        players.retain(|id| !overwatch.contains(id));
        let scps = choose_scps(count, self.holiday, &mut rng);
        let mut humans = self.choose_players(&mut players, count, &mut rng);
        let mut roles = Vec::new();
        for (i, &role) in scps.iter().enumerate() {
            let scores: Vec<_> = players
                .iter()
                .map(|id| {
                    let preference = |r: Role| {
                        self.sessions[id]
                            .settings
                            .spawn
                            .as_ref()
                            .and_then(|p| p.1.iter().find(|(role, _)| *role == r as i8))
                            .map_or(0, |&(_, weight)| i32::from(weight))
                    };
                    preference(role) - scps[i + 1..].iter().copied().map(preference).sum::<i32>()
                })
                .collect();
            let min = scores.iter().copied().min().unwrap().min(1);
            let weights: Vec<_> = scores
                .iter()
                .map(|&s| ((s - min + 1) as f32).powf(players.len() as f32))
                .collect();
            let index = weighted(&weights, &mut rng);
            roles.push((players.remove(index), role));
        }
        let mut queue: Vec<_> = (0..humans.len()).map(|_| assignment.next_human()).collect();
        // CollectionExtensions.ShuffleList uses its own System.Random.
        queue.shuffle(&mut crate::chance::Chance);
        for role in queue {
            let score = |id: &u32| {
                let user = self.sessions[id].user.as_ref().unwrap();
                self.human_history
                    .get(user)
                    .map_or(0, |h| h.iter().filter(|&&r| r == role).count())
            };
            let min = humans.iter().map(score).min().unwrap();
            let candidates: Vec<_> = humans
                .iter()
                .enumerate()
                .filter_map(|(i, id)| (score(id) == min).then_some(i))
                .collect();
            let winner = candidates[rng.index(candidates.len())];
            let id = humans.remove(winner);
            let user = self.sessions[&id].user.clone().unwrap();
            let history = self.human_history.entry(user).or_default();
            history.rotate_left(1);
            history[4] = role;
            roles.push((id, role));
        }
        // SCP-953 assigns its disguise after other spawnpoint handlers.
        roles.sort_by_key(|(_, r)| match r {
            Role::Scp953 => 2,
            Role::Scp079 => 1,
            r if SCPS.contains(r) => 0,
            _ => 1,
        });
        for (id, role) in roles {
            assignment
                .spawned
                .insert(self.sessions[&id].user.clone().unwrap());
            self.spawn_role(srv, id, role, RoleChangeReason::RoundStart);
        }
        self.assignment = Some(assignment);
    }
}

fn parse_tickets(data: &str, now: i64) -> std::collections::BTreeMap<&str, (i32, i64)> {
    data.trim_start_matches('\u{feff}')
        .lines()
        .filter_map(|line| {
            let mut fields = line.split(';');
            let name = fields.next()?;
            let count = fields.next()?.parse::<i32>().ok()?.max(0);
            let last = fields.next()?.parse::<i64>().ok()?;
            (fields.next().is_none() && last >= now - 1_296_000).then_some((name, (count, last)))
        })
        .collect()
}

fn lock_tickets(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let file = std::fs::File::options()
        .create(true)
        .append(true)
        .read(true)
        .open(path.with_added_extension("lock"))?;
    file.lock()?;
    Ok(file)
}

fn save_tickets(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_added_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&tmp, data)?;
    std::fs::rename(tmp, path)
}

fn pick_tickets(players: &mut [u32], tickets: &mut [i32], count: usize, rng: &mut UnityRandom<impl crate::unity_random::Source>) {
    if count == 0 {
        return;
    }
    let max = *tickets.iter().max().unwrap();
    let top: Vec<_> = tickets
        .iter()
        .enumerate()
        .filter_map(|(i, &t)| (t == max).then_some(i))
        .collect();
    // ScpPlayerPicker.GenerateList:75 only breaks ties. Range(0,1) at
    // line 110 is still consumed for a sole remaining zero-weight player.
    let first = if top.len() > 1 {
        top[rng.index(top.len())]
    } else {
        top[0]
    };
    players[..=first].rotate_right(1);
    tickets[..=first].rotate_right(1);
    let mut weights: Vec<_> = tickets[1..]
        .iter()
        .map(|&t| i64::from(t).wrapping_pow(count as u32 - 1))
        .collect();
    let mut sum = weights.iter().copied().fold(0i64, i64::wrapping_add);
    for i in 1..count {
        let winner = if sum <= 0 {
            rng.index(weights.len())
        } else {
            let mut roll = f64::from(rng.value()) * sum as f64;
            let idx = weights
                .iter()
                .position(|&w| {
                    roll -= w as f64;
                    roll <= 0.
                })
                .unwrap_or(weights.len() - 1);
            sum = sum.wrapping_sub(weights[idx]);
            idx
        };
        weights.remove(winner);
        players[i..=i + winner].rotate_right(1);
        tickets[i..=i + winner].rotate_right(1);
    }
}

#[test]
fn stock_random_sequence() {
    let mut rng = UnityRandom::seed(1234);
    pick_tickets(&mut [1, 2], &mut [10, 0], 1, &mut rng);
    assert_eq!(rng.0, UnityRandom::seed(1234).0);
    pick_tickets(&mut [1, 2], &mut [10, 0], 2, &mut rng); // Range(0,1)
    pick_tickets(&mut [1, 2], &mut [10, 10], 1, &mut rng); // Range(0,2)
    default_disguise(&mut rng); // Range(0,1), Range(0,2), Range(0,3)
    assert_eq!(rng.0, [3496203776, 3452947669, 1278673611, 4169168310]);
}

pub(crate) struct Assignment {
    start: Instant,
    spawned: HashSet<String>,
    humans: Vec<Role>,
    clock: usize,
}
impl Assignment {
    fn new(config: &sl_config::GameConfig, players: usize) -> (Self, usize, Option<f32>) {
        let queue: Vec<_> = config
            .team_respawn_queue
            .bytes()
            .filter(|b| matches!(b, b'0'..=b'7'))
            .collect();
        // RoleAssigner flags overflow as soon as the SCP count reaches the cap,
        // scaling hume shields by the players still left in the queue.
        let mut count = 0;
        let mut overflow = None;
        for (i, &b) in queue.iter().cycle().take(players).enumerate() {
            if b == b'0' {
                count += 1;
                if count == SCPS.len() && !config.allow_scp_overflow {
                    overflow = Some(1. + (players - i) as f32 * 0.05);
                    break;
                }
            }
        }
        let humans = queue
            .into_iter()
            .filter(|&b| b != b'0')
            .map(|b| match b {
                b'1' => Role::FacilityGuard,
                b'3' => Role::Scientist,
                _ => Role::ClassD,
            })
            .collect();
        (
            Self {
                humans,
                clock: 0,
                start: Instant::now(),
                spawned: HashSet::default(),
            },
            count,
            overflow,
        )
    }
    fn next_human(&mut self) -> Role {
        if self.humans.is_empty() {
            return Role::ClassD;
        }
        let role = self.humans[self.clock % self.humans.len()];
        self.clock += 1;
        role
    }
}

// SCP-3114 counts toward the cap but is unavailable outside holiday builds.
const SCPS: [Role; 8] = [
    Role::Scp173,
    Role::Scp106,
    Role::Scp049,
    Role::Scp079,
    Role::Scp096,
    Role::Scp939,
    Role::Scp953,
    Role::Scp3114,
];
fn weighted(weights: &[f32], rng: &mut UnityRandom<impl crate::unity_random::Source>) -> usize {
    let roll = weights.iter().sum::<f32>() * rng.value();
    let mut cumulative = 0.;
    for (i, &weight) in weights.iter().enumerate() {
        cumulative += weight;
        if cumulative >= roll {
            return i;
        }
    }
    weights.len() - 1
}
fn choose_scps(count: usize, holiday: crate::Holiday, rng: &mut UnityRandom<impl crate::unity_random::Source>) -> Vec<Role> {
    let skeleton = matches!(
        holiday,
        crate::Holiday::Christmas | crate::Holiday::Halloween
    );
    use Role::*;
    let mut chosen = Vec::new();
    while chosen.len() < count {
        let weights = SCPS.map(|r| {
            if chosen.contains(&r) {
                0.
            } else {
                match r {
                    Scp3114 if !skeleton => 0.,
                    Scp079 if chosen.contains(&Scp096) => 0.,
                    Scp079 => chosen.len() as f32,
                    Scp096 if chosen.is_empty() || chosen.contains(&Scp079) => 0.,
                    Scp953 => 2.,
                    _ => 1.,
                }
            }
        });
        if weights.iter().all(|&w| w == 0.) {
            let counts = SCPS.map(|r| {
                if r == Scp3114 && !skeleton {
                    usize::MAX
                } else {
                    chosen.iter().filter(|&&v| v == r).count()
                }
            });
            let min = *counts.iter().min().unwrap();
            let backup: Vec<_> = SCPS
                .iter()
                .zip(counts)
                .filter_map(|(&role, n)| (n == min).then_some(role))
                .collect();
            chosen.push(backup[rng.index(backup.len())]);
        } else {
            let mut roll = rng.float(0., weights.iter().sum());
            let i = weights
                .iter()
                .position(|w| {
                    roll -= w;
                    roll < 0.
                })
                // ScpSpawner.cs:79 falls back to the last entry whatever its weight.
                .unwrap_or(SCPS.len() - 1);
            chosen.push(SCPS[i]);
        }
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_disguises_share_human_spawn_handlers() {
        let mut layout = crate::layout::Layout::generate(25);
        for role in DISGUISES {
            assert!(layout.spawn(role).is_some());
        }
    }
    #[test]
    fn ticket_lock_survives_file_replacement() {
        let path = std::env::temp_dir().join(format!("sl-tickets-{}", rand::random::<u64>()));
        let lock = lock_tickets(&path).unwrap();
        save_tickets(&path, b"first").unwrap();
        save_tickets(&path, b"second").unwrap();
        let other = std::fs::File::open(path.with_added_extension("lock")).unwrap();
        assert!(matches!(
            other.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        drop(lock);
        other.try_lock().unwrap();
        drop(other);
        std::fs::remove_file(path.with_added_extension("lock")).unwrap();
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn ticket_expiry_priority_and_opt_out() {
        let entries = parse_tickets("a;24;1\nb;12;0\nc;10;2\nbad", 1_296_001);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries["a"].0, 24);
        let mut players = [1, 2, 3];
        pick_tickets(&mut players, &mut [0, 10, 24], 2, &mut UnityRandom::seed(1));
        assert_eq!(players, [3, 2, 1]);
    }
    #[test]
    fn role_payloads_follow_owner_and_role() {
        let body = |role, owner| {
            let mut w = NetworkWriter::new();
            PlayerRoleManager {
                role,
                reason: RoleChangeReason::LateJoin,
                ..Default::default()
            }
            .write(&mut w, 1, owner, false);
            w.as_slice()[4..].to_vec()
        };
        assert_eq!(body(Role::None, true), [255, 255]);
        assert_eq!(body(Role::Scp079, false), [7]);
        assert_eq!(body(Role::FacilityGuard, true), [15, 255, 0, 0, 0, 0]);
        assert_eq!(body(Role::Scientist, false), [6, 0, 0, 0]);
        assert_eq!(body(Role::Spectator, true), [2, 255, 0]);
        assert_eq!(body(Role::Overwatch, false), [2]);
        assert_eq!(body(Role::Scp0492, false), [10, 144, 1, 1, 0, 0, 0]);
        assert_eq!(body(Role::NtfFlamingo, false), [28, 2, 0, 0, 0]);
        let mut w = NetworkWriter::new();
        SpawnPoint {
            waypoint: 32,
            relative: [1., -1., 256.],
            yaw: 90.,
        }
        .write(&mut w);
        assert_eq!(w.as_slice(), &[32, 0, 1, 0, 255, 255, 127, 0, 64]);
    }
    #[test]
    fn queue_cycles_and_overflow_uses_least_frequent_scps() {
        let mut cfg = sl_config::GameConfig {
            team_respawn_queue: "40x31".into(),
            ..Default::default()
        };
        let (mut a, count, overflow) = Assignment::new(&cfg, 50);
        assert_eq!(count, 8);
        // Queue 4031 puts the eighth SCP at index 29: 1 + (50 - 29) * 0.05.
        assert_eq!(overflow, Some(1. + 21. * 0.05));
        assert_eq!(
            [
                a.next_human(),
                a.next_human(),
                a.next_human(),
                a.next_human()
            ],
            [
                Role::ClassD,
                Role::Scientist,
                Role::FacilityGuard,
                Role::ClassD
            ]
        );
        cfg.allow_scp_overflow = true;
        assert_eq!(Assignment::new(&cfg, 50).1, 13);
        assert_eq!(Assignment::new(&cfg, 50).2, None);
        for holiday in [crate::Holiday::Christmas, crate::Holiday::Halloween] {
            let roles = choose_scps(16, holiday, &mut UnityRandom::seed(1));
            assert_eq!(roles.iter().filter(|&&r| r == Role::Scp3114).count(), 2);
        }
        let roles = choose_scps(14, crate::Holiday::None, &mut UnityRandom::seed(1));
        assert!(!matches!(roles[0], Role::Scp079 | Role::Scp096));
        for r in &SCPS[..7] {
            assert_eq!(roles.iter().filter(|v| *v == r).count(), 2);
        }
    }
}
