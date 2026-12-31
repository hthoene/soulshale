//! Leases: how long a lent world stays with its caller between calls, and how a lend ends.
//!
//! **Steady callers** ([`as_steady`]) are event handlers on a thread that holds no world. Between
//! ticks or with the worlds lent, what such a handler read stayed true until it wrote. Here the
//! world could tick in between, and a slot that was read, changed and set again would double or
//! lose an item. So a steady caller asks for the whole world also for a read (a view would have to
//! go back before the write, and an open world goes back after each call), and keeps it while it
//! goes on calling: others who wait do not end its lease, a pause of [`STEADY_LEASE`] or its turn
//! ([`STEADY_TURN`]) does. A handler that waits for something else holds the world up no longer than
//! that pause.
//!
//! **Looks** ([`as_look`]) are the reads of items by any other thread without a world (a task of a
//! plugin beside the ticks, a thread of its own): what they find may be written back changed. They
//! keep the world through the same pause, but no longer than a turn of any caller, and give up the
//! wait for the whole world sooner: such threads may read again and again, and plugin code on a
//! world's thread waits for them more often.
//!
//! **The end of a turn** comes at any call for a caller that read no items. For one that did, a write
//! of what it read may be next, so its lease ends where none is: before it reads items again
//! ([`gives_back`]). Has it written items already, only a read right after a write counts, since
//! several reads may come before their writes (a swap). A caller that reaches no such point within
//! [`MORE_TURNS`] after it was told loses the world wherever it is.
//!
//! [`gives_back`]: Request::gives_back

use super::{
    Arc, Duration, Frame, IDLE, IN_CALL, Ordering, REVOKED, Request, Served, lease_state,
    lease_word, local, now, registered, with_flag, withdraws,
};
use crate::bell::{self, Check, Hop, Target};
use crate::{IDLE_LEASE, Wait};

/// How long the world of a steady caller may sit idle: longer than a plugin takes to look at a
/// stack it read, also in code that runs for the first time.
const STEADY_LEASE: Duration = Duration::from_micros(200);

/// The turn of a steady caller: longer than a search through a whole inventory slot by slot takes.
const STEADY_TURN: Duration = Duration::from_millis(10);

/// How many turns more a caller has that may still write items it read.
const MORE_TURNS: u32 = 2;

/// [`Request::recalled`]: the world goes back when the call on it ends.
const AT_ONCE: u64 = u64::MAX;

/// [`Request::items`]: the caller read none under the lease.
const NONE_READ: u8 = 0;
/// It read some and wrote nothing since the lease began.
const READ: u8 = 1;
/// It wrote after it read some.
const WROTE: u8 = 2;
/// It wrote, and read some again.
const READ_AGAIN: u8 = 3;

/// How long the same plugin code may keep the world from a steady caller that waits for the whole
/// one: it may wait for the caller, which nobody sees. After that the caller takes a view, or the
/// world for one call where the plugin code has it open.
const WHOLE_FIRST: Duration = Duration::from_millis(50);

/// The same for whatever else keeps the world: longer than any phase of a tick, where the world is
/// not whole.
const WHOLE_AT_MOST: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 1000 });

/// [`WHOLE_FIRST`] and [`WHOLE_AT_MOST`] of a look ([`as_look`]).
const LOOK_FIRST: Duration = Duration::from_millis(2);
const LOOK_AT_MOST: Duration = Duration::from_millis(50);

/// [`Request::rests_as`] of a look: no thread has this rank.
const LOOKS: u64 = u64::MAX;

/// How the caller of a [`Request`] keeps the world between its calls, the longest last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Keeps {
    /// As any caller: for [`IDLE_LEASE`], while nobody else waits.
    Short,
    /// For [`STEADY_LEASE`], a turn of any caller at most ([`as_look`]).
    Look,
    /// For [`STEADY_LEASE`], [`STEADY_TURN`] at most ([`as_steady`]).
    Steady,
}

impl Keeps {
    /// As the calls of this thread do now.
    pub(super) fn now() -> Keeps {
        local(|l| match (l.steady.get(), l.looks.get()) {
            (Steady::No, _) => Keeps::Short,
            (_, true) => Keeps::Look,
            (_, false) => Keeps::Steady,
        })
        .unwrap_or(Keeps::Short)
    }
}

/// Whether a thread is a steady caller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Steady {
    #[default]
    No,
    /// It asks for the whole world.
    Whole,
    /// It did not get that in time: it takes what does for each call, until the world is lent to
    /// it again.
    Any,
}

impl Steady {
    /// Whether this thread asks for the whole world, whatever its call needs.
    pub(super) fn whole_first() -> bool {
        local(|l| l.steady.get()) == Some(Steady::Whole)
    }

    /// How long this thread, which asks for the whole world first, waits for it: while the same
    /// plugin code keeps it, and at most.
    pub(super) fn patience() -> [Duration; 2] {
        if local(|l| l.looks.get()) == Some(true) {
            [LOOK_FIRST, LOOK_AT_MOST]
        } else {
            [WHOLE_FIRST, WHOLE_AT_MOST]
        }
    }

    pub(super) fn take_any() {
        local(|l| l.steady.set(Steady::Any));
    }

    /// The world was lent to this thread, so who has it does not wait for the thread: it may wait
    /// for the whole one again.
    pub(super) fn whole_again() {
        local(|l| {
            if l.steady.get() == Steady::Any {
                l.steady.set(Steady::Whole);
            }
        });
    }
}

/// Runs `f`, an event handler on a thread that holds no world, as a steady caller (module docs of
/// `lease`), and hands its leases back.
pub fn as_steady<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Steady>);
    impl Drop for Restore {
        fn drop(&mut self) {
            local(|l| l.steady.set(self.0.unwrap_or_default()));
            end_leases();
        }
    }
    let _restore = Restore(local(|l| l.steady.replace(Steady::Whole)));
    f()
}

/// Runs `f`, a read of items: on a thread without a world the thread keeps the world for a moment
/// after it, for the write that may follow (module docs of `lease`).
pub fn as_look<R>(f: impl FnOnce() -> R) -> R {
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            local(|l| {
                // The next look need not wait in vain again.
                l.look_any.set(l.steady.replace(Steady::No) == Steady::Any);
                l.looks.set(false);
            });
        }
    }
    let looks = local(|l| {
        let looks = l.steady.get() == Steady::No
            && !(l.has_worlds() || l.generator.get() || l.part.get() || l.job.get() != 0);
        if looks {
            let any = l.look_any.get();
            l.steady.set(if any { Steady::Any } else { Steady::Whole });
            l.looks.set(true);
        }
        looks
    });
    // Made only then: dropped at once, it would end the steadiness of a handler that looks.
    let _restore = if looks == Some(true) {
        Some(Restore)
    } else {
        None
    };
    with_flag(|l| &l.reads_items, f)
}

/// Notes that this thread wrote into a world it was lent: what it reads next is a new look
/// (module docs of `lease`).
pub fn wrote() {
    local(|l| {
        for lease in l.leases.borrow().iter() {
            if lease.items.load(Ordering::Relaxed) != NONE_READ {
                lease.items.store(WROTE, Ordering::Relaxed);
            }
        }
    });
}

/// Whether this thread's call reads items ([`as_look`]).
pub(super) fn reads_items() -> bool {
    local(|l| l.reads_items.get()) == Some(true)
}

impl Request {
    /// Whether the caller keeps the world through a pause, also while others wait.
    pub(super) fn is_steady(&self) -> bool {
        self.keeps != Keeps::Short
    }

    /// Whom the rests of a tick count it for: all looks as one caller. Each lets the world wait
    /// through its pause, and many threads may look again and again.
    pub(super) fn rests_as(&self) -> u64 {
        if self.keeps == Keeps::Look {
            LOOKS
        } else {
            self.caller.rank
        }
    }

    /// Notes, for the lender, that the world was lent for `lent` so far: from its turn on the caller
    /// has to give it back.
    pub(super) fn recall(&self, lent: Duration) {
        let turn = if self.keeps == Keeps::Steady {
            STEADY_TURN
        } else {
            super::turn::TURN
        };
        let grace = u64::try_from((turn * MORE_TURNS).as_nanos()).unwrap_or(AT_ONCE);
        let recalled = match self.recalled.load(Ordering::Relaxed) {
            0 if lent < turn => return,
            0 if self.is_steady() => self.core.clock().max(1),
            0 => AT_ONCE,
            AT_ONCE => return,
            // Counted from here, not from the lend: a caller put aside in a call learns it first.
            told if self.core.clock().saturating_sub(told) >= grace => AT_ONCE,
            _ => return,
        };
        self.recalled.store(recalled, Ordering::Relaxed);
    }

    /// Whether the lease ends as soon as the caller is in no call.
    pub(super) fn is_recalled(&self) -> bool {
        match self.recalled.load(Ordering::Relaxed) {
            0 => false,
            AT_ONCE => true,
            _ => self.items.load(Ordering::Relaxed) == NONE_READ,
        }
    }

    /// Whether the caller gives the world back before its next call, a read of items: its turn is
    /// over, and it wrote what it read before, or never writes.
    pub(super) fn gives_back(&self) -> bool {
        self.recalled.load(Ordering::Relaxed) != 0
            && self.between_calls()
            && self.items.load(Ordering::Relaxed) != READ_AGAIN
    }

    /// Notes that the caller's call reads items.
    pub(super) fn read_items(&self) {
        let items = match self.items.load(Ordering::Relaxed) {
            NONE_READ | READ => READ,
            _ => READ_AGAIN,
        };
        self.items.store(items, Ordering::Relaxed);
    }

    /// For how much longer the lender (this thread) leaves the world to its caller, which is
    /// between calls: the lease is `word`, and lasts for `lent` so far. `None`: it takes the world
    /// back.
    pub(super) fn stays(&self, word: u64, lent: Duration) -> Option<Duration> {
        self.recall(lent);
        if self.is_recalled() {
            return None;
        }
        let limit = if self.is_steady() {
            STEADY_LEASE
        } else if self.core.pending.load(Ordering::Relaxed) {
            return None;
        } else {
            IDLE_LEASE
        };
        let (epoch, clock) = (word >> 2, self.core.clock());
        if self.idle[0].swap(epoch, Ordering::Relaxed) != epoch {
            self.idle[1].store(clock, Ordering::Relaxed);
        }
        let since = self.idle[1].load(Ordering::Relaxed);
        let idle = Duration::from_nanos(clock.saturating_sub(since));
        (idle < limit).then(|| limit.saturating_sub(idle))
    }
}

/// Hands back every lease of this thread that is between calls: its callback ended, so the
/// owners need not wait for the idle timeout ([`IDLE_LEASE`]).
pub fn end_leases() {
    let leases = local(|l| std::mem::take(&mut *l.leases.borrow_mut())).unwrap_or_default();
    let mut kept = Vec::new();
    for lease in leases {
        lease.finish();
        if lease_state(lease.lease.load(Ordering::Relaxed)) == IN_CALL {
            kept.push(lease);
        }
    }
    if !kept.is_empty() {
        local(|l| l.leases.borrow_mut().extend(kept));
    }
}

/// Ends the lends of this thread that are over or that their own waits would end now
/// ([`lend_to`]): a call handed to this thread runs inside such a wait, which looks again only
/// after that call, while the call may wait for a thread that waits for the lent world. The
/// frames are free then. [`Served::Answered`] when it ended any.
pub(crate) fn end_lends() -> Served {
    let me = bell::bell();
    let mut ended = Served::Nothing;
    let holds = local(|l| l.holds.borrow().clone()).unwrap_or_default();
    for frame in holds.into_iter().map(registered) {
        let Some(request) = frame.lent.borrow().clone() else {
            continue;
        };
        let word = request.lease.load(Ordering::Acquire);
        let revoke = match lease_state(word) {
            IN_CALL => continue,
            IDLE if word >> 2 == 0 => {
                let withdraws = withdraws(&me, &request);
                if withdraws.is_none() && ended == Served::Nothing {
                    ended = Served::Unsure;
                }
                withdraws == Some(true)
            }
            IDLE if request.is_steady() => {
                let stays = request.stays(word, Duration::ZERO).is_some();
                if stays && ended == Served::Nothing {
                    ended = Served::Unsure;
                }
                !stays
            }
            IDLE => frame.core.pending.load(Ordering::Relaxed),
            _ => false,
        };
        if end_lend(frame, &request, word, revoke) {
            ended = Served::Answered;
        }
    }
    ended
}

/// Ends the lend of `frame` to `request`, whose lease was `word` and not in a call, when it is
/// over or, with `revoke`, idle still; whether the frame is free now.
fn end_lend(frame: &Frame, request: &Request, word: u64, revoke: bool) -> bool {
    let over = lease_state(word) != IDLE
        || revoke
            && request
                .lease
                .compare_exchange(
                    word,
                    lease_word(word >> 2, REVOKED),
                    Ordering::Acquire,
                    Ordering::Relaxed,
                )
                .is_ok();
    if over {
        frame.lent.borrow_mut().take();
        frame.busy.set(false);
    }
    over
}

/// Takes the world of `frame` back for a call of this thread on it, which runs inside the wait of
/// the lend (a call handed to this thread); whether the frame is free now. Not from a caller that
/// uses the world: that call may itself wait for the end of the one handed over. A steady caller
/// keeps the world through its pause here too: what it read stays so until it writes.
pub(super) fn take_back(frame: &Frame) -> bool {
    let Some(request) = frame.lent.borrow().clone() else {
        return false;
    };
    if !request.is_steady() {
        let word = request.lease.load(Ordering::Acquire);
        return lease_state(word) != IN_CALL && end_lend(frame, &request, word, true);
    }
    let me = bell::bell();
    let started = now();
    bell::wait_for(
        Wait::Lent,
        Some(Target::Lent(Arc::clone(&request))),
        None,
        || {
            let word = request.lease.load(Ordering::Acquire);
            let lent = now().duration_since(started);
            if lease_state(word) == IN_CALL {
                request.recall(lent);
                // Its call may go on only after this one: refused.
                return match bell::way_to(&request.caller, me.rank) {
                    Some(way) if way.last == Hop::Thread => Check::Done(false),
                    _ => Check::Sleep(bell::LOOK_AGAIN),
                };
            }
            // An offer it did not take yet goes back at once.
            if lease_state(word) == IDLE
                && word >> 2 != 0
                && let Some(left) = request.stays(word, lent)
            {
                return Check::Sleep(left);
            }
            if end_lend(frame, &request, word, true) {
                Check::Done(true)
            } else {
                Check::Sleep(Duration::ZERO)
            }
        },
    )
}
