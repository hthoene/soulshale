//! Packets encoded once for many receivers, and the inbound play packet envelope.

use std::collections::VecDeque;
use std::sync::mpsc::TryRecvError;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::task::{Poll, Waker};

use crate::Packet;
use crate::frame::encode_body;
use crate::sets::ServerboundPlay;

/// A packet encoded once for many receivers (broadcasts, chunk packets, configuration data).
/// Its compressed frame is built by the first writer that needs it and reused by all others
/// with the same compression threshold. Clients of an older version (multi-version layer) get
/// a translated body, likewise built once per version by the first writer that needs it (up to
/// [`TRANSLATIONS`] versions; the slots are allocated by the first translation).
///
/// A packet kept for long (a cached chunk packet) can be replaced by its [`compacted`] copy,
/// which holds only the frame: its body is inflated from the frame by the first caller that
/// needs it (another threshold, a translation, a packet listener) and kept from then on.
///
/// [`compacted`]: SharedPacket::compacted
#[derive(Debug)]
pub struct SharedPacket {
    /// The encoded body; empty until first needed in a [`SharedPacket::compacted`] copy.
    body: OnceLock<Vec<u8>>,
    /// Length of the body.
    len: usize,
    /// Packet id at the start of the body.
    id: Option<i32>,
    /// Made by [`SharedPacket::compacted`].
    compacted: bool,
    /// Made by [`SharedPacket::recompressed`].
    recompressed: bool,
    frame: OnceLock<(Option<usize>, Vec<u8>)>,
    /// [`SharedPacket::small_frame`].
    small: OnceLock<(Option<usize>, Vec<u8>)>,
    translated: OnceLock<Box<[Translation; TRANSLATIONS]>>,
    /// What the broadcast listeners of the packet tap decided (allocated by the first
    /// listener that sees the packet).
    tapped: OnceLock<Box<crate::tap::Tapped>>,
}

/// How many client versions one shared packet caches translations for.
pub const TRANSLATIONS: usize = 12;

type Translation = OnceLock<(i32, Option<Box<[u8]>>)>;

impl SharedPacket {
    /// Wraps an encoded body (`id` + fields).
    pub fn new(body: Vec<u8>) -> Self {
        Self {
            len: body.len(),
            id: crate::tap::packet_id(&body),
            body: OnceLock::from(body),
            compacted: false,
            recompressed: false,
            frame: OnceLock::new(),
            small: OnceLock::new(),
            translated: OnceLock::new(),
            tapped: OnceLock::new(),
        }
    }

    pub(crate) fn tapped(&self) -> &OnceLock<Box<crate::tap::Tapped>> {
        &self.tapped
    }

    /// Encodes a packet.
    pub fn of<P: Packet>(packet: &P) -> Arc<Self> {
        Arc::new(Self::new(encode_body(packet)))
    }

    /// The encoded body.
    pub fn body(&self) -> &[u8] {
        self.body.get_or_init(|| {
            let mut body = Vec::new();
            if let Some((threshold, frame)) = self.frame.get() {
                let _ = crate::frame::for_each_body(frame, *threshold, |b| {
                    body.extend_from_slice(b);
                    Ok(false)
                });
            }
            body
        })
    }

    /// Length of the body.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Heap bytes the packet holds: its body, frames and translations (`/soulshale memory`).
    pub fn heap_bytes(&self) -> usize {
        let frame =
            |f: &OnceLock<(Option<usize>, Vec<u8>)>| f.get().map_or(0, |(_, f)| f.capacity());
        let translated = self.translated.get().map_or(0, |t| {
            t.iter()
                .filter_map(|t| t.get().and_then(|(_, b)| b.as_ref()))
                .map(|b| b.len())
                .fold(
                    size_of::<[Translation; TRANSLATIONS]>(),
                    usize::saturating_add,
                )
        });
        let tapped = self
            .tapped
            .get()
            .map_or(0, |_| size_of::<crate::tap::Tapped>());
        [
            self.body.get().map_or(0, Vec::capacity),
            frame(&self.frame),
            frame(&self.small),
            translated,
            tapped,
        ]
        .into_iter()
        .fold(size_of::<Self>(), usize::saturating_add)
    }

    /// Whether the body is empty.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The packet id (the first field of the body).
    pub fn id(&self) -> Option<i32> {
        self.id
    }

    /// A copy that holds only the frame, once a writer built it (`None` before, for an
    /// unencodable body and for a copy that is compacted already): for a cache that keeps
    /// the packet long after its first receivers.
    pub fn compacted(&self) -> Option<Self> {
        if self.compacted {
            return None;
        }
        // The smaller frame of slow connections serves everybody once it exists.
        let small = self.small.get().filter(|(_, frame)| !frame.is_empty());
        let (threshold, frame) = small.or(self.frame.get())?;
        if frame.is_empty() {
            return None;
        }
        Some(Self {
            body: OnceLock::new(),
            len: self.len,
            id: self.id,
            compacted: true,
            recompressed: small.is_some(),
            frame: OnceLock::from((*threshold, frame.clone())),
            small: OnceLock::new(),
            translated: OnceLock::new(),
            tapped: OnceLock::new(),
        })
    }

    /// A [`SharedPacket::compacted`] copy whose frame is compressed again with `codec` (a
    /// slower, smaller level than the writers use): `None` before a writer built the frame,
    /// for an uncompressed frame, for a copy made by this already, and when the result is not
    /// smaller. The body is inflated for this only and not kept.
    pub fn recompressed(&self, codec: &mut crate::compress::Codec) -> Option<Self> {
        if self.recompressed {
            return None;
        }
        let (Some(threshold), frame) = self.frame.get()? else {
            return None;
        };
        if self.len < *threshold || frame.is_empty() {
            return None;
        }
        let mut inflated = Vec::new();
        let body = if let Some(body) = self.body.get() {
            body.as_slice()
        } else {
            crate::frame::for_each_body(frame, Some(*threshold), |b| {
                inflated.extend_from_slice(b);
                Ok(false)
            })
            .ok()?;
            inflated.as_slice()
        };
        if body.len() != self.len {
            return None;
        }
        let mut smaller = Vec::new();
        crate::frame::encode_frame(body, Some(*threshold), codec, &mut smaller).ok()?;
        if smaller.len() >= frame.len() {
            return None;
        }
        Some(Self {
            body: OnceLock::new(),
            len: self.len,
            id: self.id,
            compacted: true,
            recompressed: true,
            frame: OnceLock::from((Some(*threshold), smaller)),
            small: OnceLock::new(),
            translated: OnceLock::new(),
            tapped: OnceLock::new(),
        })
    }

    /// Whether this is a [`SharedPacket::recompressed`] copy.
    pub fn is_recompressed(&self) -> bool {
        self.recompressed
    }

    /// The cached frame for `threshold`, built with `build` by the first caller. Returns
    /// `None` when the cache holds a frame for another threshold.
    pub fn frame(
        &self,
        threshold: Option<usize>,
        build: impl FnOnce(&[u8]) -> Vec<u8>,
    ) -> Option<&[u8]> {
        let (t, frame) = self.frame.get_or_init(|| (threshold, build(self.body())));
        (*t == threshold).then_some(frame.as_slice())
    }

    /// Like [`SharedPacket::frame`], a second cached frame compressed at a slower, smaller
    /// level for receivers on slow connections: built once by the first of them. The body of
    /// a [`SharedPacket::compacted`] copy is inflated for this only and not kept.
    pub fn small_frame(
        &self,
        threshold: Option<usize>,
        build: impl FnOnce(&[u8]) -> Vec<u8>,
    ) -> Option<&[u8]> {
        let (t, frame) = self.small.get_or_init(|| {
            let frame = match (self.body.get(), self.frame.get()) {
                (None, Some((at, frame))) => {
                    let mut inflated = Vec::new();
                    let _ = crate::frame::for_each_body(frame, *at, |b| {
                        inflated.extend_from_slice(b);
                        Ok(false)
                    });
                    build(&inflated)
                }
                _ => build(self.body()),
            };
            (threshold, frame)
        });
        (*t == threshold).then_some(frame.as_slice())
    }

    /// The frame [`SharedPacket::small_frame`] built for `threshold`, if any.
    pub fn small_frame_built(&self, threshold: Option<usize>) -> Option<&[u8]> {
        self.small
            .get()
            .filter(|(t, frame)| *t == threshold && !frame.is_empty())
            .map(|(_, frame)| frame.as_slice())
    }

    /// The cached translation of the body for clients of protocol `version`, built with
    /// `build` by the first caller (`None` = the packet is dropped for them). Returns `None`
    /// when the cache is full with the translations for other versions.
    pub fn translated(
        &self,
        version: i32,
        build: impl FnOnce(&[u8]) -> Option<Vec<u8>>,
    ) -> Option<Option<&[u8]>> {
        let slots = self
            .translated
            .get_or_init(|| Box::new(std::array::from_fn(|_| OnceLock::new())));
        let mut build = Some(build);
        for slot in slots {
            // Only the caller that fills an empty slot builds, so a slot of another version
            // leaves `build` for the next one.
            let (v, body) = slot.get_or_init(|| {
                let body = build.take().and_then(|b| b(self.body()));
                (version, body.map(Vec::into_boxed_slice))
            });
            if *v == version {
                return Some(body.as_deref());
            }
        }
        None
    }
}

/// A validated serverbound play packet with its sequence number on its connection.
#[derive(Debug, Clone, PartialEq)]
pub struct Inbound {
    pub seq: u64,
    pub packet: ServerboundPlay,
}

/// Creates the queue of one connection's play packets for the world. At most `max` packets
/// wait (SEC-17); the memory follows the packets that wait, not `max`, so thousands of idle
/// connections stay small. The network side locks the queue once per packet, the world once
/// per [`InboundReceiver::take`]: no shared counters are touched per packet by both sides.
pub fn inbound_queue(max: usize) -> (InboundSender, InboundReceiver) {
    let queue = Arc::new(Mutex::new(InboundState::default()));
    (
        InboundSender {
            queue: Arc::clone(&queue),
            max,
            hold: Hold::default(),
        },
        InboundReceiver { queue },
    )
}

/// The packets waiting in an [`inbound_queue`] and which side is gone.
#[derive(Debug, Default)]
struct InboundState {
    /// Each packet with the body size it was offered with.
    packets: VecDeque<(Inbound, u32)>,
    /// The sum of the sizes of `packets`.
    bytes: usize,
    /// The network side waiting in [`InboundSender::room`].
    waiter: Option<Waker>,
    position_dropped: bool,
    sender_gone: bool,
    receiver_gone: bool,
}

impl InboundState {
    fn pop(&mut self) -> Option<Inbound> {
        let (inbound, bytes) = self.packets.pop_front()?;
        self.bytes = self.bytes.saturating_sub(widen(bytes));
        Some(inbound)
    }

    /// The network side may read on: the world took packets or is gone.
    fn wake(&mut self) {
        if let Some(waiter) = self.waiter.take() {
            waiter.wake();
        }
    }
}

fn widen(bytes: u32) -> usize {
    usize::try_from(bytes).unwrap_or(usize::MAX)
}

/// When the network side stops reading a connection: once this many packets or body bytes
/// wait (0 = no such limit).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Hold {
    pub packets: usize,
    pub bytes: usize,
}

impl Hold {
    fn holds(self, queue: &InboundState) -> bool {
        (self.packets > 0 && queue.packets.len() >= self.packets)
            || (self.bytes > 0 && queue.bytes >= self.bytes)
    }
}

/// Capacity an empty queue keeps after a burst; larger ones are released.
const IDLE_CAPACITY: usize = 64;

fn lock(queue: &Mutex<InboundState>) -> MutexGuard<'_, InboundState> {
    queue.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The network side of an [`inbound_queue`].
#[derive(Debug)]
pub struct InboundSender {
    queue: Arc<Mutex<InboundState>>,
    max: usize,
    hold: Hold,
}

impl InboundSender {
    /// Backpressure: [`Self::holds`] once `hold` is reached, so the network side reads no
    /// more of the connection until the world took packets ([`Self::room`]).
    #[must_use]
    pub fn hold_at(mut self, hold: Hold) -> Self {
        self.hold = hold;
        self
    }

    /// Whether the packets that wait reached the [`Self::hold_at`] limit while the world
    /// still takes them.
    pub fn holds(&self) -> bool {
        let queue = lock(&self.queue);
        !queue.receiver_gone && self.hold.holds(&queue)
    }

    /// Resolves once the world took packets so that the queue is below the
    /// [`Self::hold_at`] limit, or the world dropped the queue. Only one waiter at a time.
    pub fn room(&self) -> impl Future<Output = ()> + '_ {
        std::future::poll_fn(|cx| {
            let mut queue = lock(&self.queue);
            if queue.receiver_gone || !self.hold.holds(&queue) {
                queue.waiter = None;
                return Poll::Ready(());
            }
            if !queue
                .waiter
                .as_ref()
                .is_some_and(|w| w.will_wake(cx.waker()))
            {
                queue.waiter = Some(cx.waker().clone());
            }
            Poll::Pending
        })
    }

    /// Coalesce position packets cancelled by listeners behind the packets already queued.
    pub fn position_dropped(&self) {
        lock(&self.queue).position_dropped = true;
    }

    /// Queues a packet. Returns false (and drops it) if `max` packets wait or the receiver is
    /// gone.
    pub fn try_send(&self, inbound: Inbound) -> bool {
        matches!(self.offer(inbound), Offer::Queued)
    }

    /// Queues a packet like [`Self::try_send`], but gives it back while `max` packets wait, so
    /// the network side can wait for the world instead.
    pub fn offer(&self, inbound: Inbound) -> Offer {
        self.offer_sized(inbound, 0)
    }

    /// [`Self::offer`] for a packet of `bytes` body bytes, counted for [`Hold::bytes`].
    pub fn offer_sized(&self, inbound: Inbound, bytes: usize) -> Offer {
        let mut queue = lock(&self.queue);
        if queue.receiver_gone {
            Offer::Closed
        } else if queue.packets.len() >= self.max {
            Offer::Full(inbound)
        } else {
            if queue.position_dropped
                && matches!(
                    inbound.packet,
                    ServerboundPlay::MovePlayerPos(_)
                        | ServerboundPlay::MovePlayerPosRot(_)
                        | ServerboundPlay::AcceptTeleportation(_)
                )
            {
                queue.position_dropped = false;
            }
            let bytes = u32::try_from(bytes).unwrap_or(u32::MAX);
            queue.bytes = queue.bytes.saturating_add(widen(bytes));
            queue.packets.push_back((inbound, bytes));
            Offer::Queued
        }
    }
}

/// What became of a packet offered to an [`InboundSender`].
#[derive(Debug)]
pub enum Offer {
    Queued,
    /// `max` packets wait: the packet back.
    Full(Inbound),
    /// The receiver is gone.
    Closed,
}

impl Drop for InboundSender {
    fn drop(&mut self) {
        lock(&self.queue).sender_gone = true;
    }
}

/// The world side of an [`inbound_queue`].
#[derive(Debug)]
pub struct InboundReceiver {
    queue: Arc<Mutex<InboundState>>,
}

impl InboundReceiver {
    /// The next packet, like [`std::sync::mpsc::Receiver::try_recv`].
    pub fn try_recv(&self) -> Result<Inbound, TryRecvError> {
        let mut queue = lock(&self.queue);
        match queue.pop() {
            Some(inbound) => {
                queue.wake();
                Ok(inbound)
            }
            None if queue.sender_gone => Err(TryRecvError::Disconnected),
            None => Err(TryRecvError::Empty),
        }
    }

    /// Puts packets taken with [`Self::take`] but not handled back in front of the queue, in
    /// their order: they come first next time.
    pub fn put_back(&self, packets: impl DoubleEndedIterator<Item = Inbound>) {
        let mut queue = lock(&self.queue);
        // Not counted again: the network side read on while the world held them.
        for inbound in packets.rev() {
            queue.packets.push_front((inbound, 0));
        }
    }

    /// Moves up to `max` waiting packets to `out` in arrival order, with one lock, like `max`
    /// calls of [`Self::try_recv`]: fails with [`TryRecvError::Disconnected`] (after filling
    /// `out`) if fewer than `max` waited and the sender is gone.
    pub fn take(&self, max: usize, out: &mut Vec<Inbound>) -> Result<(), TryRecvError> {
        self.take_with_drops(max, out).map(|_| ())
    }

    /// Like [`Self::take`], also reporting a filtered position once the queue has drained.
    pub fn take_with_drops(
        &self,
        max: usize,
        out: &mut Vec<Inbound>,
    ) -> Result<bool, TryRecvError> {
        let mut queue = lock(&self.queue);
        let n = queue.packets.len().min(max);
        let state = &mut *queue;
        let mut bytes = 0usize;
        out.extend(state.packets.drain(..n).map(|(inbound, b)| {
            bytes = bytes.saturating_add(widen(b));
            inbound
        }));
        state.bytes = state.bytes.saturating_sub(bytes);
        if n > 0 {
            state.wake();
        }
        if queue.packets.is_empty() && queue.packets.capacity() > IDLE_CAPACITY {
            queue.packets.shrink_to(IDLE_CAPACITY);
        }
        if n < max && queue.sender_gone {
            return Err(TryRecvError::Disconnected);
        }
        Ok(queue.packets.is_empty() && std::mem::take(&mut queue.position_dropped))
    }
}

impl Drop for InboundReceiver {
    fn drop(&mut self) {
        let mut queue = lock(&self.queue);
        queue.receiver_gone = true;
        queue.packets = VecDeque::new();
        queue.bytes = 0;
        queue.wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compacted_packet_keeps_frame_and_inflates_body() {
        let body: Vec<u8> = std::iter::once(0x27)
            .chain((0..4000u32).map(|i| i.to_le_bytes()[0]))
            .collect();
        for threshold in [None, Some(256)] {
            let packet = SharedPacket::new(body.clone());
            assert!(packet.compacted().is_none());
            let mut codec = crate::compress::Codec::default();
            let frame = packet
                .frame(threshold, |b| {
                    let mut f = Vec::new();
                    crate::frame::encode_frame(b, threshold, &mut codec, &mut f).unwrap();
                    f
                })
                .unwrap()
                .to_vec();
            let compacted = packet.compacted().unwrap();
            assert!(compacted.compacted().is_none());
            assert_eq!((compacted.id(), compacted.len()), (Some(0x27), body.len()));
            assert_eq!(
                compacted.frame(threshold, |_| unreachable!()),
                Some(&frame[..])
            );
            assert_eq!(compacted.body(), &body[..]);
        }
    }

    fn packet(seq: u64) -> Inbound {
        Inbound {
            seq,
            packet: ServerboundPlay::Unhandled { id: 0 },
        }
    }

    /// Every waiting packet of every player has this size: rare large packets are boxed.
    #[test]
    fn inbound_packet_stays_small() {
        assert!(size_of::<Inbound>() <= 64, "{}", size_of::<Inbound>());
    }

    #[test]
    fn inbound_queue_never_holds_more_than_max() {
        let (tx, rx) = inbound_queue(2);
        assert!(tx.try_send(packet(1)));
        assert!(tx.try_send(packet(2)));
        assert!(!tx.try_send(packet(3)));
        assert_eq!(rx.try_recv().map(|i| i.seq), Ok(1));
        assert!(tx.try_send(packet(4)));
        assert!(!tx.try_send(packet(5)));
        assert_eq!(rx.try_recv().map(|i| i.seq), Ok(2));
        assert_eq!(rx.try_recv().map(|i| i.seq), Ok(4));
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
    }

    #[test]
    fn inbound_queue_takes_in_order_up_to_max() {
        let (tx, rx) = inbound_queue(8);
        for seq in 1..=5 {
            assert!(tx.try_send(packet(seq)));
        }
        let mut out = Vec::new();
        assert_eq!(rx.take(3, &mut out), Ok(()));
        assert_eq!(out.iter().map(|i| i.seq).collect::<Vec<_>>(), [1, 2, 3]);
        drop(tx);
        out.clear();
        assert_eq!(rx.take(2, &mut out), Ok(()));
        assert_eq!(out.iter().map(|i| i.seq).collect::<Vec<_>>(), [4, 5]);
        assert_eq!(rx.take(8, &mut out), Err(TryRecvError::Disconnected));
    }

    /// Packets put back come first again, in their order (a player's packets after one a
    /// plugin deferred a change in wait for the next tick).
    #[test]
    fn put_back_packets_come_first() {
        let (tx, rx) = inbound_queue(8);
        for seq in 1..=4 {
            assert!(tx.try_send(packet(seq)));
        }
        let mut out = Vec::new();
        assert_eq!(rx.take(3, &mut out), Ok(()));
        let mut taken = out.drain(..);
        assert_eq!(taken.next().map(|i| i.seq), Some(1));
        rx.put_back(taken.by_ref());
        drop(taken);
        assert_eq!(rx.take(8, &mut out), Ok(()));
        assert_eq!(out.iter().map(|i| i.seq).collect::<Vec<_>>(), [2, 3, 4]);
    }

    #[test]
    fn inbound_queue_reports_disconnect() {
        let (tx, rx) = inbound_queue(4);
        assert!(tx.try_send(packet(1)));
        drop(tx);
        assert_eq!(rx.try_recv().map(|i| i.seq), Ok(1));
        assert_eq!(rx.try_recv(), Err(TryRecvError::Disconnected));

        let (tx, rx) = inbound_queue(4);
        drop(rx);
        assert!(!tx.try_send(packet(1)));
    }

    /// Backpressure: the network side holds at the packet or byte limit (never with none) and
    /// reads on once the world took packets or dropped the queue.
    #[test]
    fn hold_until_the_world_takes() {
        let poll = |tx: &InboundSender| {
            let mut room = std::pin::pin!(tx.room());
            room.as_mut()
                .poll(&mut std::task::Context::from_waker(Waker::noop()))
                .is_ready()
        };
        let (tx, rx) = inbound_queue(16);
        for seq in 0..8 {
            assert!(matches!(tx.offer_sized(packet(seq), 1000), Offer::Queued));
        }
        assert!(!tx.holds() && poll(&tx), "no hold without limits");
        let tx = tx.hold_at(Hold {
            packets: 8,
            bytes: 0,
        });
        assert!(tx.holds() && !poll(&tx));
        let mut out = Vec::new();
        rx.take(1, &mut out).unwrap();
        assert!(!tx.holds() && poll(&tx));
        // Put back: a packet again, but its bytes are not counted again.
        rx.put_back(out.drain(..));
        assert!(tx.holds());

        let tx = tx.hold_at(Hold {
            packets: 0,
            bytes: 8000,
        });
        assert!(matches!(tx.offer_sized(packet(8), 1000), Offer::Queued));
        assert!(tx.holds() && !poll(&tx));
        rx.take(2, &mut out).unwrap();
        assert!(!tx.holds() && poll(&tx));
        assert!(matches!(tx.offer_sized(packet(9), 2000), Offer::Queued));
        assert!(tx.holds());
        drop(rx);
        assert!(!tx.holds() && poll(&tx));
    }
}
