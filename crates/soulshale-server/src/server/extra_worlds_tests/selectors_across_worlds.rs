//! Selectors that ask about a player of another world: read there when that world is at hand, else
//! as it published the player, with the tags the running function changed.

use super::*;

/// What a world that ticks beside the player's knows too.
const PUBLISHED: &str = "tag @a add sel
execute as @a[tag=sel] run scoreboard players add as t 1
execute as @a[tag=!sel] run scoreboard players add wrong t 1
execute as @a[tag=] run scoreboard players add wrong t 1
execute as @a if entity @s[tag=sel] run scoreboard players add own t 1
execute as @a unless entity @s[tag=sel] run scoreboard players add wrong t 1
execute unless entity @a[tag=sel] run scoreboard players add wrong t 1
execute store result score count t if entity @a[tag=sel,limit=1]
execute as @a[level=7] run scoreboard players add level t 1
execute as @a[level=8..] run scoreboard players add wrong t 1
execute as @a[x_rotation=40..50] run scoreboard players add rotation t 1
execute as @a[x_rotation=-10..10] run scoreboard players add wrong t 1
give @a[tag=sel] emerald 1
execute as @a[tag=sel] run tag @s remove sel
give @a[tag=sel] emerald 1
execute if entity @a[tag=sel] run scoreboard players add wrong t 1";
/// What only the player's world knows.
const THERE: &str = r#"execute as @a[nbt={SelectedItem:{id:"minecraft:diamond"}}] run scoreboard players add nbt t 1
execute as @a[nbt=!{SelectedItem:{id:"minecraft:diamond"}}] run scoreboard players add wrong t 1
execute as @a if entity @s[nbt={SelectedItem:{id:"minecraft:diamond"}}] run scoreboard players add nbt_own t 1
execute as @e[tag=mob] run scoreboard players add mob t 1
execute as 00000000-0000-0000-0000-000000002686 run scoreboard players add mob_uuid t 1"#;
const FILES: [(&str, &str); 4] = [
    ("data/t/function/published.mcfunction", PUBLISHED),
    ("data/t/function/there.mcfunction", THERE),
    (
        "data/t/function/pay.mcfunction",
        "execute as @a[tag=pay] run function t:paid",
    ),
    (
        "data/t/function/paid.mcfunction",
        "give @s emerald 1\ntag @s remove pay",
    ),
];

const SCORES: [(&str, i32); 5] = [
    ("as", 1),
    ("own", 1),
    ("count", 1),
    ("level", 1),
    ("rotation", 1),
];
const THERE_SCORES: [(&str, i32); 4] = [("nbt", 1), ("nbt_own", 1), ("mob", 1), ("mob_uuid", 1)];

fn prepare(server: &mut Server) {
    reset(server);
    for line in [
        "scoreboard objectives remove t",
        "scoreboard objectives add t dummy",
        "xp set Visitor 7 levels",
    ] {
        console(server, line);
    }
    // The end of a tick publishes the level.
    server.step_once();
}

fn check(server: &Server, name: &str, there: bool) {
    let board = server.global.systems.game.scoreboard();
    let value = |name| board.score(name, "t").map(|s| s.value);
    for (score, expected) in SCORES {
        assert_eq!(value(score), Some(expected), "{name}: {score}");
    }
    for (score, expected) in THERE_SCORES {
        assert_eq!(value(score), there.then_some(expected), "{name}: {score}");
    }
    assert_eq!(value("wrong"), None, "{name}");
}

fn emeralds(server: &mut Server) -> Vec<String> {
    let mut found = state(server);
    found.retain(|s| s.contains("player") && s.contains("emerald"));
    found
}

fn selectors(name: &str, parallel: bool) {
    let (dir, mut server, _inbound) = start_across(name, parallel, &FILES);
    console(&mut server, "gamemode creative Visitor");
    let global = Arc::clone(&server.global);
    console(
        &mut server,
        "execute in minecraft:the_nether run tp Visitor 0 120 0 0 45",
    );
    step_until_there(&mut server, FAR);
    console(
        &mut server,
        "execute in minecraft:the_nether run summon pig 0 120 0 {Tags:[\"mob\"],NoAI:1b,NoGravity:1b,UUID:[I;0,0,0,9862]}",
    );
    let once = ["far player: 1 emerald"];

    prepare(&mut server);
    {
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        run_alone(&mut worlds, &global, "function t:published");
        run_alone(&mut worlds, &global, "function t:there");
    }
    settle(&mut server);
    check(&server, &format!("{name}, not at hand"), false);
    assert_eq!(emeralds(&mut server), once, "{name}, not at hand");

    prepare(&mut server);
    console(&mut server, "function t:published");
    console(&mut server, "function t:there");
    settle(&mut server);
    check(&server, &format!("{name}, at hand"), true);
    assert_eq!(emeralds(&mut server), once, "{name}, at hand");

    // A function that takes the tag it pays for runs again before the other world got to it.
    prepare(&mut server);
    console(&mut server, "tag Visitor add pay");
    late(&mut server, "function t:pay", |worlds, global| {
        run_alone(worlds, global, "function t:pay");
    });
    console(&mut server, "function t:pay");
    assert_eq!(emeralds(&mut server), once, "{name}, paid");
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn selectors_of_other_worlds_in_turn_find_what_is_there() {
    selectors("selectors-sequential", false);
}

#[test]
fn selectors_of_other_worlds_side_by_side_find_what_is_there() {
    selectors("selectors-parallel", true);
}
