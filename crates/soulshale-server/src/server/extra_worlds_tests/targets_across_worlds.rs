//! `execute` modifiers that use the place or a relation of a player of another world: the line acts
//! on it once, there or here as in Vanilla, with the worlds in turn and side by side.

use super::*;

const LINES: &str = r#"execute as @a at @s run scoreboard players add as_at t 1
execute at @a run scoreboard players add at t 1
execute as Visitor at @s run scoreboard players add name t 1
execute at 00000000-0000-0000-0000-000000002646 run scoreboard players add uuid t 1
execute as @a at @s as @a at @s run scoreboard players add nested t 1
execute as @a at @s[tag=yes] run scoreboard players add tagged t 1
execute as @a at @s[tag=no] run scoreboard players add wrong t 1
execute as @a at @s if entity @s[tag=yes,distance=..1] run scoreboard players add near t 1
execute as @a at @s unless entity @s[tag=yes] run scoreboard players add wrong t 1
execute as @a at @s if score @s gate matches 1 run scoreboard players add gated t 1
execute as @a at @s unless score @s gate matches 1 run scoreboard players add wrong t 1
scoreboard players set Visitor gate 0
execute as @a rotated as @s if dimension minecraft:overworld run scoreboard players add rotated t 1
execute as @a facing entity @s eyes if dimension minecraft:overworld run scoreboard players add facing t 1
execute as @a on vehicle if dimension minecraft:overworld at @s if entity @s[type=pig] run scoreboard players add vehicle t 1
execute as @a positioned as @s if dimension minecraft:overworld positioned ~ ~-19 ~ run setblock ~3 ~ ~ minecraft:gold_block
execute store result score stored t as @a at @s run data get entity @s Pos[1]
execute store result score returned t as @a at @s run function t:inner {n:7}
execute as @a at @s run item replace block 0 101 0 container.1 from entity @s hotbar.0
item replace entity @a hotbar.0 with minecraft:air
execute as @a positioned as @s run item replace block 0 101 0 container.2 from entity @s hotbar.1
item replace entity @a hotbar.1 with minecraft:air"#;
const INNER: &str = "$scoreboard players add inner t $(n)
return 5
scoreboard players add wrong t 1";
const LATE: &str = "execute as @a at @s run scoreboard players add ran t 1
execute as @a at @s run item replace block 0 101 0 container.1 from entity @s hotbar.0
item replace entity @a hotbar.0 with minecraft:air";

const SCORES: [(&str, Option<i32>); 16] = [
    ("as_at", Some(1)),
    ("at", Some(1)),
    ("name", Some(1)),
    ("uuid", Some(1)),
    ("nested", Some(1)),
    ("tagged", Some(1)),
    ("near", Some(1)),
    ("gated", Some(1)),
    ("rotated", Some(1)),
    ("facing", Some(1)),
    ("vehicle", Some(1)),
    ("stored", Some(120)),
    ("returned", Some(5)),
    ("inner", Some(7)),
    ("wrong", None),
    ("ran", None),
];

fn start_targets(
    name: &str,
    parallel: bool,
) -> (PathBuf, Server, soulshale_protocol::InboundSender) {
    let files = [
        ("data/t/function/targets.mcfunction", LINES),
        ("data/t/function/inner.mcfunction", INNER),
        ("data/t/function/late.mcfunction", LATE),
    ];
    let (dir, mut server, inbound) = start_across(name, parallel, &files);
    console(&mut server, "gamemode creative Visitor");
    console(&mut server, "tag Visitor add yes");
    (dir, server, inbound)
}

fn clear(server: &mut Server) {
    for line in [
        "scoreboard objectives remove t",
        "scoreboard objectives add gate dummy",
        "scoreboard objectives add t dummy",
        "scoreboard players set Visitor gate 1",
    ] {
        console(server, line);
    }
}

fn scores(server: &Server) -> Vec<(&'static str, Option<i32>)> {
    let board = server.global.systems.game.scoreboard();
    let value = |name| board.score(name, "t").map(|s| s.value);
    SCORES
        .iter()
        .map(|(name, _)| (*name, value(name)))
        .collect()
}

fn targets(name: &str, parallel: bool) {
    let (dir, mut server, _inbound) = start_targets(name, parallel);
    let global = Arc::clone(&server.global);
    for (world, dimension, at) in [
        (HOME, "minecraft:overworld", "home"),
        (FAR, "minecraft:the_nether", "far"),
    ] {
        console(
            &mut server,
            &format!("execute in {dimension} run tp Visitor 0 120 0"),
        );
        step_until_there(&mut server, world);
        reset(&mut server);
        clear(&mut server);
        for line in [
            "summon minecraft:pig 0 120 0 {Tags:[\"seat\"],NoAI:1b,NoGravity:1b}",
            "ride Visitor mount @e[tag=seat,limit=1]",
        ] {
            console(&mut server, &format!("execute in {dimension} run {line}"));
        }
        console(
            &mut server,
            &format!("execute in {dimension} run tp @e[tag=seat] 0 120 0"),
        );
        {
            let mut worlds = lent::LentWorlds::new(&mut server);
            worlds.lend();
            run_alone(&mut worlds, &global, "function t:targets");
        }
        settle(&mut server);
        assert_eq!(scores(&server), SCORES, "{name}: {at}");
        let gone = ["home player: 1 diamond", "home player: 5 oak_log"];
        let (chest, dirt) = (
            format!("{at} chest: 1 diamond"),
            format!("{at} player: 7 dirt"),
        );
        let more = [&chest, "home chest: 5 oak_log", "home 3 gold_block", &dirt];
        let gone = [gone[0], gone[1], "home player: 7 dirt"];
        assert_eq!(state(&mut server), expected(&gone, &more), "{name}: {at}");
        console(&mut server, "ride Visitor dismount");
        console(
            &mut server,
            &format!("execute in {dimension} run kill @e[tag=seat]"),
        );
        // The dead pig is gone before the next one.
        for _ in 0..25 {
            server.step_once();
        }
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn targets_of_other_worlds_in_turn_are_reached_once() {
    targets("targets-sequential", false);
}

#[test]
fn targets_of_other_worlds_side_by_side_are_reached_once() {
    targets("targets-parallel", true);
}

/// The player changes worlds, dies or leaves while the line is on its way: it runs once or not at
/// all, and the item is there once.
#[test]
fn a_target_that_goes_first_is_reached_once_or_not_at_all() {
    let (dir, mut server, _inbound) = start_targets("targets-late", true);
    let services = server.services();
    let [home, far] = [HOME, FAR].map(|w| handle(&services, w));
    let ran = |server: &Server| {
        let board = server.global.systems.game.scoreboard();
        board.score("ran", "t").map(|s| s.value)
    };

    reset(&mut server);
    clear(&mut server);
    go_now(&mut server, far);
    late(&mut server, "function t:late", |worlds, _| go(worlds, home));
    assert_eq!(ran(&server), Some(1), "moved");
    assert_eq!(
        state(&mut server),
        expected(&["home player: 1 diamond"], &["home chest: 1 diamond"]),
        "moved"
    );

    let own = [
        "home player: 1 diamond",
        "home player: 5 oak_log",
        "home player: 7 dirt",
    ];
    go_now(&mut server, far);
    console(&mut server, "gamemode survival Visitor");
    reset(&mut server);
    clear(&mut server);
    late(&mut server, "function t:late", |worlds, global| {
        let w = worlds.world(FAR.index()).unwrap();
        let id = w.entities().player_by_uuid(VISITOR).unwrap();
        let frame = Arc::clone(w.frame());
        let player = w.entities_mut().player_mut(id).unwrap();
        player.connection.movement.mark_client_loaded();
        crate::survival::WorldSurvival::die(
            w.level_mut(),
            global,
            &frame,
            "minecraft:the_nether",
            id,
        );
    });
    let dropped = [
        "far item: 1 diamond",
        "far item: 5 oak_log",
        "far item: 7 dirt",
    ];
    assert_eq!(ran(&server), Some(1), "died");
    assert_eq!(state(&mut server), expected(&own, &dropped), "died");

    reset(&mut server);
    clear(&mut server);
    late(&mut server, "function t:late", |worlds, global| {
        let w = worlds.world(FAR.index()).unwrap();
        let how = crate::players::Leave::Disconnected;
        let leaving = w.leave_start(global, VISITOR, how).unwrap();
        w.leave_end(global, leaving, None);
    });
    assert_eq!(ran(&server), None, "left");
    assert_eq!(state(&mut server), expected(&own, &[]), "left");
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
