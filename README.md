<p align="center">
  <img src="assets/banner.svg" alt="rust-sl: an SCP: Secret Laboratory dedicated server, rewritten in Rust" width="100%">
</p>

<p align="center">
  <a href="https://github.com/rustsl-labs/rust-sl/releases/latest"><img alt="Latest release" src="assets/badges/release.svg"></a>
  <a href="https://github.com/rustsl-labs/rust-sl/actions/workflows/release.yml"><img alt="Release build" src="https://github.com/rustsl-labs/rust-sl/actions/workflows/release.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="License: CC BY-NC-SA 4.0" src="assets/badges/license.svg"></a>
  <img alt="SCP:SL 15.0" src="assets/badges/scpsl.svg">
  <img alt="Made in Brazil" src="assets/badges/made-in-brazil.svg">
</p>

# rust-sl: an SCP: Secret Laboratory server in Rust

**rust-sl** is a from-scratch reimplementation of the **SCP: Secret Laboratory** (SCP:SL) dedicated
server in Rust. It speaks the same wire protocol as the official server (LiteNetLib transport,
Mirror messages, central authentication), so the **unmodified game client** connects to it as
if it were the real thing.

The official server is a headless Unity build. rust-sl rebuilds each layer from the decompiled
C# and the game's own assets: transport, serialization, authentication, configuration, map
generation, physics and game logic.

On the same 2-vCPU machine with 100 dummies moving and shooting, rust-sl runs at
**55.8 frames/s** where the official server drops to **3.4**. It also uses about an eighth of
the memory and starts in under a second. [Full benchmark →](#performance)

> [!IMPORTANT]
> rust-sl is an independent project and is not affiliated with or endorsed by Northwood Studios.
> It ships no game files. The data in [`data/`](data/) is extracted from a local install of the
> dedicated server with the tools in [`tools/asset-dump/`](tools/asset-dump/).
>
> Something is broken on a rust-sl server? [Report it here](https://github.com/rustsl-labs/rust-sl/issues),
> not to Northwood. They don't make rust-sl and can't fix it.

## Contents

- [Quick start](#quick-start)
- [Public server list](#public-server-list)
- [Plugins](#plugins)
- [Status](#status)
- [Performance](#performance)
- [Architecture](#architecture)
- [Building from source](#building-from-source)
- [Known limitations](#known-limitations)
- [Special thanks](#special-thanks)
- [License](#license)

## Quick start

You need a local install of the **SCP: Secret Laboratory Dedicated Server** from Steam (app
`996560`). rust-sl reads its `ConfigTemplates` and is a drop-in replacement for its executable.

1. Download the archive for your platform from the [latest release](https://github.com/rustsl-labs/rust-sl/releases/latest).
2. Run it from inside the dedicated server folder, with the same arguments as the original:

```sh
cd "<SCP Secret Laboratory Dedicated Server>"
/path/to/sl-server -port7777
```

| Argument | Effect |
|---|---|
| `-port<N>` | UDP port (required) |
| `-appdatapath <dir>` | data folder, instead of `%AppData%/SCP Secret Laboratory` |
| `-configpath <dir>` | configuration folder |
| `-console<port>` | attach to the console of `overseer` or LocalAdmin (colored output, status codes, commands) |
| `-id<pid>` | exit when that process (the launcher) exits |
| `-heartbeat` | send the launcher a heartbeat every 5 seconds |
| `-disableconfigvalidation` | skip validating configs against the templates |
| `-txbuffer` / `-rxbuffer` | socket buffer sizes |

### Overseer

Release archives also ship `overseer`, a launcher that takes the place of the original LocalAdmin. It
starts `sl-server`, shows its console in color, forwards the commands you type, writes a log to
`OverseerLogs/`, and restarts the server if it crashes, stops responding or asks for a
restart. `quit` stops the server and exits.

```sh
cd "<SCP Secret Laboratory Dedicated Server>"
/path/to/overseer 7777
```

Run `overseer --help` for the options. Arguments after `--` go to `sl-server` unchanged.

Logging goes through `tracing`. For example, `RUST_LOG=info,fpc=debug` also logs why position
updates were rejected or corrected.

## Public server list

A rust-sl server can be on the public server list, with the same commands as the official one.
Northwood decides who gets on it, so your server has to follow
[their rules](https://scpslgame.com/CSG.pdf) and be reachable from the internet.

1. Set `contact_email` in `config_gameplay.txt` and restart the server.
2. Type `!verify static` in its console, or `!verify dynamic` if your IP address changes.
3. After a few minutes the console shows a link. Open it and accept Northwood's rules. The link
   contains your token, so don't share it.

The verification counts for your IP address, not for one port. Keep a copy of `verkey.txt`: if you
lose it, only Northwood can give you a new one.

rust-sl always tells the list that it is a modded server. Try yours with some players first:
Northwood can take a server off the list if people can't play on it.

> [!IMPORTANT]
> Is your server verified already? rust-sl uses the same `verkey.txt` as the official server, so it
> is on the list as soon as it starts. `!private` hides it and `!public` shows it again.

## Plugins

Plugins are made with **Patina**, the plugin API of rust-sl, in Rust or in C# (experimental). The
server needs no .NET for either. In Rust they are native libraries that run inside the server and use safe code only:

```rust
fn enable(config: Config, hooks: &mut Hooks<Self>) -> Result<Self> {
    hooks.on(|_, e: &mut PlayerHurting| {
        if e.player.role() == RoleTypeId::Tutorial {
            e.cancel();
        }
    });
    hooks.command(Command::new("lights").permission("lights.use"), |_, _| {
        map::black_out(None, 10.);
        Ok("Lights out.".into())
    });
    Ok(Self { config })
}
```

In C# they are compiled to WebAssembly, so one file runs on Windows and Linux and a plugin that
crashes does not take the server with it:

```csharp
public class Lights : Plugin
{
    public override void OnEnable()
    {
        Events.PlayerHurting += e =>
        {
            if (e.Player.Role == RoleTypeId.Tutorial) e.Cancel();
        };
        Commands.Add(new Command("lights") { Permission = "lights.use" }, _ =>
        {
            Map.BlackOut(null, 10);
            return "Lights out.";
        });
    }
}
```

Patina has about 300 events, most of which can be cancelled or changed, and functions for players,
items, doors, lifts, rooms, toys, the round, the warhead, C.A.S.S.I.E., respawn waves, SCP-914 and
more. Plugins get commands with permissions, settings files, timers, background tasks and entries in
the settings menu of the players. Drop the file in `RustSL/plugins/<port>` and restart, or use
`plugins reload`.

[`docs/PLUGINS.md`](docs/PLUGINS.md) explains how to install plugins and how to write them in Rust,
and [`docs/PLUGINS-CSHARP.md`](docs/PLUGINS-CSHARP.md) how to do it in C#. There is a complete
example [in Rust](plugins/example/src/lib.rs) and the same one [in C#](sdk/csharp/Example/Example.cs).

## Status

Everything below is implemented and reviewed against the decompiled source. What is missing is
under [Known limitations](#known-limitations), and the per-subsystem details are in
[`docs/STATUS.md`](docs/STATUS.md).

| Area | Covers |
|---|---|
| Networking | LiteNetLib (6 channels, fragmentation, A2S), Mirror runtime, central auth, preauth |
| Players | connection, bans, mutes, whitelist, reserved slots, Remote Admin, dummies, admin toys |
| Operation | server console, Query server, server logs, round metrics, UPnP port forwarding, public server list, plugins in Rust and C# |
| World | map generation, doors that crush, lifts, SCP-914, lockers, lighting, generators, intercom, phones, CASSIE, tesla gates, pocket dimension, warhead, decontamination |
| Gameplay | all roles and damage handlers, first-person movement, ragdolls, respawn waves |
| SCPs | 049, 049-2, 079, 096, 106, 173, 939, 953, 1507, 3114 |
| Items | every firearm, animated hitboxes with lag compensation, PhysX pickups, all usable SCP items, holiday content |

## Performance

rust-sl v1.2.0 against the official dedicated server (`15.0.0-public-beta-2`) on the same VPS,
with the same configuration, the same map seed and the same scripted load. Every dummy walks,
shoots, uses items and uses SCP abilities at once. Each value is the mean of two runs.

| Players | Server | Frames/s (target 60) | p95 frame time | CPU mean / p95 | Memory (RSS) |
|--:|---|--:|--:|--:|--:|
| 0 | official | 59.8 | 18 ms | 81% / 88% | 1,514 MB |
|   | **rust-sl** | **60.0** | 18 ms | **7% / 10%** | **217 MB** |
| 10 | official | 47.2 | 31 ms | 127% / 130% | 1,564 MB |
|   | **rust-sl** | **59.9** | 19 ms | 18% / 23% | 227 MB |
| 25 | official | 22.6 | 68 ms | 123% / 127% | 1,595 MB |
|   | **rust-sl** | **60.0** | 20 ms | 32% / 39% | 229 MB |
| 50 | official | 9.5 | 158 ms | 118% / 122% | 1,683 MB |
|   | **rust-sl** | **59.8** | 22 ms | 53% / 63% | 231 MB |
| 100 | official | 3.4 | 435 ms | 115% / 118% | 1,849 MB |
|   | **rust-sl** | **55.8** | 27 ms | 74% / 89% | 235 MB |

|   | official | rust-sl |
|---|--:|--:|
| Startup to "Waiting for players" (median of 10) | 21.4 s | 0.75 s |
| Size on disk | 675 MB (install) | 58 MB (executable) |

100% CPU is one full core, and the VPS has two. From 10 players up the official server is
saturated and its CPU stops climbing, so compare frame rates there.

<details>
<summary><b>Methodology and caveats</b></summary>

**Hardware.** KVM VPS, 2 vCPU Xeon E5-2680 v4 @ 2.40 GHz, 3.8 GB RAM, Ubuntu 26.04. Only one
server ran at a time.

**Load.** In every ten dummies there are five shooters, one Class-D with medkits, one scientist
and three SCPs, all in god mode. They are told to walk at 2.5 m/s, turn, jump, fire six-second
bursts, reload, heal and attack. Both servers confirmed the same number of actions in every run
(84,269 at 100 players).

**Measurement.** Each run has 30 s standing and 90 s under load, or 60 s idle with no players.
CPU and memory are sampled from `/proc` once per second. Frames are counted one by one, with a
LabAPI plugin on the official server and a uprobe on rust-sl. The official `tps` command
reported 50 in every run, even at 3 frames/s, so it was not used.

**Caveats.**
- Dummies have no network connection. The cost of serializing and sending state to real
  clients, which grows with the number of observers, is not measured on either server.
- `dummy action` commands have a cost of their own that real clients don't generate.
- Dummies can't throw grenades on either server, so the load has no explosions.
- This is two runs on one VPS with one seed, and the official server was measured the day
  before rust-sl v1.2.0. rust-sl does not hold 60 frames/s at 100 players.

To reproduce on a clean Ubuntu machine, as root:

```sh
tools/bench/setup.sh sl-server-v1.2.0-x86_64-unknown-linux-gnu.tar.gz
tools/bench/run_all.sh results
python3 tools/bench/report.py results
```

</details>

## Architecture

```
                ┌──────────────────────────────────────────────┐
                │                 sl-server                    │  binary: args, startup,
                │   main loop · central · preauth · A2S        │  replaces Unity's player loop
                └───────────────┬──────────────────────────────┘
                                │
          ┌─────────────────────┼─────────────────────┐
          ▼                     ▼                     ▼
   ┌─────────────┐       ┌─────────────┐       ┌─────────────┐
   │   sl-game   │       │  sl-config  │       │   sl-auth   │
   │ game logic, │       │ YamlConfig, │       │ ECDSA,      │
   │ map, roles, │       │ GameConfig  │       │ central key,│
   │ movement    │       │             │       │ preauth     │
   └──────┬──────┘       └─────────────┘       └─────────────┘
          ▼
   ┌─────────────┐       ┌─────────────┐       ┌─────────────┐
   │   sl-core   │──────▶│  sl-mirror  │──────▶│  sl-netlib  │
   │ server-side │       │ writer and  │       │ LiteNetLib  │
   │ Mirror      │       │ reader,     │       │ protocol 13,│
   │ runtime     │       │ batching    │       │ UDP         │
   └─────────────┘       └─────────────┘       └─────────────┘
```

| Crate | Role | Original counterpart |
|---|---|---|
| [`sl-netlib`](crates/sl-netlib) | LiteNetLib transport: connections, channels, ACKs, merging, fragmentation, ping, A2S | `LiteNetLib4Mirror` |
| [`sl-mirror`](crates/sl-mirror) | Mirror wire format: `NetworkWriter`/`NetworkReader`, compression, batching, stable IDs | `Mirror` |
| [`sl-core`](crates/sl-core) | Server-side Mirror runtime: connections, spawning, observers, SyncVars, RPCs, authority | `NetworkServer`, `NetworkIdentity` |
| [`sl-auth`](crates/sl-auth) | Preauth, ECDSA signatures, central server key, bans, rate limiting | `CentralAuth`, `CustomLiteNetLib4MirrorTransport` |
| [`sl-config`](crates/sl-config) | `YamlConfig`, the dedicated server folder layout, `config_gameplay.txt` | `GameCore.ConfigFile` |
| [`sl-physics`](crates/sl-physics) | PhysX 4.1 scene for capsules, queries, ragdolls and pickups | Unity physics |
| [`sl-game`](crates/sl-game) | Everything else: players, permissions, map, roles, movement, items, SCPs | `Northwood.SCPSL` |
| [`sl-server`](crates/sl-server) | The binary: arguments, startup sequence, main loop, shutdown | `ServerStatic`, `CustomNetworkManager` |
| [`sl-plugin`](crates/sl-plugin) | Patina, the plugin API: events, handles, commands, timers | `LabApi` |
| [`sl-plugins`](crates/sl-plugins) | Loads the plugins, native and in WebAssembly, and runs their handlers | `LabApi.Loader` |
| [`sl-csharp`](crates/sl-csharp) | Writes the C# side of Patina, whose SDK is in [`sdk/csharp`](sdk/csharp) | |

The project follows four rules:
- **Wire compatibility is exact.** Message IDs, field order, dirty masks, channels and timings
  match the original byte for byte. If the original client can tell the difference, it's a bug.
- **Data comes from the assets.** Prefab values, asset IDs, room layouts, colliders and spawn
  points are extracted from the game files, never guessed.
- **Client input is untrusted.** Nothing a client sends can panic the server, and everything
  from the network is bounds-checked.
- **Code traces back to the source.** Doc comments name the original C# member each piece
  implements.

Confirmed protocol details are in [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md).

## Building from source

Requires stable Rust and a C++ compiler (MSVC on Windows). `sl-physics` builds PhysX 4.1.1
from source, with [some changes](vendor/physx-sys/RUST-SL.md) to move players like
Unity's 4.1.2 does, and in less time. The map colliders in `data/geometry.bin` are embedded
in the executable.

```sh
cargo build --release
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

Tests cover the wire format, the handshake, authentication, map generation (including spawn
sequence digests for fixed seeds), roles, movement, items, SCP abilities, and clients that send
garbage.

### Regenerating the data

[`data/`](data/) holds what the server needs from the Unity assets: `NetworkManager` values,
the 1,229 `NetworkIdentity` prefabs and their asset IDs, the Facility scene identities, room
layouts, colliders, hitboxes, animators and spawn points. To regenerate it from a local install:

```sh
python -m venv .venv && .venv/bin/pip install -r tools/asset-dump/requirements.txt
for script in dump layout bounds roles reflection hitboxes animators items scp914 toys; do
  .venv/bin/python "tools/asset-dump/$script.py" "<install>/SCPSL_Data"
done
```

The file formats are described in [`data/README.md`](data/README.md).

## Known limitations

- **LabAPI and EXILED plugins don't load.** They are .NET assemblies made for the official
  server. rust-sl has its own plugin API, [Patina](#plugins), for Rust and C#.
- **Look-at and hand IK** on hitboxes use an in-house solver, because Unity's is closed source.
- **PhysX version.** rust-sl builds PhysX 4.1.1 and the game uses 4.1.2. Of 9 million recorded
  moves all over the map, 0.05% end more than a centimeter from where the original server puts them.
- **Holiday content** follows the original holiday checks and is off in the stock 15.0 build.
  It has only been exercised by automated tests.

Found a difference from the official server? Please [open an issue](https://github.com/rustsl-labs/rust-sl/issues)
with the steps to reproduce it.

## Special thanks

- **[Unbistrackted](https://github.com/Unbistrackted)** - For giving me the original idea of rewriting SL Server Code in Rust.
- **[NotZer0Two](https://github.com/NotZer0Two)** - For the idea of supporting plugins in C# through WebAssembly.
- **Hubert Moszka** - For creating SCP:SL.

## License

The original work in this repository is Copyright © 2026 [TryPr0x](https://trypr0x.lol) and
licensed under [CC BY-NC-SA 4.0](https://creativecommons.org/licenses/by-nc-sa/4.0/). You may use,
modify and share it for non-commercial purposes with attribution, and derivatives must use the
same license. See [`LICENSE`](LICENSE).

Patina in [`crates/sl-plugin`](crates/sl-plugin), its C# SDK in [`sdk`](sdk) and the example
in [`plugins/example`](plugins/example) are under [0BSD](crates/sl-plugin/LICENSE) instead, which
asks for nothing, not even credit. [`vendor/physx-sys`](vendor/physx-sys) keeps its own licenses, which are
in its folder.

Neither license covers what comes from the game:

- **Data.** The files in [`data/`](data/) are extracted from the SCP: Secret Laboratory dedicated
  server by Northwood Studios and converted to other formats. Most of the game's assets are under
  [CC BY-SA 3.0](https://creativecommons.org/licenses/by-sa/3.0/), and the `license.txt` of the
  game lists the exceptions. Those terms apply to the data, not the ones above.
- **Code.** The source code of the original server is Copyright © Hubert Moszka Northwood, all
  rights reserved. rust-sl follows its decompiled logic, and nothing here grants rights to it.
  Northwood keeps the copyright to whatever in rust-sl derives from it.

<sub>SCP: Secret Laboratory is a trademark of Northwood Studios. This project is not affiliated
with or endorsed by Northwood Studios.</sub>
