//! Connections that fall behind because of plugins' packet listeners that take turns with the
//! server thread ([`Around::waited`](soulshale_protocol::tap::Around::waited)). On Paper the
//! server thread runs such listeners while it sends, so a tick takes as long as they do and no
//! more packets come than they can take. Here the network threads run them beside the ticks: when
//! they need more time than there is, the packets would pile up until the clients time out. So
//! the next tick waits for the packets that are late ([`Late`]).

use super::queue::Queue;
use super::{Flushes, Outbound};
use soulshale_platform::time::{Instant, now};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// Packets queued for longer than this, twice at most, are late.
const LATE: Duration = Duration::from_millis(100);

/// Where the connections note that they are behind, for the server's next tick.
#[derive(Debug, Default)]
pub(crate) struct Behind(Mutex<Vec<Owed>>);

/// The packets of one connection that are late.
#[derive(Debug)]
struct Owed {
    queue: Arc<Queue>,
    congested: Arc<AtomicBool>,
    /// The place in the queue up to which they reach.
    until: usize,
}

impl Owed {
    /// Whether they are written, or wait for something else than the listeners: a client that
    /// reads slowly holds up nobody else.
    fn settled(&self) -> bool {
        self.queue.reached(self.until)
            || self.queue.is_closed()
            || self.congested.load(Ordering::Relaxed)
    }
}

impl Behind {
    pub(crate) fn take(&self) -> Late {
        let mut owed = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Late(std::mem::take(&mut *owed))
    }
}

/// Packets that wait for plugins' listeners for too long ([`crate::Network::late_packets`]).
#[derive(Debug)]
pub struct Late(Vec<Owed>);

impl Late {
    /// Whether none is left.
    pub fn is_over(&mut self) -> bool {
        while self.0.last().is_some_and(Owed::settled) {
            self.0.pop();
        }
        self.0.is_empty()
    }
}

/// A connection's part: whether listeners held its packets, and a place in its queue with the
/// time it was noted.
#[derive(Debug, Default)]
pub(super) struct Mark {
    waited: AtomicBool,
    at: Mutex<Option<(usize, Instant)>>,
}

impl Flushes {
    /// Takes `waited`: a listener of the packet just written took turns with the server thread.
    pub(super) fn note_waited(&self, waited: &mut bool) {
        if std::mem::take(waited) {
            self.mark.waited.store(true, Ordering::Relaxed);
        }
    }
}

impl Outbound {
    /// Notes the connection as behind when packets from before the last mark are still queued.
    #[inline]
    pub(super) fn note_late(&self) {
        if self.flushes.mark.waited.load(Ordering::Relaxed) {
            self.mark();
        }
    }

    #[cold]
    fn mark(&self) {
        let mark = &self.flushes.mark;
        let mut at = mark.at.lock().unwrap_or_else(PoisonError::into_inner);
        let now = now();
        if let Some((until, since)) = *at {
            if now.saturating_duration_since(since) < LATE {
                return;
            }
            let owed = Owed {
                queue: Arc::clone(self.queue.queue()),
                congested: Arc::clone(&self.congested),
                until,
            };
            if !owed.settled() {
                let mut behind = self
                    .flushes
                    .behind
                    .0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                behind.push(owed);
            } else if self.queue.bytes() == 0 {
                mark.waited.store(false, Ordering::Relaxed);
                *at = None;
                return;
            }
        }
        *at = Some((self.queue.end(), now));
    }
}
