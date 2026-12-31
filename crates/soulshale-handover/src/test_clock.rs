//! A clock that stands still until a test lets time pass: a thread the system puts aside for a
//! while then changes nothing about the times of a lease.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::sync::{Duration, Instant};

/// More often than an owner reads the clock in two looks at a lease (the time it is lent for, of
/// its turn, of the pause, and of its own wait).
const TWO_LOOKS: u64 = 9;

#[derive(Debug)]
struct Time {
    start: Instant,
    passed: AtomicU64,
    /// How often the owner read the clock.
    reads: AtomicU64,
}

/// The clock of a test: of the thread that made it, which is the owner of the worlds, until it
/// drops, and of the threads that [`Clock::share`] it.
#[derive(Debug)]
pub(crate) struct Clock(Arc<Time>);

thread_local! {
    /// This thread's clock, and whether it is the owner.
    static CLOCK: RefCell<Option<(Arc<Time>, bool)>> = const { RefCell::new(None) };
}

/// Now on this thread's test clock.
pub(crate) fn now() -> Option<Instant> {
    let read = |clock: &RefCell<Option<(Arc<Time>, bool)>>| {
        let clock = clock.borrow();
        let (time, owner) = clock.as_ref()?;
        let at = time.start + Duration::from_nanos(time.passed.load(Ordering::SeqCst));
        if *owner {
            time.reads.fetch_add(1, Ordering::SeqCst);
        }
        Some(at)
    };
    CLOCK.try_with(read).ok().flatten()
}

impl Clock {
    /// Stops the clock of this thread, the owner.
    pub(crate) fn stopped() -> Clock {
        let time = Arc::new(Time {
            start: soulshale_platform::time::now(),
            passed: AtomicU64::new(0),
            reads: AtomicU64::new(0),
        });
        CLOCK.with(|c| c.replace(Some((Arc::clone(&time), true))));
        Clock(time)
    }

    /// `f`, to run on another thread, with this clock.
    pub(crate) fn share<R, F: FnOnce(&Passing) -> R>(
        &self,
        f: F,
    ) -> impl FnOnce() -> R + use<R, F> {
        let time = Arc::clone(&self.0);
        move || {
            CLOCK.with(|c| c.replace(Some((Arc::clone(&time), false))));
            f(&Passing(time))
        }
    }
}

impl Drop for Clock {
    fn drop(&mut self) {
        CLOCK.with(|c| c.replace(None));
    }
}

/// Lets time pass, on a thread that is not the owner.
#[derive(Debug)]
pub(crate) struct Passing(Arc<Time>);

impl Passing {
    pub(crate) fn pass(&self, time: Duration) {
        let nanos = u64::try_from(time.as_nanos()).expect("a short time");
        self.0.passed.fetch_add(nanos, Ordering::SeqCst);
    }

    /// The same, seen by the owner: it looked at the lease of this thread, which is between calls,
    /// before the time passes and looks again after it.
    pub(crate) fn pass_seen(&self, time: Duration) {
        self.owner_looks();
        self.pass(time);
        self.owner_looks();
    }

    /// Waits until the owner began and ended a look. Whatever it does instead has to read the clock
    /// too.
    fn owner_looks(&self) {
        let before = self.0.reads.load(Ordering::SeqCst);
        while self.0.reads.load(Ordering::SeqCst) < before + TWO_LOOKS {
            std::thread::yield_now();
        }
    }
}
