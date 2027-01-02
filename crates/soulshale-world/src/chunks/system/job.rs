//! A queued load or step job ([`StepJob`]) and taking it over from a thread that gets no CPU time.
//!
//! A world thread that waits for a chunk runs the queued jobs itself. One that a compute worker at
//! a lowered OS priority already began it would have to wait for, on a busy host for seconds. So
//! after [`STALLED_AFTER`] it takes the job over ([`ChunkSystem::take_over_stalled`]): to the
//! system the job is one that was skipped, so its step (or load) is checked and started again like
//! any other, and runs on the waiting thread or a tick helper. What the first thread still sends
//! is dropped. The job works on copies, so the chunks get exactly one result; a step that is about
//! to change anything else commits itself first and is waited for
//! ([`soulshale_chunk::slots::commit_step`]).

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use soulshale_base::ChunkPos;
use soulshale_chunk::slots::StepClaim;
use soulshale_platform::time::{Duration, Instant, now};

use super::{ChunkSystem, LivePort, SystemDone};
use crate::chunks::order::{WANTED, job_priority};
use crate::chunks::{ChunkSlots, Done, DoneSender, Executor};

/// How long a job a waiting thread needs may run on a thread that may lose its core. Longer than a
/// step takes; one that is only slow is computed twice, with the same result.
pub(in crate::chunks) const STALLED_AFTER: Duration = Duration::from_millis(50);

/// What a job computes; `None`: nothing to apply.
type Work = Box<dyn FnOnce(&Arc<StepClaim>) -> Option<SystemDone> + Send>;

/// The chunks a job keeps busy.
pub(super) enum Holds {
    /// The chunk it loads.
    Load(ChunkPos),
    Step {
        targets: Vec<ChunkPos>,
        /// The neighbours it writes.
        written: Vec<ChunkPos>,
        /// What it counts against the job budget ([`ChunkSystem::in_flight`]).
        weight: usize,
    },
}

/// A queued load or step job. It may be queued twice ([`ChunkSystem::hurry`]); the first
/// thread that takes it runs it.
pub(in crate::chunks) struct StepJob {
    taken: AtomicBool,
    hurried: AtomicBool,
    claim: Arc<StepClaim>,
    holds: Holds,
    /// A step that may call a plugin.
    calls_plugins: bool,
    /// Whether the calling thread may lose its core ([`crate::chunks::Executor::may_stall`]).
    may_stall: fn() -> bool,
    /// Since when a thread runs it, and whether that one may lose its core.
    began: OnceLock<(Instant, bool)>,
    tx: DoneSender,
    /// Locked only by the thread that set `taken`, so never contended.
    work: Mutex<Option<Work>>,
}

thread_local! {
    /// This thread runs no step that may call a plugin ([`help`]).
    static LEAVES_PLUGINS: Cell<bool> = const { Cell::new(false) };
}

/// Runs queued jobs of `executor` on this thread, which waits for them, with `run`. Once the server
/// stops, or while it waits for a save (`save`), each step among them that may call a plugin goes to
/// a thread of its own instead: the workers may all be in one that never returns.
pub(in crate::chunks) fn help(
    executor: &dyn Executor,
    save: bool,
    run: impl FnOnce(&dyn Executor) -> bool,
) -> bool {
    let outer = LEAVES_PLUGINS.replace(save || executor.stopping());
    let helped = run(executor);
    LEAVES_PLUGINS.set(outer);
    helped
}

impl StepJob {
    fn run(self: &Arc<Self>) {
        if self.calls_plugins && LEAVES_PLUGINS.get() && !self.taken.load(Ordering::Acquire) {
            let job = Arc::clone(self);
            let own = soulshale_platform::thread::named("Generator step".to_owned());
            if own.spawn(move || job.run()).is_ok() {
                return;
            }
        }
        if self.taken.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = self.began.set((now(), (self.may_stall)()));
        let work = self
            .work
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(done) = work.and_then(|work| work(&self.claim)) {
            self.tx.send(Done::Step(done, Arc::clone(&self.claim)));
        }
    }

    fn is_stalled(&self, after: Duration) -> bool {
        (self.began.get()).is_some_and(|&(since, stalls)| stalls && since.elapsed() >= after)
    }
}

impl std::fmt::Debug for StepJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StepJob")
            .field("taken", &self.taken)
            .field("claim", &self.claim)
            .finish_non_exhaustive()
    }
}

/// Queues a job: one of a chunk in an urgent area as a job a player waits for
/// ([`crate::chunks::Executor::spawn_awaited`]). It runs as a job of this world
/// ([`super::super::jobs_key`]): a synchronous load of the world declines the calls its plugin
/// generator code makes on it. Returns the queued job, which may be queued again
/// ([`ChunkSystem::hurry`]).
pub(super) fn spawn(
    slots: &ChunkSlots,
    tx: DoneSender,
    urgent: bool,
    priority: u32,
    holds: Holds,
    work: Work,
) -> Arc<StepJob> {
    let key = super::super::jobs_key(slots);
    let executor = &*slots.executor;
    let queued = Arc::new(StepJob {
        taken: AtomicBool::new(false),
        hurried: AtomicBool::new(false),
        claim: Arc::default(),
        calls_plugins: matches!(holds, Holds::Step { .. }) && slots.generator.calls_plugins(),
        holds,
        may_stall: executor.may_stall(),
        began: OnceLock::new(),
        tx,
        work: Mutex::new(Some(Box::new(move |claim| {
            soulshale_handover::as_job(key, || work(claim))
        }))),
    });
    let turn = Arc::clone(&queued);
    let job: Box<dyn FnOnce() + Send> = Box::new(move || turn.run());
    if urgent {
        executor.spawn_awaited(priority, job);
    } else {
        executor.spawn(priority, job);
    }
    queued
}

impl ChunkSystem {
    /// Notes the queued job that keeps its chunks busy ([`Self::hurry`]).
    pub(super) fn set_job(&mut self, job: &Arc<StepJob>) {
        let (targets, written): (&[ChunkPos], &[ChunkPos]) = match &job.holds {
            Holds::Load(pos) => (std::slice::from_ref(pos), &[]),
            Holds::Step {
                targets, written, ..
            } => (targets, written),
        };
        for pos in targets.iter().chain(written) {
            if let Some(holder) = self.protos.get_mut(pos) {
                holder.job = Some(Arc::clone(job));
            }
        }
    }

    /// Queues the job that keeps `pos` busy again as one a waiting tick needs, if no thread
    /// started it yet. It still runs once.
    pub(super) fn hurry(&self, pos: ChunkPos) {
        let Some(job) = self.protos.get(&pos).and_then(|h| h.job.as_ref()) else {
            return;
        };
        if !job.taken.load(Ordering::Acquire) && !job.hurried.swap(true, Ordering::Relaxed) {
            let job = Arc::clone(job);
            self.slots
                .executor
                .spawn(job_priority(WANTED, 0, 0), Box::new(move || job.run()));
        }
    }

    /// Takes over the jobs the waiting tick needs that a thread without a core runs since `after`
    /// (module docs); whether there were any.
    pub(in crate::chunks) fn take_over_stalled(
        &mut self,
        after: Duration,
        port: &mut impl LivePort,
    ) -> bool {
        let stalled = |holder: &super::ProtoHolder| {
            let job = holder.job.as_ref().filter(|job| job.is_stalled(after))?;
            Some(Arc::clone(job))
        };
        let jobs: Vec<Arc<StepJob>> = if self.wanted.is_empty() {
            self.protos.values().filter_map(stalled).collect()
        } else {
            let wanted = self.wanted.keys();
            wanted
                .filter_map(|pos| stalled(self.protos.get(pos)?))
                .collect()
        };
        let mut any = false;
        for job in jobs {
            // Several chunks name one job.
            if job.claim.is_taken_over() || !job.claim.take_over() {
                continue;
            }
            any = true;
            self.undo(&job, port);
        }
        any
    }

    /// The chunks whose own step has run for `limit` already: what calls a plugin in it may never
    /// return.
    pub(in crate::chunks) fn overdue_steps(&self, limit: Duration) -> Vec<ChunkPos> {
        let overdue = |job: &StepJob, pos: &ChunkPos| {
            matches!(&job.holds, Holds::Step { targets, .. } if targets.contains(pos))
                && (job.began.get()).is_some_and(|(since, _)| since.elapsed() >= limit)
        };
        (self.protos.iter())
            .filter(|(pos, holder)| holder.job.as_ref().is_some_and(|job| overdue(job, pos)))
            .map(|(&pos, _)| pos)
            .collect()
    }

    /// Gives back the queued steps no thread began: a thread that waits for a save would run them
    /// itself, and a plugin's may never return. They start again with the next dispatch.
    pub(in crate::chunks) fn give_back_queued(&mut self, port: &mut impl LivePort) {
        let jobs: Vec<Arc<StepJob>> = (self.protos.values())
            .filter_map(|holder| holder.job.clone())
            .filter(|job| matches!(job.holds, Holds::Step { .. }))
            .collect();
        for job in jobs {
            // Several chunks name one job.
            if !job.taken.swap(true, Ordering::AcqRel) {
                self.undo(&job, port);
            }
        }
    }

    /// A job of which nothing will be applied: what it was for is checked and started again.
    fn undo(&mut self, job: &StepJob, port: &mut impl LivePort) {
        match &job.holds {
            // Read from the store again.
            Holds::Load(pos) => {
                self.in_flight -= 1;
                if let Some(holder) = self.protos.get_mut(pos) {
                    holder.job_done();
                }
                self.wake(*pos, port);
            }
            Holds::Step {
                targets,
                written,
                weight,
            } => self.apply_done(
                SystemDone::Skipped {
                    targets: targets.clone(),
                    written: written.clone(),
                    weight: *weight,
                    given_up: false,
                    starts: Vec::new(),
                },
                port,
            ),
        }
    }
}
