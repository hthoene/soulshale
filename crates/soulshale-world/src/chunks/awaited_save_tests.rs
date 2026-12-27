//! Saves somebody waits for ([`Chunks::await_stored`]) on a host whose workers get no core.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::slots::{
    ChunkStore, CompletionTarget, MemoryStore, Priority, RecordKey, StoreOp, Token,
};
use soulshale_storage::{AnvilCodec, Compression};

use super::refused_tests::blank_world;
use super::step_tests::{Blank, NoLight};
use super::unsaveable_tests::{furnish, load, records};
use super::{ChunkSettings, ChunkSlots, Chunks, Executor, TicketId};

const CHOSEN: ChunkPos = ChunkPos::new(0, 0);
/// Far enough away to keep no chunk around [`CHOSEN`] loaded.
const OTHER: ChunkPos = ChunkPos::new(40, 0);

type Job = Box<dyn FnOnce() + Send>;

/// Only awaited jobs run while `starved`.
#[derive(Default)]
struct Workers {
    starved: AtomicBool,
    jobs: Mutex<Vec<Job>>,
}

impl Executor for Workers {
    fn spawn(&self, _: u32, job: Job) {
        if self.starved.load(Ordering::Relaxed) {
            self.jobs.lock().expect("jobs").push(job);
        } else {
            job();
        }
    }

    fn spawn_awaited(&self, _: u32, job: Job) {
        job();
    }
}

/// Counts the writes of each record.
#[derive(Default)]
struct Counting {
    store: MemoryStore,
    written: Mutex<Vec<RecordKey>>,
}

impl ChunkStore for Counting {
    fn submit(&self, token: Token, ops: Vec<StoreOp>, priority: Priority, to: CompletionTarget) {
        let mut written = self.written.lock().expect("written");
        written.extend(ops.iter().filter_map(|op| match op {
            StoreOp::Put { key, .. } => Some(*key),
            _ => None,
        }));
        self.store.submit(token, ops, priority, to);
    }

    fn cancel(&self, token: Token) {
        self.store.cancel(token);
    }
}

/// A world with both chunks loaded and changed, then without a core for its workers.
fn starved_world() -> (Chunks, Arc<Workers>, Arc<Counting>, [TicketId; 2]) {
    soulshale_chunk::facts::install_vanilla(&[], &[], 1);
    let info = blank_world(&std::env::temp_dir());
    let (workers, store) = (Arc::<Workers>::default(), Arc::<Counting>::default());
    let slots = ChunkSlots {
        store: store.clone(),
        codec: Arc::new(AnvilCodec::new(&info, Compression::Deflate)),
        generator: Arc::new(Blank(info.clone())),
        light: Arc::new(NoLight),
        executor: workers.clone(),
    };
    let mut chunks = Chunks::new(info, ChunkSettings::default(), slots);
    let tickets = [CHOSEN, OTHER].map(|pos| {
        let ticket = load(&mut chunks, pos);
        furnish(&mut chunks, pos);
        ticket
    });
    for _ in 0..5 {
        chunks.tick();
    }
    workers.starved.store(true, Ordering::Relaxed);
    store.written.lock().expect("written").clear();
    (chunks, workers, store, tickets)
}

fn unload(chunks: &mut Chunks, pos: ChunkPos, ticket: TicketId, awaited: bool) {
    chunks.remove_ticket(ticket);
    for _ in 0..20 {
        chunks.purge_stale_tickets();
        chunks.tick();
        assert!(chunks.request_unload(pos, true));
        if awaited {
            chunks.await_stored(&[pos]);
        }
    }
    assert!(!chunks.is_loaded_full(pos));
}

/// The chosen chunk is in the store with its last state, the other one still waits; then the
/// workers run what is left, and each record was written once.
fn check(chunks: &mut Chunks, workers: &Workers, store: &Counting) {
    assert!(chunks.is_only_stored(CHOSEN), "nothing holds it");
    assert_eq!(records(&store.store, CHOSEN), [true; 3]);
    assert!(!chunks.is_only_stored(OTHER), "nobody waits for it");

    workers.starved.store(false, Ordering::Relaxed);
    for job in std::mem::take(&mut *workers.jobs.lock().expect("jobs")) {
        job();
    }
    chunks.tick();
    assert!(chunks.is_only_stored(OTHER));
    let written = store.written.lock().expect("written").clone();
    for pos in [CHOSEN, OTHER] {
        let world = soulshale_chunk::slots::DimensionId::default();
        for key in [
            RecordKey::chunk(world, pos),
            RecordKey::entities(world, pos),
            RecordKey::poi(world, pos),
        ] {
            let times = written.iter().filter(|k| **k == key).count();
            assert_eq!(times, 1, "{key:?}");
        }
        load(chunks, pos);
        let block = chunks.block(BlockPos::new(pos.x << 4, 3, pos.z << 4));
        assert_eq!(block, Some(10), "the last state of {pos:?}");
        assert_eq!(chunks.chunk(pos).expect("loaded").entities.len(), 1);
    }
}

#[test]
fn an_awaited_unload_needs_no_idle_core() {
    let (mut chunks, workers, store, [chosen, other]) = starved_world();
    unload(&mut chunks, OTHER, other, false);
    unload(&mut chunks, CHOSEN, chosen, true);
    check(&mut chunks, &workers, &store);
}

/// A save round captured the chunk before the wait for it began.
#[test]
fn a_save_that_waits_already_is_brought_forward() {
    let (mut chunks, workers, store, [chosen, other]) = starved_world();
    unload(&mut chunks, OTHER, other, false);
    chunks.start_save_round(None);
    chunks.autosave_step(Duration::from_secs(1));
    unload(&mut chunks, CHOSEN, chosen, false);
    assert!(!chunks.is_only_stored(CHOSEN));
    chunks.await_stored(&[CHOSEN]);
    chunks.tick();
    check(&mut chunks, &workers, &store);
}
