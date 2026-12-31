use super::*;
use crate::{damage::Footprint, test_support::Lobby};

const STEP: f32 = 0.02;

fn run(l: &mut Lobby, seconds: f32) {
    for _ in 0..(seconds / STEP).round() as usize {
        l.world.update_pickups(&mut l.server, STEP);
    }
}
/// The spread of the parts and their mean position.
fn shape(l: &Lobby, net: u32) -> (f32, Vector) {
    let pieces = &l.world.deaths.rigs.0[&net].pieces;
    let mean = pieces.iter().map(|p| p.state.position).sum::<Vector>() / pieces.len() as f32;
    (pieces.iter().map(|p| (p.state.position - mean).norm()).fold(0., f32::max), mean)
}
fn silent() -> DamageHandler {
    DamageHandler::silent()
}

/// Two players, the first of them dead `height` above where it stands on a
/// solid floor, and that standing position.
async fn body(role: Role, height: f32, handler: DamageHandler) -> (Lobby, u32, Vector) {
    let mut l = Lobby::new(2, Default::default()).await;
    let a = l.players[0];
    l.world.holiday = crate::Holiday::Christmas;
    l.set_role(a, role);
    let [x, y, z] = l.world.layout.absolute(32, [0.; 3]).unwrap();
    let scene = &mut l.world.layout.scene;
    let ground = rapier3d::prelude::ColliderBuilder::cuboid(8., 0.5, 8.).user_data(crate::layout::geometry::MOVEMENT);
    scene.colliders.insert(ground.translation([x, y - 0.5, z].into()));
    scene.queries.update(&scene.colliders);
    let floor = Vector::new(x, y + 0.96, z);
    l.server.identity_mut(a).unwrap().position = [x, floor.y + height, z];
    let net = l.world.spawn_ragdoll(&mut l.server, a, &handler).unwrap();
    (l, net, floor)
}

#[tokio::test]
async fn a_body_falls_in_one_piece_away_from_its_synchronized_position() {
    let (mut l, net, floor) = body(Role::ClassD, 2.5, silent()).await;
    let root = l.server.identity(net).unwrap().position;
    assert!(l.world.deaths.rigs.near(net, floor, 3.5).is_none());
    run(&mut l, 6.);
    let (spread, mean) = shape(&l, net);
    assert!(spread > 0.3 && spread < 1.3, "{spread}");
    assert!(mean.y < floor.y && mean.y > floor.y - 1.2, "{} {}", mean.y, floor.y);
    assert!(l.world.deaths.rigs.near(net, floor, 3.5).is_some());
    assert_eq!(l.server.identity(net).unwrap().position, root);
    // The limbs stay attached to the bodies they are jointed to.
    let rig = &l.world.deaths.rigs.0[&net];
    for piece in &rig.pieces {
        let Some((parent, joint)) = &piece.body.joint else { continue };
        let anchor = rig.pieces[*parent].pose() * joint.parent;
        assert!((anchor.translation.vector - piece.state.position).norm() < 0.05, "{}", piece.body.name);
    }
    srv_destroy(&mut l, net);
    assert!(l.world.deaths.rigs.is_empty());
}
fn srv_destroy(l: &mut Lobby, net: u32) {
    l.server.destroy(net, &mut l.world);
    run(l, STEP);
}

#[tokio::test]
async fn damage_handlers_push_the_body() {
    let (l, net, _) = body(Role::ClassD, 0., {
        let firearm = crate::damage::Firearm { ammo: 19, direction_x: 100, ..Default::default() };
        let mut h = DamageHandler::new(Kind::Firearm(firearm), 0., Footprint::default());
        h.hitbox = Hitbox::Headshot;
        h.start_velocity = [0., 0., 1.];
        h
    })
    .await;
    for piece in &l.world.deaths.rigs.0[&net].pieces {
        let v = piece.state.velocity;
        let x = if piece.body.name == "head" { 15.2 } else { 0. };
        assert!((v - Vector::new(x, 0.152 * 12.7, 1.)).norm() < 1e-3, "{} {v}", piece.body.name);
    }

    let lunge = Kind::Scp939 { kind: 15, rotation: 0, hit: Default::default() };
    let (l, net, _) = body(Role::ClassD, 0., DamageHandler::new(lunge, 0., Footprint::default())).await;
    let by_name = |name: &str| {
        let rig = &l.world.deaths.rigs.0[&net];
        rig.pieces.iter().find(|p| p.body.name == name).unwrap().state.velocity
    };
    // Thrown forward and down by the shoulders, with the legs swept back.
    assert!(by_name("head").z > 20. && by_name("head").y < -20.);
    assert!(by_name("leg.l").z < -4. && by_name("leg.l").y > 4.);
}

#[tokio::test]
async fn a_stolen_skin_leaves_loose_bones() {
    let (mut l, net, floor) = body(Role::Scientist, 0., silent()).await;
    run(&mut l, 0.1);
    l.world.steal_skin(net);
    run(&mut l, 5.);
    let rig = &l.world.deaths.rigs.0[&net];
    // The root of the prefab matches no bone.
    assert_eq!(rig.pieces.len(), 10);
    assert!(rig.pieces.iter().all(|p| p.body.joint.is_none() && p.state.position.y < floor.y));
    // A forearm also contains the name of the arm, which comes first.
    assert_eq!(rig.pieces.iter().filter(|p| p.body.name == "arm.l").count(), 2);
}

#[tokio::test]
async fn only_dynamic_ragdolls_can_be_reached() {
    for (role, linked) in [
        (Role::Scp173, 0),
        (Role::Scp939, 0),
        (Role::Scp106, 0),
        (Role::Scp0492, 11),
        (Role::Scp3114, 11),
    ] {
        let (l, net, floor) = body(role, 0., silent()).await;
        assert_eq!(l.world.deaths.rigs.0.get(&net).map_or(0, |r| r.pieces.len()), linked, "{role:?}");
        assert_eq!(l.world.deaths.rigs.near(net, floor, 3.5).is_some(), linked > 0, "{role:?}");
    }
}

#[tokio::test]
async fn flamingo_gibs_wait_three_updates_before_falling() {
    let (mut l, net, _) = body(Role::Flamingo, 1., silent()).await;
    let start = shape(&l, net).1;
    run(&mut l, STEP * 2.);
    assert_eq!(shape(&l, net).1, start);
    run(&mut l, 1.);
    assert!(shape(&l, net).1.y < start.y - 0.5);
}

#[tokio::test]
async fn bodies_come_to_rest() {
    let (mut l, net, _) = body(Role::ClassD, 0., silent()).await;
    run(&mut l, 30.);
    let rig = &l.world.deaths.rigs.0[&net];
    let awake: Vec<_> = rig.pieces.iter().filter(|p| !p.state.sleeping).map(|p| (&p.body.name, p.state)).collect();
    assert!(awake.is_empty(), "{awake:?}");
}

/// The layer matrix of the game: players walk through bodies, which hit the map,
/// glass and each other.
#[test]
fn bodies_do_not_collide_with_players() {
    let (player, hitbox, glass) = (1 << 8, 1 << 13, 1 << 14);
    let layer = 1 << 17;
    for body in data().prefabs.values().flatten() {
        for part in &body.solids {
            assert_eq!(part.surface.layer, layer, "{}", body.name);
            assert_eq!(part.surface.collides & (player | hitbox), 0);
            assert_eq!(part.surface.collides & (1 | glass | layer), 1 | glass | layer);
        }
    }
}
