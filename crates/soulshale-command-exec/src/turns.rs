//! Whose turn it is while an execution waits for other worlds ([`crate::asked`]).
//!
//! In Vanilla a function or the command of a block runs to its end before the next one starts, so
//! packs keep prices and answers in scores and storages every function writes. An execution that
//! waits is not at its end: until then those that would start in any world wait too, and start in
//! their order. Two that already run in different worlds are not kept apart.
//!
//! Commands of plugins and the console do not wait behind others: their results are due at once.
//! The thread that has every world at hand ends those that wait before it goes on.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::{CommandFrame, Env, WorldId, handover};

type Start = Box<dyn FnOnce(&mut Env<'_>) + Send>;

/// The executions that have not started because others wait.
#[derive(Default)]
pub struct Turns {
    /// How many executions wait for other worlds. Changes under the lock.
    waiting: AtomicUsize,
    later: Mutex<VecDeque<(WorldId, Start)>>,
}

impl std::fmt::Debug for Turns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut f = f.debug_struct("Turns");
        f.field("waiting", &self.waiting).finish_non_exhaustive()
    }
}

impl Turns {
    /// Whether an execution waits for other worlds.
    pub fn waiting(&self) -> bool {
        self.waiting.load(Ordering::Relaxed) > 0
    }
}

/// An execution that waits; the ones after it start once this is dropped, also with its world.
pub(crate) struct Turn(Arc<dyn CommandFrame>);

impl Turn {
    pub(crate) fn hold(frame: &dyn CommandFrame) -> Self {
        let turns = frame.turns();
        let _later = turns.later.lock().unwrap_or_else(PoisonError::into_inner);
        turns.waiting.fetch_add(1, Ordering::Relaxed);
        Self(frame.arc())
    }

    /// Starts `starts`, up to one that waits: the others follow it.
    fn start(self, mut starts: VecDeque<(WorldId, Start)>, env: &mut Env<'_>) {
        while let Some((_, start)) = starts.pop_front() {
            start(env);
            if self.0.turns().waiting.load(Ordering::Relaxed) > 1 {
                break;
            }
        }
        let turns = self.0.turns();
        let mut later = turns.later.lock().unwrap_or_else(PoisonError::into_inner);
        starts.append(&mut later);
        *later = starts;
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let turns = self.0.turns();
        let mut later = turns.later.lock().unwrap_or_else(PoisonError::into_inner);
        let next = later.front().map(|&(world, _)| world);
        let last = turns.waiting.load(Ordering::Relaxed) == 1 && !std::thread::panicking();
        let Some(world) = next.filter(|_| last) else {
            turns.waiting.fetch_sub(1, Ordering::Relaxed);
            return;
        };
        // They take this turn over: none may start before them.
        let (starts, others) = later.drain(..).partition(|(w, _)| *w == world);
        *later = others;
        drop(later);
        let turn = Self(Arc::clone(&self.0));
        handover::in_world(&*self.0, world, move |env| turn.start(starts, env));
    }
}

thread_local! {
    /// How many executions run on this thread, one inside the other.
    static RUNNING: Cell<usize> = const { Cell::new(0) };
}

/// An execution runs on this thread: what it starts is part of it.
pub(crate) struct Running;

impl Running {
    pub(crate) fn enter() -> Self {
        RUNNING.set(RUNNING.get().saturating_add(1));
        Self
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.set(RUNNING.get().saturating_sub(1));
    }
}

/// Starts an execution with `start` in the world of `env`, now or when it is its turn (`true`:
/// later); false when it did not end now.
pub(crate) fn in_turn(
    env: &mut Env<'_>,
    start: impl FnOnce(&mut Env<'_>, bool) -> bool + Send + 'static,
) -> bool {
    let turns = env.frame.turns();
    if turns.waiting() && RUNNING.get() == 0 {
        let mut later = turns.later.lock().unwrap_or_else(PoisonError::into_inner);
        if turns.waiting() {
            let start = move |env: &mut Env<'_>| {
                start(env, true);
            };
            later.push_back((env.world, Box::new(start)));
            return false;
        }
    }
    start(env, false)
}
