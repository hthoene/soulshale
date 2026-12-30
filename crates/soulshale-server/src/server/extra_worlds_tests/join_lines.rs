//! The console names who joins and who leaves, once each and as the plugins left the message.

use soulshale_plugin::{Load, Plugin, event};

use super::*;

/// The lines `System chat: …` (without that) and those of logins, without their colours.
static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Greeter;

impl Plugin for Greeter {
    fn load(load: &mut Load<Self>) -> soulshale_plugin::Result<Self> {
        load.on::<event::PlayerJoin>().handle(|_, _, e| {
            match e.name() {
                "Quiet" => e.set_message(&"".into()),
                "Loud" => e.set_message(&"Loud is here".into()),
                _ => {}
            }
            Ok(())
        })?;
        load.on::<event::PlayerLeave>().handle(|_, _, e| {
            match e.name() {
                "Quiet" => e.set_message(&"".into()),
                "Loud" => e.set_message(&"Loud is gone".into()),
                _ => {}
            }
            Ok(())
        })?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Greeter>>()
}

struct Tap;

impl log::Log for Tap {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        let line = record.args().to_string();
        let said = line.strip_prefix("System chat: ");
        if let Some(said) = said.or(line.contains(" logged in with ").then_some(&*line)) {
            let mut plain = String::new();
            let mut chars = said.chars();
            while let Some(c) = chars.next() {
                if c == '§' {
                    chars.next();
                } else {
                    plain.push(c);
                }
            }
            SAID.lock().unwrap().push(plain);
        }
    }

    fn flush(&self) {}
}

/// `name` joins and leaves; what the console said, less the line of the login: the second one,
/// or the only one without messages.
fn visit(server: &mut Server, name: &str, uuid: u128) -> Vec<String> {
    SAID.lock().unwrap().clear();
    let (connection, _) = crate::players::MemoryConnection::new(8, false);
    let _inbound = server.join_unread(name, uuid, Some(connection), 2);
    server.step_until_held(WorldId(0), uuid);
    server.step_once();
    let players = &server.global.roster.players;
    let (sink, _) = (players.connection(crate::player_list::Uuid(uuid))).expect("online");
    sink.close();
    let start = soulshale_platform::time::now();
    while server.holds_player(WorldId(0), uuid) {
        assert!(start.elapsed().as_secs() < 60, "{name} stays");
        server.step_once();
    }
    let mut said = std::mem::take(&mut *SAID.lock().unwrap());
    let login = said.remove(usize::from(said.len() > 1));
    let (who, place) = login
        .split_once(" at ([minecraft:overworld]")
        .expect(&login);
    assert!(who.starts_with(&format!("{name}[")), "{login}");
    let place: Vec<&str> = place.strip_suffix(')').unwrap().split(", ").collect();
    assert_eq!(place.len(), 3, "{login}");
    assert!(place.iter().all(|c| c.contains('.')), "{login}");
    said
}

#[test]
fn joins_and_leaves_are_in_the_console() {
    if !own_process::is_own(module_path!(), "joins_and_leaves_are_in_the_console") {
        return;
    }
    log::set_logger(&Tap).expect("the only logger");
    log::set_max_level(log::LevelFilter::Info);
    // The tests run without Vanilla's language file: a message is its key.
    let (joined, left) = ("multiplayer.player.joined", "multiplayer.player.left");
    let renamed = "multiplayer.player.joined.renamed";
    let (dir, mut server) = start("join-lines", "");
    assert_eq!(visit(&mut server, "Alice", 1), [joined, left]);
    assert_eq!(visit(&mut server, "ALICE", 1), [joined, left]);
    assert_eq!(visit(&mut server, "Bob", 1), [renamed, left]);

    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"greeter\"\nname = \"greeter\"\nversion = \"1.0.0\"\napi = \"1.0\"\n\
                    library = \"greeter\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    host.enable_linked("greeter", &mut lent::LentWorlds::new(&mut server));
    assert_eq!(visit(&mut server, "Carol", 1), [renamed, left]);
    assert_eq!(
        visit(&mut server, "Loud", 2),
        ["Loud is here", "Loud is gone"]
    );
    assert_eq!(visit(&mut server, "Quiet", 3), [""; 0]);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
