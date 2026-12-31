# Architecture

rust-sl reimplements the SCP: Secret Laboratory 15.0 dedicated server. Behaviour is taken from
the decompiled game assemblies (mostly `Northwood.SCPSL`, `Mirror` and `LiteNetLib4Mirror`) and
from values extracted from the game's assets (see [`data/README.md`](../data/README.md)).

## Crates

| Crate | Role | Original counterpart |
|---|---|---|
| `sl-netlib` | LiteNetLib protocol: UDP, channels, ACKs, merging, fragmentation, MTU, A2S | `LiteNetLib4Mirror/LiteNetLib*` |
| `sl-mirror` | Mirror wire format: `NetworkWriter`/`NetworkReader`, compression, batching, message IDs | `Mirror` |
| `sl-core` | Server-side Mirror runtime: connections, spawning, observers, SyncVars, RPCs | `NetworkServer`, `NetworkIdentity` |
| `sl-auth` | Preauth (challenge, ECDSA, bans, whitelist, rate limiting) and central auth | `CustomLiteNetLib4MirrorTransport`, `CentralAuth` |
| `sl-config` | Config files and the dedicated server folder layout | `GameCore.ConfigFile` |
| `sl-physics` | PhysX 4.1 scene for capsules, queries, ragdolls and pickups | Unity physics |
| `sl-game` | Game logic: roles, SCPs, items, rounds, warhead, decontamination and the rest | `Northwood.SCPSL` |
| `sl-server` | The binary: arguments, startup, main loop, wiring | `CustomNetworkManager`, `ServerConsole` |
| `sl-plugin` | The SDK of plugins: events, handles, commands, timers, settings | `LabApi` |
| `sl-plugins` | Loads plugin libraries and runs their handlers | `LabApi.Loader` |

## Plugins

The plugin API is called Patina, and [`PLUGINS.md`](PLUGINS.md) is the guide for authors. This is how it
works inside.

Rust has no stable ABI, so a plugin and the server only share C functions and bytes. A plugin
exports one static, `RUSTSL_PLUGIN`, with the functions that create, call and destroy it. Events,
calls and answers cross the border encoded with `postcard`.

- **Events.** The macros `tell!`, `allowed!` and `ask!` in `sl-game/src/plugins.rs` show an event
  to the plugins. They first look at a table of the events somebody listens to, so the others cost
  one lookup. An event has a number made from its name and its fields; a server and a plugin that
  disagree about one event still work with all others.
- **Calls.** A handle is a number, like a `netId` or a serial. Questions run at once on
  `plugins::Access`. Changes wait in a queue until the game is done with what it is doing, because
  a handler that kills a player in the middle of a shot would pull the floor from under it.
- **Watched events.** Some changes have no single place in the code, like entering a room.
  `plugins/watch.rs` compares them with the last frame, and only if a plugin listens.
- **Unsafe code** is in `sl_plugin::abi` and `sl-plugins`. The game itself forbids it.

`tools/plugin-events.py` runs the tests of `sl-game` with a plugin that listens to everything, and
then cancels every event in turn to see that what comes after it does not happen.

## What a frame leaves out

With 100 players there are 9,900 pairs of somebody who looks and somebody who is looked at, and some
thousand objects, sixty times a second. Most of that did not change since the last frame, and a frame
spends as little as possible on it:

- **Things at rest.** Doors and lockers are in `Sleepers` (`sl-game/src/sleepers.rs`). One that has
  nothing left to do sleeps until somebody borrows it to change it, with `list[i]`. `quiet` is for the
  update itself, which decides at its end who comes to rest. `Touched` (`touched.rs`) counts how
  often its value may have been changed, so whoever depends on it can tell whether to look again.
  Pickups and ragdolls are in one.
- **Players who see each other.** `movement.rs` compares a viewer with the whole `Crowd` at once, in
  lists the compiler turns into vector instructions, and goes on with those about whom there is news.
- **Moves.** `sl-physics` tells every controller in which boxes static shapes changed. Only what is near
  a player makes PhysX collect his surroundings again.
- **Objects.** `EntityStore::changed` names the objects with changes, and `Server` asks no others.
- **Messages.** Everything of a frame leaves at its end, with `NetHandle::end_frame`, in as few datagrams
  as it fits in. The thread of the game does that itself. Another one only takes over when it is late.
- **First times.** `sl_game::prepare` reads and cooks in the background, right after the start, what a
  frame would otherwise have to wait for.

[`tools/rounds`](../tools/rounds) plays rounds that can be repeated and shows whether a change to any of
this changes what the players get.

## Protocol reference

### LiteNetLib

- `ProtocolId` is 13.
- The first header byte holds the packet property in bits 0–4, the connection number in bits 5–6
  and the fragmented flag in bit 7.
- Mirror channels map to LiteNetLib delivery methods as configured on the `Loader` prefab
  (`data/network_manager.json`). There are six channels:

  | Channel | Delivery method |
  |--:|---|
  | 0 | ReliableOrdered |
  | 1 | Unreliable |
  | 2 | Sequenced |
  | 3 | ReliableSequenced |
  | 4 | ReliableUnordered |
  | 5 | ReliableOrdered |

  The LiteNetLib channel ID is `channelNumber * 4 + deliveryMethod`.
- Transport settings from the prefab:

  | Setting | Value |
  |---|--:|
  | Port | 7777 |
  | `updateTime` | 5 ms |
  | `pingInterval` | 1000 ms |
  | `disconnectTimeout` | 5000 ms |
  | `reconnectDelay` | 1200 ms |
  | `maxConnectAttempts` | 22 |

- LiteNetLib `NetDataWriter` strings are a `u16` of byte length + 1, with 0 meaning empty.

### Mirror

- **Connection ID:** the LiteNetLib peer ID + 1.
- **Message ID:** `(ushort) GetStableHashCode(typeof(T).FullName)`. The hash is
  `h = 23; for each UTF-16 char c: h = h * 31 + c`, with `i32` wrapping arithmetic.
- **Batches:** an `f64` little-endian timestamp, then repeated `[VarUInt length][message]`. Each
  message is a `u16` ID followed by its payload.
- **Strings:** a `u16` of byte length + 1, with 0 meaning `null`.
- **Byte arrays** (`WriteBytesAndSize`): a `u32` of count + 1, with 0 meaning `null`.
- **Player prefab:** asset ID `3816198336`, with 24 `NetworkBehaviour`s (see
  `data/prefabs.json`).

### Authentication

- The version check expects major 15, minor 0, revision 0 (`GameCore/Version.cs`).
- Preauth tokens are signed with SHA-256 with ECDSA, over the UTF-8 string
  `"{userId};{flags};{region};{expiration}"`. They are verified with the central server's
  public key (PEM).
