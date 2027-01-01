//! Cold chunks (#298) at the edge of the loaded area: unfinished ones, and full ones no longer
//! accessible.

use std::sync::Arc;

use soulshale_base::ChunkPos;
use soulshale_chunk::light::ChunkLight;
use soulshale_chunk::slots::{
    ChunkGenerator, ChunkStatus, LightEngine, Neighbours, NullCodec, NullStore, ProtoChunk,
    WorldInfo,
};
use soulshale_chunk::{Chunk, ColdCodec, DensePool};

use super::{ChunkSettings, ChunkSlots, Chunks, FULL_LEVEL, InlineExecutor};

const HEIGHT: u16 = 64;

/// Chunks of mixed blocks, left dense by the terrain step; the features step writes one more.
struct Mixed(WorldInfo, Arc<DensePool>);

impl ChunkGenerator for Mixed {
    fn new_chunk(&self, pos: ChunkPos) -> ProtoChunk {
        ProtoChunk::empty(pos, &self.0)
    }

    fn generate(&self, status: ChunkStatus, targets: &mut [ProtoChunk], _: &mut Neighbours<'_>) {
        for target in targets {
            match status {
                ChunkStatus::Terrain => {
                    let seed = (target.pos.x * 31 + target.pos.z).rem_euclid(13);
                    let seed = u16::try_from(seed).unwrap();
                    let states: Vec<u16> = (0..256 * HEIGHT)
                        .map(|i| (i % 13 + i / 7 % 13 * 5 + seed) % 13)
                        .collect();
                    let dense = self
                        .1
                        .from_columns(&states, usize::from(HEIGHT), |_| false)
                        .unwrap();
                    target.chunk = Chunk::from_dense(
                        0,
                        target.chunk.biome_sections().to_vec(),
                        dense,
                        target.chunk.light().clone(),
                        std::array::from_fn(|_| None),
                    );
                }
                ChunkStatus::Features => assert!(target.chunk.is_dense()),
                _ => {}
            }
        }
    }
}

/// Light that differs in every chunk: a start before the light step, more in it.
struct Patterned;

fn light(chunk: &mut ProtoChunk, layer: usize) {
    let add = chunk.pos.x.wrapping_add(chunk.pos.z).cast_unsigned();
    for i in 0..4096 {
        let level = ((i / 5 + add) % 15) as u8;
        chunk.chunk.light_mut().sky_mut()[layer].set(i & 15, i >> 8, i >> 4 & 15, level);
    }
}

impl LightEngine for Patterned {
    fn initialize_light(&self, chunks: &mut [ProtoChunk]) {
        for chunk in chunks {
            light(chunk, 1);
        }
    }
    fn light_chunks(&self, chunks: &mut [ProtoChunk], _: &mut Neighbours<'_>) {
        for chunk in chunks {
            light(chunk, 2);
        }
    }
    fn relight(
        &self,
        _: &[soulshale_base::BlockPos],
        _: &Neighbours<'_>,
    ) -> Vec<(ChunkPos, ChunkLight)> {
        Vec::new()
    }
}

fn world(cold_chunks: Option<ColdCodec>) -> Chunks {
    soulshale_chunk::facts::install_vanilla(&[], &[], 1);
    let info = WorldInfo {
        dimension: "minecraft:overworld".to_owned(),
        dir: std::env::temp_dir(),
        min_y: 0,
        height: u32::from(HEIGHT),
        seed: 0,
        has_sky_light: true,
        biomes: Arc::from(["minecraft:plains".to_owned()]),
        default_biome: 0,
        air: 0,
    };
    let slots = ChunkSlots {
        store: Arc::new(NullStore),
        codec: Arc::new(NullCodec),
        generator: Arc::new(Mixed(info.clone(), DensePool::new(4096))),
        light: Arc::new(Patterned),
        executor: Arc::new(InlineExecutor),
    };
    let settings = ChunkSettings {
        cold_chunks,
        cold_after: 2,
        ..ChunkSettings::default()
    };
    Chunks::new(info, settings, slots)
}

/// How many of the chunks at distance `ring` from the origin are packed, below full and full.
fn packed(chunks: &Chunks, ring: i32) -> (usize, usize) {
    let (mut unfinished, mut full) = (0, 0);
    for (x, z) in (-ring..=ring).flat_map(|z| (-ring..=ring).map(move |x| (x, z))) {
        let pos = ChunkPos::new(x, z);
        if x.abs().max(z.abs()) != ring {
            continue;
        }
        let system = chunks.system.as_ref().unwrap();
        unfinished += usize::from(system.protos.get(&pos).is_some_and(|h| h.chunk.is_cold()));
        full += usize::from(chunks.holders.get(&pos).is_some_and(|h| h.chunk.is_cold()));
    }
    (unfinished, full)
}

/// The ring around the full chunks is packed while nothing needs it, goes on as if it had never
/// been, and is packed as full chunks too once it is that ring again.
#[test]
fn the_edge_is_packed_and_goes_on_unchanged() {
    let [mut cold, mut live] = [Some(ColdCodec::Lz4), None].map(world);
    let origin = ChunkPos::new(0, 0);
    for chunks in [&mut cold, &mut live] {
        chunks.add_ticket(origin, FULL_LEVEL - 1);
        (0..8).for_each(|_| chunks.tick());
        assert!(chunks.is_full(ChunkPos::new(1, 1)) && !chunks.is_full(ChunkPos::new(2, 2)));
    }
    assert_eq!(packed(&cold, 2), (16, 0));
    assert_eq!(packed(&live, 2), (0, 0));
    assert!(cold.memory_bytes() < live.memory_bytes());

    let tickets = [&mut cold, &mut live].map(|chunks| {
        let ticket = chunks.add_ticket(origin, FULL_LEVEL - 3);
        (0..2).for_each(|_| chunks.tick());
        ticket
    });
    for (x, z) in (-3..=3).flat_map(|z| (-3..=3).map(move |x| (x, z))) {
        let pos = ChunkPos::new(x, z);
        let chunk = |chunks: &Chunks| chunks.holders.get(&pos).unwrap().chunk.as_ref().cloned();
        let [cold, live] = [&cold, &live].map(|chunks| chunk(chunks).unwrap());
        assert!(cold.chunk == live.chunk, "{pos:?}");
        assert_eq!(cold.status, ChunkStatus::Full);
    }

    cold.remove_ticket(tickets[0]);
    (0..8).for_each(|_| cold.tick());
    assert_eq!(packed(&cold, 2), (0, 16));
}
