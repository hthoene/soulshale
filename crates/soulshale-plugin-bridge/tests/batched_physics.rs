//! Batches of `BLOCK_PHYSICS` through the SDK: each handler gets the entries as single events. The
//! SDK connects one plugin per process, so each plugin linked into a test has a test binary of its
//! own.

#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "a test: a failed step fails it"
)]

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError};

use soulshale_plugin::Concurrent;
use soulshale_plugin::abi::events::PhysicsEntry;
use soulshale_plugin::prelude::*;
use soulshale_plugin_host::{NoWorlds, PluginHost};

/// The state of the changed block, and of the blocks that react.
const SOURCE: u32 = 7;
const STATE: u32 = 9;

/// What the handlers do at the block with this x.
const CANCELS: i32 = 1;
const PANICS: i32 = 2;
const WRITES: i32 = 3;

/// The handler, the x of the block, the state of the source and whether it was cancelled.
type Heard = (&'static str, i32, u32, bool);

static HEARD: Mutex<Vec<Heard>> = Mutex::new(Vec::new());
/// What the host counts writes to the world in, and what tells it of the last entry.
static CHANGED: AtomicU32 = AtomicU32::new(0);
static OWN: AtomicU32 = AtomicU32::new(0);

fn hear(handler: &'static str, e: &event::PhysicsEvent<'_>) {
    assert_eq!(e.state(), STATE);
    let heard = (handler, e.pos().x, e.source_state(), e.is_cancelled());
    let mut all = HEARD.lock().unwrap_or_else(PoisonError::into_inner);
    all.push(heard);
}

struct Rules;

impl ConcurrentPlugin for Rules {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        let first = load.on::<event::BlockPhysics>().batched();
        first.handle(|_, _, e| {
            hear("first", e);
            match e.pos().x {
                CANCELS => e.cancel(),
                PANICS => panic!("at this block only"),
                WRITES => CHANGED.store(1, Ordering::Relaxed),
                _ => {}
            }
            Ok(())
        })?;
        let skips = load.on::<event::BlockPhysics>().priority(Priority::HIGH);
        skips.ignore_cancelled().batched().handle(|_, _, e| {
            hear("skips", e);
            Ok(())
        })?;
        let watches = load.on::<event::BlockPhysics>().priority(Priority::MONITOR);
        watches.batched().handle(|_, _, e| {
            hear("watches", e);
            e.set_cancelled(!e.is_cancelled());
            Ok(())
        })?;
        Ok(Rules)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Rules>>()
}

/// Fires a batch about blocks with these x: how many entries were fired, which are cancelled, and
/// what the handlers heard.
fn fire(host: &PluginHost, blocks: &[i32], own: bool) -> (usize, Vec<bool>, Vec<Heard>) {
    let mut entries: Vec<PhysicsEntry> = blocks
        .iter()
        .map(|&x| PhysicsEntry {
            pos: BlockPos { x, y: 0, z: 0 },
            state: STATE,
            source: BlockPos { x: 0, y: 1, z: 0 },
            cancelled: 0,
        })
        .collect();
    CHANGED.store(0, Ordering::Relaxed);
    OWN.store(0, Ordering::Relaxed);
    let taker = host.physics_batch_taker().expect("every handler does");
    assert!(taker.stops() && taker.takes_own());
    let marks = (&CHANGED, own.then_some(&OWN));
    let fired = host.physics_batch(&taker, None, (0, SOURCE), marks, &mut entries);
    let cancelled = entries.iter().map(|e| e.cancelled != 0).collect();
    let heard = std::mem::take(&mut *HEARD.lock().expect("heard"));
    (fired, cancelled, heard)
}

#[test]
fn a_batch_reaches_the_handlers_as_single_events() {
    let host = PluginHost::empty();
    let manifest = "id = \"rules\"\nname = \"rules\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"rules\"\nthreading = \"concurrent\"\n";
    host.load_linked(manifest, entry).expect("it loads");
    host.enable_all(&mut NoWorlds);

    // A cancelled entry is skipped by who asked for that, and a monitor changes none.
    let (fired, cancelled, heard) = fire(&host, &[0, CANCELS], false);
    assert_eq!((fired, cancelled), (2, vec![false, true]));
    let expected = [
        ("first", 0, SOURCE, false),
        ("first", CANCELS, SOURCE, false),
        ("skips", 0, SOURCE, false),
        ("watches", 0, SOURCE, false),
        ("watches", CANCELS, SOURCE, true),
    ];
    assert_eq!(heard, expected);

    // A panic cancels the event it was about, the ones after it still come.
    let (fired, cancelled, heard) = fire(&host, &[PANICS, 0], false);
    assert_eq!((fired, cancelled), (2, vec![true, false]));
    assert_eq!(heard.iter().filter(|h| h.0 == "first").count(), 2);

    // After a write the rest waits, for the handlers after it as well.
    let (fired, cancelled, heard) = fire(&host, &[0, WRITES, CANCELS], false);
    assert_eq!((fired, cancelled), (2, vec![false; 3]));
    assert!(heard.iter().all(|h| h.1 != CANCELS) && heard.len() == 6);

    // The event of the changed block itself: the host hears of it before its handlers run.
    let (fired, _, heard) = fire(&host, &[0, 4], true);
    assert_eq!((fired, OWN.load(Ordering::Relaxed)), (2, 1));
    assert!(heard.contains(&("first", 0, SOURCE, false)));
    assert!(heard.contains(&("first", 4, STATE, false)));
}
