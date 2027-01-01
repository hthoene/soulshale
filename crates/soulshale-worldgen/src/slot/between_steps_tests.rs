//! What a chunk carries from one generation step to the next.

use std::sync::Arc;

use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::slots::{self, ChunkStatus, SavedTick, WorldInfo};
use soulshale_data::block::BlockId;

use super::{InFlight, put, state, take};

/// Ticks and post-processing marks are only in the chunk between two steps, and every step goes
/// on with all of them: a tick that is there is not added again, a loaded one keeps its delay.
#[test]
fn ticks_and_marks_stay_from_step_to_step() {
    crate::test_support::packs();
    let info = WorldInfo {
        dimension: "minecraft:overworld".to_owned(),
        dir: std::env::temp_dir(),
        min_y: -64,
        height: 384,
        seed: 0,
        has_sky_light: true,
        biomes: Arc::from(["minecraft:plains".to_owned()]),
        default_biome: 0,
        air: 0,
    };
    let mut chunk = slots::ProtoChunk::empty(ChunkPos::new(0, 0), &info);
    chunk.status = ChunkStatus::Terrain;
    let at = |i: i32| BlockPos::new(i & 15, i >> 4, 3);
    chunk.block_ticks.push(SavedTick {
        kind: 7,
        pos: at(0),
        delay: 4,
        priority: 0,
    });
    let flight = InFlight::default();
    // The chunk as its steps leave it, with few and with many ticks.
    for step in 1..=3 {
        let mut proto = take(&chunk, &flight.start());
        for i in 0..step * 15 {
            proto.block_ticks_mut().schedule(BlockId(7), at(i), 0);
            proto.fluid_ticks_mut().schedule(2, at(i), 1);
        }
        proto.mark_post_processing(step, 0, 0);
        put(&mut chunk, proto);
        let count = usize::try_from(step * 15).unwrap();
        assert_eq!(
            (chunk.block_ticks.len(), chunk.fluid_ticks.len()),
            (count, count)
        );
        assert!(
            (0..step * 15)
                .zip(&chunk.block_ticks)
                .all(|(i, t)| t.pos == at(i))
        );
        assert_eq!(chunk.block_ticks[0].delay, 4);
        let marks: Vec<i32> = chunk.post_processing.iter().map(|pos| pos.x).collect();
        assert_eq!(marks, (1..=step).collect::<Vec<_>>());
        let kept = state(&chunk).unwrap();
        assert!(kept.block_ticks().ticks().is_empty() && kept.post_processing().is_empty());
    }
}
