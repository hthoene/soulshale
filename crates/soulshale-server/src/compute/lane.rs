//! The jobs of one owner of plugin code ([`Lane`]).

use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use super::pool::{BackgroundJob, left_lanes};
use super::{Compute, Job};

/// The plugin jobs ([`Compute::spawn_plugin`]) of one owner: a world whose generator runs plugin
/// code, or the tasks of the plugins. The pool's threads run any number of them at a time. The
/// relief threads ([`super::pool`]) run one only while no other is running: a plugin whose jobs
/// never return does not take them from the other owners.
#[derive(Default)]
pub(crate) struct Lane {
    /// Jobs on a thread now.
    running: AtomicUsize,
    /// Jobs a relief thread left because another was running.
    left: Mutex<BinaryHeap<BackgroundJob>>,
    /// Their order among equal priorities.
    left_so_far: AtomicU64,
}

impl std::fmt::Debug for Lane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lane")
            .field("running", &self.running)
            .finish_non_exhaustive()
    }
}

impl Lane {
    /// Queues a job of this owner.
    pub(crate) fn spawn(self: &Arc<Self>, compute: &Compute, priority: u32, job: Job) {
        let (lane, again) = (Arc::clone(self), compute.clone());
        compute.spawn_plugin(priority, move || {
            let relief = left_lanes();
            let others = lane.running.fetch_add(1, Ordering::SeqCst);
            // Also after a panic of the job.
            let mut turn = Turn {
                lane: &lane,
                compute: &again,
                all: relief.is_none(),
                ran: true,
            };
            match relief {
                Some(left) if others > 0 => {
                    turn.ran = false;
                    lane.leave(priority, job);
                    left.note(&lane, &again);
                }
                _ => job(),
            }
        });
    }

    fn leave(&self, priority: u32, job: Job) {
        let seq = self.left_so_far.fetch_add(1, Ordering::Relaxed);
        let mut left = self.left.lock().unwrap_or_else(PoisonError::into_inner);
        left.push(BackgroundJob {
            priority,
            seq,
            plugin: true,
            job,
        });
    }

    /// Queues the next job that was left again; whether there was one.
    fn queue_next(self: &Arc<Self>, compute: &Compute) -> bool {
        let next = (self.left.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .pop();
        let Some(next) = next else {
            return false;
        };
        self.spawn(compute, next.priority, next.job);
        true
    }

    /// Queues all jobs that were left again.
    pub(super) fn queue_left(self: &Arc<Self>, compute: &Compute) {
        while self.queue_next(compute) {}
    }
}

/// One job's time on a thread. Its end queues jobs that were left again: one from a relief thread,
/// which could only leave the others once more, else all.
struct Turn<'a> {
    lane: &'a Arc<Lane>,
    compute: &'a Compute,
    all: bool,
    /// Whether the job ran: if not, one that runs queues it again at its end, unless that end
    /// came before the job was left.
    ran: bool,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let last = self.lane.running.fetch_sub(1, Ordering::SeqCst) == 1;
        if !(self.ran || last) {
            return;
        }
        if self.all {
            self.lane.queue_left(self.compute);
        } else {
            self.lane.queue_next(self.compute);
        }
    }
}
