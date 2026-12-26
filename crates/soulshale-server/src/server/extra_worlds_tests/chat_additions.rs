//! What plugins add around a chat line goes into the chat type: the message reaches the clients as
//! it was signed, and can be deleted.

use soulshale_game::player::ChatMessage;
use soulshale_plugin::event::ChatRender;
use soulshale_plugin::{Concurrent, ConcurrentPlugin, Ctx, Load, Text, event};
use soulshale_plugin_host::{EventWorlds, GlobalWorlds as _};
use soulshale_protocol::chat::{ChatTypeBound, MessageSignature, PackedSignature};
use soulshale_protocol::packets::play::clientbound::PlayerChat;
use soulshale_protocol::sets::ClientboundPlay;
use soulshale_protocol::text::{Arg, Component};

use super::*;

const ALEX: u128 = 0x2480;
const BEA: u128 = 0x2481;

struct Adds;

/// A line of its own for Alex, the server's for everybody else.
fn render(_: &Ctx<'_>, line: &ChatRender<'_>) -> Option<Text> {
    let alex = line.viewer()?.to_u128() == ALEX;
    alex.then(|| Text::plain("rendered"))
}

impl ConcurrentPlugin for Adds {
    fn load(load: &mut Load<Self, Concurrent>) -> soulshale_plugin::Result<Self> {
        load.on::<event::PlayerChat>().handle(|_, ctx, e| {
            let text = e.text().to_owned();
            if text.contains("added") {
                e.add_before(ctx, &Text::plain("[A] "))?;
                e.add_after(ctx, &Text::plain(" *"))?;
            }
            if text.contains("line") {
                e.set_line(&Text::plain("a line"));
            }
            if text.contains("renderer") {
                e.set_renderer(ctx, render);
            }
            if text.contains("only Alex") {
                e.receives()[1] = 0;
            }
            Ok(())
        })?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Adds>>()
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
    fn chat(&self) -> Vec<ClientboundPlay> {
        let packets = std::mem::take(&mut *self.0.lock().unwrap());
        (packets.iter())
            .filter_map(|body| ClientboundPlay::decode(body).ok())
            .filter(|p| {
                matches!(
                    p,
                    ClientboundPlay::PlayerChat(_)
                        | ClientboundPlay::SystemChat(_)
                        | ClientboundPlay::DeleteChat(_)
                )
            })
            .collect()
    }

    /// The one signed message since the last call, as if it was the first this client got.
    fn signed(&self) -> PlayerChat {
        let chat = self.chat();
        let [ClientboundPlay::PlayerChat(message)] = &chat[..] else {
            panic!("one signed message: {chat:?}");
        };
        let mut message = message.clone();
        message.global_index = 0;
        message
    }

    /// The one system message since the last call.
    fn system(&self) -> String {
        let chat = self.chat();
        let [ClientboundPlay::SystemChat(message)] = &chat[..] else {
            panic!("one system message: {chat:?}");
        };
        let key = |key: &str| (key == "chat.type.text").then(|| "<%s> %s".to_owned());
        message.content.to_string_in(&key)
    }
}

/// Drops the chat packets the clients got so far.
fn forget(clients: &[Arc<Client>]) {
    for client in clients {
        client.chat();
    }
}

/// Alex says `text`, signed with 256 times `signature`.
fn say(server: &mut Server, text: &str, signature: u8) {
    let mut message = ChatMessage::unsigned(ALEX, text.to_owned());
    message.session_id = 5;
    message.index = i32::from(signature);
    message.signature = Some(MessageSignature(Box::new([signature; 256])));
    (message.body.timestamp, message.body.salt) = (6, 7);
    let (global, frame) = (Arc::clone(&server.global), Arc::clone(&server.frame));
    let mut worlds = lent::LentWorlds::new(server);
    worlds.lend();
    let mut world = crate::plugins::PluginWorld(worlds.world(0).unwrap(), &*frame);
    let world = EventWorlds::Own(Some(&mut world));
    assert!(crate::chat::deliver(&global, world, "Alex", ALEX, message));
}

/// A server with that profile and two players, before it has the plugin. They are on the list of
/// players, which is all chat needs, before they stand in a world.
fn start_with_players(name: &str, profile: &str) -> (PathBuf, Server, [Arc<Client>; 2]) {
    let dir = new_dir(name);
    write_config(&dir, "");
    let config =
        format!("profile = \"{profile}\"\n[performance.tick]\nparallel-dimensions = false\n");
    fs::write(dir.join(SOULSHALE_FILE), config).unwrap();
    plugin_data_packs_tests::link_vanilla_pack(&dir);
    let mut server = start_with(&dir, true, |builder| {
        builder.vanilla_pack(VanillaPack::Download);
    })
    .expect("server starts");
    let clients = [(ALEX, "Alex"), (BEA, "Bea")].map(|(uuid, name)| {
        let client = Arc::new(Client::default());
        server.join_unread(name, uuid, Some(client.clone()), 2);
        client
    });
    (dir, server, clients)
}

fn add_plugin(server: &mut Server) {
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"adds\"\nname = \"adds\"\nversion = \"1.0.0\"\napi = \"1.0\"\n\
                    library = \"l\"\nthreading = \"concurrent\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    host.enable_linked("adds", &mut lent::LentWorlds::new(server));
    drop(std::panic::take_hook());
}

#[test]
fn additions_leave_a_signed_message_as_it_is() {
    if !own_process::is_own(module_path!(), "additions_leave_a_signed_message_as_it_is") {
        return;
    }
    let (dir, mut server, clients) = start_with_players("chat-additions", "balanced");
    let [alex, bea] = &clients;
    let types = server.global.roster.chat_types;
    let (raw, framed) = (types.raw.unwrap(), types.framed.unwrap());
    assert_eq!(framed, raw + 1);
    let bound = |chat_type, name: Component, after: Option<&str>| ChatTypeBound {
        chat_type,
        name,
        target_name: after.map(|t| Component::empty().append(Component::text(t))),
    };
    let before = || Component::empty().append(Component::text("[A] "));
    let alex_name = crate::chat::chat_name(&server.global, "Alex", ALEX);
    // The empty message inside the name's frame arrives as a plain string.
    let args = vec![
        Arg::Component(Box::new(alex_name.clone())),
        Arg::String(String::new()),
    ];
    let name = Component::translatable_args("chat.type.text", args);
    let with_name = bound(framed, before().append(name), Some(" *"));

    // Without additions a plugin that listens changes nothing.
    let said = |server: &mut Server, text: &str, signature| {
        forget(&clients);
        say(server, text, signature);
    };
    said(&mut server, "hello", 1);
    let plain = (alex.signed(), bea.signed());
    assert_eq!(
        plain.0.chat_type,
        bound(types.chat, alex_name.clone(), None)
    );
    add_plugin(&mut server);
    said(&mut server, "hello", 1);
    assert_eq!((alex.signed(), bea.signed()), plain);

    // With them only the chat type is another one.
    said(&mut server, "added", 2);
    let added = alex.signed();
    assert_eq!(added.signature, Some(MessageSignature(Box::new([2; 256]))));
    assert_eq!(bea.signed(), added);
    let expected = PlayerChat {
        index: 2,
        signature: added.signature.clone(),
        content: "added".to_owned(),
        chat_type: with_name.clone(),
        ..plain.0.clone()
    };
    assert_eq!(added, expected);

    // They stay around a plugin's line and around a renderer's, also for whom it renders none.
    said(&mut server, "added line", 3);
    let line = alex.signed();
    assert_eq!(line.unsigned_content, Some("a line".into()));
    assert_eq!(line.chat_type, bound(framed, before(), Some(" *")));
    said(&mut server, "added renderer", 4);
    let (rendered, not) = (alex.signed(), bea.signed());
    assert_eq!(rendered.unsigned_content, Some("rendered".into()));
    assert_eq!(rendered.chat_type, bound(framed, before(), Some(" *")));
    assert_eq!((not.unsigned_content, not.chat_type), (None, with_name));
    said(&mut server, "added only Alex", 5);
    assert_eq!(alex.chat().len() + bea.chat().len(), 1);
    // As today without additions.
    said(&mut server, "line", 6);
    assert_eq!(alex.signed().chat_type, bound(raw, alex_name.clone(), None));

    // The message can be deleted by its signature.
    forget(&clients);
    let player = soulshale_abi::Uuid::from_u128(BEA);
    (server.services())
        .delete_chat(&Caller::server(), player, &[2; 256])
        .unwrap();
    let chat = bea.chat();
    let [ClientboundPlay::DeleteChat(deleted)] = &chat[..] else {
        panic!("one deleted message: {chat:?}");
    };
    let signature = added.signature.unwrap();
    assert_eq!(deleted.signature, PackedSignature::Full(signature));
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_vanilla_profile_shows_additions_in_a_system_message() {
    if !own_process::is_own(
        module_path!(),
        "the_vanilla_profile_shows_additions_in_a_system_message",
    ) {
        return;
    }
    let (dir, mut server, clients) = start_with_players("chat-additions-vanilla", "vanilla");
    let types = server.global.roster.chat_types;
    assert_eq!((types.raw, types.framed), (None, None));
    add_plugin(&mut server);
    for (text, shown) in [
        ("added", ["[A] <Alex> added *"; 2]),
        ("added line", ["[A] a line *"; 2]),
        (
            "added renderer",
            ["[A] rendered *", "[A] <Alex> added renderer *"],
        ),
    ] {
        forget(&clients);
        say(&mut server, text, 1);
        assert_eq!([clients[0].system(), clients[1].system()], shown);
    }
    forget(&clients);
    say(&mut server, "hello", 2);
    assert_eq!(clients[1].signed().chat_type.chat_type, types.chat);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
