//! The random changes around hoppers of [`super::random_changes_are_noticed_at_once`].

use soulshale_base::random::{LegacyRandom, RandomSource};
use soulshale_base::{BlockPos, Direction, Vec3};
use soulshale_block::StateExt;
use soulshale_data::block::property::{CHEST_TYPE, FACING, LEVEL};
use soulshale_data::block::values::ChestType;
use soulshale_data::block::{BlockId, BlockState, ids};
use soulshale_data::item::{ItemId, ids as items};
use soulshale_nbt::Compound;

use super::{Twin, count, hopper_count, load, move_one, place, put, settle};
use crate::block::technical::templates::PlaceSettings;
use crate::level::{BlockEntity, Level, update};

const SIZE: [i32; 3] = [6, 4, 6];
const KINDS: [BlockId; 11] = [
    ids::AIR,
    ids::AIR,
    ids::STONE,
    ids::CHEST,
    ids::CHEST,
    ids::BARREL,
    ids::COMPOSTER,
    ids::FURNACE,
    ids::DROPPER,
    ids::CAMPFIRE,
    ids::REDSTONE_BLOCK,
];
const GOODS: [ItemId; 4] = [
    items::STONE,
    items::COAL,
    items::BONE_MEAL,
    items::IRON_SWORD,
];
/// The flags of `/clone` and `/fill`, and of the barriers `/clone` places first.
const COMMAND: u32 = update::CLIENTS | update::SKIP_BLOCK_ENTITY_SIDEEFFECTS;
const BARRIER: u32 = COMMAND | update::SKIP_ON_PLACE | update::SUPPRESS_DROPS | update::KNOWN_SHAPE;

/// The blocks that change, at the corner of four chunks.
pub(super) struct Area {
    cells: Vec<BlockPos>,
    /// The cells and the blocks around them, where pistons push blocks.
    seen: Vec<BlockPos>,
}

fn any(r: &mut LegacyRandom, n: usize) -> usize {
    usize::try_from(r.next_int_bounded(i32::try_from(n).unwrap())).unwrap()
}

fn boxed(min: BlockPos, [x, y, z]: [i32; 3]) -> Vec<BlockPos> {
    (0..y)
        .flat_map(|dy| (0..z).flat_map(move |dz| (0..x).map(move |dx| (dx, dy, dz))))
        .map(|(x, y, z)| min.offset(x, y, z))
        .collect()
}

impl Area {
    pub(super) fn new() -> Area {
        let corner = BlockPos::new(13, -60, 13);
        Area {
            cells: boxed(corner, SIZE),
            seen: boxed(corner.offset(-2, 0, -2), SIZE.map(|n| n + 4)),
        }
    }

    /// Up to `most` - 1 changes, the same in both worlds.
    pub(super) fn change(&self, twin: &mut Twin, r: &mut LegacyRandom, most: i32) {
        for _ in 0..r.next_int_bounded(most) {
            self.change_one(twin, r);
        }
    }

    fn change_one(&self, twin: &mut Twin, r: &mut LegacyRandom) {
        let pos = self.cells[any(r, self.cells.len())];
        let other = self.cells[any(r, self.cells.len())];
        let item = GOODS[any(r, GOODS.len())];
        let (slot, kind, turn) = (any(r, 5), any(r, KINDS.len()), any(r, 6));
        let uuid = r.next_int();
        let (x, y, z) = (pos.x, pos.y, pos.z);
        match any(r, 19) {
            0..=2 => twin.apply(|l| {
                let facing = Direction::ALL[turn];
                let facing = if facing == Direction::Up {
                    Direction::Down
                } else {
                    facing
                };
                let state = ids::HOPPER.default_state().set(FACING, facing);
                l.set_block(pos, state, update::ALL);
            }),
            3 | 4 => twin.apply(|l| place(l, pos, KINDS[kind])),
            5 => twin.apply(|l| {
                // A double chest along X.
                let half = |kind| ids::CHEST.default_state().set(CHEST_TYPE, kind);
                l.set_block(pos, half(ChestType::Left), update::CLIENTS);
                l.set_block(pos.offset(1, 0, 0), half(ChestType::Right), update::CLIENTS);
            }),
            6 | 7 => twin.apply(|l| put(l, pos, slot, item, 3)),
            8 => twin.apply(|l| put(l, pos, slot, items::AIR, 0)),
            9 => twin.apply(|l| {
                load(
                    l,
                    &format!(
                        "{{id:\"minecraft:item\",Pos:[{x}.5d,{y}.1d,{z}.5d],UUID:[I;{uuid},1,2,3],\
                         Item:{{id:\"minecraft:stone\",count:2}}}}"
                    ),
                );
            }),
            10 => twin.apply(|l| {
                load(
                    l,
                    &format!(
                        "{{id:\"minecraft:chest_minecart\",Pos:[{x}.5d,{y}.0d,{z}.5d],\
                         UUID:[I;{uuid},4,5,6],Items:[{{Slot:0b,id:\"minecraft:coal\",count:2}}]}}"
                    ),
                );
            }),
            11 => {
                let to = Vec3::new(
                    f64::from(other.x) + 0.5,
                    f64::from(other.y),
                    f64::from(other.z) + 0.5,
                );
                twin.apply(|l| move_one(l, to));
            }
            12 | 13 => twin.apply(|l| piston(l, pos, Direction::ALL[turn], slot)),
            14 | 15 => self.switch(twin, r),
            16 => twin.apply(|l| clone(l, pos, other)),
            17 => twin.apply(|l| fill(l, pos, slot, item)),
            _ => twin.apply(|l| {
                let template = l.capture_structure(pos, BlockPos::new(2, 2, 2), false, &[]);
                l.place_structure(&template, other, &PlaceSettings::default());
            }),
        }
    }

    /// Turns the signal behind one of the pistons on or off.
    pub(super) fn switch(&self, twin: &mut Twin, r: &mut LegacyRandom) {
        let start = any(r, self.cells.len());
        let round = self.cells[start..].iter().chain(&self.cells[..start]);
        let level = &twin.0[0];
        let piston = round
            .copied()
            .find(|&p| level.block(p).is(ids::STICKY_PISTON));
        let Some(piston) = piston else {
            return;
        };
        let facing = level.block(piston).get(FACING).unwrap_or(Direction::Down);
        let behind = piston.relative(facing.opposite());
        let on = level.block(behind).is(ids::REDSTONE_BLOCK);
        if on || level.block(behind).is_air() {
            let block = if on { ids::AIR } else { ids::REDSTONE_BLOCK };
            twin.apply(|l| place(l, behind, block));
        }
    }

    /// Both worlds have the same blocks and block entities, also as they are saved.
    pub(super) fn agrees(&self, twin: &mut Twin, tick: i32) {
        for &pos in &self.seen {
            twin.apply_mut(|l| settle(l, pos));
            let [sleeping, awake] = &twin.0;
            assert_eq!(sleeping.block(pos), awake.block(pos), "tick {tick} {pos:?}");
            assert_eq!(
                sleeping.block_entity(pos),
                awake.block_entity(pos),
                "tick {tick} {pos:?}"
            );
            if tick % 50 == 49 {
                let saved = [sleeping, awake].map(|l| l.block_entity_nbt(pos));
                assert_eq!(saved[0], saved[1], "tick {tick} {pos:?}");
            }
        }
    }

    pub(super) fn hopper_items(&self, level: &Level) -> i32 {
        self.seen.iter().map(|&p| hopper_count(level, p)).sum()
    }

    /// How many hoppers of the sleeping world sleep, with the one of every twin, which lies
    /// outside the area.
    pub(super) fn asleep(&self, twin: &Twin) -> usize {
        let asleep = |p: &&BlockPos| matches!(twin.0[0].block_entity(**p), Some(BlockEntity::Hopper(h)) if h.sleep.is_asleep());
        self.seen.iter().filter(asleep).count() + usize::from(twin.asleep())
    }

    /// Takes the blocks away that use items up.
    pub(super) fn clear_consumers(&self, level: &mut Level) {
        for &pos in &self.seen {
            let state = level.block(pos);
            if [ids::FURNACE, ids::COMPOSTER, ids::CAMPFIRE]
                .iter()
                .any(|&b| state.is(b))
                || state.is(ids::MOVING_PISTON)
            {
                place(level, pos, ids::AIR);
            }
        }
    }
}

/// A powered sticky piston at `pos` that pushes what a piston may move and a hopper reads: a full
/// block, a signal, a composter that gives bone meal and one that takes items.
fn piston(level: &mut Level, pos: BlockPos, facing: Direction, pushed: usize) {
    let composter = |fill| ids::COMPOSTER.default_state().set(LEVEL, fill);
    let pushed = [
        ids::STONE.default_state(),
        ids::REDSTONE_BLOCK.default_state(),
        composter(8),
        composter(0),
        composter(8),
    ][pushed];
    level.set_block(pos.relative(facing), pushed, update::ALL);
    let state = ids::STICKY_PISTON.default_state().set(FACING, facing);
    level.set_block(pos, state, update::ALL);
    place(level, pos.relative(facing.opposite()), ids::REDSTONE_BLOCK);
}

/// What `/clone` does with the eight blocks from `from`: barriers, the blocks, their data, the
/// neighbour updates.
fn clone(level: &mut Level, from: BlockPos, to: BlockPos) {
    let apart = |a: i32, b: i32| (a - b).abs() >= 2;
    if !apart(from.x, to.x) && !apart(from.y, to.y) && !apart(from.z, to.z) {
        return;
    }
    let blocks: Vec<(BlockPos, BlockState, Option<Compound>, BlockState)> = boxed(from, [2; 3])
        .into_iter()
        .zip(boxed(to, [2; 3]))
        .map(|(from, to)| {
            let data = level.block_entity_nbt(from).map(|mut nbt| {
                for key in ["id", "x", "y", "z"] {
                    nbt.remove(key);
                }
                nbt
            });
            (to, level.block(from), data, level.block(to))
        })
        .collect();
    level.block_batch(|level| {
        for (pos, ..) in blocks.iter().rev() {
            level.set_block(*pos, ids::BARRIER.default_state(), BARRIER);
        }
        for (pos, state, ..) in &blocks {
            level.set_block(*pos, *state, COMMAND);
        }
        for (pos, _, data, _) in &blocks {
            if let Some(data) = data {
                level.load_block_entity_nbt(*pos, data);
            }
        }
        for (pos, .., old) in blocks.iter().rev() {
            level.update_neighbours_on_block_set(*pos, *old);
        }
    });
}

/// `/fill` of two blocks with filled chests, barrels or hoppers.
fn fill(level: &mut Level, pos: BlockPos, kind: usize, item: ItemId) {
    let block = [ids::CHEST, ids::BARREL, ids::HOPPER][kind % 3];
    let data = format!("{{Items:[{{Slot:1b,id:\"{}\",count:1}}]}}", item.name());
    let data = soulshale_nbt::snbt::parse_compound(&data).expect("snbt");
    for pos in boxed(pos, [2, 1, 1]) {
        let old = level.block(pos);
        level.set_block(pos, block.default_state(), COMMAND);
        level.load_block_entity_nbt(pos, &data);
        level.update_neighbours_on_block_set(pos, old);
        assert_eq!(count(level, pos), 1);
    }
}
