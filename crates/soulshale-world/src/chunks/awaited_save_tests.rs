//! Saves somebody waits for ([`Chunks::await_stored`]) on a host whose workers get no core.

use std::cell::Cell;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::slots::{
    ChunkCodec, ChunkStore, CompletionTarget, Decoded, MemoryStore, Priority, ProtoChunk,
    RecordKey, RecordMeta, StoreOp, Token,
};
use soulshale_storage::{AnvilCodec, Compression};

use super::refused_tests::blank_world;
use super::step_tests::{Blank, NoLight};
use super::unsaveable_tests::{furnish, load, records};
use super::{ChunkSettings, ChunkSlots, Chunks, Executor, SaveFence, TicketId};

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

    fn may_stall(&self) -> fn() -> bool {
        || ON_WORKER.get()
    }
}

impl Workers {
    fn take(&self) -> Vec<Job> {
        std::mem::take(&mut *self.jobs.lock().expect("jobs"))
    }
}

thread_local! {
    static ON_WORKER: Cell<bool> = const { Cell::new(false) };
}

/// A codec in which a worker loses its core until `go_on`.
struct Losing {
    codec: AnvilCodec,
    /// Whether a worker is held, and whether it may go on.
    state: Mutex<(bool, bool)>,
    changed: Condvar,
}

impl Losing {
    fn wait(&self, until: impl Fn(&(bool, bool)) -> bool) {
        let state = self.state.lock().expect("state");
        let limit = Duration::from_secs(60);
        let waited = self
            .changed
            .wait_timeout_while(state, limit, |s| !until(s))
            .expect("state");
        assert!(!waited.1.timed_out());
    }

    fn set(&self, change: impl FnOnce(&mut (bool, bool))) {
        change(&mut self.state.lock().expect("state"));
        self.changed.notify_all();
    }
}

type Bytes = (RecordMeta, Arc<[u8]>);

impl ChunkCodec for Losing {
    fn encode(&self, chunk: &ProtoChunk) -> io::Result<Bytes> {
        if ON_WORKER.get() {
            self.set(|s| s.0 = true);
            self.wait(|s| s.1);
        }
        self.codec.encode(chunk)
    }

    fn decode(&self, pos: ChunkPos, m: &RecordMeta, b: &[u8]) -> io::Result<Decoded<ProtoChunk>> {
        self.codec.decode(pos, m, b)
    }

    fn encode_entities(&self, chunk: &ProtoChunk) -> io::Result<Bytes> {
        self.codec.encode_entities(chunk)
    }

    fn decode_entities(
        &self,
        pos: ChunkPos,
        m: &RecordMeta,
        b: &[u8],
    ) -> io::Result<Decoded<Vec<Arc<[u8]>>>> {
        self.codec.decode_entities(pos, m, b)
    }

    fn encode_poi(&self, chunk: &ProtoChunk) -> io::Result<Bytes> {
        self.codec.encode_poi(chunk)
    }

    fn decode_poi(
        &self,
        pos: ChunkPos,
        m: &RecordMeta,
        b: &[u8],
    ) -> io::Result<Decoded<Option<Arc<[u8]>>>> {
        self.codec.decode_poi(pos, m, b)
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
    let (chunks, workers, store, tickets, _) = losing_world();
    (chunks, workers, store, tickets)
}

type World = (
    Chunks,
    Arc<Workers>,
    Arc<Counting>,
    [TicketId; 2],
    Arc<Losing>,
);

fn losing_world() -> World {
    soulshale_chunk::facts::install_vanilla(&[], &[], 1);
    let info = blank_world(&std::env::temp_dir());
    let (workers, store) = (Arc::<Workers>::default(), Arc::<Counting>::default());
    let codec = Arc::new(Losing {
        codec: AnvilCodec::new(&info, Compression::Deflate),
        state: Mutex::default(),
        changed: Condvar::new(),
    });
    let slots = ChunkSlots {
        store: store.clone(),
        codec: codec.clone(),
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
    (chunks, workers, store, tickets, codec)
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
    for job in workers.take() {
        job();
    }
    chunks.tick();
    assert!(chunks.is_only_stored(OTHER));
    written_once(store);
    for pos in [CHOSEN, OTHER] {
        load(chunks, pos);
        let block = chunks.block(BlockPos::new(pos.x << 4, 3, pos.z << 4));
        assert_eq!(block, Some(10), "the last state of {pos:?}");
        assert_eq!(chunks.chunk(pos).expect("loaded").entities.len(), 1);
    }
}

fn written_once(store: &Counting) {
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

/// Takes a joint save point and ticks until its records are with the store.
fn cut(chunks: &mut Chunks, begun: impl FnOnce()) {
    let fence = Arc::new(SaveFence::default());
    chunks.share_save_fence(Arc::clone(&fence));
    chunks.start_save_round(None);
    chunks.begin_group(&|n, job| (0..n).for_each(job));
    fence.hold();
    chunks.finish_group();
    assert!(!fence.drained(), "the workers have no core");
    begun();
    tick_until(chunks, || fence.drained());
    assert!(fence.release(), "every chunk could be encoded");
}

fn tick_until(chunks: &mut Chunks, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "the save waits for the workers");
        chunks.tick();
        chunks.autosave_step(Duration::from_millis(1));
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_joint_save_point_needs_no_idle_core() {
    let (mut chunks, workers, store, _) = starved_world();
    cut(&mut chunks, || {});
    for job in workers.take() {
        job();
    }
    written_once(&store);
}

/// A worker lost its core in the middle of an encode job: another thread encodes it again, and
/// what the worker still makes is dropped.
#[test]
fn a_joint_save_point_does_not_wait_for_a_worker_without_a_core() {
    let (mut chunks, workers, store, _, codec) = losing_world();
    std::thread::scope(|scope| {
        cut(&mut chunks, || {
            let jobs = workers.take();
            scope.spawn(move || {
                ON_WORKER.set(true);
                for job in jobs {
                    job();
                }
            });
            codec.wait(|s| s.0);
        });
        codec.set(|s| s.1 = true);
    });
    chunks.tick();
    written_once(&store);
}

/// The same for a save round, but only if somebody waits for it.
#[test]
fn a_save_round_somebody_waits_for_needs_no_idle_core() {
    let (mut chunks, _workers, _store, _) = starved_world();
    let saved = Arc::new(AtomicBool::new(false));
    chunks.start_save_round(None);
    chunks.await_save_round();
    let told = Arc::clone(&saved);
    chunks.when_saved(Box::new(move |ok| told.store(ok, Ordering::Relaxed)));
    tick_until(&mut chunks, || saved.load(Ordering::Relaxed));
}

/// A chunk that unloaded before a save has its records encoded behind the save's own chunks: the
/// save is not done before the store has them. One that unloads later does not hold it up.
#[test]
fn a_save_round_is_done_once_the_unloaded_chunks_before_it_are_stored() {
    let (mut chunks, workers, store, [chosen, other]) = starved_world();
    workers.starved.store(false, Ordering::Relaxed);
    chunks.save_all(true);
    chunks.set_block(BlockPos::new(OTHER.x << 4, 4, 0), 1);
    for _ in 0..5 {
        chunks.tick();
    }
    workers.starved.store(true, Ordering::Relaxed);
    unload(&mut chunks, OTHER, other, false);
    // Those around it unload too: the save has no chunk of its own to wait for.
    for _ in 0..200 {
        chunks.purge_stale_tickets();
        chunks.tick();
    }
    store.written.lock().expect("written").clear();

    let saved = Arc::new(Mutex::new(None));
    let told = Arc::clone(&saved);
    chunks.start_save_round(None);
    chunks.when_saved(Box::new(move |ok| *told.lock().expect("told") = Some(ok)));
    let step = |chunks: &mut Chunks| {
        chunks.autosave_step(Duration::from_secs(1));
        chunks.tick();
        *saved.lock().expect("told")
    };
    for _ in 0..3 {
        assert_eq!(
            step(&mut chunks),
            None,
            "the store lacks the unloaded chunk"
        );
    }
    let jobs = workers.take();
    chunks.set_stored_entities(CHOSEN, Vec::new());
    unload(&mut chunks, CHOSEN, chosen, false);
    assert!(store.written.lock().expect("written").is_empty());
    for job in jobs {
        job();
    }
    chunks.tick();
    assert_eq!(step(&mut chunks), Some(true));
    let written = store.written.lock().expect("written").clone();
    assert!(written.iter().any(|key| key.pos == OTHER));
    assert!(!workers.take().is_empty(), "the later one still waits");
}
