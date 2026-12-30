//! Updates of blocks an editor wrote without any (`Level::update_marked_shapes`,
//! `Level::update_marked_neighbors`).

#![allow(clippy::unwrap_used, reason = "a test: a failed step fails it")]

use std::sync::{Arc, Mutex, OnceLock};

use soulshale_base::{BlockMask, BlockPos, Direction};
use soulshale_block::{PosExt, StateExt};
use soulshale_data::block::property::{
    CHEST_TYPE, DOUBLE_BLOCK_HALF, EXTENDED, FACING, LAYERS, LIT, POWERED,
};
use soulshale_data::block::values::{ChestType, DoubleBlockHalf};
use soulshale_data::block::{BlockId, BlockState, ids};
use soulshale_gamedata::GameData;
use soulshale_gamedata::loot::LootTables;

use super::tests::{flat_level, tick};
use super::{Level, update};
use crate::block::hook_events::state_text;
use crate::hooks::{Event, EventKind, GameHooks, HookWorld, LentLevel};
use crate::map::search::tests::vanilla_packs;

/// In the air, at the west side of the border between the chunks 0, 0 and 1, 0.
const WEST: BlockPos = BlockPos::new(15, -50, 8);
const EAST: BlockPos = BlockPos::new(16, -50, 8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pass {
    Shapes,
    ShapesWithoutDrops,
    Neighbors,
}

type Blocks = Vec<(BlockPos, BlockState)>;

/// The game's data with its loot tables.
fn game_data() -> Arc<GameData> {
    static DATA: OnceLock<Arc<GameData>> = OnceLock::new();
    let data = DATA.get_or_init(|| {
        let loot = Arc::new(LootTables::load(vanilla_packs().roots()));
        let data = (*soulshale_gamedata::test_support::vanilla_data()).clone();
        Arc::new(GameData { loot, ..data })
    });
    data.clone()
}

/// A level with loot, and `blocks` written as an editor does, without updates.
pub(super) fn level_with(blocks: &[(BlockPos, BlockState)]) -> Level {
    let mut level = flat_level();
    level.set_game_data(Some(game_data()));
    for &(pos, state) in blocks {
        let index = BlockMask::index(pos);
        let write = |i| (i == index).then_some(state.0);
        let wrote = level.set_section_blocks(pos.chunk(), pos.section().y, write);
        assert_eq!(wrote, Some(1));
    }
    level
}

/// Runs a pass for each block in turn; the marked blocks that changed.
fn run(level: &mut Level, pass: Pass, blocks: &[BlockPos]) -> usize {
    let mut changed = 0;
    for &pos in blocks {
        let mut mask = BlockMask::EMPTY;
        mask.insert(BlockMask::index(pos));
        match pass {
            Pass::Shapes => changed += level.update_marked_shapes(pos.section(), &mask, true),
            Pass::ShapesWithoutDrops => {
                changed += level.update_marked_shapes(pos.section(), &mask, false);
            }
            Pass::Neighbors => level.update_marked_neighbors(pos.section(), &mask),
        }
    }
    changed
}

/// The items lying around.
pub(super) fn items(level: &Level) -> i32 {
    let ids = level.entities.store.ids();
    let items = ids.filter_map(|id| level.entities.item(id));
    items.map(|item| item.stack.count).sum()
}

#[test]
fn blocks_take_their_shape_across_a_chunk_border() {
    for (block, west, east) in [
        (ids::OAK_FENCE, "east=true", "west=true"),
        (ids::COBBLESTONE_WALL, "east=low", "west=low"),
    ] {
        let mut level = level_with(&[(WEST, block.default_state()), (EAST, block.default_state())]);
        assert!(run(&mut level, Pass::Shapes, &[WEST, EAST]) >= 1);
        assert!(state_text(level.block(WEST)).contains(west), "{block:?}");
        assert!(state_text(level.block(EAST)).contains(east), "{block:?}");
        // Nothing is left to change.
        assert_eq!(run(&mut level, Pass::Shapes, &[WEST, EAST]), 0);
    }
    let stairs = |facing| ids::OAK_STAIRS.default_state().set(FACING, facing);
    let blocks = [
        (WEST, stairs(Direction::East)),
        (EAST, stairs(Direction::North)),
    ];
    let mut level = level_with(&blocks);
    assert_eq!(run(&mut level, Pass::Shapes, &[WEST, EAST]), 1);
    assert!(state_text(level.block(WEST)).contains("shape=outer_left"));
    assert_eq!(items(&level), 0);
}

/// The data of a chest at x with three of `item`.
fn filled(x: i32, item: &str) -> soulshale_nbt::Compound {
    let nbt = format!(
        "{{id:\"minecraft:chest\",x:{x},y:-50,z:8,Items:[{{id:\"{item}\",count:3,Slot:0b}}]}}"
    );
    soulshale_nbt::snbt::parse_compound(&nbt).unwrap()
}

#[test]
fn chest_halves_join_across_a_chunk_border_and_keep_their_items() {
    let half = |kind| ids::CHEST.default_state().set(CHEST_TYPE, kind);
    let mut level = level_with(&[
        (WEST, half(ChestType::Left)),
        (EAST, half(ChestType::Single)),
    ]);
    let contents = [
        (WEST, filled(15, "minecraft:diamond")),
        (EAST, filled(16, "minecraft:emerald")),
    ];
    for (pos, nbt) in &contents {
        assert!(level.load_block_entity_nbt(*pos, nbt));
    }
    assert_eq!(run(&mut level, Pass::Shapes, &[WEST, EAST]), 1);
    run(&mut level, Pass::Neighbors, &[WEST, EAST]);
    assert_eq!(level.block(WEST), half(ChestType::Left));
    assert_eq!(level.block(EAST), half(ChestType::Right));
    for (pos, nbt) in &contents {
        let saved = level.block_entity_nbt(*pos).unwrap();
        assert_eq!(saved.get("Items"), nbt.get("Items"));
    }
    assert_eq!(items(&level), 0);
}

#[test]
fn a_block_that_cannot_stay_drops_once() {
    let above = WEST.above();
    let door = |half| ids::OAK_DOOR.default_state().set(DOUBLE_BLOCK_HALF, half);
    let cases: [(&str, Blocks, Pass, i32); 5] = [
        (
            "torch",
            vec![(WEST, ids::TORCH.default_state())],
            Pass::Shapes,
            1,
        ),
        (
            "rail",
            vec![(WEST, ids::RAIL.default_state())],
            Pass::Neighbors,
            1,
        ),
        (
            "lower half",
            vec![(WEST, door(DoubleBlockHalf::Lower))],
            Pass::Shapes,
            1,
        ),
        (
            "upper half",
            vec![(WEST, door(DoubleBlockHalf::Upper))],
            Pass::Shapes,
            0,
        ),
        (
            "whole door",
            vec![
                (WEST, door(DoubleBlockHalf::Lower)),
                (above, door(DoubleBlockHalf::Upper)),
            ],
            Pass::Shapes,
            1,
        ),
    ];
    for (name, blocks, pass, drops) in cases {
        let mut level = level_with(&blocks);
        let marked = [WEST, above];
        let changed = run(&mut level, pass, &marked);
        // The upper half goes with the lower one.
        assert_eq!(changed, usize::from(pass == Pass::Shapes), "{name}");
        for pass in [Pass::Shapes, Pass::Neighbors] {
            assert_eq!(run(&mut level, pass, &marked), 0, "{name}");
        }
        assert!(
            level.block(WEST).is_air() && level.block(above).is_air(),
            "{name}"
        );
        assert_eq!(items(&level), drops, "{name}");
    }
}

/// The stacks lying around with all their data, in a fixed order.
fn stacks(level: &Level) -> Vec<String> {
    let ids = level.entities.store.ids();
    let items = ids.filter_map(|id| level.entities.item(id));
    let mut all: Vec<_> = items.map(|item| format!("{:?}", item.stack)).collect();
    all.sort();
    all
}

/// What [`Pass::Shapes`] and [`Pass::ShapesWithoutDrops`] of `marked` leave behind: the blocks at
/// `gone` are gone with both.
fn both_passes(
    blocks: &[(BlockPos, BlockState)],
    data: &[(BlockPos, &str)],
    marked: &[BlockPos],
    gone: &[BlockPos],
) -> [Vec<String>; 2] {
    [Pass::Shapes, Pass::ShapesWithoutDrops].map(|pass| {
        let mut level = level_with(blocks);
        for (pos, nbt) in data {
            let nbt = soulshale_nbt::snbt::parse_compound(nbt).unwrap();
            assert!(level.load_block_entity_nbt(*pos, &nbt));
        }
        run(&mut level, pass, marked);
        for pos in gone {
            assert!(
                level.block(*pos).is_air(),
                "{pass:?} {:?}",
                level.block(*pos)
            );
        }
        let first = stacks(&level);
        run(&mut level, pass, marked);
        run(&mut level, Pass::Neighbors, marked);
        assert_eq!(stacks(&level), first, "nothing drops twice");
        first
    })
}

/// A full block that needs one below, so that others can stand on it and hang on it.
fn snow() -> BlockState {
    ids::SNOW.default_state().set(LAYERS, 8)
}

/// Without drops nothing drops, also not what hung on a block that broke, in the next chunk too.
#[test]
fn what_breaks_without_drops_drops_nothing() {
    let above = WEST.above();
    let carpet = ids::WHITE_CARPET.default_state();
    let torch = ids::WALL_TORCH.default_state().set(FACING, Direction::East);
    let door = |half| ids::OAK_DOOR.default_state().set(DOUBLE_BLOCK_HALF, half);
    let cases: [(&str, Blocks, usize); 4] = [
        ("torch", vec![(WEST, ids::TORCH.default_state())], 1),
        ("carpets", vec![(WEST, carpet), (above, carpet)], 2),
        ("across the border", vec![(WEST, snow()), (EAST, torch)], 1),
        (
            "door",
            vec![
                (WEST, door(DoubleBlockHalf::Lower)),
                (above, door(DoubleBlockHalf::Upper)),
            ],
            1,
        ),
    ];
    for (name, blocks, drops) in cases {
        let gone: Vec<_> = blocks.iter().map(|(pos, _)| *pos).collect();
        let [with, without] = both_passes(&blocks, &[], &[WEST], &gone);
        assert_eq!((with.len(), without.len()), (drops, 0), "{name}");
    }
}

/// Neighbour updates know nothing of the pass: what they break drops as always, once.
#[test]
fn a_rail_on_a_block_that_breaks_without_drops_drops_once() {
    let above = WEST.above();
    let blocks = [(WEST, snow()), (above, ids::RAIL.default_state())];
    let [with, without] = both_passes(&blocks, &[], &[WEST], &[WEST, above]);
    assert_eq!(with.len(), 1);
    assert_eq!(without, with);
}

/// A block with a block entity drops the same with both passes, with all that is in it.
#[test]
fn blocks_with_a_block_entity_drop_their_contents_without_drops_too() {
    let above = WEST.above();
    let banner = "{id:\"minecraft:banner\",x:15,y:-50,z:8,\
                  CustomName:\"Flag\"}";
    let [with, without] = both_passes(
        &[(WEST, ids::WHITE_BANNER.default_state())],
        &[(WEST, banner)],
        &[WEST],
        &[WEST],
    );
    assert_eq!(with.len(), 1);
    assert!(!with[0].contains("patch: None"), "its name: {with:?}");
    assert_eq!(without, with);

    // One that hung on a block that broke.
    let blocks = [(WEST, snow()), (above, ids::BELL.default_state())];
    let [with, without] = both_passes(&blocks, &[], &[WEST], &[WEST, above]);
    assert_eq!(with.len(), 1);
    assert_eq!(without, with);

    // No shape breaks these in Vanilla: the step itself. A shulker box keeps its contents, a chest
    // drops them beside it.
    for (block, id, drops) in [
        (ids::SHULKER_BOX, "minecraft:shulker_box", 1),
        (ids::CHEST, "minecraft:chest", 2),
    ] {
        let state = block.default_state();
        let nbt = format!(
            "{{id:\"{id}\",x:15,y:-50,z:8,Items:[{{id:\"minecraft:diamond\",count:3,Slot:0b}}]}}"
        );
        let nbt = soulshale_nbt::snbt::parse_compound(&nbt).unwrap();
        let [with, without] = [0, update::NO_LOOT].map(|flag| {
            let mut level = level_with(&[(WEST, state)]);
            assert!(level.load_block_entity_nbt(WEST, &nbt));
            let flags = update::CLIENTS | flag;
            assert!(level.update_or_destroy(state, BlockState::AIR, WEST, flags, 512));
            assert!(level.block_entity_nbt(WEST).is_none());
            stacks(&level)
        });
        assert_eq!(with.len(), drops, "{with:?}");
        // The three diamonds: a stack of their own, or in the item's components.
        let holds = |stack: &&String| stack.contains("count: 3") || stack.contains("Some(");
        assert_eq!(with.iter().filter(holds).count(), 1, "{with:?}");
        assert_eq!(without, with);
    }
}

/// Sand starts to fall in the pass and lands on a torch in a later tick: it drops as always.
#[test]
fn what_falls_later_drops_as_always() {
    for pass in [Pass::Shapes, Pass::ShapesWithoutDrops] {
        let floor = WEST.offset(0, -4, 0);
        let mut level = level_with(&[
            (WEST, ids::SAND.default_state()),
            (floor.below(), ids::STONE.default_state()),
            (floor, ids::TORCH.default_state()),
        ]);
        run(&mut level, pass, &[WEST]);
        for _ in 0..60 {
            tick(&mut level);
        }
        assert!(level.block(WEST).is_air() && level.block(floor).is(ids::TORCH));
        assert_eq!(items(&level), 1, "{pass:?}");
    }
}

/// Counts the blocks that break with and without drops, and lets a torch drop all the same.
struct Breaks {
    drops: bool,
    seen: Mutex<Vec<bool>>,
}

impl GameHooks for Breaks {
    fn wants(&self, kind: EventKind) -> bool {
        kind == EventKind::BlockDestroy
    }

    fn event(&self, _: HookWorld<'_>, event: &mut Event) {
        self.seen.lock().unwrap().push(event.flags & 1 != 0);
        event.flags |= u32::from(self.drops);
    }
}

#[test]
fn plugins_hear_that_nothing_drops_and_may_change_it() {
    for drops in [false, true] {
        let mut level = level_with(&[(WEST, ids::TORCH.default_state())]);
        let hooks = Arc::new(Breaks {
            drops,
            seen: Mutex::default(),
        });
        level.set_hooks(hooks.clone());
        assert_eq!(run(&mut level, Pass::ShapesWithoutDrops, &[WEST]), 1);
        assert_eq!(*hooks.seen.lock().unwrap(), [false]);
        assert_eq!(items(&level), i32::from(drops));
    }
}

#[test]
fn blocks_start_to_react() {
    let side = WEST.relative(Direction::North);
    let power = (EAST, ids::REDSTONE_BLOCK.default_state());
    let piston = ids::PISTON.default_state().set(FACING, Direction::North);
    let reacts = |block: BlockState, pass, done: &dyn Fn(&Level) -> bool| {
        let mut level = level_with(&[(WEST, block), power]);
        for _ in 0..12 {
            tick(&mut level);
        }
        assert_eq!(level.block(WEST), block, "nothing moves by itself");
        run(&mut level, pass, &[WEST]);
        for _ in 0..12 {
            tick(&mut level);
        }
        assert!(done(&level), "{block:?} {:?}", level.block(WEST));
    };
    let falls = |level: &Level| level.block(WEST).is_air();
    reacts(ids::SAND.default_state(), Pass::Shapes, &falls);
    let flows = |level: &Level| level.block(WEST.below()).is(ids::WATER);
    reacts(ids::WATER.default_state(), Pass::Shapes, &flows);
    reacts(ids::WATER.default_state(), Pass::Neighbors, &flows);
    let extends =
        |level: &Level| level.block(WEST).flag(EXTENDED) && level.block(side).is(ids::PISTON_HEAD);
    reacts(piston, Pass::Neighbors, &extends);
    let lights = |level: &Level| level.block(WEST).flag(LIT);
    reacts(ids::REDSTONE_LAMP.default_state(), Pass::Neighbors, &lights);
}

#[test]
fn a_marked_observer_pulses_once() {
    let observer = ids::OBSERVER.default_state();
    let mut level = level_with(&[(WEST, observer)]);
    run(&mut level, Pass::Neighbors, &[WEST]);
    assert!(!soulshale_block::BlockLevel::has_block_tick(
        &level,
        WEST,
        ids::OBSERVER
    ));
    assert_eq!(run(&mut level, Pass::Shapes, &[WEST]), 0);
    let powered: Vec<_> = (0..12)
        .map(|_| {
            tick(&mut level);
            level.block(WEST).flag(POWERED)
        })
        .collect();
    assert_eq!(powered.iter().filter(|&&on| on).count(), 2, "{powered:?}");
    assert_eq!(level.block(WEST), observer);
}

/// Through a solid block only the comparator update reaches it, no neighbour update.
#[test]
fn a_comparator_reads_a_marked_container() {
    let at = WEST.relative(Direction::West);
    let comparator = ids::COMPARATOR.default_state().set(FACING, Direction::East);
    let mut level = level_with(&[
        (at.below(), ids::STONE.default_state()),
        (at, comparator),
        (WEST, ids::STONE.default_state()),
        (EAST, ids::CHEST.default_state()),
    ]);
    assert!(level.load_block_entity_nbt(EAST, &filled(16, "minecraft:diamond")));
    for on in [false, true] {
        if on {
            run(&mut level, Pass::Neighbors, &[EAST]);
        }
        for _ in 0..4 {
            tick(&mut level);
        }
        assert_eq!(level.block(at).flag(POWERED), on);
    }
}

/// Replaces [`WEST`] in its first physics event, or breaks it with its drops.
struct Writer {
    new: Option<BlockId>,
    done: Mutex<bool>,
}

impl GameHooks for Writer {
    fn wants(&self, kind: EventKind) -> bool {
        kind == EventKind::BlockPhysics
    }

    fn event(&self, _: HookWorld<'_>, event: &mut Event) {
        panic!("the level is not lent: {event:?}");
    }

    fn event_level(&self, lent: &mut LentLevel<'_>, event: &mut Event) {
        if event.pos != WEST || std::mem::replace(&mut *self.done.lock().unwrap(), true) {
            return;
        }
        let level = &mut *lent.level;
        level.note_plugin_write();
        if let Some(new) = self.new {
            assert!(level.set_block(WEST, new.default_state(), update::ALL));
        } else {
            let tool = crate::item::ItemStack::EMPTY;
            assert!(crate::block::break_naturally(
                level, WEST, &tool, None, true, false, false
            ));
        }
    }
}

/// A handler that breaks or replaces the block in the middle of its update: the block is not
/// written back and drops no second time.
#[test]
fn a_block_its_handler_takes_is_neither_copied_nor_lost() {
    let fence = ids::OAK_FENCE;
    for (block, pass) in [
        // Has to go, asked before; connects, told after.
        (ids::DANDELION, Pass::Shapes),
        (ids::DANDELION, Pass::ShapesWithoutDrops),
        (fence, Pass::Shapes),
        (fence, Pass::Neighbors),
        (ids::RAIL, Pass::Neighbors),
    ] {
        for new in [None, Some(ids::STONE)] {
            let mut level =
                level_with(&[(WEST, block.default_state()), (EAST, fence.default_state())]);
            let hooks = Arc::new(Writer {
                new,
                done: Mutex::new(false),
            });
            level.set_hooks(hooks.clone());
            run(&mut level, pass, &[WEST]);
            assert!(*hooks.done.lock().unwrap(), "{block:?} {pass:?}");
            let expected = new.map_or(BlockState::AIR, BlockId::default_state);
            assert_eq!(level.block(WEST), expected, "{block:?} {pass:?}");
            let dropped = i32::from(new.is_none());
            assert_eq!(items(&level), dropped, "{block:?} {pass:?} {new:?}");
        }
    }
}

/// The same with a filled chest half that joins: its contents drop once.
#[test]
fn a_chest_its_handler_takes_drops_its_items_once() {
    let half = |kind| ids::CHEST.default_state().set(CHEST_TYPE, kind);
    for (new, drops) in [(None, 4), (Some(ids::STONE), 3)] {
        let mut level = level_with(&[
            (WEST, half(ChestType::Single)),
            (EAST, half(ChestType::Right)),
        ]);
        assert!(level.load_block_entity_nbt(WEST, &filled(15, "minecraft:diamond")));
        let hooks = Arc::new(Writer {
            new,
            done: Mutex::new(false),
        });
        level.set_hooks(hooks.clone());
        run(&mut level, Pass::Shapes, &[WEST, EAST]);
        run(&mut level, Pass::Neighbors, &[WEST, EAST]);
        assert!(*hooks.done.lock().unwrap());
        let expected = new.map_or(BlockState::AIR, BlockId::default_state);
        assert_eq!(level.block(WEST), expected);
        assert!(level.block_entity_nbt(WEST).is_none());
        assert_eq!(items(&level), drops, "{new:?}");
    }
}

/// Takes every physics event, in batches or one by one, and does nothing.
struct Listener {
    batches: bool,
}

impl GameHooks for Listener {
    fn wants(&self, kind: EventKind) -> bool {
        kind == EventKind::BlockPhysics
    }

    fn event_level(&self, _: &mut LentLevel<'_>, _: &mut Event) {}

    fn physics_batch(
        &self,
        _: &mut Level,
        _: bool,
        _: BlockState,
        entries: &mut [crate::hooks::PhysicsEntry],
    ) -> Option<usize> {
        self.batches.then_some(entries.len())
    }
}

/// The time of both passes for a whole section. Run with
/// `cargo test --release -p soulshale-game section_updates_bench -- --ignored --nocapture`.
#[test]
#[ignore = "benchmark"]
fn section_updates_bench() {
    type Fill = fn(usize) -> BlockId;
    let cases: [(&str, Fill); 5] = [
        ("stone", |_| ids::STONE),
        ("oak fences", |_| ids::OAK_FENCE),
        ("redstone wire on stone, in turns", |i| {
            if i >> 8 & 1 == 0 {
                ids::STONE
            } else {
                ids::REDSTONE_WIRE
            }
        }),
        ("redstone wire, all breaks", |_| ids::REDSTONE_WIRE),
        ("a quarter of that", |i| {
            if i < 1024 {
                ids::REDSTONE_WIRE
            } else {
                ids::AIR
            }
        }),
    ];
    let section = soulshale_base::SectionPos::new(0, -2, 0);
    let all = BlockMask::from_words([u64::MAX; 64]);
    for (name, fill) in cases {
        for (listener, batches) in [
            ("none", None),
            ("single", Some(false)),
            ("batches", Some(true)),
        ] {
            let mut best = [f64::MAX; 2];
            let mut changed = 0;
            for _ in 0..10 {
                let mut level = level_with(&[]);
                level.set_section_blocks(section.chunk(), section.y, |i| {
                    Some(fill(i).default_state().0)
                });
                if let Some(batches) = batches {
                    level.set_hooks(Arc::new(Listener { batches }));
                }
                let started = std::time::Instant::now();
                changed = level.update_marked_shapes(section, &all, true);
                let shaped = std::time::Instant::now();
                level.update_marked_neighbors(section, &all);
                let times = [shaped - started, shaped.elapsed()];
                for (best, time) in best.iter_mut().zip(times) {
                    *best = best.min(time.as_secs_f64() * 1000.0);
                }
            }
            println!(
                "{name}, listener {listener}: shapes {:.3} ms ({changed} changed), neighbors {:.3} ms",
                best[0], best[1]
            );
        }
    }
}

/// `WATER_EVAPORATES` counts at the position: here only the biome sets it, not the dimension.
#[test]
fn water_evaporates_by_the_biome() {
    use soulshale_gamedata::environment::EnvironmentAttributes;
    let wet = ids::WET_SPONGE.default_state();
    let mut level = level_with(&[(WEST, ids::ICE.default_state()), (EAST, wet)]);
    let biomes = soulshale_worldgen::biome::BiomeRegistry::load(&vanilla_packs()).unwrap();
    let name = biomes.get(level.biome(WEST)).name.clone();
    level.set_climate(Arc::new(crate::block::Climate {
        biomes: Arc::new(biomes),
        manager: soulshale_worldgen::biome::BiomeManager::for_world_seed(0),
        sea_level: 63,
    }));
    let json = |s: &str| -> serde_json::Value { serde_json::from_str(s).unwrap() };
    let set = |level: &mut Level, evaporates: bool| {
        let biome = json(&format!(
            r#"{{"attributes":{{"gameplay/water_evaporates":{evaporates}}}}}"#
        ));
        let environment = EnvironmentAttributes::load(
            [("test:kind", &json("{}"))],
            [(name.as_str(), &biome)],
            [],
            &|_| Vec::new(),
        );
        let data = (*game_data()).clone();
        level.set_game_data(Some(Arc::new(GameData {
            environment: environment.into(),
            ..data
        })));
        level.attribute_inputs.dimension_type = "test:kind".to_owned();
        let mut env = level.spawner_env.env;
        env.set_attributes(level.game_data(), &level.attribute_inputs);
        level.spawner_env.env = env;
    };
    let air = soulshale_data::block::BlockState::AIR;
    set(&mut level, false);
    crate::block::fluid::wet_sponge_on_place(&mut level, wet, EAST, air, false);
    assert_eq!(level.block(EAST), wet);
    set(&mut level, true);
    crate::block::fluid::wet_sponge_on_place(&mut level, wet, EAST, air, false);
    assert_eq!(level.block(EAST), ids::SPONGE.default_state());
    crate::block::break_hooks::ice_player_destroy(
        &mut level,
        ids::ICE.default_state(),
        WEST,
        &soulshale_item::ItemStack::EMPTY,
    );
    assert_eq!(level.block(WEST), air);
}
