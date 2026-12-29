//! Work on many files at once, on a few threads that end with it.

use std::sync::atomic::{AtomicUsize, Ordering};

/// Runs `work` for every item, on the calling thread and up to `threads - 1` more, in no fixed
/// order. Returns once all are done. A thread that cannot start leaves its share to the others.
pub(crate) fn spread<T: Sync>(items: &[T], threads: usize, work: impl Fn(&T) + Sync) {
    let next = AtomicUsize::new(0);
    let run = || {
        while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
            work(item);
        }
    };
    let more = threads.min(items.len()).saturating_sub(1);
    if more == 0 {
        return run();
    }
    std::thread::scope(|scope| {
        for index in 1..=more {
            let name = format!("Storage save #{index}");
            if let Err(e) = soulshale_platform::thread::named(name).spawn_scoped(scope, run) {
                log::debug!("Cannot start a thread to save with: {e}");
                break;
            }
        }
        run();
    });
}
