//! Server-side game state and Mirror callbacks.
#![forbid(unsafe_code)]

/// Keys are ids the server hands out, so nobody can pick colliding ones.
type HashMap<K, V> = std::collections::HashMap<K, V, rustc_hash::FxBuildHasher>;

/// Mathf.Clamp. `f32::clamp` panics when the bounds are NaN or out of order.
pub(crate) fn clamp(value: f32, min: f32, max: f32) -> f32 {
    if value < min {
        min
    } else if value > max {
        max
    } else {
        value
    }
}
type HashSet<K> = std::collections::HashSet<K, rustc_hash::FxBuildHasher>;

#[macro_use]
mod plugins;
mod achievements;
mod afk;
mod audio_log;
mod auth;
mod blockers;
pub use auth::{Moderation, NewPlayer};
mod cassie;
mod chance;
mod pocket;
mod hazards;
mod hints;
mod holidays;
mod channel;
mod facility;
mod decontamination;
mod voice_lines;
mod warhead;
mod incoming;
mod voice;
mod scp079;
pub use incoming::SettingValue;
mod join;
mod movement;
pub use movement::{MovementEffect, MovementModifiers, RoleOverride, Scp096State, VisibilityEvent, VisibilityLinks};
mod layout;
mod metrics;
mod mouse;
mod landline;
mod outlines;
mod server_logs;
mod server_name;
pub use server_logs::LogOutput;
pub use layout::Holiday;
/// Reads and cooks what would otherwise hold up the frame in which somebody first needs it. Takes half a second.
pub fn prepare() {
    movement::prepare();
    inventory::prepare();
    layout::rigs::prepare();
    death::prepare();
    toys::prepare();
    layout::geometry::prepare();
}
/// TimeManager.Maximum Allowed Timestep in globalgamemanagers: the longest Time.deltaTime.
pub const MAX_FRAME_TIME: f32 = 1. / 3.;
mod permissions;
mod query;
pub use query::{QueryOutput, QueryRights};
pub mod roles;
mod round;
pub use round::{LeadingTeam, NextRoundAction, RoundEvent, RoundRestartMessage, RoundRestartType, SumInfo};
mod sleepers;
mod touched;
mod unity_random;
mod wire;
pub use wire::VERSION;
pub mod player;
// The handler registry includes attacks and environmental hazards awaiting callers.
#[allow(dead_code)]
mod damage;
mod death;
mod disarming;
mod dummies;
mod escape;
mod friendly_fire;
mod inventory;
mod state;
// Cooldowns are shared by the remaining SCP abilities.
#[allow(dead_code)]
mod subroutines;
#[cfg(test)]
mod hostile;
#[cfg(test)]
mod golden;
#[cfg(test)]
mod load;
#[cfg(test)]
mod test_support;
// Item effects use the remaining AHP and stamina mutators.
#[allow(dead_code)]
mod stats;
mod templates;
mod waves;
mod scp914;
mod settings;
mod snowpile;
mod tesla;
mod toys;
mod world;
use sl_core::{ConnId, Connection, EntityStore, Server};
use sl_mirror::NetworkReader;
pub use join::{parse_color, Report, ReportReply};
pub use world::World;

/// Game logic hooks (roles, items, rounds...). The default does nothing.
pub trait Game: EntityStore {
    /// `(id, requireAuthentication)` handled by [`Game::on_message`] (`NetworkServer.RegisterHandler`).
    fn message_ids(&self) -> Vec<(u16, bool)> {
        Vec::new()
    }
    fn on_message(
        &mut self,
        _srv: &mut Server,
        _conn: ConnId,
        _id: u16,
        _r: &mut NetworkReader<'_>,
    ) -> sl_mirror::Result<()> {
        Ok(())
    }
    fn on_connected(&self, _srv: &mut Server, _conn: ConnId) {}
    /// `OnServerAddPlayer`: spawn the `ReferenceHub` player prefab.
    fn on_add_player(&mut self, _srv: &mut Server, _conn: ConnId) {}
    /// `PlayerEvents.OnLeaving`, then `disconnect_drop` (kill the hub if alive).
    fn on_leaving(&mut self, _srv: &mut Server, _conn: &Connection, _disconnect_drop: bool) {}
    fn command_requires_authority(&self, _hash: u16) -> bool {
        true
    }
    fn on_command(
        &mut self,
        _srv: &mut Server,
        _conn: ConnId,
        _net_id: u32,
        _component: u8,
        _hash: u16,
        _payload: &[u8],
    ) {
    }
    /// Called once per frame before the network late update.
    fn update(&mut self, _srv: &mut Server, _dt: f32) {}
    /// `ReferenceHub.AllHubs.Count` (includes the host hub).
    fn hub_count(&self) -> usize {
        1
    }
    /// Round lifecycle side effects for the process (connection delay, idle mode, quitting).
    fn take_round_events(&mut self) -> Vec<RoundEvent> {
        Vec::new()
    }
    /// ServerLogs entry of the transport's authentication.
    fn log_network(&mut self, _text: &str, _rate_limit: bool) {}
    /// ServerLogs entries since the last frame.
    fn take_server_logs(&mut self) -> Vec<LogOutput> {
        Vec::new()
    }
    /// Whether a player follows the console feed.
    fn console_subscribed(&self) -> bool {
        false
    }
    /// A line printed on the server console, for its subscribers.
    fn print_console(&mut self, _srv: &mut Server, _line: &str) {}
    /// A dedicated server console line. Returns the printed response.
    fn console_command(&mut self, _srv: &mut Server, _line: &str) -> Option<String> {
        None
    }
}
