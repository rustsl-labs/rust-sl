//! Encoded client Update samples and actual Mirror output from a live World.
use super::{tests::outgoing, *};
use crate::Game;
use rapier3d::prelude::ColliderBuilder;
use sl_netlib::{NetConfig, NetManager};

/// The FpcFromClientMessage body of a client standing at `point`.
pub(crate) fn client_message(point: SpawnPoint, state: u8, jump: bool) -> Vec<u8> {
    let mut w = NetworkWriter::new();
    let relative = point.relative.map(|v| (v * 256.) as i16);
    let sample = Sample { waypoint: point.waypoint, relative, look: [point.horizontal(), 32768] };
    // The client always writes both fields relative to a default sample.
    sample.write(&mut w, ([0; 8], 0), Sample::default(), state, jump);
    w.into_vec()
}

struct Replay {
    world: World,
    server: Server,
    player: u32,
    start: [f32; 3],
}

impl Replay {
    async fn new() -> Self {
        let (net, _events) = NetManager::start(NetConfig {
            port: 0,
            bind_v4: std::net::Ipv4Addr::LOCALHOST,
            bind_v6: None,
            ..Default::default()
        })
        .await
        .unwrap();
        let mut server = Server::new(net, Default::default());
        let mut world = World::new(
            sl_config::GameConfig {
                online_mode: false,
                ..Default::default()
            },
            Default::default(),
            Default::default(),
        );
        world.layout = crate::layout::Layout::generate(1);
        server.on_transport_connected(0, "127.0.0.1:2222".parse().unwrap(), &mut world);
        world.on_add_player(&mut server, 1);
        let player = server.connection(1).unwrap().identity.unwrap();
        let start = world.layout.absolute(32, [0.; 3]).unwrap();
        let [x, y, z] = start;
        let scene = &mut world.layout.scene;
        // A server-only wall deliberately disagrees with the simulated client path.
        for (center, half) in [
            ([x, y - 1.46, z], [50., 0.5, 50.]),
            ([x + 1., y, z], [0.1, 3., 2.]),
        ] {
            scene.colliders.insert(
                ColliderBuilder::cuboid(half[0], half[1], half[2])
                    .translation(center.into())
                    .user_data(2),
            );
        }
        scene.queries.update(&scene.colliders);
        Self {
            world,
            server,
            player,
            start,
        }
    }
    fn spawn(&mut self, role: Role, height: f32) {
        self.spawn_at(role, [0., height, 0.]);
    }
    fn spawn_at(&mut self, role: Role, relative: [f32; 3]) {
        self.world.server_set_role(
            &mut self.server,
            self.player,
            PlayerRoleManager {
                role,
                point: SpawnPoint {
                    waypoint: 32,
                    relative,
                    yaw: 0.,
                },
                ..Default::default()
            },
        );
    }
    fn tick(&mut self, dt: f32, relative: [f32; 3], state: u8, jump: bool) -> Vec<Vec<u8>> {
        self.send(relative, state, jump);
        self.world.update_movement(&mut self.server, dt);
        outgoing(&mut self.server, 1, OVERRIDE)
    }
    fn send(&mut self, relative: [f32; 3], state: u8, jump: bool) {
        let mut sample = NetworkWriter::new();
        Sample {
            waypoint: 32,
            relative: relative.map(|x| (x * 256.) as i16),
            look: [0, 32768],
        }
        .write(&mut sample, ([0; 8], 0), Sample::default(), state, jump);
        let input =
            message_id("PlayerRoles.FirstPersonControl.NetworkMessages.FpcFromClientMessage");
        self.world
            .on_message(
                &mut self.server,
                1,
                input,
                &mut NetworkReader::new(sample.as_slice()),
            )
            .unwrap();
    }
    fn pos(&self) -> [f32; 3] {
        let p = self.server.identity(self.player).unwrap().position;
        std::array::from_fn(|i| p[i] - self.start[i])
    }
}
impl Drop for Replay {
    fn drop(&mut self) {
        self.server.net().stop();
    }
}

#[tokio::test]
async fn ordinary_traces_keep_swept_pose_without_false_overrides() {
    let mut r = Replay::new().await;
    let speeds = crate::layout::settings(Role::ClassD).unwrap().speeds;
    // HczServers lower stair flight, sharedassets2 root 401866. Its inclined
    // box is centred at (-1.437, -3.435, -5.602), rotated -37.7 degrees.
    // Compute an independent path along the tread plane, offset by the
    // controller's lower sphere, without sampling the server motor.
    let stairs = |s: f32| {
        let (sin, cos) = 37.7_f32.to_radians().sin_cos();
        let offset = 0.295 / 2. + 0.36 + 0.06;
        [
            -1.437 + sin * offset - s * cos,
            -3.435 + cos * offset + 0.54 + s * sin,
            -5.602,
        ]
    };
    for path in ["jump", "fall", "sprint", "upstairs", "downstairs"] {
        if path == "upstairs" {
            r.world.layout.scene = crate::layout::geometry::Scene::room(401866, r.start);
        }
        let sample = |t: f32| match path {
            "upstairs" => stairs(-1.4 + (speeds[2] * t).min(3.5)),
            "downstairs" => stairs(2.1 - (speeds[2] * t).min(3.5)),
            "jump" => [
                0.,
                (speeds[4] * t - 9.8 * t * t).max(0.),
                speeds[2] * t.min(1.5),
            ],
            "fall" => [0., (4. - 9.8 * t * t).max(0.), 0.],
            _ => [0., 0., speeds[3] * t.min(5.5)],
        };
        let duration = if path == "sprint" { 6 } else { 2 };
        for (fps, hz) in [(30, 60), (60, 20), (120, 30)] {
            r.spawn_at(Role::ClassD, sample(0.));
            // FirstPersonMovementModule sends every client Update. Vary latency
            // by frame so some updates arrive out of order, or in the same tick.
            let mut packets: Vec<_> = (1..=fps * duration)
                .map(|frame| {
                    let t = frame as f32 / fps as f32;
                    let latency = [0.023, 0.031, 0.064, 0.017, 0.027][frame % 5];
                    (t + latency, frame, sample(t))
                })
                .collect();
            packets.sort_by(|a, b| a.0.total_cmp(&b.0));
            assert!(packets.windows(2).any(|p| p[0].1 > p[1].1));
            let mut arrivals = packets.into_iter().peekable();
            let dt = 1. / hz as f32;
            for tick in 1..=hz * (duration + 1) {
                while arrivals.peek().is_some_and(|p| p.0 <= tick as f32 * dt) {
                    let (_, frame, pos) = arrivals.next().unwrap();
                    r.send(
                        pos,
                        if path == "sprint" { 3 } else { 2 },
                        path == "jump" && frame == 1,
                    );
                }
                r.world.update_movement(&mut r.server, dt);
                assert!(
                    outgoing(&mut r.server, 1, OVERRIDE).is_empty(),
                    "{path} {fps}/{hz} tick {tick} {:?}",
                    r.pos()
                );
            }
            let end = sample(duration as f32);
            assert!(
                r.pos().iter().zip(end).all(|(a, b)| (a - b).abs() < 0.08),
                "{path} {fps}/{hz} {:?} vs {end:?}",
                r.pos()
            );
            assert!(r.world.movement.motors[&r.player].grounded);
        }
    }
}

#[tokio::test]
async fn implausible_reports_send_the_resolved_pose() {
    let mut r = Replay::new().await;
    let dt = 1. / 60.;
    // DesiredMove only rejects a gap of a second of movement, or a height the
    // vertical speed (-10 on the ground) cannot explain once the player also
    // moves sideways.
    for path in ["speed", "drop", "rise"] {
        r.spawn(Role::ClassD, 0.);
        for _ in 0..90 {
            assert!(r.tick(dt, [0.; 3], 2, false).is_empty());
        }
        let mut corrected = false;
        for frame in 1..=120 {
            let t = frame as f32 * dt;
            let p = match path {
                "speed" => [16. * t, 0., 0.],
                "drop" => [0.1, -11., 0.],
                _ => [0.1, 11., 0.],
            };
            let packets = r.tick(dt, p, 2, false);
            if packets.is_empty() {
                continue;
            }
            let mut expected = NetworkWriter::new();
            expected.write_u16(message_id(OVERRIDE));
            r.world
                .layout
                .relative(r.server.identity(r.player).unwrap().position, 0.)
                .unwrap()
                .write_position(&mut expected);
            assert_eq!(packets, [expected.into_vec()]);
            corrected = true;
            break;
        }
        assert!(corrected, "{path}");
    }
}

#[tokio::test]
async fn live_effects_charge_and_shared_damage() {
    let mut r = Replay::new().await;
    r.spawn(Role::ClassD, 0.);
    let id = r.player;
    r.world
        .set_movement_effect(id, MovementEffect::MovementBoost, 20);
    r.world
        .set_movement_effect(id, MovementEffect::Lightweight, 50);
    r.world.set_inventory_sprint_lock(id, true);
    assert!(r.tick(0.02, [0., 0.14, 0.], 3, true).is_empty());
    let motor = &r.world.movement.motors[&id];
    assert_eq!(motor.state, 2);
    assert!((motor.speed() - 4.68).abs() < 0.01);
    assert!(r.pos()[1] > 0.13);
    r.world
        .set_movement_effect(id, MovementEffect::MovementBoost, 0);
    r.world
        .set_movement_effect(id, MovementEffect::Lightweight, 0);
    r.spawn(Role::Scp096, 0.075);
    let command = |r: &mut Replay, index| {
        let msg = message_id("PlayerRoles.Subroutines.SubroutineMessage");
        r.world
            .on_message(
                &mut r.server,
                1,
                msg,
                &mut NetworkReader::new(&[index, 1, Role::Scp096 as u8, 0]),
            )
            .unwrap();
    };
    command(&mut r, 5);
    assert_eq!(
        r.world.movement.motors[&id].effects.scp096,
        Scp096State::Calm
    );
    r.world.enable_rage_input(&mut r.server, id);
    command(&mut r, 8);
    for _ in 0..123 {
        r.world.update_movement(&mut r.server, 0.05);
    }
    assert_eq!(
        r.world.movement.motors[&id].effects.scp096,
        Scp096State::Enraged
    );
    command(&mut r, 5);
    let before = r.pos();
    r.tick(0.02, [-0.2, 0.075, 0.], 2, false);
    let after = r.pos();
    assert!((after[2] - before[2]).abs() < 0.005);
    assert!((after[0] + 51. / 256.).abs() < 0.005);
    r.spawn(Role::ClassD, 0.);
    use crate::damage::{translations, DamageHandler};
    let handler = DamageHandler::universal(20., translations::UNKNOWN);
    assert!(r.world.deal_damage(&mut r.server, id, handler));
    assert_eq!(
        r.world
            .stats(id)
            .unwrap()
            .cur(crate::stats::StatId::Health),
        80.
    );
    let victim = *r.world.current_role(id).unwrap();
    assert!(r.world.fall_damage(&mut r.server, id, 90.));
    assert_eq!(r.world.current_role(id).unwrap().role, Role::Spectator);
    let fall = "PlayerRoles.FirstPersonControl.NetworkMessages.FpcFallDamageMessage";
    let mut sound = NetworkWriter::new();
    sound.write_u16(message_id(fall));
    sound.write_u8(0);
    victim.point.write_position(&mut sound);
    sound.write_i8(victim.role as i8);
    assert_eq!(outgoing(&mut r.server, 1, fall), [sound.into_vec()]);
}

#[tokio::test]
async fn resolved_fall_hits_once_even_if_the_client_stays_aloft() {
    let mut r = Replay::new().await;
    r.spawn(Role::ClassD, 0.);
    let id = r.player;
    // Wait out spawn immunity, then remove the floor and place a landing below.
    for _ in 0..160 {
        r.world.update_movement(&mut r.server, 1. / 60.);
    }
    let scene = &mut r.world.layout.scene;
    let [x, y, z] = r.start;
    *scene = Default::default();
    scene.colliders.insert(
        ColliderBuilder::cuboid(10., 0.5, 10.)
            .translation([x, y - 8.46, z].into())
            .user_data(2),
    );
    scene.queries.update(&scene.colliders);
    let fall = "PlayerRoles.FirstPersonControl.NetworkMessages.FpcFallDamageMessage";
    let mut sounds = 0;
    for _ in 0..100 {
        r.world.apply_input(
            id,
            Input {
                position: Some((32, [0.; 3])),
                jump: false,
                state: 2,
                look: None,
            },
        );
        r.world.update_movement(&mut r.server, 1. / 60.);
        sounds += outgoing(&mut r.server, 1, fall).len();
    }
    assert_eq!(sounds, 1);
    assert!((r.pos()[1] + 7.).abs() < 0.01);
    assert!(r.world.movement.motors[&id].grounded);
    let health = r
        .world
        
            .stats(id)
            .unwrap()
            .cur(crate::stats::StatId::Health);
    assert!(health > 0. && health < 100.);
}

#[tokio::test]
async fn valid_targets_are_speed_limited_and_rejections_use_the_override_cooldown() {
    let mut r = Replay::new().await;
    let dt = 0.05;
    for (state, speed) in [(1, 2.3), (2, 3.9), (3, 5.4)] {
        r.spawn(Role::ClassD, 0.);
        for _ in 0..10 {
            assert!(r.tick(dt, [0.; 3], state, false).is_empty());
        }
        // A burst after a stall gives the motor a valid but distant destination.
        // It may only travel MaxMovementSpeed * deltaTime, even on the first tick.
        let target = [0., 0., speed + 0.45];
        assert!(r.tick(dt, target, state, false).is_empty());
        assert!(
            (r.pos()[2] - speed * dt).abs() < 0.002,
            "{state}: {:?}",
            r.pos()
        );
        let far = [0., 0., r.pos()[2] + speed + 0.55];
        assert_eq!(r.tick(dt, far, state, false).len(), 1);
        for _ in 0..7 {
            assert!(r.tick(dt, far, state, false).is_empty());
        }
    }
}

#[tokio::test]
async fn reliable_channel_stalls_do_not_trigger_overrides() {
    // FpcFromClientMessage travels on Mirror's reliable channel, so jitter
    // arrives as head-of-line stalls followed by a burst, never reordered.
    let speeds = crate::layout::settings(Role::ClassD).unwrap().speeds;
    for (state, speed, stall) in [
        (3u8, speeds[3], 0.12f32),
        (3, speeds[3], 0.25),
        (2, speeds[2], 0.15),
        (2, speeds[2], 0.25),
    ] {
        let mut r = Replay::new().await;
        let [x, y, z] = r.start;
        let scene = &mut r.world.layout.scene;
        *scene = Default::default();
        scene.colliders.insert(
            ColliderBuilder::cuboid(50., 0.5, 50.)
                .translation([x, y - 1.46, z].into())
                .user_data(2),
        );
        scene.queries.update(&scene.colliders);
        r.spawn(Role::ClassD, 0.);
        let dt = 1. / 60.;
        for _ in 0..30 {
            r.tick(dt, [0.; 3], 2, false);
        }
        // 60 fps client, 30 ms latency, one stall starting at t = 0.5 s.
        let mut queue: Vec<(f32, [f32; 3])> = (1..=180)
            .map(|frame| {
                let t = frame as f32 / 60.;
                let arrive = if (0.5..0.5 + stall).contains(&t) {
                    0.5 + stall + 0.03
                } else {
                    t + 0.03
                };
                (arrive, [0., 0., speed * t.min(2.5)])
            })
            .collect();
        let mut overrides = 0;
        for tick in 1..=240 {
            let now = tick as f32 * dt + 1e-6;
            let split = queue.partition_point(|q| q.0 <= now);
            for (_, p) in queue.drain(..split).collect::<Vec<_>>() {
                r.send(p, state, false);
            }
            r.world.update_movement(&mut r.server, dt);
            overrides += outgoing(&mut r.server, 1, OVERRIDE).len();
        }
        assert_eq!(overrides, 0, "state {state}, stall {stall} s");
        let end = r.pos();
        assert!((end[2] - speed * 2.5).abs() < 0.5, "capsule caught up: {end:?}");
    }
}

#[tokio::test]
async fn one_stale_target_does_not_trigger_repeated_collision_validation() {
    let mut r = Replay::new().await;
    r.spawn(Role::ClassD, 0.);
    r.send([1.4, 0., 0.], 2, false);
    for _ in 0..90 {
        r.world.update_movement(&mut r.server, 1. / 60.);
    }
    assert!(outgoing(&mut r.server, 1, OVERRIDE).is_empty());
    assert!((0.45..0.51).contains(&r.pos()[0]));
}

#[tokio::test]
async fn correction_uses_the_pose_before_gravity_moves_the_controller() {
    let mut r = Replay::new().await;
    r.spawn(Role::ClassD, 0.);
    for _ in 0..30 {
        r.tick(1. / 60., [0.; 3], 2, false);
    }
    r.tick(1. / 60., [0.; 3], 2, true);
    let point = r.world.current_role(r.player).unwrap().point;
    let before = r.pos();
    let packets = r.tick(1. / 60., [0., 0., 8.], 2, false);
    let mut expected = NetworkWriter::new();
    expected.write_u16(message_id(OVERRIDE));
    point.write_position(&mut expected);
    assert_eq!(packets, [expected.into_vec()]);
    assert!(r.pos()[1] > before[1]);
}

#[tokio::test]
async fn long_frame_caps_motion_but_expires_the_override_cooldown() {
    let mut r = Replay::new().await;
    r.spawn(Role::ClassD, 0.);
    assert!(r.tick(2.5, [0., 0., 3.], 2, false).is_empty());
    assert!((r.pos()[2] - 1.3).abs() < 0.001);
    assert_eq!(r.tick(0.01, [0., 0., 10.], 2, false).len(), 1);
}

#[tokio::test]
async fn independent_reports_distinguish_wall_from_a_short_stall() {
    for hz in [60, 144, 240] {
        for (wall, hole, expected) in [(false, 15, 0), (false, 72, 1), (true, 0, 1)] {
            let mut r = Replay::new().await;
            r.spawn(Role::ClassD, 0.);
            let dt = 1. / 60.;
            for _ in 0..45 {
                r.tick(dt, [0.; 3], 2, false);
            }
            // Independent running reports. +X hits Replay's server-only wall, +Z is clear.
            let mut sample = 1;
            let mut corrections = 0;
            for tick in 1..=100 {
                if tick > hole {
                    while sample * 60 <= tick * hz {
                        let x = sample as f32 * 5.4 / hz as f32;
                        r.send(if wall { [x, 0., 0.] } else { [0., 0., x] }, 3, false);
                        sample += 1;
                    }
                }
                r.world.update_movement(&mut r.server, dt);
                corrections += outgoing(&mut r.server, 1, OVERRIDE).len();
                if corrections > 0 {
                    break;
                }
            }
            assert_eq!(corrections, expected, "hz={hz} wall={wall} hole={hole}");
        }
    }
}

/// A door that shuts on the server while its client is already through holds
/// the capsule back for a moment. FpcMotor lets it follow later, without a
/// correction, as long as the gap stays under a second of movement.
#[tokio::test]
async fn a_capsule_held_back_for_a_moment_catches_up() {
    let mut r = Replay::new().await;
    let dt = 1. / 60.;
    r.spawn(Role::ClassD, 0.);
    for _ in 0..90 {
        assert!(r.tick(dt, [0.; 3], 2, false).is_empty());
    }
    // The wall of Replay stands 1 m ahead and stays shut for 0.8 s.
    let at = |t: f32| [(3.9 * t).min(3.5), 0., 0.];
    for tick in 1..=65 {
        let sent = at(tick as f32 * dt);
        assert!(r.tick(dt, sent, 2, false).is_empty(), "tick {tick}: {:?}", r.pos());
    }
    assert!(r.pos()[0] < 0.6);
    let scene = &mut r.world.layout.scene;
    let [x, y, z] = r.start;
    *scene = Default::default();
    scene.colliders.insert(ColliderBuilder::cuboid(50., 0.5, 50.).translation([x, y - 1.46, z].into()).user_data(2));
    scene.queries.update(&scene.colliders);
    for _ in 0..90 {
        assert!(r.tick(dt, [3.5, 0., 0.], 2, false).is_empty());
    }
    assert!((r.pos()[0] - 3.5).abs() < 0.05, "{:?}", r.pos());
}

/// A second FpcMotor that plays the client: keys drive it, not reports, and
/// each frame sends the pose it resolved for itself.
struct Client {
    id: u32,
    motor: Motor,
    pos: [f32; 3],
    stamina: f32,
    /// Reports on Mirror's reliable channel: ordered, with their arrival time.
    wire: std::collections::VecDeque<(f32, Vec<u8>)>,
    now: f32,
    frame: usize,
    /// How long the wire stalls now and then.
    stall: f32,
}

impl Client {
    /// Spawns `id` at a pose both ends agree on.
    fn spawn(l: &mut crate::test_support::Lobby, id: u32, role: Role, at: [f32; 3]) -> Self {
        l.set_role(id, role);
        l.world.override_position(&mut l.server, id, at);
        let pos = l.server.identity(id).unwrap().position;
        let point = l.world.layout.relative(pos, 0.).unwrap();
        l.drain();
        Self {
            id,
            motor: Motor::new(crate::layout::settings(role).unwrap(), role, point),
            pos,
            stamina: 1.,
            wire: Default::default(),
            now: 0.,
            frame: 0,
            stall: 0.1,
        }
    }
    /// One client Update with the keys held towards `dir`.
    fn update(&mut self, l: &crate::test_support::Lobby, dir: [f32; 2], state: u8, jump: bool, dt: f32) {
        let layout = &l.world.layout;
        self.now += dt;
        self.frame += 1;
        let m = &mut self.motor;
        // Effects are synchronized; the movement modules of SCPs replace the
        // walking and sprinting speeds on both ends.
        let server = &l.world.movement.motors[&self.id];
        (m.modifiers, m.speeds) = (server.modifiers, server.speeds);
        // FirstPersonMovementModule.ValidateMovementState.
        m.state = if m.speeds[usize::from(state)] != 0. { state } else { 2 };
        m.jump = jump && m.grounded;
        let jumped = m.jump;
        m.update_stamina(&l.world.auth.config, dt, &mut self.stamina);
        let far = [self.pos[0] + 0.4 * dir[0], self.pos[1], self.pos[2] + 0.4 * dir[1]];
        m.reported = layout.relative(far, 0.).unwrap();
        m.advance(layout, &mut self.pos, dt, self.id);
        let body = client_message(layout.relative(self.pos, 0.).unwrap(), m.state, jumped);
        // 40 ms with jitter, and a head-of-line stall now and then.
        let latency = [0.040, 0.046, 0.038, 0.061, 0.043][self.frame % 5] + if self.frame.is_multiple_of(97) { self.stall } else { 0. };
        let last = self.wire.back().map_or(0., |p| p.0);
        self.wire.push_back((last.max(self.now + latency), body));
    }
    /// Delivers what has arrived by `now` and runs the server's Update.
    fn server_update(&mut self, l: &mut crate::test_support::Lobby, now: f32, dt: f32) -> usize {
        while self.wire.front().is_some_and(|p| p.0 <= now) {
            let (_, body) = self.wire.pop_front().unwrap();
            l.receive(self.id, "PlayerRoles.FirstPersonControl.NetworkMessages.FpcFromClientMessage", &body);
        }
        l.world.update_movement(&mut l.server, dt);
        let corrections = l.outgoing(self.id, OVERRIDE).len();
        l.drain();
        corrections
    }
}

fn next(seed: &mut u32) -> u32 {
    *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
    *seed >> 8
}

/// Walks, sprints, sneaks and jumps through doors of the facility, over its
/// stairs, ramps, props and ledges, bumping into whatever is in the way.
async fn walk_the_facility(doors: impl Iterator<Item = usize>, seed: u32, stall: f32, allowed: usize) {
    const DT: f32 = 1. / 60.;
    let mut l = crate::test_support::Lobby::new(1, sl_config::GameConfig { spawn_protect_enabled: false, ..Default::default() }).await;
    l.world.generate_layout(&mut l.server, 1);
    let id = l.players[0];
    let (mut failures, mut jumps, mut crossed, mut climbed, mut walked) = (Vec::new(), 0, 0, 0f32, 0f32);
    let roles = [Role::ClassD, Role::Scp049, Role::Scientist, Role::Scp939, Role::Scp0492];
    let count = l.world.doors.len();
    for start in doors.take_while(|&d| d < count) {
        let mut seed = seed + start as u32;
        let role = roles[start % roles.len()];
        let at = l.world.door_position(start);
        let Some(room) = l.world.layout.room_at([at[0], at[1] + 1., at[2]]) else { continue };
        l.world.door_set_target(start, true);
        for _ in 0..120 {
            l.world.update_doors(DT);
        }
        let doors = l.world.doors_in_room(room);
        // The middle of some doors is inside a wall, which would push the two ends apart.
        let [height, radius, ..] = crate::layout::settings(role).unwrap().controller();
        let forward = l.world.doors.list[start].forward;
        let free = |p: &[f32; 3]| {
            let end = |side: f32| [p[0], p[1] + side * (height * 0.5 - radius), p[2]];
            !l.world.layout.scene.check_capsule(end(1.), end(-1.), radius)
        };
        let spots = [0., 1., -1.].map(|away| [at[0] + away * forward.x, at[1] + 1.1, at[2] + away * forward.z]);
        let Some(spot) = spots.into_iter().find(free) else { continue };
        let mut c = Client::spawn(&mut l, id, role, spot);
        c.stall = stall;
        let mut goal = l.world.layout.room_info(room).1;
        let (mut detour, mut turn, mut now) = (0, [0f32; 2], 0.);
        for tick in 0..360 {
            now += DT;
            let before = c.pos;
            let flat = [goal[0] - before[0], goal[2] - before[2]];
            let distance = flat[0].hypot(flat[1]);
            if distance < 0.7 || tick % 150 == 149 {
                crossed += u32::from(distance < 0.7 && tick > 60);
                goal = l.world.door_position(doors[next(&mut seed) as usize % doors.len()]);
            }
            // Doors open ahead of the player and close behind.
            for &d in &doors {
                let p = l.world.door_position(d);
                let away = (p[0] - before[0]).hypot(p[2] - before[2]);
                if away < 3. || away > 5. {
                    l.world.door_set_target(d, away < 3.);
                }
            }
            l.world.update_doors(DT);
            let dir = if detour > 0 {
                detour -= 1;
                turn
            } else {
                [flat[0] / distance.max(0.01), flat[1] / distance.max(0.01)]
            };
            let state = match (tick / 45 + start) % 5 {
                0 => 2,
                4 => 1,
                _ => 3,
            };
            let jump = next(&mut seed).is_multiple_of(50);
            // The client's frame rate has nothing to do with the server's.
            let frames = [1, 2, 1, 3, 2][(start + tick / 60) % 5];
            for f in 0..frames {
                jumps += u32::from(f == 0 && jump && c.motor.grounded);
                c.update(&l, dir, state, f == 0 && jump, DT / frames as f32);
            }
            let moved = (c.pos[0] - before[0]).hypot(c.pos[2] - before[2]);
            walked += moved;
            climbed += (c.pos[1] - before[1]).max(0.) * f32::from(u8::from(c.motor.grounded));
            if detour == 0 && moved < 0.3 * c.motor.speed() * DT {
                let angle = next(&mut seed) as f32 / 100.;
                (detour, turn) = (30, [angle.sin(), angle.cos()]);
            }
            if c.server_update(&mut l, now, DT) > 0 {
                let server = l.server.identity(id).unwrap().position;
                let key = l.world.layout.room_key(room);
                failures.push(format!("{role:?} {key:?} door {start} tick {tick}: client {:?} server {server:?}", c.pos));
                break;
            }
            if l.world.current_role(id).unwrap().role != role || c.pos[1] < at[1] - 40. {
                break;
            }
        }
    }
    eprintln!("{jumps} jumps, {crossed} doors reached, climbed {climbed} m, walked {walked} m");
    assert!(failures.len() <= allowed, "{} corrected:\n{}", failures.len(), failures.join("\n"));
    assert!(jumps > 100 && crossed > 50 && climbed > 5. && walked > 1000.);
}

#[tokio::test]
async fn walking_through_doors_and_stairs_is_never_corrected() {
    walk_the_facility((0..).step_by(4), 7, 0.1, 0).await;
}

/// The original sends players back here, because it goes straight to them around corners and
/// jumps before they do.
#[tokio::test]
async fn late_messages_do_not_send_players_back() {
    walk_the_facility((2..).step_by(4), 7, 0.3, 0).await;
}

/// The capsule follows its client in a straight line, so in several kilometres
/// of bumping about it can catch on a railing or a corner the client just
/// cleared with a jump. The original corrects that gap as well.
#[tokio::test]
#[ignore = "takes minutes without optimizations"]
async fn walking_through_every_door_is_hardly_ever_corrected() {
    walk_the_facility(0.., 7, 0.1, 1).await;
}

/// Paces and jumps inside every lift, both ways, doors included.
#[tokio::test]
async fn riding_every_lift_is_never_corrected() {
    const DT: f32 = 1. / 60.;
    let mut l = crate::test_support::Lobby::new(1, sl_config::GameConfig { spawn_protect_enabled: false, ..Default::default() }).await;
    l.world.generate_layout(&mut l.server, 1);
    let id = l.players[0];
    let (mut failures, mut travelled) = (Vec::new(), 0);
    let lifts = (1..32).filter(|&w| l.world.layout.elevator(w).is_some()).collect::<Vec<u8>>();
    assert_eq!(lifts.len(), 20);
    for lift in lifts {
        let point = SpawnPoint { waypoint: lift, relative: [0.23, 1., -0.25], yaw: 0. };
        let at = l.world.layout.absolute(lift, point.relative).unwrap();
        let mut c = Client::spawn(&mut l, id, Role::ClassD, at);
        l.world.send_elevator(lift);
        for tick in 0..900 {
            // The server moved the chamber last Update; its passengers follow.
            l.world.layout.elevator(lift).unwrap().carry(&mut c.pos);
            let angle = (tick / 20) as f32 * 1.7;
            let dir = if tick % 200 < 60 { [0.; 2] } else { [angle.sin(), angle.cos()] };
            c.update(&l, dir, 2, tick % 70 == 0, DT);
            if c.server_update(&mut l, tick as f32 * DT, DT) > 0 {
                let server = l.server.identity(id).unwrap().position;
                failures.push(format!("lift {lift} tick {tick}: client {:?} server {server:?}", c.pos));
                break;
            }
        }
        let end = l.world.layout.absolute(lift, point.relative).unwrap();
        travelled += u32::from((end[1] - at[1]).abs() > 2.);
    }
    assert!(travelled >= 16, "{travelled} lifts changed floor");
    assert!(failures.is_empty(), "{} corrected:\n{}", failures.len(), failures.join("\n"));
}

/// Walks from the middle of the pocket dimension into each of its tunnels, the
/// way somebody SCP-106 caught does.
#[tokio::test]
async fn every_tunnel_of_the_pocket_dimension_ends_in_a_way_out() {
    const DT: f32 = 1. / 60.;
    let mut l = crate::test_support::Lobby::new(1, sl_config::GameConfig { spawn_protect_enabled: false, ..Default::default() }).await;
    l.world.generate_layout(&mut l.server, 1);
    let id = l.players[0];
    let origin = l.world.pocket_origin().unwrap();
    let caught = l.world.door_position(0);
    let ends: Vec<[f32; 3]> = l.world.pocket.teleports.iter().map(|t| t.position).collect();
    assert_eq!(ends.len(), 8);
    for (n, end) in ends.into_iter().enumerate() {
        let flat = [end[0] - origin[0], end[2] - origin[2]];
        let far = flat[0].hypot(flat[1]);
        assert!((12. ..14.).contains(&far) && (0.5..1.).contains(&(end[1] - origin[1])), "{n}: {end:?} from {origin:?}");
        let mut c = Client::spawn(&mut l, id, Role::ClassD, [caught[0], caught[1] + 1.1, caught[2]]);
        for t in &mut l.world.pocket.teleports {
            t.exit = true;
        }
        l.world.enable_pocket_corroding(id);
        l.world.update_pocket(&mut l.server, 0.);
        c.pos = l.server.identity(id).unwrap().position;
        c.motor.override_position(l.world.layout.relative(c.pos, 0.).unwrap());
        l.drain();
        assert!(l.world.in_pocket(c.pos));
        let escaped = (0..900).find(|&tick| {
            c.update(&l, flat.map(|v| v / far), 2, false, DT);
            let corrections = c.server_update(&mut l, tick as f32 * DT, DT);
            assert_eq!(corrections, 0, "tunnel {n} tick {tick}: client {:?}", c.pos);
            l.world.update_pocket(&mut l.server, DT);
            !l.world.in_pocket(l.server.identity(id).unwrap().position)
        });
        assert!(escaped.is_some(), "tunnel {n} at {end:?}: the client got to {:?}", c.pos);
        assert_eq!(l.world.current_role(id).unwrap().role, Role::ClassD);
    }
}

/// Moves of a CharacterController all over a map, recorded with where the original server ends up.
/// Most are where a different PhysX setup slides, climbs or sticks: edges of crates, railings, gates
/// and slopes. Ten floats each: center, motion, step offset, center after the move.
#[tokio::test]
async fn moves_end_where_the_original_ends_them() {
    use crate::unity_random::{UnityRandom, ROUND_STREAM};
    use rapier3d::prelude::*;
    let mut l = crate::test_support::Lobby::new(1, sl_config::GameConfig { spawn_protect_enabled: false, ..Default::default() }).await;
    ROUND_STREAM.set(Some(Box::leak(Box::new(std::sync::Mutex::new(UnityRandom::seed(5))))));
    l.world.generate_layout(&mut l.server, 1);
    let [height, radius, slope, _, skin, min_move] = crate::layout::settings(Role::ClassD).unwrap().controller();
    let mut scratch = crate::layout::geometry::Scratch::default();
    let (mut moves, mut wrong) = (0, Vec::new());
    for r in include_bytes!("../../testdata/original_moves.bin").chunks_exact(40) {
        let v: [f32; 10] = std::array::from_fn(|i| f32::from_le_bytes(r[i * 4..][..4].try_into().unwrap()));
        let center = vector![v[0], v[1], v[2]];
        let m = sl_physics::CapsuleMove {
            center, motion: vector![v[3], v[4], v[5]],
            radius, height, skin, step: v[6], slope, min_move, dt: 1. / 60.,
        };
        let (p, _) = l.world.layout.scene.move_capsule(&mut scratch, &m, Default::default()).unwrap();
        moves += 1;
        if (p - vector![v[7], v[8], v[9]]).norm() > 0.01 {
            wrong.push((center, m.motion, p, [v[7], v[8], v[9]]));
        }
    }
    // The last bit of a float decides some of them, so another compiler may differ in a few.
    assert!(moves == 1000 && wrong.len() <= 10, "{} of {moves}: {:?}", wrong.len(), &wrong[..wrong.len().min(5)]);
}
