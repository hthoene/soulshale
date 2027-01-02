//! A plugin's command for a permission level that a permission opens and closes
//! (`PermissionDefault::Level`): the command tree, tab completion and the command itself decide
//! alike, and commands that ask for a level besides a node keep asking for both.

use soulshale_command::Source as _;
use soulshale_plugin::slots::{self, Permission};
use soulshale_plugin::{Command, Load, PermissionDefault, Plugin};
use soulshale_protocol::commands::NodeKind;

use super::player_commands::types;
use super::travel::on;
use super::*;
use crate::commands::{CommandSource, SourceKind, player_source};

/// Who ran which command since the last look.
static RAN: Mutex<Vec<&str>> = Mutex::new(Vec::new());

const COMMANDS: [&str; 3] = ["opened", "both", "ops"];

/// The players: uuid, operator level, what the permission plugin answers for every node of the
/// plugin, and which of [`COMMANDS`] they may run.
const PLAYERS: [(u128, Option<u8>, Permission, [bool; 3]); 8] = [
    (1, None, Permission::Undefined, [false, false, false]),
    (2, Some(2), Permission::Undefined, [false, false, true]),
    (3, Some(3), Permission::Undefined, [true, true, true]),
    (4, None, Permission::Allow, [true, false, true]),
    (5, Some(4), Permission::Deny, [false, false, false]),
    (6, None, Permission::Unknown, [false, false, false]),
    (7, Some(3), Permission::Unknown, [true, true, true]),
    (8, Some(2), Permission::Allow, [true, false, true]),
];

struct Ranks;

impl Plugin for Ranks {
    fn load(load: &mut Load<Self>) -> soulshale_plugin::Result<Self> {
        slots::permission_provider(|player, node| {
            let player = PLAYERS.iter().find(|p| p.0 == player.to_u128());
            match player {
                Some(player) if node.starts_with("ranks.") => player.2,
                _ => Permission::Undefined,
            }
        })?;
        load.permission("ranks.opened", PermissionDefault::Level(3))?;
        load.permission("ranks.both", PermissionDefault::Op)?;
        load.permission("ranks.ops", PermissionDefault::Op)?;
        assert!(
            load.permission("ranks.five", PermissionDefault::Level(5))
                .is_err()
        );
        for name in COMMANDS {
            let level = if name == "both" { 3 } else { 0 };
            let command = Command::literal(name)
                .requires_level(level)
                .requires(&format!("ranks.{name}"));
            load.command(command.executes(move |_, _, _| {
                RAN.lock().unwrap().push(name);
                Ok(1)
            }))?;
        }
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Ranks>>()
}

/// Which of [`COMMANDS`] are in the tree of `source`, offered to it and understood from it.
fn shown(server: &Server, source: &CommandSource) -> [[bool; 3]; 3] {
    let commands = server.global.systems.commands();
    let tree = commands.to_tree(source).nodes;
    let in_tree = |name: &str| {
        let named = |kind: &NodeKind| matches!(kind, NodeKind::Literal(l) if l == name);
        tree.iter().any(|n| named(&n.kind))
    };
    let offered = |name: &str| {
        let typed = commands.suggest(&format!("/{}", &name[..2]), source);
        typed.list.iter().any(|s| s.text == name)
    };
    let understood = |name: &str| commands.parse(name, source).is_complete();
    [
        COMMANDS.map(in_tree),
        COMMANDS.map(offered),
        COMMANDS.map(understood),
    ]
}

#[test]
fn a_permission_opens_and_closes_a_command_for_a_level() {
    if !own_process::is_own(
        module_path!(),
        "a_permission_opens_and_closes_a_command_for_a_level",
    ) {
        return;
    }
    let (dir, mut server) = start("command-levels", "");
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"ranks\"\nname = \"ranks\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"ranks\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    host.reload_linked("ranks", entry, &mut lent::LentWorlds::new(&mut server))
        .expect("the plugin runs");
    // The SDK's hook logs panics in the plugin's name: this test's own would not be seen.
    drop(std::panic::take_hook());
    server.step_once();

    // A player leaves when its connection is dropped; P1 has to stay.
    let mut connections = Vec::new();
    for (uuid, level, _, may) in PLAYERS {
        let name = format!("P{uuid}");
        if let Some(level) = level {
            let access = &server.global.roster.access;
            access.set_operator(uuid, &name, Some((level, false)));
        }
        let inbound = server.join_unread(&name, uuid, None, 2);
        server.step_until_held(WorldId(0), uuid);
        let frame = Arc::clone(server.frame());
        let source = on(&mut server, WorldId(0), |w| {
            let id = w.entities().player_by_uuid(uuid).unwrap();
            player_source(w.entities(), &frame.global.parts(), &*frame, id, WorldId(0)).unwrap()
        });
        assert_eq!(shown(&server, &source), [may; 3], "player {uuid}");
        for (command, may) in COMMANDS.into_iter().zip(may) {
            types(&mut server, &inbound, command);
            let ran = std::mem::take(&mut *RAN.lock().unwrap());
            assert_eq!(!ran.is_empty(), may, "player {uuid}: /{command}");
        }
        // Whoever it runs as, the one who typed the line decides.
        if level.is_some() {
            types(&mut server, &inbound, "execute as P1 run opened");
            let ran = std::mem::take(&mut *RAN.lock().unwrap());
            assert_eq!(!ran.is_empty(), may[0], "player {uuid}: as somebody else");
        }

        // A function and a command block have a level, but nobody asks for their permissions.
        let mut server_itself = source;
        server_itself.kind = SourceKind::Server;
        for level in 0..=4 {
            server_itself.level = level;
            let may = [level >= 3, level >= 3, true];
            assert_eq!(shown(&server, &server_itself), [may; 3], "level {level}");
            assert_eq!(server_itself.permission_level(), level);
        }
        connections.push(inbound);
    }
    server.run_console_command("execute as P1 run opened");
    server.step_once();
    assert_eq!(*RAN.lock().unwrap(), ["opened"]);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
