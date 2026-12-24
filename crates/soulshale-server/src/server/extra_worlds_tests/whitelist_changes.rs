//! What changes the whitelist and its settings: commands and `server.access_set` tell the plugins
//! (`WHITELIST_TOGGLE`) and kick who is not listed, `server.set_setting` and
//! `server.access_write` do neither.

use soulshale_abi::events::kick_cause;
use soulshale_abi::server::{AccessEntry, access_list, server_setting};
use soulshale_plugin::{Event, Load, Plugin, event, raw};
use soulshale_plugin_host::api::ServerGlobal;

use super::*;

/// What the plugin heard since the last look, for a kick its cause and whether the handler could read
/// the player's place. Every kick is refused.
static HEARD: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn heard(what: String) {
    HEARD.lock().unwrap().push(what);
}

struct Hears;

impl Plugin for Hears {
    fn load(load: &mut Load<Self>) -> soulshale_plugin::Result<Self> {
        load.on::<event::WhitelistToggle>()
            .nested()
            .handle(|_, _, e| {
                let was = raw::server::access_get(access_list::WHITELIST_ON, Uuid::NIL, "")?;
                heard(format!("toggle {} was {was}", e.on()));
                Ok(())
            })?;
        load.on::<event::PlayerKick>()
            .nested()
            .handle(|_, ctx, e| {
                let place = ctx.entity(e.player()).location().is_ok();
                heard(format!("kick {} {place}", e.cause()));
                e.cancel();
                Ok(())
            })?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Hears>>()
}

fn entry_of(list: u32, player: u128, name: &str) -> AccessEntry {
    AccessEntry {
        size: soulshale_abi::size_of::<AccessEntry>(),
        list,
        player: Uuid::from_u128(player),
        name: soulshale_abi::Str::new(name),
        reason: soulshale_abi::Str::new(""),
    }
}

#[test]
fn only_commands_and_access_set_kick_who_is_not_whitelisted() {
    if !own_process::is_own(
        module_path!(),
        "only_commands_and_access_set_kick_who_is_not_whitelisted",
    ) {
        return;
    }
    let (dir, mut server) = start("whitelist-changes", "");
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"hears\"\nname = \"hears\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"hears\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    host.reload_linked("hears", entry).expect("the plugin runs");
    // The SDK's hook logs panics in the plugin's name: this test's own would not be seen.
    drop(std::panic::take_hook());
    let _inbound = server.join_unread("Bob", 2, None, 2);
    server.step_until_held(WorldId(0), 2);
    let check = |server: &mut Server, way: &str, expected: &[&str]| {
        for _ in 0..3 {
            server.step_once();
        }
        assert_eq!(
            std::mem::take(&mut *HEARD.lock().unwrap()),
            expected,
            "{way}"
        );
    };
    let kicked = format!("kick {} true", kick_cause::WHITELIST);
    let set = raw::server::set_setting;
    let (services, caller) = (server.services(), Caller::server());

    set(server_setting::WHITELIST_ENFORCED, 1).unwrap();
    set(server_setting::WHITELIST, 1).unwrap();
    check(&mut server, "the settings", &[]);
    let access = &server.global.roster.access;
    assert!(access.enforce_whitelist() && access.whitelist_enabled());
    for (add, list) in [
        (true, access_list::WHITELIST),
        (false, access_list::WHITELIST),
        (true, access_list::BAN),
        (false, access_list::BAN),
    ] {
        ServerGlobal::access_write(&services, &caller, &entry_of(list, 2, "Bob"), add).unwrap();
    }
    raw::server::reload_whitelist().unwrap();
    check(&mut server, "the lists alone", &[]);

    server.run_console_command("whitelist reload");
    check(&mut server, "/whitelist reload", &[&kicked]);
    server.run_console_command("whitelist off");
    check(&mut server, "/whitelist off", &["toggle false was true"]);
    server.run_console_command("whitelist on");
    check(
        &mut server,
        "/whitelist on",
        &["toggle true was false", &kicked],
    );
    ServerGlobal::access_set(
        &services,
        &caller,
        &entry_of(access_list::WHITELIST_ON, 0, ""),
        true,
    )
    .unwrap();
    check(
        &mut server,
        "access_set",
        &["toggle true was true", &kicked.replace("true", "false")],
    );

    for (line, cause) in [
        ("kick Bob", kick_cause::COMMAND),
        ("ban Bob", kick_cause::BANNED),
    ] {
        server.run_console_command(line);
        check(&mut server, line, &[&format!("kick {cause} true")]);
    }

    set(server_setting::MAX_PLAYERS, 7).unwrap();
    set(server_setting::IDLE_TIMEOUT, -5).unwrap();
    assert!(set(server_setting::MAX_PLAYERS, -1).is_err());
    assert!(set(server_setting::DEFAULT_GAME_MODE, 4).is_err());
    assert!(set(99, 0).is_err());
    let saved = fs::read_to_string(dir.join("server.properties")).unwrap();
    for line in [
        "white-list=true",
        "enforce-whitelist=true",
        "max-players=7",
        "player-idle-timeout=-5",
    ] {
        assert!(saved.lines().any(|l| l == line), "{line} in {saved}");
    }
}
