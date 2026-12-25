//! Functions with a line that needs another world: with the worlds side by side the rest waits for
//! the end of the tick, and everything is as with the worlds in turn.

use super::*;

const TICKS: &str = r#"{"values":["t:first","t:second"]}"#;
/// An apple only when a player attacks.
const HUNTED: &str = r#"{"type":"minecraft:entity","pools":[{"rolls":1,"entries":[
    {"type":"minecraft:item","name":"minecraft:apple"}],"condition":
    {"type":"minecraft:entity_properties","entity":"attacker","predicate":{"minecraft:entity_type":"minecraft:player"}}}]}"#;

const FILES: [(&str, &str); 14] = [
    ("data/minecraft/tags/function/tick.json", TICKS),
    ("data/minecraft/loot_table/entities/zombie.json", HUNTED),
    (
        "data/t/function/init.mcfunction",
        "scoreboard objectives add t dummy
scoreboard players set made t 0
scoreboard players set seen t 0
scoreboard players set right t 0",
    ),
    (
        "data/t/function/first.mcfunction",
        "execute in minecraft:the_nether run scoreboard players add made t 1",
    ),
    (
        "data/t/function/second.mcfunction",
        "execute if score made t > seen t run scoreboard players add right t 1
scoreboard players operation seen t = made t",
    ),
    (
        "data/t/function/read.mcfunction",
        "execute in minecraft:the_nether run setblock 5 101 0 minecraft:gold_block
execute in minecraft:the_nether if block 5 101 0 minecraft:gold_block run scoreboard players set block t 1
item replace entity Visitor hotbar.7 with minecraft:emerald 4
execute if items entity Visitor hotbar.7 minecraft:emerald run scoreboard players set item t 1
execute store result score count t run item modify entity Visitor hotbar.0 t:two",
    ),
    (
        "data/t/function/inner.mcfunction",
        "execute in minecraft:the_nether run return 7
scoreboard players set after t 1",
    ),
    (
        "data/t/function/run.mcfunction",
        "execute in minecraft:the_nether run return run data get block 0 101 0 z
scoreboard players set after t 1",
    ),
    (
        "data/t/function/return.mcfunction",
        "execute store result score inner t run function t:inner
execute store result score run t run function t:run
scoreboard players set last t 1",
    ),
    (
        "data/t/function/there.mcfunction",
        "execute in minecraft:the_nether if block 0 101 0 minecraft:chest run return 1
return fail",
    ),
    (
        "data/t/function/if.mcfunction",
        "execute if function t:there run scoreboard players set yes t 1
execute unless function t:there run scoreboard players set no t 1",
    ),
    (
        "data/t/function/tagged.mcfunction",
        "execute as @a[tag=x] run scoreboard players add as t 1
execute as @a[tag=!x] run scoreboard players add not t 1
scoreboard players set @a[tag=x] t 5",
    ),
    ("data/t/item_modifier/two.json", TWO),
    (
        "data/t/function/attack.mcfunction",
        "execute store result score hunted t run loot insert 0 101 0 kill @e[tag=carrier,limit=1]
execute as Visitor in minecraft:the_nether store result score drops t run loot insert 0 101 0 kill @e[tag=carrier,limit=1]",
    ),
];

fn score(server: &Server, name: &str) -> Option<i32> {
    let board = server.global.systems.game.scoreboard();
    board.score(name, "t").map(|s| s.value)
}

fn scores(server: &Server, names: &[&str]) -> Vec<Option<i32>> {
    names.iter().map(|name| score(server, name)).collect()
}

/// Runs the function `name` in the overworld's tick.
fn run(server: &mut Server, name: &str) {
    console(server, &format!("schedule function t:{name} 1t"));
    for _ in 0..3 {
        server.step_once();
    }
}

fn go_through(name: &str, parallel: bool) {
    let (dir, mut server, _inbound) = start_across(name, parallel, &FILES);
    load_loot(&dir, &mut server, "t:read");
    console(&mut server, "function t:init");
    fill_hotbar(&mut server, HOME);

    // The second function of a tick follows the first, which waits.
    for _ in 0..10 {
        server.step_once();
    }
    let made = score(&server, "made");
    assert!(made >= Some(10), "{name}: {made:?}");
    assert_eq!(score(&server, "right"), made, "{name}: in order");

    // The player is in the other world, too.
    for home in [true, false] {
        for score in ["block", "item", "count"] {
            console(&mut server, &format!("scoreboard players reset {score} t"));
        }
        run(&mut server, "read");
        assert_eq!(
            scores(&server, &["block", "item", "count"]),
            [Some(1), Some(1), Some(1)],
            "{name}: read, home: {home}"
        );
        on(&mut server, FAR, |w| {
            let air = blocks::AIR.default_state();
            w.level_mut().set_block(SITE[2], air, 2);
        });
        if home {
            console(
                &mut server,
                "execute in minecraft:the_nether run tp Visitor 0 110 0",
            );
            step_until_there(&mut server, FAR);
            fill_hotbar(&mut server, FAR);
        }
    }

    // Its tags are only known there.
    console(&mut server, "tag Visitor add x");
    run(&mut server, "tagged");
    assert_eq!(
        scores(&server, &["as", "not", "Visitor"]),
        [Some(1), None, Some(5)],
        "{name}: tagged"
    );

    run(&mut server, "return");
    assert_eq!(
        scores(&server, &["inner", "run", "after", "last"]),
        [Some(7), Some(0), None, Some(1)],
        "{name}: return"
    );
    run(&mut server, "if");
    assert_eq!(
        scores(&server, &["yes", "no"]),
        [Some(1), None],
        "{name}: if function"
    );

    // The victim in another world than the line, then than the attacker.
    console(&mut server, "tp Visitor 0 110 0");
    step_until_there(&mut server, HOME);
    console(
        &mut server,
        "execute in minecraft:the_nether run summon minecraft:zombie 4 102 0 {Tags:[\"carrier\"],NoAI:1b,NoGravity:1b,PersistenceRequired:1b}",
    );
    run(&mut server, "attack");
    assert_eq!(
        scores(&server, &["hunted", "drops"]),
        [Some(0), Some(1)],
        "{name}: attack"
    );
    assert_eq!(server.global.held_commands.executions(), 0);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn functions_across_worlds_in_turn_go_line_by_line() {
    go_through("functions-sequential", false);
}

#[test]
fn functions_across_worlds_side_by_side_go_line_by_line() {
    go_through("functions-parallel", true);
}

/// A save in the middle of a function has all of it; without its world a line fails and the
/// function goes on.
fn saved_and_lost(name: &str, parallel: bool) {
    let (dir, mut server, _inbound) = start_cases(name, parallel);
    let case = CASES.iter().find(|c| c.name == "data-storage").unwrap();
    let line = format!("function t:{}", case.name);

    reset(&mut server);
    late(&mut server, &line, |worlds, global| {
        assert_eq!(global.held_commands.executions(), 1, "{name}");
        assert!(worlds.capture_group(), "{name}");
        assert_eq!(global.held_commands.executions(), 0, "{name}: saved whole");
        let home = worlds.world(0).unwrap().level_mut();
        let Some(BlockEntity::Container(c)) = home.block_entity(CHEST) else {
            panic!("the chest");
        };
        assert!(c.items[0].is_empty(), "{name}: the last line ran");
    });
    assert_eq!(
        state(&mut server),
        expected(case.gone, case.more),
        "{name}: saved"
    );

    reset(&mut server);
    late(&mut server, "function t:clone-move", |worlds, global| {
        let execution = global.held_commands.take_execution().unwrap();
        let home = worlds.world(0).unwrap();
        let none = soulshale_command_exec::OtherLevels::none();
        soulshale_command_exec::go_on(home, none, &global.parts(), execution);
        assert_eq!(global.held_commands.executions(), 0, "{name}: waits once");
    });
    assert_eq!(
        state(&mut server),
        expected(&["home 4 gold_block"], &["home 4 stone"]),
        "{name}: no other world"
    );
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_waiting_function_in_turn_is_saved_whole() {
    saved_and_lost("saved-sequential", false);
}

#[test]
fn a_waiting_function_side_by_side_is_saved_whole() {
    saved_and_lost("saved-parallel", true);
}

fn die(worlds: &mut lent::LentWorlds<'_>, global: &Arc<Global>) {
    let w = worlds.world(0).unwrap();
    let id = w.entities().player_by_uuid(VISITOR).unwrap();
    let frame = Arc::clone(w.frame());
    let player = w.entities_mut().player_mut(id).unwrap();
    player.connection.movement.mark_client_loaded();
    let level = w.level_mut();
    crate::survival::WorldSurvival::die(level, global, &frame, "minecraft:overworld", id);
}

/// A copy and the line that empties the slot never have a line that waits, or a tick of the
/// worlds, between them.
fn kept_together(name: &str, parallel: bool) {
    let (dir, mut server, _inbound) = start_cases(name, parallel);
    let moved = (["home player: 1 diamond"], ["far chest: 1 diamond"]);

    // Two command blocks: the second one is behind the first, which waits.
    let copy = "execute in minecraft:the_nether run item replace block 0 101 0 container.0 from entity Visitor hotbar.0";
    let clear = "item replace entity Visitor hotbar.0 with minecraft:air";
    reset(&mut server);
    late(&mut server, copy, |worlds, global| {
        run_alone(worlds, global, clear);
        assert_eq!(global.held_commands.executions(), 2, "{name}");
    });
    assert_eq!(state(&mut server), expected(&moved.0, &moved.1), "{name}");

    // Stopped between the two once, the function waits before its first line from then on.
    reset(&mut server);
    let kept = (["home player: 1 diamond"], ["home chest: 1 diamond"]);
    late(&mut server, "function t:split", |_, _| {});
    assert_eq!(state(&mut server), expected(&kept.0, &kept.1), "{name}");
    reset(&mut server);
    console(&mut server, "gamemode survival Visitor");
    late(&mut server, "function t:split", die);
    let own = [
        "home player: 1 diamond",
        "home player: 5 oak_log",
        "home player: 7 dirt",
    ];
    let dropped = [
        "home item: 1 diamond",
        "home item: 5 oak_log",
        "home item: 7 dirt",
    ];
    assert_eq!(state(&mut server), expected(&own, &dropped), "{name}: died");
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_copy_and_what_empties_the_slot_in_turn_stay_together() {
    kept_together("together-sequential", false);
}

#[test]
fn a_copy_and_what_empties_the_slot_side_by_side_stay_together() {
    kept_together("together-parallel", true);
}
