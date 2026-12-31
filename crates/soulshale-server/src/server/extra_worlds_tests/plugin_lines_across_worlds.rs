//! Lines a plugin runs for players in another world (`execute as <player> at @s …`), from every
//! place it runs lines from: they reach the player once, in the order of the plugin.

use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, ConcurrentPlugin, Owner, Sender, event, raw, scheduler};
use soulshale_plugin_host::Switched;
use soulshale_protocol::Inbound;
use soulshale_protocol::packets::play::serverbound::ChatCommand;
use soulshale_protocol::sets::ServerboundPlay;

use super::super::super::own_process;
use super::*;

const ALICE: u128 = 1;

/// The player starts in the Nether, the lines run in the overworld.
const LINES: [&str; 11] = [
    "execute as Visitor at @s if dimension minecraft:the_nether run scoreboard players add there t 1",
    "execute at Visitor if dimension minecraft:the_nether run scoreboard players add there t 1",
    "execute as 00000000-0000-0000-0000-000000002646 at @s run scoreboard players add there t 1",
    "execute as @a at @s run scoreboard players add @s t 1",
    "execute at @a run scoreboard players add players t 1",
    // The first one waits for the player's world where that is not at hand, and still comes first.
    "give Visitor minecraft:apple 3",
    "execute as Visitor at @s run clear @s minecraft:apple",
    "execute as Visitor at @s run item replace block 0 101 0 container.0 from entity @s hotbar.0",
    "execute as Visitor at @s run clear @s minecraft:diamond",
    "execute in minecraft:overworld run tp Visitor 5 110 5",
    "execute as Visitor at @s if dimension minecraft:overworld run scoreboard players add back t 1",
];
/// Who runs [`LINES`] at the next spawn of a mob.
static ON_SPAWN: Mutex<Option<Sender>> = Mutex::new(None);
/// What each line answered: whether it is known and parses, and how often it succeeded.
static ANSWERS: Mutex<Vec<(bool, i32)>> = Mutex::new(Vec::new());

struct Rewards;

fn run_lines(ctx: &Ctx<'_>, sender: Sender) -> Result<()> {
    let mut home = None;
    raw::worlds::list(&mut |w: &WorldHandle| {
        if w.index == 0 {
            home = Some(*w);
        }
    })?;
    let home = home.expect("the overworld");
    for line in LINES {
        let ran = ctx.world(home).run_command(sender, line)?;
        let answer = (ran.known != 0 && ran.parsed != 0, ran.successes);
        ANSWERS.lock().unwrap().push(answer);
    }
    Ok(())
}

impl ConcurrentPlugin for Rewards {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        load.command(Command::literal("rewards").executes(|_, ctx, inv| {
            run_lines(ctx, inv.sender())?;
            Ok(1)
        }))?;
        load.on::<event::EntitySpawn>()
            .nested()
            .handle(|_, ctx, _| {
                let sender = ON_SPAWN.lock().unwrap().take();
                sender.map_or(Ok(()), |sender| run_lines(ctx, sender))
            })?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Rewards>>()
}

fn lines_reach_players(name: &str, parallel: bool) {
    let (dir, mut started, _visitor) = start_across(name, parallel, &[]);
    let server = &mut started;
    let alice = server.join_unread("Alice", ALICE, None, 2);
    let deadline = Instant::now() + WAIT;
    while on(server, HOME, |w| {
        w.entities().player_by_uuid(ALICE).is_none()
    }) {
        assert!(Instant::now() < deadline, "Alice joins");
        server.step_once();
    }
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"rewards\"\nname = \"rewards\"\nversion = \"1.0.0\"\napi = \"1.0\"\n\
                    library = \"rewards\"\nthreading = \"concurrent\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    let on = host.enable_linked("rewards", &mut lent::LentWorlds::new(server));
    assert_eq!(on, Switched::On { pack: false });
    drop(std::panic::take_hook());
    for line in [
        "op Alice",
        "op Visitor",
        "scoreboard objectives add t dummy",
    ] {
        console(server, line);
    }
    let player = Sender::Player(Uuid::from_u128(ALICE));
    for by in [
        "task",
        "player's task",
        "global task",
        "event",
        "player's event",
        "typed",
    ] {
        for line in [
            "execute in minecraft:overworld run tp Visitor 5 110 5",
            "scoreboard objectives remove t",
            "scoreboard objectives add t dummy",
        ] {
            console(server, line);
        }
        settle(server);
        reset(server);
        console(
            server,
            "execute in minecraft:the_nether run tp Visitor 0 110 0",
        );
        step_until_there(server, FAR);
        ANSWERS.lock().unwrap().clear();
        let sender = if by.starts_with("player's") {
            player
        } else {
            Sender::Console
        };
        match by {
            "task" | "player's task" | "global task" => {
                // Only the exclusive one holds the worlds.
                let owner = if by == "global task" {
                    Owner::Global
                } else {
                    Owner::Exclusive
                };
                scheduler::run_on(owner, 0, move |ctx| run_lines(ctx, sender)).unwrap();
            }
            "event" | "player's event" => {
                *ON_SPAWN.lock().unwrap() = Some(sender);
                let pig = "summon minecraft:pig 9 110 9 {NoAI:1b,NoGravity:1b}";
                server.run_console_command(&format!(
                    r#"setblock 9 101 9 minecraft:command_block{{auto:1b,Command:"{pig}"}}"#
                ));
            }
            _ => {
                let command = "rewards".to_owned();
                let packet = ServerboundPlay::ChatCommand(ChatCommand { command });
                assert!(alice.try_send(Inbound { seq: 0, packet }));
            }
        }
        let deadline = Instant::now() + WAIT;
        while ANSWERS.lock().unwrap().len() < LINES.len() {
            assert!(Instant::now() < deadline, "{name}: {by}: the plugin runs");
            server.step_once();
        }
        settle(server);
        let answers = std::mem::take(&mut *ANSWERS.lock().unwrap());
        assert!(answers.iter().all(|a| a.0), "{name}: {by}: {answers:?}");
        let all_worlds = by == "task" || by == "player's task";
        if all_worlds {
            // The one that teleports ends after it answered, before the next line.
            let right = [1, 1, 1, 2, 2, 1, 1, 1, 1, 0, 1];
            let successes: Vec<i32> = answers.iter().map(|a| a.1).collect();
            assert_eq!(successes, right, "{name}: {by}");
        }
        let board = server.global.systems.game.scoreboard();
        let scores = ["there", "Alice", "Visitor", "players", "back"]
            .map(|n| board.score(n, "t").map(|s| s.value));
        drop(board);
        // Without both worlds a teleport ends after the plugin's call.
        let back = all_worlds.then_some(1);
        let right = [Some(3), Some(1), Some(1), Some(2), back];
        assert_eq!(scores, right, "{name}: {by}: {answers:?}");
        let right = expected(&["home player: 1 diamond"], &["far chest: 1 diamond"]);
        assert_eq!(state(server), right, "{name}: {by}: {answers:?}");
        console(server, "kill @e[type=minecraft:pig]");
        console(server, "setblock 9 101 9 minecraft:air");
    }
    started.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn lines_of_plugins_reach_players_with_worlds_in_turn() {
    let name = "lines_of_plugins_reach_players_with_worlds_in_turn";
    if own_process::is_own(module_path!(), name) {
        lines_reach_players("plugin-lines-sequential", false);
    }
}

#[test]
fn lines_of_plugins_reach_players_with_worlds_side_by_side() {
    let name = "lines_of_plugins_reach_players_with_worlds_side_by_side";
    if own_process::is_own(module_path!(), name) {
        lines_reach_players("plugin-lines-parallel", true);
    }
}
