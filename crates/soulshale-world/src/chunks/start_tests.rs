//! A features step that changes a piece of a structure start saves the chunk that stores it again,
//! and no other one.

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use soulshale_base::ChunkPos;
use soulshale_chunk::slots::{
    ChunkCodec, ChunkGenerator, ChunkStatus, Decoded, MemoryStore, Neighbours, NullCodec,
    ProtoChunk, RecordMeta, WorldInfo, note_changed_start,
};

use super::step_tests::{NoLight, Slow};
use crate::chunks::{ChunkSettings, ChunkSlots, Chunks, Executor, InlineExecutor};

/// The chunk with the start, and one its structure reaches.
const START: ChunkPos = ChunkPos::new(0, 0);
const REACHED: ChunkPos = ChunkPos::new(5, 0);

/// The start's only piece counts the parts placed in [`REACHED`].
struct OneStart(WorldInfo, Arc<AtomicU8>);

impl ChunkGenerator for OneStart {
    fn new_chunk(&self, pos: ChunkPos) -> ProtoChunk {
        ProtoChunk::empty(pos, &self.0)
    }

    fn generate(&self, status: ChunkStatus, chunks: &mut [ProtoChunk], _: &mut Neighbours<'_>) {
        for chunk in chunks {
            if status == ChunkStatus::StructureStarts && chunk.pos == START {
                chunk.extra = Some([self.1.load(Ordering::Relaxed)].into());
            }
            if status == ChunkStatus::Features && chunk.pos == REACHED {
                self.1.fetch_add(1, Ordering::Relaxed);
                let placed = Arc::clone(&self.1);
                note_changed_start(START, "test", move |chunk| {
                    let now = [placed.load(Ordering::Relaxed)];
                    (chunk.extra.as_deref() != Some(&now[..])).then(|| now.into())
                });
            }
        }
    }
}

type Tags = Option<Arc<[u8]>>;

/// Notes the stored tags of each chunk, every time it is saved.
#[derive(Default)]
struct Saved(Mutex<HashMap<ChunkPos, Vec<Tags>>>);

impl Saved {
    fn of(&self, pos: ChunkPos) -> Vec<Tags> {
        self.0
            .lock()
            .unwrap()
            .get(&pos)
            .cloned()
            .unwrap_or_default()
    }
}

impl ChunkCodec for Saved {
    fn decode(&self, pos: ChunkPos, m: &RecordMeta, b: &[u8]) -> io::Result<Decoded<ProtoChunk>> {
        NullCodec.decode(pos, m, b)
    }

    fn encode(&self, chunk: &ProtoChunk) -> io::Result<(RecordMeta, Arc<[u8]>)> {
        let mut saved = self.0.lock().unwrap();
        saved
            .entry(chunk.pos)
            .or_default()
            .push(chunk.extra.clone());
        NullCodec.encode(chunk)
    }

    fn encode_entities(&self, chunk: &ProtoChunk) -> io::Result<(RecordMeta, Arc<[u8]>)> {
        NullCodec.encode_entities(chunk)
    }
}

fn world(executor: Arc<dyn Executor>) -> (Chunks, Arc<Saved>) {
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
    let saved = Arc::new(Saved::default());
    let slots = ChunkSlots {
        store: Arc::new(MemoryStore::default()),
        codec: saved.clone(),
        generator: Arc::new(OneStart(info.clone(), Arc::default())),
        light: Arc::new(NoLight),
        executor,
    };
    (Chunks::new(info, ChunkSettings::default(), slots), saved)
}

/// Ticks until the chunk is full.
fn generate(chunks: &mut Chunks, pos: ChunkPos) {
    for _ in 0..20_000 {
        if chunks.chunk(pos).is_some() {
            return;
        }
        chunks.tick();
    }
    panic!("{pos:?} was not generated");
}

/// The start's chunk is full and saved long before the other one is decorated.
#[test]
fn a_changed_start_is_saved_again_and_nothing_else() {
    let (mut chunks, saved) = world(Arc::new(InlineExecutor));
    let _start = chunks.add_ticket(START, 33);
    generate(&mut chunks, START);
    chunks.save_all(true);
    let beside = ChunkPos::new(-1, 0);
    let before = (saved.of(START).len(), saved.of(beside).len());
    assert_eq!(saved.of(START).last(), Some(&Some([0].into())));

    let _reached = chunks.add_ticket(REACHED, 33);
    generate(&mut chunks, REACHED);
    chunks.save_all(true);
    assert_eq!(saved.of(START).len(), before.0 + 1);
    assert_eq!(saved.of(START).last(), Some(&Some([1].into())));
    assert_eq!(saved.of(beside).len(), before.1, "it did not change");

    chunks.save_all(true);
    assert_eq!(saved.of(START).len(), before.0 + 1);
}

/// The start's chunk is not needed any more while the step still runs: it waits for it.
#[test]
fn the_chunk_of_a_start_stays_until_the_step_that_may_change_it_ends() {
    let pool = Arc::new(Slow::default());
    let (mut chunks, saved) = world(pool.clone());
    let ticket = chunks.add_ticket(REACHED, 33);
    let decorating = |chunks: &Chunks| {
        let system = chunks.system.as_ref().unwrap();
        system.may_change_starts(START) && system.protos.contains_key(&REACHED) && {
            let step = &system.protos[&REACHED];
            step.busy && step.status() == Some(ChunkStatus::Features.parent())
        }
    };
    for _ in 0..20_000 {
        if decorating(&chunks) {
            break;
        }
        pool.run(1);
        chunks.tick();
    }
    assert!(decorating(&chunks), "the step never began");
    let loaded = |chunks: &Chunks| {
        chunks.chunk(START).is_some() || chunks.system.as_ref().unwrap().protos.contains_key(&START)
    };
    chunks.remove_ticket(ticket);
    for _ in 0..2_000 {
        chunks.tick();
    }
    assert!(loaded(&chunks), "unloaded beside the step");
    for _ in 0..2_000 {
        pool.run(usize::MAX);
        chunks.tick();
    }
    assert!(!loaded(&chunks), "kept after the step");
    let last = saved.of(START).pop().flatten();
    assert_eq!(last, Some([0].into()), "the step was skipped");
}
