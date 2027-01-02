//! The save pipeline: snapshots of changed chunks are encoded on the pool and submitted to
//! the store, in save rounds and commits. It owns every snapshot from its capture until the
//! store took its records, so a load of a chunk being saved takes that version
//! ([`SavePipeline::encoding`], read-your-writes). Capturing a snapshot is the owner's work
//! (the world for its full chunks, the chunk system for the others); the pipeline never sees
//! a chunk that is still in use.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, TryLockError, Weak};

use soulshale_base::ChunkPos;
use soulshale_base::hash::FxHashMap;
use soulshale_chunk::ProtoChunk;
use soulshale_chunk::slots::{
    ChunkCodec, ChunkStatus, ChunkStore, CompletionTarget, DimensionId, Priority, RecordKey,
    StoreOp, StoreResult, Token,
};
use soulshale_platform::time::{Duration, Instant, now};

use super::{
    ChunkSlots, Dead, Done, DoneSender, MAX_LEVEL, NOT_URGENT, SaveSettings, SavedCallback,
    Snapshot, job_priority, limits::STEPS, owed::Owed,
};

/// Never held while the store is called.
fn lock(owed: &Mutex<Owed>) -> std::sync::MutexGuard<'_, Owed> {
    owed.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The priority of encode jobs that run before generation.
const FIRST: u32 = super::order::SOON;

/// The newest encode job (its token) whose record of each kind a chunk's pending snapshots
/// submitted: a job that runs after a newer one skips the records that one already wrote.
#[derive(Default)]
struct Submitted {
    blocks: AtomicU64,
    entities: AtomicU64,
    poi: AtomicU64,
}

/// A chunk with encode jobs whose records are not submitted yet.
struct Encoding {
    /// The newest snapshot.
    chunk: Arc<ProtoChunk>,
    submitted: Arc<Submitted>,
    /// How many jobs.
    jobs: usize,
    /// The newest job's batch.
    batch: Token,
    /// The newest snapshot's [`Snapshot::moment`].
    moment: u32,
    /// A record could not be made: what the store gets is not all that was captured.
    failed: bool,
    /// Its started jobs run at the normal priority ([`SavePipeline::await_saved`]).
    awaited: bool,
}

impl Encoding {
    fn new(chunk: &Arc<ProtoChunk>) -> Self {
        Encoding {
            chunk: Arc::clone(chunk),
            submitted: Arc::default(),
            jobs: 0,
            batch: Token(0),
            moment: 0,
            failed: false,
            awaited: false,
        }
    }
}

/// Orders the records of a joint save point ahead of later ones while the point completes in
/// the background (one per server, shared by its worlds). The global owner captures the point
/// between ticks and holds the fence; until the storage writer took every record of the jobs
/// already running and releases it, the worlds keep their new encode jobs back.
#[derive(Debug, Default)]
pub struct SaveFence {
    holding: AtomicBool,
    in_flight: AtomicUsize,
    /// Chunks generated to the end since the last [`SaveFence::hold`].
    generated: AtomicUsize,
    /// A chunk could not be encoded since the last [`SaveFence::release`].
    failed: AtomicBool,
    /// The worlds with chunks left out of their saves, how many and why; told to the owner.
    left_out: Mutex<FxHashMap<String, (usize, String)>>,
    left_out_changed: AtomicBool,
}

impl SaveFence {
    /// The worlds whose chunks left out of the saves changed since the last call: how many
    /// they are now and the reason of one.
    pub fn take_left_out(&self) -> Vec<(String, usize, String)> {
        if !self.left_out_changed.swap(false, Ordering::AcqRel) {
            return Vec::new();
        }
        let mut left_out = self.left_out.lock().unwrap_or_else(PoisonError::into_inner);
        let told = left_out
            .iter()
            .map(|(world, (count, reason))| (world.clone(), *count, reason.clone()))
            .collect();
        left_out.retain(|_, (count, _)| *count > 0);
        told
    }

    /// Keeps new encode jobs back from now on.
    pub fn hold(&self) {
        self.generated.store(0, Ordering::Relaxed);
        self.holding.store(true, Ordering::Release);
    }

    /// How many chunks the worlds generated to the end since the last [`SaveFence::hold`].
    pub fn generated(&self) -> usize {
        self.generated.load(Ordering::Relaxed)
    }

    /// Lets the worlds start their kept jobs again (after their records may go to the next point).
    /// Whether every chunk since the last call could be encoded: read while no job runs, so a
    /// failure counts for the point its records belong to and for no other.
    pub fn release(&self) -> bool {
        let encoded = !self.failed.swap(false, Ordering::AcqRel);
        self.holding.store(false, Ordering::Release);
        encoded
    }

    /// Whether new encode jobs are kept back.
    pub fn holding(&self) -> bool {
        self.holding.load(Ordering::Acquire)
    }

    /// Whether every started encode job has submitted its records.
    pub fn drained(&self) -> bool {
        self.in_flight.load(Ordering::Acquire) == 0
    }
}

/// A started encode job, counted until it ends (also when it is dropped unrun).
struct InFlight(Arc<SaveFence>);

impl InFlight {
    fn new(fence: &Arc<SaveFence>) -> Self {
        fence.in_flight.fetch_add(1, Ordering::AcqRel);
        InFlight(Arc::clone(fence))
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::AcqRel);
    }
}

/// A started encode job until its records are submitted. The pool may hold it several times, at
/// its own priority, at a save point's ([`SavePipeline::submit_group`]) and as an awaited one
/// ([`SavePipeline::await_saved`]): the first thread that takes it encodes it. If that one may
/// lose its core ([`super::Executor::may_stall`]), a second one encodes it again after a while
/// ([`SavePipeline::take_over`]). Whoever is done first submits the records, the other one's are
/// dropped.
struct Waiting {
    taken: AtomicBool,
    /// It was taken by a thread that may lose its core.
    may_stall: AtomicBool,
    /// A second thread took it over.
    taken_over: AtomicBool,
    /// Whoever sets it submits.
    encoded: AtomicBool,
    /// Until then. A thread at the normal priority never waits for this lock.
    job: Mutex<Option<(Arc<EncodeJob>, InFlight)>>,
}

impl Waiting {
    fn new(job: EncodeJob, counted: InFlight) -> Arc<Self> {
        Arc::new(Waiting {
            taken: AtomicBool::new(false),
            may_stall: AtomicBool::new(false),
            taken_over: AtomicBool::new(false),
            encoded: AtomicBool::new(false),
            job: Mutex::new(Some((Arc::new(job), counted))),
        })
    }

    /// Runs the job unless a thread took it. With `take_over` also if that one may have lost its
    /// core.
    fn run(&self, stalls: fn() -> bool, take_over: bool) {
        if !self.taken.swap(true, Ordering::AcqRel) {
            self.may_stall.store(stalls(), Ordering::Release);
        } else if !take_over
            || !self.may_stall.load(Ordering::Acquire)
            || self.encoded.load(Ordering::Acquire)
            || self.taken_over.swap(true, Ordering::AcqRel)
        {
            return;
        }
        let job = match self.job.try_lock() {
            Ok(slot) => slot.as_ref().map(|(job, _)| Arc::clone(job)),
            Err(TryLockError::Poisoned(slot)) => {
                let slot = slot.into_inner();
                slot.as_ref().map(|(job, _)| Arc::clone(job))
            }
            // The other thread is taking or giving back the job at this moment.
            Err(TryLockError::WouldBlock) => {
                self.taken_over.store(false, Ordering::Release);
                return;
            }
        };
        let Some(job) = job else {
            return;
        };
        let records = job.encode();
        if self.encoded.swap(true, Ordering::AcqRel) {
            return;
        }
        // Submitted before it counts as ended, and without the lock.
        let slot = self
            .job
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let whole = job.submit(records);
        if let Some((_, counted)) = slot {
            if !whole {
                counted.0.failed.store(true, Ordering::Release);
            }
            drop(counted);
        }
    }
}

/// A started encode job, to be queued again ahead of others.
struct Started {
    job: Weak<Waiting>,
    chunks: Box<[ChunkPos]>,
    /// It was queued behind all generation and not brought forward yet.
    behind: bool,
    since: Instant,
    /// When it was queued, or handed to a thread of its own.
    queued: Instant,
}

/// How long a save somebody waits for leaves its encode jobs to the workers while the ticks go
/// on. Only where other programs keep every core busy do they need longer.
const LATE: Duration = Duration::from_secs(1);

/// A save round: chunks changed before it started, captured from the ticks' remaining time.
#[derive(Default)]
struct SaveRound {
    pending: VecDeque<ChunkPos>,
    waiters: Vec<SavedCallback>,
    /// The light of blocks changed before is still computed: the round captures no chunk it
    /// reaches and does not end before it is applied ([`super::Chunks::save_with_light`]).
    light: bool,
    /// Somebody waits for the round (`save-all flush`): it takes more of each tick, and its
    /// encode jobs run before generation.
    prompt: bool,
    /// A joint save point follows the round ([`super::Chunks::save_with_light`]).
    cut_follows: bool,
    /// More rounds follow before the next joint save point
    /// ([`super::Chunks::start_save_round_full_first`]).
    more_follow: bool,
    /// Somebody waits for the round, which takes no more of the ticks for it
    /// ([`super::Chunks::await_save_round`]).
    awaited: bool,
    /// Set once every chunk is captured: the last batch until then, and how many encode jobs of
    /// unloaded chunks up to it have not submitted their records. A chunk changed before the round
    /// may have unloaded ahead of its capture, so the round's commit waits for them. Later unloads
    /// do not hold it up.
    unloads: Option<(Token, usize)>,
}

/// Encoding, submitting and committing the saves of one world.
pub(super) struct SavePipeline {
    /// The dimension's name, for the log.
    name: String,
    settings: SaveSettings,
    slots: ChunkSlots,
    done_tx: DoneSender,
    inbox_tx: CompletionTarget,
    /// The source of store tokens, shared with the world's loads.
    tokens: Arc<AtomicU64>,
    /// The newest snapshot of each chunk with encode jobs whose records are not submitted
    /// yet, and how many: a load of such a chunk takes this version. The entry stays until
    /// the last of them submitted, also when a newer one went first: an older job may still
    /// hold a record of a kind the newer one does not write (its blocks while the newer one
    /// writes only entities), and a load from the store in between would find the chunk's
    /// records torn. Once submitted, the store answers loads from the pending writes.
    encoding: FxHashMap<ChunkPos, Encoding>,
    /// Held by encode jobs while they check [`Submitted`] and submit.
    submit_order: Arc<Mutex<()>>,
    /// Encode jobs whose records are not submitted yet.
    encode_jobs: usize,
    /// Those started, for the next save point or a wait for a chunk to bring forward.
    started: Vec<Started>,
    /// Some of them found no thread and got one of their own ([`SavePipeline::take_over`]).
    pub(super) starved: bool,
    /// Since when somebody waits for all of them ([`SavePipeline::take_over`]).
    waited_since: Option<Instant>,
    /// Chunks somebody waits for, and until which tick ([`SavePipeline::await_saved`]).
    awaited: FxHashMap<ChunkPos, u64>,
    /// Heap bytes of the unloaded chunks in `encoding` (their only copy).
    unloaded_bytes: usize,
    /// Bytes of the snapshots in the encode jobs whose records are not submitted yet, but for
    /// those of joint save points, which run first anyway. A chunk a save round captured may
    /// unload before its job ran, and then the job holds its only copy as well.
    waiting_bytes: usize,
    /// Unloaded chunks whose records could not be encoded: saved again with the next round.
    unsaved_unloaded: Vec<Snapshot>,
    /// Encode jobs of the save round whose records are not submitted yet.
    round_jobs: usize,
    /// Chunks handed to storage with changed blocks since [`SavePipeline::track_saved`] ran.
    saved: Option<Vec<ChunkPos>>,
    /// The running save round.
    round: Option<SaveRound>,
    /// Chunks a round left to the joint save point after it ([`SaveRound::cut_follows`]) or to
    /// the last round before one ([`SaveRound::more_follow`]). They are still unsaved: the next
    /// round or point takes them, whichever comes first.
    for_later: Vec<ChunkPos>,
    /// Number of the next joint save point, from 1.
    next_cut: u32,
    /// Number of the last commit started.
    commits: u64,
    pub(super) finished: u64,
    confirmed: u64,
    /// Chunks whose newest state no record could be made of, with the reason. Their stored
    /// records stay the last good ones; every save leaves them out and tries them again.
    left_out: FxHashMap<ChunkPos, String>,
    /// Callbacks waiting for a commit, by commit number.
    commit_waiters: Vec<(u64, SavedCallback)>,
    /// A commit is running.
    committing: bool,
    /// Records were submitted since the last commit started.
    uncommitted: bool,
    /// Tick of the last commit.
    last_commit: u64,
    /// See [`SaveFence`].
    fence: Arc<SaveFence>,
    /// The writes the store has not answered; `None`: its commits answer for them.
    owed: Option<Arc<Mutex<Owed>>>,
    /// Commits the store answered that still wait for writes before them.
    settling: Vec<(u64, io::Result<()>)>,
    /// Encode jobs kept back by the fence, in the order they were queued.
    held: Vec<(u32, EncodeJob)>,
}

impl SavePipeline {
    pub(super) fn new(
        name: String,
        settings: SaveSettings,
        slots: ChunkSlots,
        done_tx: DoneSender,
        inbox_tx: CompletionTarget,
        tokens: Arc<AtomicU64>,
    ) -> Self {
        SavePipeline {
            name,
            settings,
            slots,
            done_tx,
            inbox_tx,
            tokens,
            encoding: FxHashMap::default(),
            submit_order: Arc::default(),
            encode_jobs: 0,
            started: Vec::new(),
            starved: false,
            waited_since: None,
            awaited: FxHashMap::default(),
            unloaded_bytes: 0,
            waiting_bytes: 0,
            unsaved_unloaded: Vec::new(),
            round_jobs: 0,
            saved: None,
            round: None,
            for_later: Vec::new(),
            next_cut: 1,
            commits: 0,
            finished: 0,
            confirmed: 0,
            left_out: FxHashMap::default(),
            commit_waiters: Vec::new(),
            committing: false,
            uncommitted: false,
            last_commit: 0,
            fence: Arc::default(),
            owed: (!settings.commits_answer_for_writes).then(Arc::default),
            settling: Vec::new(),
            held: Vec::new(),
        }
    }

    /// Shares the server's [`SaveFence`] (before the first save).
    pub(super) fn share_fence(&mut self, fence: Arc<SaveFence>) {
        self.release_held();
        self.fence = fence;
    }

    /// A chunk was generated to the end ([`SaveFence::generated`]).
    pub(super) fn note_generated(&self) {
        self.fence.generated.fetch_add(1, Ordering::Relaxed);
    }

    /// Whether the fence keeps this world's new encode jobs back.
    pub(super) fn fenced(&self) -> bool {
        self.fence.holding()
    }

    /// Starts the jobs the fence kept back once it is released.
    pub(super) fn release_held(&mut self) {
        if self.held.is_empty() || self.fence.holding() {
            return;
        }
        for (priority, job) in std::mem::take(&mut self.held) {
            self.start(priority, job);
        }
    }

    fn start(&mut self, priority: u32, job: EncodeJob) {
        let chunks: Box<[ChunkPos]> = job.batch.iter().map(|s| s.chunk.pos).collect();
        let awaited =
            !self.awaited.is_empty() && chunks.iter().any(|pos| self.awaited.contains_key(pos));
        for pos in &chunks {
            if let Some(encoding) = self.encoding.get_mut(pos) {
                encoding.awaited &= awaited;
            }
        }
        let waiting = Waiting::new(job, InFlight::new(&self.fence));
        if self.started.len() > 2 * self.encode_jobs + 64 {
            self.started.retain(|s| s.job.strong_count() > 0);
        }
        self.started.push(Started {
            job: Arc::downgrade(&waiting),
            chunks,
            behind: priority != FIRST && !awaited,
            since: now(),
            queued: now(),
        });
        let stalls = self.slots.executor.may_stall();
        let run = Box::new(move || waiting.run(stalls, false));
        if awaited {
            self.slots.executor.spawn_awaited(FIRST, run);
        } else {
            self.slots.executor.spawn(priority, run);
        }
    }

    /// Puts the started encode jobs no worker took yet ahead of generation.
    fn bring_forward(&mut self) {
        let stalls = self.slots.executor.may_stall();
        self.started.retain_mut(|started| {
            let Some(waiting) = started.job.upgrade() else {
                return false;
            };
            if std::mem::take(&mut started.behind) {
                self.slots
                    .executor
                    .spawn(FIRST, Box::new(move || waiting.run(stalls, false)));
            }
            true
        });
    }

    /// Somebody waits until tick `until` for the store to have the last state of `chunks`: their
    /// encode jobs, those started already and those to come, run before generation and at the
    /// normal OS priority ([`super::Executor::spawn_awaited`]).
    pub(super) fn await_saved(&mut self, chunks: &[ChunkPos], until: u64) {
        let mut waiting = false;
        for &pos in chunks {
            self.awaited.insert(pos, until);
            if let Some(encoding) = self.encoding.get_mut(&pos) {
                waiting |= !std::mem::replace(&mut encoding.awaited, true);
            }
        }
        if !waiting {
            return;
        }
        let stalls = self.slots.executor.may_stall();
        for started in &mut self.started {
            if !started.chunks.iter().any(|pos| chunks.contains(pos)) {
                continue;
            }
            if let Some(waiting) = started.job.upgrade() {
                started.behind = false;
                self.slots
                    .executor
                    .spawn_awaited(FIRST, Box::new(move || waiting.run(stalls, false)));
            }
        }
    }

    /// Has the encode jobs somebody waits for run at the normal OS priority once they waited for
    /// `after`: those no worker took, and those of a worker that may have lost its core
    /// ([`Waiting`]). On a host whose cores other programs keep busy, a worker in the idle class
    /// gets next to no CPU time, and one single job held up the save, and with it every later joint
    /// save point, for half a minute. `blocked`: the owner itself waits. Those that no thread took
    /// for [`STEPS`] get one of their own: the others may all be in a plugin's generator that never
    /// returns.
    pub(super) fn take_over(&mut self, after: Duration, blocked: bool) {
        let all = blocked
            || self.fence.holding()
            || (self.round.as_ref()).is_some_and(|r| (r.awaited || r.prompt) && !r.light);
        if self.started.is_empty() || !(all || !self.awaited.is_empty()) {
            self.waited_since = None;
            return;
        }
        let now = now();
        let since = *self.waited_since.get_or_insert(now);
        if now.saturating_duration_since(since) < after {
            return;
        }
        let stalls = self.slots.executor.may_stall();
        let (awaited, executor) = (&self.awaited, &self.slots.executor);
        let mut aside = Vec::new();
        self.started.retain_mut(|started| {
            let Some(waiting) = started.job.upgrade() else {
                return false;
            };
            if waiting.encoded.load(Ordering::Acquire) {
                return false;
            }
            let wanted = all || started.chunks.iter().any(|pos| awaited.contains_key(pos));
            if wanted
                && !waiting.taken.load(Ordering::Acquire)
                && now.saturating_duration_since(started.queued) >= STEPS
            {
                started.queued = now;
                aside.push(waiting);
            } else if wanted && now.saturating_duration_since(started.since) >= after {
                // Looked at again after the same time.
                started.since = now;
                started.behind = false;
                executor.spawn_awaited(FIRST, Box::new(move || waiting.run(stalls, true)));
            }
            true
        });
        if !aside.is_empty() {
            self.starved = true;
            let own = soulshale_platform::thread::named("Chunk saving".to_owned());
            // Without a thread they stay queued, and are tried again.
            let _ = own.spawn(move || {
                for waiting in aside {
                    waiting.run(stalls, false);
                }
            });
        }
    }

    /// Somebody waits for the running round ([`super::Chunks::await_save_round`]).
    pub(super) fn await_round(&mut self) {
        if let Some(round) = &mut self.round {
            round.awaited = true;
        }
    }

    /// Sets the limit of the waiting snapshots and returns their bytes and the number of encode
    /// jobs started behind generation so far.
    #[cfg(test)]
    pub(super) fn limit_waiting(&mut self, bytes: usize) -> (usize, usize) {
        self.settings.max_unsaved_unloaded = bytes;
        let behind = self.started.iter().filter(|s| s.behind).count();
        (self.waiting_bytes, behind)
    }

    /// The version of a chunk being saved, which a load must take.
    pub(super) fn encoding(&self, pos: ChunkPos) -> Option<Arc<ProtoChunk>> {
        self.encoding.get(&pos).map(|e| Arc::clone(&e.chunk))
    }

    /// Whether the version of a chunk being saved is generated to the end.
    pub(super) fn is_encoding_full(&self, pos: ChunkPos) -> bool {
        self.encoding
            .get(&pos)
            .is_some_and(|e| e.chunk.status == ChunkStatus::Full)
    }

    /// Whether the store does not have the newest records of a chunk yet.
    pub(super) fn is_encoding(&self, pos: ChunkPos) -> bool {
        self.encoding.contains_key(&pos)
    }

    /// The latest commit that has not succeeded, if any.
    pub(super) fn unconfirmed(&self) -> Option<u64> {
        (self.confirmed < self.commits).then_some(self.commits)
    }

    pub(super) fn outstanding(&self) -> bool {
        self.under_way() || !self.has_all()
    }

    /// Whether every chunk handed over was stored.
    pub(super) fn has_all(&self) -> bool {
        self.left_out.is_empty() && self.unsaved_unloaded.is_empty() && !self.has_failed_writes()
    }

    /// Whether the answers to writes go to [`SavePipeline::answered`].
    pub(super) fn tracks_writes(&self) -> bool {
        self.owed.is_some()
    }

    /// Whether the store failed writes that were not submitted again.
    pub(super) fn has_failed_writes(&self) -> bool {
        self.owed.as_ref().is_some_and(|o| lock(o).has_failed())
    }

    /// Whether failed writes are to be tried again now, without a save that does it.
    pub(super) fn retry_due(&self, tick: u64) -> bool {
        self.commit_due(tick) && self.has_failed_writes()
    }

    /// Takes the failed writes to submit again, but not those of chunks being encoded: their
    /// jobs may submit newer records at the same time.
    pub(super) fn take_failed_writes(&mut self) -> Vec<StoreOp> {
        let encoding = &self.encoding;
        self.owed.as_ref().map_or_else(Vec::new, |owed| {
            lock(owed).take_failed(|key| !encoding.contains_key(&key.pos))
        })
    }

    /// Submits writes that failed again.
    pub(super) fn submit_again(&mut self, ops: Vec<StoreOp>) {
        let Some(owed) = self.owed.as_ref().filter(|_| !ops.is_empty()) else {
            return;
        };
        let token = Token(self.tokens.fetch_add(1, Ordering::Relaxed) + 1);
        lock(owed).submitted(token, &ops);
        let to = self.inbox_tx.clone();
        (self.slots.store).submit(token, ops, Priority::Background, to);
        self.uncommitted = true;
    }

    /// The store answered a write.
    pub(super) fn answered(&mut self, token: Token, index: usize, result: StoreResult) {
        let Some(owed) = self.owed.clone() else {
            return;
        };
        let mut owed = lock(&owed);
        if owed.answered(token, index, result) {
            log::error!(
                "Couldn't write a chunk of {}, it is written again with the next save: {}",
                self.name,
                owed.reason()
            );
        }
        self.uncommitted |= owed.has_failed();
        let settled: Vec<_> = (self.settling)
            .extract_if(.., |(round, _)| owed.settled(*round))
            .map(|(round, result)| (round, result.and_then(|()| owed.result(round))))
            .collect();
        drop(owed);
        for (round, result) in settled {
            self.finish_commit(round, result);
        }
    }

    /// Whether a save is under way or was not confirmed: unlike a chunk that is left out, it
    /// ends by itself.
    pub(super) fn under_way(&self) -> bool {
        self.round.is_some() || !self.is_idle() || self.unconfirmed().is_some() || self.uncommitted
    }

    /// The chunks no save could store, with the reason.
    pub(super) fn left_out(&self) -> &FxHashMap<ChunkPos, String> {
        &self.left_out
    }

    /// Whether no encode job is running.
    pub(super) fn is_idle(&self) -> bool {
        self.encode_jobs == 0
    }

    /// Heap bytes of the unloaded chunks waiting to be encoded.
    pub(super) fn unloaded_bytes(&self) -> usize {
        self.unloaded_bytes
    }

    /// The chunks of the running round still to capture; `None`: no round runs.
    pub(super) fn round_chunks(&self) -> Option<&VecDeque<ChunkPos>> {
        self.round.as_ref().map(|r| &r.pending)
    }

    /// See [`super::Chunks::track_saved`].
    pub(super) fn track_saved(&mut self, on: bool) -> Option<Vec<ChunkPos>> {
        match (&mut self.saved, on) {
            (Some(saved), true) => Some(std::mem::take(saved)),
            (None, true) => {
                self.saved = Some(Vec::new());
                None
            }
            (_, false) => {
                self.saved = None;
                None
            }
        }
    }

    /// Starts a save round over `changed` or adds them to the running one; `then` gets
    /// the commit result. Returns the unloaded chunks that could not be saved before, for the
    /// owner to submit again unless they were loaded again.
    pub(super) fn start_round(
        &mut self,
        changed: impl IntoIterator<Item = ChunkPos>,
        then: Option<SavedCallback>,
    ) -> Vec<Snapshot> {
        let round = self.round.get_or_insert_with(SaveRound::default);
        round.more_follow = false;
        round.pending.extend(self.for_later.drain(..));
        round.pending.extend(changed);
        round.waiters.extend(then);
        round.unloads = None;
        std::mem::take(&mut self.unsaved_unloaded)
    }

    /// [`SavePipeline::start_round`] whose `first` chunks are captured ahead of those the
    /// running round still holds; `last`: no more rounds follow before the joint save point.
    pub(super) fn start_round_first(
        &mut self,
        mut first: Vec<ChunkPos>,
        rest: impl IntoIterator<Item = ChunkPos>,
        last: bool,
    ) -> Vec<Snapshot> {
        let round = self.round.get_or_insert_with(|| SaveRound {
            more_follow: true,
            ..SaveRound::default()
        });
        round.more_follow &= !last;
        first.append(&mut self.for_later);
        for pos in first.into_iter().rev() {
            round.pending.push_front(pos);
        }
        round.pending.extend(rest);
        round.unloads = None;
        std::mem::take(&mut self.unsaved_unloaded)
    }

    /// The next chunk of the running round to capture.
    pub(super) fn next_in_round(&mut self) -> Option<ChunkPos> {
        self.round.as_mut()?.pending.pop_front()
    }

    /// Returns chunks taken by [`SavePipeline::next_in_round`] that cannot be captured yet.
    pub(super) fn put_back(&mut self, chunks: Vec<ChunkPos>) {
        if let Some(round) = &mut self.round {
            round.pending.extend(chunks);
        }
    }

    /// Lets the running round end soon ([`SaveRound::prompt`]); `cut_follows`: see there.
    pub(super) fn hurry(&mut self, cut_follows: bool) {
        if let Some(round) = &mut self.round {
            round.cut_follows = cut_follows;
            round.prompt = true;
        }
    }

    /// Whether somebody waits for the running round.
    pub(super) fn prompt(&self) -> bool {
        self.round.as_ref().is_some_and(|r| r.prompt)
    }

    /// Whether a joint save point follows the running round.
    pub(super) fn cut_follows(&self) -> bool {
        self.round.as_ref().is_some_and(|r| r.cut_follows)
    }

    /// Whether the running round is ahead of a joint save point and not the last one before it.
    pub(super) fn more_rounds_follow(&self) -> bool {
        self.round.as_ref().is_some_and(|r| r.more_follow)
    }

    /// Number of the joint save point that what is captured now belongs to.
    pub(super) fn next_cut(&self) -> u32 {
        self.next_cut
    }

    /// A joint save point captured its chunks: later captures belong to the one after it.
    pub(super) fn cut_taken(&mut self) {
        self.next_cut = self.next_cut.wrapping_add(1);
    }

    /// Starts (`true`) or ends the running round's wait for light.
    pub(super) fn await_light(&mut self, wait: bool) {
        if let Some(round) = &mut self.round {
            round.light = wait;
            round.unloads = None;
        }
    }

    /// Whether the running round waits for light.
    pub(super) fn awaits_light(&self) -> bool {
        self.round.as_ref().is_some_and(|r| r.light)
    }

    /// Leaves a chunk taken by [`SavePipeline::next_in_round`] to the next round or joint save
    /// point.
    pub(super) fn leave_for_later(&mut self, pos: ChunkPos) {
        self.for_later.push(pos);
    }

    /// How many chunks their round left for later.
    pub(super) fn waiting(&self) -> usize {
        self.for_later.len()
    }

    /// Every chunk of the running round still to capture, and those left for later.
    pub(super) fn take_round(&mut self) -> Vec<ChunkPos> {
        let mut chunks = std::mem::take(&mut self.for_later);
        if let Some(round) = &mut self.round {
            chunks.extend(round.pending.drain(..));
        }
        chunks
    }

    /// Runs `then` with the running save round's result, at once if none runs.
    pub(super) fn when_saved(&mut self, then: SavedCallback) {
        match &mut self.round {
            Some(round) => round.waiters.push(then),
            None if self.finished < self.commits => self.commit_waiters.push((self.commits, then)),
            None => then(self.confirmed == self.commits),
        }
    }

    /// Seals and commits the round once every chunk is captured and submitted; else commits
    /// the saves of unloaded chunks every commit interval.
    pub(super) fn seal(&mut self, tick: u64) {
        self.awaited.retain(|_, until| *until > tick);
        self.release_held();
        self.take_over(LATE, false);
        let unload_jobs = self.encode_jobs - self.round_jobs;
        let last = Token(self.tokens.load(Ordering::Relaxed));
        let sealed = self
            .round
            .as_mut()
            .filter(|r| r.pending.is_empty() && !r.light)
            .is_some_and(|r| r.unloads.get_or_insert((last, unload_jobs)).1 == 0)
            && self.round_jobs == 0;
        // Also while the round waits for light: behind generation they would start only once it is
        // done, and the light has workers of its own ([`super::Executor::spawn_awaited`]).
        if !sealed && self.prompt() {
            self.bring_forward();
        }
        if sealed {
            self.finish_round(tick);
        } else if self.commit_due(tick) {
            self.commit(Vec::new(), tick);
        }
    }

    fn commit_due(&self, tick: u64) -> bool {
        self.round.is_none()
            && self.uncommitted
            && !self.committing
            && tick.saturating_sub(self.last_commit) >= self.settings.commit_interval
    }

    /// Ends the round and commits everything submitted so far; returns the commit's number.
    pub(super) fn finish_round(&mut self, tick: u64) -> u64 {
        let waiters = self.round.take().map(|r| r.waiters).unwrap_or_default();
        self.commit(waiters, tick);
        self.commits
    }

    /// [`SavePipeline::finish_round`] for a joint save point, which waits for no light: a round
    /// that does goes on after it.
    pub(super) fn finish_cut(&mut self, tick: u64) {
        if self.awaits_light() {
            self.commit(Vec::new(), tick);
        } else {
            self.finish_round(tick);
        }
    }

    /// Commits everything submitted so far; `waiters` run when it is done.
    fn commit(&mut self, waiters: Vec<SavedCallback>, tick: u64) {
        self.commits += 1;
        let round = self.commits;
        self.committing = true;
        self.uncommitted = false;
        self.last_commit = tick;
        self.commit_waiters
            .extend(waiters.into_iter().map(|then| (round, then)));
        if let Some(owed) = &self.owed {
            lock(owed).commit(round);
        }
        self.slots.store.commit(round, self.inbox_tx.clone());
    }

    /// The store answered a commit.
    pub(super) fn committed(&mut self, round: u64, result: io::Result<()>) {
        let Some(owed) = &self.owed else {
            return self.finish_commit(round, result);
        };
        let owed = lock(owed);
        if !owed.settled(round) {
            drop(owed);
            self.settling.push((round, result));
            return;
        }
        let result = result.and_then(|()| owed.result(round));
        drop(owed);
        self.finish_commit(round, result);
    }

    /// A commit is done: runs its waiters.
    fn finish_commit(&mut self, round: u64, result: io::Result<()>) {
        self.finished = self.finished.max(round);
        self.committing = self.finished < self.commits;
        let stored = result.is_ok();
        // A save that had to leave a chunk out is told as not complete.
        let saved = stored && self.left_out.is_empty();
        if let Err(e) = result {
            log::error!("Couldn't commit saved chunks of {}: {e}", self.name);
            self.uncommitted |= self.confirmed < round;
        } else {
            self.confirmed = self.confirmed.max(round);
        }
        let mut index = 0;
        while index < self.commit_waiters.len() {
            if self.commit_waiters[index].0 == round {
                let (_, then) = self.commit_waiters.swap_remove(index);
                then(saved);
            } else {
                index += 1;
            }
        }
    }

    /// An encode job is done: its records are submitted, its snapshots go to `dead`. The
    /// owner keeps what failed ([`SavePipeline::keep_unloaded`] for unloaded chunks). `whole`
    /// gets the chunks of which everything captured with a [`Snapshot::moment`] is submitted now.
    pub(super) fn encoded(
        &mut self,
        (token, round, bytes): (Token, bool, usize),
        chunks: Vec<Snapshot>,
        errors: Vec<(ChunkPos, io::Error)>,
        dead: &mut Dead,
        mut whole: impl FnMut(ChunkPos, Token, u32),
    ) {
        self.encode_jobs -= 1;
        self.waiting_bytes = self.waiting_bytes.saturating_sub(bytes);
        self.round_jobs -= usize::from(round);
        if !round
            && let Some((last, jobs)) = self.round.as_mut().and_then(|r| r.unloads.as_mut())
            && token <= *last
        {
            *jobs = jobs.saturating_sub(1);
        }
        self.uncommitted = true;
        let failed: Vec<ChunkPos> = errors.iter().map(|(pos, _)| *pos).collect();
        let before = self.left_out.len();
        for (pos, e) in errors {
            let reason = e.to_string();
            // Tried again with every save: told once.
            if self.left_out.get(&pos) != Some(&reason) {
                log::error!(
                    "Couldn't save chunk {}, {} in {}, it is kept in memory and saved again \
                     later; everything else is saved: {reason}",
                    pos.x,
                    pos.z,
                    self.name
                );
                self.left_out.insert(pos, reason);
            }
        }
        if !self.left_out.is_empty() {
            for Snapshot { chunk, .. } in &chunks {
                if !failed.contains(&chunk.pos) {
                    self.left_out.remove(&chunk.pos);
                }
            }
        }
        if self.left_out.len() != before {
            let (pos, reason) = self.left_out.iter().next().unzip();
            let reason = pos.map_or_else(String::new, |pos| {
                format!(
                    "chunk {}, {}: {}",
                    pos.x,
                    pos.z,
                    reason.map_or("", String::as_str)
                )
            });
            self.fence
                .left_out
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(self.name.clone(), (self.left_out.len(), reason));
            self.fence.left_out_changed.store(true, Ordering::Release);
        }
        for Snapshot { chunk, .. } in chunks {
            if !round {
                self.unloaded_bytes = self.unloaded_bytes.saturating_sub(chunk.chunk.heap_bytes());
            }
            if let Some(encoding) = self.encoding.get_mut(&chunk.pos) {
                encoding.jobs = encoding.jobs.saturating_sub(1);
                encoding.failed |= failed.contains(&chunk.pos);
                if encoding.jobs == 0 {
                    // Loaded again while a record from before its unload still fails: not whole.
                    let kept = |s: &Snapshot| s.chunk.pos == chunk.pos;
                    let failed = encoding.failed || self.unsaved_unloaded.iter().any(kept);
                    if encoding.moment > 0 && !failed {
                        whole(chunk.pos, encoding.batch, encoding.moment);
                    }
                    self.encoding.remove(&chunk.pos);
                }
            }
            dead.chunk(chunk);
        }
    }

    /// Keeps the snapshot of an unloaded chunk that could not be encoded: the version loads
    /// take, saved again with the next round.
    pub(super) fn keep_unloaded(&mut self, snapshot: Snapshot) {
        self.encoding
            .entry(snapshot.chunk.pos)
            .or_insert_with(|| Encoding::new(&snapshot.chunk));
        self.unsaved_unloaded.push(snapshot);
    }

    /// Encodes snapshots on the pool in jobs of about 1 ms; each job submits its records.
    /// `round`: captured by a save round, else the last version of unloaded chunks.
    pub(super) fn submit(&mut self, chunks: &[Snapshot], round: bool) {
        self.encode(chunks, round, false, true);
    }

    /// [`SavePipeline::submit`] of unloaded chunks; `first`: their encode jobs run before
    /// generation at once, not only above [`SaveSettings::max_unsaved_unloaded`].
    pub(super) fn submit_unloaded(&mut self, chunks: &[Snapshot], first: bool) {
        self.encode(chunks, false, first, true);
    }

    /// [`SavePipeline::submit`] of a joint save point's last changes: before generation, in
    /// jobs of a fixed number of chunks (sizing them would read every chunk on the tick).
    /// The point is published only once every earlier encode job submitted its records too
    /// ([`SaveFence::drained`]), so they come forward with it: behind generation they waited
    /// as long as players kept exploring, and no point was published meanwhile.
    pub(super) fn submit_group(&mut self, chunks: &[Snapshot]) {
        self.bring_forward();
        self.encode(chunks, true, true, false);
    }

    fn encode(&mut self, chunks: &[Snapshot], round: bool, first: bool, sized: bool) {
        if chunks.is_empty() {
            return;
        }
        // Snapshots of one chunk may be encoded in any order: they share what was submitted.
        let mut submitted = Vec::with_capacity(chunks.len());
        if let Some(saved) = &mut self.saved {
            saved.extend(chunks.iter().filter(|s| s.blocks).map(|s| s.chunk.pos));
        }
        for snapshot in chunks {
            let encoding = self
                .encoding
                .entry(snapshot.chunk.pos)
                .or_insert_with(|| Encoding::new(&snapshot.chunk));
            encoding.chunk = Arc::clone(&snapshot.chunk);
            encoding.jobs += 1;
            encoding.moment = snapshot.moment;
            submitted.push(Arc::clone(&encoding.submitted));
            if !round {
                self.unloaded_bytes += snapshot.chunk.chunk.heap_bytes();
            }
        }
        let per_job = self.slots.codec.chunks_per_job().max(1);
        self.release_held();
        let mut start = 0;
        while start < chunks.len() {
            let mut end = start;
            let mut bytes = 0;
            while end < chunks.len() && end - start < per_job {
                if !sized {
                    end += 1;
                    continue;
                }
                let chunk = &chunks[end].chunk;
                let size = chunk.chunk.heap_bytes()
                    + chunk.extra.as_ref().map_or(0, |b| b.len())
                    + chunk.entities.iter().map(|b| b.len()).sum::<usize>()
                    + chunk
                        .block_entities
                        .iter()
                        .map(|e| e.nbt.len())
                        .sum::<usize>()
                    + chunk.poi.as_ref().map_or(0, |b| b.len());
                if end > start && bytes + size > 4 * 1024 * 1024 {
                    break;
                }
                bytes += size;
                end += 1;
            }
            let batch = &chunks[start..end];
            let submitted = &submitted[start..end];
            start = end;
            let token = Token(self.tokens.fetch_add(1, Ordering::Relaxed) + 1);
            for snapshot in batch {
                if let Some(encoding) = self.encoding.get_mut(&snapshot.chunk.pos) {
                    encoding.batch = token;
                }
            }
            self.waiting_bytes += bytes;
            // Saving is due anyway; above the limit it goes first, so memory stays bounded.
            let priority = if first || self.waiting_bytes > self.settings.max_unsaved_unloaded {
                FIRST
            } else {
                job_priority(MAX_LEVEL + 1 + NOT_URGENT, MAX_LEVEL + 1, 0)
            };
            let job = EncodeJob {
                batch: batch.to_vec(),
                submitted: submitted.to_vec(),
                round,
                bytes,
                order: Arc::clone(&self.submit_order),
                codec: Arc::clone(&self.slots.codec),
                store: Arc::clone(&self.slots.store),
                owed: self.owed.clone(),
                dimension: self.settings.dimension,
                tx: self.done_tx.clone(),
                inbox: self.inbox_tx.clone(),
                token,
            };
            self.encode_jobs += 1;
            self.round_jobs += usize::from(round);
            if self.fence.holding() {
                self.held.push((priority, job));
            } else {
                self.start(priority, job);
            }
        }
    }
}

/// One encode job: a batch of snapshots turned into records and submitted.
struct EncodeJob {
    batch: Vec<Snapshot>,
    submitted: Vec<Arc<Submitted>>,
    round: bool,
    /// Its part of [`SavePipeline::waiting_bytes`].
    bytes: usize,
    order: Arc<Mutex<()>>,
    codec: Arc<dyn ChunkCodec>,
    store: Arc<dyn ChunkStore>,
    owed: Option<Arc<Mutex<Owed>>>,
    dimension: DimensionId,
    tx: DoneSender,
    inbox: CompletionTarget,
    token: Token,
}

/// What an [`EncodeJob`] made of its snapshots.
struct Records<'a> {
    /// With the place that says which job wrote the record last.
    ops: Vec<(&'a AtomicU64, StoreOp)>,
    errors: Vec<(ChunkPos, io::Error)>,
    /// The parts to save again.
    failed: Vec<Snapshot>,
}

/// Runs an encoder; a panic in it is an error of its chunk, and the job goes on.
fn attempt<T>(encode: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(encode))
        .unwrap_or_else(|_| Err(io::Error::other("the chunk cannot be encoded")))
}

impl EncodeJob {
    /// Whether a newer job submitted the record.
    fn newer(&self, written: &AtomicU64) -> bool {
        written.load(Ordering::Relaxed) > self.token.0
    }

    /// Makes the records; changes nothing.
    fn encode(&self) -> Records<'_> {
        let EncodeJob {
            batch,
            submitted,
            codec,
            ..
        } = self;
        let dimension = self.dimension;
        let newer = |written: &AtomicU64| self.newer(written);
        let mut ops = Vec::with_capacity(batch.len());
        let mut errors = Vec::new();
        let mut failed = Vec::new();
        for (snapshot, written) in batch.iter().zip(submitted) {
            let chunk = &snapshot.chunk;
            let mut retry = Snapshot {
                chunk: Arc::clone(chunk),
                blocks: false,
                entities: false,
                poi: false,
                moment: 0,
            };
            if snapshot.blocks && !newer(&written.blocks) {
                match attempt(|| codec.encode(&packed(chunk))) {
                    Ok((meta, bytes)) => ops.push((
                        &written.blocks,
                        StoreOp::Put {
                            key: RecordKey::chunk(dimension, chunk.pos),
                            meta,
                            bytes,
                        },
                    )),
                    Err(e) => {
                        retry.blocks = true;
                        errors.push((chunk.pos, e));
                    }
                }
            }
            if snapshot.entities && !newer(&written.entities) {
                let key = RecordKey::entities(dimension, chunk.pos);
                if chunk.entities.is_empty() {
                    // `EntityStorage.storeEntities`: no entities, no record.
                    ops.push((&written.entities, StoreOp::Delete(key)));
                } else {
                    match attempt(|| codec.encode_entities(chunk)) {
                        Ok((meta, bytes)) => {
                            ops.push((&written.entities, StoreOp::Put { key, meta, bytes }));
                        }
                        Err(e) => {
                            retry.entities = true;
                            errors.push((chunk.pos, e));
                        }
                    }
                }
            }
            if snapshot.poi && !newer(&written.poi) {
                let key = RecordKey::poi(dimension, chunk.pos);
                if chunk.poi.is_none() {
                    ops.push((&written.poi, StoreOp::Delete(key)));
                } else {
                    match attempt(|| codec.encode_poi(chunk)) {
                        Ok((meta, bytes)) => {
                            ops.push((&written.poi, StoreOp::Put { key, meta, bytes }));
                        }
                        Err(e) => {
                            retry.poi = true;
                            errors.push((chunk.pos, e));
                        }
                    }
                }
            }
            if retry.blocks || retry.entities || retry.poi {
                failed.push(retry);
            }
        }
        Records {
            ops,
            errors,
            failed,
        }
    }

    /// Submits the records; whether every one could be made.
    fn submit(&self, records: Records<'_>) -> bool {
        let Records {
            ops,
            errors,
            failed,
        } = records;
        if !ops.is_empty() {
            // A newer snapshot's job may have run first (it went first above the limit, or
            // ran on another worker): its records stay.
            let _order = self.order.lock().unwrap_or_else(PoisonError::into_inner);
            let ops: Vec<StoreOp> = ops
                .into_iter()
                .filter(|(written, _)| !self.newer(written))
                .map(|(written, op)| {
                    written.store(self.token.0, Ordering::Relaxed);
                    op
                })
                .collect();
            if !ops.is_empty() {
                if let Some(owed) = &self.owed {
                    lock(owed).submitted(self.token, &ops);
                }
                let to = self.inbox.clone();
                (self.store).submit(self.token, ops, Priority::Background, to);
            }
        }
        let whole = errors.is_empty();
        self.tx.send(Done::Encoded {
            token: self.token,
            round: self.round,
            bytes: self.bytes,
            chunks: self.batch.clone(),
            errors,
            failed,
        });
        whole
    }
}

/// Storage sees packed blocks only: a dense chunk captured from a live one is packed here, on
/// the pool, into a copy (the live chunk stays as it is).
pub(super) fn packed(chunk: &Arc<ProtoChunk>) -> std::borrow::Cow<'_, Arc<ProtoChunk>> {
    if !chunk.chunk.is_dense() {
        return std::borrow::Cow::Borrowed(chunk);
    }
    let mut copy = ProtoChunk::clone(chunk);
    copy.chunk.pack_blocks();
    std::borrow::Cow::Owned(Arc::new(copy))
}
