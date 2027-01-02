//! The queue between a connection's senders and its writer.
//!
//! In a crowd every sound, effect and block change goes to hundreds of connections, so a world
//! queues tens of thousands of small packets per tick. One short lock per packet and no wake-up
//! while the writer waits for the flush keep that cheap, and where nothing has to look at the
//! single packets, neighbouring small ones become one run of frames ([`Merge`]): a few bytes
//! copied instead of a message that the writer takes, records and frames on its own. The bytes
//! on the wire and their order are the same.

use super::{Out, Queued};
use crate::sent_log::{RunTail, SLOTS};
use soulshale_protocol::frame::{small_frame, small_frame_len};
use soulshale_protocol::packets::play::clientbound::{ChunkBatchFinished, ChunkBatchStart};
use soulshale_protocol::tap::{PacketTap, packet_id};
use soulshale_protocol::{Direction, Packet};
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::{Notify, mpsc::error::TryRecvError};

/// Packets below this size may join a run.
pub(super) const SMALL: usize = 256;
/// A run of this size is not extended.
const RUN_BYTES: usize = 32 * 1024;
/// Most bytes a new run reserves (it starts with the size of the last one).
const RUN_RESERVE: usize = 8 * 1024;
/// Most entries the queue keeps room for while it is empty.
const KEPT_ENTRIES: usize = 64;

/// How small packets are merged while nothing has to see them one by one: no packet listener
/// and no translation for an older client. Set by the writer.
#[derive(Debug, Clone)]
struct Merge {
    /// The connection's compression threshold.
    threshold: Option<usize>,
    tap: Arc<PacketTap>,
}

/// Packets between two marks of a run at least.
const MARK_EVERY: u32 = 32;
/// Marks kept: together they reach back further than the sent log does.
const MARKS: usize = 6;
#[expect(
    clippy::as_conversions,
    reason = "`usize::try_from` is not const; the value is small"
)]
const _: () = assert!(MARK_EVERY as usize * (MARKS - 1) >= SLOTS);

/// The packets of the open run, and where some of its last ones begin: the sent log keeps only
/// the last packets, and a long run need not be read from its start for them.
#[derive(Debug, Default)]
struct Marks {
    packets: u32,
    /// Packets before the mark and the bytes they take; the start of the run until they are set.
    at: [(u32, u32); MARKS],
    /// The newest of `at`.
    last: usize,
}

impl Marks {
    /// `packets` are appended to a run of `len` bytes.
    #[inline]
    fn add(&mut self, packets: u32, len: usize) {
        let marked = self.at.get(self.last).map_or(0, |mark| mark.0);
        if self.packets.wrapping_sub(marked) >= MARK_EVERY {
            self.last = self.last.wrapping_add(1) % MARKS;
            if let Some(mark) = self.at.get_mut(self.last) {
                *mark = (self.packets, u32::try_from(len).unwrap_or(u32::MAX));
            }
        }
        self.packets = self.packets.saturating_add(packets);
    }

    /// The latest mark with all the packets behind it that the sent log keeps.
    fn tail(&self) -> RunTail {
        let kept = u32::try_from(SLOTS).unwrap_or(u32::MAX);
        let early = |mark: &&(u32, u32)| mark.0.saturating_add(kept) <= self.packets;
        let (skipped, offset) = self
            .at
            .iter()
            .filter(early)
            .max_by_key(|mark| mark.0)
            .copied()
            .unwrap_or_default();
        RunTail {
            packets: self.packets,
            skipped,
            offset,
        }
    }
}

/// What is queued. The open run comes first: in a crowd nearly every packet only appends to it.
#[derive(Debug, Default)]
struct Entries {
    /// The run that the next small packet of session `run_tag` joins; it comes after all of
    /// `queued`.
    run: Vec<u8>,
    run_tag: u32,
    /// The threshold the frames of `run` are made for.
    run_threshold: Option<usize>,
    marks: Marks,
    /// The writer waits for [`Queue::arrived`].
    waiting: bool,
    /// The writer ended: nothing is taken any more.
    gone: bool,
    merge: Option<Merge>,
    queued: Vec<Queued>,
    /// The size of the longest run taken last.
    last_run: usize,
}

impl Entries {
    /// The run that the next `packets` small packets of session `tag` join.
    #[inline]
    fn run(&mut self, tag: u32, threshold: Option<usize>, packets: u32) -> &mut Vec<u8> {
        let open = !self.run.is_empty()
            && self.run_tag == tag
            && self.run_threshold == threshold
            && self.run.len() < RUN_BYTES;
        if !open {
            self.seal();
            self.run
                .reserve_exact(self.last_run.clamp(SMALL, RUN_RESERVE));
            self.run_tag = tag;
            self.run_threshold = threshold;
        }
        self.marks.add(packets, self.run.len());
        &mut self.run
    }

    /// Ends the open run: what is queued next comes after it.
    fn seal(&mut self) {
        if !self.run.is_empty() {
            let tail = std::mem::take(&mut self.marks).tail();
            let run = Out::Run(std::mem::take(&mut self.run), self.run_threshold, tail);
            self.queued.push(Queued::Msg(self.run_tag, run));
        }
    }

    fn is_empty(&self) -> bool {
        self.queued.is_empty() && self.run.is_empty()
    }
}

/// [`Queue::closed`]: the connection takes packets.
const OPEN: u8 = 0;
/// The writer ended by itself: the client is gone or takes nothing any more.
const LOST: u8 = 1;
/// The server closed the connection.
const CLOSED: u8 = 2;

/// One connection's queue.
#[derive(Debug, Default)]
pub(crate) struct Queue {
    entries: Mutex<Entries>,
    /// Bytes queued so far, wrapping; changes under the lock.
    pushed: AtomicUsize,
    /// Whether the connection takes packets: [`OPEN`], [`LOST`] or [`CLOSED`].
    closed: AtomicU8,
    /// The play sessions up to this one have ended ([`super::Session`]).
    ended_session: AtomicU32,
    /// The handles that can send.
    senders: AtomicUsize,
    /// Wakes a writer that waits for a message.
    arrived: Notify,
    /// Wakes those who wait for the writer's end.
    ended: Notify,
    /// Wakes the read loop once the connection is [`LOST`].
    lost: Notify,
    /// Bytes of `pushed` the writer is done with, wrapping; only the writer changes it.
    written: AtomicUsize,
}

/// What became of a message for the queue.
#[derive(Debug, Clone, Copy)]
pub(super) enum Pushed {
    /// Queued; the bytes queued now.
    Queued(usize),
    /// The writer has ended.
    Gone,
    /// Not queued: it would be this many bytes, more than allowed.
    Full(usize),
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, Entries> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The bytes queued and not written yet.
    pub(crate) fn bytes(&self) -> usize {
        // In this order, so that the difference never falls below zero.
        let written = self.written.load(Ordering::Acquire);
        self.pushed.load(Ordering::Acquire).wrapping_sub(written)
    }

    /// The place behind everything queued so far, for [`Self::reached`].
    pub(super) fn end(&self) -> usize {
        self.pushed.load(Ordering::Acquire)
    }

    /// Whether everything up to the place `end` is written.
    pub(super) fn reached(&self, end: usize) -> bool {
        let written = self.written.load(Ordering::Acquire);
        end.wrapping_sub(written).cast_signed() <= 0
    }

    /// The writer is done with `bytes` of what it took; only the writer calls this.
    pub(super) fn written(&self, bytes: usize) {
        let written = self.written.load(Ordering::Relaxed);
        self.written
            .store(written.wrapping_add(bytes), Ordering::Release);
    }

    /// Whether the connection takes no more packets.
    pub(super) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Relaxed) != OPEN
    }

    /// Whether the writer ended although the server did not close the connection.
    pub(super) fn is_lost(&self) -> bool {
        self.closed.load(Ordering::Relaxed) == LOST
    }

    /// Returns once after the connection was lost ([`Self::is_lost`]).
    pub(super) async fn lost(&self) {
        self.lost.notified().await;
    }

    /// Whether play session `tag` has ended; 0, the connection's own, never does.
    pub(super) fn session_ended(&self, tag: u32) -> bool {
        tag != 0 && self.ended_session.load(Ordering::Acquire) >= tag
    }

    /// Play session `tag` has ended.
    pub(super) fn end_session(&self, tag: u32) {
        self.ended_session.fetch_max(tag, Ordering::AcqRel);
    }

    /// Closes the connection for the senders; whether it was open.
    pub(super) fn close(&self) -> bool {
        self.closed.swap(CLOSED, Ordering::Relaxed) == OPEN
    }

    /// Queues what `add` appends, `bytes` of it, unless there are more than `max` then.
    fn add(
        &self,
        mut entries: MutexGuard<'_, Entries>,
        (bytes, max): (usize, usize),
        add: impl FnOnce(&mut Entries),
    ) -> Pushed {
        if entries.gone {
            return Pushed::Gone;
        }
        let total = self.bytes().saturating_add(bytes);
        if total > max {
            return Pushed::Full(total);
        }
        let pushed = self.pushed.load(Ordering::Relaxed).wrapping_add(bytes);
        self.pushed.store(pushed, Ordering::Release);
        add(&mut entries);
        let wake = std::mem::take(&mut entries.waiting);
        drop(entries);
        if wake {
            self.arrived.notify_one();
        }
        Pushed::Queued(total)
    }

    /// Queues `msg`, which counts `bytes`, unless there are more than `max` then.
    pub(super) fn push(&self, msg: Queued, bytes: usize, max: usize) -> Pushed {
        self.add(self.lock(), (bytes, max), |entries| {
            entries.seal();
            entries.queued.push(msg);
        })
    }

    /// Queues the packet `body` of session `tag` in a run. `None`: it may not join one, the
    /// caller queues it as a message.
    pub(super) fn push_small(&self, tag: u32, body: &[u8], max: usize) -> Option<Pushed> {
        // The writer acts on the marks around a batch of chunks.
        if body.len() >= SMALL
            || matches!(
                packet_id(body),
                None | Some(ChunkBatchStart::ID | ChunkBatchFinished::ID)
            )
        {
            return None;
        }
        let entries = self.lock();
        let merge = entries.merge.as_ref()?;
        let threshold = merge.threshold;
        if threshold.is_some_and(|t| body.len() >= t) || merge.tap.active(Direction::Clientbound) {
            return None;
        }
        let compression = threshold.is_some();
        let bytes = small_frame_len(body.len(), compression);
        Some(self.add(entries, (bytes, max), |entries| {
            small_frame(body, compression, entries.run(tag, threshold, 1));
        }))
    }

    /// Queues `frames`, those of `packets` small packets of session `tag` for `threshold`, in a
    /// run. `None`: they may not join one, the caller queues them one by one.
    pub(super) fn push_frames(
        &self,
        tag: u32,
        (frames, packets): (&[u8], u32),
        threshold: Option<usize>,
        max: usize,
    ) -> Option<Pushed> {
        let entries = self.lock();
        let merge = entries.merge.as_ref()?;
        if merge.threshold != threshold || merge.tap.active(Direction::Clientbound) {
            return None;
        }
        Some(self.add(entries, (frames.len(), max), |entries| {
            entries
                .run(tag, threshold, packets)
                .extend_from_slice(frames);
        }))
    }
}

/// A sender's handle of a queue: the writer ends once the last one is dropped.
#[derive(Debug)]
pub(super) struct Sender(Arc<Queue>);

impl Clone for Sender {
    fn clone(&self) -> Self {
        self.0.senders.fetch_add(1, Ordering::Relaxed);
        Self(Arc::clone(&self.0))
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        if self.0.senders.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.0.arrived.notify_one();
        }
    }
}

impl std::ops::Deref for Sender {
    type Target = Queue;

    fn deref(&self) -> &Queue {
        &self.0
    }
}

impl Sender {
    pub(super) fn queue(&self) -> &Arc<Queue> {
        &self.0
    }

    /// Returns once the writer has ended.
    pub(super) async fn ended(&self) {
        loop {
            let ended = self.0.ended.notified();
            tokio::pin!(ended);
            ended.as_mut().enable();
            if self.0.lock().gone {
                return;
            }
            ended.await;
        }
    }
}

/// The compression threshold that frames are made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Framing(pub(super) Option<usize>);

/// The writer's end of a queue. Dropping it drops what is queued.
#[derive(Debug)]
pub(super) struct Receiver {
    queue: Arc<Queue>,
    /// Taken from the queue, in order.
    taken: std::vec::IntoIter<Queued>,
    /// The way small packets are framed for merging now, if they are.
    merging: Option<Framing>,
}

impl Receiver {
    pub(super) fn queue(&self) -> &Arc<Queue> {
        &self.queue
    }

    /// From now on small packets are merged as frames like `merge`, or not at all.
    pub(super) fn merge(&mut self, merge: Option<Framing>, tap: &Arc<PacketTap>) {
        if self.merging != merge {
            self.merging = merge;
            self.queue.lock().merge = merge.map(|Framing(threshold)| Merge {
                threshold,
                tap: Arc::clone(tap),
            });
        }
    }

    /// The next entry, the whole queue taken with one lock.
    pub(super) fn try_recv(&mut self) -> Result<Queued, TryRecvError> {
        if let Some(next) = self.taken.next() {
            return Ok(next);
        }
        self.take(false)
    }

    /// Takes the queue; `wait`: its next message wakes the writer if it is empty.
    fn take(&mut self, wait: bool) -> Result<Queued, TryRecvError> {
        // Read first: what the last sender queued is there then.
        let disconnected = self.queue.senders.load(Ordering::Acquire) == 0;
        let mut entries = self.queue.lock();
        if entries.is_empty() {
            entries.waiting = wait;
            return Err(if disconnected {
                TryRecvError::Disconnected
            } else {
                TryRecvError::Empty
            });
        }
        entries.seal();
        let room = entries.queued.len().min(KEPT_ENTRIES);
        let queued = std::mem::replace(&mut entries.queued, Vec::with_capacity(room));
        let runs = queued.iter().rev().filter_map(|entry| match entry {
            Queued::Msg(_, Out::Run(run, ..)) => Some(run.len()),
            _ => None,
        });
        entries.last_run = runs.max().unwrap_or(0);
        drop(entries);
        self.taken = queued.into_iter();
        self.taken.next().ok_or(TryRecvError::Empty)
    }

    /// The next entry, `None` once every sender is gone.
    pub(super) async fn recv(&mut self) -> Option<Queued> {
        loop {
            if let Some(next) = self.taken.next() {
                return Some(next);
            }
            match self.take(true) {
                Ok(next) => return Some(next),
                Err(TryRecvError::Disconnected) => return None,
                Err(TryRecvError::Empty) => self.queue.arrived.notified().await,
            }
        }
    }

    /// Whether nothing is queued.
    pub(super) fn is_empty(&self) -> bool {
        self.taken.len() == 0 && self.queue.lock().is_empty()
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        let lost =
            self.queue
                .closed
                .compare_exchange(OPEN, LOST, Ordering::Relaxed, Ordering::Relaxed);
        if lost.is_ok() {
            self.queue.lost.notify_one();
        }
        let mut entries = self.queue.lock();
        entries.gone = true;
        let left = (
            std::mem::take(&mut entries.queued),
            std::mem::take(&mut entries.run),
        );
        drop(entries);
        drop(left);
        self.queue.ended.notify_waiters();
    }
}

/// A new queue.
pub(super) fn queue() -> (Sender, Receiver) {
    let queue = Arc::new(Queue {
        senders: AtomicUsize::new(1),
        ..Queue::default()
    });
    let receiver = Receiver {
        queue: Arc::clone(&queue),
        taken: Vec::new().into_iter(),
        merging: None,
    };
    (Sender(queue), receiver)
}
