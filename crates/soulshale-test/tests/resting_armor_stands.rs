//! Armor stands at rest skip the work whose result is known (`mob::tick_resting_stand`): two
//! worlds get the same random changes around them, one of them runs every tick whole. Every
//! entity and the blocks are the same in both after every tick.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "tests may unwrap, index and do unchecked arithmetic on the values they build"
)]

use soulshale_base::random::{LegacyRandom, RandomSource};
use soulshale_base::{BlockPos, jcast};
use soulshale_test::game_world::GameWorld;
use soulshale_test::scenario::Scenario;
use soulshale_test::world::ScenarioWorld;
use soulshale_world::entity::EntityId;

/// The side of the changed area; it crosses chunk borders.
const SIDE: i32 = 20;
const FLOOR: i32 = -61;

fn world() -> GameWorld {
    let scenario = Scenario::parse(
        "resting_armor_stands",
        r#"{"region": [[0, -64, 0], [31, -50, 31]], "block_entities": true, "ticks": 1}"#,
    )
    .unwrap();
    GameWorld::new(&scenario.world).unwrap()
}

fn ids(world: &mut GameWorld) -> Vec<EntityId> {
    world.level().entities.store.ids().collect()
}

/// What there is to compare: every entity with its motion, flags and data, then the blocks.
fn state(world: &mut GameWorld) -> (Vec<String>, Vec<u16>) {
    let ids = ids(world);
    let level = world.level();
    let entities = ids
        .into_iter()
        .map(|id| {
            let e = level.entities.store.get(id).unwrap();
            let mob = level.entities.mob(id).map(|m| {
                let mut m = m.clone();
                soulshale_game::mob::forget_blocks_around(&mut m);
                m
            });
            format!(
                "{} {:?} {:?} {:?} {:?} {:?} {mob:?}",
                e.network_id().0,
                e.pos(),
                e.velocity(),
                e.rot(),
                e.dims(),
                e.flags()
            )
        })
        .collect();
    let mut blocks = Vec::new();
    for y in FLOOR - 1..FLOOR + 5 {
        for z in 0..SIDE {
            for x in 0..SIDE {
                blocks.push(level.block(BlockPos::new(x, y, z)).0);
            }
        }
    }
    (entities, blocks)
}

/// A random change near them.
fn change(random: &mut LegacyRandom) -> String {
    const BLOCKS: [&str; 26] = [
        "air",
        "air",
        "air",
        "stone",
        "water",
        "lava",
        "fire",
        "cactus",
        "slime_block",
        "honey_block",
        "powder_snow",
        "cobweb",
        "magma_block",
        "redstone_ore",
        "stone_slab",
        "scaffolding",
        "heavy_weighted_pressure_plate",
        "nether_portal",
        "ice",
        "vine[south=true]",
        "redstone_block",
        "sticky_piston[facing=up]",
        "piston[facing=east]",
        "shulker_box[facing=east]",
        "white_bed",
        "sand",
    ];
    const STANDS: [&str; 7] = [
        "",
        "NoGravity:1b",
        "Marker:1b",
        "Small:1b,Marker:1b,Invisible:1b",
        "Small:1b,Rotation:[40f,0f]",
        "equipment:{head:{id:\"minecraft:stone\"},feet:{id:\"minecraft:iron_boots\",\
         components:{\"minecraft:enchantments\":{\"minecraft:frost_walker\":2}}}}",
        "equipment:{mainhand:{id:\"minecraft:compass\"},head:{id:\"minecraft:iron_helmet\"}}",
    ];
    const WRITES: [&str; 16] = [
        "{Motion:[0.0d,0.3d,0.1d]}",
        "{Motion:[0.002d,0.0d,0.0d]}",
        "{Fire:40s}",
        "{NoGravity:1b}",
        "{NoGravity:0b}",
        "{Marker:1b}",
        "{Marker:0b,Small:1b}",
        "{Air:20s}",
        "{Rotation:[90f,10f]}",
        "{Health:3f}",
        "{HurtTime:9s}",
        "{fall_distance:3.0d}",
        "{TicksFrozen:60}",
        "{Glowing:1b,CustomName:\"a\"}",
        "{Pose:{Head:[10f,0f,0f]}}",
        "{attributes:[{id:\"minecraft:gravity\",base:0.04d}]}",
    ];
    let mut at = |bound: i32| random.next_int_bounded(bound);
    let mut pick = |from: &[&'static str]| from[jcast::index(at(jcast::len(from.len())))];
    let (block, stand, write) = (pick(&BLOCKS), pick(&STANDS), pick(&WRITES));
    let (x, y, z) = (at(SIDE), FLOOR + at(4), at(SIDE));
    let (fx, fz) = (at(100), at(100));
    let one = "@e[type=minecraft:armor_stand,limit=1,sort=arbitrary,tag=!x]";
    match at(26) {
        0..=7 => format!("setblock {x} {y} {z} minecraft:{block}"),
        8..=13 => format!(
            "summon minecraft:armor_stand {x}.{fx:02} {}.0 {z}.{fz:02} {{{stand}}}",
            y + 1
        ),
        14 => format!("tp {one} {x}.{fx:02} {} {z}.{fz:02}", y + 1),
        15 => format!("summon minecraft:tnt {x}.5 {} {z}.5 {{fuse:3}}", y + 1),
        16 => format!(
            "summon minecraft:oak_boat {x}.5 {} {z}.5",
            FLOOR + 1 + at(3)
        ),
        17 => format!(
            "summon minecraft:minecart {x}.{fx:02} {} {z}.{fz:02} {{Motion:[0.3d,0.0d,0.2d]}}",
            FLOOR + 1
        ),
        18..=20 => format!("data merge entity {one} {write}"),
        21 => format!("effect give {one} minecraft:levitation 1 1"),
        22 => format!("damage {one} 1 minecraft:player_attack"),
        23 => format!("item replace entity {one} armor.feet with minecraft:diamond_boots"),
        24 => format!("ride {one} mount @e[type=minecraft:minecart,limit=1,sort=arbitrary]"),
        _ => format!(
            "fill 0 {} 0 {SIDE} {FLOOR} {SIDE} minecraft:stone",
            FLOOR - 1
        ),
    }
}

/// Two worlds over 1,000 ticks; the ticks at rest and all ticks of armor stands.
fn compare(seed: i64) -> [u32; 2] {
    let mut counts = [0u32; 2];
    let mut random = LegacyRandom::new(seed);
    let (mut quick, mut whole) = (world(), world());
    for tick in 0..1000u32 {
        // Quiet spells let them come to rest; every other world changes rarely.
        if tick % 60 < if seed % 2 == 0 { 12 } else { 1 } {
            for _ in 0..random.next_int_bounded(4) {
                let line = change(&mut random);
                let results = [&mut quick, &mut whole].map(|w| w.command(&line));
                assert_eq!(results[0], results[1], "{line}");
            }
        }
        for id in ids(&mut whole) {
            if let Some(m) = whole.level().entities.mob_mut(id) {
                soulshale_game::mob::forget_blocks_around(m);
            }
        }
        for id in ids(&mut quick) {
            if let Some(m) = quick.level().entities.mob(id) {
                counts[0] += u32::from(soulshale_game::mob::is_still(m));
                counts[1] += 1;
            }
        }
        quick.step();
        whole.step();
        let (q, w) = (state(&mut quick), state(&mut whole));
        for (q, w) in q.0.iter().zip(&w.0) {
            assert_eq!(q, w, "seed {seed}, tick {tick}");
        }
        assert!(
            q == w,
            "seed {seed}, tick {tick}: blocks or entities differ"
        );
    }
    counts
}

#[test]
fn resting_armor_stands_stay_the_same_as_ticked_whole() {
    let counts = std::thread::scope(|s| {
        let runs: Vec<_> = (0..6).map(|seed| s.spawn(move || compare(seed))).collect();
        let sum = |a: [u32; 2], b: [u32; 2]| [a[0] + b[0], a[1] + b[1]];
        runs.into_iter()
            .map(|r| r.join().unwrap())
            .fold([0; 2], sum)
    });
    eprintln!("at rest and all: {counts:?}");
    assert!(counts[0] * 5 > counts[1], "{counts:?}");
}
