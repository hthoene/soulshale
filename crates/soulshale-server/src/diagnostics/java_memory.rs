//! What the JVM of the Open Bukkit Layer holds, for `/soulshale memory` and the memory report:
//! the answer of the layer's function `usage` (API `openbukkit:memory`, sizes in bytes). Asked
//! only when a report is made, and never by a thread that owns a world: a garbage collection
//! keeps the answer back.

use std::sync::{Arc, Mutex, PoisonError, mpsc};

use serde::{Deserialize, Serialize};
use soulshale_platform::thread;
use soulshale_platform::time::Duration;

use crate::global::Global;

const API: &str = "openbukkit:memory";
const FUNCTION: &str = "usage";
/// How long a report waits for Java; after that it is made without its figures.
const LIMIT: Duration = Duration::from_secs(3);

/// The JVM's figures; `None` what it did not tell.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct JavaMemory {
    /// The heap in use, garbage that was not collected yet included.
    pub(crate) heap_used: Option<u64>,
    /// The heap the JVM took from the system so far.
    pub(crate) heap_reserved: Option<u64>,
    /// How much of `heap_reserved` is in memory.
    pub(crate) heap_resident: Option<u64>,
    /// The most the heap may grow to.
    pub(crate) heap_limit: Option<u64>,
    /// The key in `[jvm]` of the layer's configuration that limits the heap.
    pub(crate) heap_setting: Option<String>,
    /// The loaded classes.
    pub(crate) classes: Option<u64>,
    /// The compiled code.
    pub(crate) code: Option<u64>,
    /// Direct buffers: Java's memory outside the heap, from the C library.
    pub(crate) direct: Option<u64>,
    /// The JVM's threads.
    pub(crate) threads: Option<u64>,
    /// The garbage collector's name.
    pub(crate) collector: Option<String>,
}

impl JavaMemory {
    /// The parts that are known together; `None` without the heap, the largest one.
    pub(crate) fn total(&self) -> Option<u64> {
        let heap = self.heap_resident.or(self.heap_reserved)?;
        let rest = [self.classes, self.code, self.direct];
        Some(heap + rest.into_iter().flatten().sum::<u64>())
    }
}

/// Whether a running layer tells its memory (older layers do not).
pub(crate) fn offered(global: &Global) -> bool {
    global.plugin.plugins.offers(API, FUNCTION)
}

/// Runs `then` with the JVM's figures on a thread of its own, or at once on this one without a
/// layer that tells them.
pub(crate) fn with(global: &Arc<Global>, then: impl FnOnce(Option<JavaMemory>) + Send + 'static) {
    if !offered(global) {
        then(None);
        return;
    }
    let then = Arc::new(Mutex::new(Some(then)));
    let (global, later) = (Arc::clone(global), Arc::clone(&then));
    let spawned = thread::named("Memory report".to_owned()).spawn(move || {
        run(&later, ask(&global));
    });
    if let Err(e) = spawned {
        log::debug!("Memory report without Java: {e}");
        run(&then, None);
    }
}

/// Runs what is still to run.
fn run<F: FnOnce(Option<JavaMemory>)>(then: &Mutex<Option<F>>, java: Option<JavaMemory>) {
    let then = then.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(then) = then {
        then(java);
    }
}

/// Asks the layer, for at most [`LIMIT`].
fn ask(global: &Arc<Global>) -> Option<JavaMemory> {
    let (answer, answered) = mpsc::channel();
    let global = Arc::clone(global);
    thread::named("Java memory".to_owned())
        .spawn(move || {
            // Nobody waits any more after the limit.
            let _ = answer.send(global.plugin.plugins.ask(API, FUNCTION));
        })
        .ok()?;
    let json = match answered.recv_timeout(LIMIT) {
        Ok(Ok(json)) => json,
        Ok(Err(e)) => {
            log::debug!("Java's memory is not known: {e}");
            return None;
        }
        Err(_) => {
            log::debug!("Java did not tell its memory within {LIMIT:?}");
            return None;
        }
    };
    serde_json::from_slice(&json)
        .inspect_err(|e| log::debug!("Java's memory is not known: {e}"))
        .ok()
}
