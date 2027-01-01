//! The spread of fluids inside a body of fluid.

use soulshale_base::BlockPos;
use soulshale_base::random::{LegacyRandom, RandomSource};
use soulshale_data::block::property::{LEVEL, SLAB_TYPE};
use soulshale_data::block::values::SlabType;
use soulshale_data::block::{BlockState, ids};

use super::{Kind, get_spread, search_spread};
use crate::level::tests::{flat_level, tick};
use crate::update;

/// The ground of the flat world is at Y -61.
const FLOOR: i32 = -60;

#[test]
fn a_spread_without_search_is_the_searched_one() {
    let mut level = flat_level();
    let mut random = LegacyRandom::new(3037);
    let water = |n| ids::WATER.default_state().with(LEVEL, n).unwrap();
    let lava = |n| ids::LAVA.default_state().with(LEVEL, n).unwrap();
    let slab = ids::STONE_SLAB.default_state();
    let mut blocks = vec![BlockState::AIR, ids::STONE.default_state(), slab];
    blocks.push(slab.with(SLAB_TYPE, SlabType::Top).unwrap());
    blocks.push(ids::SEAGRASS.default_state());
    for n in [0, 0, 1, 4, 7, 8, 8, 8, 8] {
        blocks.extend([water(n), lava(n)]);
    }
    for (x, y, z) in cube(24, 2) {
        let n = random.next_int_bounded(i32::try_from(blocks.len()).unwrap());
        let state = blocks[usize::try_from(n).unwrap()];
        level.set_block(BlockPos::new(x, FLOOR + y, z), state, update::NONE);
    }
    let mut empty = 0;
    for (x, y, z) in cube(24, 2) {
        let pos = BlockPos::new(x, FLOOR + y, z);
        let state = level.block(pos);
        for kind in [Kind::Water, Kind::Lava] {
            let searched = search_spread(&level, kind, pos, state);
            assert_eq!(get_spread(&level, kind, pos, state), searched, "{pos:?}");
            empty += usize::from(searched.is_empty());
        }
    }
    assert!(empty > 100, "{empty} without a side to flow to");
}

fn cube(side: i32, height: i32) -> impl Iterator<Item = (i32, i32, i32)> {
    (0..height).flat_map(move |y| (0..side).flat_map(move |x| (0..side).map(move |z| (x, y, z))))
}

/// `cargo test -p soulshale-game --profile release-fast --lib fluid::tests -- --ignored --nocapture`:
/// the ticks after the floor below three layers of fluid went, the longest first.
#[test]
#[ignore = "micro benchmark"]
fn bench_release() {
    for fluid in [ids::WATER, ids::LAVA] {
        let mut level = flat_level();
        for (x, y, z) in cube(61, 4) {
            let state = if y == 0 { ids::STONE } else { fluid }.default_state();
            let pos = BlockPos::new(x - 30, FLOOR + 20 + y, z - 30);
            level.set_block(pos, state, update::CLIENTS);
        }
        for (x, _, z) in cube(61, 1) {
            let pos = BlockPos::new(x - 30, FLOOR + 20, z - 30);
            level.set_block_and_update(pos, BlockState::AIR);
        }
        let mut times = Vec::new();
        for n in 0..700 {
            let start = std::time::Instant::now();
            tick(&mut level);
            times.push((start.elapsed(), n));
        }
        let total: std::time::Duration = times.iter().map(|t| t.0).sum();
        times.sort_unstable_by(|a, b| b.cmp(a));
        println!("{fluid:?}: all {total:?}, longest {:?}", &times[..12]);
    }
}
