//! What plugins make of the messages of `/me`, `/say`, `/msg` and `/teammsg`.

use soulshale_plugin::prelude::*;
use soulshale_plugin::{abi, event};
use soulshale_protocol::packets::play::serverbound::ChatCommand;
use soulshale_protocol::sets::{ClientboundPlay, ServerboundPlay};
use soulshale_protocol::{Inbound, InboundSender};

use super::*;

struct Mute;

/// The commands and recipients `Mute` saw.
static SEEN: Mutex<Vec<(event::MessageCommand, Option<Vec<u128>>)>> = Mutex::new(Vec::new());

impl Plugin for Mute {
    fn load(load: &mut Load<Self>) -> Result<Self> {
        load.on::<event::CommandMessage>().handle(|_, _, e| {
            let to = match e.sent_to() {
                event::MessageRecipients::Everyone => None,
                event::MessageRecipients::Players(to) => {
                    Some(to.iter().map(|u| u.to_u128()).collect())
                }
                other => panic!("{other:?}"),
            };
            SEEN.lock().unwrap().push((e.command(), to));
            if e.message().contains("stop") {
                e.cancel();
            } else if e.message().contains("swap") {
                e.set_message(&Text::plain("another"));
            }
            Ok(())
        })?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Mute>>()
}

/// What a client gets.
#[derive(Default)]
struct Client(Mutex<Vec<Vec<u8>>>);

impl soulshale_game::player::PacketSink for Client {
    fn send_body(&self, body: Vec<u8>) -> bool {
        self.0.lock().unwrap().push(body);
        true
    }
    fn send_shared(&self, packet: &Arc<soulshale_protocol::SharedPacket>) -> bool {
        self.send_body(packet.body().to_vec())
    }
    fn close(&self) {}
    fn is_closed(&self) -> bool {
        false
    }
    fn latency_ms(&self) -> u32 {
        0
    }
}

impl Client {
    /// The chat packets since the last call.
    fn chat(&self) -> Vec<String> {
        let packets = std::mem::take(&mut *self.0.lock().unwrap());
        (packets.iter())
            .filter_map(|body| ClientboundPlay::decode(body).ok())
            .filter(|p| {
                matches!(
                    p,
                    ClientboundPlay::PlayerChat(_)
                        | ClientboundPlay::DisguisedChat(_)
                        | ClientboundPlay::SystemChat(_)
                )
            })
            .map(|p| format!("{p:?}"))
            .collect()
    }
}

fn types(server: &mut Server, inbound: &InboundSender, command: String) {
    let packet = ServerboundPlay::ChatCommand(ChatCommand { command });
    assert!(inbound.try_send(Inbound { seq: 0, packet }));
    server.step_once();
}

#[test]
fn a_plugin_stops_the_messages_of_commands() {
    if !own_process::is_own(module_path!(), "a_plugin_stops_the_messages_of_commands") {
        return;
    }
    let (dir, mut server) = start("command-messages", "");
    let host = server.global.plugin.plugins.clone();
    let manifest =
        "id = \"mute\"\nname = \"mute\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"l\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    host.enable_linked("mute", &mut lent::LentWorlds::new(&mut server));
    drop(std::panic::take_hook());
    let clients = [Arc::new(Client::default()), Arc::new(Client::default())];
    let alex = server.join_unread("Alex", 0x3027, Some(clients[0].clone()), 2);
    let _bea = server.join_unread("Bea", 0x3028, Some(clients[1].clone()), 2);
    server.step_until_held(WorldId(0), 0x3027);
    server.step_until_held(WorldId(0), 0x3028);
    // The name a plugin gave for the chat is not the one of these commands, as on Paper.
    let shown = soulshale_protocol::text::Component::text("Shown");
    let uuid = crate::player_list::Uuid(0x3027);
    assert!((server.global.roster.players).set_chat_name(uuid, Some(shown)));
    // `/say` is an operator's.
    for line in [
        "op Alex",
        "team add both",
        "team join both Alex",
        "team join both Bea",
    ] {
        server.run_console_command(line);
    }
    let got = || [clients[0].chat(), clients[1].chat()];
    for command in ["me", "say", "msg Bea", "teammsg"] {
        // Typed by Alex, and run as Alex by another command.
        for through_execute in [false, true] {
            let mut sent = |text: &str| {
                got();
                if through_execute {
                    server.run_console_command(&format!("execute as Alex run {command} {text}"));
                    server.step_once();
                } else {
                    types(&mut server, &alex, format!("{command} {text}"));
                }
                got()
            };
            let what = format!("{command}, through execute: {through_execute}");
            assert_eq!(sent("stop"), [[""; 0]; 2], "{what}");
            for (text, shown) in [("hello", "hello"), ("swap", "another")] {
                for chat in sent(text) {
                    assert_eq!(chat.len(), 1, "{what}: {chat:?}");
                    assert!(chat[0].contains(shown), "{what}: {chat:?}");
                    assert!(!chat[0].contains("Shown"), "{what}: {chat:?}");
                }
            }
        }
    }
    // The command ends without an error and reached nobody.
    server.run_console_command("scoreboard objectives add n dummy");
    for (text, result) in [("stop", 0), ("hello", 1)] {
        let line = format!("execute store result score {text} n run say {text}");
        server.run_console_command(&line);
        let board = server.global.systems.game.scoreboard();
        assert_eq!(board.score(text, "n").unwrap().value, result, "{text}");
    }
    the_event_names_command_and_recipients(&dir, &mut server, &alex);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// Alex and Bea are in one team; the commands run as Alex.
fn the_event_names_command_and_recipients(
    dir: &std::path::Path,
    server: &mut Server,
    alex: &InboundSender,
) {
    use event::MessageCommand::{Emote, PrivateMessage, Say, TeamMessage};
    const ALEX: u128 = 0x3027;
    const BEA: u128 = 0x3028;
    let functions = dir.join("world/datapacks/messages/data/test/function");
    fs::create_dir_all(&functions).unwrap();
    let meta = r#"{"pack":{"description":"","min_format":1,"max_format":9999}}"#;
    fs::write(dir.join("world/datapacks/messages/pack.mcmeta"), meta).unwrap();
    let cases = [
        ("me hi", Emote, None),
        ("say hi", Say, None),
        ("teammsg hi", TeamMessage, Some(vec![ALEX, BEA])),
        ("tm hi", TeamMessage, Some(vec![ALEX, BEA])),
        ("msg Bea hi", PrivateMessage, Some(vec![BEA])),
        ("tell Alex hi", PrivateMessage, Some(vec![ALEX])),
        ("w @a hi", PrivateMessage, Some(vec![ALEX, BEA])),
    ];
    for (i, (command, _, _)) in cases.iter().enumerate() {
        fs::write(functions.join(format!("f{i}.mcfunction")), command).unwrap();
    }
    server.run_console_command("reload");
    for _ in 0..200 {
        server.step_once();
    }
    SEEN.lock().unwrap().clear();
    for (i, (command, kind, to)) in cases.into_iter().enumerate() {
        types(server, alex, command.to_owned());
        server.run_console_command(&format!("execute as Alex run {command}"));
        server.run_console_command(&format!("execute as Alex run function test:f{i}"));
        server.step_once();
        // One event for each of the three, however many get the message.
        let seen = std::mem::take(&mut *SEEN.lock().unwrap());
        assert_eq!(seen, vec![(kind, to); 3], "{command}");
    }
}
