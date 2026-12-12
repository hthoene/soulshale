//! The guard against a scenario that never finishes in Soulshale: a run that hangs (a loop
//! without end, a tick that takes hours) ends the whole fuzz run loudly with exit code 3, like
//! a side that does not run, instead of waiting forever.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

/// The longest a scenario's Soulshale runs (all profiles, shrinking excluded) may take; the
/// scenarios run a few hundred ticks at most, in seconds.
pub(crate) const SCENARIO_LIMIT: Duration = Duration::from_secs(900);

/// Watches one scenario while it lives; dropping it ends the watch.
pub(crate) struct Watch {
    _done: Sender<()>,
}

/// Starts watching scenario `name` for `limit`.
pub(crate) fn watch(name: &str, limit: Duration) -> Watch {
    let (done, finished) = mpsc::channel::<()>();
    let watched = name.to_owned();
    let spawned = std::thread::Builder::new()
        .name("parity-fuzz watch".to_owned())
        .spawn(move || {
            if finished.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                eprintln!(
                    "FAILED: {watched} did not finish in Soulshale within {} s: the run hangs",
                    limit.as_secs()
                );
                std::process::exit(3);
            }
        });
    if let Err(e) = spawned {
        eprintln!("parity-fuzz: cannot watch {name}: {e}");
    }
    Watch { _done: done }
}
