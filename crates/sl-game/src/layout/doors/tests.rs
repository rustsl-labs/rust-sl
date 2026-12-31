//! Door wire fixtures, permission and lock logic, the checkpoint sequence,
//! breakable damage, interaction RPCs, RA commands and collision (#11).
use super::*;
use crate::{
    inventory::ItemType, layout::geometry::Scratch, roles::RoleTypeId as Role, test_support::Lobby,
};
use permissions::keycard_levels;
use rapier3d::prelude::Ball;
use sl_core::EntityStore;

const DT: f32 = 0.02;

fn view(kind: Kind, vars: SyncVars) -> DoorView {
    DoorView { kind, vars }
}
fn bytes(v: &DoorView, initial: bool, dirty: u64) -> Vec<u8> {
    let mut w = NetworkWriter::new();
    v.serialize(&mut w, initial, dirty).unwrap();
    w.as_slice().to_vec()
}

#[test]
fn rpc_hashes_match_the_weaved_constants() {
    for (name, hash) in [
        (BEEP, 1846284446i32),
        (DENIED_ANIMS, -2075370311),
        (CHECKPOINT_BEEP, -1557414586),
        (CHECKPOINT_ANIMS, 534590385),
        (PRY, -166089162),
        (ALARM, -536901961),
        (CLICK, -1791182937),
    ] {
        assert_eq!(function_hash(name), hash as u16, "{name}");
    }
    let interact = "System.Void Interactables.InteractionCoordinator::CmdServerInteract(Mirror.NetworkIdentity,System.Byte)";
    assert_eq!(function_hash(interact), -1093998769i32 as u16);
    // NetworkIdentity as its netId, then the collider id.
    let action = crate::wire::decode(
        18,
        function_hash(interact),
        &mut sl_mirror::NetworkReader::new(&[0x2a, 1, 0, 0, 3]),
    )
    .unwrap();
    assert!(matches!(action, crate::wire::Action::Interact(298, 3)));
}

#[test]
fn syncvar_fixtures_per_kind() {
    let vars = SyncVars {
        target: true,
        locks: 0x0108,
        id: 7,
        extra: [true, false],
        sequence: 2,
    };
    // Initial: every level's fields, no masks.
    assert_eq!(bytes(&view(Kind::Dummy, vars), true, 0), [1, 8, 1, 7]);
    assert_eq!(
        bytes(&view(Kind::Breakable, vars), true, 0),
        [1, 8, 1, 7, 1, 0]
    );
    assert_eq!(
        bytes(&view(Kind::Checkpoint, vars), true, 0),
        [1, 8, 1, 7, 2]
    );
    assert_eq!(bytes(&view(Kind::Pryable, vars), true, 0), [1, 8, 1, 7, 1]);
    assert_eq!(
        bytes(&view(Kind::NonInteractable, vars), true, 0),
        [1, 8, 1, 7, 1]
    );
    // Delta: each weaved level writes the full syncVarDirtyBits.
    let mask = |bits: u64| bits.to_le_bytes().to_vec();
    assert_eq!(
        bytes(&view(Kind::Dummy, vars), false, 1),
        [mask(1), vec![1]].concat()
    );
    assert_eq!(
        bytes(&view(Kind::Breakable, vars), false, 2 | 8),
        [mask(10), vec![8, 1], mask(10), vec![1]].concat()
    );
    assert_eq!(
        bytes(&view(Kind::Breakable, vars), false, 16),
        [mask(16), mask(16), vec![0]].concat()
    );
    assert_eq!(
        bytes(&view(Kind::Checkpoint, vars), false, 8),
        [mask(8), mask(8), vec![2]].concat()
    );
    assert_eq!(
        bytes(&view(Kind::Pryable, vars), false, 1 | 4),
        [mask(5), vec![1, 7], mask(5)].concat()
    );
    // Dirty bits per field.
    let other = SyncVars {
        target: false,
        sequence: 0,
        ..vars
    };
    assert_eq!(vars.diff(&other), 1 | 8);
    assert_eq!(vars.diff(&vars), 0);
    assert_eq!(
        SyncVars::parse(Kind::Breakable, &[1, 8, 1, 7, 1, 0]),
        SyncVars {
            sequence: 0,
            ..vars
        }
    );
}

#[test]
fn lock_modes_and_policies() {
    assert_eq!(lock_mode(0), mode::CAN_OPEN | mode::CAN_CLOSE);
    assert_eq!(lock_mode(lock::ADMIN_COMMAND), mode::FULL_LOCK);
    assert_eq!(lock_mode(lock::REGULAR_079), mode::SCP_OVERRIDE);
    assert_eq!(lock_mode(lock::WARHEAD), mode::CAN_OPEN);
    assert_eq!(lock_mode(lock::DECONT_EVACUATE), mode::CAN_OPEN);
    assert_eq!(lock_mode(lock::ISOLATION), mode::CAN_CLOSE);
    assert_eq!(lock_mode(lock::WARHEAD | lock::NO_POWER), mode::FULL_LOCK);
    assert_eq!(
        lock_mode(lock::LOCKDOWN_079 | lock::WARHEAD),
        mode::SCP_OVERRIDE
    );

    // KeycardLevels: containment, armory, then cumulative admin flags.
    assert_eq!(keycard_levels(1, 0, 0), flags::CONTAINMENT_1);
    assert_eq!(
        keycard_levels(3, 0, 1),
        0x70 | flags::CHECKPOINTS | flags::INTERCOM
    );
    assert_eq!(keycard_levels(3, 3, 3), flags::ALL & !flags::SCP_OVERRIDE);
    assert_eq!(keycard_levels(9, -1, 2), 0x70 | 7);

    let any = Policy {
        required: flags::CONTAINMENT_1 | flags::ARMORY_1,
        ..Default::default()
    };
    assert!(any.check(flags::ARMORY_1));
    assert!(!any.check(flags::CHECKPOINTS));
    let all = Policy {
        require_all: true,
        ..any
    };
    assert!(!all.check(flags::ARMORY_1));
    assert!(all.check(flags::CONTAINMENT_1 | flags::ARMORY_1 | flags::INTERCOM));
    assert!(Policy::default().check(0));
}

async fn facility(players: usize) -> Lobby {
    let mut l = Lobby::new(players, Default::default()).await;
    l.world.generate_layout(&mut l.server, 1);
    // DoorVariant._existenceCooldown.
    for _ in 0..=EXISTENCE_FRAMES {
        l.world.update_doors(DT);
    }
    l
}
fn tick(l: &mut Lobby, seconds: f32) {
    for _ in 0..(seconds / DT).round() as usize {
        l.world.update_doors(DT);
    }
}
/// A closed, unlocked door of `kind` that is an identity's root component.
fn find(l: &Lobby, kind: Kind, keycard: bool) -> usize {
    let doors = &l.world.doors;
    (0..doors.len())
        .find(|&i| {
            let d = &doors.list[i];
            d.kind == kind
                && (d.policy.required != 0) == keycard
                && d.vars.locks == 0
                && !d.vars.target
                && !d.colliders.is_empty()
                && d.parent.is_none()
                && doors.targets.get(&d.primary().0) == Some(&Target::Door(i))
        })
        .expect("door")
}
/// Door RPCs queued for a player: (function hash, payload).
fn rpcs(l: &mut Lobby, id: u32, net: u32) -> Vec<(u16, Vec<u8>)> {
    l.outgoing(id, "Mirror.RpcMessage")
        .into_iter()
        .filter(|m| m[2..6] == net.to_le_bytes())
        .map(|m| (u16::from_le_bytes([m[7], m[8]]), m[13..].to_vec()))
        .collect()
}
fn delta(l: &mut Lobby, (net, c): (u32, usize)) -> Vec<u8> {
    let mut w = NetworkWriter::new();
    l.world.serialize(net, c, &mut w, false).unwrap();
    l.world.clear_changes(net, c);
    w.as_slice().to_vec()
}
fn approach(l: &mut Lobby, id: u32, i: usize) -> u8 {
    let (collider, point) = l.world.doors.list[i].colliders[0];
    assert!(l.world.override_position(&mut l.server, id, point.into()));
    collider
}

#[tokio::test]
async fn seed_one_doors_are_bound_and_named() {
    let l = facility(0).await;
    let doors = &l.world.doors;
    for kind in [
        Kind::Breakable,
        Kind::Pryable,
        Kind::Checkpoint,
        Kind::NonInteractable,
        Kind::Dummy,
    ] {
        assert!(doors.list.iter().any(|d| d.kind == kind), "{kind:?}");
    }
    // Checkpoints resolve their sub-doors, airlocks and releases their doors.
    assert!(doors
        .list
        .iter()
        .filter(|d| d.kind == Kind::Checkpoint)
        .all(|d| !d.subs.is_empty()));
    assert!(!doors.airlocks.is_empty());
    assert!(!doors.releases.is_empty());
    for name in [
        "GATE_B",
        "INTERCOM",
        "LCZ_ARMORY",
        "HCZ_ARMORY",
        "079_FIRST",
    ] {
        assert!(doors.named(name).is_some(), "{name}");
    }
    // Every view mirrors its door's SyncVars and DoorId is per object.
    for d in doors.list.iter() {
        for &(net, c) in &d.views {
            assert_eq!(l.world.get::<DoorView>(net, c).unwrap().vars, d.vars);
        }
    }
    let gate = doors.named("GATE_B").unwrap();
    assert_eq!(doors.list[gate].kind, Kind::Pryable);
    assert!(doors.list.iter().all(|d| d.vars.id != 0));
}

#[tokio::test]
async fn keycard_door_denies_then_opens_with_a_card() {
    let mut l = facility(1).await;
    let a = l.players[0];
    l.set_role(a, Role::ClassD);
    let i = find(&l, Kind::Breakable, true);
    let primary = l.world.doors.list[i].primary();
    let collider = approach(&mut l, a, i);
    delta(&mut l, primary);
    l.drain();

    // No card: the beep, then PlayDeniedButtonAnims(GetCombinedPermissions).
    l.world.interact(&mut l.server, a, primary.0, collider);
    assert!(!l.world.doors.list[i].vars.target);
    assert_eq!(
        rpcs(&mut l, a, primary.0),
        [
            (function_hash(BEEP), vec![]),
            (function_hash(DENIED_ANIMS), vec![0, 0])
        ]
    );
    // The denied cooldown swallows a second attempt.
    l.world.interact(&mut l.server, a, primary.0, collider);
    assert!(rpcs(&mut l, a, primary.0).is_empty());

    // Out of range does nothing.
    let far = l.world.doors.list[i].position
        + Vector::new(0., 1., 0.)
        + l.world.doors.list[i].forward * 4.;
    if l.world.override_position(&mut l.server, a, far.into()) {
        tick(&mut l, 1.1);
        l.world.interact(&mut l.server, a, primary.0, collider);
        assert!(rpcs(&mut l, a, primary.0).is_empty());
    }

    let serial = l
        .world
        .server_add_item(&mut l.server, a, ItemType::KeycardO5)
        .unwrap();
    l.world.server_select_item(&mut l.server, a, serial);
    approach(&mut l, a, i);
    tick(&mut l, 1.1);
    l.drain();
    l.world.interact(&mut l.server, a, primary.0, collider);
    assert!(l.world.doors.list[i].vars.target);
    // KeycardItem.OnUsed: AutosyncMessage(serial, type, [OnKeycardUsed, true]).
    let sent = l.outgoing(a, "InventorySystem.Items.Autosync.AutosyncMessage");
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0][2..],
        [
            serial.to_le_bytes()[0],
            serial.to_le_bytes()[1],
            11,
            2,
            1,
            1
        ]
    );
    // TargetState dirty bit 1, then the BreakableDoor level with the same mask.
    let mut expected = vec![0; 8];
    expected.extend(1u64.to_le_bytes());
    expected.push(1);
    expected.extend(1u64.to_le_bytes());
    assert_eq!(delta(&mut l, primary), expected);

    // The animation runs after TargetStateChanged and holds the cooldown.
    tick(&mut l, DT * 2.);
    assert!(!l.world.doors.allow_interacting(i));
    tick(&mut l, 2.);
    assert!(l.world.doors.considered_open(i));
    assert!(l.world.doors.allow_interacting(i));
}

#[tokio::test]
async fn locks_block_interaction_until_bypassed() {
    let mut l = facility(2).await;
    let [a, scp] = [l.players[0], l.players[1]];
    l.set_role(a, Role::Scientist);
    l.set_role(scp, Role::Scp173);
    let i = find(&l, Kind::Breakable, false);
    let primary = l.world.doors.list[i].primary();
    l.world.door_change_lock(i, lock::ADMIN_COMMAND, true);
    assert_eq!(l.world.doors.list[i].vars.locks, lock::ADMIN_COMMAND);
    let collider = approach(&mut l, a, i);
    l.drain();
    l.world.interact(&mut l.server, a, primary.0, collider);
    assert!(!l.world.doors.list[i].vars.target);
    assert_eq!(rpcs(&mut l, a, primary.0), [(function_hash(BEEP), vec![])]);

    // A 079 lock lets SCPs through, not humans.
    l.world.door_change_lock(i, lock::ADMIN_COMMAND, false);
    l.world.door_change_lock(i, lock::REGULAR_079, true);
    tick(&mut l, 1.1);
    l.world.interact(&mut l.server, a, primary.0, collider);
    assert!(!l.world.doors.list[i].vars.target);
    approach(&mut l, scp, i);
    l.world.interact(&mut l.server, scp, primary.0, collider);
    assert!(l.world.doors.list[i].vars.target);

    // Bypass mode ignores a full lock.
    tick(&mut l, 3.);
    l.world.door_change_lock(i, lock::ADMIN_COMMAND, true);
    l.world.doors.bypass.insert(a);
    l.world.interact(&mut l.server, a, primary.0, collider);
    assert!(!l.world.doors.list[i].vars.target);
}

#[tokio::test]
async fn checkpoint_sequence_opens_waits_warns_and_closes() {
    let mut l = facility(0).await;
    let i = find(&l, Kind::Checkpoint, true);
    let subs = l.world.doors.list[i].subs.clone();
    l.world.door_set_target(i, true);
    let mut transitions = Vec::new();
    let mut last = 0;
    for step in 0..1000 {
        l.world.update_doors(DT);
        let sequence = l.world.doors.list[i].vars.sequence;
        if sequence != last {
            transitions.push((sequence, step as f32 * DT));
            last = sequence;
        }
        if sequence == 1 {
            assert!(subs.iter().all(|&s| l.world.doors.list[s].vars.target));
        }
    }
    let states: Vec<_> = transitions.iter().map(|t| t.0).collect();
    assert_eq!(states, [1, 2, 3, 0]);
    let open_loop = transitions[2].1 - transitions[1].1;
    let warning = transitions[3].1 - transitions[2].1;
    assert!((open_loop - 5.).abs() < 0.05, "{open_loop}");
    assert!((warning - 2.).abs() < 0.05, "{warning}");
    assert!(subs.iter().all(|&s| !l.world.doors.list[s].vars.target));
    assert!(!l.world.doors.list[i].vars.target);

    // Closing a sub-door mid-sequence returns to Idle and closes the rest.
    l.world.door_set_target(i, true);
    tick(&mut l, 0.5);
    l.world.door_set_target(subs[0], false);
    tick(&mut l, DT);
    assert_eq!(l.world.doors.list[i].vars.sequence, 0);
    assert!(subs.iter().all(|&s| !l.world.doors.list[s].vars.target));
}

#[tokio::test]
async fn breakable_doors_take_damage_break_and_repair() {
    let mut l = facility(0).await;
    let i = (0..l.world.doors.len())
        .find(|&i| {
            let d = &l.world.doors.list[i];
            d.kind == Kind::Breakable && d.cfg.breakable && d.cfg.ignored & damage::GRENADE == 0
        })
        .unwrap();
    let health = l.world.doors.list[i].health;
    let primary = l.world.doors.list[i].primary();
    delta(&mut l, primary);
    assert!(l.world.damage_door(&mut l.server, i, 1., damage::GRENADE, None));
    assert_eq!(l.world.doors.list[i].health, health - 1.);
    assert!(!l.world.doors.is_destroyed(i));
    assert!(l.world.damage_door(&mut l.server, i, 65535., damage::SERVER_COMMAND, None));
    assert!(l.world.doors.is_destroyed(i));
    assert_eq!(l.world.doors.exact(i), 1.);
    assert!(!l.world.doors.allow_interacting(i));
    // _destroyed is bit 8 of the BreakableDoor level.
    let mut expected = vec![0; 8];
    expected.extend(8u64.to_le_bytes());
    expected.extend(8u64.to_le_bytes());
    expected.push(1);
    assert_eq!(delta(&mut l, primary), expected);
    assert!(!l.world.damage_door(&mut l.server, i, 1., damage::GRENADE, None));
    tick(&mut l, DT);
    let (net, component) = l.world.doors.list[i].primary();
    let leaves = l.world.layout.scene.leaves(net, component);
    assert!(!leaves.is_empty() && leaves.iter().all(|l| !l.1));

    assert!(l.world.repair_door(&mut l.server, i));
    assert!(!l.world.doors.is_destroyed(i));
    assert_eq!(l.world.doors.list[i].health, health);
    assert!(!l.world.repair_door(&mut l.server, i));

    // Ignored damage sources and non-damageable kinds.
    let gate = l.world.doors.named("GATE_B").unwrap();
    assert!(!l
        .world
        .damage_door(&mut l.server, gate, 65535., damage::SERVER_COMMAND, None));
    let cp = find(&l, Kind::Checkpoint, true);
    assert!(l
        .world
        .damage_door(&mut l.server, cp, 65535., damage::SERVER_COMMAND, None));
    assert!(l.world.doors.is_destroyed(cp));
    assert!(l.world.repair_door(&mut l.server, cp));
}

#[tokio::test]
async fn closed_doors_block_and_open_doors_pass() {
    let mut l = facility(0).await;
    let i = find(&l, Kind::Breakable, false);
    let (position, forward) = {
        let d = &l.world.doors.list[i];
        (d.position.coords + Vector::y(), d.forward)
    };
    let ball = Ball::new(0.3);
    let start = position + forward;
    let sweep = |l: &Lobby| {
        Scratch::default()
            .sweep(&l.world.layout.scene, &ball, start, -forward * 2., 0.)
            .map(|h| h.fraction)
    };
    tick(&mut l, DT);
    let closed = sweep(&l);
    assert!(closed.is_some_and(|f| f < 0.6), "{closed:?}");

    // Opening: blocked until the leaves pass the retracted threshold.
    l.world.door_set_target(i, true);
    tick(&mut l, DT * 2.);
    assert!(l.world.doors.is_moving(i));
    assert!(sweep(&l).is_some());
    tick(&mut l, 3.);
    assert!(!l.world.doors.is_moving(i));
    assert_eq!(sweep(&l), None);

    // Closing stays passable until AnticheatPassageApproved clears.
    l.world.door_set_target(i, false);
    tick(&mut l, DT * 2.);
    assert_eq!(sweep(&l), None);
    tick(&mut l, 3.);
    assert!(sweep(&l).is_some());
}

#[tokio::test]
async fn airlocks_alternate_and_lock_down() {
    let mut l = facility(1).await;
    let a = l.players[0];
    l.set_role(a, Role::ClassD);
    tick(&mut l, 5.);
    let airlock = &l.world.doors.airlocks[0];
    assert!(airlock.ready);
    let (net, da, db) = (airlock.net, airlock.a, airlock.b);
    let open = |l: &Lobby| [da, db].map(|d| l.world.doors.list[d].vars.target);
    // Exactly one door of the pair is open; opening the other closes it.
    let [first, second] = open(&l);
    assert_ne!(first, second);
    let closed = if first { db } else { da };
    l.world.door_set_target(closed, true);
    tick(&mut l, 0.5);
    assert_eq!(open(&l), [second, first]);

    // ServerInteract: both close under SpecialDoorFeature, then RpcAlarm.
    // Both seed-1 airlocks serialize zero
    // _lockdownDuration and _lockdownCooldown and have no button colliders,
    // so use explicit timings here.
    l.world.doors.airlocks[0].duration = 2.;
    l.world.doors.airlocks[0].cooldown = 5.;
    // _lockdownCombinedTimer starts at zero, so the cooldown applies first.
    l.world.interact_airlock(&mut l.server, 0);
    assert_eq!(open(&l), [second, first]);
    tick(&mut l, 5.1);
    l.drain();
    l.world.interact_airlock(&mut l.server, 0);
    assert_eq!(open(&l), [false, false]);
    for d in [da, db] {
        assert_eq!(l.world.doors.list[d].vars.locks, lock::SPECIAL_DOOR_FEATURE);
    }
    assert_eq!(rpcs(&mut l, a, net), [(function_hash(ALARM), vec![])]);
    tick(&mut l, 1.9);
    assert_eq!(
        l.world.doors.list[da].vars.locks,
        lock::SPECIAL_DOOR_FEATURE
    );
    tick(&mut l, 0.2);
    assert_eq!(l.world.doors.list[da].vars.locks, 0);
    // The release assigns _targetStateA to door A, the reverse of ToggleAirlock.
    assert_eq!(open(&l), [first, second]);
    // The cooldown runs down to -5 s before another lockdown.
    l.world.interact_airlock(&mut l.server, 0);
    assert_eq!(l.world.doors.list[da].vars.locks, 0);
    tick(&mut l, 5.);
    l.world.interact_airlock(&mut l.server, 0);
    assert_eq!(
        l.world.doors.list[da].vars.locks,
        lock::SPECIAL_DOOR_FEATURE
    );
}

#[tokio::test]
async fn emergency_releases_need_a_clear_view() {
    let mut l = facility(1).await;
    let a = l.players[0];
    l.set_role(a, Role::ClassD);
    let (net, door, id, point) = {
        let r = &l.world.doors.releases[0];
        (r.net, r.door, r.colliders[0].0, r.colliders[0].1)
    };
    let initial = l.world.doors.releases[0].initial;
    tick(&mut l, initial + 0.1);
    // Seen from the free side of its wall, not from within or behind it.
    let mut results = Vec::new();
    for angle in 0..8 {
        let (s, c) = (angle as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
        let at = [point.x + s * 1.2, point.y - 0.3, point.z + c * 1.2];
        l.server.identity_mut(a).unwrap().position = at;
        l.world.interact(&mut l.server, a, net, id);
        results.push(l.world.doors.list[door].vars.target);
        if results[angle] {
            l.world.door_set_target(door, false);
            tick(&mut l, initial + 5.);
        }
    }
    assert!(results.contains(&true) && results.contains(&false), "{results:?}");
}

#[tokio::test]
async fn walking_through_a_shut_door_spawns_what_is_behind_it() {
    let mut l = facility(1).await;
    let a = l.players[0];
    l.set_role(a, Role::Scp106);
    let door = l.world.doors.named("LCZ_ARMORY").unwrap();
    let (net, component) = l.world.doors.list[door].primary();
    let leaf = l.world.layout.scene.leaves(net, component)[0].0;
    l.world.inventory.distributor.opened.clear();
    l.world.set_motor_shut_leaf(a, leaf);
    l.world.spawn_behind_phased_doors(&[a]);
    l.world.spawn_behind_phased_doors(&[a]);
    assert_eq!(l.world.inventory.distributor.opened, [door]);
}

#[tokio::test]
async fn remote_admin_door_commands() {
    let mut l = facility(1).await;
    let a = l.players[0];
    l.set_role(a, Role::ClassD);
    let run = |l: &mut Lobby, query: &str| {
        let tokens: Vec<&str> = query.split(' ').collect();
        l.world.door_command(&mut l.server, Some(a), &tokens).unwrap()
    };
    assert_eq!(
        run(&mut l, "open GATE_B"),
        (
            false,
            "You don't have permissions to execute this command.\nRequired permission: FacilityManagement".into()
        )
    );
    l.world.sessions.get_mut(&a).unwrap().permissions = u64::MAX;
    assert_eq!(
        run(&mut l, "o"),
        (
            false,
            "To execute this command provide at least 1 argument!\nUsage: o [Door Name] ".into()
        )
    );
    let gate = l.world.doors.named("GATE_B").unwrap();
    let armory = l.world.doors.named("LCZ_ARMORY").unwrap();
    let expected = affected(&l, &["GATE_B", "LCZ_ARMORY"]);
    assert_eq!(run(&mut l, "open gate_b.LCZ_ARMORY"), expected);
    assert!(l.world.doors.list[gate].vars.target);
    assert!(l.world.doors.list[armory].vars.target);
    run(&mut l, "close GATE_B");
    assert!(!l.world.doors.list[gate].vars.target);
    let expected = affected(&l, &["GATE_B"]);
    assert_eq!(run(&mut l, "lock GATE_B"), expected);
    assert_eq!(l.world.doors.list[gate].vars.locks, lock::ADMIN_COMMAND);
    run(&mut l, "ul GATE_B");
    assert_eq!(l.world.doors.list[gate].vars.locks, 0);
    assert_eq!(
        run(&mut l, "destroy GATE_B"),
        (false, "Can't find any door(s) using \"GATE_B\".".into())
    );
    assert_eq!(
        run(&mut l, "open NOPE.x"),
        (false, "Can't find any door(s) using \"NOPE, X\".".into())
    );
    assert_eq!(
        run(&mut l, "lock *"),
        (true, "Affected the following door(s): *".into())
    );
    assert!(l
        .world
        .doors
        .list
        .iter()
        .filter(|d| d.name().is_some() && !d.ignore_remote_admin())
        .all(|d| d.vars.locks & lock::ADMIN_COMMAND != 0));
    let (ok, text) = run(&mut l, "destroy !*");
    assert_eq!(
        (ok, text.as_str()),
        (true, "Affected the following door(s): !*")
    );
    let (ok, text) = run(&mut l, "dl");
    assert!(ok && text.starts_with("List of named doors in the facility:\n"));
    assert!(text.contains("\nGATE_B - <color=orange>CLOSED</color> <color=red>[LOCKED]</color>"));
    assert!(text.contains("\nLCZ_ARMORY - <color=green>OPENED</color> <color=red>[LOCKED]</color> <color=blue>[CARD REQUIRED]</color>"));

    // DoorTP moves the player in front of the door, clear of walls.
    let player_id = l.world.player_id(a).unwrap();
    assert_eq!(
        run(&mut l, &format!("dtp {player_id}. INTERCOM")),
        (true, "Done! The request affected 1 player!".into())
    );
    let position = l.server.identity(a).unwrap().position;
    let door = l
        .world
        .ensure_position_safety(l.world.doors.named("INTERCOM").unwrap());
    assert_eq!(position, door);
    assert!(!l.world.layout.scene.check_sphere(door, 0.35));
    assert_eq!(
        run(&mut l, &format!("dtp {player_id}. NOPE")),
        (false, "Can't find door NOPE.".into())
    );
    assert!(run(&mut l, "doortp 1")
        .1
        .starts_with("To execute this command provide at least 2 arguments!"));
}

/// The response lists names in DoorVariant.AllDoors order, one per door.
fn affected(l: &Lobby, names: &[&str]) -> (bool, String) {
    let found: Vec<_> = l
        .world
        .doors
        .list
        .iter()
        .filter_map(|d| d.name().filter(|n| names.contains(n)))
        .collect();
    (
        true,
        format!("Affected the following door(s): {}", found.join(", ")),
    )
}

/// Opening leaves are solid while the animation moves them. Closing leaves are
/// triggers until AnticheatPassageApproved clears.
#[tokio::test]
async fn leaves_move_solid_while_opening_and_ghost_while_closing() {
    let mut l = facility(1).await;
    let i = find(&l, Kind::Breakable, false);
    let (net, c) = l.world.doors.list[i].primary();
    let leaves = |l: &Lobby| l.world.layout.scene.leaves(net, c);
    let closed = leaves(&l);
    assert!(!closed.is_empty() && closed.iter().all(|leaf| leaf.1));
    l.world.door_set_target(i, true);
    tick(&mut l, 0.4);
    let moving = leaves(&l);
    assert!(moving.iter().all(|leaf| leaf.1));
    assert!(moving.iter().zip(&closed).any(|(a, b)| (a.2 - b.2).norm() > 0.05));
    tick(&mut l, 3.);
    let open = leaves(&l);
    assert!(open.iter().zip(&closed).any(|(a, b)| (a.2 - b.2).norm() > 0.5));
    l.world.door_set_target(i, false);
    tick(&mut l, 2. * DT);
    assert!(leaves(&l).iter().all(|leaf| !leaf.1));
    tick(&mut l, 4.);
    for (now, before) in leaves(&l).iter().zip(&closed) {
        assert!(now.1 && (now.2 - before.2).norm() < 0.01);
    }
}

/// The BlastDoor Animator lowers its colliders when the door shuts.
#[tokio::test]
async fn blast_doors_close_their_colliders() {
    // Only the Christmas surface has BlastDoors.
    let mut l = Lobby::new(1, Default::default()).await;
    l.world.holiday = crate::Holiday::Christmas;
    l.world.generate_layout(&mut l.server, 1);
    assert_eq!(l.world.warhead.blast_doors.len(), 3);
    let positions = |l: &mut Lobby, shut: bool| {
        for (.., door) in &mut l.world.warhead.blast_doors {
            door.set(!shut);
        }
        for _ in 0..600 {
            l.world.update_blast_doors(DT);
        }
        let scene = &l.world.layout.scene;
        scene.colliders.iter().map(|(h, c)| (h, *c.translation())).collect::<crate::HashMap<_, _>>()
    };
    let open = positions(&mut l, false);
    let shut = positions(&mut l, true);
    let moved = open.iter().filter(|(h, p)| (shut[h] - **p).norm() > 0.5).count();
    assert!(moved > 0 && moved < 40, "{moved}");
}

#[tokio::test]
async fn a_surface_pass_works_once_and_vanishes() {
    let mut l = facility(1).await;
    let a = l.players[0];
    l.set_role(a, Role::Scientist);
    let w = &mut l.world;
    let gate = w.doors.list.iter().position(|d| d.policy.required == flags::EXIT_GATES || d.policy.check(2) && d.policy.required != 0).unwrap();
    w.door_set_target(gate, false);
    let serial = w.server_add_item(&mut l.server, a, ItemType::SurfaceAccessPass).unwrap();
    w.cmd_select_item(&mut l.server, a, serial);
    let (ok, callback) = w.door_permissions(a, gate);
    assert!(ok);
    let requester = w.door_requester(gate);
    w.permission_used(&mut l.server, callback, false, &requester);
    assert!(w.door_permissions(a, gate).0);
    w.permission_used(&mut l.server, callback, true, &requester);
    assert!(!w.door_permissions(a, gate).0);
    w.update_kept_items(&mut l.server, 2.3);
    assert!(w.inventory(a).unwrap().items.get(serial).is_some());
    w.update_kept_items(&mut l.server, 0.1);
    assert!(w.inventory(a).unwrap().items.get(serial).is_none());
}

#[tokio::test]
async fn blasts_reach_doors_by_their_colliders() {
    let mut l = Lobby::new(1, Default::default()).await;
    // Other maps may start with a door model whose leaf is set back.
    l.world.generate_layout(&mut l.server, 1);
    let w = &mut l.world;
    let (door, _, forward) = w.breakable_door();
    let at = Vector::from(w.door_position(door)) + Vector::y() * 1.2;
    let side = forward.cross(&Vector::y());
    // The shut leaf is 6 cm thick and 1.4 m wide.
    assert_eq!(w.doors_in_sphere((at + forward * 0.5).into(), 0.45), [0; 0]);
    assert_eq!(w.doors_in_sphere((at + forward * 0.5).into(), 0.5), [door]);
    let probe = |w: &World, at: Vector<f32>| w.leaves_in_box(at.into(), [0.1; 3], rapier3d::na::UnitQuaternion::identity());
    assert_eq!(probe(w, at), [door]);
    assert_eq!(probe(w, at + side * 1.4), [0; 0]);
    // The leaf of a checkpoint is a target of the checkpoint, but it belongs to
    // the sub door for whoever looks in its parents.
    let (sub, d) = w.doors.list.iter().enumerate().find(|(_, d)| d.parent.is_some()).unwrap();
    let (parent, at) = (d.parent.unwrap(), d.position.coords + Vector::y() * 1.2);
    assert_eq!(w.doors_in_sphere(at.into(), 0.3), [parent]);
    assert_eq!(probe(w, at), [sub]);
}

#[tokio::test]
async fn a_thrown_keycard_presses_the_button_it_hits() {
    use crate::{inventory::pickups::Info, layout::geometry::CARD_BUTTON};
    let mut l = Lobby::new(1, Default::default()).await;
    l.world.generate_layout(&mut l.server, 1);
    let scene = &l.world.layout.scene;
    let buttons: Vec<_> = scene.colliders.iter().filter(|(_, c)| c.user_data & CARD_BUTTON != 0).map(|(h, _)| h).collect();
    assert!(buttons.len() > 40, "{}", buttons.len());
    let owned: Vec<_> = buttons.iter().filter_map(|&h| Some((h, l.world.card_button_door(h)?))).collect();
    assert!(owned.len() * 10 > buttons.len() * 9, "{} of {}", owned.len(), buttons.len());
    // A breakable door that a janitor cannot open.
    let &(button, i) = owned
        .iter()
        .find(|&&(_, i)| {
            let d = &l.world.doors.list[i];
            d.kind == Kind::Breakable && !d.policy.check(keycard_levels(1, 1, 1)) && d.vars.locks == 0 && !d.vars.target
        })
        .unwrap();
    for _ in 0..100 {
        l.world.update_doors(DT);
    }
    let center = l.world.layout.scene.colliders[button].compute_aabb().center().coords;
    let door = l.world.doors.list[i].position.coords;
    let forward = l.world.doors.list[i].forward;
    let side = (center - door).dot(&forward).signum() * forward;
    let throw = |l: &mut Lobby, kind: ItemType| {
        let info = Info { kind, serial: 700, weight: 0.05, flags: 0 };
        let from = center + side * 0.5;
        let net = l.world.spawn_pickup(&mut l.server, info, from.into(), [0., 0., 0., 1.], |_| {}).unwrap();
        l.world.inventory.pickups.bodies.get_mut(&net).unwrap().velocity = side * -8.;
        for _ in 0..8 {
            l.world.update_pickups(&mut l.server, DT);
        }
        l.world.destroy_pickup(&mut l.server, net);
        l.world.doors.list[i].vars.target
    };
    assert!(!throw(&mut l, ItemType::KeycardJanitor));
    assert!(!throw(&mut l, ItemType::KeycardChaosInsurgency));
    l.world.door_set_locks(i, 8);
    assert!(!throw(&mut l, ItemType::KeycardO5));
    l.world.door_set_locks(i, 0);
    assert!(throw(&mut l, ItemType::KeycardO5));
}

/// World::update_doors for one door only.
fn step_door(l: &mut Lobby, i: usize) {
    l.world.update_door(i, DT);
    l.world.animate_door(i, DT);
    l.world.layout.scene.settle();
    l.world.refresh_door_collision(i);
}
/// A lobby whose first player stands in an open, idle HCZ BulkDoor.
async fn bulk_door(role: Role, crush_players: bool) -> (Lobby, u32, usize) {
    let config = sl_config::GameConfig { spawn_protect_enabled: false, crush_players, ..Default::default() };
    let mut l = Lobby::new(1, config).await;
    l.world.generate_layout(&mut l.server, 1);
    let a = l.players[0];
    l.set_role(a, role);
    let i = l.world.doors.list.iter().position(|d| d.cfg.crusher.is_some()).unwrap();
    l.world.door_set_target(i, true);
    // DoorVariant._existenceCooldown, then the opening.
    for _ in 0..800 {
        step_door(&mut l, i);
    }
    assert_eq!(l.world.doors.exact(i), 1.);
    let at = l.world.doors.list[i].position + Vector::y();
    l.server.identity_mut(a).unwrap().position = at.coords.into();
    l.drain();
    (l, a, i)
}
/// Runs the door and the hazards, returning how often the DeathCollider was on.
fn crush(l: &mut Lobby, i: usize, seconds: f32) -> usize {
    let ids = l.world.hub_ids();
    let mut enabled = 0;
    for _ in 0..(seconds / DT).round() as usize {
        step_door(l, i);
        enabled += usize::from(l.world.doors.crushing(i));
        l.world.update_hazards(&mut l.server, &ids, DT);
    }
    enabled
}
fn role(l: &Lobby, id: u32) -> Role {
    l.world.current_role(id).unwrap().role
}
fn health(l: &Lobby, id: u32) -> f32 {
    l.world.stats(id).unwrap().cur(crate::stats::StatId::Health)
}

#[tokio::test]
async fn a_closing_gate_crushes_a_human() {
    let (mut l, a, i) = bulk_door(Role::ClassD, true).await;
    // Neither the open gate nor the start of its closing hurts.
    assert_eq!(crush(&mut l, i, 0.5), 0);
    l.world.door_set_target(i, false);
    let mut steps = 0;
    while crush(&mut l, i, DT) == 0 {
        assert_eq!(role(&l, a), Role::ClassD);
        steps += 1;
        assert!(steps < 500);
    }
    assert_eq!(role(&l, a), Role::Spectator);
    let conn = l.conn(a);
    let reason = b"Reason: Crushed.";
    let mut told = false;
    while let Some(m) = l.server.pop_outgoing(conn, RELIABLE) {
        told |= m.windows(reason.len()).any(|w| w == reason);
    }
    assert!(told);
}

#[tokio::test]
async fn a_closing_gate_hurts_scps_once_but_spares_scp106() {
    let (mut l, a, i) = bulk_door(Role::Scp0492, true).await;
    let before = health(&l, a);
    l.world.door_set_target(i, false);
    assert!(crush(&mut l, i, 10.) > 1);
    assert_eq!((role(&l, a), before - health(&l, a)), (Role::Scp0492, 200.));
    // The next closing enters the trigger again.
    l.world.door_set_target(i, true);
    crush(&mut l, i, 10.);
    assert_eq!(before - health(&l, a), 200.);

    let (mut l, a, i) = bulk_door(Role::Scp106, true).await;
    let before = health(&l, a);
    l.world.door_set_target(i, false);
    assert!(crush(&mut l, i, 10.) > 1);
    assert_eq!((role(&l, a), health(&l, a)), (Role::Scp106, before));
}

#[tokio::test]
async fn opening_shut_and_pried_gates_do_not_crush() {
    let (mut l, a, i) = bulk_door(Role::ClassD, true).await;
    let inside = l.server.identity(a).unwrap().position;
    l.server.identity_mut(a).unwrap().position = [0., 5000., 0.];
    l.world.door_set_target(i, false);
    assert!(crush(&mut l, i, 10.) > 1);
    l.server.identity_mut(a).unwrap().position = inside;
    assert_eq!(crush(&mut l, i, 1.), 0);
    l.world.door_set_target(i, true);
    assert_eq!(crush(&mut l, i, 10.), 0);
    assert_eq!(l.world.doors.exact(i), 1.);
    // PryableDoor.IsBeingPried for the whole closing.
    let d = &mut l.world.doors.list[i];
    (d.pried, d.pry_cooldown) = (true, 60.);
    l.world.door_set_target(i, false);
    assert_eq!(crush(&mut l, i, 10.), 0);
    assert!(l.world.doors.exact(i) < 0.035);
    assert_eq!(role(&l, a), Role::ClassD);
}

#[tokio::test]
async fn crush_players_disables_the_crusher() {
    let (mut l, a, i) = bulk_door(Role::ClassD, false).await;
    l.world.door_set_target(i, false);
    crush(&mut l, i, 10.);
    assert!(l.world.doors.exact(i) < 0.035);
    assert_eq!(role(&l, a), Role::ClassD);
}

/// The garage door between the break room of Gate B and the surface, whose lowest panel ends at
/// these heights in the original.
#[tokio::test]
async fn garage_doors_move_like_the_original() {
    let mut l = Lobby::new(1, Default::default()).await;
    l.world.generate_layout(&mut l.server, 1);
    for _ in 0..240 {
        l.world.update_doors(DT);
    }
    let i = l.world.doors.list.iter().position(|d| (d.position.x + 6.7677).abs() < 0.01 && (d.position.z - 5.537).abs() < 0.01).unwrap();
    let bottom = |l: &Lobby| {
        let d = &l.world.doors.list[i];
        let (instance, _) = d.driver.posed().unwrap();
        let scene = &l.world.layout.scene;
        let leaves = scene.rigged(&super::super::geometry::slot(instance, &d.root));
        leaves.map(|h| scene.colliders[h].compute_aabb().mins.y).fold(f32::MAX, f32::min)
    };
    let mut run = |open: bool| -> Vec<f32> {
        l.world.door_set_target(i, open);
        (0..(6. / DT) as usize).map(|_| { l.world.update_doors(DT); bottom(&l) }).collect()
    };
    // It lifts from 302.85 to 305.04 within two seconds, while a player is about to run through.
    let opening = run(true);
    let reaches = |height: f32| opening.iter().position(|&y| y >= height).unwrap() as f32 * DT;
    let took = reaches(305.04) - reaches(302.85);
    assert!((took - 2.).abs() < 0.2, "{took}");
    let closing = run(false);
    for (time, height) in [(4.034, 302.744), (4.25, 302.70), (4.5, 302.64), (5., 302.62)] {
        let y = closing[(time / DT) as usize - 1];
        assert!((y - height).abs() < 0.02, "{time} s: {y}, not {height}");
    }
}
