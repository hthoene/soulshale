//! Commands a player sends at unusual moments, and many at once.

use super::*;

/// Commands run while a teleport is not confirmed, before the client has loaded, and when the
/// connection closes right after them, as in Vanilla (`tryHandleChat` asks for none of it).
#[test]
fn commands_run_before_a_teleport_is_confirmed_and_at_the_end_of_a_connection() {
    let dir = std::env::temp_dir().join(format!("soulshale-early-cmd-{}", std::process::id()));
    write_world(&dir).unwrap();
    let mut builder = ServerBuilder::new(&dir);
    builder.vanilla_pack(VanillaPack::None).network(false);
    let server = builder.start().expect("server starts");
    let opener = server.virtual_opener().expect("network");
    let handle = server.handle();
    let thread = std::thread::spawn(move || server.run());
    let list = ChatCommand {
        command: "list".to_owned(),
    };
    let position =
        |p: &ClientboundPlay| matches!(p, ClientboundPlay::PlayerPosition(_)).then_some(());

    let mut b = connect(&opener, "Bob");
    join(&mut b);
    let mut a = connect(&opener, "Alice");
    a.client.configure().unwrap();
    // The first packet in the play state, before the join's teleport came.
    a.send(&list);
    a.until("list at once", |p| system_key(p, "commands.list.players"));
    // Neither this nor the next teleport is ever confirmed, and no `player_loaded` is sent.
    for x in [600, 1200] {
        a.send(&ChatCommand {
            command: format!("tp @s {x} 100 0"),
        });
        a.until("teleport", position);
        a.send(&list);
        a.until("list in a teleport", |p| {
            system_key(p, "commands.list.players")
        });
    }
    a.send(&ChatCommand {
        command: "say goodbye".to_owned(),
    });
    drop(a);
    b.until("the last command", |p| match p {
        ClientboundPlay::DisguisedChat(c) => (c.message.plain() == "goodbye").then_some(()),
        _ => None,
    });

    handle.stop();
    thread.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// The last argument of a system message with the translation key `key`, as a number.
fn system_number(packet: &ClientboundPlay, key: &str) -> Option<i64> {
    use soulshale_protocol::text::{Arg, Content};
    let ClientboundPlay::SystemChat(chat) = packet else {
        return None;
    };
    let Content::Translatable { key: k, args, .. } = &chat.content.content else {
        return None;
    };
    if k != key {
        return None;
    }
    match args.last()? {
        Arg::Int(n) => Some(i64::from(*n)),
        Arg::Long(n) => Some(*n),
        Arg::String(s) => s.parse().ok(),
        Arg::Component(c) => c.plain().parse().ok(),
        _ => None,
    }
}

/// An operator pasting a build with commands (a schematic mod sends thousands at once) stays
/// connected and every command runs, in order; once deopped, the same volume kicks it.
#[test]
fn operator_command_burst_is_not_kicked() {
    const BURST: i64 = 5000;
    let dir = std::env::temp_dir().join(format!("soulshale-op-burst-{}", std::process::id()));
    write_world(&dir).unwrap();
    let mut builder = ServerBuilder::new(&dir);
    builder.vanilla_pack(VanillaPack::None).network(false);
    let server = builder.start().expect("server starts");
    let opener = server.virtual_opener().expect("network");
    let handle = server.handle();
    let thread = std::thread::spawn(move || server.run());

    let mut a = connect(&opener, "Alice");
    join(&mut a);
    a.send(&ChatCommand {
        command: "scoreboard objectives add burst dummy".to_owned(),
    });
    a.until("objective", |p| {
        system_key(p, "commands.scoreboard.objectives.add.success")
    });
    // Far beyond the command bucket, the inbound queue and a tick's packets.
    for n in 1..=BURST {
        a.send(&ChatCommand {
            command: format!("scoreboard players set Alice burst {n}"),
        });
    }
    for n in 1..=BURST {
        let got = a.until("score set", |p| {
            system_number(p, "commands.scoreboard.players.set.success.single")
        });
        assert_eq!(got, n, "commands out of order or lost");
    }

    // Deopped, the same volume is a flood again.
    handle.console("deop Alice".to_owned());
    a.until("permission level 0", |p| {
        matches!(p, ClientboundPlay::EntityEvent(e) if e.event == 24).then_some(())
    });
    for id in 0..500 {
        let suggest = CommandSuggestion {
            id,
            command: "/scoreboard ".to_owned(),
        };
        if a.client.send(&suggest).is_err() {
            break;
        }
    }
    let deadline = Instant::now() + TIMEOUT;
    let reason = loop {
        assert!(Instant::now() < deadline, "flood not kicked");
        match a.client.recv_raw().map(|raw| ClientboundPlay::decode(&raw)) {
            Ok(Ok(ClientboundPlay::Disconnect(d))) => break d.reason,
            Ok(_) => {}
            Err(e) => panic!("closed without a disconnect: {e:?}"),
        }
    };
    assert!(
        matches!(&reason.content, soulshale_protocol::text::Content::Translatable { key, .. }
            if key == "disconnect.exceeded_packet_rate"),
        "kick reason: {reason:?}"
    );

    handle.stop();
    thread.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
