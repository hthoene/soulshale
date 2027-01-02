//! Plugin code that never returns may hold every thread for plugin jobs: threads for the jobs of
//! the others then.
//!
//! Once every thread that runs plugin jobs has been in the same one for [`HELD`], as many relief
//! threads start, which take jobs from the same queue. Of the jobs of one owner (a world with a
//! plugin's generator, the plugins' tasks) they run only one at a time, and only while no other
//! thread runs one ([`Lane`](super::super::lane::Lane)): what holds the other threads cannot take
//! these too. They end as soon as one of the others goes on.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use soulshale_platform::time::now;

use super::super::Compute;
use super::super::lane::Lane;
use super::{PLUGIN_THREADS_RUNNING, Queue, Role, Shared, Threads, spawn_thread, take};

/// How long every thread runs the same plugin job before relief threads start.
pub(super) const HELD: Duration = Duration::from_secs(5);

thread_local! {
    static LEFT: RefCell<Option<Arc<LeftLanes>>> = const { RefCell::new(None) };
}

/// On a thread that stands in for those that plugin code holds: where it notes whose jobs it left.
pub(in crate::compute) fn left_lanes() -> Option<Arc<LeftLanes>> {
    LEFT.with_borrow(Clone::clone)
}

/// The owners whose jobs the relief threads left: queued again when these end, whichever owner's
/// job freed a thread.
#[derive(Default)]
pub(in crate::compute) struct LeftLanes(Mutex<Vec<(Arc<Lane>, Compute)>>);

impl LeftLanes {
    pub(in crate::compute) fn note(&self, lane: &Arc<Lane>, compute: &Compute) {
        let mut lanes = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !lanes.iter().any(|(known, _)| Arc::ptr_eq(known, lane)) {
            lanes.push((Arc::clone(lane), compute.clone()));
        }
    }

    fn queue_again(&self) {
        let lanes = std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
        for (lane, compute) in lanes {
            lane.queue_left(&compute);
        }
    }
}

impl Shared {
    /// The queue of the plugin jobs.
    fn plugin_jobs(&self) -> &Queue {
        if self.plugin_threads > 0 {
            &self.plugin
        } else {
            &self.background
        }
    }
}

/// Starts the relief threads if every thread for plugin jobs has been in the same one for
/// `held`, and has them end if not. Called about once a second by the server's thread.
pub(super) fn relieve(
    shared: &Arc<Shared>,
    threads: &Mutex<Threads>,
    workers: usize,
    held: Duration,
) {
    let (role, count) = match shared.plugin_threads {
        0 => (Role::Worker, workers),
        _ if shared.plugin_state.load(Ordering::Acquire) != PLUGIN_THREADS_RUNNING => return,
        count => (Role::Plugin, count),
    };
    // Its holder starts threads: the next call is soon enough.
    let Ok(mut threads) = threads.try_lock() else {
        return;
    };
    if shared.stopping.load(Ordering::SeqCst) {
        return;
    }
    let now = now();
    let (mut any, mut all) = (false, true);
    for thread in threads.handles.iter_mut().filter(|t| t.role == role) {
        if thread.handle.is_finished() {
            continue;
        }
        let jobs = thread.plugin_jobs.load(Ordering::SeqCst);
        if thread.seen.0 != jobs {
            thread.seen = (jobs, now);
        }
        any = true;
        all &= runs_plugin_code(jobs) && now.saturating_duration_since(thread.seen.1) >= held;
    }
    let needed = any && all;
    let before = shared.relief.swap(needed, Ordering::SeqCst);
    if before == needed {
        return;
    }
    if !needed {
        drop(threads);
        shared.left.queue_again();
        shared.plugin_jobs().ready.notify_all();
        return;
    }
    threads
        .handles
        .retain(|thread| !thread.handle.is_finished());
    // Those of an earlier time that still run a job stay.
    let left = (threads.handles.iter())
        .filter(|thread| thread.role == Role::Relief)
        .count();
    for index in left..count {
        match spawn_thread(shared, Role::Relief, index, 0) {
            Ok(thread) => threads.handles.push(thread),
            Err(e) => {
                log::warn!("Cannot start a thread beside those that plugins hold: {e}");
                break;
            }
        }
    }
}

/// Whether a thread with this count ([`super::PoolThread::plugin_jobs`]) is in plugin code.
pub(super) fn runs_plugin_code(plugin_jobs: u64) -> bool {
    plugin_jobs % 2 == 1
}

/// A relief thread: takes the jobs the held threads cannot, until one of those goes on.
pub(super) fn relief(shared: &Shared, plugin_jobs: &AtomicU64) {
    LEFT.set(Some(Arc::clone(&shared.left)));
    let queue = shared.plugin_jobs();
    let mut listening = None;
    while shared.relief.load(Ordering::SeqCst) {
        let next = queue.next(shared, shared.budget.as_deref());
        if !take(shared, next, plugin_jobs, &queue.ready, &mut listening) {
            return;
        }
    }
    drop(listening);
    // What it left since the others were told to go on.
    shared.left.queue_again();
    // A job's wake-up may have come to this thread.
    queue.ready.notify_all();
}
