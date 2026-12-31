//! `/tp` and `/spreadplayers` into another world: as in Vanilla, who was teleported is there for
//! every command that runs after the answer, whoever runs them. Then the same with the player, its
//! world or the server gone while the command waits.

use soulshale_abi::commands::{Sender, sender};
use soulshale_abi::events::teleport_cause;
use soulshale_game::hooks::{Event, EventKind, GameHooks, HookWorld};
use soulshale_protocol::Inbound;
use soulshale_protocol::packets::play::serverbound::ChatCommand;
use soulshale_protocol::sets::ServerboundPlay;

use super::*;

const GO: &str = "execute in minecraft:the_nether run tp Visitor 1600 100 7";
const THERE: &str = "execute as Visitor at @s if dimension minecraft:the_nether run scoreboard players add there t 1";
const STILL_HERE: &str =
    "execute as Visitor at @s if dimension minecraft:overworld run scoreboard players add here t 1";
const UP: &str = "execute as Visitor at @s run tp @s ~ ~1 ~";
const DONE: &str = "scoreboard players add done t 1";
const LINES: [&str; 5] = [GO, THERE, STILL_HERE, UP, DONE];
/// Where [`LINES`] leave the player.
const ARRIVED: [f64; 3] = [1600.5, 101.0, 7.5];

fn start_teleports(
    name: &str,
    parallel: bool,
) -> (PathBuf, Server, soulshale_protocol::InboundSender) {
    let lines = LINES.join("\n");
    let ticking = "execute if score go t matches 1 run function t:ticked";
    let ticked = format!("scoreboard players set go t 0\n{lines}");
    let files = [
        ("data/t/function/goes.mcfunction", lines.as_str()),
        ("data/t/function/ticking.mcfunction", ticking),
        ("data/t/function/ticked.mcfunction", ticked.as_str()),
        (
            "data/minecraft/tags/function/tick.json",
            r#"{"values":["t:ticking"]}"#,
        ),
    ];
    let (dir, mut server, inbound) = start_across(name, parallel, &files);
    server.set_pause_when_empty(0);
    console(&mut server, "gamemode creative Visitor");
    console(&mut server, "op Visitor");
    (dir, server, inbound)
}

/// The player waits at home and nothing is counted yet.
fn at_home(server: &mut Server) {
    for line in [
        "execute in minecraft:overworld run tp Visitor 5 110 5",
        "scoreboard objectives remove t",
        "scoreboard objectives add t dummy",
    ] {
        console(server, line);
    }
    settle(server);
    assert_eq!(place(server), vec![(HOME, [5.5, 110.0, 5.5])]);
}

/// Every world the player is in, and where.
fn place(server: &mut Server) -> Vec<(WorldId, [f64; 3])> {
    let mut found = Vec::new();
    for world in [HOME, FAR] {
        on(server, world, |w| {
            let entities = w.entities();
            for id in entities.store.ids() {
                let entity = entities.store.get(id).unwrap();
                if entity.uuid() == VISITOR {
                    let p = entity.pos();
                    found.push((world, [p.x, p.y, p.z]));
                }
            }
        });
    }
    found
}

fn scores(server: &Server) -> [Option<i32>; 3] {
    let board = server.global.systems.game.scoreboard();
    ["there", "here", "done"].map(|name| board.score(name, "t").map(|s| s.value))
}

fn who_runs_the_lines(name: &str, parallel: bool) {
    let (dir, mut server, inbound) = start_teleports(name, parallel);
    console(&mut server, "scoreboard objectives add t dummy");
    let global = Arc::clone(&server.global);
    for by in [
        "console",
        "function",
        "scheduled",
        "ticking",
        "alone",
        "blocks",
        "typed",
    ] {
        at_home(&mut server);
        match by {
            "console" => {
                let handle = server.handle();
                for line in LINES {
                    handle.console(line.to_owned());
                }
                server.step_once();
            }
            "function" => console(&mut server, "function t:goes"),
            "scheduled" => {
                console(&mut server, "schedule function t:goes 1t");
                server.step_once();
            }
            "ticking" => {
                console(&mut server, "scoreboard players set go t 1");
                server.step_once();
            }
            "alone" => {
                let mut worlds = lent::LentWorlds::new(&mut server);
                worlds.lend();
                run_alone(&mut worlds, &global, "function t:goes");
                assert!(global.held_commands.waiting(), "{name}");
                drop(worlds);
                server.step_once();
            }
            "blocks" => {
                for (i, line) in LINES.iter().enumerate().rev() {
                    let kind = if i == 0 { "" } else { "chain_" };
                    let x = 4 + i;
                    server.run_console_command(&format!(
                        r#"setblock {x} 101 9 minecraft:{kind}command_block[facing=east]{{auto:1b,Command:"{line}"}}"#
                    ));
                }
                for _ in 0..3 {
                    server.step_once();
                }
                console(&mut server, "fill 4 101 9 8 101 9 minecraft:air");
            }
            _ => {
                for line in LINES {
                    let command = line.to_owned();
                    let packet = ServerboundPlay::ChatCommand(ChatCommand { command });
                    assert!(inbound.try_send(Inbound { seq: 0, packet }));
                }
                server.step_once();
            }
        }
        let there = (scores(&server), place(&mut server));
        let right = ([Some(1), None, Some(1)], vec![(FAR, ARRIVED)]);
        assert_eq!(there, right, "{name}: {by}");
        assert_eq!(server.world_of(VISITOR), Some(FAR), "{name}: {by}");
        assert_eq!(global.departures.count(), 0, "{name}: {by}");
        assert!(!global.held_commands.waiting(), "{name}: {by}");
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_teleported_player_is_there_for_the_next_command_with_worlds_in_turn() {
    who_runs_the_lines("teleports-sequential", false);
}

#[test]
fn a_teleported_player_is_there_for_the_next_command_with_worlds_side_by_side() {
    who_runs_the_lines("teleports-parallel", true);
}

/// A plugin asks where the player is right after its command.
#[test]
fn a_plugin_finds_the_player_its_command_teleported() {
    for parallel in [false, true] {
        let name = format!("teleports-plugin-{parallel}");
        let (dir, mut server, _inbound) = start_teleports(&name, parallel);
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        let from = Sender {
            size: soulshale_abi::size_of::<Sender>(),
            kind: sender::CONSOLE,
            entity: soulshale_abi::Uuid::from_u128(0),
            world: WorldHandle::NONE,
            pos: Vec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            },
            answer: 0,
            typed: 0,
        };
        for (to, world, y) in [
            ("minecraft:the_nether", FAR, 100.0),
            ("minecraft:the_nether", FAR, 101.0),
            ("minecraft:overworld", HOME, 110.0),
        ] {
            let line = format!("execute in {to} run tp Visitor 5 {y} 5");
            let ran = worlds.with_world(0, &mut |w| {
                let world = w.handle();
                w.run(world, &from, &line).unwrap();
                status::OK
            });
            assert_eq!(ran, status::OK, "{name}");
            let entities = worlds.world(world.index()).unwrap().entities();
            let id = entities.player_by_uuid(VISITOR);
            let at = id.and_then(|id| Some(entities.store.get(id)?.pos().y));
            assert_eq!(at, Some(y), "{name}: {line}");
        }
        drop(worlds);
        server.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}

/// "Teleported" comes once it is true.
#[test]
fn a_teleport_answers_once_the_player_arrived() {
    let (dir, mut server, _inbound) = start_teleports("teleports-answer", true);
    let global = Arc::clone(&server.global);
    {
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        let told = run_alone(&mut worlds, &global, GO);
        assert!(told.lock().unwrap().is_empty());
        worlds.run_held_commands();
        let told = told.lock().unwrap().join("\n");
        assert_eq!(
            told.matches("commands.teleport.success").count(),
            1,
            "{told}"
        );
        assert!(
            told.contains("1600.500000") && told.contains("result true 1"),
            "{told}"
        );
    }
    assert_eq!(place(&mut server), [(FAR, [1600.5, 100.0, 7.5])]);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// Mobs, a player on its way to another player, and `/spreadplayers` of somebody from another
/// world.
#[test]
fn everybody_a_command_teleports_is_there_for_the_next_one() {
    for parallel in [false, true] {
        let name = format!("teleports-others-{parallel}");
        let (dir, mut server, _inbound) = start_teleports(&name, parallel);
        console(&mut server, "scoreboard objectives add t dummy");
        at_home(&mut server);
        let game = &server.global.systems.game;
        let mut tags = (*game.tags()).clone();
        let ground = soulshale_data::tags::block::ENTITIES_CAN_TELEPORT_TO.name();
        let of_blocks = tags
            .entry(soulshale_data::names::registry::BLOCK.to_owned())
            .or_default();
        of_blocks.insert(ground.to_owned(), vec!["minecraft:stone".to_owned()]);
        game.set_tags(Arc::new(tags));
        let pig = "@e[type=minecraft:pig,limit=1]";
        let handle = server.handle();
        for line in [
            "summon minecraft:pig 6 110 6 {Tags:[\"p\"],NoAI:1b,NoGravity:1b,PersistenceRequired:1b}",
            &format!("execute in minecraft:the_nether run tp {pig} 6 110 6"),
            &format!(
                "execute as {pig} at @s if dimension minecraft:the_nether run scoreboard players add there t 1"
            ),
            // To the pig, which is in the Nether by now.
            &format!("tp Visitor {pig}"),
            THERE,
            "execute in minecraft:overworld run tp Visitor 5 110 5",
            STILL_HERE,
            "execute in minecraft:the_nether run fill 0 100 0 15 100 15 minecraft:stone",
            "execute in minecraft:the_nether run spreadplayers 8 8 0 3 false Visitor",
            THERE,
            DONE,
        ] {
            handle.console(line.to_owned());
        }
        server.step_once();
        assert_eq!(scores(&server), [Some(3), Some(1), Some(1)], "{name}");
        let place = place(&mut server);
        assert_eq!(place.len(), 1, "{name}: {place:?}");
        assert_eq!((place[0].0, place[0].1[1]), (FAR, 101.0), "{name}");
        let pigs = [HOME, FAR].map(|world| {
            on(&mut server, world, |w| {
                let store = &w.entities().store;
                let is =
                    |id: &_| store.get(*id).unwrap().kind() == soulshale_data::entity::ids::PIG;
                store.ids().filter(is).count()
            })
        });
        assert_eq!(pigs, [0, 1], "{name}");
        server.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}

/// Runs the lines alone and `between` before the player leaves; how often its diamond is there
/// once nothing waits.
fn interrupted(server: &mut Server, between: impl FnOnce(&mut lent::LentWorlds<'_>, &Arc<Global>)) {
    at_home(server);
    reset(server);
    let global = Arc::clone(&server.global);
    {
        let mut worlds = lent::LentWorlds::new(server);
        worlds.lend();
        run_alone(&mut worlds, &global, "function t:goes");
        assert!(global.held_commands.waiting());
        between(&mut worlds, &global);
    }
    for _ in 0..3 {
        server.step_once();
    }
    assert!(!global.held_commands.waiting(), "nothing waits for good");
    assert_eq!(global.departures.count(), 0);
    // The lines after it ran, whatever became of the player.
    assert_eq!(scores(server)[2], Some(1));
}

fn diamonds(server: &mut Server) -> Vec<String> {
    let mut all = state(server);
    all.retain(|s| s.contains("diamond"));
    all
}

/// The diamonds in the saved data of the player, and the world it is saved in.
fn saved(world: &Path) -> (usize, String) {
    let saved = PlayerDataStore::files(world).load(VISITOR);
    let saved = saved.unwrap().unwrap();
    let count = format!("{saved:?}").matches("minecraft:diamond").count();
    (count, saved.dimension)
}

fn on_the_way(name: &str, parallel: bool) {
    let (dir, mut server, _inbound) = start_teleports(name, parallel);
    console(&mut server, "scoreboard objectives add t dummy");
    let services = server.services();
    let [home, far] = [HOME, FAR].map(|w| handle(&services, w));

    // Saved while the command waits, then killed: the player is in one world with its things.
    interrupted(&mut server, |worlds, _| {
        worlds.save_now(home, true).unwrap();
    });
    assert_eq!(place(&mut server), [(FAR, ARRIVED)], "{name}");
    assert_eq!(diamonds(&mut server), ["far player: 1 diamond"], "{name}");
    assert!(server.global.world.level.writer().barrier());
    let folder = server.global.world.level.data.dir().to_owned();
    let nether = "minecraft:the_nether".to_owned();
    assert_eq!(saved(&folder), (1, nether), "{name}");

    // A plugin sends it elsewhere first: the command still counts.
    // (With the worlds side by side its next lines may run beside the world it is in.)
    interrupted(&mut server, |worlds, _| go(worlds, far));
    let there = place(&mut server);
    assert_eq!(there.len(), 1, "{name}: {there:?}");
    assert_eq!((there[0].0, there[0].1[0]), (FAR, 1600.5), "{name}");
    assert_eq!(diamonds(&mut server), ["far player: 1 diamond"], "{name}");

    // The console teleports it before the first one ended: that one goes on.
    interrupted(&mut server, |worlds, global| {
        run_alone(worlds, global, "tp Visitor 9 120 9");
    });
    assert_eq!(place(&mut server), [(FAR, ARRIVED)], "{name}");
    assert_eq!(diamonds(&mut server), ["far player: 1 diamond"], "{name}");

    // It dies first: its things lie where it died.
    console(&mut server, "gamemode survival Visitor");
    interrupted(&mut server, |worlds, global| {
        let w = worlds.world(HOME.index()).unwrap();
        let id = w.entities().player_by_uuid(VISITOR).unwrap();
        let frame = Arc::clone(w.frame());
        let player = w.entities_mut().player_mut(id).unwrap();
        player.connection.movement.mark_client_loaded();
        let (level, dimension) = (w.level_mut(), "minecraft:overworld");
        crate::survival::WorldSurvival::die(level, global, &frame, dimension, id);
    });
    assert_eq!(place(&mut server).len(), 1, "{name}");
    assert_eq!(diamonds(&mut server), ["home item: 1 diamond"], "{name}");
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);

    // It quits first: it is saved at home with its things, and is nowhere else.
    let (dir, mut server, _inbound) = start_teleports(&format!("{name}-quits"), parallel);
    console(&mut server, "scoreboard objectives add t dummy");
    interrupted(&mut server, |worlds, global| {
        let w = worlds.world(HOME.index()).unwrap();
        let how = crate::players::Leave::Disconnected;
        let leaving = w.leave_start(global, VISITOR, how).unwrap();
        w.leave_end(global, leaving, None);
    });
    assert_eq!(place(&mut server), [], "{name}");
    let folder = server.global.world.level.data.dir().to_owned();
    server.shutdown();
    let overworld = "minecraft:overworld".to_owned();
    assert_eq!(saved(&folder), (1, overworld), "{name}");
    let _ = fs::remove_dir_all(&dir);

    // The server stops while the command waits.
    let (dir, mut server, _inbound) = start_teleports(&format!("{name}-stops"), parallel);
    reset(&mut server);
    let global = Arc::clone(&server.global);
    {
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        run_alone(&mut worlds, &global, "function t:goes");
    }
    let folder = global.world.level.data.dir().to_owned();
    server.shutdown();
    assert_eq!(saved(&folder).0, 1, "{name}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_player_on_its_way_is_there_once_with_worlds_in_turn() {
    on_the_way("on-the-way-sequential", false);
}

#[test]
fn a_player_on_its_way_is_there_once_with_worlds_side_by_side() {
    on_the_way("on-the-way-parallel", true);
}

/// Cancels the teleports of commands or sends them 20 blocks up.
struct Answers {
    cancel: bool,
}

impl GameHooks for Answers {
    fn wants(&self, kind: EventKind) -> bool {
        kind == EventKind::PlayerTeleport
    }

    fn event(&self, _: HookWorld<'_>, event: &mut Event) {
        if event.cause == teleport_cause::COMMAND {
            event.cancelled = self.cancel;
            event.to.pos[1] += 20.0;
        }
    }
}

#[test]
fn a_plugin_that_cancels_or_redirects_the_teleport_is_heard_before_the_next_command() {
    for (parallel, cancel) in [(false, false), (false, true), (true, false), (true, true)] {
        let name = format!("teleports-answered-{parallel}-{cancel}");
        let (dir, mut server, _inbound) = start_teleports(&name, parallel);
        console(&mut server, "scoreboard objectives add t dummy");
        at_home(&mut server);
        for world in [HOME, FAR] {
            let hooks = Arc::new(Answers { cancel });
            on(&mut server, world, |w| {
                w.level_mut().set_hooks(hooks);
            });
        }
        let handle = server.handle();
        for line in [GO, THERE, STILL_HERE, DONE] {
            handle.console(line.to_owned());
        }
        server.step_once();
        if cancel {
            assert_eq!(scores(&server), [None, Some(1), Some(1)], "{name}");
            assert_eq!(place(&mut server), [(HOME, [5.5, 110.0, 5.5])], "{name}");
        } else {
            assert_eq!(scores(&server), [Some(1), None, Some(1)], "{name}");
            assert_eq!(place(&mut server), [(FAR, [1600.5, 120.0, 7.5])], "{name}");
        }
        server.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}

/// The world it goes to unloads while the command waits: the player is in one world, and the
/// command does not wait for good.
#[test]
fn a_world_that_unloads_under_a_waiting_teleport_loses_nobody() {
    for parallel in [false, true] {
        let name = format!("teleports-unloaded-{parallel}");
        let (dir, mut server, _inbound) = start_teleports(&name, parallel);
        reset(&mut server);
        let arena = open(&server.services(), "Arena", 0).unwrap();
        let id = WorldId(u16::try_from(arena.index).unwrap());
        server.step_until_loaded(id);
        let global = Arc::clone(&server.global);
        let key = global.world.dimensions.name(id).unwrap().to_owned();
        {
            let mut worlds = lent::LentWorlds::new(&mut server);
            worlds.lend();
            run_alone(
                &mut worlds,
                &global,
                &format!("execute in {key} run tp Visitor 1600 100 7"),
            );
            assert!(global.held_commands.waiting(), "{name}");
            let _ = worlds.unload_now(arena, true);
        }
        for _ in 0..3 {
            server.step_once();
        }
        assert!(!global.held_commands.waiting(), "{name}");
        assert_eq!(global.departures.count(), 0, "{name}");
        let mut players = place(&mut server).len();
        if global.world.dimensions.is_loaded(id) {
            players += on(&mut server, id, |w| {
                usize::from(w.entities().player_by_uuid(VISITOR).is_some())
            });
        }
        assert_eq!(players, 1, "{name}");
        server.shutdown();
        let folder = global.world.level.data.dir().to_owned();
        assert_eq!(saved(&folder).0, 1, "{name}");
        let _ = fs::remove_dir_all(&dir);
    }
}
