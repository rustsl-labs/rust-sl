//! Round lifecycle: RoundSummary (end conditions and summary), RoundRestart and the
//! round related RemoteAdmin / server console commands.
use crate::HashSet;
use crate::{
    damage::{translations, DamageHandler, Kind},
    roles::{Faction, RoleChangeReason, RoleTypeId as Role, Team},
    state::{CharacterClassManager, RoundStart, Summary},
    World,
};
use sl_core::{ConnId, Server, RELIABLE};
use sl_mirror::{rpc::function_hash, NetworkMessage, NetworkReader, NetworkWriter};
use sl_plugin::{command::CommandOrigin, events::RoundEndCheck};
use tracing::info;

pub(crate) const SHOW_SUMMARY_RPC: &str = "System.Void RoundSummary::RpcShowRoundSummary(RoundSummary/SumInfo_ClassList,RoundSummary/SumInfo_ClassList,RoundSummary/LeadingTeam,System.Int32,System.Int32,System.Int32,System.Int32,System.Int32)";
pub(crate) const HIDE_SUMMARY_RPC: &str = "System.Void RoundSummary::RpcHideRoundSummary()";
pub(crate) const DIM_SCREEN_RPC: &str = "System.Void RoundSummary::RpcDimScreen()";
pub(crate) const UNDIM_SCREEN_RPC: &str = "System.Void RoundSummary::RpcUndimScreen()";
const ROUND_STARTED_RPC: &str = "System.Void CharacterClassManager::RpcRoundStarted()";

/// `_ProcessServerSideCode` polling interval.
const CHECK_INTERVAL: f32 = 2.5;
/// No round ends during the first 15 s after RoundSummary.Start.
const MIN_ROUND_TIME: f32 = 15.;
/// Delay between the end decision and RpcShowRoundSummary.
const SUMMARY_DELAY: f32 = 1.5;
/// `RoundRestart.DefaultBootup`.
const DEFAULT_BOOTUP: f32 = 25.;
/// `PlayerPermissions.RoundEvents`.
const ROUND_EVENTS: u64 = 0x200;
const NO_PERMISSION: &str =
    "You don't have permissions to execute this command.\nRequired permission: RoundEvents";
const LOBBY_ONLY: &str = "This command can only be ran while in the lobby.";

/// `RoundSummary.SumInfo_ClassList`, in generated writer order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SumInfo {
    pub class_ds: i32,
    pub scientists: i32,
    pub chaos_insurgents: i32,
    pub mtf_and_guards: i32,
    pub scps_except_zombies: i32,
    pub zombies: i32,
    pub warhead_kills: i32,
    pub flamingos: i32,
}
impl SumInfo {
    pub fn write(&self, w: &mut NetworkWriter) {
        for v in [
            self.class_ds,
            self.scientists,
            self.chaos_insurgents,
            self.mtf_and_guards,
            self.scps_except_zombies,
            self.zombies,
            self.warhead_kills,
            self.flamingos,
        ] {
            w.write_i32(v);
        }
    }
    /// `ModifySpawnedTeam`.
    fn modify_spawned_team(&mut self, team: Team, amount: i32) {
        match team {
            Team::ChaosInsurgency => self.chaos_insurgents += amount,
            Team::ClassD => self.class_ds += amount,
            Team::FoundationForces => self.mtf_and_guards += amount,
            Team::Scientists => self.scientists += amount,
            Team::Scps => self.scps_except_zombies += amount,
            _ => {}
        }
    }
    /// One hub of the `_ProcessServerSideCode` census.
    fn count(&mut self, role: Role) {
        match role.team() {
            Team::ClassD => self.class_ds += 1,
            Team::ChaosInsurgency => self.chaos_insurgents += 1,
            Team::FoundationForces => self.mtf_and_guards += 1,
            Team::Scientists => self.scientists += 1,
            Team::Flamingos => self.flamingos += 1,
            Team::Scps if role == Role::Scp0492 => self.zombies += 1,
            Team::Scps => self.scps_except_zombies += 1,
            _ => {}
        }
    }
}

pub use sl_plugin::types::LeadingTeam;

/// How many sides (facility, chaos and Class-D, SCPs, flamingos, extra targets) are left, and
/// the one that leads. `_ProcessServerSideCode` ends the round once at most one remains.
fn sides(list: &SumInfo, extra_targets: i32) -> (usize, LeadingTeam) {
    let facility = list.mtf_and_guards + list.scientists;
    let chaos = list.chaos_insurgents + list.class_ds;
    let anomalies = list.scps_except_zombies + list.zombies;
    let sides = [facility, chaos, anomalies, list.flamingos, extra_targets]
        .into_iter()
        .filter(|n| *n > 0)
        .count();
    let leading = if facility > 0 {
        LeadingTeam::FacilityForces
    } else if anomalies > 0 {
        LeadingTeam::Anomalies
    } else if chaos > 0 {
        LeadingTeam::ChaosInsurgency
    } else if list.flamingos > 0 {
        LeadingTeam::Flamingos
    } else {
        LeadingTeam::Draw
    };
    (sides, leading)
}

/// `RpcShowRoundSummary` arguments.
#[allow(clippy::too_many_arguments)]
pub fn summary_payload(
    start: &SumInfo,
    finish: &SumInfo,
    leading: LeadingTeam,
    escaped_class_d: i32,
    escaped_scientists: i32,
    scp_kills: i32,
    restart_cd: i32,
    seconds: i32,
) -> NetworkWriter {
    let mut w = NetworkWriter::new();
    start.write(&mut w);
    finish.write(&mut w);
    w.write_u8(leading as u8);
    for v in [escaped_class_d, escaped_scientists, scp_kills, restart_cd, seconds] {
        w.write_i32(v);
    }
    w
}

/// `RoundRestarting.RoundRestartType`.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoundRestartType {
    RegularRestart,
    ServerRebootRestart,
    RedirectRestart,
}

/// `RoundRestarting.RoundRestartMessage`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoundRestartMessage {
    pub kind: RoundRestartType,
    pub reconnect_delay: f32,
    pub new_port: u16,
}
impl RoundRestartMessage {
    pub fn regular() -> Self {
        Self {
            kind: RoundRestartType::RegularRestart,
            reconnect_delay: 0.,
            new_port: 0,
        }
    }
    pub fn reboot(delay: f32) -> Self {
        Self {
            kind: RoundRestartType::ServerRebootRestart,
            reconnect_delay: delay,
            new_port: 0,
        }
    }
    pub fn redirect(port: u16, delay: f32) -> Self {
        Self {
            kind: RoundRestartType::RedirectRestart,
            reconnect_delay: delay,
            new_port: port,
        }
    }
}
impl<'a> NetworkMessage<'a> for RoundRestartMessage {
    const FULL_NAME: &'static str = "RoundRestarting.RoundRestartMessage";
    fn write(&self, w: &mut NetworkWriter) -> sl_mirror::Result<()> {
        w.write_u8(self.kind as u8);
        match self.kind {
            RoundRestartType::RegularRestart => return Ok(()),
            RoundRestartType::RedirectRestart => w.write_u16(self.new_port),
            RoundRestartType::ServerRebootRestart => {}
        }
        w.write_u8(self.reconnect_delay.clamp(0., 255.).ceil() as u8);
        Ok(())
    }
    fn read(r: &mut NetworkReader<'a>) -> sl_mirror::Result<Self> {
        let kind = match r.read_u8()? {
            0 => RoundRestartType::RegularRestart,
            1 => RoundRestartType::ServerRebootRestart,
            2 => RoundRestartType::RedirectRestart,
            _ => return Err(sl_mirror::Error::Invalid("restart type")),
        };
        let mut msg = Self {
            kind,
            reconnect_delay: 0.,
            new_port: 0,
        };
        match kind {
            RoundRestartType::RegularRestart => return Ok(msg),
            RoundRestartType::RedirectRestart => msg.new_port = r.read_u16()?,
            RoundRestartType::ServerRebootRestart => {}
        }
        msg.reconnect_delay = f32::from(r.read_u8()?);
        Ok(msg)
    }
}

/// `ServerStatic.NextRoundAction`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NextRoundAction {
    #[default]
    DoNothing,
    Restart,
    Shutdown,
}

/// OutputCodes of the exit actions.
pub(crate) mod exit_action {
    use super::RoundEvent;
    pub const RESET: RoundEvent = RoundEvent::Output(19);
    pub const SHUTDOWN: RoundEvent = RoundEvent::Output(20);
    pub const RESTART: RoundEvent = RoundEvent::Output(22);
}

/// Process level side effects of a round restart, handled by the server binary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoundEvent {
    /// `DelayConnections = true`, `IdleMode.PauseIdleMode = true`.
    RestartTriggered,
    /// Apply config files between network dispatch and the next frame.
    ReloadConfig { player: Option<u32>, command: &'static str },
    /// The facility was reloaded and the host hub started (`CharacterClassManager.Start`):
    /// `DelayConnections = false`, `IdleMode.PauseIdleMode = false`.
    Restarted,
    /// ExternalLookupCommand's request; `finish_external_lookup` takes the answer.
    ExternalLookup { player: u32, user: String, url: String },
    /// IpCommand: ip.php of the central servers, printed on the console.
    PublicIp,
    /// CheaterReport's requests; `finish_report` takes each answer.
    Report(Box<crate::Report>),
    /// `DelayConnections = true`, leaving and pausing the idle mode.
    DelayConnections,
    /// `IdleMode.SetIdleMode`.
    Idle(bool),
    /// `ServerConsole.AddOutputEntry` of an OutputCodes value, for LocalAdmin.
    Output(u8),
    /// `Shutdown.Quit`. `restart` suppresses the shutdown broadcast.
    Quit { restart: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    /// `yield return Timing.WaitForSeconds(2.5f)` at the top of the loop.
    Waiting(f32),
    /// The 1.5 s before RpcShowRoundSummary.
    Ending {
        remaining: f32,
        leading: LeadingTeam,
        list: SumInfo,
    },
    /// `InitiateRoundEnd`: `restart_cd - 1` s, then RpcDimScreen and 1 s more.
    Restarting { remaining: f32, dimmed: bool },
}

/// The server side of the RoundSummary NetworkBehaviour and its per-round statics.
#[derive(Clone, Debug)]
pub(crate) struct RoundSummary {
    pub net_id: u32,
    pub component: usize,
    pub keep_round_on_one: bool,
    pub is_round_ended: bool,
    /// A plugin ends the round, whoever is left.
    forced: bool,
    pub class_list_start: SumInfo,
    pub kills: i32,
    pub escaped_class_d: i32,
    pub escaped_scientists: i32,
    pub surviving_scps: i32,
    pub killed_by_scps: i32,
    pub changed_into_zombies: i32,
    /// `Time.unscaledTime - time` of the coroutine.
    alive: f32,
    phase: Phase,
}
impl RoundSummary {
    /// `RoundSummary.Start` on the server.
    pub fn new(net_id: u32, component: usize, keep_round_on_one: bool) -> Self {
        Self {
            net_id,
            component,
            keep_round_on_one,
            is_round_ended: false,
            forced: false,
            class_list_start: SumInfo::default(),
            kills: 0,
            escaped_class_d: 0,
            escaped_scientists: 0,
            surviving_scps: 0,
            killed_by_scps: 0,
            changed_into_zombies: 0,
            alive: 0.,
            phase: Phase::Waiting(CHECK_INTERVAL),
        }
    }
}

/// Static round state that outlives the facility scene, plus the current RoundSummary.
#[derive(Default)]
pub(crate) struct RoundControl {
    /// `RoundSummary.RoundLock`.
    pub round_lock: bool,
    /// `RoundStart.LobbyLock`.
    pub lobby_lock: bool,
    /// `RoundRestart.UptimeRounds`.
    pub uptime_rounds: i32,
    /// `ServerStatic.StopNextRound`.
    pub next_round: NextRoundAction,
    /// `ServerStatic.ShutdownRedirectPort`.
    pub redirect_port: u16,
    /// Seconds before a redirect quits.
    pub quit_in: Option<f32>,
    /// `IdleMode.IdleModeActive`, updated by the server binary.
    pub idle: bool,
    /// `RoundRestart._bootupTime`.
    pub bootup_time: Option<f32>,
    /// A command asked for `RoundRestart.ServerRestartRound`; it runs on the next update so
    /// no handler loses its hub mid-message.
    pub restart_pending: bool,
    pub events: Vec<RoundEvent>,
    pub summary: Option<RoundSummary>,
}
impl RoundControl {
    /// The statics carried into the next round.
    pub fn carry(&mut self) -> Self {
        Self {
            round_lock: self.round_lock,
            lobby_lock: self.lobby_lock,
            uptime_rounds: self.uptime_rounds,
            next_round: self.next_round,
            redirect_port: self.redirect_port,
            quit_in: self.quit_in,
            idle: self.idle,
            bootup_time: self.bootup_time,
            restart_pending: false,
            events: std::mem::take(&mut self.events),
            summary: None,
        }
    }
}

/// Who runs a command: a RemoteAdmin player or the dedicated server console (full permissions).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CommandSender {
    Player(u32),
    Console,
}
impl CommandSender {
    pub(crate) fn player(self) -> Option<u32> {
        match self {
            Self::Player(id) => Some(id),
            Self::Console => None,
        }
    }
}

/// `Misc.TryCommandModeFromArgs` for one argument.
pub(crate) fn command_mode(arg: &str) -> Option<bool> {
    match arg.to_ascii_lowercase().as_str() {
        "1" | "true" | "enable" | "on" => Some(true),
        "0" | "false" | "disable" | "off" => Some(false),
        _ => None,
    }
}

impl World {
    /// `IdleMode.IdleModeActive`.
    pub fn set_idle(&mut self, active: bool) {
        self.round.idle = active;
    }
    /// `ServerShutdown.Shutdown`.
    pub fn broadcast_shutdown(&self, srv: &mut Server) {
        self.send_to_ready(srv, &const { sl_mirror::message_id("ServerShutdown+ServerShutdownMessage") }.to_le_bytes());
    }

    /// `RoundRestart._bootupTime`: seconds from process start to the first server start,
    /// the reconnect delay of a reboot restart.
    pub fn set_bootup_time(&mut self, seconds: f32) {
        self.round.bootup_time.get_or_insert(seconds);
    }

    /// `RoundStart.singleton.Timer`.
    pub(crate) fn round_start_timer(&self) -> Option<i16> {
        let lobby = self.lobby.as_ref()?;
        Some(self.get::<RoundStart>(lobby.net_id, 0)?.timer)
    }

    /// `RoundStart.RoundStarted`.
    pub(crate) fn round_started(&self) -> bool {
        self.round_start_timer() == Some(-1)
    }

    /// `RoundStart.RoundLength` in seconds.
    pub(crate) fn round_length(&self, srv: &Server) -> f64 {
        let Some(lobby) = self.lobby.as_ref() else {
            return 0.;
        };
        match self.get::<RoundStart>(lobby.net_id, 0) {
            Some(r) if r.timer == -1 => srv.local_time() - r.timestamp,
            _ => 0.,
        }
    }

    /// `RoundSummary.RoundInProgress`: the host's CharacterClassManager.RoundStarted.
    pub(crate) fn round_in_progress(&self) -> bool {
        self.round.summary.is_some()
            && self
                .host
                .and_then(|h| self.get::<CharacterClassManager>(h, 1))
                .is_some_and(|c| c.started)
    }

    /// `CharacterClassManager.ForceRoundStart` -> `RoundStart.StartTimer`.
    pub(crate) fn force_round_start(&mut self, srv: &mut Server) -> bool {
        if self.lobby.is_none() || !allowed!(self, srv, RoundStarting {}) {
            return false;
        }
        let Some(lobby) = self.lobby.as_mut() else {
            return false;
        };
        lobby.timer = -1;
        let n = lobby.net_id;
        info!("New round has been started.");
        let now = srv.local_time();
        let round = self.edit::<RoundStart>(n, 0, 3);
        round.timer = -1;
        round.timestamp = now;
        true
    }

    /// Init's end: `NetworkRoundStarted = true`, `RpcRoundStarted`.
    pub(crate) fn begin_round(&mut self, srv: &mut Server, host: u32) {
        self.metrics_round_started();
        self.edit::<CharacterClassManager>(host, 1, 4).started = true;
        self.assign_roles(srv);
        srv.send_rpc(
            host,
            1,
            function_hash(ROUND_STARTED_RPC),
            &[],
            RELIABLE,
            true,
        );
        tell!(self, srv, RoundStarted {});
    }

    fn team_of(&self, id: u32) -> Team {
        self.current_role(id).map_or(Team::Dead, |r| r.role.team())
    }

    /// `UpdateTargetCount`: hubs in the FoundationStaff, FoundationEnemy or Flamingos faction.
    pub(crate) fn update_target_count(&mut self) {
        let Some(summary) = self.round.summary.as_ref() else {
            return;
        };
        let (net_id, component) = (summary.net_id, summary.component);
        let count = self
            .hub_ids()
            .into_iter()
            .filter(|id| {
                matches!(
                    self.team_of(*id).faction(),
                    Faction::FoundationStaff | Faction::FoundationEnemy | Faction::Flamingos
                )
            })
            .count() as i32;
        // GeneratedSyncVarSetter only dirties a changed value.
        if matches!(self.get::<Summary>(net_id, component), Some(s) if s.targets != count) {
            self.edit::<Summary>(net_id, component, 2).targets = count;
        }
    }

    /// `RoundSummary.TargetCount`.
    pub(crate) fn target_count(&self) -> i32 {
        self.round
            .summary
            .as_ref()
            .and_then(|s| self.get::<Summary>(s.net_id, s.component))
            .map_or(0, |s| s.targets)
    }

    /// `RoundSummary.ExtraTargets`.
    pub(crate) fn extra_targets(&self) -> i32 {
        self.round
            .summary
            .as_ref()
            .and_then(|s| self.get::<Summary>(s.net_id, s.component))
            .map_or(0, |s| s.extra)
    }

    /// `RoundSummary.ExtraTargets` setter (dirty bit 1).
    pub(crate) fn set_extra_targets(&mut self, value: i32) {
        let Some((net_id, component)) = self.round.summary.as_ref().map(|s| (s.net_id, s.component))
        else {
            return;
        };
        if matches!(self.get::<Summary>(net_id, component), Some(s) if s.extra != value) {
            self.edit::<Summary>(net_id, component, 1).extra = value;
        }
    }

    /// `AlphaWarheadController.Detonated ? WarheadKills : -1`.
    fn warhead_kills(&self) -> i32 {
        self.warhead.kills_for_summary()
    }

    /// `PlayerStats.OnAnyPlayerDied` subscriber.
    pub(crate) fn round_on_died(&mut self, handler: &DamageHandler) {
        let Some(summary) = self.round.summary.as_mut() else {
            return;
        };
        summary.kills += 1;
        let by_scp = match &handler.kind {
            Kind::Universal(t) => *t == translations::POCKET_DECAY,
            // Non-attacker StandardDamageHandlers.
            Kind::CustomReason(_)
            | Kind::Scp956 { .. }
            | Kind::Silent
            | Kind::Tesla { .. }
            | Kind::Warhead => false,
            _ => handler.attacker.role != Role::None && handler.attacker.role.team() == Team::Scps,
        };
        if by_scp {
            summary.killed_by_scps += 1;
        }
    }

    /// `PlayerRoleManager.OnServerRoleSet` subscriber, before the role changes.
    pub(crate) fn round_on_role_set(&mut self, id: u32, role: Role, reason: RoleChangeReason) {
        let old = self.team_of(id);
        let disarmed = self.is_disarmed(id);
        let Some(summary) = self.round.summary.as_mut() else {
            return;
        };
        match reason {
            RoleChangeReason::RoundStart | RoleChangeReason::LateJoin => {
                summary.class_list_start.modify_spawned_team(old, -1);
                summary.class_list_start.modify_spawned_team(role.team(), 1);
            }
            RoleChangeReason::Escaped if !disarmed => match role.team() {
                Team::FoundationForces => summary.escaped_scientists += 1,
                Team::ChaosInsurgency => summary.escaped_class_d += 1,
                _ => {}
            },
            RoleChangeReason::Revived if role != Role::Flamingo => {
                summary.changed_into_zombies += 1;
                summary.class_list_start.zombies += 1;
            }
            _ => {}
        }
        self.update_target_count();
    }

    /// `RoundSummary.CancelRoundEnding`.
    pub(crate) fn cancel_round_ending(&mut self, srv: &mut Server) {
        let Some(summary) = self.round.summary.as_mut() else {
            return;
        };
        if !summary.is_round_ended {
            return;
        }
        summary.is_round_ended = false;
        if matches!(summary.phase, Phase::Restarting { .. }) {
            // Killing InitiateRoundEnd resumes the loop at its 2.5 s wait.
            summary.phase = Phase::Waiting(CHECK_INTERVAL);
        }
        let (n, c) = (summary.net_id, summary.component as u8);
        srv.send_rpc(n, c, function_hash(HIDE_SUMMARY_RPC), &[], RELIABLE, true);
        srv.send_rpc(n, c, function_hash(UNDIM_SCREEN_RPC), &[], RELIABLE, true);
    }

    /// `RoundSummary.ForceEnd`, which also works while enemies are left.
    pub(crate) fn force_round_end(&mut self) {
        if let Some(s) = self.round.summary.as_mut().filter(|s| matches!(s.phase, Phase::Waiting(_))) {
            (s.is_round_ended, s.forced) = (true, true);
        }
    }

    /// The census of `_ProcessServerSideCode`.
    pub(crate) fn class_list(&self) -> SumInfo {
        let mut list = SumInfo::default();
        for id in self.hub_ids() {
            if let Some(r) = self.current_role(id) {
                list.count(r.role);
            }
        }
        list.warhead_kills = self.warhead_kills();
        list
    }

    /// One frame of the `_ProcessServerSideCode` / `InitiateRoundEnd` coroutines, then
    /// any restart a command requested.
    pub(crate) fn update_round(&mut self, srv: &mut Server, dt: f32) {
        if std::mem::take(&mut self.round.restart_pending) {
            self.server_restart_round(srv);
            return;
        }
        if let Some(remaining) = self.round.quit_in.take() {
            if remaining > dt {
                self.round.quit_in = Some(remaining - dt);
            } else {
                self.round.events.push(RoundEvent::Quit { restart: false });
            }
        }
        let Some(summary) = self.round.summary.as_mut() else {
            return;
        };
        summary.alive += dt;
        match summary.phase {
            Phase::Waiting(remaining) => {
                if remaining - dt > 0. {
                    summary.phase = Phase::Waiting(remaining - dt);
                    return;
                }
                summary.phase = Phase::Waiting(CHECK_INTERVAL);
                self.check_round_end(srv);
            }
            Phase::Ending {
                remaining,
                leading,
                list,
            } => {
                if remaining - dt > 0. {
                    summary.phase = Phase::Ending {
                        remaining: remaining - dt,
                        leading,
                        list,
                    };
                    return;
                }
                let restart_cd = self.auth.config.auto_round_restart_time.clamp(5, 1000);
                let seconds = self.round_length(srv) as i32;
                let s = self.round.summary.as_mut().unwrap();
                let payload = summary_payload(
                    &s.class_list_start,
                    &list,
                    leading,
                    s.escaped_class_d,
                    s.escaped_scientists,
                    s.killed_by_scps,
                    restart_cd,
                    seconds,
                );
                s.phase = Phase::Restarting {
                    remaining: (restart_cd - 1) as f32,
                    dimmed: false,
                };
                let (n, c) = (s.net_id, s.component as u8);
                srv.send_rpc(
                    n,
                    c,
                    function_hash(SHOW_SUMMARY_RPC),
                    payload.as_slice(),
                    RELIABLE,
                    true,
                );
            }
            Phase::Restarting { remaining, dimmed } => {
                if remaining - dt > 0. {
                    summary.phase = Phase::Restarting {
                        remaining: remaining - dt,
                        dimmed,
                    };
                    return;
                }
                if dimmed {
                    self.server_restart_round(srv);
                } else if summary.is_round_ended {
                    summary.phase = Phase::Restarting {
                        remaining: 1.,
                        dimmed: true,
                    };
                    let (n, c) = (summary.net_id, summary.component as u8);
                    srv.send_rpc(n, c, function_hash(DIM_SCREEN_RPC), &[], RELIABLE, true);
                } else {
                    summary.phase = Phase::Waiting(CHECK_INTERVAL);
                }
            }
        }
    }

    /// The body of the `_ProcessServerSideCode` loop after its 2.5 s wait.
    fn check_round_end(&mut self, srv: &mut Server) {
        self.update_target_count();
        let players = self.sessions.len();
        let in_progress = self.round_in_progress();
        let round_lock = self.round.round_lock;
        let summary = self.round.summary.as_ref().unwrap();
        if !summary.is_round_ended
            && (round_lock
                || (summary.keep_round_on_one && players < 2)
                || !in_progress
                || summary.alive < MIN_ROUND_TIME)
        {
            return;
        }
        let list = self.class_list();
        let extra = self.extra_targets();
        let summary = self.round.summary.as_mut().unwrap();
        summary.surviving_scps = list.scps_except_zombies;
        let (sides, leading) = sides(&list, extra);
        let mut can_end = sides <= 1 || std::mem::take(&mut summary.forced);
        if self.wants::<RoundEndCheck>() {
            let mut check = RoundEndCheck { can_end };
            self.emit(srv, &mut check);
            can_end = check.can_end;
        }
        // The next check asks again.
        let asked = if can_end { ask!(self, srv, RoundEnding { leading }) } else { None };
        let Some(summary) = self.round.summary.as_mut() else { return };
        summary.is_round_ended = asked.is_some();
        let Some(leading) = asked.map(|e| e.leading) else {
            return;
        };
        let start = summary.class_list_start;
        let d_escaped = list.class_ds + summary.escaped_class_d;
        let s_escaped = list.scientists + summary.escaped_scientists;
        // Integer division, then widened to float like the C#.
        let d_pct = if start.class_ds != 0 {
            d_escaped / start.class_ds
        } else {
            0
        };
        let s_pct = if start.scientists == 0 {
            1
        } else {
            s_escaped / start.scientists
        };
        self.metrics_round_ended(leading);
        let text = format!(
            "Round finished! Anomalies: {} | Chaos: {} | Facility Forces: {} | D escaped percentage: {d_pct} | S escaped percentage: {s_pct}.",
            list.scps_except_zombies + list.zombies,
            list.chaos_insurgents + list.class_ds,
            list.mtf_and_guards + list.scientists,
        );
        info!("{text}");
        self.logs.add(crate::server_logs::Module::GameLogic, crate::server_logs::Type::GameEvent, &text);
        self.friendly_fire.paused = true;
        self.round.summary.as_mut().unwrap().phase = Phase::Ending {
            remaining: SUMMARY_DELAY,
            leading,
            list,
        };
        self.achievements_round_ended(srv, leading);
        tell!(self, srv, RoundEnded { leading });
    }

    /// `RoundRestart.ServerRestartRound`.
    pub(crate) fn server_restart_round(&mut self, srv: &mut Server) {
        self.round.events.push(RoundEvent::RestartTriggered);
        self.auth.preauth.user_id_fast_reload.clear();
        let limit = self.auth.config.restart_after_rounds;
        let rounds_exceeded = limit > 0 && self.round.uptime_rounds >= limit;
        match self.round.next_round {
            NextRoundAction::DoNothing if !rounds_exceeded => {}
            NextRoundAction::DoNothing | NextRoundAction::Restart => {
                self.round.events.push(exit_action::RESTART);
                info!(
                    "{}",
                    if rounds_exceeded {
                        "Restarting the server (rounds limit set in the server config exceeded)..."
                    } else {
                        "Restarting the server (RestartNextRound command was used)..."
                    }
                );
                let delay = self.round.bootup_time.unwrap_or(DEFAULT_BOOTUP);
                srv.send_to_all(&RoundRestartMessage::reboot(delay), 4, false);
                self.round.events.push(RoundEvent::Quit { restart: true });
                return;
            }
            NextRoundAction::Shutdown => {
                self.round.events.push(exit_action::SHUTDOWN);
                info!("Shutting down the server (StopNextRound command was used)...");
                let port = self.round.redirect_port;
                if port != 0 {
                    info!("Redirecting players to port {port}...");
                    srv.send_to_all(&RoundRestartMessage::redirect(port, 0.), 4, false);
                }
                self.round.events.push(RoundEvent::Quit { restart: port != 0 });
                return;
            }
        }
        // Fast restart: ready clients stay connected and reload; everyone else retries.
        let mut retry: HashSet<ConnId> = srv.connection_ids().into_iter().collect();
        for session in self.sessions.values() {
            if let Some(user) = session.user.as_ref() {
                retry.remove(&session.conn);
                self.auth.preauth.user_id_fast_reload.insert(user.clone(), ());
            }
        }
        let mut retry: Vec<_> = retry.into_iter().collect();
        retry.sort_unstable();
        for conn in retry {
            srv.kick(conn, sl_core::disconnect::RETRY_REQUESTED);
        }
        self.plugins_round_restarted(srv);
        self.destroy_all_dummies(srv);
        self.round.uptime_rounds += 1;
        srv.send_to_all(&RoundRestartMessage::regular(), 4, false);
        // ServerRoundRestartOperation: everyone not ready, the facility scene reloads.
        srv.set_all_clients_not_ready();
        srv.await_scene_reload();
        srv.unload_scene(self);
        self.reset_round();
        // FinishLoadScene spawns the scene objects; the host player is added again.
        self.spawn_host(srv);
        info!("Waiting for players...");
        self.waiting_for_players(srv);
        self.round.events.push(RoundEvent::Restarted);
    }

    /// Everything is there, and players can join.
    pub fn waiting_for_players(&mut self, srv: &mut Server) {
        tell!(self, srv, WaitingForPlayers {});
    }

    /// Run one round command. `remote_admin` selects RemoteAdminCommandHandler over
    /// GameConsoleCommandHandler. `None` when the command is not a round command.
    pub(crate) fn round_command(
        &mut self,
        srv: &mut Server,
        sender: CommandSender,
        name: &str,
        args: &[&str],
        remote_admin: bool,
    ) -> Option<(bool, String)> {
        let name = name.to_ascii_lowercase();
        let bits = self.sender_permissions(sender.player());
        let permitted = bits & ROUND_EVENTS != 0;
        let denied = || Some((false, NO_PERMISSION.to_string()));
        match name.as_str() {
            "forcestart" | "fs" | "rs" | "start" | "roundstart" => {
                if !permitted {
                    return denied();
                }
                if self.round_started() {
                    return Some((false, LOBBY_ONLY.into()));
                }
                let ok = self.force_round_start(srv);
                if ok {
                    info!("{} forced round start.", self.log_name(sender));
                }
                Some((
                    ok,
                    if ok {
                        "Done! Forced round start."
                    } else {
                        "Failed to force start."
                    }
                    .into(),
                ))
            }
            "roundrestart" | "rr" | "restart" => {
                if !permitted {
                    return denied();
                }
                info!("{} forced round restart.", self.log_name(sender));
                self.round.restart_pending = true;
                Some((true, "Round restart forced.".into()))
            }
            "roundlock" | "rl" | "rlock" if remote_admin => {
                if !permitted {
                    return denied();
                }
                let mut lock = !self.round.round_lock;
                if let Some(mode) = args.first().and_then(|a| command_mode(a)) {
                    lock = mode;
                }
                self.round.round_lock = lock;
                if lock {
                    self.cancel_round_ending(srv);
                }
                let state = if lock { "enabled" } else { "disabled" };
                info!("{} {state} round lock.", self.log_name(sender));
                Some((true, format!("Round lock {state}!")))
            }
            "lobbylock" | "ll" | "llock" if remote_admin => {
                if !permitted {
                    return denied();
                }
                if self.round_started() {
                    return Some((false, LOBBY_ONLY.into()));
                }
                self.round.lobby_lock = !self.round.lobby_lock;
                let state = if self.round.lobby_lock {
                    "enabled"
                } else {
                    "disabled"
                };
                info!("{} {state} lobby lock.", self.log_name(sender));
                Some((true, format!("Lobby lock {state}!")))
            }
            "elevator" | "lift" | "elev" | "el" | "lt" if remote_admin => {
                Some(self.elevator_command(srv, sender, args))
            }
            "decontamination" | "decont" if remote_admin => {
                if !permitted { return denied(); }
                Some(self.decon_command(srv, args))
            }
            "server_event" if remote_admin => {
                let sub = args.first().map(|s| s.to_ascii_uppercase());
                match sub.as_deref() {
                    Some("ROUND_RESTART" | "RR" | "RESTART" | "ROUNDRESTART") => {
                        self.round_command(srv, sender, "roundrestart", &args[1..], true)
                    }
                    Some(cmd @ ("DETONATION_START" | "DETONATION_CANCEL" | "DETONATION_INSTANT")) => {
                        if bits & 0x80 == 0 {
                            return Some((false, "You don't have permissions to execute this command.\nRequired permission: WarheadEvents".into()));
                        }
                        let response = self.warhead_command(srv, cmd);
                        info!("{} executed {cmd}.", self.log_name(sender));
                        Some((true, response.into()))
                    }
                    Some("TERMINATE_UNCONN") => {
                        if !permitted { return denied(); }
                        let ids: Vec<_> = srv.connections()
                            .filter(|conn| conn.identity.is_none_or(|id| self.current_role(id).is_none()))
                            .map(|conn| conn.id).collect();
                        for id in ids {
                            srv.disconnect(id);
                        }
                        Some((true, "Terminated unconnected players.".into()))
                    }
                    _ => Some((false, "Invalid subcommand!".into())),
                }
            }
            _ => None,
        }
    }

    /// `ICommandSender.LogName`.
    fn log_name(&self, sender: CommandSender) -> String {
        match sender {
            CommandSender::Console => self.sender_name(None),
            CommandSender::Player(n) => {
                let nick = self
                    .get::<crate::state::NicknameSync>(n, 3)
                    .map(|s| s.name().to_owned())
                    .unwrap_or_default();
                let user = self
                    .sessions
                    .get(&n)
                    .and_then(|s| s.user.clone())
                    .unwrap_or_default();
                format!("{nick} ({user})")
            }
        }
    }

    /// `ServerConsole.EnterCommand` for the dedicated server console: `/query` goes to
    /// RemoteAdmin, the rest to GameConsoleCommandHandler. Returns the printed response.
    pub fn console_command(&mut self, srv: &mut Server, line: &str) -> Option<String> {
        let command = line.strip_prefix('/').unwrap_or(line);
        if self.queue_config_reload(srv, None, &crate::join::command_tokens(command)) {
            return None;
        }
        if let Some(text) = line.strip_prefix('@').filter(|t| !t.is_empty()) {
            self.admin_chat(srv, None, text);
            return None;
        }
        if let Some(query) = line.strip_prefix('/').filter(|q| !q.is_empty()) {
            let query = query.trim_start_matches('$');
            if query.is_empty() {
                return Some("Command cant be empty!".into());
            }
            let tokens = crate::join::command_tokens(query);
            let (&name, args) = tokens.split_first()?;
            return Some(
                match self.admin_command(srv, CommandSender::Console, name, args) {
                    Some((_, response)) => format!("{}#{response}", name.to_uppercase()),
                    None => "SYSTEM#Unknown command!".into(),
                },
            );
        }
        self.enter_command(srv, None, line)
    }

    /// GameConsoleCommandHandler for the console or a `remoteconsole` sender.
    pub(crate) fn enter_command(&mut self, srv: &mut Server, n: Option<u32>, line: &str) -> Option<String> {
        let sender = n.map_or(CommandSender::Console, CommandSender::Player);
        let tokens = crate::join::command_tokens(line);
        let (&name, args) = tokens.split_first()?;
        let reply = self.run_command(srv, n, CommandOrigin::ServerConsole, name, args, |world, srv, name, args| {
            world.round_command(srv, sender, name, args, false).or_else(|| {
                Some(match world.game_console_command(srv, n, name, args)? {
                    Ok(text) => (true, text),
                    Err(text) => (false, text),
                })
            })
        });
        Some(reply.map_or_else(|| format!("Command {name} does not exist!"), |r| r.1))
    }
}

#[cfg(test)]
mod tests;
