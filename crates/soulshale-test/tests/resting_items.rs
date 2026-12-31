//! Items at rest skip the work whose result is known (`item_entity::tick_resting`): two worlds
//! get the same random changes around lying items, one of them runs every item tick whole.
//! Every item and the blocks are the same in both after every tick.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "tests may unwrap, index and do unchecked arithmetic on the values they build"
)]

use soulshale_base::BlockPos;
use soulshale_base::random::{LegacyRandom, RandomSource};
use soulshale_data::entity::ids;
use soulshale_test::game_world::GameWorld;
use soulshale_test::scenario::Scenario;
use soulshale_test::world::ScenarioWorld;
use soulshale_world::entity::EntityId;

/// The side of the changed area; it crosses chunk borders.
const SIDE: i32 = 20;
const FLOOR: i32 = -61;

fn world() -> GameWorld {
    let scenario = Scenario::parse(
        "resting_items",
        r#"{"region": [[0, -64, 0], [31, -50, 31]], "block_entities": true, "ticks": 1}"#,
    )
    .unwrap();
    GameWorld::new(&scenario.world).unwrap()
}

fn items(world: &mut GameWorld) -> Vec<EntityId> {
    let store = &world.level().entities.store;
    store
        .ids()
        .filter(|&id| store.get(id).is_some_and(|e| e.kind() == ids::ITEM))
        .collect()
}

/// What there is to compare: every item with its motion, flags and data, then the blocks.
fn state(world: &mut GameWorld) -> (Vec<String>, Vec<u16>) {
    let items = items(world);
    let level = world.level();
    let items = items
        .into_iter()
        .map(|id| {
            let e = level.entities.store.get(id).unwrap();
            let mut data = level.entities.item(id).unwrap().clone();
            data.rest = 0;
            let (pos, velocity) = (e.pos(), e.velocity());
            format!(
                "{} {pos:?} {velocity:?} {:?} {data:?}",
                e.network_id().0,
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
    (items, blocks)
}

/// A random change near the items.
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
        "soul_sand",
        "oak_fence",
        "stone_slab",
        "scaffolding",
        "heavy_weighted_pressure_plate",
        "nether_portal",
        "magma_block",
        "hopper",
        "redstone_block",
        "sticky_piston[facing=up]",
        "piston[facing=east]",
        "shulker_box[facing=east]",
        "white_bed",
        "sand",
    ];
    let mut at = |bound: i32| random.next_int_bounded(bound);
    let (x, y, z) = (at(SIDE), FLOOR + at(4), at(SIDE));
    let (fx, fz) = (at(100), at(100));
    match at(20) {
        0..=10 => format!(
            "setblock {x} {y} {z} minecraft:{}",
            BLOCKS[usize::try_from(at(26)).unwrap()]
        ),
        11..=15 => format!(
            "summon minecraft:item {x}.{fx:02} {}.0 {z}.{fz:02} {{Item:{{id:\"minecraft:{}\",count:{}}}}}",
            y + 1,
            ["stone", "netherite_ingot", "egg", "apple"][usize::try_from(at(4)).unwrap()],
            1 + at(40)
        ),
        16 => format!(
            "tp @e[type=minecraft:item,limit=1,sort=arbitrary] {x}.{fx:02} {} {z}.{fz:02}",
            y + 1
        ),
        17 => format!("summon minecraft:tnt {x}.5 {} {z}.5 {{fuse:3}}", y + 1),
        18 => format!(
            "summon minecraft:oak_boat {x}.5 {} {z}.5",
            FLOOR + 1 + at(3)
        ),
        _ => format!(
            "fill 0 {} 0 {SIDE} {FLOOR} {SIDE} minecraft:stone",
            FLOOR - 1
        ),
    }
}

/// A shulker box lid beside an item: its box grows without a block change.
fn turn_lids(world: &mut GameWorld, open: bool) {
    let level = world.level();
    for y in FLOOR..FLOOR + 4 {
        for z in 0..SIDE {
            for x in 0..SIDE {
                let pos = BlockPos::new(x, y, z);
                let state = level.block(pos);
                if state.block().name().ends_with("shulker_box") {
                    level.block_event(pos, state.block(), 1, i32::from(open));
                }
            }
        }
    }
}

#[test]
fn resting_items_stay_the_same_as_ticked_whole() {
    let (mut skipped, mut all) = (0u32, 0u32);
    for seed in 0..6 {
        let mut random = LegacyRandom::new(seed);
        let (mut quick, mut whole) = (world(), world());
        for tick in 0..1200u32 {
            // Quiet spells let the items come to rest; every other world changes rarely.
            if tick % 60 < if seed % 2 == 0 { 12 } else { 1 } {
                for _ in 0..random.next_int_bounded(4) {
                    let line = change(&mut random);
                    let results = [&mut quick, &mut whole].map(|w| w.command(&line));
                    assert_eq!(results[0], results[1], "{line}");
                }
            }
            if tick % 60 == 40 {
                for w in [&mut quick, &mut whole] {
                    turn_lids(w, tick % 120 == 40);
                }
            }
            for id in items(&mut whole) {
                whole.level().entities.item_mut(id).unwrap().rest = 0;
            }
            quick.step();
            whole.step();
            for id in items(&mut quick) {
                all += 1;
                skipped += u32::from(quick.level().entities.item(id).unwrap().rest != 0);
            }
            assert_eq!(
                state(&mut quick),
                state(&mut whole),
                "seed {seed}, tick {tick}"
            );
        }
    }
    assert!(skipped * 20 > all, "{skipped} of {all} item ticks at rest");
}

/// Items on plain ground rest from their second move on, wake when the block below them goes and
/// rest again where they land.
#[test]
fn items_rest_until_their_ground_goes() {
    let mut world = world();
    world
        .command("fill 0 -59 0 15 -59 15 minecraft:stone")
        .unwrap();
    for i in 0..20 {
        let line = format!(
            "summon minecraft:item {}.5 -58 {}.5 {{Item:{{id:\"minecraft:stone\",count:1}},PickupDelay:32767s}}",
            1 + 3 * (i % 5),
            1 + 3 * (i / 5)
        );
        world.command(&line).unwrap();
    }
    let resting = |world: &mut GameWorld| {
        let items = items(world);
        let level = world.level();
        let rests = |&id: &EntityId| level.entities.item(id).unwrap().rest != 0;
        (items.iter().filter(|id| rests(id)).count(), items.len())
    };
    let heights = |world: &mut GameWorld| -> Vec<f64> {
        let items = items(world);
        let store = &world.level().entities.store;
        items
            .iter()
            .map(|&id| store.get(id).unwrap().pos().y)
            .collect()
    };
    for _ in 0..40 {
        world.step();
    }
    assert_eq!(resting(&mut world), (20, 20));
    assert!(heights(&mut world).iter().all(|&y| y == -58.0));
    world
        .command("fill 0 -59 0 15 -59 15 minecraft:air")
        .unwrap();
    for _ in 0..4 {
        world.step();
    }
    assert!(heights(&mut world).iter().all(|&y| y < -58.0));
    for _ in 0..60 {
        world.step();
    }
    assert_eq!(resting(&mut world), (20, 20));
}
