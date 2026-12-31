//! Runs of whole rounds that are the same every time, to compare two versions of the server byte by byte.
//!
//! `TRACE=<file>` gets a line for every frame: what every client was sent and where every object is, as hashes.
//! `DETAIL=<from>-<to>` adds the messages of these frames themselves.
mod garbage;

use crate::{test_support::Lobby, Game};
use rand::{Rng, SeedableRng};
use sl_mirror::{message_id, rpc::function_hash, NetworkReader};
use std::io::Write;

pub(crate) fn setting<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(default)
}

/// Everything random comes from `seed` from now on.
pub(crate) fn seed(seed: u64) {
    let stream = std::sync::Mutex::new(crate::unity_random::UnityRandom::seed(seed as i32));
    crate::unity_random::ROUND_STREAM.set(Some(Box::leak(Box::new(stream))));
    crate::chance::SEEDED.set(Some(rand::rngs::StdRng::seed_from_u64(seed)));
}

pub(crate) struct Trace {
    out: std::io::BufWriter<std::fs::File>,
    detail: (u64, u64),
    frame: u64,
    time: f64,
    pub bytes: u64,
}
fn hash(mut h: u64, bytes: &[u8]) -> u64 {
    for chunk in bytes.chunks(8) {
        let mut word = [0; 8];
        word[..chunk.len()].copy_from_slice(chunk);
        h = (h ^ u64::from_le_bytes(word) ^ chunk.len() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29);
    }
    h
}
impl Trace {
    pub fn new(name: &str) -> Self {
        let path = std::env::var("TRACE").unwrap_or_else(|_| format!("/tmp/{name}.trace"));
        let detail = std::env::var("DETAIL").ok().and_then(|d| d.split_once('-').map(|(a, b)| (a.parse().unwrap(), b.parse().unwrap())));
        Self {
            out: std::io::BufWriter::new(std::fs::File::create(path).unwrap()),
            detail: detail.unwrap_or((1, 0)),
            frame: 0,
            time: 0.,
            bytes: 0,
        }
    }
    /// Starts a frame `dt` seconds after the last one.
    pub fn begin(&mut self, server: &mut sl_core::Server, dt: f32) {
        self.frame += 1;
        self.time += f64::from(dt);
        server.virtual_time = Some(self.time);
        server.tap.get_or_insert_with(Vec::new);
        server.begin_frame();
    }
    pub fn end(&mut self, server: &mut sl_core::Server) {
        let show = (self.detail.0..=self.detail.1).contains(&self.frame);
        let (mut sent, mut size, mut count) = (7, 0, 0);
        for (conn, channel, batch) in server.tap.as_mut().unwrap().drain(..) {
            sent = hash(sent, &conn.to_le_bytes());
            sent = hash(sent, &[channel]);
            sent = hash(sent, &batch);
            size += batch.len();
            count += 1;
            if show {
                writeln!(self.out, "  conn {conn} channel {channel} time {:?}", f64::from_le_bytes(batch[..8].try_into().unwrap())).unwrap();
                let mut r = sl_mirror::Unbatcher::new();
                r.add_batch(&batch).unwrap();
                while let Some((m, _)) = r.get_next_message().unwrap() {
                    writeln!(self.out, "    {} {:02x?}", u16::from_le_bytes([m[0], m[1]]), &m[2..]).unwrap();
                }
            }
        }
        self.bytes += size as u64;
        let mut places = 7;
        for (id, identity) in server.spawned().iter() {
            places = hash(places, &id.to_le_bytes());
            for v in identity.position.iter().chain(&identity.rotation) {
                places = hash(places, &v.to_bits().to_le_bytes());
            }
            if show {
                writeln!(self.out, "  at {id} {:?} {:?}", identity.position, identity.rotation).unwrap();
            }
        }
        writeln!(self.out, "{} {count} {size} {sent:016x} {places:016x}", self.frame).unwrap();
        if show {
            self.out.flush().unwrap();
        }
    }
}

/// A round with clients that walk recorded paths and act, and with dummies that fight as in tools/bench.
/// `PATHS` comes from record.rs, `SCRIPT` holds a console command after its frame on every line.
#[tokio::test]
#[ignore = "needs recorded paths"]
async fn golden_round() {
    let (count, frames, number) = (setting("CLIENTS", 40), setting("FRAMES", 3000), setting("SEED", 1));
    seed(number);
    let paths = std::fs::read(std::env::var("PATHS").unwrap()).unwrap();
    let recorded = u32::from_le_bytes(paths[4..8].try_into().unwrap()) as usize;
    let script = std::env::var("SCRIPT").ok().map(|p| std::fs::read_to_string(p).unwrap()).unwrap_or_default();
    let mut script = script.lines().filter_map(|l| l.split_once(' ')).map(|(f, c)| (f.parse::<u64>().unwrap(), c)).peekable();
    let config = sl_config::GameConfig {
        max_players: 220,
        map_seed: 1,
        server_tickrate: 60,
        spawn_protect_enabled: false,
        dms_enabled: false,
        ..Default::default()
    };
    let mut l = Lobby::new(count, config).await;
    l.world.spawn_host(&mut l.server);
    for id in l.players.clone() {
        let conn = l.conn(id);
        l.server.connection_mut(conn).unwrap().is_ready = true;
    }
    // The clients have the whole scene, like after joining.
    l.server.tap = Some(Vec::new());
    let mut rng = rand::rngs::StdRng::seed_from_u64(number ^ 0xC11E);
    let mut trace = Trace::new("golden_round");
    if setting("PREPARE", 0) > 0 {
        crate::prepare();
    }
    let fpc = message_id("PlayerRoles.FirstPersonControl.NetworkMessages.FpcFromClientMessage");
    let noclip = message_id("PlayerRoles.FirstPersonControl.NetworkMessages.FpcNoclipToggleMessage");
    let voice = message_id(crate::voice::MESSAGE);
    let interact = function_hash("System.Void Interactables.InteractionCoordinator::CmdServerInteract(Mirror.NetworkIdentity,System.Byte)");
    let select = function_hash("System.Void InventorySystem.Inventory::CmdSelectItem(System.UInt16)");
    let drop_item = function_hash("System.Void InventorySystem.Inventory::CmdDropItem(System.UInt16,System.Boolean)");
    let (place, go) = (setting("PLACE", 420), setting("GO", 660));
    let mut spent = [Vec::new(), Vec::new(), Vec::new()];
    // Where every player is after every frame, for versions that differ in the last digits.
    let mut places = std::env::var("PLACES").ok().map(|p| std::io::BufWriter::new(std::fs::File::create(p).unwrap()));
    for frame in 1..=frames as u64 {
        let started = std::time::Instant::now();
        trace.begin(&mut l.server, 1. / 60.);
        while let Some((_, command)) = script.next_if(|s| s.0 <= frame) {
            l.world.console_command(&mut l.server, command);
        }
        for (i, id) in l.players.clone().into_iter().enumerate() {
            let Some(conn) = l.world.sessions.get(&id).map(|s| s.conn) else { continue };
            let receive = |l: &mut Lobby, message: u16, body: &[u8]| {
                l.world.on_message(&mut l.server, conn, message, &mut NetworkReader::new(body)).unwrap();
            };
            if frame == place || frame == place + 120 {
                receive(&mut l, noclip, &[]);
            }
            if frame >= place {
                let at = (frame.saturating_sub(go) as usize).min(recorded - 1);
                let p = &paths[8 + i * (1 + recorded * 10) + 1 + at * 10..][..10];
                let mut body = vec![(p[9] & 31) | 96 | (p[9] & 128)];
                body.extend_from_slice(&p[..9]);
                body.extend_from_slice(&(32768u16.wrapping_add((frame as u16 * 7) & 1023)).to_le_bytes());
                receive(&mut l, fpc, &body);
            }
            if frame < go {
                continue;
            }
            // Two in ten speak at a time, with fifty packets a second.
            if (frame / 180 + i as u64).is_multiple_of(5) && !frame.is_multiple_of(6) {
                let mut body = Vec::new();
                let mut hub = id;
                while hub >= 255 {
                    body.push(255);
                    hub -= 255;
                }
                body.push(hub as u8);
                body.push(1);
                body.extend_from_slice(&60u16.to_le_bytes());
                body.extend((0..60).map(|_| rng.gen::<u8>()));
                receive(&mut l, voice, &body);
            }
            if rng.gen_ratio(1, 90) {
                // Something to interact with that is close.
                let at = l.server.identity(id).unwrap().position;
                let near = l.server.spawned().iter().filter(|(_, o)| (0..3).map(|k| (o.position[k] - at[k]).powi(2)).sum::<f32>() < 9.);
                let near: Vec<u32> = near.map(|(id, _)| *id).filter(|n| *n != id).collect();
                if !near.is_empty() {
                    let mut body = near[rng.gen_range(0..near.len())].to_le_bytes().to_vec();
                    body.push(rng.gen_range(0..6));
                    l.world.on_command(&mut l.server, conn, id, 18, interact, &body);
                }
            }
            if rng.gen_ratio(1, 200) {
                let items: Vec<u16> = l.world.inventory(id).map(|v| v.items.iter().map(|i| i.0).collect()).unwrap_or_default();
                if !items.is_empty() {
                    let serial = items[rng.gen_range(0..items.len())];
                    l.world.on_command(&mut l.server, conn, id, 19, select, &serial.to_le_bytes());
                    if rng.gen_ratio(1, 4) {
                        let mut body = serial.to_le_bytes().to_vec();
                        body.push(rng.gen_range(0..2));
                        l.world.on_command(&mut l.server, conn, id, 19, drop_item, &body);
                    }
                }
            }
        }
        let received = std::time::Instant::now();
        l.world.update(&mut l.server, 1. / 60.);
        let updated = std::time::Instant::now();
        l.server.late_update(&mut l.world);
        let sent = std::time::Instant::now();
        trace.end(&mut l.server);
        if let Some(places) = &mut places {
            for id in &l.players {
                let position = l.server.identity(*id).map_or([f32::NAN; 3], |i| i.position);
                places.write_all(&position.map(f32::to_le_bytes).concat()).unwrap();
            }
        }
        if setting("STATS", 0) > 0 && frame % setting("STATS", 1) == 0 {
            let bodies = &l.world.inventory.pickups.bodies;
            let awake = bodies.values().filter(|b| !b.sleeping && !b.frozen && !b.kinematic).count();
            let recent = &spent[1][spent[1].len().saturating_sub(setting("STATS", 1))..];
            let mean = recent.iter().sum::<std::time::Duration>() / recent.len().max(1) as u32;
            eprintln!("frame {frame}: update {mean:.2?}, {} items, {awake} awake, {} objects", bodies.len(), l.server.spawned().len());
        }
        if setting("SLOW", 0) > 0 && updated - received > std::time::Duration::from_micros(setting("SLOW", 0)) {
            // Instants are on the clock of `perf record -k CLOCK_MONOTONIC`.
            eprintln!("frame {frame}: update {:.2?} from {received:?} to {updated:?}", updated - received);
        }
        for (all, time) in spent.iter_mut().zip([received - started, updated - received, sent - updated]) {
            all.push(time);
        }
    }
    eprintln!("{} bytes sent to {count} clients", trace.bytes);
    for (name, mut all) in ["receive", "update", "send"].into_iter().zip(spent) {
        all.drain(..(go as usize).min(all.len() / 2));
        let mean = all.iter().sum::<std::time::Duration>() / all.len() as u32;
        all.sort_unstable();
        let at = |share: f32| all[((all.len() - 1) as f32 * share) as usize];
        eprintln!("{name}: mean {mean:.2?}, median {:.2?}, p99 {:.2?}, worst {:.2?}", at(0.5), at(0.99), at(1.));
    }
}

/// How long it takes to prepare everything a round can need: cargo test … preparing --ignored --nocapture.
#[test]
#[ignore]
fn preparing() {
    let mut last = std::time::Instant::now();
    let mut done = |what| {
        eprintln!("{what}: {:.1?}", last.elapsed());
        last = std::time::Instant::now();
    };
    crate::movement::prepare();
    done("movement");
    crate::inventory::prepare();
    done("inventory");
    crate::layout::rigs::prepare();
    done("rigs");
    crate::death::prepare();
    done("death");
    crate::toys::prepare();
    done("toys");
    crate::layout::geometry::prepare();
    done("geometry");
}
