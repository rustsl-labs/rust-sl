//! Server-side Mirror runtime: `NetworkServer`, `NetworkConnectionToClient`, `NetworkIdentity`
//! bookkeeping and `NetworkTime`, driven by the sl-netlib transport.
//!
//! The game world is not stored here. Component state lives in the game crate, reached through
//! [`EntityStore`]; message handling goes through [`App`]. Everything runs on one task, like
//! the Unity main thread.

pub mod connection;
pub mod disconnect;
pub mod ema;
pub mod identity;
pub mod ids;
pub mod server;

pub use connection::Connection;
pub use ema::ExponentialMovingAverage;
pub use identity::{ComponentMeta, Identity, Visibility};
pub use ids::IdMap;
pub use server::{App, EntityStore, Server, ServerConfig};

/// Mirror connection id (`peer.Id + 1`; 0 is the reserved host connection).
pub type ConnId = i32;

/// `LiteNetLib4MirrorTransport.channels` from the Loader prefab (data/network_manager.json):
/// six channels, the last one ReliableOrdered again.
pub const CHANNELS: [sl_netlib::DeliveryMethod; 6] = [
    sl_netlib::DeliveryMethod::ReliableOrdered,
    sl_netlib::DeliveryMethod::Unreliable,
    sl_netlib::DeliveryMethod::Sequenced,
    sl_netlib::DeliveryMethod::ReliableSequenced,
    sl_netlib::DeliveryMethod::ReliableUnordered,
    sl_netlib::DeliveryMethod::ReliableOrdered,
];

/// Mirror `Channels.Reliable`.
pub const RELIABLE: u8 = 0;
/// Mirror `Channels.Unreliable`.
pub const UNRELIABLE: u8 = 1;
