//! `NetworkConnectionToClient`: per-channel batchers, ping, rtt and ownership sets.
use crate::ema::ExponentialMovingAverage;
use crate::ConnId;
use sl_mirror::Batcher;
use sl_netlib::PeerId;
use std::collections::BTreeSet;
use std::net::SocketAddr;

/// `NetworkTime.PingInterval`.
pub const PING_INTERVAL: f64 = 2.0;
/// `NetworkTime.PingWindowSize`.
pub const PING_WINDOW_SIZE: i32 = 6;

pub struct Connection {
    pub id: ConnId,
    pub peer: PeerId,
    pub addr: SocketAddr,
    /// `IpOverride` (proxy passthrough / real ip).
    pub ip_override: Option<String>,
    pub is_authenticated: bool,
    pub is_ready: bool,
    /// `DummyNetworkConnection`: no transport, sends are dropped and it never observes.
    pub dummy: bool,
    /// `lastMessageTime` (Time.time).
    pub last_message_time: f64,
    /// `identity` (main player object net id).
    pub identity: Option<u32>,
    /// `owned`.
    pub owned: BTreeSet<u32>,
    /// `observing`.
    pub observing: BTreeSet<u32>,
    /// `remoteTimeStamp` of the batch being processed.
    pub remote_time_stamp: f64,
    /// Last `TimeSnapshotMessage` (remote, local) pair. The server-side snapshot
    /// interpolation result (`remoteTimeline`) is not read by the game.
    pub last_time_snapshot: Option<(f64, f64)>,
    pub rtt: ExponentialMovingAverage,
    pub(crate) last_ping_time: f64,
    #[cfg(feature = "test-support")]
    pub enqueue_count: usize,
    pub(crate) batches: [Option<Batcher>; crate::CHANNELS.len()],
    /// The reliable messages of a scene that this client has yet to load.
    pub(crate) reloaded: Option<Batcher>,
    /// Disconnect was requested; waiting for the transport event.
    pub(crate) disconnecting: bool,
    pub(crate) allowance: Allowance,
}

/// How much a client may still send. It fills up again with time, so that a client whose messages all come at once after a pause
/// is as welcome as any other. A client sends its movement with every frame it draws and little else.
pub(crate) struct Allowance {
    messages: f64,
    bytes: f64,
    since: f64,
}
impl Allowance {
    const MESSAGES: (f64, f64) = (3000., 15_000.);
    const BYTES: (f64, f64) = (512. * 1024., 4. * 1024. * 1024.);

    fn new(now: f64) -> Self {
        Self { messages: Self::MESSAGES.1, bytes: Self::BYTES.1, since: now }
    }
    /// Whether this was still allowed.
    pub fn take(&mut self, now: f64, messages: usize, bytes: usize) -> bool {
        let passed = (now - self.since).max(0.);
        self.since = now;
        let left = |have: f64, (rate, most): (f64, f64), taken: usize| (have + passed * rate).min(most) - taken as f64;
        self.messages = left(self.messages, Self::MESSAGES, messages);
        self.bytes = left(self.bytes, Self::BYTES, bytes);
        self.messages >= 0. && self.bytes >= 0.
    }
}

impl Connection {
    pub(crate) fn new(id: ConnId, peer: PeerId, addr: SocketAddr, now: f64) -> Self {
        Self {
            id,
            peer,
            addr,
            ip_override: None,
            is_authenticated: false,
            is_ready: false,
            dummy: false,
            last_message_time: now,
            identity: None,
            owned: BTreeSet::new(),
            observing: BTreeSet::new(),
            remote_time_stamp: 0.0,
            last_time_snapshot: None,
            rtt: ExponentialMovingAverage::new(PING_WINDOW_SIZE),
            last_ping_time: 0.0,
            #[cfg(feature = "test-support")]
            enqueue_count: 0,
            batches: Default::default(),
            reloaded: None,
            disconnecting: false,
            allowance: Allowance::new(now),
        }
    }

    /// `address` (`IpOverride ?? OriginalIpAddress`).
    pub fn address(&self) -> String {
        self.ip_override.clone().unwrap_or_else(|| self.addr.ip().to_string())
    }

    /// `IsAlive(timeout)`.
    pub fn is_alive(&self, now: f64, timeout: f32) -> bool {
        now - self.last_message_time < timeout as f64
    }
}

#[test]
fn an_honest_client_never_runs_out() {
    let mut a = Allowance::new(0.);
    // A thousand frames per second with a voice message for every twentieth, half a minute of it at once, and on it goes.
    let second = |a: &mut Allowance, now: f64| (0..1050).all(|_| a.take(now, 1, 60));
    assert!((0..12).all(|_| second(&mut a, 30.)));
    assert!((31..90).all(|s| second(&mut a, f64::from(s))));
    // Nobody can go on for long with more, neither with many small ones nor with a few large ones.
    let lasts = |messages: usize, bytes: usize| {
        let mut a = Allowance::new(0.);
        (0..60_000).position(|i| !a.take(f64::from(i) / 1000., messages, bytes)).map(|ms| ms / 1000)
    };
    assert_eq!((lasts(10, 100), lasts(0, 2048)), (Some(2), Some(2)));
    assert_eq!(lasts(2, 200), None);
}
