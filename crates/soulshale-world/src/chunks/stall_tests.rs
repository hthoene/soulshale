//! A synchronous load whose job never reports back fails with an error after the stall limit
//! instead of blocking its thread until the watchdog ends the server.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use soulshale_base::ChunkPos;
use soulshale_chunk::slots::{
    ChunkGenerator, ChunkStatus, ChunkStore, CompletionTarget, MemoryStore, Neighbours, NullCodec,
    Priority, ProtoChunk, StoreOp, Token, WorldInfo, give_up_step,
};

use super::step_tests::{Blank, NoLight};
use crate::chunks::{ChunkSettings, ChunkSlots, Chunks, InlineExecutor};

/// A store that keeps every read and never answers it (a lost job).
#[derive(Default)]
struct Silent(Mutex<Vec<CompletionTarget>>);

impl ChunkStore for Silent {
    fn submit(&self, _: Token, _: Vec<StoreOp>, _: Priority, to: CompletionTarget) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(to);
    }

    fn cancel(&self, _: Token) {}
}

#[test]
fn a_load_without_progress_gives_up_instead_of_hanging() {
    let (tx, rx) = mpsc::channel();
    let spawned = soulshale_platform::thread::named("stalled load".to_owned()).spawn(move || {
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
        let slots = ChunkSlots {
            store: Arc::new(Silent::default()),
            codec: Arc::new(NullCodec),
            generator: Arc::new(Blank(info.clone())),
            light: Arc::new(NoLight),
            executor: Arc::new(InlineExecutor),
        };
        let mut chunks = Chunks::new(info, ChunkSettings::default(), slots);
        chunks.stall_limit = Duration::from_millis(200);
        let pos = ChunkPos::new(0, 0);
        chunks.load_now(pos);
        let _ = tx.send(chunks.is_loaded_full(pos));
    });
    assert!(spawned.is_ok());
    let loaded = rx
        .recv_timeout(Duration::from_secs(30))
        .expect("the load hung on a job that never reports back");
    assert!(!loaded);
}

/// A generator whose features step has to ask a plugin that cannot answer while it is `busy`.
struct Asks {
    blank: Blank,
    busy: Arc<AtomicBool>,
}

impl ChunkGenerator for Asks {
    fn new_chunk(&self, pos: ChunkPos) -> ProtoChunk {
        self.blank.new_chunk(pos)
    }

    fn generate(&self, status: ChunkStatus, _: &mut [ProtoChunk], _: &mut Neighbours<'_>) {
        if status == ChunkStatus::Features && self.busy.load(Ordering::Relaxed) {
            give_up_step();
            soulshale_handover::waker().refuse();
        }
    }
}

/// A load whose step must ask a plugin that waits for this very load ends at once without the
/// chunk; the step runs later and the chunk is complete then.
#[test]
fn a_load_that_waits_for_a_plugin_in_its_own_call_ends_and_the_chunk_comes_later() {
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
    let busy = Arc::new(AtomicBool::new(true));
    let slots = ChunkSlots {
        store: Arc::new(MemoryStore::default()),
        codec: Arc::new(NullCodec),
        generator: Arc::new(Asks {
            blank: Blank(info.clone()),
            busy: Arc::clone(&busy),
        }),
        light: Arc::new(NoLight),
        executor: Arc::new(InlineExecutor),
    };
    let mut chunks = Chunks::new(info, ChunkSettings::default(), slots);
    let pos = ChunkPos::new(0, 0);
    let start = soulshale_platform::time::now();
    chunks.load_now(pos);
    assert!(!chunks.is_loaded_full(pos));
    assert!(start.elapsed() < Duration::from_secs(1), "it ends at once");
    busy.store(false, Ordering::Relaxed);
    chunks.load_now(pos);
    assert!(chunks.is_loaded_full(pos));
}
