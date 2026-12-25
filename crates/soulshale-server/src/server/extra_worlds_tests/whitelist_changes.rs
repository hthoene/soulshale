//! What changes the whitelist and its settings: commands and `server.access_set` tell the plugins
//! (`WHITELIST_TOGGLE`, `WHITELIST_CHANGE`) and kick who is not listed, `server.set_setting` and
//! `server.access_write` do neither.

use soulshale_abi::events::kick_cause;
use soulshale_abi::server::{AccessEntry, access_list, server_setting};
use soulshale_plugin::{Event, Load, Plugin, event, raw};
use soulshale_plugin_host::api::ServerGlobal;

use super::*;

/// What the plugin heard since the last look, for a kick its cause and whether the handler could read
/// the player's place and look for the entities around it. Every kick is refused.
static HEARD: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether the plugin refuses changes of who is on the whitelist.
static REFUSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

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
        load.on::<event::WhitelistChange>()
            .nested()
            .handle(|_, ctx, e| {
                let spawn = soulshale_abi::BlockPos { x: 0, y: 64, z: 0 };
                let world = soulshale_plugin::World::find("overworld")?;
                if let Err(e) = ctx.world(world.0).block(spawn) {
                    heard(format!("no block: {e}"));
                }
                let listed = raw::server::access_get(access_list::WHITELIST, e.player(), "")?;
                heard(format!("{} {} was {listed}", e.name(), e.add()));
                if REFUSE.load(std::sync::atomic::Ordering::Relaxed) {
                    e.cancel();
                }
                Ok(())
            })?;
        load.on::<event::PlayerKick>()
            .nested()
            .handle(|_, ctx, e| {
                let place = match ctx.entity(e.player()).location() {
                    Ok(at) => {
                        let any = soulshale_plugin::Key::NONE;
                        ctx.world(at.world).entities_near(at.pos, 8.0, any).is_ok()
                    }
                    Err(_) => false,
                };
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
    let on = host.enable_linked("hears", &mut lent::LentWorlds::new(&mut server));
    assert_eq!(on, soulshale_plugin_host::Switched::On { pack: false });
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

    let listed = |server: &Server| server.global.roster.access.is_whitelisted(2);
    // As a plugin's call between the ticks.
    let set_access = |server: &mut Server, entry: &AccessEntry| {
        server.fire_global(|_| {
            ServerGlobal::access_set(&services, &caller, entry, true).unwrap();
        });
    };
    let bob = entry_of(access_list::WHITELIST, 2, "Bob");
    REFUSE.store(true, std::sync::atomic::Ordering::Relaxed);
    server.run_console_command("whitelist add Bob");
    check(&mut server, "/whitelist add", &["Bob true was false"]);
    set_access(&mut server, &bob);
    check(&mut server, "access_set refused", &["Bob true was false"]);
    assert!(!listed(&server), "refused");
    REFUSE.store(false, std::sync::atomic::Ordering::Relaxed);
    set_access(&mut server, &bob);
    check(&mut server, "access_set", &["Bob true was false"]);
    assert!(listed(&server));
    server.run_console_command("whitelist add Bob");
    check(&mut server, "/whitelist add again", &[]);
    server.run_console_command("whitelist remove Bob");
    let removed = ["Bob false was true", &kicked];
    check(&mut server, "/whitelist remove", &removed);
    assert!(!listed(&server));

    server.run_console_command("whitelist reload");
    check(&mut server, "/whitelist reload", &[&kicked]);
    server.run_console_command("whitelist off");
    check(&mut server, "/whitelist off", &["toggle false was true"]);
    // While it is off everybody may join, but only who is on the list counts for the command.
    for (how, add) in [("add", true), ("remove", false)] {
        server.run_console_command(&format!("whitelist {how} Bob"));
        check(&mut server, how, &[&format!("Bob {add} was true")]);
        let list = server.global.roster.access.whitelisted();
        assert_eq!(list.contains(&2), add);
    }
    server.run_console_command("whitelist on");
    check(
        &mut server,
        "/whitelist on",
        &["toggle true was false", &kicked],
    );
    set_access(&mut server, &entry_of(access_list::WHITELIST_ON, 0, ""));
    check(
        &mut server,
        "access_set",
        &["toggle true was true", &kicked],
    );

    for (line, cause) in [
        ("kick Bob", kick_cause::COMMAND),
        ("ban Bob", kick_cause::BANNED),
    ] {
        server.run_console_command(line);
        check(&mut server, line, &[&format!("kick {cause} true")]);
    }

    // The kicks of the server itself lend the world too.
    set(server_setting::IDLE_TIMEOUT, 1).unwrap();
    let mut change = |f: &dyn Fn(&mut soulshale_game::player::Connection)| {
        super::travel::on(&mut server, WorldId(0), |w| {
            let id = w.entities().player_by_uuid(2).unwrap();
            f(&mut w.entities_mut().player_mut(id).unwrap().connection);
        });
        for _ in 0..3 {
            server.step_once();
        }
        std::mem::take(&mut *HEARD.lock().unwrap())
    };
    let now = soulshale_platform::time::now;
    let long_ago = now()
        .checked_sub(std::time::Duration::from_secs(120))
        .unwrap();
    let heard = change(&|c| c.last_action = long_ago);
    let idle = format!("kick {} true", kick_cause::IDLING);
    assert_eq!(heard.first(), Some(&idle), "{heard:?}");
    let heard = change(&|c| {
        c.last_action = now();
        c.chat.requests = (0..12)
            .map(|_| soulshale_game::player::ChatRequest::Chat {
                message: "hi".to_owned(),
                timestamp: 0,
                salt: 0,
                signature: None,
                last_seen: Vec::default(),
            })
            .collect();
    });
    let spam = format!("kick {} true", kick_cause::SPAM);
    assert!(heard.contains(&spam), "{heard:?}");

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
