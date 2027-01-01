//! Sleeping hoppers against awake ones: two worlds get the same changes, one with
//! `performance.hoppers.sleep` and one without, and every tick their hoppers, containers and
//! container entities must be the same. One test per wake condition.

use soulshale_base::{Aabb, BlockPos, Direction, Vec3};
use soulshale_data::block::ids;
use soulshale_data::block::property::{ENABLED, FACING};
use soulshale_data::item::ids as items;

use super::settle;
use crate::block::container::items_mut;
use crate::item::ItemStack;
use crate::level::tests::flat_level;
use crate::level::{BlockEntity, Level, update};

mod chunk_tests;
mod edit_tests;

/// The hopper (facing down), the blocks below and above it, and the block east of it.
const HOPPER: BlockPos = BlockPos::new(4, -59, 4);
const BELOW: BlockPos = BlockPos::new(4, -60, 4);
const ABOVE: BlockPos = BlockPos::new(4, -58, 4);
const EAST: BlockPos = BlockPos::new(5, -59, 4);

/// A world with sleeping hoppers and one without (boxed: a level is large).
struct Twin([Box<Level>; 2]);

impl Twin {
    fn new() -> Twin {
        let mut awake = flat_level();
        awake.settings.hopper_sleep = false;
        let mut twin = Twin([Box::new(flat_level()), Box::new(awake)]);
        twin.apply(|l| place(l, HOPPER, ids::HOPPER));
        twin
    }

    fn apply(&mut self, f: impl Fn(&mut Level)) {
        for level in &mut self.0 {
            f(level.as_mut());
        }
    }

    fn apply_mut(&mut self, mut f: impl FnMut(&mut Level)) {
        for level in &mut self.0 {
            f(level.as_mut());
        }
    }

    /// One tick of time and block entities, then both worlds must agree.
    fn tick(&mut self) {
        self.tick_with(|level| {
            level.tick_time();
            level.tick_block_entities();
        });
    }

    /// One tick with scheduled ticks, block events (pistons) and entities, then both worlds must
    /// agree.
    fn tick_all(&mut self) {
        self.tick_with(crate::level::tests::tick);
    }

    fn tick_with(&mut self, tick: impl Fn(&mut Level)) {
        for level in &mut self.0 {
            tick(level);
            for pos in [HOPPER, BELOW, ABOVE, EAST] {
                settle(level, pos);
            }
        }
        let [sleeping, awake] = &self.0;
        for pos in [HOPPER, BELOW, ABOVE, EAST] {
            assert_eq!(sleeping.block(pos), awake.block(pos), "{pos:?}");
            assert_eq!(
                sleeping.block_entity(pos),
                awake.block_entity(pos),
                "{pos:?}"
            );
        }
        assert_eq!(entities(sleeping), entities(awake));
    }

    fn ticks(&mut self, n: usize) {
        for _ in 0..n {
            self.tick();
        }
    }

    /// Whether the hopper of the sleeping world sleeps.
    fn asleep(&self) -> bool {
        matches!(self.0[0].block_entity(HOPPER), Some(BlockEntity::Hopper(h)) if h.sleep.is_asleep())
    }

    fn hopper_items(&self) -> i32 {
        count(&self.0[0], HOPPER)
    }
}

fn place(level: &mut Level, pos: BlockPos, block: soulshale_data::block::BlockId) {
    level.set_block(pos, block.default_state(), update::ALL);
}

fn put(level: &mut Level, pos: BlockPos, slot: usize, item: soulshale_data::item::ItemId, n: i32) {
    if let Some(s) = items_mut(level, pos).and_then(|s| s.get_mut(slot)) {
        *s = ItemStack::new(item.0, n);
    }
}

fn count(level: &Level, pos: BlockPos) -> i32 {
    crate::block::container::items(level, pos).map_or(0, |s| s.iter().map(|s| s.count).sum())
}

/// The entities around the hopper: their positions, item stacks and container stacks.
fn entities(level: &Level) -> Vec<(Vec3, Option<ItemStack>, Option<Vec<ItemStack>>)> {
    let mut found = Vec::new();
    let around = Aabb::new(0.0, -64.0, 0.0, 30.0, -50.0, 30.0);
    level
        .entities
        .store
        .for_each_in(&around, false, |id| found.push(id));
    found
        .into_iter()
        .map(|id| {
            (
                level
                    .entities
                    .store
                    .get(id)
                    .map_or(Vec3::default(), |e| e.pos()),
                level.entities.item(id).map(|d| d.stack.clone()),
                level
                    .entities
                    .container_items(id)
                    .map(<[ItemStack]>::to_vec),
            )
        })
        .collect()
}

fn load(level: &mut Level, snbt: &str) {
    let nbt = soulshale_nbt::snbt::parse_compound(snbt).expect("snbt");
    assert!(level.load_entity(nbt));
}

/// Moves the first entity around the hoppers.
fn move_one(level: &mut Level, to: Vec3) {
    let mut first = None;
    let around = Aabb::new(0.0, -64.0, 0.0, 30.0, -50.0, 30.0);
    (level.entities.store).for_each_in(&around, false, |id| first = first.or(Some(id)));
    if let Some(mut e) = first.and_then(|id| level.entities.store.get_mut(id)) {
        e.set_pos(to);
    }
}

fn hopper_count(level: &Level, pos: BlockPos) -> i32 {
    match level.block_entity(pos) {
        Some(BlockEntity::Hopper(_)) => count(level, pos),
        _ => 0,
    }
}

fn move_all(level: &mut Level, to: Vec3) {
    let mut found = Vec::new();
    let around = Aabb::new(0.0, -64.0, 0.0, 30.0, -50.0, 30.0);
    level
        .entities
        .store
        .for_each_in(&around, false, |id| found.push(id));
    for id in found {
        if let Some(mut e) = level.entities.store.get_mut(id) {
            e.set_pos(to);
        }
    }
}

/// Contents of the container above (the source) and below (the target) wake the hopper.
#[test]
fn container_contents_wake() {
    let mut twin = Twin::new();
    twin.apply(|l| {
        place(l, ABOVE, ids::CHEST);
        place(l, BELOW, ids::CHEST);
    });
    twin.ticks(3);
    assert!(twin.asleep());
    twin.apply(|l| put(l, ABOVE, 3, items::STONE, 1));
    twin.tick();
    assert_eq!(twin.hopper_items(), 1, "the hopper pulled at once");
    // The target is full: the hopper keeps its item and sleeps.
    twin.ticks(8);
    twin.apply(|l| {
        for slot in 0..27 {
            put(l, BELOW, slot, items::DIRT, 64);
        }
        put(l, HOPPER, 0, items::STONE, 1);
    });
    twin.ticks(10);
    assert!(twin.asleep());
    twin.apply(|l| put(l, BELOW, 26, items::STONE, 63));
    twin.tick();
    assert_eq!(twin.hopper_items(), 0, "the hopper pushed at once");
}

/// The hopper's own stacks wake it.
#[test]
fn own_contents_wake() {
    let mut twin = Twin::new();
    twin.apply(|l| place(l, BELOW, ids::CHEST));
    twin.ticks(3);
    assert!(twin.asleep());
    twin.apply(|l| put(l, HOPPER, 2, items::STONE, 5));
    twin.tick();
    assert_eq!(count(&twin.0[0], BELOW), 1);
    twin.ticks(40);
    assert_eq!(count(&twin.0[0], BELOW), 5);
}

/// Block changes at the target, the source and the hopper itself wake it.
#[test]
fn block_changes_wake() {
    let mut twin = Twin::new();
    twin.apply(|l| put(l, HOPPER, 0, items::STONE, 2));
    twin.ticks(3);
    assert!(twin.asleep(), "no target, nothing above");
    // A container placed in front.
    twin.apply(|l| place(l, BELOW, ids::BARREL));
    twin.tick();
    assert_eq!(count(&twin.0[0], BELOW), 1);
    // A full block above, then a filled container in its place.
    twin.apply(|l| {
        for slot in 0..27 {
            put(l, BELOW, slot, items::DIRT, 64);
        }
        place(l, ABOVE, ids::STONE);
    });
    twin.ticks(12);
    assert!(twin.asleep());
    twin.apply(|l| {
        place(l, ABOVE, ids::CHEST);
        put(l, ABOVE, 0, items::STONE, 1);
    });
    twin.tick();
    assert_eq!(twin.hopper_items(), 2);
    // The hopper turns east, where an empty chest is (it keeps its block entity).
    twin.apply(|l| place(l, EAST, ids::CHEST));
    twin.ticks(12);
    assert!(twin.asleep());
    twin.apply(|l| {
        let state = l.block(HOPPER).set(FACING, Direction::East);
        l.set_block(HOPPER, state, update::ALL);
    });
    twin.tick();
    assert_eq!(count(&twin.0[0], EAST), 1);
    // Powered and unpowered again without any other change: still nothing to do.
    twin.ticks(40);
    twin.apply(|l| {
        let state = l.block(HOPPER).set(ENABLED, false);
        l.set_block(HOPPER, state, update::CLIENTS);
    });
    twin.ticks(3);
    twin.apply(|l| {
        let state = l.block(HOPPER).set(ENABLED, true);
        l.set_block(HOPPER, state, update::CLIENTS);
    });
    twin.ticks(3);
}

/// An item entity added to or moving into the pick-up area wakes the hopper.
#[test]
fn item_entities_wake() {
    let mut twin = Twin::new();
    twin.apply(|l| place(l, BELOW, ids::CHEST));
    twin.ticks(3);
    assert!(twin.asleep());
    twin.apply(|l| {
        load(
            l,
            "{id:\"minecraft:item\",Pos:[4.5d,-57.9d,4.5d],Item:{id:\"minecraft:stone\",count:3}}",
        );
    });
    twin.tick();
    assert_eq!(twin.hopper_items(), 3, "picked up at once");
    twin.ticks(40);
    assert!(twin.asleep());
    // Far above: the hopper sleeps on; moved into the area: it wakes.
    twin.apply(|l| {
        load(
            l,
            "{id:\"minecraft:item\",Pos:[4.5d,-53.0d,4.5d],Item:{id:\"minecraft:dirt\",count:1}}",
        );
    });
    twin.ticks(2);
    assert!(twin.asleep());
    twin.apply(|l| move_all(l, Vec3::new(4.5, -57.5, 4.5)));
    twin.tick();
    assert_eq!(twin.hopper_items(), 1);
}

/// A container minecart in front wakes the hopper; one that leaves lets it sleep again.
#[test]
fn container_entities_wake() {
    let mut twin = Twin::new();
    twin.apply(|l| put(l, HOPPER, 0, items::STONE, 2));
    twin.ticks(3);
    assert!(twin.asleep());
    twin.apply(|l| {
        load(
            l,
            "{id:\"minecraft:chest_minecart\",UUID:[I;1,2,3,4],Pos:[4.5d,-60.0d,4.5d]}",
        );
    });
    twin.tick();
    assert_eq!(twin.hopper_items(), 1, "pushed into the minecart at once");
    assert!(!twin.asleep());
    twin.apply(|l| move_all(l, Vec3::new(1.5, -60.0, 1.5)));
    twin.ticks(10);
    assert!(twin.asleep(), "the minecart left");
    twin.apply(|l| move_all(l, Vec3::new(4.5, -60.0, 4.5)));
    twin.tick();
    assert_eq!(twin.hopper_items(), 0);
}

/// A sleeping hopper counts its cooldown down like an idle one (also with a check
/// cooldown), and a hopper above that fills it sets its cooldown and wakes it.
#[test]
fn cooldowns_run_on() {
    let mut twin = Twin::new();
    twin.apply(|l| {
        l.settings.hopper_check_cooldown = 3;
        place(l, BELOW, ids::CHEST);
        place(l, ABOVE, ids::HOPPER);
    });
    twin.ticks(5);
    assert!(twin.asleep());
    twin.apply(|l| put(l, ABOVE, 0, items::STONE, 3));
    twin.ticks(60);
    assert_eq!(count(&twin.0[0], BELOW), 3);
    assert!(twin.asleep());
}

/// Neighbours that tick without changing a slot (a burning furnace above, a shulker box lid
/// below) let the hopper sleep; the furnace's next result wakes it.
#[test]
fn busy_neighbours_let_it_sleep() {
    let data = crate::menu::tests::install_data();
    let mut twin = Twin::new();
    twin.apply(|l| l.set_game_data(Some(std::sync::Arc::clone(&data))));
    twin.apply(|l| {
        place(l, BELOW, ids::SHULKER_BOX);
        place(l, ABOVE, ids::FURNACE);
        put(l, ABOVE, 0, items::COBBLESTONE, 2);
        put(l, ABOVE, 1, items::COAL, 1);
    });
    // Set without its cook time, the first item is done at once and goes through.
    twin.ticks(20);
    let moved = |twin: &Twin| count(&twin.0[0], BELOW) + twin.hopper_items();
    assert_eq!(moved(&twin), 1);
    assert!(twin.asleep(), "the furnace burns, nothing to pull yet");
    twin.ticks(100);
    assert!(twin.asleep(), "the furnace still burns");
    twin.ticks(100);
    assert_eq!(moved(&twin), 2, "the next result went through");
    twin.ticks(20);
    assert!(twin.asleep());
}

/// A mob standing on the hopper (neither a container nor an item) lets it sleep.
#[test]
fn mobs_let_it_sleep() {
    let mut twin = Twin::new();
    twin.apply(|l| {
        place(l, BELOW, ids::CHEST);
        load(
            l,
            "{id:\"minecraft:cow\",UUID:[I;1,2,3,5],Pos:[4.5d,-58.0d,4.5d]}",
        );
    });
    twin.ticks(5);
    assert!(twin.asleep());
}

/// A signal locks the hopper, which then sleeps whatever lies around it; the end of the signal
/// wakes it.
#[test]
fn a_locked_hopper_sleeps() {
    let mut twin = Twin::new();
    twin.apply(|l| {
        place(l, EAST, ids::REDSTONE_BLOCK);
        place(l, BELOW, ids::CHEST);
        place(l, ABOVE, ids::CHEST);
        put(l, ABOVE, 0, items::STONE, 1);
        put(l, HOPPER, 0, items::STONE, 1);
    });
    twin.ticks(10);
    assert!(twin.asleep());
    assert_eq!(twin.hopper_items(), 1);
    twin.apply(|l| place(l, EAST, ids::AIR));
    twin.tick();
    assert_eq!(count(&twin.0[0], BELOW), 1, "pushed at once");
    assert_eq!(count(&twin.0[0], ABOVE), 0, "pulled at once");
}

/// New data of a container (`/data`, a plugin's `BlockState.update`) wakes the hopper below it,
/// that of the hopper the hopper itself; its time of the last tick goes on.
#[test]
fn loaded_data_wakes() {
    let mut twin = Twin::new();
    twin.apply(|l| {
        place(l, ABOVE, ids::CHEST);
        place(l, BELOW, ids::CHEST);
    });
    twin.ticks(3);
    assert!(twin.asleep());
    let stone = "{Items:[{Slot:0b,id:\"minecraft:stone\",count:1}]}";
    let stone = soulshale_nbt::snbt::parse_compound(stone).expect("snbt");
    twin.apply(|l| assert!(l.load_block_entity_nbt(ABOVE, &stone)));
    twin.tick();
    assert_eq!(twin.hopper_items(), 1);
    twin.ticks(20);
    assert!(twin.asleep());
    twin.apply(|l| assert!(l.load_block_entity_nbt(HOPPER, &stone)));
    twin.tick();
    assert_eq!(count(&twin.0[0], BELOW), 2);
}

/// Random blocks, signals, contents, data, entities, pistons, `/clone`, `/fill` and structures
/// around hoppers of every direction at the corner of four chunks: every tick, the world with
/// sleeping hoppers is the one without. At the end no item comes or goes by itself.
#[test]
fn random_changes_are_noticed_at_once() {
    use soulshale_base::random::LegacyRandom;

    let area = edit_tests::Area::new();
    let mut twin = Twin::new();
    let mut r = LegacyRandom::new(3036);
    let (mut slept, mut moved, mut pushed, mut before) = (0, 0, 0, 0);
    for tick in 0..2500 {
        // Calm times in between let hoppers fall asleep.
        if tick % 50 < 20 {
            area.change(&mut twin, &mut r, 4);
        }
        if tick % 500 == 45 {
            twin.apply(|l| l.save(true));
        }
        twin.tick_all();
        area.agrees(&mut twin, tick);
        let now = area.hopper_items(&twin.0[0]);
        moved += i32::from(now != before);
        before = now;
        let all = area.asleep(&twin);
        assert_eq!(twin.0[0].block_entities.rests.live(), all, "tick {tick}");
        slept += all;
        pushed += usize::from(all > 0 && twin.0[0].block_entities.has_moving_pistons());
    }
    assert!(
        slept > 8_000 && moved > 200 && pushed > 50,
        "{slept} {moved} {pushed}"
    );

    // From here on only signals and pistons change, and nothing uses items up.
    twin.apply(|l| area.clear_consumers(l));
    let total = count_all(&twin.0[0]);
    assert!(total > 100, "{total}");
    for tick in 0..600 {
        if tick % 40 < 10 {
            area.switch(&mut twin, &mut r);
        }
        twin.tick_all();
        area.agrees(&mut twin, tick);
        assert_eq!(count_all(&twin.0[0]), total, "tick {tick}");
    }
}

/// The items of every block entity and entity of the world.
fn count_all(level: &Level) -> i32 {
    let blocks: i32 = level
        .block_entities
        .per_chunk()
        .flat_map(|(chunk, _)| level.block_entities.in_chunk(chunk))
        .map(|(pos, _)| count(level, pos))
        .sum();
    let held = level.entities.store.ids().map(|id| {
        let lies = level.entities.item(id).map_or(0, |d| d.stack.count);
        let slots = level.entities.container_items(id);
        lies + slots.map_or(0, |s| s.iter().map(|s| s.count).sum())
    });
    blocks + held.sum::<i32>()
}
