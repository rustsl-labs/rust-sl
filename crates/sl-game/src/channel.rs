//! EncryptedChannelManager packets and command rate limits.
use crate::wire::ENVELOPE;
use aes_gcm::{
    aead::{consts::U32, Aead, KeyInit},
    aes::Aes256,
    AesGcm,
};
use rand::{rngs::OsRng, RngCore};
use sl_core::{ConnId, Server, RELIABLE};
use sl_mirror::{message_id, NetworkReader, NetworkWriter, Result};
type Cipher = AesGcm<Aes256, U32>;

#[derive(Default)]
struct Window(std::collections::VecDeque<f64>);
impl Window {
    fn register(&mut self, now: f64, limit: usize, span: f64) -> bool {
        while self.0.front().is_some_and(|&time| now - time >= span) {
            self.0.pop_front();
        }
        if self.0.len() < limit {
            self.0.push_back(now);
        }
        self.0.len() < limit
    }
}

#[derive(Default)]
pub struct Channel {
    pub key: Option<[u8; 32]>,
    tx: u32,
    rx: u32,
    window_start: f64,
    commands: u32,
    received: Window,
    denied: Window,
}
pub struct Envelope {
    level: u8,
    data: Option<Vec<u8>>,
}
impl Envelope {
    pub fn read(r: &mut NetworkReader<'_>) -> Result<Self> {
        Ok(Self {
            level: r.read_u8()?,
            data: r.read_array::<u8>()?,
        })
    }
}
#[derive(Debug, PartialEq)]
pub enum Message {
    Console(String),
    AdminChat(String),
    RemoteAdmin(String),
}

impl Channel {
    fn packet(&mut self, kind: u8, data: &[u8]) -> NetworkWriter {
        self.tx = self.tx.wrapping_add(1);
        let mut body = vec![kind];
        body.extend(self.tx.to_be_bytes());
        body.extend(data);
        if let Some(key) = self.key {
            let mut nonce = [0; 32];
            OsRng.fill_bytes(&mut nonce);
            let encrypted = Cipher::new(&key.into())
                .encrypt(&nonce.into(), body.as_slice())
                .expect("bounded console reply");
            body = nonce.to_vec();
            body.extend(encrypted);
        }
        let mut w = NetworkWriter::new();
        w.write_u16(const { message_id(ENVELOPE) });
        w.write_bool(self.key.is_some());
        w.write_array(Some(&body)).unwrap();
        w
    }
    pub fn console(&mut self, srv: &mut Server, c: ConnId, text: &str) {
        srv.send_bytes(c, self.packet(1, text.as_bytes()).as_slice(), RELIABLE);
    }
    pub fn admin_chat(&mut self, srv: &mut Server, c: ConnId, text: &str) {
        if self.key.is_some() {
            srv.send_bytes(c, self.packet(2, text.as_bytes()).as_slice(), RELIABLE);
        }
    }
    pub fn reply(&mut self, srv: &mut Server, c: ConnId, success: bool, text: &str) {
        self.ra_response(srv, c, success, true, text, "");
    }
    /// RemoteAdminResponse has a UTF-8 byte count followed by an optional display override.
    pub fn ra_response(
        &mut self,
        srv: &mut Server,
        c: ConnId,
        success: bool,
        log: bool,
        text: &str,
        display: &str,
    ) {
        if self.key.is_some() {
            let mut data = Vec::with_capacity(5 + text.len() + display.len());
            data.push((u8::from(log) << 1) | u8::from(success));
            data.extend((text.len() as u32).to_be_bytes());
            data.extend(text.as_bytes());
            data.extend(display.as_bytes());
            srv.send_bytes(c, self.packet(0, &data).as_slice(), RELIABLE);
        }
    }
    pub fn receive(
        &mut self,
        packet: Envelope,
        now: f64,
        remote_admin: bool,
    ) -> Result<Option<Message>> {
        if !self.received.register(now, 10, 0.5) {
            return Err(sl_mirror::Error::Invalid("encrypted message rate limit"));
        }
        let result = self.unpack(packet, remote_admin)?;
        if result.is_none() && !self.denied.register(now, 3, 30.) {
            return Err(sl_mirror::Error::Invalid(
                "invalid encrypted message rate limit",
            ));
        }
        Ok(result)
    }
    fn unpack(&mut self, packet: Envelope, remote_admin: bool) -> Result<Option<Message>> {
        let Envelope { level, data } = packet;
        let Some(mut data) = data else {
            return Ok(None);
        };
        let limit = if remote_admin { 10_000 } else { 1024 };
        if data.len() > limit {
            return Ok(None);
        }
        if level == 1 {
            let Some(key) = self.key else { return Ok(None) };
            let Some((nonce, ciphertext)) = data.split_at_checked(32) else {
                return Ok(None);
            };
            let Ok(clear) = Cipher::new(&key.into()).decrypt(nonce.into(), ciphertext) else {
                return Ok(None);
            };
            data = clear;
        } else if level != 0 {
            return Ok(None);
        }
        if data.len() < 5 {
            return Ok(None);
        }
        if level == 1 {
            let counter = u32::from_be_bytes(data[1..5].try_into().unwrap());
            if self.rx == u32::MAX {
                self.rx = 0;
            }
            if counter <= self.rx {
                return Ok(None);
            }
            self.rx = counter;
        }
        let text = String::from_utf8_lossy(&data[5..]).into_owned();
        Ok(match (data[0], level) {
            (1, _) => Some(Message::Console(text)),
            (2, 1) => Some(Message::AdminChat(text)),
            (0, 1) => Some(Message::RemoteAdmin(text)),
            _ => None,
        })
    }
    pub fn can_execute(&mut self, now: f64, cfg: &sl_config::GameConfig) -> bool {
        if now - self.window_start > cfg.ratelimit_commands_window as f64 {
            self.commands = 0;
            self.window_start = now;
        }
        if self.commands >= cfg.ratelimit_commands_threshold {
            return false;
        }
        self.commands += 1;
        true
    }
}

#[test]
fn encrypted_console_rejects_replay() {
    let mut channel = Channel {
        key: Some([7; 32]),
        ..Default::default()
    };
    let w = channel.packet(1, b"green#Hi");
    let decode = || Envelope::read(&mut NetworkReader::new(&w.as_slice()[2..])).unwrap();
    assert_eq!(
        channel.receive(decode(), 0., false).unwrap(),
        Some(Message::Console("green#Hi".into()))
    );
    assert_eq!(channel.receive(decode(), 0., false).unwrap(), None);
}

#[test]
fn admin_chat_requires_authenticated_envelope() {
    let mut channel = Channel::default();
    for encrypted in [false, true] {
        channel.key = encrypted.then_some([7; 32]);
        let w = channel.packet(2, b"hello");
        let envelope = Envelope::read(&mut NetworkReader::new(&w.as_slice()[2..])).unwrap();
        assert_eq!(
            channel.receive(envelope, 0., false).unwrap(),
            encrypted.then(|| Message::AdminChat("hello".into()))
        );
    }
}

#[test]
fn envelope_limits_include_encryption_overhead() {
    let mut channel = Channel {
        key: Some([5; 32]),
        ..Default::default()
    };
    for (admin, limit) in [(false, 1024), (true, 10_000)] {
        for extra in 0..=1 {
            let w = channel.packet(1, &vec![b'a'; limit - 32 - 16 - 5 + extra]);
            let envelope = Envelope::read(&mut NetworkReader::new(&w.as_slice()[2..])).unwrap();
            assert_eq!(
                channel.receive(envelope, 0., admin).unwrap().is_some(),
                extra == 0
            );
        }
    }
}
