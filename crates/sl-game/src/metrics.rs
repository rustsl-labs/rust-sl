//! Metrics: what the round collected, saved as JSON when it ends.
use crate::{
    damage::{DamageHandler, Kind},
    inventory::ItemType,
    roles::{RoleChangeReason, RoleTypeId as Role},
    round::LeadingTeam,
    server_logs::LogOutput,
    World,
};
use std::fmt::Write;

/// ExportDocumentation, the only property of the collectors, is saved with every entry.
const DEATHS: &str = "Available options:\n- DeathReasons";
const SUMMARY: &str = "Saves round duration (in seconds) and winning team.";
const PREFERENCES: &str = "Exports users' SCP spawn preferences, including per-round opt-out rates and the spawn preference weights for individual SCPs.\n- First argument: set to [TRUE] or [FALSE] (default). Set to TRUE to skip entries where all spawn preferences are zero.\n- Second argument: determines how opted-out players are handled. Use [Include] to include them (default), [Exclude] to skip them entirely, or [TreatAsZero] to treat their spawn preferences as if all were set to 0.";
/// ExplosionType.
const EXPLOSIONS: [&str; 7] = ["Grenade", "SCP018", "PinkCandy", "Cola", "Disruptor", "Jailbird", "Custom"];

/// MetricsAggregator, kept over round restarts.
#[derive(Default)]
pub(crate) struct Metrics {
    /// PlayerRoleBase._lastAssignedLifeIdentifier.
    last_life: u32,
    /// _roundActive.
    active: bool,
    /// CollectedMetrics, serialized.
    collected: Vec<String>,
    /// RoundStart.RoundLength at the start of the frame.
    pub time: f32,
}
impl Metrics {
    /// UniqueLifeIdentifier of the next role.
    pub(crate) fn next_life(&mut self) -> u32 {
        self.last_life += 1;
        self.last_life
    }

    /// CollectedMetric. `data` holds the fields that follow ExportDocumentation.
    fn record(&mut self, collector: &str, documentation: Option<&str>, data: &str) {
        let data = format!("{{\"ExportDocumentation\":{},{data}}}", json(documentation));
        let entry = format!("{{\"Type\":\"{collector}\",\"Data\":{},\"RoundTime\":{}}}", json(Some(&data)), self.time);
        self.collected.push(entry);
    }

    /// RoleChangeCollector.
    pub(crate) fn role_changed(&mut self, prev: u32, new: u32, role: Role, reason: RoleChangeReason) {
        if self.active {
            let data = format!(
                "\"PrevLifeId\":{prev},\"NewLifeId\":{new},\"NewRole\":\"{role:?}\",\"ChangeReason\":\"{reason:?}\""
            );
            self.record("RoleChangeCollector", None, &data);
        }
    }
}

fn json(text: Option<&str>) -> String {
    serde_json::to_string(&text).expect("a string")
}

impl Kind {
    /// The name of the DamageHandlerBase class.
    fn handler_type(&self) -> &'static str {
        use Kind::*;
        match self {
            Recontainment => "RecontainmentDamageHandler",
            Firearm(_) => "FirearmDamageHandler",
            Warhead => "WarheadDamageHandler",
            Universal(_) => "UniversalDamageHandler",
            Scp(_) => "ScpDamageHandler",
            Scp096(_) => "Scp096DamageHandler",
            Scp049(_) => "Scp049DamageHandler",
            MicroHid { .. } => "MicroHidDamageHandler",
            CustomReason(_) => "CustomReasonDamageHandler",
            Explosion { .. } => "ExplosionDamageHandler",
            Scp018 { .. } => "Scp018DamageHandler",
            Disruptor { .. } => "DisruptorDamageHandler",
            Jailbird { .. } => "JailbirdDamageHandler",
            Scp939 { .. } => "Scp939DamageHandler",
            Scp3114 { .. } => "Scp3114DamageHandler",
            Scp1507 => "Scp1507DamageHandler",
            Scp956 { .. } => "Scp956DamageHandler",
            Snowball { .. } => "SnowballDamageHandler",
            CustomReasonFirearm { .. } => "CustomReasonFirearmDamageHandler",
            Silent => "SilentDamageHandler",
            Scp1509 { .. } => "Scp1509DamageHandler",
            GrayCandy => "GrayCandyDamageHandler",
            Marshmallow => "MarshmallowDamageHandler",
            Scp953 { .. } => "Scp953DamageHandler",
            Tesla { .. } => "TeslaDamageHandler",
        }
    }
}
impl DamageHandler {
    /// ServerMetricsText.
    fn metrics_text(&self) -> String {
        let life = self.attacker.life;
        match &self.kind {
            Kind::Universal(t) => t.id.to_string(),
            Kind::Explosion { kind, .. } => match EXPLOSIONS.get(usize::from(*kind)) {
                Some(name) => format!("{life},{name}"),
                None => format!("{life},{kind}"),
            },
            Kind::Firearm(f) | Kind::CustomReasonFirearm { firearm: f, .. } => {
                match ItemType::from_i32(f.weapon.into()) {
                    Some(item) => format!("{life},{item:?}"),
                    None => format!("{life},{}", f.weapon),
                }
            }
            kind if kind.has_attacker() => life.to_string(),
            _ => String::new(),
        }
    }
}

impl World {
    /// DeathsCollector, before the victim's role changes.
    pub(crate) fn metrics_death(&mut self, id: u32, handler: &DamageHandler) {
        if !self.metrics.active {
            return;
        }
        let life = self.current_role(id).map_or(0, |r| r.life);
        let data = format!(
            "\"VictimLifeId\":{life},\"HandlerType\":\"{}\",\"ExtraData\":{}",
            handler.kind.handler_type(),
            json(Some(&handler.metrics_text()))
        );
        self.metrics.record("DeathsCollector", Some(DEATHS), &data);
    }

    /// PlayerRoleManager.OnStopClient: the hub ends as a DestroyedRole.
    pub(crate) fn metrics_left(&mut self, id: u32) {
        if let Some(life) = self.current_role(id).map(|r| r.life) {
            let new = self.metrics.next_life();
            self.metrics.role_changed(life, new, Role::Destroyed, RoleChangeReason::Destroyed);
        }
    }

    /// ServerOnRoundStartTriggered, before the roles are assigned.
    pub(crate) fn metrics_round_started(&mut self) {
        self.metrics.active = true;
        // Rounds that restart without an end keep what they collected for the next file, if there is ever going to be one.
        if !self.auth.config.save_metrics {
            self.metrics.collected.clear();
        }
        for id in self.hub_ids() {
            let Some((opt_out, weights)) = self.sessions.get(&id).and_then(|s| s.settings.spawn.as_ref()) else {
                continue;
            };
            let mut data = String::from("\"UserPreferences\":[");
            for (i, (role, weight)) in weights.iter().enumerate() {
                let comma = if i == 0 { "" } else { "," };
                let role = Role::from_i8(*role).map_or_else(|| role.to_string(), |r| format!("\"{r:?}\""));
                write!(data, "{comma}{{\"Role\":{role},\"Weight\":{weight}}}").unwrap();
            }
            write!(data, "],\"OptOutOfScp\":{opt_out}").unwrap();
            self.metrics.record("ScpPreferencesCollector", Some(PREFERENCES), &data);
        }
    }

    /// RoundSummary.OnRoundEnded.
    pub(crate) fn metrics_round_ended(&mut self, winner: LeadingTeam) {
        self.metrics.active = false;
        self.metrics.record("RoundSummaryCollector", Some(SUMMARY), &format!("\"WonTeam\":\"{winner:?}\""));
        let collected = std::mem::take(&mut self.metrics.collected);
        if !self.auth.config.save_metrics {
            return;
        }
        let t = crate::server_logs::now();
        let name = format!(
            "Round {:04}-{:02}-{:02} {:02}.{:02}.{:02}.json",
            t.year(),
            t.month() as u8,
            t.day(),
            t.hour(),
            t.minute(),
            t.second()
        );
        let version = json(Some(crate::wire::VERSION));
        let text = format!("{{\"Metrics\":[{}],\"VersionString\":{version}}}", collected.join(","));
        self.logs.push(LogOutput::Metrics { name, text });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{damage::Firearm, test_support::Lobby};

    fn saved(l: &mut Lobby) -> Option<serde_json::Value> {
        l.world.take_server_logs().into_iter().find_map(|o| match o {
            LogOutput::Metrics { name, text } => {
                assert!(name.starts_with("Round 20") && name.ends_with(".json"));
                Some(serde_json::from_str(&text).unwrap())
            }
            _ => None,
        })
    }

    #[tokio::test]
    async fn rounds_save_what_happened() {
        let mut l = Lobby::new(2, Default::default()).await;
        let [a, b] = l.players[..] else { unreachable!() };
        l.world.sessions.get_mut(&a).unwrap().settings.spawn = Some((true, vec![(0, -5), (Role::Scp953 as i8, 5)]));
        // Nothing is recorded before the round.
        l.set_role(a, Role::Scp049);
        l.world.metrics_round_started();
        l.world.metrics.time = 1.5;
        l.set_role(a, Role::ClassD);
        l.set_role(b, Role::Scientist);
        let life = |l: &Lobby, id| l.world.current_role(id).unwrap().life;
        let (first, second) = (life(&l, a), life(&l, b));
        assert!(second > first && first > 0);
        let gun = Kind::Firearm(Firearm { weapon: ItemType::GunCOM15 as i8, ..Default::default() });
        let handler = DamageHandler::new(gun, 500., l.world.footprint(b));
        l.world.kill_player(&mut l.server, a, handler);
        l.world.metrics_left(a);
        l.world.metrics_round_ended(LeadingTeam::FacilityForces);
        let json = saved(&mut l).unwrap();
        assert_eq!(json["VersionString"], crate::wire::VERSION);
        let entries: Vec<(&str, serde_json::Value)> = json["Metrics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| (m["Type"].as_str().unwrap(), serde_json::from_str(m["Data"].as_str().unwrap()).unwrap()))
            .collect();
        let kinds: Vec<_> = entries.iter().map(|(kind, _)| *kind).collect();
        assert_eq!(
            kinds,
            [
                "ScpPreferencesCollector",
                "RoleChangeCollector",
                "RoleChangeCollector",
                "DeathsCollector",
                "RoleChangeCollector",
                "RoleChangeCollector",
                "RoundSummaryCollector"
            ]
        );
        assert_eq!(json["Metrics"][1]["RoundTime"], 1.5);
        let preferences = &entries[0].1;
        assert_eq!(preferences["UserPreferences"][1]["Role"], "Scp953");
        assert_eq!(preferences["UserPreferences"][0]["Weight"], -5);
        assert_eq!(preferences["OptOutOfScp"], true);
        assert_eq!(entries[1].1["NewRole"], "ClassD");
        assert_eq!(entries[1].1["NewLifeId"], first);
        let death = &entries[3].1;
        assert_eq!(death["VictimLifeId"], first);
        assert_eq!(death["HandlerType"], "FirearmDamageHandler");
        assert_eq!(death["ExtraData"], format!("{second},GunCOM15"));
        assert_eq!(entries[4].1["PrevLifeId"], first);
        assert_eq!(entries[4].1["ChangeReason"], "Died");
        assert_eq!(entries[5].1["NewRole"], "Destroyed");
        assert_eq!(entries[6].1["WonTeam"], "FacilityForces");
        // The game writes the property first, null included.
        assert!(json["Metrics"][1]["Data"].as_str().unwrap().starts_with("{\"ExportDocumentation\":null,\"PrevLifeId\":"));

        // Disabled, the round is dropped.
        l.world.auth.config.save_metrics = false;
        l.world.metrics_round_started();
        l.world.metrics_round_ended(LeadingTeam::Draw);
        assert!(saved(&mut l).is_none());
        l.world.auth.config.save_metrics = true;
        l.world.metrics_round_ended(LeadingTeam::Draw);
        assert_eq!(saved(&mut l).unwrap()["Metrics"].as_array().unwrap().len(), 1);
    }
}
