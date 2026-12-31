//! Query.QueryServer: the TCP remote console (`enable_query`). Every packet is an
//! AES-256-GCM message under the SHA-256 of the password, behind a big endian u16
//! length. Commands run on the main loop; this module only owns the sockets.
use aes_gcm::{
    aead::{consts::U32, Aead, KeyInit},
    aes::Aes256,
    AesGcm,
};
use parking_lot::Mutex;
use rand::{rngs::OsRng, RngCore};
use sha2::{Digest, Sha256};
use sl_config::GameConfig;
use sl_game::{QueryOutput, QueryRights};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{tcp::OwnedWriteHalf, TcpListener};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tracing::{error, info, warn};

type Cipher = AesGcm<Aes256, U32>;

const NONCE: usize = 32;
const TAG: usize = 16;
/// QueryHandshake.ChallengeLength and the bytes before a client's optional fields.
const CHALLENGE: usize = 24;
const HANDSHAKE_TO_SERVER: usize = 35;
/// QueryMessage.HeaderSize.
const HEADER: usize = 13;
const WRITE_TIMEOUT: Duration = Duration::from_millis(150);
/// How many connections without the password one address may open before the server ignores it for a while.
const STRIKES: u32 = 20;
const STRIKE_TIME: Duration = Duration::from_secs(60);
/// How many commands of one client the server takes in a second. More have to wait.
const COMMANDS_PER_SECOND: u32 = 100;

/// QueryHandshake.ClientFlags.
mod flag {
    pub const SUPPRESS_RA_RESPONSES: u8 = 1;
    pub const SUBSCRIBE_CONSOLE: u8 = 2;
    pub const SUBSCRIBE_LOGS: u8 = 4;
    pub const RA_METADATA: u8 = 8;
    pub const RESTRICT_PERMISSIONS: u8 = 16;
    pub const LOG_USERNAME: u8 = 32;
}
/// QueryMessage.ClientReceivedContentType.
mod content {
    pub const CONSOLE: u8 = 0;
    pub const COMMAND_EXCEPTION: u8 = 1;
    pub const QUERY: u8 = 2;
    pub const RA_SERIALIZED: u8 = 3;
    pub const RA_PLAIN: u8 = 4;
    pub const RA_UNSUCCESSFUL: u8 = 5;
}
/// PlayerPermissions.ServerConsoleCommands and ServerLogLiveFeed.
const CONSOLE_COMMANDS: u64 = 1 << 16;
const LIVE_FEED: u64 = 1 << 29;

/// What the main loop applies to the world.
#[derive(Debug, PartialEq)]
pub enum Event {
    Connected { key: u64, id: String },
    Authenticated { key: u64, id: String, rights: QueryRights },
    Command { key: u64, line: String },
    Closed { key: u64 },
    /// A ServerLogs entry of type Query.
    Log(String),
}

/// QueryServer.ReloadConfig.
#[derive(Clone)]
struct Limits {
    permissions: u64,
    kick_power: u8,
    timeout: Duration,
    time_difference: u64,
    clients: usize,
}
impl From<&GameConfig> for Limits {
    fn from(c: &GameConfig) -> Self {
        Self {
            permissions: c.query_permissions,
            kick_power: c.query_kick_power,
            timeout: Duration::from_millis(c.query_timeout_time.into()),
            time_difference: c.query_maximum_time_difference.max(0) as u64,
            clients: c.query_clients_limit.max(1) as usize,
        }
    }
}

/// The way to a connection. It ends when this is gone.
struct Client {
    tx: mpsc::UnboundedSender<QueryOutput>,
    /// Whether it has shown the password.
    known: bool,
}

/// The addresses that keep connecting without the password.
#[derive(Default)]
struct Strangers(HashMap<IpAddr, (u32, Instant)>);
impl Strangers {
    /// One address, or the network a single customer has with IPv6.
    fn of(address: IpAddr) -> IpAddr {
        match address.to_canonical() {
            IpAddr::V6(v6) => IpAddr::V6((u128::from(v6) >> 64 << 64).into()),
            v4 => v4,
        }
    }
    /// Counts a connection. False if there were too many of this address, and whether that is new.
    fn welcome(&mut self, address: IpAddr) -> Result<(), bool> {
        const MOST: usize = 4096;
        let now = Instant::now();
        if self.0.len() >= MOST {
            self.0.retain(|_, (_, since)| now - *since < STRIKE_TIME);
            if self.0.len() >= MOST {
                self.0.clear();
            }
        }
        let (strikes, since) = self.0.entry(Self::of(address)).or_insert((0, now));
        if now - *since >= STRIKE_TIME {
            (*strikes, *since) = (0, now);
        }
        *strikes = strikes.saturating_add(1);
        if *strikes > STRIKES { Err(*strikes == STRIKES + 1) } else { Ok(()) }
    }
    fn forgive(&mut self, address: IpAddr) {
        self.0.remove(&Self::of(address));
    }
}

struct Inner {
    cipher: Cipher,
    buffer: usize,
    limits: Mutex<Limits>,
    clients: Mutex<HashMap<u64, Client>>,
    strangers: Mutex<Strangers>,
    next: AtomicU64,
    events: mpsc::UnboundedSender<Event>,
}

pub struct QueryServer {
    inner: Option<Arc<Inner>>,
    pub events: mpsc::UnboundedReceiver<Event>,
    stop: watch::Sender<bool>,
}

impl QueryServer {
    /// The constructor and StartServer. A bad configuration is only logged.
    pub fn start(cfg: &GameConfig, port: u16) -> Self {
        let (tx, events) = mpsc::unbounded_channel();
        let (stop, _) = watch::channel(false);
        let mut server = Self { inner: None, events, stop };
        let port = i32::from(port) + cfg.query_port_shift;
        let Some(port) = u16::try_from(port).ok().filter(|&p| p > 0) else {
            error!("Query port is set to {port}, but it must be between 1 and 65535.");
            return server;
        };
        if cfg.query_administrator_password.encode_utf16().count() < 8 {
            error!("Query password can't be shorter than 8 characters.");
            return server;
        }
        if cfg.query_rx_buffer_size < 3072 {
            error!("Query RX buffer can't be smaller than 3072.");
            return server;
        }
        let key = Sha256::digest(cfg.query_administrator_password.as_bytes());
        let inner = Arc::new(Inner {
            cipher: Cipher::new(&key),
            buffer: cfg.query_rx_buffer_size.into(),
            limits: Mutex::new(cfg.into()),
            clients: Default::default(),
            strangers: Default::default(),
            next: AtomicU64::new(1),
            events: tx,
        });
        let binds = [
            (&cfg.query_bind_ip1, cfg.query_socket_ip1_dualmode, cfg.query_socket_ip1_linger),
            (&cfg.query_bind_ip2, cfg.query_socket_ip2_dualmode, cfg.query_socket_ip2_linger),
        ];
        let mut listening = false;
        for (i, (ip, dual, linger)) in (1..).zip(binds) {
            if ip.trim().is_empty() {
                continue;
            }
            let Ok(ip) = ip.trim().parse::<IpAddr>() else {
                error!("Invalid IP address {i} for query server.");
                continue;
            };
            let address = SocketAddr::new(ip, port);
            info!("Query bind endpoint {i} set to {address}");
            match listen(address, dual) {
                Ok(listener) => {
                    listening = true;
                    tokio::spawn(accept(inner.clone(), listener, linger, server.stop.subscribe()));
                }
                Err(e) => error!("Query server error: {e}"),
            }
        }
        if listening {
            info!("Starting query server on port {port} TCP...");
            server.inner = Some(inner);
        } else {
            error!("Can't start query server. Check if query bind addresses are correct.");
        }
        server
    }

    pub fn reload(&self, cfg: &GameConfig) {
        if let Some(inner) = &self.inner {
            *inner.limits.lock() = cfg.into();
        }
    }

    pub fn send(&self, key: u64, output: QueryOutput) {
        if let Some(client) = self.inner.as_ref().and_then(|i| i.clients.lock().get(&key).map(|c| c.tx.clone())) {
            let _ = client.send(output);
        }
    }

    /// StopServer; waits for the clients to be told.
    pub async fn stop(&self) {
        let Some(inner) = &self.inner else { return };
        info!("Stopping query server...");
        let _ = self.stop.send(true);
        let _ = tokio::time::timeout(Duration::from_millis(500), async {
            while !inner.clients.lock().is_empty() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await;
        info!("Query server stopped.");
    }
}

/// TcpListener; an IPv6 socket is IPv6 only unless DualMode is set.
fn listen(address: SocketAddr, dual: bool) -> std::io::Result<TcpListener> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::for_address(address), Type::STREAM, Some(Protocol::TCP))?;
    if address.is_ipv6() {
        socket.set_only_v6(!dual)?;
    }
    // Windows would let another process take the port over.
    #[cfg(unix)]
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&address.into())?;
    socket.listen(128)?;
    TcpListener::from_std(socket.into())
}

async fn accept(inner: Arc<Inner>, listener: TcpListener, linger: bool, mut stop: watch::Receiver<bool>) {
    loop {
        let (stream, remote) = tokio::select! {
            r = listener.accept() => match r {
                Ok(v) => v,
                Err(e) => {
                    warn!("An exception occured when accepting incoming query connection: {e}");
                    tokio::time::sleep(Duration::from_millis(15)).await;
                    continue;
                }
            },
            _ = stop.changed() => return,
        };
        let welcome = inner.strangers.lock().welcome(remote.ip());
        if let Err(new) = welcome {
            if new {
                warn!("Query connections from {} are ignored for a while: there were too many without the right password.", remote.ip());
            }
            continue;
        }
        let _ = stream.set_nodelay(true);
        if linger {
            let _ = socket2::SockRef::from(&stream).set_linger(Some(Duration::ZERO));
        }
        let local = stream.local_addr().map(|a| a.to_string()).unwrap_or_default();
        let key = inner.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::unbounded_channel();
        let full = {
            let mut clients = inner.clients.lock();
            let limit = inner.limits.lock().clients;
            if clients.len() >= limit {
                // Nobody can keep the owner out by holding connections: the oldest without the password has to go.
                if let Some(oldest) = clients.iter().filter(|(_, c)| !c.known).map(|(&k, _)| k).min() {
                    clients.remove(&oldest);
                }
            }
            let full = clients.len() >= limit;
            if !full {
                clients.insert(key, Client { tx, known: false });
            }
            full
        };
        let (reader, writer) = stream.into_split();
        let limits = inner.limits.lock().clone();
        let mut user = User {
            inner: inner.clone(),
            key,
            remote,
            id: format!("Query ({remote})"),
            writer,
            session: None,
            timeout: limits.timeout,
            second: (Instant::now(), 0),
        };
        if full {
            warn!("New query connection from {remote} on {local}, but the query server is full.");
            tokio::spawn(async move { user.message("Query server is full.").await });
            continue;
        }
        info!("New query connection from {remote} on {local}.");
        let stop = stop.clone();
        tokio::spawn(async move {
            let _ = user.inner.events.send(Event::Connected { key, id: user.id.clone() });
            user.run(reader, rx, stop).await;
            user.inner.clients.lock().remove(&key);
            let _ = user.inner.events.send(Event::Closed { key });
        });
    }
}

struct Session {
    max_packet: usize,
    flags: u8,
    rx: u32,
    tx: u32,
}

/// QueryUser.
struct User {
    inner: Arc<Inner>,
    key: u64,
    remote: SocketAddr,
    id: String,
    writer: OwnedWriteHalf,
    session: Option<Session>,
    timeout: Duration,
    /// When the current second began, and how many commands came in it.
    second: (Instant, u32),
}

/// The connection is over.
struct Closed;

fn unix_time() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

impl User {
    async fn run(&mut self, mut reader: tokio::net::tcp::OwnedReadHalf, mut output: mpsc::UnboundedReceiver<QueryOutput>, mut stop: watch::Receiver<bool>) {
        let mut challenge = [0; CHALLENGE];
        OsRng.fill_bytes(&mut challenge);
        // QueryHandshake.Serialize: the largest packet, the time, the challenge and the timeout.
        let mut hello = 36u16.to_be_bytes().to_vec();
        hello.extend((self.inner.buffer as u16).to_be_bytes());
        hello.extend(unix_time().to_be_bytes());
        hello.extend(challenge);
        hello.extend((self.timeout.as_millis() as u16).to_be_bytes());
        if self.write(&hello).await.is_err() {
            warn!("Query connection from {}: sending handshake failed.", self.remote);
            return;
        }
        let mut buffer = Vec::new();
        let mut last_rx = Instant::now();
        loop {
            while let Some(length) = buffer.first_chunk::<2>().map(|b| usize::from(u16::from_be_bytes(*b))) {
                let limit = self.inner.buffer;
                if length > limit {
                    info!("Query connection from {} disconnected (packet too large, limit set in gameplay config).", self.remote);
                    self.message(&format!("Query input can't exceed {limit} bytes (limit set in config).")).await;
                    return;
                }
                let Some(packet) = buffer.get(2..2 + length) else { break };
                let clear = self.decrypt(packet);
                buffer.drain(..2 + length);
                last_rx = Instant::now();
                let result = match clear {
                    Some(clear) if self.session.is_some() => self.command(&clear).await,
                    Some(clear) => self.handshake(&clear, &challenge).await,
                    None => {
                        self.decryption_failed().await;
                        Err(Closed)
                    }
                };
                if result.is_err() {
                    return;
                }
            }
            tokio::select! {
                r = reader.read_buf(&mut buffer) => {
                    if !matches!(r, Ok(1..)) {
                        return;
                    }
                }
                output = output.recv() => {
                    // Without a sender the place is somebody else's now.
                    let Some(output) = output else { return };
                    if self.output(output).await.is_err() {
                        return;
                    }
                }
                _ = tokio::time::sleep_until(last_rx + self.timeout) => return,
                _ = stop.changed() => {
                    self.message("Server is shutting down...").await;
                    return;
                }
            }
        }
    }

    fn decrypt(&self, packet: &[u8]) -> Option<Vec<u8>> {
        let (nonce, data) = packet.split_first_chunk::<NONCE>()?;
        self.inner.cipher.decrypt(nonce.into(), data).ok()
    }

    async fn decryption_failed(&mut self) {
        let remote = self.remote;
        if self.session.is_some() {
            info!("Query connection from {remote} disconnected (can't decrypt data).");
            self.log(format!("Query message from {remote} can't be decrypted"));
        } else {
            info!("Query connection from {remote} disconnected (can't decrypt handshake, likely invalid password was used).");
            self.log(format!("Query handshake from {remote} can't be decrypted (likely invalid password was used)."));
        }
        self.message("Decryption failed!").await;
    }

    fn log(&self, text: String) {
        let _ = self.inner.events.send(Event::Log(text));
    }

    /// HandleHandshake.
    async fn handshake(&mut self, data: &[u8], challenge: &[u8; CHALLENGE]) -> Result<(), Closed> {
        let remote = self.remote;
        let Some(hello) = Handshake::read(data) else {
            info!("An exception occured when processing query client {remote}: malformed handshake");
            return Err(Closed);
        };
        let limits = self.inner.limits.lock().clone();
        if unix_time().abs_diff(hello.timestamp) > limits.time_difference {
            info!("Query handshake from {remote} failed validation - invalid time or timezone (on server or client).");
            self.log(format!("Query client {remote} failed authentication (invalid timestamp)."));
            self.message("Message failed validation - invalid timestamp!").await;
            return Err(Closed);
        }
        if hello.challenge != challenge {
            info!("Query handshake from {remote} failed validation - invalid auth challenge.");
            self.log(format!("Query client {remote} failed authentication (invalid auth challenge)."));
            self.message("Message failed validation - invalid auth challenge!").await;
            return Err(Closed);
        }
        info!("Query client {remote} has successfully authenticated.");
        self.log(format!("Query client {remote} has successfully authenticated."));
        self.session = Some(Session { max_packet: hello.max_packet, flags: hello.flags, rx: 0, tx: 0 });
        if let Some(name) = &hello.username {
            self.id = format!("{name} ({remote})");
        }
        let permissions = limits.permissions & hello.permissions;
        self.message("Authentication successful!").await;
        let mut rights = QueryRights {
            permissions,
            kick_power: limits.kick_power.min(hello.kick_power),
            ..Default::default()
        };
        if hello.flags & flag::SUBSCRIBE_CONSOLE != 0 {
            rights.console = permissions & LIVE_FEED != 0 && permissions & CONSOLE_COMMANDS != 0;
            self.message(match rights.console {
                true => "You have been subscribed to server console output.",
                false => "You don't have permissions to subscribe to server console output!",
            })
            .await;
        }
        if hello.flags & flag::SUBSCRIBE_LOGS != 0 {
            rights.log = permissions & LIVE_FEED != 0;
            self.message(match rights.log {
                true => "You have been subscribed to live server logs.",
                false => "You don't have permissions to subscribe to live server logs!",
            })
            .await;
        }
        self.inner.strangers.lock().forgive(remote.ip());
        match self.inner.clients.lock().get_mut(&self.key) {
            Some(client) => client.known = true,
            None => return Err(Closed),
        }
        let _ = self.inner.events.send(Event::Authenticated { key: self.key, id: self.id.clone(), rights });
        Ok(())
    }

    /// HandleMessage.
    async fn command(&mut self, data: &[u8]) -> Result<(), Closed> {
        let remote = self.remote;
        let Some((header, payload)) = data.split_first_chunk::<HEADER>() else {
            info!("An exception occured when processing query client {remote}: malformed message");
            return Err(Closed);
        };
        let [a, b, c, d, time @ .., kind] = *header;
        let session = self.session.as_mut().expect("authenticated client");
        session.rx = session.rx.wrapping_add(1);
        let sequential = u32::from_be_bytes([a, b, c, d]) == session.rx;
        let tolerance = self.inner.limits.lock().time_difference;
        if !sequential || unix_time().abs_diff(i64::from_be_bytes(time)) > tolerance {
            info!("Query message from {remote} failed validation - invalid time, timezone (on server or client) or a reply attack.");
            self.log(format!("Query message from {remote} failed validation (invalid timestamp)."));
            self.message("Message failed validation!").await;
            return Err(Closed);
        }
        if kind != 0 {
            let _ = self.send(content::COMMAND_EXCEPTION, b"Unknown query message content type!").await;
            return Ok(());
        }
        let (since, count) = &mut self.second;
        if since.elapsed() >= Duration::from_secs(1) {
            (*since, *count) = (Instant::now(), 0);
        }
        *count += 1;
        if *count > COMMANDS_PER_SECOND {
            // The connection holds back the rest.
            tokio::time::sleep_until(*since + Duration::from_secs(1)).await;
        }
        let line = String::from_utf8_lossy(payload).into_owned();
        let _ = self.inner.events.send(Event::Command { key: self.key, line });
        Ok(())
    }

    async fn output(&mut self, output: QueryOutput) -> Result<(), Closed> {
        let flags = self.session.as_ref().map_or(0, |s| s.flags);
        match output {
            QueryOutput::Console(text) => self.text(content::CONSOLE, &text).await,
            QueryOutput::RemoteAdmin { .. } if flags & flag::SUPPRESS_RA_RESPONSES != 0 => Ok(()),
            QueryOutput::RemoteAdmin { success, text } if flags & flag::RA_METADATA != 0 => {
                // RemoteAdminResponse: LogInConsole is always set and the display is empty.
                let mut data = vec![2 | u8::from(success)];
                data.extend((text.len() as u32).to_be_bytes());
                data.extend(text.as_bytes());
                self.send(content::RA_SERIALIZED, &data).await
            }
            QueryOutput::RemoteAdmin { success: true, text } => self.text(content::RA_PLAIN, &text).await,
            QueryOutput::RemoteAdmin { text, .. } => self.text(content::RA_UNSUCCESSFUL, &text).await,
            QueryOutput::Disconnect => {
                self.message("Closing connection...").await;
                Err(Closed)
            }
        }
    }

    async fn message(&mut self, text: &str) {
        let _ = self.text(content::QUERY, text).await;
    }
    async fn text(&mut self, kind: u8, text: &str) -> Result<(), Closed> {
        if text.trim().is_empty() {
            return Ok(());
        }
        self.send(kind, text.as_bytes()).await
    }

    async fn send(&mut self, kind: u8, payload: &[u8]) -> Result<(), Closed> {
        let Some(session) = &mut self.session else {
            // SendRaw builds a length prefix for clear text and then drops it.
            return self.write(payload).await;
        };
        let size = HEADER + payload.len() + TAG + NONCE;
        if size + 2 > session.max_packet {
            warn!("Query message to {} exceeds client's max size ({} > {}).", self.remote, size + 2, session.max_packet);
            return Ok(());
        }
        session.tx = session.tx.wrapping_add(1);
        let mut clear = session.tx.to_be_bytes().to_vec();
        clear.extend(unix_time().to_be_bytes());
        clear.push(kind);
        clear.extend(payload);
        let mut nonce = [0; NONCE];
        OsRng.fill_bytes(&mut nonce);
        let encrypted = self.inner.cipher.encrypt(&nonce.into(), clear.as_slice()).map_err(|_| Closed)?;
        let mut packet = (size as u16).to_be_bytes().to_vec();
        packet.extend(nonce);
        packet.extend(encrypted);
        self.write(&packet).await
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), Closed> {
        match tokio::time::timeout(WRITE_TIMEOUT, self.writer.write_all(data)).await {
            Ok(Ok(())) => Ok(()),
            // A partial packet leaves the stream unusable.
            _ => Err(Closed),
        }
    }
}

/// QueryHandshake.Deserialize of a client packet.
struct Handshake<'a> {
    max_packet: usize,
    timestamp: i64,
    challenge: &'a [u8],
    flags: u8,
    permissions: u64,
    kick_power: u8,
    username: Option<String>,
}
impl<'a> Handshake<'a> {
    fn read(data: &'a [u8]) -> Option<Self> {
        let (fixed, mut rest) = data.split_first_chunk::<HANDSHAKE_TO_SERVER>()?;
        let flags = fixed[34];
        let (mut permissions, mut kick_power, mut username) = (u64::MAX, u8::MAX, None);
        if flags & flag::RESTRICT_PERMISSIONS != 0 {
            let (bits, tail) = rest.split_first_chunk::<8>()?;
            permissions = u64::from_be_bytes(*bits);
            let (&power, tail) = tail.split_first()?;
            (kick_power, rest) = (power, tail);
        }
        if flags & flag::LOG_USERNAME != 0 {
            let name = String::from_utf8_lossy(rest).into_owned();
            // The constructor refuses a blank name.
            username = Some(name).filter(|n| !n.trim().is_empty());
            username.as_ref()?;
        }
        Some(Self {
            max_packet: u16::from_be_bytes([fixed[0], fixed[1]]).into(),
            timestamp: i64::from_be_bytes(fixed[2..10].try_into().ok()?),
            challenge: &data[10..34],
            flags,
            permissions,
            kick_power,
            username,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpStream;

    fn config(yaml: &str) -> GameConfig {
        let text = format!("query_administrator_password: correct horse\nquery_bind_ip1: 127.0.0.1\nquery_bind_ip2: ''\n{yaml}");
        GameConfig::from_yaml(&sl_config::YamlConfig::from_text(&text), &Default::default(), 0)
    }
    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    struct Client {
        stream: TcpStream,
        cipher: Cipher,
        challenge: Vec<u8>,
        tx: u32,
        rx: u32,
    }
    impl Client {
        async fn connect(port: u16, password: &str) -> Self {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let mut hello = [0; 38];
            stream.read_exact(&mut hello).await.unwrap();
            assert_eq!(hello[..4], [0, 36, 16, 0]);
            assert_eq!(hello[36..], 10000u16.to_be_bytes());
            Self { stream, cipher: Cipher::new(&Sha256::digest(password)), challenge: hello[12..36].to_vec(), tx: 0, rx: 0 }
        }
        async fn packet(&mut self, clear: &[u8]) {
            let nonce = [9; NONCE];
            let body = self.cipher.encrypt(&nonce.into(), clear).unwrap();
            let mut out = ((body.len() + NONCE) as u16).to_be_bytes().to_vec();
            out.extend(nonce);
            out.extend(body);
            self.stream.write_all(&out).await.unwrap();
        }
        async fn login(&mut self, flags: u8, extra: &[u8]) {
            let mut clear = u16::MAX.to_be_bytes().to_vec();
            clear.extend(unix_time().to_be_bytes());
            clear.extend(&self.challenge);
            clear.push(flags);
            clear.extend(extra);
            self.packet(&clear).await;
        }
        async fn command(&mut self, text: &str) {
            self.tx += 1;
            let mut clear = self.tx.to_be_bytes().to_vec();
            clear.extend(unix_time().to_be_bytes());
            clear.push(0);
            clear.extend(text.as_bytes());
            self.packet(&clear).await;
        }
        async fn receive(&mut self) -> (u8, Vec<u8>) {
            let length = self.stream.read_u16().await.unwrap();
            let mut data = vec![0; length.into()];
            self.stream.read_exact(&mut data).await.unwrap();
            let clear = self.cipher.decrypt(data[..NONCE].into(), &data[NONCE..]).unwrap();
            self.rx += 1;
            assert_eq!(clear[..4], self.rx.to_be_bytes());
            (clear[12], clear[13..].to_vec())
        }
        async fn text(&mut self) -> (u8, String) {
            let (kind, data) = self.receive().await;
            (kind, String::from_utf8(data).unwrap())
        }
        async fn rest(&mut self) -> String {
            let mut data = Vec::new();
            let _ = self.stream.read_to_end(&mut data).await;
            String::from_utf8_lossy(&data).into_owned()
        }
    }

    #[tokio::test]
    async fn an_authenticated_client_runs_commands_and_gets_the_replies() {
        let port = free_port();
        let mut server = QueryServer::start(&config("query_kick_power: 9"), port);
        let mut c = Client::connect(port, "correct horse").await;
        let Some(Event::Connected { key, id }) = server.events.recv().await else { panic!() };
        assert!(id.starts_with("Query (127.0.0.1:"));
        let mut extra = (LIVE_FEED | 1).to_be_bytes().to_vec();
        extra.push(200);
        extra.extend(b"panel");
        c.login(flag::SUBSCRIBE_CONSOLE | flag::SUBSCRIBE_LOGS | flag::RA_METADATA | flag::RESTRICT_PERMISSIONS | flag::LOG_USERNAME, &extra).await;
        assert_eq!(c.text().await, (content::QUERY, "Authentication successful!".into()));
        assert_eq!(c.text().await.1, "You don't have permissions to subscribe to server console output!");
        assert_eq!(c.text().await.1, "You have been subscribed to live server logs.");
        assert!(matches!(server.events.recv().await, Some(Event::Log(t)) if t.ends_with("has successfully authenticated.")));
        let Some(Event::Authenticated { id, rights, .. }) = server.events.recv().await else { panic!() };
        assert!(id.starts_with("panel (127.0.0.1:"));
        assert_eq!(rights, QueryRights { permissions: LIVE_FEED | 1, kick_power: 9, console: false, log: true });
        // Two commands in one segment and one split over several.
        c.command("/players").await;
        c.command("hello").await;
        for line in ["/players", "hello"] {
            assert_eq!(server.events.recv().await, Some(Event::Command { key, line: line.into() }));
        }
        server.send(key, QueryOutput::Console("line".into()));
        assert_eq!(c.text().await, (content::CONSOLE, "line".into()));
        server.send(key, QueryOutput::RemoteAdmin { success: true, text: "A#b".into() });
        assert_eq!(c.receive().await, (content::RA_SERIALIZED, b"\x03\0\0\0\x03A#b".to_vec()));
        server.send(key, QueryOutput::Disconnect);
        assert_eq!(c.text().await.1, "Closing connection...");
        assert_eq!(c.rest().await, "");
        assert_eq!(server.events.recv().await, Some(Event::Closed { key }));
    }

    #[tokio::test]
    async fn bad_passwords_challenges_and_replays_are_refused() {
        let port = free_port();
        let mut server = QueryServer::start(&config("query_clients_limit: 1"), port);
        let mut known = Client::connect(port, "correct horse").await;
        known.login(0, &[]).await;
        known.text().await;
        // The server is full, which arrives in clear text.
        let mut other = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut text = String::new();
        other.read_to_string(&mut text).await.unwrap();
        assert_eq!(text, "Query server is full.");
        drop(known);
        while !matches!(server.events.recv().await, Some(Event::Closed { .. })) {}
        let mut c = Client::connect(port, "wrong horse").await;
        c.login(0, &[]).await;
        assert_eq!(c.rest().await, "Decryption failed!");
        while !matches!(server.events.recv().await, Some(Event::Closed { .. })) {}
        let mut c = Client::connect(port, "correct horse").await;
        c.challenge[0] ^= 1;
        c.login(0, &[]).await;
        assert_eq!(c.rest().await, "Message failed validation - invalid auth challenge!");
        while !matches!(server.events.recv().await, Some(Event::Closed { .. })) {}
        let mut c = Client::connect(port, "correct horse").await;
        c.login(0, &[]).await;
        c.text().await;
        c.command("one").await;
        c.tx = 0;
        c.command("one").await;
        assert_eq!(c.text().await.1, "Message failed validation!");
        assert_eq!(c.rest().await, "");
        // Oversized and truncated packets close the connection.
        for bytes in [&[0xff, 0xff][..], &[0, 0], &[0, 3, 1, 2, 3]] {
            while !matches!(server.events.recv().await, Some(Event::Closed { .. })) {}
            let mut c = Client::connect(port, "correct horse").await;
            c.stream.write_all(bytes).await.unwrap();
            assert!(!c.rest().await.is_empty());
        }
        server.stop().await;
    }

    #[tokio::test]
    async fn nobody_keeps_the_owner_out() {
        let port = free_port();
        let mut server = QueryServer::start(&config("query_clients_limit: 2"), port);
        // Somebody holds all places without a word.
        let mut held = [TcpStream::connect(("127.0.0.1", port)).await.unwrap(), TcpStream::connect(("127.0.0.1", port)).await.unwrap()];
        let mut owner = Client::connect(port, "correct horse").await;
        let mut rest = Vec::new();
        held[0].read_to_end(&mut rest).await.unwrap();
        assert_eq!(rest.len(), 38, "the oldest one had to go");
        owner.login(0, &[]).await;
        assert_eq!(owner.text().await.1, "Authentication successful!");
        // Those who know the password stay.
        for _ in 0..3 {
            Client::connect(port, "wrong horse").await;
        }
        owner.command("/players").await;
        loop {
            if let Event::Command { line, .. } = server.events.recv().await.unwrap() {
                break assert_eq!(line, "/players");
            }
        }
        server.stop().await;
    }

    #[tokio::test]
    async fn whoever_guesses_passwords_is_ignored() {
        let mut strangers = Strangers::default();
        let [a, b, c] = ["2001:db8::1", "2001:db8::2", "192.0.2.1"].map(|a| a.parse::<IpAddr>().unwrap());
        for i in 0..STRIKES {
            assert_eq!(strangers.welcome(if i % 2 == 0 { a } else { b }), Ok(()));
        }
        assert_eq!(strangers.welcome(a), Err(true));
        assert_eq!(strangers.welcome(b), Err(false));
        assert_eq!(strangers.welcome(c), Ok(()));
        assert_eq!(strangers.welcome("::ffff:192.0.2.1".parse().unwrap()), Ok(()));
        assert_eq!(strangers.0[&c].0, 2);
        strangers.forgive(b);
        assert_eq!(strangers.welcome(a), Ok(()));
        for i in 0..10_000u32 {
            let _ = strangers.welcome(IpAddr::V4(i.into()));
        }
        assert!(strangers.0.len() <= 4096);
    }

    #[tokio::test]
    async fn bad_configurations_do_not_listen() {
        for yaml in ["query_administrator_password: short", "query_port_shift: -70000", "query_rx_buffer_size: 100", "query_bind_ip1: nope"] {
            assert!(QueryServer::start(&GameConfig::from_yaml(&sl_config::YamlConfig::from_text(&format!("query_bind_ip2: ''\n{yaml}\n{}",
                if yaml.contains("password") { "" } else { "query_administrator_password: correct horse" })), &Default::default(), 0), free_port()).inner.is_none(), "{yaml}");
        }
    }
}
