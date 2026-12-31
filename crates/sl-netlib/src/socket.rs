//! The UDP sockets. Datagrams go in and out many at a time where the system can do that: a server with a hundred players
//! gets and sends some twenty thousand in a second, and asking the system for each costs more than what is in them.

use std::io;
use std::net::{SocketAddr, UdpSocket};

use crate::consts::{MAX_PACKET_SIZE, SOCKET_BUFFER_SIZE};

/// How many datagrams the system gives or takes at once.
const BATCH: usize = 64;
/// How many times that one look at a socket takes at most.
const ROUNDS: usize = 64;
/// One byte over the greatest size, so that longer datagrams can be told apart and dropped.
const SIZE: usize = MAX_PACKET_SIZE + 1;

pub struct Socket {
    socket: UdpSocket,
    #[cfg(target_os = "linux")]
    many: Box<linux::Many>,
    #[cfg(not(target_os = "linux"))]
    buffer: Box<[u8; SIZE]>,
}

/// What `wait` needs of a socket.
#[cfg(target_os = "linux")]
pub type Watched = std::os::fd::RawFd;
#[cfg(not(target_os = "linux"))]
pub type Watched = ();

/// Waits until there is something to read, or for as long as `most`.
#[cfg(target_os = "linux")]
pub fn wait(sockets: &[Watched], most: std::time::Duration) {
    let mut asked: Vec<_> = sockets.iter().map(|&fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 }).collect();
    // SAFETY: the array lives through the call. A socket that has been closed by then only gives an error.
    let ready = unsafe { libc::poll(asked.as_mut_ptr(), asked.len() as _, most.as_millis() as _) };
    if ready < 0 {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}
#[cfg(not(target_os = "linux"))]
pub fn wait(_: &[Watched], most: std::time::Duration) {
    std::thread::sleep(most.min(std::time::Duration::from_millis(10)));
}

impl Socket {
    #[cfg(target_os = "linux")]
    pub fn watched(&self) -> Watched {
        std::os::fd::AsRawFd::as_raw_fd(&self.socket)
    }
    #[cfg(not(target_os = "linux"))]
    pub fn watched(&self) -> Watched {}
    /// With LiteNetLib's options: 1 MiB buffers, v6-only for the IPv6 socket.
    pub fn bind(addr: SocketAddr) -> io::Result<Self> {
        use socket2::{Domain, Protocol, Type};
        let s = socket2::Socket::new(Domain::for_address(addr), Type::DGRAM, Some(Protocol::UDP))?;
        if addr.is_ipv6() {
            s.set_only_v6(true)?;
        }
        let _ = s.set_recv_buffer_size(SOCKET_BUFFER_SIZE);
        let _ = s.set_send_buffer_size(SOCKET_BUFFER_SIZE);
        #[cfg(target_os = "linux")]
        linux::dont_fragment(&s, addr);
        s.set_nonblocking(true)?;
        s.bind(&addr.into())?;
        #[cfg(windows)]
        disable_udp_connreset(&s);
        Ok(Self {
            socket: s.into(),
            #[cfg(target_os = "linux")]
            many: Default::default(),
            #[cfg(not(target_os = "linux"))]
            buffer: Box::new([0; SIZE]),
        })
    }

    /// Hands over every datagram that has arrived, without waiting for more.
    #[cfg(target_os = "linux")]
    pub fn receive(&mut self, mut take: impl FnMut(&[u8], SocketAddr)) {
        use std::os::fd::AsRawFd;
        // Someone may send faster than this can read. What is left waits for the next look at the socket.
        for _ in 0..ROUNDS {
            if self.many.receive(self.socket.as_raw_fd(), &mut take) < BATCH {
                return;
            }
        }
    }
    /// Sends as many of the datagrams as the system has room for, and says how many that were. One that cannot be sent at
    /// all counts, too.
    #[cfg(target_os = "linux")]
    pub fn send<'a>(&mut self, datagrams: impl Iterator<Item = (&'a [u8], SocketAddr)>) -> usize {
        use std::os::fd::AsRawFd;
        self.many.send(self.socket.as_raw_fd(), datagrams)
    }

    #[cfg(not(target_os = "linux"))]
    pub fn receive(&mut self, mut take: impl FnMut(&[u8], SocketAddr)) {
        // Bounded like the other one.
        for _ in 0..BATCH * ROUNDS {
            match self.socket.recv_from(&mut self.buffer[..]) {
                Ok((n, from)) if n <= MAX_PACKET_SIZE => take(&self.buffer[..n], from),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
                Err(e) => tracing::debug!("recv: {e}"),
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    pub fn send<'a>(&mut self, datagrams: impl Iterator<Item = (&'a [u8], SocketAddr)>) -> usize {
        let mut done = 0;
        for (data, addr) in datagrams {
            match self.socket.send_to(data, addr) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => tracing::trace!("send to {addr}: {e}"),
                Ok(_) => {}
            }
            done += 1;
        }
        done
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{BATCH, SIZE};
    use crate::consts::MAX_PACKET_SIZE;
    use libc::{c_uint, iovec, mmsghdr, msghdr, sockaddr_in, sockaddr_in6, sockaddr_storage, socklen_t};
    use std::mem::{size_of, zeroed};
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};

    /// What `recvmmsg` and `sendmmsg` need of `BATCH` datagrams.
    pub struct Many {
        buffers: Box<[[u8; SIZE]]>,
        slices: [iovec; BATCH],
        names: [sockaddr_storage; BATCH],
        headers: [mmsghdr; BATCH],
    }
    // SAFETY: the pointers in it are only used within a call, which first sets all of those that the system follows.
    unsafe impl Send for Many {}
    impl Default for Many {
        fn default() -> Self {
            // SAFETY: zeros are valid for all of these.
            unsafe {
                Self {
                    buffers: vec![[0; SIZE]; BATCH].into_boxed_slice(),
                    slices: zeroed(),
                    names: zeroed(),
                    headers: zeroed(),
                }
            }
        }
    }

    /// `Socket.DontFragment`, which LiteNetLib sets, too. It also spares the system the numbers of fragments.
    pub fn dont_fragment(s: &socket2::Socket, addr: SocketAddr) {
        use std::os::fd::AsRawFd;
        if addr.is_ipv4() {
            let probe: libc::c_int = libc::IP_PMTUDISC_PROBE;
            // SAFETY: the option takes an int, and the socket is open.
            unsafe {
                let size = size_of::<libc::c_int>() as socklen_t;
                libc::setsockopt(s.as_raw_fd(), libc::IPPROTO_IP, libc::IP_MTU_DISCOVER, (&raw const probe).cast(), size);
            }
        }
    }

    fn address(name: &sockaddr_storage) -> Option<SocketAddr> {
        // SAFETY: the family tells which of the types it is, and the storage is large and aligned enough for all.
        unsafe {
            match i32::from(name.ss_family) {
                libc::AF_INET => {
                    let a = &*(&raw const *name).cast::<sockaddr_in>();
                    let ip = Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr));
                    Some(SocketAddrV4::new(ip, u16::from_be(a.sin_port)).into())
                }
                libc::AF_INET6 => {
                    let a = &*(&raw const *name).cast::<sockaddr_in6>();
                    let ip = Ipv6Addr::from(a.sin6_addr.s6_addr);
                    Some(SocketAddrV6::new(ip, u16::from_be(a.sin6_port), a.sin6_flowinfo, a.sin6_scope_id).into())
                }
                _ => None,
            }
        }
    }
    fn write_address(addr: SocketAddr, name: &mut sockaddr_storage) -> socklen_t {
        // SAFETY: as above. The rest of the storage stays as it is, for the length leaves it out.
        unsafe {
            match addr {
                SocketAddr::V4(v4) => {
                    let mut a: sockaddr_in = zeroed();
                    a.sin_family = libc::AF_INET as _;
                    a.sin_port = v4.port().to_be();
                    a.sin_addr.s_addr = u32::from(*v4.ip()).to_be();
                    (&raw mut *name).cast::<sockaddr_in>().write(a);
                    size_of::<sockaddr_in>() as socklen_t
                }
                SocketAddr::V6(v6) => {
                    let mut a: sockaddr_in6 = zeroed();
                    a.sin6_family = libc::AF_INET6 as _;
                    a.sin6_port = v6.port().to_be();
                    a.sin6_addr.s6_addr = v6.ip().octets();
                    a.sin6_flowinfo = v6.flowinfo();
                    a.sin6_scope_id = v6.scope_id();
                    (&raw mut *name).cast::<sockaddr_in6>().write(a);
                    size_of::<sockaddr_in6>() as socklen_t
                }
            }
        }
    }

    impl Many {
        fn header(&mut self, i: usize, length: socklen_t) {
            // SAFETY: zeros are valid, too.
            let mut h: msghdr = unsafe { zeroed() };
            h.msg_name = (&raw mut self.names[i]).cast();
            h.msg_namelen = length;
            h.msg_iov = &raw mut self.slices[i];
            h.msg_iovlen = 1;
            self.headers[i] = mmsghdr { msg_hdr: h, msg_len: 0 };
        }
        pub fn receive(&mut self, socket: i32, take: &mut impl FnMut(&[u8], SocketAddr)) -> usize {
            for i in 0..BATCH {
                self.slices[i] = iovec { iov_base: self.buffers[i].as_mut_ptr().cast(), iov_len: SIZE };
                self.header(i, size_of::<sockaddr_storage>() as socklen_t);
            }
            // SAFETY: every header points at memory of `self` that lives through the call.
            let count = unsafe {
                libc::recvmmsg(socket, self.headers.as_mut_ptr(), BATCH as c_uint, libc::MSG_DONTWAIT as _, std::ptr::null_mut())
            };
            let Ok(count) = usize::try_from(count) else {
                let e = std::io::Error::last_os_error();
                if e.kind() != std::io::ErrorKind::WouldBlock {
                    tracing::debug!("recv: {e}");
                }
                return 0;
            };
            for i in 0..count {
                let length = self.headers[i].msg_len as usize;
                if let Some(from) = address(&self.names[i]).filter(|_| length <= MAX_PACKET_SIZE) {
                    take(&self.buffers[i][..length], from);
                }
            }
            count
        }
        pub fn send<'a>(&mut self, socket: i32, mut datagrams: impl Iterator<Item = (&'a [u8], SocketAddr)>) -> usize {
            let mut done = 0;
            loop {
                let mut count = 0;
                for (data, to) in datagrams.by_ref().take(BATCH) {
                    self.slices[count] = iovec { iov_base: data.as_ptr().cast_mut().cast(), iov_len: data.len() };
                    let length = write_address(to, &mut self.names[count]);
                    self.header(count, length);
                    count += 1;
                }
                let mut sent = 0;
                while sent < count {
                    // SAFETY: as above, and the datagrams are borrowed for longer than that. The system only reads them.
                    let n = unsafe {
                        let left = (count - sent) as c_uint;
                        libc::sendmmsg(socket, self.headers.as_mut_ptr().add(sent), left, libc::MSG_DONTWAIT as _)
                    };
                    if n < 1 {
                        let e = std::io::Error::last_os_error();
                        if e.kind() == std::io::ErrorKind::WouldBlock {
                            return done + sent;
                        }
                        // The first of them cannot be sent. The others may.
                        tracing::trace!("send: {e}");
                    }
                    sent += n.max(1) as usize;
                }
                done += count;
                if count < BATCH {
                    return done;
                }
            }
        }
    }
}

/// `SIO_UDP_CONNRESET` off, as LiteNetLib does on Windows, so ICMP port-unreachable
/// does not surface as recv errors.
#[cfg(windows)]
fn disable_udp_connreset(s: &socket2::Socket) {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{WSAIoctl, SOCKET};
    const SIO_UDP_CONNRESET: u32 = 0x9800_000C;
    let off: u32 = 0;
    let mut returned: u32 = 0;
    // SAFETY: valid socket handle owned by `s`; in-buffer is a live u32; no out-buffer/overlapped.
    let rc = unsafe {
        WSAIoctl(
            s.as_raw_socket() as SOCKET,
            SIO_UDP_CONNRESET,
            &off as *const u32 as *const _,
            4,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
            None,
        )
    };
    if rc != 0 {
        tracing::debug!("SIO_UDP_CONNRESET failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datagrams_arrive_whole_and_too_long_ones_do_not() {
        for ip in ["127.0.0.1", "::1"] {
            let any: SocketAddr = (ip.parse::<std::net::IpAddr>().unwrap(), 0).into();
            let Ok(mut a) = Socket::bind(any) else { continue };
            let mut b = Socket::bind(any).unwrap();
            let (from, to) = (a.socket.local_addr().unwrap(), b.socket.local_addr().unwrap());
            let sizes: Vec<usize> = (0..200).map(|i| [1, 9, 700, MAX_PACKET_SIZE, MAX_PACKET_SIZE + 5][i % 5]).collect();
            let datagrams: Vec<Vec<u8>> = sizes.iter().enumerate().map(|(i, &n)| vec![i as u8; n]).collect();
            a.send(datagrams.iter().map(|d| (&d[..], to)));
            let mut got = Vec::new();
            for _ in 0..100 {
                b.receive(|data, sender| {
                    assert_eq!(sender, from);
                    got.push(data.to_vec());
                });
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let expected: Vec<_> = datagrams.into_iter().filter(|d| d.len() <= MAX_PACKET_SIZE).collect();
            assert_eq!(got, expected);
        }
    }
}
