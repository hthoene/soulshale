//! The leases of steady callers and looks: what keeps the world with them, and what ends that.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{Log, PAUSE, spawn};
use crate::sync::{Duration, now};
use crate::test_clock::{Clock, Passing};
use crate::{Slot, as_look, as_steady, end_leases};

/// What a steady caller read is still so when it writes: it asks for the whole world at once, and
/// neither a pause nor a request that waits ends its lease in between.
#[test]
#[cfg_attr(miri, ignore = "too many looks for the interpreter")]
fn a_steady_caller_keeps_the_world_between_its_calls() {
    keeps_the_world(|slot, look, think| {
        as_steady(|| {
            let read = slot.call(false, look).expect("lent");
            think();
            (read, slot.call(true, look).expect("lent"))
        })
    });
}

/// So does a thread that looks at items, also when it has the world for another call already.
#[test]
#[cfg_attr(miri, ignore = "too many looks for the interpreter")]
fn a_look_keeps_the_world_for_the_write_after_it() {
    keeps_the_world(|slot, look, think| {
        slot.call(false, look).expect("lent");
        let read = as_look(|| slot.call(false, look)).expect("lent");
        think();
        let now = slot.call(true, look).expect("lent");
        end_leases();
        (read, now)
    });
}

/// A caller that reads items and writes them back again and again loses the world at the end of its
/// turns only before it reads anew, never between two reads and their writes.
#[test]
#[cfg_attr(miri, ignore = "too many looks for the interpreter")]
fn a_turn_ends_before_items_are_read_not_before_they_are_written() {
    /// Swaps two items until the world was lent anew often enough; the first swap that found it
    /// changed.
    fn swaps(slot: &Slot<Log>, clock: &Passing) -> Option<[usize; 4]> {
        let (mut turns, mut last) = (0, 0);
        while turns < 10 {
            let look = || as_look(|| slot.call(false, |w, _| w.len())).expect("lent");
            let first = look();
            turns += usize::from(first != last);
            clock.pass_seen(PAUSE);
            let second = look();
            clock.pass_seen(PAUSE);
            let mut found = [first, second, 0, 0];
            for write in &mut found[2..] {
                *write = slot.call(true, |w, _| w.len()).expect("lent");
                crate::wrote();
            }
            if found != [first; 4] {
                return Some(found);
            }
            last = first;
        }
        None
    }
    for steady in [false, true] {
        let clock = Clock::stopped();
        let slot = Arc::new(Slot::<Log>::new("a"));
        let caller = {
            let slot = Arc::clone(&slot);
            spawn(clock.share(move |clock| {
                let changed = if steady {
                    as_steady(|| swaps(&slot, clock))
                } else {
                    swaps(&slot, clock)
                };
                end_leases();
                changed
            }))
        };
        let mut world = Vec::new();
        while !caller.is_finished() {
            slot.serve(&mut world, true);
            world.push("a step");
            now();
        }
        let changed = caller.join().expect("caller");
        assert_eq!(changed, None, "steady: {steady}");
    }
}

/// A caller that read an item and then never comes to a point where its turn can end loses the
/// world all the same.
#[test]
#[cfg_attr(miri, ignore = "too many looks for the interpreter")]
fn a_caller_that_never_reads_items_again_gives_the_world_back() {
    let clock = Clock::stopped();
    let slot = Arc::new(Slot::<Log>::new("a"));
    let stop = Arc::new(AtomicBool::new(false));
    let caller = {
        let (slot, stop) = (Arc::clone(&slot), Arc::clone(&stop));
        spawn(clock.share(move |clock| {
            as_look(|| slot.call(false, |_, _| ())).expect("lent");
            for _ in 0..100 {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                clock.pass_seen(Duration::from_micros(100));
                slot.call(false, |_, _| ()).expect("lent");
            }
            end_leases();
        }))
    };
    let mut world = Vec::new();
    while !slot.pending() {
        std::thread::yield_now();
    }
    let start = now();
    slot.serve(&mut world, true);
    let lent = now().duration_since(start);
    stop.store(true, Ordering::Release);
    while !caller.is_finished() {
        slot.serve(&mut world, true);
        now();
    }
    caller.join().expect("caller");
    // Its turn and two more, and what passed until the owner looked.
    let turns = Duration::from_millis(3)..Duration::from_millis(4);
    assert!(turns.contains(&lent), "{lent:?}");
}

/// What a call finds: how much was done to the world, and whether it is whole.
type Look = fn(&mut Vec<&'static str>, bool) -> Found;
type Found = (usize, bool);

/// A read, the pause it is given and a write; what both found.
type Calls = fn(&Slot<Log>, Look, &dyn Fn()) -> (Found, Found);

/// Runs `calls` again and again, while the owner ticks
/// and another thread calls: nothing comes in between.
fn keeps_the_world(calls: Calls) {
    let clock = Clock::stopped();
    let slot = Arc::new(Slot::<Log>::new("a"));
    let done = Arc::new(AtomicBool::new(false));
    let caller = {
        let (slot, done) = (Arc::clone(&slot), Arc::clone(&done));
        spawn(clock.share(move |clock| {
            let think = || clock.pass_seen(PAUSE);
            let changed = (0..100)
                .map(|_| calls(&slot, |w, whole| (w.len(), whole), &think))
                .find(|(read, now)| !read.1 || read != now);
            done.store(true, Ordering::Release);
            changed
        }))
    };
    let other = {
        let (slot, done) = (Arc::clone(&slot), Arc::clone(&done));
        spawn(clock.share(move |clock| {
            while !done.load(Ordering::Acquire) {
                slot.call(false, |w, _| {
                    w.push("other");
                    // The owner's turn ends, so the caller gets the whole world.
                    clock.pass(Duration::from_micros(50));
                })
                .expect("lent");
                end_leases();
            }
        }))
    };
    let mut world = Vec::new();
    while !(caller.is_finished() && other.is_finished()) {
        slot.serve(&mut world, false);
        world.push("a step");
        slot.serve(&mut world, true);
        world.push("a step");
        now();
    }
    other.join().expect("other");
    let changed = caller.join().expect("caller");
    assert_eq!(changed, None, "changed in between");
}

/// The one who has the world never has it whole again (it waits for the caller, unseen): the
/// caller takes a view after a while.
#[test]
fn a_steady_caller_takes_a_view_when_there_is_no_more() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let caller = {
        let slot = Arc::clone(&slot);
        spawn(move || as_steady(|| slot.call(false, |_, whole| whole)))
    };
    let mut world = Vec::new();
    while !caller.is_finished() {
        slot.serve(&mut world, false);
        std::thread::yield_now();
    }
    assert_eq!(caller.join().expect("caller"), Ok(false));
}

/// A long phase costs a steady caller only the call that met it: the next one asks for the whole
/// world again.
#[test]
fn a_steady_caller_asks_for_the_whole_world_again_after_a_view() {
    let slot = Arc::new(Slot::<Log>::new("a"));
    let viewed = Arc::new(AtomicBool::new(false));
    let caller = {
        let (slot, viewed) = (Arc::clone(&slot), Arc::clone(&viewed));
        spawn(move || {
            as_steady(|| {
                let read = slot.call(false, |_, whole| whole);
                viewed.store(true, Ordering::Release);
                [read, slot.call(false, |_, whole| whole)]
            })
        })
    };
    let mut world = Vec::new();
    while !viewed.load(Ordering::Acquire) {
        slot.serve(&mut world, false);
        std::thread::yield_now();
    }
    while !caller.is_finished() {
        slot.serve(&mut world, true);
        slot.serve(&mut world, false);
    }
    let whole = caller.join().expect("caller");
    assert_eq!(whole, [Ok(false), Ok(true)]);
}
