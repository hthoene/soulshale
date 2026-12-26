//! What changes the whitelist and its settings: commands and `server.access_set` tell the plugins
//! (`WHITELIST_TOGGLE`, `WHITELIST_CHANGE`) and kick who is not listed, `server.set_setting` and
//! `server.access_write` do neither.

use soulshale_abi::events::kick_cause;
use soulshale_abi::events::login_reason::{ALLOWED, BANNED};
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
        expires: 0,
        source: soulshale_abi::Str::new(""),
        created: 0,
    }
}

#[test]
fn bans_end_by_themselves_and_read_back_after_a_restart() {
    const ADDRESS: &str = "2001:DB8::1";
    let (dir, mut server) = start("ban-ends", "");
    let (services, caller) = (server.services(), Caller::server());
    let now = soulshale_platform::time::wall()
        .duration_since(soulshale_platform::time::UNIX_EPOCH)
        .unwrap();
    let now = i64::try_from(now.as_millis()).unwrap();
    let until = |list, player, name, expires| AccessEntry {
        expires,
        source: soulshale_abi::Str::new("Alex"),
        reason: soulshale_abi::Str::new("griefing"),
        ..entry_of(list, player, name)
    };
    let banned = |services: &crate::plugins::Services, list, player, name| {
        ServerGlobal::access_get(services, &caller, list, Uuid::from_u128(player), name).unwrap()
    };
    let entries = |services: &crate::plugins::Services| {
        [access_list::BAN, access_list::IP_BAN].map(|list| {
            let mut found = Vec::new();
            services
                .ban_entries(&caller, list, &mut |e| {
                    found.push(
                        soulshale_plugin_bridge::field_str(e, *e)
                            .unwrap()
                            .to_owned(),
                    );
                })
                .unwrap();
            found
        })
    };

    let mut join = |name, uuid| {
        let line: Arc<dyn soulshale_game::player::PacketSink> = Arc::<join_input::Line>::default();
        let inbound = server.join_unread(name, uuid, Some(Arc::clone(&line)), 2);
        (line, inbound)
    };
    let (bob_line, _bob) = join("Bob", 2);
    let _cat = join("Cat", 6);
    let (dan_line, _dan) = join("Dan", 7);
    server.step_until_held(WorldId(0), 2);

    // A ban that is over kicks nobody, one that runs does.
    for (expires, stays) in [(now - 5000, true), (now + 3_600_000, false)] {
        let bob = until(access_list::BAN, 2, "Bob", expires);
        ServerGlobal::access_set(&services, &caller, &bob, true).unwrap();
        assert_eq!(bob_line.is_closed(), !stays);
        assert_eq!(banned(&services, access_list::BAN, 2, ""), !stays);
    }

    // `/ban` bans again who has a ban that is over.
    let mut cat = until(access_list::BAN, 6, "Cat", now - 5000);
    ServerGlobal::access_set(&services, &caller, &cat, true).unwrap();
    server.run_console_command("ban Cat");
    server.step_once();
    let ban = server.global.roster.access.ban_of(6).unwrap().ban;
    assert_eq!((&*ban.source, ban.expires), ("Server", None));
    cat.expires = 0;
    ServerGlobal::access_set(&services, &caller, &cat, false).unwrap();

    // Every spelling of an address is the same one, for the kick, the login and the pardon.
    let login = |server: &Server| server.can_player_login(9, "::ffff:127.0.0.1", false).0;
    for (expires, stays) in [(now - 5000, true), (now + 3_600_000, false)] {
        let address = until(access_list::IP_BAN, 0, "::FFFF:7f00:1", expires);
        ServerGlobal::access_set(&services, &caller, &address, true).unwrap();
        assert_eq!(dan_line.is_closed(), !stays);
        assert_eq!(login(&server), if stays { ALLOWED } else { BANNED });
        assert_eq!(
            banned(&services, access_list::IP_BAN, 0, "127.0.0.1"),
            !stays
        );
    }
    server.run_console_command("pardon-ip 127.0.0.1");
    server.step_once();
    assert!(!banned(&services, access_list::IP_BAN, 0, "127.0.0.1"));

    let write = |entry: &AccessEntry| ServerGlobal::access_write(&services, &caller, entry, true);
    write(&until(access_list::BAN, 3, "Over", now - 5000)).unwrap();
    write(&until(access_list::IP_BAN, 0, ADDRESS, now + 3_600_000)).unwrap();
    // The record before 1.17 ends in front of the new fields.
    let mut older = until(access_list::BAN, 4, "Older", now - 5000);
    older.size = u32::try_from(std::mem::offset_of!(AccessEntry, expires)).unwrap();
    write(&older).unwrap();
    // A changed ban keeps the date it is given, the same one again its own.
    for (list, player, name) in [
        (access_list::BAN, 8, "Eve"),
        (access_list::IP_BAN, 0, "10.0.0.8"),
    ] {
        let made = || {
            let all = entries(&services).into_iter().flatten();
            let mut all = all.map(|e| serde_json::from_str::<serde_json::Value>(&e).unwrap());
            let entry = all.find(|e| e["name"] == name || e["ip"] == name).unwrap();
            entry["created"].as_str().unwrap().to_owned()
        };
        let mut ban = until(list, player, name, 0);
        ban.created = 1_500_000_000_000;
        write(&ban).unwrap();
        let first = crate::access::Ban::expiry(ban.created).unwrap();
        assert_eq!(made(), first);
        ban.created = 0;
        write(&ban).unwrap();
        assert_eq!(made(), first);
        // The record of 1.17 ends in front of the date.
        ban.created = 1_500_000_000_000;
        ban.expires = now + 3_600_000;
        ban.size = u32::try_from(std::mem::offset_of!(AccessEntry, created)).unwrap();
        write(&ban).unwrap();
        assert_ne!(made(), first);
        ServerGlobal::access_write(&services, &caller, &ban, false).unwrap();
    }
    for never in [-1, i64::MAX] {
        let refused = write(&until(access_list::BAN, 5, "Never", never)).unwrap_err();
        assert_eq!(refused.code, status::INVALID_ARGUMENT);
    }

    let mut before = entries(&services);
    let [bans, addresses] = &before;
    let kept = |of: &[String], name: &str| {
        let all: Vec<serde_json::Value> = of
            .iter()
            .map(|e| serde_json::from_str(e).unwrap())
            .collect();
        let entry = all
            .into_iter()
            .find(|e| e["name"] == name || e["ip"] == name);
        let entry = entry.unwrap();
        ["source", "reason", "expires"].map(|key| entry[key].as_str().unwrap().to_owned())
    };
    let end = crate::access::Ban::expiry(now + 3_600_000).unwrap();
    let expected = ["Alex", "griefing", &end];
    assert_eq!(kept(bans, "Bob"), expected);
    assert_eq!(kept(addresses, "2001:db8::1"), expected);
    assert_eq!(kept(bans, "Older"), ["Server", "griefing", "forever"]);
    assert_eq!(bans.len(), 3, "{bans:?}");
    server.shutdown();

    let server = start_in(&dir, "");
    let services = server.services();
    let mut after = entries(&services);
    before.iter_mut().chain(&mut after).for_each(|e| e.sort());
    assert_eq!(after, before);
    let access = &server.global.roster.access;
    let refused = |player, ip| crate::commands::ban_reason(access, player, ip).is_some();
    assert!(refused(2, None) && refused(4, None) && refused(9, Some("2001:db8::1")));
    assert!(!refused(3, None), "a ban that is over lets the player in");
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// The SDK's functions, with the names of players who were never here.
fn the_sdk_bans_and_lists_by_name(server: &mut Server) {
    server.fire_global(|_| {
        use soulshale_plugin::OfflinePlayer;
        use soulshale_plugin::server::{self as sdk, Ban};
        let (carl, end) = (Uuid::from_u128(9), 4_000_000_000_000);
        sdk::ban(carl, "Carl", &Ban::new("spam").until(end).by("Alex")).unwrap();
        assert!(OfflinePlayer::of(carl).is_banned().unwrap());
        sdk::add_to_whitelist(Uuid::from_u128(10), "Dora").unwrap();
        sdk::add_operator(Uuid::from_u128(11), "Emil").unwrap();
        sdk::ban_ip("10.0.0.9", &Ban::default()).unwrap();
        assert!(sdk::is_ip_banned("10.0.0.9").unwrap());
        sdk::pardon_ip("10.0.0.9").unwrap();
        assert!(!sdk::is_ip_banned("10.0.0.9").unwrap());
        assert!(sdk::ban_ip("nowhere", &Ban::default()).is_err());
        for on in [false, true] {
            sdk::set_whitelist_on(on).unwrap();
            assert_eq!(sdk::whitelist_on().unwrap(), on);
        }
    });
    let access = &server.global.roster.access;
    let carl = access.ban_of(9).unwrap();
    assert_eq!((&*carl.name, &*carl.ban.source), ("Carl", "Alex"));
    assert_eq!(carl.ban.reason.as_deref(), Some("spam"));
    assert_eq!(
        carl.ban.expires,
        crate::access::Ban::expiry(4_000_000_000_000)
    );
    assert!(access.whitelisted_names().contains(&"Dora".to_owned()));
    assert!(access.ops().iter().any(|o| o.name == "Emil"));
}

/// `OfflinePlayer::may_join` answers what the login decides.
fn the_sdk_tells_who_may_join(server: &mut Server) {
    use soulshale_plugin::OfflinePlayer;
    use soulshale_plugin::server::{self as sdk, Ban};
    // Nobody, listed, operator, banned operator, listed with a ban that is over.
    let players = [20, 21, 22, 23, 24];
    server.fire_global(|_| {
        let id = Uuid::from_u128;
        sdk::add_to_whitelist(id(21), "Listed").unwrap();
        sdk::add_operator(id(22), "Operator").unwrap();
        sdk::add_operator(id(23), "Banned").unwrap();
        sdk::ban(id(23), "Banned", &Ban::default()).unwrap();
        sdk::add_to_whitelist(id(24), "Over").unwrap();
        sdk::ban(id(24), "Over", &Ban::default().until(1_000)).unwrap();
    });
    for (on, expected) in [
        (false, [true, true, true, false, true]),
        (true, [false, true, true, false, true]),
    ] {
        let mut told = [false; 5];
        server.fire_global(|_| {
            sdk::set_whitelist_on(on).unwrap();
            told = players.map(|p| OfflinePlayer::of(Uuid::from_u128(p)).may_join().unwrap());
        });
        let login = players.map(|p| server.can_player_login(p, "127.0.0.1", false).0 == ALLOWED);
        assert_eq!((told, login), (expected, expected), "whitelist on: {on}");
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

    the_sdk_bans_and_lists_by_name(&mut server);
    the_sdk_tells_who_may_join(&mut server);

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
