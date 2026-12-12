//! The threads of a world's entity round: while entity lanes tick a world's entities on several
//! threads, only region-safe plugins ([`soulshale_abi::plugin_flag::REGION_SAFE`]) may run. The
//! server starts a round only while every plugin subscribed to an event kind that can fire in
//! the walk is region-safe ([`crate::Host::region_safe`]); an event for another plugin there
//! means a kind's flag missed a path, so it escapes instead of reaching the plugin.

use std::cell::RefCell;
use std::marker::PhantomData;
use std::sync::Arc;

/// What a round thread does with an escape: count it for the round.
pub type OnEscape = Arc<dyn Fn(&'static str) + Send + Sync>;

thread_local! {
    /// The round this thread runs a part of; `None` outside rounds.
    static ROUND: RefCell<Option<OnEscape>> = const { RefCell::new(None) };
}

/// Marks the current thread as a runner of an entity round until it drops.
#[derive(Debug)]
#[must_use = "the thread is a round's runner only while this lives"]
pub struct RoundThread {
    /// Stays on the thread that entered.
    _thread: PhantomData<*const ()>,
}

impl RoundThread {
    /// Makes the current thread a runner of a round; `on_escape` hears every event that
    /// escaped on it.
    pub fn enter(on_escape: OnEscape) -> RoundThread {
        ROUND.with_borrow_mut(|round| *round = Some(on_escape));
        RoundThread {
            _thread: PhantomData,
        }
    }
}

impl Drop for RoundThread {
    fn drop(&mut self) {
        ROUND.with_borrow_mut(|round| *round = None);
    }
}

/// The escape handler of the round the current thread runs a part of; `None` outside rounds.
pub(crate) fn current() -> Option<OnEscape> {
    ROUND.with_borrow(Clone::clone)
}
