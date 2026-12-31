//! SCP: Secret Laboratory dedicated server (15.0.0 public beta), wire compatible with the
//! unmodified client. Startup follows `ServerStatic.Awake` -> `ServerInitializer.StartServer`
//! -> `CreateLobby`; the main loop plays the role of the Unity player loop.
mod app;
mod args;
mod central;
mod idle;
mod localadmin;
mod logs;
mod preauth;
mod query;
mod reports;
mod scene;
mod serverlist;
mod settings;
mod shared;
mod upnp;

use app::ServerApp;
use sl_game::{Game, RoundEvent, World, VERSION as VERSION_STRING};
use sl_auth::keys::CentralKey;
use sl_core::{Server, ServerConfig};
use sl_netlib::a2s::SteamServerInfo;
use sl_netlib::{NetConfig, NetEvent, NetManager};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{error, info, warn};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// The part of the wait for the next frame that is precise.
const PRECISE_WAIT: Duration = Duration::from_millis(25);

#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    // Before there is another thread or much memory.
    sl_netlib::small_pages();
    run();
}
#[tokio::main]
async fn run() {
    sl_netlib::precise_timers();
    let process_start = Instant::now();
    let filter = tracing_subscriber::EnvFilter::builder()
        .with_default_directive(tracing::Level::INFO.into())
        .from_env_lossy();
    let (console_feed, console_lines) = logs::ConsoleFeed::new();
    let args = args::Args::parse(std::env::args().skip(1).collect());
    // ServerStatic.Awake: ServerOutput.Start comes before the first line.
    let (console_tx, mut console_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let local_admin = args.console_port.map(|port| localadmin::connect(port, args.rx_buffer, args.tx_buffer, console_tx.clone()));
    tracing_subscriber::fmt().with_env_filter(filter).finish().with(console_feed.clone()).with(localadmin::ConsoleLayer).init();
    if let Some(Err(e)) = &local_admin {
        error!("Failed to connect to the LocalAdmin console: {e}");
    }
    let console_exited = std::sync::Arc::new(tokio::sync::Notify::new());
    if let Some(pid) = args.process_id {
        let exited = console_exited.clone();
        std::thread::spawn(move || {
            localadmin::wait_for_exit(pid);
            exited.notify_one();
        });
    }
    info!("SCP Secret Laboratory process started. Creating match...");
    let Some(port) = args.port else {
        if args.port_invalid {
            error!("\"-port\" argument value is not a valid unsigned short integer (0 - 65535). Aborting startup.");
        } else {
            error!("\"-port\" argument is required for dedicated server. Aborting startup.");
            error!("Make sure you are using latest version of LocalAdmin.");
        }
        localadmin::flush();
        std::process::exit(1);
    };

    info!("Game version: {VERSION_STRING}");
    info!("Loading configs...");
    let mut cfg = settings::Settings::load(&args, port);
    info!("Config files loaded from {}", cfg.config_dir.display());

    let shared = shared::Shared::new(idle::IdleMode::new(cfg.idle_enabled, cfg.idle_time, cfg.idle_preauth_time, cfg.idle_tickrate));
    cfg.apply_lists(&shared);

    // ServerConsole.RunRefreshPublicKey (CustomNetworkManager.Start).
    let central = central::Central::from_args(&args.raw, &cfg.app_folder);
    let key = Arc::new(CentralKey::default());
    let test_central = central.test;
    // ServerConsole.PortToReport.
    let list_port = if cfg.game.server_list_port_override == 0 { port } else { cfg.game.server_list_port_override };
    let (list_tx, mut list_rx) = tokio::sync::mpsc::unbounded_channel();
    let token_path = sl_config::paths::application_data().join("SCP Secret Laboratory").join("verkey.txt");
    let server_list = serverlist::ServerList::new(central.clone(), token_path, shared.clone(), list_port, list_tx);
    let list_central = central.clone();
    let ip_url = format!("{}ip.php", central.standard_url());
    let report_url = format!("{}ingamereport.php", central.standard_url());
    tokio::spawn(central::refresh_public_key(central, cfg.app_folder.clone(), sl_auth::preauth::VERSION.major, key.clone()));

    info!(
        "{}",
        if cfg.preauth.online_mode {
            "Online mode is ENABLED."
        } else {
            "Online mode is DISABLED - SERVER CANNOT VALIDATE USER ID OF CONNECTING PLAYERS!!! Features like User ID admin authentication won't work."
        }
    );
    info!("Starting server...");
    if key.get().is_none() && cfg.preauth.online_mode {
        info!("Central server public key is not loaded. Waiting...");
        while key.get().is_none() {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        info!("Continuing server startup sequence...");
    }

    // ServerInitializer.CreateLobby.
    let mut query = if cfg.game.enable_query {
        Some(query::QueryServer::start(&cfg.game, port))
    } else {
        info!("Query port disabled in config!");
        None
    };

    // A2S_INFO (SteamServerInfo).
    let a2s = Arc::new(parking_lot::RwLock::new(SteamServerInfo {
        server_name: cfg.server_name.clone(),
        version: VERSION_STRING.into(),
        max_players: cfg.preauth.slots as i32,
        server_port: port,
        ..Default::default()
    }));
    let a2s_reader = a2s.clone();
    let net_cfg = NetConfig {
        bind_v4: cfg.ipv4_bind,
        bind_v6: Some(cfg.ipv6_bind),
        port,
        a2s_info: Some(Arc::new(move || a2s_reader.read().serialize())),
        ..Default::default()
    };
    info!("Server starting at {} / {} port {port}", cfg.ipv4_bind, cfg.ipv6_bind);
    let (net, mut events) = match NetManager::start(net_cfg).await {
        Ok(v) => v,
        Err(e) => {
            error!("Failed to start transport: {e}");
            std::process::exit(1);
        }
    };

    if cfg.game.forward_ports {
        tokio::spawn(upnp::forward_port(cfg.ipv4_bind, port));
    }

    let preauth_tx = preauth::spawn(cfg.preauth.clone(), shared.clone(), key.clone(), net.clone());

    let mut srv = Server::new(
        net.clone(),
        ServerConfig {
            bind_address: (cfg.ipv4_bind, port).into(),
            max_connections: cfg.max_connections,
            ..Default::default()
        },
    );
    let world = World::new(cfg.game.clone(), shared.preauth.clone(), key.clone())
        .with_auth_policy(test_central, shared.clone())
        .with_ticket_path(cfg.ticket_path.clone())
        .with_command_bindings(&std::fs::read_to_string(cfg.app_folder.join("cmdbinding.txt")).unwrap_or_default())
        .with_shared_roles(&cfg.roles, &cfg.sharing, &cfg.groups, &cfg.members);
    let world = match &local_admin {
        Some(Ok(buffers)) => world.with_tcp_console(*buffers),
        _ => world,
    };
    let mut world = world;
    if let Err(e) = std::thread::Builder::new().name("preparing".into()).spawn(sl_game::prepare) {
        warn!("Nothing is prepared ahead: {e}");
    }
    if query.is_some() {
        world.start_query();
    }
    let mut app = ServerApp::new(world, shared.clone(), cfg.disconnect_drop);
    app.register_handlers(&mut srv);

    // StartHost -> ServerChangeScene(onlineScene) -> facility loaded.
    shared.server_active.store(true, Ordering::Relaxed);
    let scene = srv.cfg.online_scene.clone();
    srv.server_change_scene(&scene);
    let _ = preauth_tx.send(preauth::PreauthMsg::SetDelayConnections(false));
    srv.finish_load_scene(&mut app);
    info!("Level loaded. Creating match...");
    // ServerConsole.RunServer, once the address is known.
    let refusal = serverlist::refusal(&cfg.game);
    let listed = refusal.is_none();
    if let Some(reason) = refusal {
        warn!("{reason}");
    }
    let name = app.game.server_name(&srv).unwrap_or_default();
    *server_list.snapshot.lock() = serverlist::Snapshot::new(&cfg.game, app.game.staff_access(), Vec::new(), name);
    let (list, configured_ip) = (server_list.clone(), cfg.game.server_ip.clone());
    tokio::spawn(async move {
        list.find_ip(&configured_ip).await;
        if listed {
            list.run().await;
        }
    });
    let plugins = sl_plugins::Paths { root: cfg.app_folder.join("RustSL"), port };
    info!("Plugins go to {}", plugins.root.join("plugins").display());
    app.game.start_plugins(&mut srv, Box::new(sl_plugins::Loader::new(plugins)));
    // CharacterClassManager.Start of the host hub.
    let host = app.game.spawn_host(&mut srv);
    // Inventory.OnServerStarted records RoundRestart._bootupTime once.
    app.game.set_bootup_time(process_start.elapsed().as_secs_f32());
    localadmin::add_code(localadmin::code::ROUND_RESTART);
    info!("Dedicated host spawned (netId={host}). Waiting for players...");
    app.game.waiting_for_players(&mut srv);
    // Without LocalAdmin, commands come from the standard input.
    if args.console_port.is_none() {
        std::thread::Builder::new()
            .name("SCP:SL server console input".into())
            .spawn(move || {
                for line in std::io::stdin().lines() {
                    let Ok(line) = line else { break };
                    if console_tx.send(line).is_err() {
                        break;
                    }
                }
            })
            .expect("console thread");
    }
    shared.idle.lock().set_pause(false);
    shared.idle.lock().on_facility_loaded();
    let (lookup_tx, mut lookup_rx) =
        tokio::sync::mpsc::unbounded_channel::<(u32, String, Result<String, String>)>();
    let (report_tx, mut report_rx) = tokio::sync::mpsc::unbounded_channel();

    let log_writer = logs::LogWriter::new(cfg.app_folder.clone(), port);

    // RefreshServerNameSafe drops the rich text tags for Steam.
    let name_tags = regex::Regex::new("<[^>]*>").expect("constant pattern");
    let start = Instant::now();
    let mut last_frame = Instant::now();
    let mut next = Instant::now();
    let mut last_a2s = Instant::now();
    let mut last_heartbeat = Instant::now();
    let mut shutdown = Box::pin(tokio::signal::ctrl_c());
    loop {
        // Application.targetFrameRate: server_tickrate, or idle_mode_tickrate while idle.
        let rate = {
            let idle = shared.idle.lock();
            if idle.active { idle.tickrate } else { cfg.server_tickrate }
        };
        let frame_time = if rate <= 0 { Duration::ZERO } else { Duration::from_secs_f64(1.0 / rate as f64) };

        srv.begin_frame();
        // Physics that had to catch up on a long pause would cause the next one.
        let dt = last_frame.elapsed().as_secs_f32().min(sl_game::MAX_FRAME_TIME) * shared.idle.lock().time_scale();
        last_frame = Instant::now();

        // NetworkEarlyUpdate: transport events.
        while let Ok(ev) = events.try_recv() {
            match ev {
                NetEvent::ConnectionRequest(req) => {
                    let _ = preauth_tx.send(preauth::PreauthMsg::Request(req));
                }
                NetEvent::Connected { peer, addr } => {
                    shared.connected_peers.fetch_add(1, Ordering::Relaxed);
                    srv.on_transport_connected(peer, addr, &mut app);
                }
                NetEvent::Receive { peer, data, .. } => srv.on_transport_data(peer, data, &mut app),
                NetEvent::Disconnected { peer, .. } => {
                    shared.connected_peers.fetch_sub(1, Ordering::Relaxed);
                    srv.on_transport_disconnected(peer, &mut app);
                }
            }
        }

        while let Ok(line) = console_rx.try_recv() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            // ServerConsole.EnterCommand.
            if line.len() > 1 && line.starts_with('!') {
                info!("{}", server_list.command(line));
                continue;
            }
            if let Some(out) = app.game.console_command(&mut srv, line) {
                info!("{out}");
            }
        }

        while let Some(event) = query.as_mut().and_then(|q| q.events.try_recv().ok()) {
            match event {
                query::Event::Connected { key, id } => app.game.query_connected(key, id),
                query::Event::Authenticated { key, id, rights } => app.game.query_authenticated(key, id, rights),
                query::Event::Command { key, line } if line.len() > 1 && line.starts_with('!') => {
                    if app.game.query_may_use_console(key) {
                        info!("{}", server_list.command(&line));
                    }
                }
                query::Event::Command { key, line } => app.game.query_command(&mut srv, key, &line),
                query::Event::Closed { key } => app.game.query_closed(key),
                query::Event::Log(text) => app.game.log_query(&text),
            }
        }

        shared.plugins_ask.store(app.game.plugins_ask_who_joins(), Ordering::Relaxed);
        for applicant in std::mem::take(&mut *shared.applicants.lock()) {
            let verdict = app.game.may_join(&mut srv, &applicant.user_id, &applicant.ip, &applicant.country);
            let _ = applicant.answer.send(verdict);
        }

        while let Ok((player, user, result)) = lookup_rx.try_recv() {
            app.game.finish_external_lookup(&mut srv, player, &user, result);
        }

        let mut quit = None;
        while let Ok(action) = list_rx.try_recv() {
            match action {
                serverlist::Action::Restart => {
                    localadmin::add_code(localadmin::code::RESTART);
                    quit = Some(false);
                }
                serverlist::Action::RoundRestart => app.game.request_round_restart(),
                serverlist::Action::RefreshKey => {
                    let (central, folder, key) = (list_central.clone(), cfg.app_folder.clone(), key.clone());
                    tokio::spawn(central::refresh_public_key_once(central, folder, sl_auth::preauth::VERSION.major, key));
                }
                serverlist::Action::Reject { user, reason } => app.game.reject_token(&mut srv, &user, &reason),
                serverlist::Action::Challenge { challenge, response } => {
                    let _ = preauth_tx.send(preauth::PreauthMsg::Challenge(challenge, response));
                }
            }
        }
        while let Ok(reply) = report_rx.try_recv() {
            app.game.finish_report(&mut srv, reply);
        }

        // Update / FixedUpdate.
        for (text, rate_limit) in std::mem::take(&mut *shared.network_logs.lock()) {
            app.game.log_network(&text, rate_limit);
        }
        app.game.update(&mut srv, dt);
        for output in app.game.take_server_logs() {
            log_writer.write(output);
        }
        for line in console_lines.try_iter() {
            app.game.print_console(&mut srv, &line);
        }
        console_feed.on.store(app.game.console_subscribed(), Ordering::Relaxed);
        if let Some(query) = &query {
            for (key, output) in app.game.take_query_output() {
                query.send(key, output);
            }
        }
        for event in app.game.take_round_events() {
            match event {
                RoundEvent::RestartTriggered => {
                    let _ = preauth_tx.send(preauth::PreauthMsg::SetDelayConnections(true));
                    shared.idle.lock().set_pause(true);
                }
                RoundEvent::DelayConnections => {
                    let _ = preauth_tx.send(preauth::PreauthMsg::SetDelayConnections(true));
                    let mut idle = shared.idle.lock();
                    idle.set(false, true);
                    idle.set_pause(true);
                }
                RoundEvent::ExternalLookup { player, user, url } => {
                    let tx = lookup_tx.clone();
                    tokio::spawn(async move {
                        let result = central::get_text(&url).await;
                        let _ = tx.send((player, user, result));
                    });
                }
                RoundEvent::Report(report) => {
                    tokio::spawn(reports::send(*report, cfg.game.clone(), report_url.clone(), shared.clone(), list_port, report_tx.clone()));
                }
                RoundEvent::PublicIp => {
                    let url = ip_url.clone();
                    tokio::spawn(async move {
                        match central::get_text(&url).await {
                            Ok(ip) => info!("IP: {}", ip.strip_suffix('.').unwrap_or(&ip)),
                            Err(e) => info!("HTTP request failed: {e}"),
                        }
                    });
                }
                RoundEvent::Idle(state) => shared.idle.lock().set(state, true),
                // CharacterClassManager.Start of the new host hub.
                RoundEvent::Restarted => {
                    localadmin::add_code(localadmin::code::ROUND_RESTART);
                    let _ = preauth_tx.send(preauth::PreauthMsg::SetDelayConnections(false));
                    let mut idle = shared.idle.lock();
                    idle.set_pause(false);
                    idle.on_facility_loaded();
                }
                RoundEvent::ReloadConfig { player, command } => {
                    let result = settings::Settings::reload(&args, port).map(|mut next_cfg| {
                        // Binding and authentication mode are fixed for this transport.
                        next_cfg.game.online_mode = cfg.game.online_mode;
                        next_cfg.preauth.online_mode = cfg.preauth.online_mode;
                        next_cfg.apply_lists(&shared);
                        let _ = preauth_tx.send(preauth::PreauthMsg::Reload(next_cfg.preauth.clone()));
                        if let Some(query) = &query {
                            query.reload(&next_cfg.game);
                        }
                        srv.cfg.max_connections = next_cfg.max_connections;
                        app.disconnect_drop = next_cfg.disconnect_drop;
                        {
                            let mut idle = shared.idle.lock();
                            idle.enabled = next_cfg.idle_enabled;
                            idle.idle_time = next_cfg.idle_time;
                            idle.preauth_time = next_cfg.idle_preauth_time;
                            idle.tickrate = if next_cfg.idle_tickrate < -1 || next_cfg.idle_tickrate == 0 { 1 } else { next_cfg.idle_tickrate };
                        }
                        {
                            let mut info = a2s.write();
                            info.max_players = next_cfg.preauth.slots as i32;
                        }
                        app.game.reload_game_configs(&mut srv, next_cfg.game.clone(),
                            [&next_cfg.roles, &next_cfg.sharing, &next_cfg.groups, &next_cfg.members]);
                        cfg = next_cfg;
                    });
                    let response = app.game.finish_config_reload(&mut srv, player, command, result);
                    info!("{response}");
                }
                RoundEvent::Output(code) => localadmin::add_code(code),
                RoundEvent::Quit { restart } => quit = Some(restart),
            }
        }
        {
            let mut idle = shared.idle.lock();
            idle.fixed_update(app.game.hub_count(), true);
            app.game.set_idle(idle.active);
        }

        // NetworkLateUpdate.
        app.scene.update(&mut srv, start.elapsed().as_secs_f64());
        srv.late_update(&mut app);
        if let Some(restart) = quit {
            shared.idle.lock().set(false, true);
            if !restart {
                info!("Broadcasting server shutdown to all connected players...");
                app.game.broadcast_shutdown(&mut srv);
                srv.late_update(&mut app);
            }
            break;
        }

        if last_a2s.elapsed() >= Duration::from_secs(1) {
            last_a2s = Instant::now();
            app.game.set_public_ip(shared.ip.read().clone());
            let users = app.game.online_users();
            let name = app.game.server_name(&srv);
            {
                let mut info = a2s.write();
                info.online_players = users.len() as i32;
                if let Ok(name) = &name {
                    info.server_name = name_tags.replace_all(name, "").into_owned();
                }
            }
            let new_players = app.game.take_new_players();
            if listed {
                server_list.new_players.lock().extend(new_players);
                let name = name.unwrap_or_else(|_| "Command errored".into());
                *server_list.snapshot.lock() = serverlist::Snapshot::new(&cfg.game, app.game.staff_access(), users, name);
            }
        }

        // ServerConsole.FixedUpdate.
        if args.heartbeat && last_heartbeat.elapsed() >= Duration::from_secs(5) {
            last_heartbeat = Instant::now();
            localadmin::add_code(localadmin::code::HEARTBEAT);
        }

        next += frame_time;
        let now = Instant::now();
        if next < now {
            next = now;
        }
        // The timer of the runtime is up to a millisecond late. A frame of this server takes about as long, so the thread
        // waits for the rest itself. Nothing else runs on it.
        let coarse = next.checked_sub(PRECISE_WAIT).filter(|t| *t > now).unwrap_or(now);
        let exits = tokio::select! {
            biased;
            _ = &mut shutdown => Some(false),
            _ = console_exited.notified() => Some(true),
            _ = tokio::time::sleep_until(coarse.into()), if coarse > now => None,
            _ = std::future::ready(()), if coarse <= now => None,
        };
        if let Some(console) = exits {
            if console {
                app.game.broadcast_shutdown(&mut srv);
            }
            break;
        }
        net.wait_until(next);
    }

    info!("Shutting down...");
    app.game.stop_plugins(&mut srv);
    if let Some(query) = &query {
        query.stop().await;
    }
    let _ = preauth_tx.send(preauth::PreauthMsg::SetDelayConnections(true));
    if srv.connections().next().is_some() {
        // Shutdown.InternalShutdown waits, too. RoundRestartMessage may still be queued for
        // the next send, and then it needs time to arrive.
        tokio::time::sleep(Duration::from_secs_f64(srv.send_interval())).await;
        srv.begin_frame();
        srv.late_update(&mut app);
        tokio::time::sleep(Duration::from_millis(600)).await;
    }
    srv.disconnect_all(&mut app);
    srv.late_update(&mut app);
    tokio::time::sleep(Duration::from_millis(100)).await;
    net.stop();
    localadmin::flush();
}
