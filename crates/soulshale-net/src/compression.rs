//! `network.compression-level = "auto"`: the level of a connection's large shared packets
//! (chunk packets). While the link is the bottleneck (the writer waits for the socket), bytes
//! cost more than CPU time: such packets get a slower, smaller level, the slowest that still
//! compresses several times as fast as the link carries the data, so compression never holds
//! the link up. Measured per connection: the rate the link drains while the writer waits, and
//! the writer's own compression speed. Busy network threads look like a slow link too (the writer
//! runs late after its wait), and slower levels would keep them busy: these run on at most half
//! of the threads at once ([`Threads`]), and only for packets no connection compressed yet. While
//! every network thread compresses already, a packet only one connection waits for gets the
//! faster [`BUSY`] level: a player in fast flight is served sooner, and packets that many
//! players share keep their smaller level.

use soulshale_platform::time::{Duration, Instant};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Shared packets from this size on (chunk packets) can get a slower level.
pub(crate) const MIN_BYTES: usize = 4096;
/// How long after its last wait for the socket a connection counts as link-bound.
const LINK_BOUND_FOR: Duration = Duration::from_secs(2);
/// Waits shorter than this tell nothing about the link's rate.
const MIN_WAIT: Duration = Duration::from_millis(5);
/// The slower levels with their speed relative to level 4 (libdeflate on chunk packets:
/// about 10 %, 5 % and 4 % fewer bytes than level 4), slowest first.
const LEVELS: [(i32, f64); 3] = [(10, 0.057), (9, 0.19), (6, 0.71)];
/// A level's speed relative to level 4 (measured on chunk packets; between them estimated).
fn speed_vs_4(level: i32) -> f64 {
    match level {
        ..=1 => 1.4,
        2..=3 => 1.15,
        4 => 1.0,
        5..=6 => 0.71,
        7..=8 => 0.4,
        9 => 0.19,
        _ => 0.057,
    }
}
/// A slower level is used when it compresses at least this many times as fast as the link
/// carries the data: compression takes at most a quarter of the link's time.
const HEADROOM: f64 = 4.0;
/// The level of a packet for one connection while every network thread compresses.
const BUSY: i32 = 4;
/// Weight of a new sample in the moving averages.
const NEW: f64 = 0.3;

/// The measurements of one connection.
#[derive(Debug)]
pub(crate) struct AutoLevel {
    /// The level of everything else.
    base: i32,
    /// Compressed bytes per second the link drained while the writer waited, 0 = unknown.
    link_rate: f64,
    /// Uncompressed bytes per compressed byte of large frames.
    ratio: f64,
    /// Uncompressed bytes per second level 4 compresses (derived from any level), 0 = unknown.
    speed_4: f64,
    /// The writer's last wait for the socket.
    waited: Option<Instant>,
    /// Shared by every connection.
    threads: Arc<Threads>,
}

/// The compression of a TCP writer: the base level and, when `auto` adapts it, the
/// network's [`Threads`].
#[derive(Clone, Debug)]
pub(crate) struct Levels {
    pub(crate) base: i32,
    pub(crate) auto: Option<Arc<Threads>>,
}

/// What the network threads compress at the moment.
#[derive(Debug)]
pub(crate) struct Threads {
    /// One permit per packet that may be compressed at a slower level at the same time: the
    /// other network threads stay free for everything else, also when many players join at once.
    slow: Arc<Semaphore>,
    /// Large shared packets being compressed now.
    compressing: AtomicUsize,
    count: usize,
}

impl Threads {
    pub(crate) fn new(count: usize) -> Arc<Self> {
        Arc::new(Self {
            slow: Arc::new(Semaphore::new((count / 2).max(1))),
            compressing: AtomicUsize::new(0),
            count,
        })
    }

    /// Counts a large packet as being compressed until the guard drops.
    pub(crate) fn compress(self: &Arc<Self>) -> Compressing {
        // Only a hint for the level: no other memory depends on the counter.
        let others = self.compressing.fetch_add(1, Ordering::Relaxed);
        Compressing {
            // A single thread is always the only one: it tells nothing.
            busy: self.count > 1 && others.saturating_add(1) >= self.count,
            threads: Arc::clone(self),
        }
    }
}

/// A large packet being compressed ([`Threads::compress`]).
#[derive(Debug)]
pub(crate) struct Compressing {
    threads: Arc<Threads>,
    /// Every network thread compressed when it began.
    busy: bool,
}

impl Drop for Compressing {
    fn drop(&mut self) {
        self.threads.compressing.fetch_sub(1, Ordering::Relaxed);
    }
}

/// A byte count as a float (saturating; only for rates).
fn float(n: usize) -> f64 {
    u32::try_from(n).map_or(f64::from(u32::MAX), f64::from)
}

fn average(old: f64, sample: f64) -> f64 {
    if old == 0.0 {
        sample
    } else {
        old * (1.0 - NEW) + sample * NEW
    }
}

impl AutoLevel {
    pub(crate) fn new(base: i32, threads: Arc<Threads>) -> Self {
        Self {
            base,
            link_rate: 0.0,
            ratio: 6.0,
            speed_4: 0.0,
            waited: None,
            threads,
        }
    }

    /// [`Threads::compress`] of the network.
    pub(crate) fn compress(&self) -> Compressing {
        self.threads.compress()
    }

    /// A write that waited for the socket: `bytes` went out in `elapsed`.
    pub(crate) fn waited(&mut self, bytes: usize, elapsed: Duration) {
        self.waited = Some(soulshale_platform::time::now());
        if elapsed >= MIN_WAIT {
            self.link_rate = average(self.link_rate, float(bytes) / elapsed.as_secs_f64());
        }
    }

    /// A large frame compressed at `level`: `raw` bytes into `compressed` in `elapsed`.
    pub(crate) fn compressed(
        &mut self,
        level: i32,
        raw: usize,
        compressed: usize,
        elapsed: Duration,
    ) {
        if compressed > 0 {
            self.ratio = average(self.ratio, float(raw) / float(compressed));
        }
        let seconds = elapsed.as_secs_f64();
        if seconds > 0.0 {
            self.speed_4 = average(self.speed_4, float(raw) / seconds / speed_vs_4(level));
        }
    }

    /// The level for a large frame now: a slower one than the base only while the link is the
    /// bottleneck, the level keeps well ahead of it and a permit is free (held while compressing).
    pub(crate) fn level(&self) -> Option<(i32, OwnedSemaphorePermit)> {
        let bound = self.waited.is_some_and(|t| t.elapsed() < LINK_BOUND_FOR);
        if !bound || self.link_rate == 0.0 || self.speed_4 == 0.0 {
            return None;
        }
        let link = self.link_rate * self.ratio;
        let &(level, _) = LEVELS.iter().find(|&&(level, speed)| {
            level > self.base && self.speed_4 * speed >= HEADROOM * link
        })?;
        let permit = Arc::clone(&self.threads.slow).try_acquire_owned().ok()?;
        Some((level, permit))
    }

    /// The faster level of a large frame that gets no slower one: while every thread compresses
    /// and no other connection waits for the packet (not `shared`).
    pub(crate) fn faster(&self, compressing: &Compressing, shared: bool) -> Option<i32> {
        (compressing.busy && !shared && self.base > BUSY).then_some(BUSY)
    }

    /// The level of everything else.
    pub(crate) fn base(&self) -> i32 {
        self.base
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slower_levels_leave_network_threads_free() {
        let slow = Threads::new(2);
        let link_bound = || {
            let mut auto = AutoLevel::new(4, Arc::clone(&slow));
            auto.compressed(4, 60_000, 10_000, Duration::from_micros(100));
            auto.waited(10_000, Duration::from_millis(100));
            auto
        };
        let (first, second) = (link_bound(), link_bound());
        let held = first.level();
        assert_eq!(held.as_ref().map(|(level, _)| *level), Some(10));
        assert!(second.level().is_none());
        drop(held);
        assert!(second.level().is_some());
    }

    /// Only a packet for one connection gets the faster level, and only while every thread
    /// compresses.
    #[test]
    fn busy_threads_compress_unshared_packets_faster() {
        let threads = Threads::new(2);
        let auto = AutoLevel::new(6, Arc::clone(&threads));
        let first = auto.compress();
        assert_eq!(auto.faster(&first, false), None);
        let second = auto.compress();
        assert_eq!(auto.faster(&second, false), Some(BUSY));
        assert_eq!(auto.faster(&second, true), None);
        drop((first, second));
        assert_eq!(auto.faster(&auto.compress(), false), None);
        let single = AutoLevel::new(6, Threads::new(1));
        assert_eq!(single.faster(&single.compress(), false), None);
        let weak = AutoLevel::new(2, threads);
        let _first = weak.compress();
        assert_eq!(weak.faster(&weak.compress(), false), None);
    }
}
