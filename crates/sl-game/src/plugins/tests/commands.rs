//! Commands of plugins, and what plugins do with the ones of the game.
use super::*;
use crate::{permissions::Permissions, round::CommandSender};
use api_types::*;
use sl_plugin::api::server;

async fn staff() -> (Lobby, Spy, u32, u32) {
    let mut l = lobby(2).await;
    let commands = vec![
        Command::new("open").alias("o").description("For everybody"),
        Command::new("map").usage("<text>").permission("map.edit"),
        Command::new("joke").permission("for.everybody").client_only(),
    ];
    let spy = Spy::with_commands(&mut l, commands);
    let [owner, player] = l.players[..] else { unreachable!() };
    l.world.permissions = Permissions::load(&sl_config::YamlConfig::from_text(
        "Roles: [owner]\nowner_color: red\nowner_badge: Owner\nMembers:\n - 42@steam: owner",
    ));
    l.world.sessions.get_mut(&owner).unwrap().user = Some("42@steam".into());
    l.world.refresh_local(&mut l.server, owner, false);
    spy.names();
    (l, spy, owner, player)
}
fn admin(l: &mut Lobby, id: u32, name: &str, args: &[&str]) -> Option<(bool, String)> {
    l.world.admin_command(&mut l.server, CommandSender::Player(id), name, args)
}

#[tokio::test]
async fn commands_answer_whoever_may_use_them() {
    let (mut l, _spy, owner, player) = staff().await;
    let yes = |text: &str| Some((true, text.to_owned()));
    assert_eq!(admin(&mut l, player, "OPEN", &["a", "b"]), yes("open: a b"));
    assert_eq!(admin(&mut l, player, "o", &["a"]), yes("open: a"));
    assert_eq!(admin(&mut l, player, "open", &[]), Some((false, "no arguments".into())));
    assert_eq!(admin(&mut l, owner, "map", &["x"]), yes("map: x"));
    let refused = admin(&mut l, player, "map", &["x"]).unwrap();
    assert_eq!(refused, (false, "You don't have the permission map.edit.".into()));
    // Not a command of the panel.
    assert_eq!(admin(&mut l, owner, "joke", &["x"]), None);
    assert_eq!(l.world.console_command(&mut l.server, "map x").unwrap(), "map: x");
    assert_eq!(l.world.console_command(&mut l.server, "/map x").unwrap(), "MAP#map: x");
    // The panel completes the commands of plugins after the ones of the game.
    let (own, all) = (crate::permissions::commands(&[]), crate::permissions::commands(l.world.plugin_commands()));
    let count = |data: &[u8]| i32::from_le_bytes(data[..4].try_into().unwrap());
    assert_eq!(count(&all), count(&own) + 3);
    assert!(all[4..].starts_with(&own[4..]));
    let help = l.world.plugin_help("o", false).unwrap();
    assert_eq!(help, "open - For everybody\nAliases: o");
    assert!(l.world.plugin_help("joke", false).is_none() && l.world.plugin_help("joke", true).is_some());
    l.plugin(|| {
        assert!(Player(owner).has_permission("map.edit") && !Player(player).has_permission("map.edit"));
        assert!(Player(player).has_permission("for.everybody"));
        assert_eq!(Player(owner).group().as_deref(), Some("owner"));
    });
}

#[tokio::test]
async fn plugins_replace_refuse_and_rewrite_commands() {
    let (mut l, spy, _, player) = staff().await;
    l.world.client_command(&mut l.server, player, ".joke why");
    let executed = spy.took::<CommandExecuted>();
    assert_eq!(executed.len(), 1);
    assert_eq!((executed[0].player, executed[0].origin), (Some(Player(player)), CommandOrigin::ClientConsole));
    assert_eq!((executed[0].success, executed[0].response.as_str()), (true, "joke: why"));

    spy.on(|e: &mut CommandExecuting| {
        if e.name == "secret" {
            e.name = "open".into();
            e.args.push("sesame".into());
        } else if e.name == "ban" {
            e.cancel();
        }
    });
    spy.on(|e: &mut CommandExecuted| e.response += "!");
    assert_eq!(admin(&mut l, player, "secret", &[]).unwrap(), (true, "open: sesame!".into()));
    assert_eq!(admin(&mut l, player, "ban", &[]).unwrap(), (false, "A plugin stopped this command.".into()));
    assert_eq!(l.world.console_command(&mut l.server, "nothing"), Some("Command nothing does not exist!".into()));

    // A plugin can use commands too. They run once its handler is done.
    l.plugin(|| server::run_command("open door"));
    let last = spy.took::<CommandExecuted>().pop().unwrap();
    assert_eq!((last.origin, last.response.as_str()), (CommandOrigin::ServerConsole, "open: door"));
}

#[tokio::test]
async fn the_list_of_plugins_is_for_admins() {
    let (mut l, _spy, owner, _) = staff().await;
    assert!(!admin(&mut l, owner, "plugins", &[]).unwrap().0);
    assert_eq!(l.world.console_command(&mut l.server, "plugins").unwrap(), "A spy.");
    assert_eq!(l.world.console_command(&mut l.server, "plugins reload").unwrap(), "Plugins reloaded.\nA spy.");
    assert_eq!(l.world.console_command(&mut l.server, "plugins what").unwrap(), "Usage: plugins [reload]");
}
