//! The `everyday-*` scenarios: short scenes of what players, plugins and data packs do on real
//! servers and no other scenario measures. Soulshale only, in its default profile (`balanced`),
//! every night. They guard its own speed and are no comparison with other servers, so the
//! report leaves them out ([`super::report`]).
//!
//! Each scene gets a new flat world and runs as a data pack: `setup` builds it, `players` places
//! the bots, `once` runs at the start of the measured window and `tick` in every tick from before
//! it. `ready` must hold at the end of the setup, so a scene that was not built is an error and
//! no fast measurement.

use super::{Better, Ctx, Kind, Scenario, options, reset, start_with};
use crate::Result;
use crate::loadtest::{Session, Target, bench_cmd, bench_json};
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::io::Write as _;
use std::process::{Command, Stdio};
use std::time::Duration;

/// Seconds the scene runs before the measured window, and the window.
const WARM: u64 = 5;
const HOLD: u64 = 20;
/// The longest wait for the chunks around the bots.
const VIEW_MAX: Duration = Duration::from_secs(60);
/// The first block above the grass of the flat world.
const G: i32 = -60;
/// What the names of these scenarios start with; `benchmarks/gate.toml` names all of them
/// `everyday`.
pub(super) const PREFIX: &str = "everyday-";
const PACK: &str = "/opt/soulshale/30901/world/datapacks/bench";

/// One scene ([`super::Kind::Everyday`]).
#[derive(Default)]
pub(super) struct Scene {
    bots: usize,
    /// What the bots do (`tools/loadbot` movement spec), empty: they stand still.
    movement: &'static str,
    setup: Vec<String>,
    /// The condition of `execute if` that holds once the scene is built, empty: nothing to check.
    ready: String,
    players: Vec<String>,
    tick: Vec<String>,
    once: Vec<String>,
}

const fn scenario(
    name: &'static str,
    title: &'static str,
    what: &'static str,
    scene: fn() -> Scene,
) -> Scenario {
    Scenario {
        name,
        title,
        what,
        servers: &["soulshale-paper"],
        headline: ("mean MSPT", "ms", Better::Lower),
        kind: Kind::Everyday(scene),
    }
}

pub(super) const ARMOR_STANDS: Scenario = scenario(
    "everyday-armor-stands",
    "Everyday: 2 000 armor stands",
    "2 000 armor stands, half of them with a player head, among 50 players who look around.",
    || Scene {
        bots: 50,
        movement: "look",
        setup: grid(2000, 50, 2)
            .map(|(i, x, z)| {
                let head = ["", " {NoGravity:1b,equipment:{head:{id:\"player_head\"}}}"][i % 2];
                format!("summon armor_stand {x} {G} {z}{head}")
            })
            .collect(),
        ready: entities("armor_stand", 2000),
        players: crowd(50, (0, 0), (100, 80)),
        ..Scene::default()
    },
);

pub(super) const SIGNS_AND_MAPS: Scenario = scenario(
    "everyday-signs-and-maps",
    "Everyday: walls of signs and maps",
    "3 072 written signs and 1 536 item frames with maps on eight walls, 50 players who look \
     around.",
    || {
        let mut setup = Vec::new();
        for z in (0..48).step_by(6) {
            setup.push(format!("fill 0 {G} {z} 63 {} {z} stone", G + 5));
            setup.push(format!(
                "fill 0 {G} {0} 63 {1} {0} oak_wall_sign[facing=south]{{front_text:{{messages:\
                 [\"a\",\"b\",\"c\",\"d\"]}}}}",
                z + 1,
                G + 5
            ));
            for x in 0..64 {
                for y in 0..3 {
                    setup.push(format!(
                        "summon item_frame {x} {} {} {{Facing:2b,Item:{{id:\"filled_map\",\
                         count:1,components:{{map_id:{}}}}}}}",
                        G + y,
                        z - 1,
                        (x * 3 + y) % 48
                    ));
                }
            }
        }
        Scene {
            bots: 50,
            movement: "look",
            setup,
            ready: entities("item_frame", 1536),
            players: crowd(50, (0, 3), (64, 46)),
            ..Scene::default()
        }
    },
);

pub(super) const DISPLAYS: Scenario = scenario(
    "everyday-displays",
    "Everyday: 4 000 block displays",
    "4 000 block displays, as holograms and decorations use them, among 50 players who look \
     around.",
    || Scene {
        bots: 50,
        movement: "look",
        setup: grid(4000, 80, 1)
            .map(|(_, x, z)| {
                format!("summon block_display {x} {G} {z} {{block_state:{{Name:\"stone\"}}}}")
            })
            .collect(),
        ready: entities("block_display", 4000),
        players: crowd(50, (0, 0), (80, 50)),
        ..Scene::default()
    },
);

pub(super) const ACTION_BARS: Scenario = scenario(
    "everyday-action-bars",
    "Everyday: an action bar for every player",
    "A data pack gives each of 100 players an own action bar with a score and the player's name, \
     and particles around the player, in every tick.",
    || Scene {
        bots: 100,
        setup: lines(&["scoreboard objectives add a dummy"]),
        players: crowd(100, (0, 0), (100, 100)),
        tick: lines(&[
            "execute as @a run scoreboard players add @s a 1",
            "execute as @a run title @s actionbar [{\"text\":\"Mana \"},{\"score\":{\"name\":\
             \"@s\",\"objective\":\"a\"},\"color\":\"aqua\"},{\"text\":\" / 100 \"},\
             {\"selector\":\"@s\"}]",
            "execute as @a at @s run particle flame ~ ~1 ~ 0.2 0.2 0.2 0 5",
        ]),
        ..Scene::default()
    },
);

pub(super) const SIDEBAR: Scenario = scenario(
    "everyday-sidebar",
    "Everyday: sidebar, boss bars and teams",
    "A data pack updates a sidebar of 15 lines with team suffixes, a boss bar, the action bar and \
     the scores in the player list for 100 players in every tick.",
    || {
        let mut setup = lines(&[
            "scoreboard objectives add side dummy \"Board\"",
            "scoreboard objectives setdisplay sidebar side",
            "scoreboard objectives add hp health",
            "scoreboard objectives setdisplay below_name hp",
            "scoreboard objectives add kills dummy",
            "scoreboard objectives setdisplay list kills",
            "bossbar add bench:x \"Boss\"",
        ]);
        let mut tick = Vec::new();
        for i in 0..15 {
            setup.push(format!("team add l{i}"));
            setup.push(format!("team join l{i} line{i}"));
            tick.push(format!("scoreboard players add line{i} side 1"));
            tick.push(format!(
                "team modify l{i} suffix {{\"score\":{{\"name\":\"line{i}\",\"objective\":\"side\"}}}}"
            ));
        }
        tick.extend(lines(&[
            "execute store result bossbar bench:x value run scoreboard players get line0 side",
            "bossbar set bench:x name {\"score\":{\"name\":\"line1\",\"objective\":\"side\"}}",
            "title @a actionbar [{\"text\":\"Coins: \"},{\"score\":{\"name\":\"line2\",\
             \"objective\":\"side\"}}]",
            "scoreboard players add @a kills 1",
        ]));
        let mut players = crowd(100, (0, 0), (100, 100));
        players.push("bossbar set bench:x players @a".to_owned());
        Scene {
            bots: 100,
            setup,
            players,
            tick,
            ..Scene::default()
        }
    },
);

pub(super) const PACK_EXECUTE: Scenario = scenario(
    "everyday-pack-execute",
    "Everyday: a data pack full of execute commands",
    "750 commands in every tick, as large data packs run them: scores, `execute if score`, \
     `execute if block` and `execute as @a` for 20 players.",
    || Scene {
        bots: 20,
        setup: lines(&[
            "scoreboard objectives add a dummy",
            "scoreboard objectives add b dummy",
        ]),
        players: crowd(20, (0, 0), (60, 60)),
        tick: (0..150)
            .flat_map(|i| {
                let t = i % 20;
                [
                    format!("scoreboard players add #t{t} a 1"),
                    format!(
                        "execute if score #t{t} a matches {}.. run scoreboard players operation \
                         #x{t} b += #t{t} a",
                        i * 7
                    ),
                    format!(
                        "execute if block {} -61 {} minecraft:stone run scoreboard players set \
                         #t{t} a 0",
                        i % 16,
                        i / 16
                    ),
                    "execute as @a if score @s a matches 1.. run scoreboard players remove @s a 1"
                        .to_owned(),
                    "execute as @a at @s if block ~ ~-1 ~ minecraft:diamond_block run effect give \
                     @s minecraft:speed 1 1"
                        .to_owned(),
                ]
            })
            .collect(),
        ..Scene::default()
    },
);

pub(super) const INVENTORY_COMMANDS: Scenario = scenario(
    "everyday-inventory-commands",
    "Everyday: inventory commands for every player",
    "A data pack takes an item from each of 100 players, gives one back, adds experience and rolls \
     a loot table for each of them, in every tick.",
    || {
        let mut players = crowd(100, (0, 0), (100, 100));
        players.push("clear @a".to_owned());
        Scene {
            bots: 100,
            players,
            tick: lines(&[
                "clear @a stick 1",
                "give @a stick 1",
                "xp add @a 1 points",
                "execute as @a run loot give @s loot minecraft:gameplay/fishing",
            ]),
            ..Scene::default()
        }
    },
);

pub(super) const NBT_SELECTORS: Scenario = scenario(
    "everyday-nbt-selectors",
    "Everyday: selectors that read NBT",
    "A data pack looks for players by the item in their hand and for 300 armor stands by their \
     NBT, and reads values of them, in every tick.",
    || {
        let mut setup = lines(&["scoreboard objectives add a dummy"]);
        setup.extend(grid(300, 25, 3).map(|(i, x, z)| {
            format!(
                "summon armor_stand {x} {G} {z} {{Tags:[\"k{}\"],NoGravity:1b}}",
                i % 10
            )
        }));
        Scene {
            bots: 20,
            setup,
            ready: entities("armor_stand", 300),
            players: crowd(20, (0, 0), (60, 60)),
            tick: (0..5)
                .flat_map(|i| {
                    [
                        "execute as @a[nbt={SelectedItem:{id:\"minecraft:stick\"}}] run effect \
                         give @s speed 1"
                            .to_owned(),
                        "execute as @a store result score @s a run data get entity @s Health"
                            .to_owned(),
                        format!(
                            "execute as @e[type=armor_stand,nbt={{NoGravity:1b}},tag=k{i}] run tag \
                             @s add x"
                        ),
                        format!(
                            "execute as @e[type=armor_stand,tag=k{i}] run data get entity @s Pos[0]"
                        ),
                    ]
                })
                .collect(),
            ..Scene::default()
        }
    },
);

pub(super) const COMMAND_BLOCKS: Scenario = scenario(
    "everyday-command-blocks",
    "Everyday: 500 command blocks",
    "100 repeating command blocks that check the block under each of 20 players, each with a \
     chain of four command blocks on top.",
    || {
        let mut setup = lines(&["scoreboard objectives add a dummy"]);
        for (i, x, z) in grid(100, 10, 2) {
            let (x, z) = (x - 20, z - 60);
            setup.push(format!(
                "setblock {x} {G} {z} repeating_command_block[facing=up]{{auto:1b,Command:\
                 \"execute as @a at @s if block ~ ~-1 ~ stone run scoreboard players add @s a 1\"}}"
            ));
            for y in 1..5 {
                setup.push(format!(
                    "setblock {x} {} {z} chain_command_block[facing=up]{{auto:1b,Command:\
                     \"scoreboard players add #c{i} a 1\"}}",
                    G + y
                ));
            }
        }
        Scene {
            bots: 20,
            setup,
            ready: format!("block -2 {} -42 chain_command_block", G + 4),
            players: crowd(20, (0, 0), (60, 60)),
            ..Scene::default()
        }
    },
);

pub(super) const RESTING_HOPPERS: Scenario = scenario(
    "everyday-resting-hoppers",
    "Everyday: 9 216 hoppers with nothing to do",
    "9 216 empty hoppers between empty chests, as in the storage rooms of a large base at rest.",
    || Scene {
        bots: 5,
        setup: (0..4)
            .flat_map(|k| {
                let y = G + k * 3;
                [
                    format!("fill 0 {y} 0 47 {y} 47 chest"),
                    format!("fill 0 {0} 0 47 {0} 47 hopper", y + 1),
                ]
            })
            .collect(),
        ready: format!("block 47 {} 47 hopper", G + 10),
        players: crowd(5, (50, 0), (60, 40)),
        ..Scene::default()
    },
);

pub(super) const ITEM_SORTER: Scenario = scenario(
    "everyday-item-sorter",
    "Everyday: a storage hall with 640 item filters",
    "640 slices of an item sorter: a barrel, a hopper that lets one kind of item through, the \
     hopper line above it, a comparator and redstone dust. Eight chests feed the lines.",
    || {
        const ITEMS: [&str; 10] = [
            "stone",
            "dirt",
            "oak_log",
            "iron_ingot",
            "coal",
            "bread",
            "sand",
            "cobblestone",
            "bone",
            "string",
        ];
        let stacks = |n: usize, item: &dyn Fn(usize) -> &'static str| {
            let all: Vec<String> = (0..n)
                .map(|k| format!("{{Slot:{k}b,id:\"{}\",count:64}}", item(k)))
                .collect();
            all.join(",")
        };
        let mut setup = Vec::new();
        for z in (0..40).step_by(5) {
            for x in 0..80 {
                let item = ITEMS[x % 10];
                let paper = [1, 2, 3, 4]
                    .map(|k| format!("{{Slot:{k}b,id:\"paper\",count:1}}"))
                    .join(",");
                let facing = if x < 79 { "east" } else { "down" };
                setup.push(format!(
                    "setblock {x} {G} {z} barrel{{Items:[{}]}}",
                    stacks(20, &|_| item)
                ));
                setup.push(format!(
                    "setblock {x} {} {z} hopper[facing=down]{{Items:[{{Slot:0b,id:\"{item}\",\
                     count:41}},{paper}]}}",
                    G + 1
                ));
                setup.push(format!(
                    "setblock {x} {} {z} hopper[facing={facing}]",
                    G + 2
                ));
                setup.push(format!("setblock {x} {G} {} stone", z + 1));
                setup.push(format!(
                    "setblock {x} {} {} comparator[facing=north]",
                    G + 1,
                    z + 1
                ));
                setup.push(format!("setblock {x} {G} {} stone", z + 2));
                setup.push(format!("setblock {x} {} {} redstone_wire", G + 1, z + 2));
            }
            setup.push(format!(
                "setblock 0 {} {z} chest{{Items:[{}]}}",
                G + 3,
                stacks(27, &|k| ITEMS[k % 10])
            ));
        }
        Scene {
            bots: 5,
            setup,
            ready: format!("block 79 {} 37 redstone_wire", G + 1),
            players: crowd(5, (0, 42), (40, 50)),
            ..Scene::default()
        }
    },
);

pub(super) const CRAFTERS: Scenario = scenario(
    "everyday-crafters",
    "Everyday: 400 crafters",
    "400 crafters filled with logs, all triggered by redstone every half second, which throw out \
     what they crafted.",
    || {
        let (from, to) = (format!("fill 1 {G} 0 58 {G} 57"), "replace");
        let mut setup = lines(&["scoreboard objectives add a dummy"]);
        setup.extend(grid(400, 20, 3).map(|(_, x, z)| {
            format!(
                "setblock {x} {G} {z} crafter[orientation=up_north]{{Items:[{{Slot:0b,\
                 id:\"oak_log\",count:64}}]}}"
            )
        }));
        Scene {
            bots: 5,
            setup,
            ready: format!("block 57 {G} 57 crafter"),
            players: crowd(5, (70, 0), (80, 40)),
            tick: vec![
                "scoreboard players add #c a 1".to_owned(),
                format!("execute if score #c a matches 5 run {from} redstone_block {to} air"),
                format!("execute if score #c a matches 10 run {from} air {to} redstone_block"),
                "execute if score #c a matches 10.. run scoreboard players set #c a 0".to_owned(),
            ],
            ..Scene::default()
        }
    },
);

pub(super) const WATER_RELEASE: Scenario = scenario(
    "everyday-water-release",
    "Everyday: a lot of water at once",
    "The floor under a 61 × 61 × 3 basin of water disappears at the start of the measurement and \
     the water falls 20 blocks. The longest tick is the value to watch.",
    || Scene {
        bots: 10,
        setup: vec![
            format!("fill 0 {0} 0 60 {0} 60 stone", G + 20),
            format!("fill 0 {} 0 60 {} 60 water", G + 21, G + 23),
        ],
        ready: format!("block 60 {} 60 water", G + 23),
        players: crowd(10, (70, 0), (90, 60)),
        once: vec![format!("fill 0 {0} 0 60 {0} 60 air", G + 20)],
        ..Scene::default()
    },
);

pub(super) const BUILDERS: Scenario = scenario(
    "everyday-builders",
    "Everyday: 100 players who build",
    "100 players in survival mode on 100 × 100 blocks walk, place blocks and break them again.",
    || {
        let mut players = crowd(100, (0, 0), (100, 100));
        players.extend(lines(&["give @a dirt 64", "gamemode survival @a"]));
        Scene {
            bots: 100,
            movement: "survival",
            players,
            ..Scene::default()
        }
    },
);

fn lines(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

/// `n` places in rows of `width`, `step` blocks apart: number, x, z.
fn grid(n: usize, width: usize, step: usize) -> impl Iterator<Item = (usize, i32, i32)> {
    let at = move |i: usize| i32::try_from(i * step).unwrap_or(0);
    (0..n).map(move |i| (i, at(i % width), at(i / width)))
}

/// Teleports the `n` bots onto an even grid between two corners (x, z).
fn crowd(n: usize, from: (i32, i32), to: (i32, i32)) -> Vec<String> {
    let (dx, dz) = (f64::from(to.0 - from.0), f64::from(to.1 - from.1));
    let width = (n as f64 * dx / dz).sqrt() as usize + 1;
    let rows = n.div_ceil(width);
    (0..n)
        .map(|i| {
            format!(
                "tp bot{i:05} {:.1} {G} {:.1}",
                f64::from(from.0) + (i % width) as f64 * dx / width as f64,
                f64::from(from.1) + (i / width) as f64 * dz / rows as f64,
            )
        })
        .collect()
}

/// [`Scene::ready`]: that many entities of the type exist.
fn entities(kind: &str, n: usize) -> String {
    format!("score #{kind} bench matches {n}")
}

/// The shell script that writes the scene's data pack into the new world.
fn pack(scene: &Scene, format: &str, name: &str) -> String {
    let mut setup = scene.setup.clone();
    if let Some((kind, _)) = scene
        .ready
        .strip_prefix("score #")
        .and_then(|s| s.split_once(' '))
    {
        setup.push(format!(
            "execute store result score #{kind} bench if entity @e[type={kind}]"
        ));
    }
    let when = if scene.ready.is_empty() {
        String::new()
    } else {
        format!("execute if {} run ", scene.ready)
    };
    setup.push(format!("{when}say {name} is built"));
    let tick = lines(&["execute if score #run bench matches 1 run function bench:work"]);
    let functions = [
        ("setup", &setup),
        ("players", &scene.players),
        ("once", &scene.once),
        ("work", &scene.tick),
        ("tick", &tick),
    ];
    let mut script = format!(
        "set -e\nmkdir -p {PACK}/data/bench/function {PACK}/data/minecraft/tags/function\n\
         cat > {PACK}/pack.mcmeta <<'END'\n{{\"pack\":{{\"description\":\"bench\",\
         \"min_format\":{format},\"max_format\":{format}}}}}\nEND\n\
         cat > {PACK}/data/minecraft/tags/function/tick.json <<'END'\n\
         {{\"values\":[\"bench:tick\"]}}\nEND\n"
    );
    for (name, lines) in functions {
        let _ = write!(
            script,
            "cat > {PACK}/data/bench/function/{name}.mcfunction <<'END'\n{}\nEND\n",
            lines.join("\n")
        );
    }
    script.push_str("chown -R soulshale: /opt/soulshale/30901/world\n");
    script
}

/// Runs a shell script on the benchmark server.
fn shell(host: &str, script: &str) -> Result<()> {
    let mut child = Command::new("ssh")
        .args([host, "bash -s"])
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ssh: {e}"))?;
    let sent = child
        .stdin
        .take()
        .ok_or("no ssh input")?
        .write_all(script.as_bytes());
    let status = child.wait().map_err(|e| format!("ssh: {e}"))?;
    sent.map_err(|e| format!("ssh: {e}"))?;
    if !status.success() {
        return Err(format!("writing the data pack failed: {status}"));
    }
    Ok(())
}

/// [`super::Kind::Everyday`].
pub(super) fn everyday(
    ctx: &mut Ctx,
    (name, server): (&str, &str),
    profile: Option<&str>,
    scene: &Scene,
) -> Result<Value> {
    let target = Target::Soulshale;
    let host = ctx.host.clone();
    let limits = ctx.profile.clone();
    reset(ctx, target.name(), &limits)?;
    let version = crate::read(&ctx.root.join("data/vanilla/version.toml"))?;
    let format = version
        .lines()
        .find_map(|l| l.strip_prefix("data_pack_version = "))
        .ok_or("no data_pack_version in data/vanilla/version.toml")?;
    shell(&host, &pack(scene, format, name))?;
    let flat = [
        "SOULSHALE_LEVEL_TYPE=flat",
        "SOULSHALE_GENERATE_STRUCTURES=false",
        "SOULSHALE_GAMEMODE=creative",
    ];
    let started = start_with(&host, target, profile, &flat)?;
    if let Some(v) = started["version"].as_str() {
        ctx.versions.insert(server.to_owned(), v.to_owned());
    }
    let run = |list: &[String]| -> Result<()> {
        let reply = super::commands(&host, target, list)?;
        if reply["failed"].as_u64() != Some(0) {
            return Err(format!("a command failed: {}", reply["errors"]));
        }
        Ok(())
    };
    run(&lines(&[
        "gamerule send_command_feedback false",
        "gamerule command_block_output false",
        "gamerule max_command_sequence_length 1000000",
        "gamerule max_command_forks 1000000",
        "gamerule max_block_modifications 1000000",
        "gamerule advance_time false",
        "gamerule advance_weather false",
        "scoreboard objectives add bench dummy",
        "forceload add -32 -80 127 127",
    ]))?;
    bench_json(
        &host,
        &[
            "timed",
            target.name(),
            "60",
            &format!("{name} is built"),
            "function",
            "bench:setup",
        ],
    )
    .map_err(|e| format!("{name} was not built: {e}"))?;

    let bots = scene.bots as u64;
    let o = options(&[], 0, 0);
    let mut session = Session::open(&host, target, &o, &["--movement", "still"])?;
    let result = (|| -> Result<Value> {
        session.bot(&format!("target {bots}"))?;
        if !session.wait_online(bots)? {
            return Err(format!("{bots} bots could not join"));
        }
        let placed = session.now();
        run(&lines(&["function bench:players"]))?;
        if session.whole_view(bots, placed, VIEW_MAX)?.is_none() {
            return Err("the bots did not get the chunks around them".to_owned());
        }
        if !scene.movement.is_empty() {
            session.bot(&format!("movement {}", scene.movement))?;
        }
        if !scene.tick.is_empty() {
            run(&lines(&["scoreboard players set #run bench 1"]))?;
        }
        std::thread::sleep(Duration::from_secs(WARM));
        let from = session.now();
        if !scene.once.is_empty() {
            run(&lines(&["function bench:once"]))?;
        }
        let end = from + HOLD as f64;
        std::thread::sleep(Duration::from_secs_f64((end - session.now()).max(0.0)));
        let w = session.window(bots, from, from, session.now())?;
        let mut r = json!({
            "world": "flat",
            "mspt": w["mspt"],
            "rss_mib": w["server"]["rss_mib"],
            "cpu_percent": w["server"]["cpu_percent"],
            "players": w["players"],
        });
        if w["players"].as_u64() < Some(bots) {
            r["status"] = json!("failed");
            r["note"] = json!(format!("{} of {bots} bots stayed online", w["players"]));
        }
        Ok(r)
    })();
    session.close();
    let _ = bench_cmd(&host, &["stop", target.name()]);
    result
}

#[test]
fn scenes_fit_the_game() {
    for scenario in super::SCENARIOS {
        let Kind::Everyday(scene) = scenario.kind else {
            continue;
        };
        let scene = scene();
        assert!(scenario.name.starts_with(PREFIX), "{}", scenario.name);
        assert_eq!(scene.players.len().min(scene.bots), scene.bots);
        let script = pack(&scene, "[1, 0]", scenario.name);
        assert_eq!(script.matches("<<'END'").count(), 7);
        assert_eq!(script.lines().filter(|l| *l == "END").count(), 7);
    }
}
