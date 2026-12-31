//! AlphaWarheadController. NetworkTime is an absolute double, while the
//! scenario durations and the checks on time remaining use Unity floats.
use crate::{
    damage::DamageHandler,
    facility::subtitle,
    layout::doors::{flags, lock, permissions::Requester, Kind, OpenerEvent},
    state::{BlastDoor, Warhead, WarheadInfo, WarheadPanel},
    World,
};
use sl_config::GameConfig;
use sl_core::{Server, RELIABLE};
use sl_mirror::rpc::function_hash;
use sl_plugin::api::Player;

const DETONATE: &str = "System.Void AlphaWarheadController::RpcDetonate(System.Boolean)";
const GRANTED: &str = "System.Void AlphaWarheadActivationPanel::RpcGranted()";
const DENIED: &str = "System.Void AlphaWarheadActivationPanel::RpcDenied(Interactables.Interobjects.DoorUtils.DoorPermissionFlags)";

// Facility level2, AlphaWarheadController 14077. The announcement is *in
// addition* to the displayed T-minus time. DefaultScenarioId is zero.
const START: [u8; 6] = [120, 110, 100, 90, 80, 70];
const RESUME: [u8; 8] = [100, 90, 80, 70, 60, 50, 40, 30];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(u8)]
pub(crate) enum Scenario {
    #[default]
    Start,
    Resume,
    DeadmanSwitch,
}

impl WarheadInfo {
    fn initial(seconds: i32) -> Self {
        Self {
            scenario: START
                .iter()
                .position(|&t| u32::from(t) <= seconds.unsigned_abs())
                .unwrap_or(0) as u8,
            ..Self::default()
        }
    }

    fn timing(self) -> (u8, f32, u8) {
        let i = usize::from(self.scenario);
        match self.kind {
            Scenario::Start => (START[i], 11.6, 24),
            Scenario::Resume => (RESUME[i], 7.2, 26),
            Scenario::DeadmanSwitch => (90, 14., 31),
        }
    }

    fn duration(self) -> f32 {
        let (seconds, extra, _) = self.timing();
        f32::from(seconds) + extra
    }

    fn remaining(self, now: f64) -> f32 {
        ((self.start + f64::from(self.duration()) - now) as f32).max(0.)
    }

    fn cancelled(self, now: f64) -> Self {
        let target = self.remaining(now).min(f32::from(self.timing().0)) as u8;
        // For a 110/120 second start no resume entry may be large enough.
        // In that case the original preserves the previous ScenarioId.
        let scenario = RESUME
            .iter()
            .rposition(|&t| t >= target)
            .map_or(self.scenario, |i| i as u8);
        Self {
            start: 0.,
            kind: Scenario::Resume,
            scenario,
        }
    }
}

#[derive(Clone, Copy)]
struct Panel {
    net: u32,
    component: usize,
    points: [(u8, [f32; 3]); 2],
}

#[derive(Default)]
pub(crate) struct Controller {
    net: u32,
    component: usize,
    initial: WarheadInfo,
    automatic_at: Option<f64>,
    pub(crate) locked: bool,
    trigger: Option<u32>,
    doors_opened: bool,
    blast_shut: bool,
    pub(crate) detonated: bool,
    post_time: f32,
    outlined: bool,
    kills: i32,
    pub(crate) deadman_active: bool,
    pub(crate) deadman_force_countdown: bool,
    pub(crate) deadman_left: f32,
    lever: Option<Panel>,
    surface: Option<Panel>,
    last_switch: f32,
    last_denied: f32,
    pub(crate) blast_doors: Vec<(u32, usize, crate::layout::rigs::Mover)>,
}

impl Controller {
    pub(crate) fn new(net: u32, component: usize, config: &GameConfig) -> Self {
        let auto = config.auto_warhead_start_minutes * 60.;
        Self {
            net,
            component,
            deadman_left: config.dms_activation_time,
            initial: WarheadInfo::initial(config.warhead_tminus_start_duration),
            automatic_at: (auto > 0.).then_some(f64::from(auto)),
            ..Default::default()
        }
    }

    pub(crate) fn initial_state(&self) -> Warhead {
        Warhead {
            info: self.initial,
            cooldown: 0.,
        }
    }

    pub(crate) fn kills_for_summary(&self) -> i32 {
        if self.detonated {
            self.kills
        } else {
            -1
        }
    }

    pub(crate) fn bind_panel(
        &mut self,
        net: u32,
        component: usize,
        kind: &str,
        colliders: &[(u8, [f32; 3])],
        world: impl Fn([f32; 3]) -> [f32; 3],
    ) {
        let (slot, ids) = if kind == "AlphaWarheadNukesitePanel" {
            (&mut self.lever, [1, 2])
        } else {
            (&mut self.surface, [0, 1])
        };
        // InteractableCollider.AllInstances keeps the last entry per id.
        let [Some(a), Some(b)] = ids.map(|id| {
            colliders
                .iter()
                .rev()
                .find(|c| c.0 == id)
                .map(|&(_, p)| (id, world(p)))
        }) else {
            return;
        };
        *slot = Some(Panel {
            net,
            component,
            points: [a, b],
        });
    }
}

impl World {
    fn warhead_state(&self) -> Option<&Warhead> {
        self.get(self.warhead.net, self.warhead.component)
    }

    /// The seconds left of a running countdown.
    pub(crate) fn warhead_time_left(&self, now: f64) -> Option<f32> {
        let info = self.warhead_state().filter(|_| !self.warhead.detonated)?.info;
        (info.start != 0.).then(|| info.remaining(now))
    }
    /// The seconds until AlphaWarheadController.CooldownEndTime.
    pub(crate) fn warhead_cooldown(&self, now: f64) -> f32 {
        self.warhead_state().map_or(0., |s| (s.cooldown - now).max(0.) as f32)
    }
    /// Moves the end of a running countdown.
    pub(crate) fn set_warhead_time(&mut self, srv: &Server, seconds: f32) {
        let Some(state) = self.warhead_state().filter(|s| s.info.start != 0.) else { return };
        let (mut info, cooldown) = (state.info, state.cooldown);
        info.start = srv.local_time() + f64::from(seconds - info.duration());
        self.sync_warhead(info, cooldown);
    }
    fn warhead_panel(&self, surface: bool) -> Option<Panel> {
        if surface { self.warhead.surface } else { self.warhead.lever }
    }
    /// The lever of the warhead room, or the cover of the button on the surface.
    pub(crate) fn warhead_switch(&self, surface: bool) -> bool {
        let state = self.warhead_panel(surface).and_then(|p| self.get::<WarheadPanel>(p.net, p.component));
        state.is_some_and(|p| p.enabled)
    }
    pub(crate) fn set_warhead_switch(&mut self, surface: bool, enabled: bool) {
        if let Some(p) = self.warhead_panel(surface).filter(|_| self.warhead_switch(surface) != enabled) {
            self.edit::<WarheadPanel>(p.net, p.component, 1).enabled = enabled;
        }
    }
    /// Which button of the warhead a collider belongs to: true for the one that stops the
    /// countdown. `near` tells whether a verification point lies at the collider.
    pub(crate) fn warhead_button(&self, near: impl Fn([f32; 3]) -> bool) -> Option<bool> {
        let at = |panel: Option<Panel>, id: u8| panel.is_some_and(|p| p.points.iter().any(|&(i, point)| i == id && near(point)));
        if at(self.warhead.surface, 0) { Some(false) } else { at(self.warhead.lever, 1).then_some(true) }
    }
    /// The shake of a detonation, without the achievements.
    pub(crate) fn shake_warhead(&self, srv: &mut Server) {
        let (net, component) = (self.warhead.net, self.warhead.component as u8);
        srv.send_rpc(net, component, function_hash(DETONATE), &[0], RELIABLE, true);
    }

    fn sync_warhead(&mut self, info: WarheadInfo, cooldown: f64) {
        let Some(old) = self.warhead_state() else {
            return;
        };
        let bits = u64::from(info != old.info) | (u64::from(cooldown != old.cooldown) << 1);
        if bits != 0 {
            *self.edit::<Warhead>(self.warhead.net, self.warhead.component, bits) =
                Warhead { info, cooldown };
        }
    }

    pub(crate) fn start_warhead(
        &mut self,
        srv: &mut Server,
        automatic: bool,
        silent: bool,
        player: Option<u32>,
    ) {
        let Some(state) = self.warhead_state() else {
            return;
        };
        let now = srv.local_time();
        if state.info.start != 0. || state.cooldown > now || self.warhead.locked {
            return;
        }
        let (mut info, cooldown) = (state.info, state.cooldown);
        let by = player.map(Player);
        if !allowed!(self, srv, WarheadStarting { player: by, automatic }) {
            if automatic {
                self.warhead.automatic_at = None;
            }
            return;
        }
        info.start = now;
        self.sync_warhead(info, cooldown);
        self.warhead.trigger = player.or(self.host);
        self.log(crate::server_logs::Module::Warhead, crate::server_logs::Type::GameEvent, "Countdown started.");
        self.warhead.detonated = false;
        self.warhead.doors_opened = false;
        if automatic {
            self.warhead.automatic_at = None;
            let cfg = &self.auth.config;
            self.warhead.locked |= cfg.auto_warhead_lock;
            if cfg.auto_warhead_broadcast_enabled {
                self.facility_broadcast(
                    srv,
                    &cfg.auto_warhead_broadcast_message,
                    cfg.auto_warhead_broadcast_time,
                );
            }
        }
        if !silent {
            let (seconds, _, kind) = info.timing();
            self.send_authenticated(srv, &subtitle(kind, Some(&seconds.to_string())));
        }
        tell!(self, srv, WarheadStarted { player: by, automatic });
    }

    pub(crate) fn cancel_warhead(&mut self, srv: &mut Server, player: Option<u32>) {
        let Some(state) = self.warhead_state() else {
            return;
        };
        let now = srv.local_time();
        if self.warhead.locked || state.info.start == 0. || state.info.remaining(now) <= 10. {
            return;
        }
        let info = state.info;
        let by = player.map(Player);
        if !allowed!(self, srv, WarheadStopping { player: by }) {
            return;
        }
        if let Some(id) = player.filter(|_| info.remaining(now) <= 15.) {
            self.achieve(srv, id, crate::achievements::Name::ThatWasClose);
        }
        self.sync_warhead(info.cancelled(now), now + f64::from(self.auth.config.warhead_cooldown));
        self.log(crate::server_logs::Module::Warhead, crate::server_logs::Type::GameEvent, "Detonation cancelled.");
        self.trigger_door_event(OpenerEvent::WarheadCancel);
        self.send_authenticated(srv, &subtitle(25, None));
        tell!(self, srv, WarheadStopped { player: by });
    }

    /// CommandSystem.Commands.RemoteAdmin.Warhead, separate from SERVER_EVENT's
    /// cooldown and lock overrides.
    pub(crate) fn ra_warhead(
        &mut self,
        srv: &mut Server,
        args: &[&str],
        bits: u64,
    ) -> Result<String, String> {
        let Some((&sub, params)) = args.split_first() else {
            return Err("Please specify a valid subcommand!".into());
        };
        let subcommand = sub.to_ascii_lowercase();
        let subcommand = match subcommand.as_str() {
            "detonate" | "start" | "det" => "detonate",
            "cancel" | "stop" | "c" => "cancel",
            "enable" | "e" => "enable",
            "disable" | "d" => "disable",
            "instant" | "insdet" | "inst" | "i" => "instant",
            "lock" | "lck" | "l" => "lock",
            "settime" | "st" | "time" => "settime",
            "status" | "s" => "status",
            _ => return Err("Please specify a valid subcommand!".into()),
        };
        if bits & 128 == 0 {
            return Err("You don't have permissions to execute this command.\nRequired permission: WarheadEvents".into());
        }
        let Some(state) = self.warhead_state() else {
            return Err("Warhead not found".into());
        };
        let text = match subcommand {
            "cancel" => {
                self.cancel_warhead(srv, None);
                "Detonation has been canceled."
            }
            "detonate" => {
                self.start_warhead(srv, false, false, None);
                "Detonation sequence started."
            }
            "enable" | "disable" => {
                let enabled = subcommand == "enable";
                if let Some(lever) = self.warhead.lever {
                    self.edit::<WarheadPanel>(lever.net, lever.component, 1)
                        .enabled = enabled;
                }
                if enabled {
                    "Warhead has been enabled."
                } else {
                    "Warhead has been disabled."
                }
            }
            "lock" => {
                self.warhead.locked = !self.warhead.locked;
                if self.warhead.locked {
                    "Alpha Warhead Lock enabled!"
                } else {
                    "Alpha Warhead Lock disabled!"
                }
            }
            "instant" | "settime" => {
                let remaining = if subcommand == "instant" {
                    0.
                } else {
                    let Some(value) = params.first() else {
                        return Err(format!("To execute this command provide at least 1 argument!\nUsage: {sub} time (seconds)"));
                    };
                    value
                        .parse::<f32>()
                        .ok()
                        .filter(|n| n.is_finite())
                        .ok_or("The specified time must be a valid number.")?
                };
                let mut info = state.info;
                info.start = 0.;
                self.sync_warhead(info, 0.);
                self.start_warhead(srv, false, true, None);
                info.start = srv.local_time() + f64::from(remaining - info.duration());
                self.sync_warhead(info, 0.);
                if subcommand == "settime" {
                    return Ok(format!(
                        "Time remaining to detonation set to {remaining} second{}.",
                        if (remaining - 1.).abs() < 0.0001 {
                            ""
                        } else {
                            "s"
                        }
                    ));
                }
                "Instant detonation started."
            }
            _ => {
                if self.warhead.detonated {
                    "Warhead has been detonated."
                } else if state.info.start != 0. {
                    "Detonation is in progress."
                } else if !self
                    .warhead
                    .lever
                    .and_then(|p| self.get::<WarheadPanel>(p.net, p.component))
                    .is_some_and(|p| p.enabled)
                {
                    "Warhead is disabled."
                } else if state.cooldown > srv.local_time() {
                    "Warhead is restarting."
                } else {
                    "Warhead is ready to detonation."
                }
            }
        };
        Ok(text.into())
    }

    pub(crate) fn warhead_command(&mut self, srv: &mut Server, command: &str) -> &'static str {
        let locked = self.warhead.locked;
        if command != "DETONATION_INSTANT" {
            self.warhead.locked = false;
        }
        let response = if command == "DETONATION_CANCEL" {
            self.warhead.deadman_left = self.auth.config.dms_activation_time;
            self.warhead.deadman_active = false;
            self.send_authenticated(srv, &self.deadman_message());
            self.cancel_warhead(srv, None);
            "Warhead detonation cancelled."
        } else {
            let instant = command == "DETONATION_INSTANT";
            if let Some(state) = self.warhead_state() {
                let mut info = state.info;
                info.start = 0.;
                self.sync_warhead(info, 0.);
                self.start_warhead(srv, false, instant, None);
                if instant {
                    info.start = srv.local_time() - f64::from(info.duration());
                    self.sync_warhead(info, 0.);
                }
            }
            if instant {
                "Warhead will detonate instantly."
            } else {
                "Warhead detonation started."
            }
        };
        self.warhead.locked = locked;
        response
    }

    pub(crate) fn ra_deadman(
        &mut self,
        srv: &mut Server,
        args: &[&str],
        bits: u64,
    ) -> Result<String, String> {
        let action = args
            .first()
            .map_or(String::new(), |s| s.to_ascii_lowercase());
        if !matches!(
            action.as_str(),
            "toggle" | "t" | "get" | "g" | "force" | "f" | "set" | "s"
        ) {
            return Err("Please specify a valid subcommand!".into());
        }
        if bits & 128 == 0 {
            return Err("You don't have permissions to execute this command.\nRequired permission: WarheadEvents".into());
        }
        if matches!(action.as_str(), "toggle" | "t") {
            self.warhead.deadman_force_countdown = !self.warhead.deadman_force_countdown;
            if !self.warhead.deadman_force_countdown {
                self.warhead.deadman_left = self.auth.config.dms_activation_time;
                self.warhead.deadman_active = false;
                self.send_authenticated(srv, &self.deadman_message());
                return Ok("DMS sequence countdown has been toggled off.".into());
            }
            return Ok("DMS sequence countdown has been toggled on.".into());
        }
        if self.warhead.deadman_active {
            return Err("DMS is already in progress.".into());
        }
        match action.as_str() {
            "force" | "f" => {
                self.initiate_deadman_switch(srv, self.waves.full_count());
                Ok("DMS sequence has been forced.".into())
            }
            "get" | "g" => Ok(format!(
                "{:.2}s till DMS triggers.",
                self.warhead.deadman_left
            )),
            _ => {
                let value = args
                    .get(1)
                    .and_then(|v| v.parse::<f32>().ok())
                    .filter(|v| v.is_finite())
                    .ok_or("You must input a valid number.")?;
                self.warhead.deadman_left = value.min(self.auth.config.dms_activation_time);
                Ok(format!(
                    "DMS will now trigger in {:.2}s.",
                    self.warhead.deadman_left
                ))
            }
        }
    }

    pub(crate) fn deadman_wave_trigger(&mut self, mini: bool) {
        let limit = self.auth.config.dms_activation_time;
        if mini {
            self.warhead.deadman_left = (self.warhead.deadman_left + 60.).min(limit);
        } else if !self.warhead.deadman_active && self.warhead.deadman_left < 210. {
            self.warhead.deadman_left = 210f32.min(limit);
        }
    }

    pub(crate) fn tick_deadman(&mut self, srv: &mut Server, dt: f32) {
        let Some(state) = self.warhead_state() else { return };
        let automatic = self.auth.config.dms_enabled && self.waves.exhausted() && state.info.start == 0.;
        if (automatic || self.warhead.deadman_force_countdown)
            && !self.warhead.deadman_active && !self.warhead.detonated
        {
            self.warhead.deadman_left -= dt;
            if self.warhead.deadman_left < 0. {
                self.initiate_deadman_switch(srv, self.waves.full_count());
            }
        }
    }

    pub(crate) fn deadman_message(&self) -> sl_mirror::NetworkWriter {
        let mut w = sl_mirror::NetworkWriter::new();
        w.write_u16(sl_mirror::message_id(
            "DeadmanSwitch+DeadMansSequenceActiveMessage",
        ));
        w.write_bool(self.warhead.deadman_active);
        w
    }

    /// DeadmanSwitch.InitiateProtocol. The wave manager supplies the total
    /// number of non-mini limited waves that actually spawned.
    pub fn initiate_deadman_switch(&mut self, srv: &mut Server, full_waves: u32) {
        use crate::{
            roles::{RoleTypeId, Team},
            stats::StatId::Health,
        };
        let Some(mut info) = self.warhead_state().map(|s| s.info) else {
            return;
        };
        let first = !self.warhead.deadman_active;
        if first && !allowed!(self, srv, DeadmanActivating {}) {
            return;
        }
        self.warhead.deadman_active = true;
        self.send_authenticated(srv, &self.deadman_message());
        if first {
            tell!(self, srv, DeadmanActivated {});
        }
        if info.kind == Scenario::DeadmanSwitch {
            return;
        }
        for id in self.hub_ids() {
            let Some(r) = self.current_role(id) else {
                continue;
            };
            if r.role.team() != Team::Scps
                || r.role == RoleTypeId::Scp0492
                || self.max_health(r) == 0.
            {
                continue;
            }
            let stats = self.stats_mut(id);
            let floor = stats.max(Health) * (0.075 * full_waves as f32);
            stats.set(
                Health,
                stats.cur(Health).max(floor) + 250.,
                srv.local_time(),
            );
        }
        info.kind = Scenario::DeadmanSwitch;
        info.start = 0.;
        self.sync_warhead(info, 0.);
        self.start_warhead(srv, false, false, None);
        self.warhead.locked = true;
    }

    pub(crate) fn interact_warhead(
        &mut self,
        srv: &mut Server,
        player: u32,
        target: u32,
        id: u8,
    ) -> bool {
        let lever = self.warhead.lever.filter(|p| p.net == target);
        let Some(panel) = lever.or(self.warhead.surface.filter(|p| p.net == target)) else {
            return false;
        };
        let Some(&(_, point)) = panel.points.iter().find(|(index, _)| *index == id) else {
            return true;
        };
        if !self.verify_facility_interaction(srv, player, point) {
            return true;
        }
        let Some(state) = self.get::<WarheadPanel>(target, panel.component) else {
            return true;
        };
        let enabled = state.enabled;
        match (lever.is_some(), id) {
            (true, 1) => {
                self.cancel_warhead(srv, Some(player));
                let text = format!("{} cancelled the Alpha Warhead detonation.", self.logged_name(player));
                self.log(crate::server_logs::Module::Warhead, crate::server_logs::Type::GameEvent, &text);
            }
            (true, 2) => {
                let delay = if enabled { 1. } else { 1.35 };
                let by = Player(player);
                if self.uptime - self.warhead.last_switch >= delay {
                    self.warhead.last_switch = self.uptime;
                    let asked = ask!(self, srv, PlayerUsingWarheadLever { player: by, enabled: !enabled });
                    let Some(enabled) = asked.map(|e| e.enabled) else { return true };
                    self.edit::<WarheadPanel>(target, panel.component, 1).enabled = enabled;
                    tell!(self, srv, PlayerUsedWarheadLever { player: by, enabled });
                    let state = if enabled { "True" } else { "False" };
                    let text = format!("{} set the Alpha Warhead status to {state}.", self.logged_name(player));
                    self.log(crate::server_logs::Module::Warhead, crate::server_logs::Type::GameEvent, &text);
                }
            }
            (false, 1) if !enabled => {
                let (flags, callback) = self.facility_permissions(player);
                let can_open = flags & flags::ALPHA_WARHEAD != 0;
                let asked = ask!(self, srv, PlayerUnlockingWarhead { player: Player(player), can_open });
                let Some(allowed) = asked.map(|e| e.can_open) else { return true };
                if allowed {
                    self.edit::<WarheadPanel>(target, panel.component, 1)
                        .enabled = true;
                    srv.send_rpc(
                        target,
                        panel.component as u8,
                        function_hash(GRANTED),
                        &[],
                        RELIABLE,
                        true,
                    );
                } else if self.uptime - self.warhead.last_denied > 1. {
                    self.warhead.last_denied = self.uptime;
                    srv.send_rpc(
                        target,
                        panel.component as u8,
                        function_hash(DENIED),
                        &flags.to_le_bytes(),
                        RELIABLE,
                        true,
                    );
                } else {
                    return true;
                }
                // AlphaWarheadActivationPanel has an empty RequesterLogSignature.
                let requester = Requester { required: flags::ALPHA_WARHEAD, signature: String::new() };
                self.permission_used(srv, callback, allowed, &requester);
                if allowed {
                    tell!(self, srv, PlayerUnlockedWarhead { player: Player(player) });
                }
            }
            (false, 0)
                if enabled
                    && self
                        .warhead
                        .lever
                        .and_then(|p| self.get::<WarheadPanel>(p.net, p.component))
                        .is_some_and(|p| p.enabled) =>
            {
                self.start_warhead(srv, false, false, Some(player));
                let text = format!("{} started the Alpha Warhead detonation.", self.logged_name(player));
                self.log(crate::server_logs::Module::Warhead, crate::server_logs::Type::GameEvent, &text);
            }
            _ => {}
        }
        true
    }

    /// AlphaWarheadController.InProgress && !Detonated.
    /// AlphaWarheadController.OnConfigReloaded.
    pub(crate) fn warhead_config_reloaded(&mut self) {
        if !self.warhead_in_progress() {
            return;
        }
        let locked = self.auth.config.lock_gates_on_countdown;
        for i in 0..self.doors.len() {
            if self.doors.list[i].kind == Kind::Pryable {
                if locked {
                    self.door_set_target(i, true);
                }
                self.door_change_lock(i, lock::WARHEAD, locked);
            }
        }
    }
    pub(crate) fn warhead_in_progress(&self) -> bool {
        !self.warhead.detonated && self.warhead_state().is_some_and(|s| s.info.start != 0.)
    }

    /// The countdown itself runs: TimeUntilDetonation <= CurScenario.TimeToDetonate.
    pub(crate) fn warhead_announced(&self, now: f64) -> bool {
        self.warhead_in_progress()
            && self.warhead_state().is_some_and(|s| s.info.remaining(now) <= f32::from(s.info.timing().0))
    }

    /// The BlastDoor Animators, whose leaves are solid while they move.
    pub(crate) fn update_blast_doors(&mut self, dt: f32) {
        for (.., door) in &mut self.warhead.blast_doors {
            door.update(&mut self.layout.scene, dt);
        }
    }

    pub(crate) fn update_warhead(&mut self, srv: &mut Server) {
        let Some(state) = self.warhead_state() else {
            return;
        };
        let info = state.info;
        if info.start != 0. {
            let remaining = info.remaining(srv.local_time());
            if !self.warhead.blast_shut && remaining < 2. {
                self.warhead.blast_shut = true;
                for i in 0..self.warhead.blast_doors.len() {
                    let (net, component, door) = &mut self.warhead.blast_doors[i];
                    door.set(false);
                    let (net, component) = (*net, *component);
                    self.edit::<BlastDoor>(net, component, 1).open = false;
                }
            }
            if !self.warhead.doors_opened
                && self.auth.config.open_doors_on_countdown
                && remaining < f32::from(info.timing().0)
            {
                self.warhead.doors_opened = true;
                self.trigger_door_event(OpenerEvent::WarheadStart);
            }
            if !self.warhead.detonated && remaining == 0. {
                self.detonate(srv);
            }
        } else if !self.warhead.detonated
            && self.round_started()
            && self
                .warhead
                .automatic_at
                .is_some_and(|t| self.round_length(srv) >= t)
        {
            self.start_warhead(srv, true, false, None);
        }
    }

    fn detonate(&mut self, srv: &mut Server) {
        let player = self.warhead.trigger.filter(|t| self.host != Some(*t)).map(Player);
        if !allowed!(self, srv, WarheadDetonating { player }) {
            let now = srv.local_time();
            if let Some(info) = self.warhead_state().map(|s| s.info) {
                self.sync_warhead(info.cancelled(now), now + f64::from(self.auth.config.warhead_cooldown));
                self.trigger_door_event(OpenerEvent::WarheadCancel);
            }
            return;
        }
        // Detonate's exploded broadcast is guarded by !Info.InProgress in
        // the dedicated build. The countdown stays in progress at zero.
        self.log(crate::server_logs::Module::Warhead, crate::server_logs::Type::GameEvent, "Warhead detonated.");
        if self.disable_decon(srv) {
            let text = "LCZ decontamination has been disabled by detonation of the Alpha Warhead.";
            self.log(crate::server_logs::Module::Administrative, crate::server_logs::Type::GameChanging, text);
        }
        self.warhead.detonated = true;
        for id in self.hub_ids() {
            if !self.current_role(id).is_some_and(|r| r.role.is_alive()) {
                continue;
            }
            if self.movement.active(id)
                && srv.identity(id).is_some_and(|p| {
                    self.layout.room_zone(p.position) == Some(4)
                        && !self.layout.inside_lift(p.position)
                })
            {
                continue;
            }
            // IWarheadImmuneRole.IsImmuneToWarhead.
            if self.computer_warhead_immune(srv, id) {
                continue;
            }
            if self.deal_damage(srv, id, DamageHandler::warhead()) {
                self.warhead.kills += 1;
            }
        }
        self.scp244_detonated(srv);
        self.unlock_emergency();
        self.wave_detonated(srv);
        self.lock_elevators(&[], 4, true);
        srv.send_rpc(
            self.warhead.net,
            self.warhead.component as u8,
            function_hash(DETONATE),
            &[1],
            RELIABLE,
            true,
        );
        self.warhead.post_time = 0.;
        tell!(self, srv, WarheadDetonated { player });
    }

    pub(crate) fn update_warhead_outlines(&mut self, srv: &mut Server, dt: f32) {
        if !self.warhead.detonated || self.warhead.outlined || !self.round_started() {
            return;
        }
        self.warhead.post_time += dt;
        if self.warhead.post_time > 60. {
            self.warhead.outlined = true;
            for id in self.hub_ids() {
                self.add_warhead_outline(srv, id);
            }
        }
    }

    /// AlphaWarheadController.OnServerRoleSetFinalize.
    pub(crate) fn warhead_role_changed(&mut self, srv: &mut Server, id: u32) {
        if self.warhead.outlined {
            self.add_warhead_outline(srv, id);
        }
    }
}

#[cfg(test)]
mod tests;
