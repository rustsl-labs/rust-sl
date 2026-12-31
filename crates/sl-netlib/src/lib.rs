//! LiteNetLib reimplementation (protocol id 13, as embedded in `LiteNetLib4Mirror.dll` 1.2.8).
//!
//! Server-side only. One [`NetManager`] owns the UDP sockets and every peer's state. The application talks to it
//! through [`NetHandle`] (commands in) and an [`NetEvent`] receiver (events out).

pub mod a2s;
pub mod channel;
pub mod data;
pub mod manager;
pub mod packet;
pub mod peer;
mod socket;
pub mod time;

pub use data::{NetDataReader, NetDataWriter};
pub use manager::{ConnectionRequest, NetConfig, NetEvent, NetHandle, NetManager, RequestId};
pub use packet::{DeliveryMethod, DisconnectReason, PacketProperty};
pub use peer::PeerId;

/// Constants from `NetConstants.cs`.
pub mod consts {
    pub const PROTOCOL_ID: i32 = 13;
    pub const DEFAULT_WINDOW_SIZE: usize = 64;
    pub const SOCKET_BUFFER_SIZE: usize = 1_048_576;
    pub const CHANNELED_HEADER_SIZE: usize = 4;
    pub const FRAGMENT_HEADER_SIZE: usize = 6;
    pub const FRAGMENTED_HEADER_TOTAL_SIZE: usize = 10;
    pub const MAX_SEQUENCE: i32 = 32768;
    pub const HALF_MAX_SEQUENCE: i32 = 16384;
    pub const MAX_FRAGMENTS_IN_WINDOW: usize = 32;
    pub const POSSIBLE_MTU: [usize; 6] = [1024, 1164, 1392, 1404, 1424, 1432];
    pub const MAX_PACKET_SIZE: usize = 1432;
    pub const MAX_CONNECTION_NUMBER: u8 = 4;
}

/// `NetUtils.RelativeSequenceNumber`.
#[inline]
pub fn relative_sequence(number: i32, expected: i32) -> i32 {
    (number - expected + consts::MAX_SEQUENCE + consts::HALF_MAX_SEQUENCE) % consts::MAX_SEQUENCE
        - consts::HALF_MAX_SEQUENCE
}

/// Keeps the system from giving the process huge pages. The allocator asks for them, but the server is no faster with them and
/// takes a third more memory.
pub fn small_pages() {
    #[cfg(target_os = "linux")]
    // SAFETY: only sets how the kernel backs memory that is touched from now on.
    unsafe {
        libc::prctl(libc::PR_SET_THP_DISABLE, 1_usize, 0_usize, 0_usize, 0_usize);
    }
}

/// Makes the system wake the calling thread when it asked for it instead of when it suits the system.
pub fn precise_timers() {
    #[cfg(target_os = "linux")]
    // SAFETY: only sets how much later than asked for the thread may wake up, in nanoseconds.
    unsafe {
        libc::prctl(libc::PR_SET_TIMERSLACK, 1_usize);
    }
    #[cfg(windows)]
    // SAFETY: only sets the resolution of the timers of the process, in milliseconds.
    unsafe {
        windows_sys::Win32::Media::timeBeginPeriod(1);
    }
}
