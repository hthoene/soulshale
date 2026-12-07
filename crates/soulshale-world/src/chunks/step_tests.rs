//! Tests of the job steps a chunk skips (#798).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::light::ChunkLight;
use soulshale_chunk::slots::{
    ChunkGenerator, ChunkStatus, LightEngine, Neighbours, NullCodec, NullStore, ProtoChunk,
    WorldInfo,
};

use crate::chunks::{ChunkSettings, ChunkSlots, Chunks, Executor};

/// Empty chunks, every step a no-op.
struct Blank(WorldInfo);

impl ChunkGenerator for Blank {
    fn new_chunk(&self, pos: ChunkPos) -> ProtoChunk {
        ProtoChunk::empty(pos, &self.0)
    }

    fn generate(&self, _: ChunkStatus, _: &mut [ProtoChunk], _: &mut Neighbours<'_>) {}
}

struct NoLight;

impl LightEngine for NoLight {
    fn initialize_light(&self, _: &mut [ProtoChunk]) {}
    fn light_chunks(&self, _: &mut [ProtoChunk], _: &mut Neighbours<'_>) {}
    fn relight(&self, _: &[BlockPos], _: &Neighbours<'_>) -> Vec<(ChunkPos, ChunkLight)> {
        Vec::new()
    }
}

/// A pool that runs only as many jobs per tick as the test lets it.
#[derive(Default)]
struct Slow(Mutex<VecDeque<Box<dyn FnOnce() + Send>>>);

impl Executor for Slow {
    fn spawn(&self, _: u32, job: Box<dyn FnOnce() + Send>) {
        self.0.lock().unwrap().push_back(job);
    }
}

impl Slow {
    fn run(&self, jobs: usize) {
        for _ in 0..jobs {
            let Some(job) = self.0.lock().unwrap().pop_front() else {
                return;
            };
            job();
        }
    }
}

/// An empty world (view distance 6) on a slow pool.
fn world() -> (Chunks, Arc<Slow>) {
    soulshale_chunk::facts::install_vanilla(&[], &[], 1);
    let info = WorldInfo {
        dimension: "minecraft:overworld".to_owned(),
        dir: std::env::temp_dir(),
        min_y: 0,
        height: 16,
        seed: 0,
        has_sky_light: true,
        biomes: Arc::from(["minecraft:plains".to_owned()]),
        default_biome: 0,
        air: 0,
    };
    let pool = Arc::new(Slow::default());
    let slots = ChunkSlots {
        store: Arc::new(NullStore),
        codec: Arc::new(NullCodec),
        generator: Arc::new(Blank(info.clone())),
        light: Arc::new(NoLight),
        executor: pool.clone(),
    };
    let settings = ChunkSettings {
        view_distance: 6,
        simulation_distance: 6,
        max_jobs: 4,
        vanilla_feature_order: false,
        ..ChunkSettings::default()
    };
    (Chunks::new(info, settings, slots), pool)
}

/// A job step a chunk no longer needs after its level rose is skipped if it did not start.
#[test]
fn steps_beyond_the_new_requirement_are_skipped() {
    let (mut chunks, pool) = world();
    let pos = ChunkPos::new(30, 0);
    let ticket = chunks.add_ticket(pos, 33);
    let ring = ChunkStatus::around_full(1);
    let mut held = None;
    for _ in 0..20_000 {
        pool.run(3);
        chunks.tick();
        if let Some(holder) = chunks.holders.get(&pos)
            && holder.busy
            && holder.planned > ring
            && holder.unneeded.is_some()
        {
            held = holder.planned;
            break;
        }
    }
    let step = held.expect("a held step");
    // Only the ring around the full chunk next to it from now on.
    chunks.add_ticket(ChunkPos::new(pos.x + 1, pos.z), 33);
    chunks.remove_ticket(ticket);
    chunks.tick();
    let holder = chunks.holders.get(&pos).expect("kept");
    assert_eq!(super::required_status(holder.level), ring);
    let unneeded = holder.unneeded.as_ref().expect("in flight");
    assert!(unneeded.load(std::sync::atomic::Ordering::Relaxed));
    pool.run(usize::MAX);
    chunks.tick();
    let status = chunks
        .holders
        .get(&pos)
        .and_then(crate::chunks::Holder::status);
    assert!(status < Some(step), "{status:?} {step:?}");
}
