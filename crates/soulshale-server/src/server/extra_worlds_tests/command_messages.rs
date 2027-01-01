//! What plugins make of the messages of `/me`, `/say`, `/msg` and `/teammsg`.

use soulshale_plugin::prelude::*;
use soulshale_plugin::{abi, event};
use soulshale_protocol::packets::play::serverbound::ChatCommand;
use soulshale_protocol::sets::{ClientboundPlay, ServerboundPlay};
use soulshale_protocol::{Inbound, InboundSender};

use super::*;

struct Mute;

impl Plugin for Mute {
    fn load(load: &mut Load<Self>) -> Result<Self> {
        load.on::<event::CommandMessage>().handle(|_, _, e| {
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
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
