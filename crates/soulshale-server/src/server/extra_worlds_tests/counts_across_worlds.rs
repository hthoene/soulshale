//! What a command counts on a player of a world that is not at hand is what it did there: for the
//! lines after it, for the source and for the command blocks after its own.

use super::*;

const PAYS: &str = "execute store result score took t run clear Visitor minecraft:diamond 1
execute if score took t matches 1 run give Visitor minecraft:emerald 1
execute if score took t matches 0 run give Visitor minecraft:stick 1";

/// Two shops of a pack keep their price in one score.
const SHOPS: [&str; 2] = [
    "scoreboard players set price t 5
execute store result score took t run clear Visitor minecraft:diamond 1
execute if score took t matches 1 if score price t matches 5 run give Visitor minecraft:emerald 5",
    "scoreboard players set price t 2
execute store result score took t run clear Visitor minecraft:oak_log 1
execute if score took t matches 1 if score price t matches 2 run give Visitor minecraft:emerald 2",
];

/// `run <line>`, its result and success as told, then what it did to the player.
fn told(server: &mut Server, line: &str) -> (i32, i32) {
    let global = Arc::clone(&server.global);
    {
        let mut worlds = lent::LentWorlds::new(server);
        worlds.lend();
        for store in ["result", "success"] {
            let line = format!("scoreboard players set {store} t -1");
            run_alone(&mut worlds, &global, &line);
        }
        let line =
            format!("execute store result score result t store success score success t run {line}");
        run_alone(&mut worlds, &global, &line);
    }
    settle(server);
    let board = server.global.systems.game.scoreboard();
    let [result, success] = ["result", "success"].map(|n| board.score(n, "t").unwrap().value);
    (result, success)
}

fn start_counts(name: &str) -> (PathBuf, Server, soulshale_protocol::InboundSender) {
    let files = [
        ("data/t/function/pays.mcfunction", PAYS),
        ("data/t/function/five.mcfunction", SHOPS[0]),
        ("data/t/function/two.mcfunction", SHOPS[1]),
    ];
    let (dir, mut server, inbound) = start_across(name, true, &files);
    console(&mut server, "gamemode creative Visitor");
    console(
        &mut server,
        "execute in minecraft:the_nether run tp Visitor 0 110 0",
    );
    step_until_there(&mut server, FAR);
    reset(&mut server);
    console(&mut server, "scoreboard objectives add t dummy");
    (dir, server, inbound)
}

fn player(server: &mut Server) -> Vec<String> {
    let mut held = state(server);
    held.retain(|s| s.starts_with("far player"));
    held
}

#[test]
fn a_command_counts_what_it_changes_in_another_world() {
    let (dir, mut server, _inbound) = start_counts("counts-told");
    let modify =
        r#"item modify entity Visitor hotbar.8 {"function":"minecraft:set_count","count":2}"#;
    let modifier = "attribute Visitor minecraft:armor modifier add t:a 1 add_value";
    for (line, right) in [
        ("clear Visitor minecraft:oak_log 0", (5, 1)),
        ("clear Visitor minecraft:oak_log", (5, 1)),
        ("clear Visitor minecraft:oak_log", (0, 0)),
        ("clear @a[limit=1,sort=random] minecraft:dirt 3", (3, 1)),
        ("effect give Visitor minecraft:speed 100 1", (1, 1)),
        ("effect give Visitor minecraft:speed 100 0", (0, 0)),
        ("effect clear Visitor minecraft:speed", (1, 1)),
        ("effect clear Visitor", (0, 0)),
        ("experience set Visitor 3 points", (1, 1)),
        ("experience set Visitor 3000 points", (0, 0)),
        ("tag Visitor add x", (1, 1)),
        ("tag Visitor add x", (0, 0)),
        (modifier, (1, 1)),
        (modifier, (0, 0)),
        (modify, (0, 0)),
        // Creative mode.
        ("damage Visitor 1", (0, 0)),
    ] {
        assert_eq!(told(&mut server, line), right, "{line}");
    }
    assert_eq!(
        player(&mut server),
        ["far player: 1 diamond", "far player: 4 dirt"]
    );
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// The lines after it see the count: an item taken is paid once, one that is not there never, also
/// when the player leaves or its answer never comes.
#[test]
fn a_function_pays_for_what_it_took_in_another_world() {
    let (dir, mut server, inbound) = start_counts("counts-paid");
    for paid in ["1 emerald", "1 stick"] {
        late(&mut server, "function t:pays", |_, _| {});
        assert_eq!(
            player(&mut server),
            ["7 dirt", "5 oak_log", paid]
                .map(|s| format!("far player: {s}"))
                .into_iter()
                .chain((paid == "1 stick").then(|| "far player: 1 emerald".to_owned()))
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
        );
    }

    // The command goes with its world: nothing was taken, and nothing is paid.
    reset(&mut server);
    late(&mut server, "function t:pays", |_, global| {
        drop(global.held_commands.take_first());
    });
    assert_eq!(
        player(&mut server),
        ["1 diamond", "1 stick", "5 oak_log", "7 dirt"].map(|s| format!("far player: {s}"))
    );

    // The player leaves before its world's turn: it is saved as paid.
    reset(&mut server);
    let global = Arc::clone(&server.global);
    {
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        run_alone(&mut worlds, &global, "function t:pays");
        drop(inbound);
        worlds.input_part(FAR.index(), &mut Vec::new(), ServerWorld::input_ahead);
    }
    let deadline = Instant::now() + WAIT;
    while global.roster.players.taken() > 0 {
        assert!(Instant::now() < deadline, "the player leaves");
        server.step_once();
    }
    let world = global.world.level.data.dir().to_owned();
    server.shutdown();
    let saved = PlayerDataStore::files(&world).load(VISITOR);
    let saved = format!("{:?}", saved.unwrap().unwrap());
    let has = ["diamond", "emerald", "stick"]
        .map(|item| saved.matches(&format!("minecraft:{item}\"")).count());
    assert_eq!(has, [0, 1, 0], "{saved}");
    let _ = fs::remove_dir_all(&dir);
}

/// As in Vanilla, a function that starts while another one waits for its count runs after it: both
/// are paid with their own price.
#[test]
fn a_function_does_not_run_between_the_lines_of_one_that_waits() {
    let (dir, mut server, _inbound) = start_counts("counts-turns");
    for line in [
        "item replace entity Visitor hotbar.0 with minecraft:diamond 4",
        r#"setblock 8 101 5 minecraft:repeating_command_block{auto:1b,Command:"function t:five"}"#,
        r#"setblock 8 101 7 minecraft:repeating_command_block{auto:1b,Command:"function t:two"}"#,
    ] {
        console(&mut server, line);
    }
    for _ in 0..20 {
        server.step_once();
    }
    settle(&mut server);
    let paid = 4 * 5 + 5 * 2;
    assert_eq!(
        player(&mut server),
        [format!("{paid} emerald"), "7 dirt".to_owned()].map(|s| format!("far player: {s}"))
    );
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// A repeating block takes one diamond a tick, the conditional block after it pays each, also the
/// last one before a command removes the block.
#[test]
fn the_blocks_after_a_command_block_follow_its_count() {
    let (dir, mut server, _inbound) = start_counts("counts-chain");
    console(
        &mut server,
        "item replace entity Visitor hotbar.0 with minecraft:diamond 64",
    );
    for line in [
        r#"setblock 10 101 5 minecraft:chain_command_block[facing=east]{auto:1b,Command:"scoreboard players add ran t 1"}"#,
        r#"setblock 9 101 5 minecraft:chain_command_block[facing=east,conditional=true]{auto:1b,Command:"give Visitor minecraft:emerald 1"}"#,
        r#"setblock 8 101 5 minecraft:repeating_command_block[facing=east]{auto:1b,Command:"clear Visitor minecraft:diamond 1"}"#,
    ] {
        console(&mut server, line);
    }
    for _ in 0..20 {
        server.step_once();
    }
    console(&mut server, "setblock 8 101 5 minecraft:air");
    settle(&mut server);
    let mut has = player(&mut server);
    has.retain(|s| s.ends_with("diamond") || s.ends_with("emerald"));
    let count = |s: &String| s.split(' ').rev().nth(1).unwrap().parse::<i32>().unwrap();
    assert_eq!(has.iter().map(count).sum::<i32>(), 64, "{has:?}");
    assert_eq!(has.len(), 2, "{has:?}");
    let board = server.global.systems.game.scoreboard();
    let ran = board.score("ran", "t").map_or(0, |s| s.value);
    drop(board);
    assert!((19..=21).contains(&ran), "the chain ran {ran} times");
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// A world unloads while its function waits, at once or in the next global phase: what it took is
/// paid.
#[test]
fn a_function_of_a_world_that_unloads_pays_first() {
    let (dir, mut server, _inbound) = start_counts("counts-world-unloads");
    let global = Arc::clone(&server.global);
    for (name, save) in [("at-once", false), ("at-once-saved", true), ("later", true)] {
        reset(&mut server);
        let gone = open(&server.services(), name, 0).unwrap();
        let id = WorldId(u16::try_from(gone.index).unwrap());
        server.step_until_loaded(id);
        for _ in 0..20 {
            server.step_once();
        }
        let run = |worlds: &mut lent::LentWorlds<'_>| {
            crate::commands::run_console_command_at(
                worlds.world(id.index()).unwrap(),
                &NoOtherLevels,
                &global.parts(),
                "function t:pays",
                soulshale_base::Vec3::new(0.0, 101.0, 0.0),
                Feedback::default(),
            );
            assert!(global.held_commands.waiting(), "{name}");
        };
        if name == "later" {
            server.unload_later(id, save);
            let deadline = Instant::now() + WAIT;
            while global.world.dimensions.is_loaded(id) {
                assert!(Instant::now() < deadline, "{name}: the world unloads");
                {
                    let mut worlds = lent::LentWorlds::new(&mut server);
                    worlds.lend();
                    run(&mut worlds);
                }
                server.unload_waiting();
            }
        } else {
            let mut worlds = lent::LentWorlds::new(&mut server);
            worlds.lend();
            run(&mut worlds);
            worlds.unload_now(gone, save).unwrap();
        }
        settle(&mut server);
        let has = player(&mut server);
        assert!(
            has.contains(&"far player: 1 emerald".to_owned()),
            "{name}: {has:?}"
        );
        assert!(
            !has.iter().any(|s| s.ends_with("diamond")),
            "{name}: {has:?}"
        );
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
