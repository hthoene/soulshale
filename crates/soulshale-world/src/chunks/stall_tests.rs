//! A synchronous load whose job never reports back fails with an error after the stall limit
//! instead of blocking its thread until the watchdog ends the server.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Duration;

use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::slots::{
    ChunkGenerator, ChunkStatus, ChunkStore, CompletionTarget, MemoryStore, Neighbours, NullCodec,
    Priority, ProtoChunk, StoreOp, Token, WorldInfo, give_up_step,
};
use soulshale_storage::{AnvilCodec, Compression};

use super::refused_tests::blank_world;
use super::step_tests::{Blank, NoLight};
use super::unsaveable_tests::{furnish, records};
use crate::chunks::{ChunkSettings, ChunkSlots, Chunks, Executor, InlineExecutor, Jobs};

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

fn info() -> WorldInfo {
    WorldInfo {
        dimension: "minecraft:overworld".to_owned(),
        dir: std::env::temp_dir(),
        min_y: 0,
        height: 16,
        seed: 0,
        has_sky_light: true,
        biomes: Arc::from(["minecraft:plains".to_owned()]),
        default_biome: 0,
        air: 0,
    }
}

#[test]
fn a_load_without_progress_gives_up_instead_of_hanging() {
    let (tx, rx) = mpsc::channel();
    let spawned = soulshale_platform::thread::named("stalled load".to_owned()).spawn(move || {
        soulshale_chunk::facts::install_vanilla(&[], &[], 1);
        let info = info();
        let slots = ChunkSlots {
            store: Arc::new(Silent::default()),
            codec: Arc::new(NullCodec),
            generator: Arc::new(Blank(info.clone())),
            light: Arc::new(NoLight),
            executor: Arc::new(InlineExecutor),
        };
        let mut chunks = Chunks::new(info, ChunkSettings::default(), slots);
        chunks.limits.load = Duration::from_millis(200);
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
    let info = info();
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

/// Runs the jobs only in the waiting thread, and ends the plugin's call (`busy`) after `left`
/// of them.
struct Late {
    jobs: Mutex<VecDeque<Box<dyn FnOnce() + Send>>>,
    left: AtomicUsize,
    busy: Arc<AtomicBool>,
}

impl Executor for Late {
    fn spawn(&self, _: u32, job: Box<dyn FnOnce() + Send>) {
        self.jobs.lock().unwrap().push_back(job);
    }

    fn help(&self, _: Jobs) -> bool {
        let job = self.jobs.lock().unwrap().pop_front();
        let Some(job) = job else {
            return false;
        };
        job();
        if self.left.load(Ordering::Relaxed) == 0 {
            return true;
        }
        if self.left.fetch_sub(1, Ordering::Relaxed) == 1 {
            self.busy.store(false, Ordering::Relaxed);
        }
        true
    }
}

/// A step started for a load inside a plugin's call is refused only once the next load waits,
/// after the call: that load tries the step again and gets its chunk.
#[test]
fn a_refusal_left_over_from_an_earlier_load_does_not_end_the_next() {
    soulshale_chunk::facts::install_vanilla(&[], &[], 1);
    let info = info();
    let busy = Arc::new(AtomicBool::new(true));
    let late = Arc::new(Late {
        jobs: Mutex::default(),
        left: AtomicUsize::new(0),
        busy: Arc::clone(&busy),
    });
    let slots = ChunkSlots {
        store: Arc::new(MemoryStore::default()),
        codec: Arc::new(NullCodec),
        generator: Arc::new(Asks {
            blank: Blank(info.clone()),
            busy,
        }),
        light: Arc::new(NoLight),
        executor: Arc::clone(&late) as Arc<dyn Executor>,
    };
    let mut chunks = Chunks::new(info, ChunkSettings::default(), slots);
    // The second load starts the refused step of the first chunk again.
    let pos = ChunkPos::new(0, 0);
    for x in [0, 40] {
        chunks.load_now(ChunkPos::new(x, 0));
        assert!(!chunks.is_loaded_full(ChunkPos::new(x, 0)));
    }
    let started = late.jobs.lock().unwrap().len();
    assert!(started > 0, "steps of the earlier loads are left");
    late.left.store(started, Ordering::Relaxed);
    chunks.load_now(pos);
    assert!(chunks.is_loaded_full(pos));
}

type Job = Box<dyn FnOnce() + Send>;

/// One worker, and the thread that waits for a save, run the jobs; one that waits for a load runs
/// none.
struct Worker(Arc<(Mutex<VecDeque<Job>>, Condvar)>);

impl Worker {
    fn start() -> Worker {
        let jobs = Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
        let queue: Arc<(Mutex<VecDeque<Job>>, Condvar)> = Arc::clone(&jobs);
        soulshale_platform::thread::named("worker".to_owned())
            .spawn(move || {
                // Until the test's process ends.
                loop {
                    let jobs = queue.0.lock().unwrap();
                    let job = (queue.1.wait_while(jobs, |jobs| jobs.is_empty()))
                        .unwrap()
                        .pop_front();
                    job.unwrap()();
                }
            })
            .expect("the worker starts");
        Worker(jobs)
    }
}

impl Executor for Worker {
    fn spawn(&self, _: u32, job: Job) {
        self.0.0.lock().unwrap().push_back(job);
        self.0.1.notify_one();
    }

    fn help(&self, jobs: Jobs) -> bool {
        let job = (jobs == Jobs::Any)
            .then(|| self.0.0.lock().unwrap().pop_front())
            .flatten();
        job.map(|job| job()).is_some()
    }
}

/// A plugin's generator whose terrain step does not return while it is `shut`.
struct Gated {
    blank: Blank,
    shut: Arc<(Mutex<bool>, Condvar)>,
}

impl ChunkGenerator for Gated {
    fn new_chunk(&self, pos: ChunkPos) -> ProtoChunk {
        self.blank.new_chunk(pos)
    }

    fn generate(&self, status: ChunkStatus, _: &mut [ProtoChunk], _: &mut Neighbours<'_>) {
        if status == ChunkStatus::Terrain {
            let shut = self.shut.0.lock().unwrap();
            drop(self.shut.1.wait_while(shut, |shut| *shut).unwrap());
        }
    }

    fn runs_plugin_code(&self) -> bool {
        true
    }
}

/// A load whose generator never answers gives up, and the save of a stop after it ends, too: it
/// stores every other chunk. Once the generator answers, the chunk is generated and stored whole.
#[test]
fn a_save_does_not_wait_for_a_generator_that_never_answers() {
    const PLAYED: ChunkPos = ChunkPos::new(0, 0);
    const STUCK: ChunkPos = ChunkPos::new(40, 0);

    soulshale_chunk::facts::install_vanilla(&[], &[], 1);
    let info = blank_world(&std::env::temp_dir());
    let store = Arc::new(MemoryStore::default());
    let shut = Arc::new((Mutex::new(false), Condvar::new()));
    let open = |shut: &(Mutex<bool>, Condvar), to: bool| {
        *shut.0.lock().unwrap() = !to;
        shut.1.notify_all();
    };
    let start = || {
        let slots = ChunkSlots {
            store: store.clone(),
            codec: Arc::new(AnvilCodec::new(&info, Compression::Deflate)),
            generator: Arc::new(Gated {
                blank: Blank(info.clone()),
                shut: Arc::clone(&shut),
            }),
            light: Arc::new(NoLight),
            executor: Arc::new(Worker::start()),
        };
        let mut chunks = Chunks::new(info.clone(), ChunkSettings::default(), slots);
        chunks.limits.load = Duration::from_millis(200);
        chunks.limits.steps = Duration::from_millis(200);
        chunks
    };
    let (tell, told) = mpsc::channel();
    let mut chunks = start();
    let gate = Arc::clone(&shut);
    let saving = soulshale_platform::thread::named("stop".to_owned()).spawn(move || {
        chunks.load_now(PLAYED);
        furnish(&mut chunks, PLAYED);
        open(&gate, false);
        chunks.load_now(STUCK);
        let loaded = chunks.is_full(STUCK);
        chunks.save_all(true);
        tell.send(loaded).unwrap();
        chunks
    });
    let loaded = told
        .recv_timeout(Duration::from_secs(30))
        .expect("the save waits for the generator");
    assert!(!loaded, "the load gave up");
    assert_eq!(records(&store, PLAYED), [true; 3]);

    // The world goes on: the late result counts once.
    let mut chunks = saving.unwrap().join().unwrap();
    open(&shut, true);
    chunks.load_now(STUCK);
    assert!(chunks.is_full(STUCK));
    let mut generated = Vec::new();
    chunks.take_generated(&mut generated);
    assert_eq!(generated.iter().filter(|&&pos| pos == STUCK).count(), 1);
    chunks.save_all(true);
    drop(chunks);

    // The next start finds both.
    let mut chunks = start();
    open(&shut, false);
    for pos in [PLAYED, STUCK] {
        chunks.load_now(pos);
        assert!(chunks.is_full(pos), "{pos:?} is stored whole");
    }
    open(&shut, true);
}

/// `save-all flush` of a running server ends although the only worker is in a generator that never
/// answers: neither the light it waits for nor the encoding gets a thread.
#[test]
fn a_save_with_light_goes_on_beside_a_generator_that_never_answers() {
    const PLAYED: ChunkPos = ChunkPos::new(0, 0);

    soulshale_chunk::facts::install_vanilla(&[], &[], 1);
    let info = blank_world(&std::env::temp_dir());
    let store = Arc::new(MemoryStore::default());
    let shut = Arc::new((Mutex::new(false), Condvar::new()));
    let slots = ChunkSlots {
        store: store.clone(),
        codec: Arc::new(AnvilCodec::new(&info, Compression::Deflate)),
        generator: Arc::new(Gated {
            blank: Blank(info.clone()),
            shut: Arc::clone(&shut),
        }),
        light: Arc::new(NoLight),
        executor: Arc::new(Worker::start()),
    };
    let mut chunks = Chunks::new(info, ChunkSettings::default(), slots);
    chunks.limits.steps = Duration::from_millis(200);
    chunks.add_ticket(PLAYED, 33);
    chunks.load_now(PLAYED);
    furnish(&mut chunks, PLAYED);
    *shut.0.lock().unwrap() = true;
    chunks.add_ticket(ChunkPos::new(40, 0), 33);
    let step = |chunks: &mut Chunks| {
        chunks.tick();
        chunks.autosave_step(Duration::from_millis(5));
        std::thread::sleep(Duration::from_millis(5));
    };
    let deadline = soulshale_platform::time::now() + Duration::from_secs(20);
    let hangs = |chunks: &Chunks| {
        let system = chunks.system.as_ref().unwrap();
        !system.overdue_steps(Duration::from_millis(200)).is_empty()
    };
    while !hangs(&chunks) {
        assert!(soulshale_platform::time::now() < deadline, "a step hangs");
        step(&mut chunks);
    }
    chunks.relight.push(PLAYED, BlockPos::new(1, 1, 1));
    let (done, saved) = mpsc::channel();
    chunks.save_with_light(false);
    chunks.when_saved(Box::new(move |ok| done.send(ok).unwrap()));
    let ok = loop {
        assert!(soulshale_platform::time::now() < deadline, "the save ends");
        step(&mut chunks);
        if let Ok(ok) = saved.try_recv() {
            break ok;
        }
    };
    assert!(ok);
    assert_eq!(records(&store, PLAYED), [true; 3]);
    assert!(
        chunks.changed.contains(&PLAYED),
        "saved again with its light"
    );
    assert!(chunks.take_held_up().is_some(), "the owner is told");
    step(&mut chunks);
    assert!(chunks.take_held_up().is_none(), "once");
    *shut.0.lock().unwrap() = false;
    shut.1.notify_all();
}

/// Runs the jobs only in the waiting thread, of a server that stops.
#[derive(Default)]
struct Alone(Mutex<VecDeque<Job>>);

impl Executor for Alone {
    fn spawn(&self, _: u32, job: Job) {
        self.0.lock().unwrap().push_back(job);
    }

    fn help(&self, _: Jobs) -> bool {
        let job = self.0.lock().unwrap().pop_front();
        job.map(|job| job()).is_some()
    }

    fn stopping(&self) -> bool {
        true
    }
}

/// A stopping server's thread does not run a plugin's generator itself: its load gives up, and the
/// save after it does not wait for the generator again.
#[test]
fn the_thread_of_a_stopping_server_never_ends_up_in_a_generator() {
    const PLAYED: ChunkPos = ChunkPos::new(0, 0);
    const STUCK: ChunkPos = ChunkPos::new(40, 0);

    soulshale_chunk::facts::install_vanilla(&[], &[], 1);
    let info = blank_world(&std::env::temp_dir());
    let store = Arc::new(MemoryStore::default());
    let shut = Arc::new((Mutex::new(false), Condvar::new()));
    let slots = ChunkSlots {
        store: store.clone(),
        codec: Arc::new(AnvilCodec::new(&info, Compression::Deflate)),
        generator: Arc::new(Gated {
            blank: Blank(info.clone()),
            shut: Arc::clone(&shut),
        }),
        light: Arc::new(NoLight),
        executor: Arc::new(Alone::default()),
    };
    let (tell, told) = mpsc::channel();
    let gate = Arc::clone(&shut);
    let stop = soulshale_platform::thread::named("stop".to_owned()).spawn(move || {
        let mut chunks = Chunks::new(info, ChunkSettings::default(), slots);
        chunks.load_now(PLAYED);
        furnish(&mut chunks, PLAYED);
        *gate.0.lock().unwrap() = true;
        chunks.limits.steps = Duration::from_millis(200);
        chunks.load_now(STUCK);
        let gave_up = !chunks.is_full(STUCK) && chunks.gave_up();
        // Longer than the test waits.
        chunks.limits.steps = Duration::from_hours(1);
        chunks.save_all(true);
        tell.send(gave_up).unwrap();
    });
    assert!(stop.is_ok());
    let gave_up = told
        .recv_timeout(Duration::from_secs(30))
        .expect("the thread is in the generator");
    assert!(gave_up, "the load ends without its chunk");
    assert_eq!(records(&store, PLAYED), [true; 3]);
    *shut.0.lock().unwrap() = false;
    shut.1.notify_all();
}
