//! Records the way of many simulated clients through the map, for the rounds of `tools/rounds`:
//! `PATHS=/tmp/paths.bin PLAYERS=250 SECONDS=130 cargo test -p sl-game --release record_paths -- --ignored --nocapture`.
//!
//! Every client moves with the game's own motor and collisions, like a real one, so the positions it reports are
//! ones a client can reach. File: players and frames as u32, then for every player its role (i8) and for every
//! frame of 1/60 s the waypoint (u8), the position relative to it (three i16), the look (u16) and the state (u8, 128 for a jump).
use super::{motor::Motor, Role, SpawnPoint};
use crate::{test_support::Lobby, unity_random::UnityRandom, Game};

const ROLES: [Role; 10] = [
    Role::ClassD, Role::Scientist, Role::FacilityGuard, Role::ClassD, Role::NtfSergeant,
    Role::ChaosRifleman, Role::Scp049, Role::ClassD, Role::Scp939, Role::Scientist,
];

#[tokio::test]
#[ignore = "writes a file for tools/rounds"]
async fn record_paths() {
    let number = |name: &str, other: usize| std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(other);
    let (players, seconds) = (number("PLAYERS", 100), number("SECONDS", 130));
    let config = sl_config::GameConfig { map_seed: 1, ..Default::default() };
    let mut l = Lobby::new(0, config).await;
    l.world.spawn_host(&mut l.server);
    l.world.console_command(&mut l.server, "forcestart");
    for _ in 0..120 {
        l.server.begin_frame();
        l.world.update(&mut l.server, 1. / 60.);
    }
    let reply = l.world.console_command(&mut l.server, "/open **");
    eprintln!("{reply:?}");
    for _ in 0..300 {
        l.server.begin_frame();
        l.world.update(&mut l.server, 1. / 60.);
    }
    let frames = seconds * 60;
    let mut out = Vec::new();
    out.extend((players as u32).to_le_bytes());
    out.extend((frames as u32).to_le_bytes());
    let mut walked = 0.;
    for player in 0..players {
        let role = ROLES[player % ROLES.len()];
        let mut way = Vec::new();
        for attempt in 0..200 {
            let mut rng = UnityRandom::seed((player * 1000 + attempt) as i32);
            if let Some((found, distance)) = wander(&mut l, role, frames, &mut rng) {
                way = found;
                walked += distance;
                break;
            }
        }
        assert!(!way.is_empty(), "player {player} always falls");
        out.push(role as i8 as u8);
        out.extend(way);
    }
    eprintln!("{players} players, {frames} frames, {:.2} m/s on average", walked / players as f32 / seconds as f32);
    std::fs::write(std::env::var("PATHS").unwrap(), out).unwrap();
}

/// The way of a client that walks around at random, or None if it falls into something.
fn wander(l: &mut Lobby, role: Role, frames: usize, rng: &mut UnityRandom) -> Option<(Vec<u8>, f32)> {
    const DT: f32 = 1. / 60.;
    let layout = &mut l.world.layout;
    let (mut pos, point) = layout.spawn_with(role, rng)?;
    let layout = &*layout;
    let mut motor = Motor::new(crate::layout::settings(role)?, role, point);
    let mut out = Vec::with_capacity(frames * 10);
    let (mut heading, mut until, mut look, mut state) = (rng.float(0., 360.), 0, 0., 2u8);
    let (mut stuck, mut distance, mut falling) = (0, 0., 0);
    for frame in 0..frames {
        // The first second is for landing.
        let still = frame < 60 || state == 9;
        if frame >= until {
            heading += rng.float(-70., 70.);
            until = frame + rng.int(40, 240) as usize;
            state = match rng.int(0, 10) {
                0 => 9,
                1..=3 => 3,
                _ => 2,
            };
        }
        heading += rng.float(-1.5, 1.5);
        look += (heading - look) * 0.1;
        let (sin, cos) = heading.to_radians().sin_cos();
        let ahead = if still { 0. } else { 0.4 };
        let jump = !still && motor.grounded && rng.int(0, 400) == 0;
        motor.state = if state == 3 { 3 } else { 2 };
        motor.jump = jump;
        motor.has_report = false;
        let target = [pos[0] + sin * ahead, pos[1], pos[2] + cos * ahead];
        let goal = layout.relative(target, 0.)?;
        motor.reported = SpawnPoint { waypoint: goal.waypoint, relative: goal.relative, ..motor.reported };
        let before = pos;
        motor.advance(layout, &mut pos, DT, 0);
        let moved = (pos[0] - before[0]).hypot(pos[2] - before[2]);
        distance += moved;
        stuck = if !still && moved < 0.02 { stuck + 1 } else { 0 };
        if stuck > 8 {
            heading += rng.float(90., 270.);
            stuck = 0;
        }
        falling = if motor.grounded { 0 } else { falling + 1 };
        if falling > 75 || !pos.iter().all(|v| v.is_finite()) {
            return None;
        }
        let here = layout.relative(pos, look)?;
        out.push(here.waypoint);
        for v in here.relative {
            out.extend(((v * 256.) as i16).to_le_bytes());
        }
        out.extend(here.horizontal().to_le_bytes());
        out.push(motor.state | if jump { 128 } else { 0 });
    }
    // Someone who hardly gets anywhere is stuck behind something.
    (distance > frames as f32 * DT * 1.2).then_some((out, distance))
}
