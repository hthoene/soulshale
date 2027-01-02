//! Packets encoded once for many receivers, and the inbound play packet envelope.

use std::collections::VecDeque;
use std::sync::mpsc::TryRecvError;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use crate::Packet;
use crate::frame::encode_body;
use crate::sets::ServerboundPlay;

/// A packet encoded once for many receivers (broadcasts, chunk packets, configuration data).
/// Its compressed frame is built by the first writer that needs it and reused by all others
/// with the same compression threshold. Clients of an older version (multi-version layer) get
/// a translation, likewise built once per version by the first writer that needs it (up to
/// [`TRANSLATIONS`] versions; the slots are allocated by the first translation): only its
/// compressed frame is kept, or the body of a packet too small to compress.
///
/// A packet kept for long (a cached chunk packet) can be replaced by its [`compacted`] copy,
/// which holds only the frame: its body is inflated from the frame by the first caller that
/// needs it (another threshold, a packet listener) and kept from then on. Translations and
/// smaller frames inflate it for themselves only.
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

/// Packets that receivers get together and in this order (the spawn of an entity): one entry of
/// a connection's queue instead of one per packet, so that no other packet gets between them, and
/// their frames are joined once by the first writer that needs them.
#[derive(Debug)]
pub struct SharedGroup {
    packets: Box<[Arc<SharedPacket>]>,
    /// The frames of all packets for a compression threshold; empty when one cannot be framed.
    joined: OnceLock<(Option<usize>, Vec<u8>)>,
}

impl SharedGroup {
    /// A group of `packets`.
    pub fn new(packets: &[Arc<SharedPacket>]) -> Arc<Self> {
        Arc::new(Self {
            packets: packets.into(),
            joined: OnceLock::new(),
        })
    }

    /// The packets in order.
    pub fn packets(&self) -> &[Arc<SharedPacket>] {
        &self.packets
    }

    /// Length of the bodies together.
    pub fn bytes(&self) -> usize {
        self.packets
            .iter()
            .fold(0, |sum, p| sum.saturating_add(p.len()))
    }

    /// The frames of all packets in order, built with `encode` (appends the frame of a body,
    /// `false`: it cannot be framed) by the first caller. `None` when they were built for another
    /// threshold or one cannot be framed: the caller writes the packets one by one.
    pub fn joined(
        &self,
        threshold: Option<usize>,
        mut encode: impl FnMut(&[u8], &mut Vec<u8>) -> bool,
    ) -> Option<&[u8]> {
        let (t, frames) = self.joined.get_or_init(|| {
            let mut frames = Vec::new();
            if !self.packets.iter().all(|p| encode(p.body(), &mut frames)) {
                frames = Vec::new();
            }
            frames.shrink_to_fit();
            (threshold, frames)
        });
        (*t == threshold && !frames.is_empty()).then_some(frames.as_slice())
    }
}

/// How many client versions one shared packet caches translations for.
pub const TRANSLATIONS: usize = 12;

type Translation = OnceLock<(i32, Option<Box<Translated>>)>;

/// The packet for clients of one version, once translated by the first writer that needs it.
#[derive(Debug)]
enum Translated {
    /// A body below the compression threshold: each writer frames it.
    Body(Box<[u8]>),
    /// The frame for this threshold; the body is not kept.
    Frame(usize, Box<[u8]>),
}

/// What [`SharedPacket::translated`] gives a writer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoded<'a> {
    /// A body to frame.
    Body(&'a [u8]),
    /// A complete compressed frame.
    Frame(&'a [u8]),
}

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

    /// Calls `f` with the body. One that only the frame of a [`SharedPacket::compacted`] copy
    /// holds is inflated for this and not kept.
    fn with_body<T>(&self, f: impl FnOnce(&[u8]) -> T) -> T {
        if let (None, Some((threshold, frame))) = (self.body.get(), self.frame.get()) {
            let mut inflated = Vec::new();
            let _ = crate::frame::for_each_body(frame, *threshold, |b| {
                inflated.extend_from_slice(b);
                Ok(false)
            });
            return f(&inflated);
        }
        f(self.body())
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
                .map(|t| match &**t {
                    Translated::Body(body) => body.len(),
                    Translated::Frame(_, frame) => frame.len(),
                })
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
        let (t, frame) = self
            .small
            .get_or_init(|| (threshold, self.with_body(build)));
        (*t == threshold).then_some(frame.as_slice())
    }

    /// The frame a writer built for `threshold` already, if any: the smaller one first.
    pub fn frame_built(&self, threshold: Option<usize>) -> Option<&[u8]> {
        self.small_frame_built(threshold).or_else(|| {
            self.frame
                .get()
                .filter(|(t, frame)| *t == threshold && !frame.is_empty())
                .map(|(_, frame)| frame.as_slice())
        })
    }

    /// The frame [`SharedPacket::small_frame`] built for `threshold`, if any.
    fn small_frame_built(&self, threshold: Option<usize>) -> Option<&[u8]> {
        self.small
            .get()
            .filter(|(t, frame)| *t == threshold && !frame.is_empty())
            .map(|(_, frame)| frame.as_slice())
    }

    /// The cached translation for clients of protocol `version` (`None` = the packet is dropped
    /// for them): `translate` makes the body, `frame` its frame when the body reaches the
    /// compression `threshold`, both only for the first caller. Returns `None` when the cache
    /// is full with the translations for other versions or holds a frame for another threshold.
    pub fn translated(
        &self,
        version: i32,
        threshold: Option<usize>,
        translate: impl FnOnce(&[u8]) -> Option<Vec<u8>>,
        frame: impl FnOnce(&[u8]) -> Vec<u8>,
    ) -> Option<Option<Encoded<'_>>> {
        let slots = self
            .translated
            .get_or_init(|| Box::new(std::array::from_fn(|_| OnceLock::new())));
        let build = || {
            let body = self.with_body(translate)?;
            if let Some(threshold) = threshold.filter(|&at| body.len() >= at) {
                let frame = frame(&body);
                // Empty: a body that cannot be framed, left to the writer.
                if !frame.is_empty() {
                    let frame = frame.into_boxed_slice();
                    return Some(Box::new(Translated::Frame(threshold, frame)));
                }
            }
            Some(Box::new(Translated::Body(body.into_boxed_slice())))
        };
        let mut build = Some(build);
        for slot in slots {
            // Only the caller that fills an empty slot builds, so a slot of another version
            // leaves `build` for the next one.
            let (v, translated) =
                slot.get_or_init(|| (version, build.take().and_then(|build| build())));
            if *v == version {
                return match translated.as_deref() {
                    None => Some(None),
                    Some(Translated::Body(body)) => Some(Some(Encoded::Body(body))),
                    Some(Translated::Frame(at, frame)) => {
                        (Some(*at) == threshold).then_some(Some(Encoded::Frame(frame)))
                    }
                };
            }
        }
        None
    }
}

/// A validated serverbound play packet.
#[derive(Debug, Clone, PartialEq)]
pub struct Inbound {
    /// When it arrived (`soulshale_platform::time::monotonic_nanos`): orders the packets of
    /// all connections.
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
        },
        InboundReceiver { queue },
    )
}

/// The packets waiting in an [`inbound_queue`] and which side is gone.
#[derive(Debug, Default)]
struct InboundState {
    packets: VecDeque<Inbound>,
    /// The sizes of `packets`. Only the network side touches them.
    sizes: WaitingBytes,
    position_dropped: bool,
    sender_gone: bool,
    receiver_gone: bool,
}

/// The bytes of the packets that wait in a queue, kept by the side that sends into it: the side
/// that takes them has nothing to count.
#[derive(Debug, Default)]
pub struct WaitingBytes {
    /// The sizes of the packets sent last, the newest at the back.
    sizes: VecDeque<u32>,
    sum: usize,
}

impl WaitingBytes {
    /// A packet of `size` bytes was sent.
    pub fn push(&mut self, size: usize) {
        let size = u32::try_from(size).unwrap_or(u32::MAX);
        self.sizes.push_back(size);
        self.sum = self.sum.saturating_add(widen(size));
    }

    /// The bytes that wait while the queue holds `len` packets.
    pub fn of(&mut self, len: usize) -> usize {
        while self.sizes.len() > len {
            let taken = self.sizes.pop_front().map_or(0, widen);
            self.sum = self.sum.saturating_sub(taken);
        }
        if self.sizes.is_empty() && self.sizes.capacity() > IDLE_CAPACITY {
            self.sizes = VecDeque::new();
        }
        self.sum
    }
}

fn widen(size: u32) -> usize {
    usize::try_from(size).unwrap_or(usize::MAX)
}

/// How much may wait in an [`inbound_queue`] before the network side reads no more of the
/// connection (0 = no such limit).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Backpressure {
    pub packets: usize,
    pub bytes: usize,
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
}

impl InboundSender {
    /// Coalesce position packets cancelled by listeners behind the packets already queued.
    pub fn position_dropped(&self) {
        lock(&self.queue).position_dropped = true;
    }

    /// Queues a packet. Returns false (and drops it) if `max` packets wait or the receiver is
    /// gone.
    pub fn try_send(&self, inbound: Inbound) -> bool {
        matches!(self.offer(inbound, 0), Offer::Queued)
    }

    /// Whether as much waits as `limit` allows, and the world still takes it.
    pub fn reaches(&self, limit: Backpressure) -> bool {
        let mut queue = lock(&self.queue);
        let len = queue.packets.len();
        !queue.receiver_gone
            && ((limit.packets > 0 && len >= limit.packets)
                || (limit.bytes > 0 && queue.sizes.of(len) >= limit.bytes))
    }

    /// Queues a packet of `size` bytes like [`Self::try_send`], but gives it back while `max`
    /// packets wait, so the network side can wait for the world instead.
    pub fn offer(&self, inbound: Inbound, size: usize) -> Offer {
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
            let len = queue.packets.len();
            queue.sizes.of(len);
            queue.sizes.push(size);
            queue.packets.push_back(inbound);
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

/// Looks at what waits in an [`inbound_queue`] without taking it.
#[derive(Debug, Clone)]
pub struct InboundPeek {
    queue: Arc<Mutex<InboundState>>,
}

impl InboundPeek {
    /// Whether the network side is gone.
    pub fn ended(&self) -> bool {
        lock(&self.queue).sender_gone
    }

    /// Whether a waiting packet passes `test`.
    pub fn any(&self, mut test: impl FnMut(&ServerboundPlay) -> bool) -> bool {
        lock(&self.queue).packets.iter().any(|i| test(&i.packet))
    }
}

/// The world side of an [`inbound_queue`].
#[derive(Debug)]
pub struct InboundReceiver {
    queue: Arc<Mutex<InboundState>>,
}

impl InboundReceiver {
    /// A look at what waits here, for the server's thread.
    pub fn peek(&self) -> InboundPeek {
        InboundPeek {
            queue: Arc::clone(&self.queue),
        }
    }

    /// The next packet, like [`std::sync::mpsc::Receiver::try_recv`].
    pub fn try_recv(&self) -> Result<Inbound, TryRecvError> {
        let mut queue = lock(&self.queue);
        match queue.packets.pop_front() {
            Some(inbound) => Ok(inbound),
            None if queue.sender_gone => Err(TryRecvError::Disconnected),
            None => Err(TryRecvError::Empty),
        }
    }

    /// Puts packets taken with [`Self::take`] but not handled back in front of the queue, in
    /// their order: they come first next time.
    pub fn put_back(&self, packets: impl DoubleEndedIterator<Item = Inbound>) {
        let mut queue = lock(&self.queue);
        for inbound in packets.rev() {
            queue.packets.push_front(inbound);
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
        out.extend(queue.packets.drain(..n));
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

    /// The clients of a version share the compressed translation; another threshold gets none
    /// of it, and small translations stay bodies.
    #[test]
    fn a_translation_is_compressed_once_per_version() {
        let packet = SharedPacket::new(vec![1; 600]);
        let at = Some(256);
        let one = packet.translated(1, at, |_| Some(vec![2; 500]), |_| vec![1]);
        let two = packet.translated(2, at, |_| Some(vec![3; 200]), |_| unreachable!());
        assert_eq!(one, Some(Some(Encoded::Frame(&[1]))));
        assert_eq!(two, Some(Some(Encoded::Body(&[3; 200]))));
        let dropped = packet.translated(3, at, |_| None, |_| unreachable!());
        assert_eq!(dropped, Some(None));
        let again = |at| packet.translated(1, at, |_| unreachable!(), |_| unreachable!());
        assert_eq!(again(at), Some(Some(Encoded::Frame(&[1]))));
        assert_eq!(again(None), None);
    }

    /// A translation of a compacted copy sees the whole body, and the copy stays compact.
    #[test]
    fn a_translation_does_not_keep_the_inflated_body() {
        let body = vec![1; 600];
        let packet = SharedPacket::new(body.clone());
        packet.frame(Some(256), |body| {
            let mut frame = Vec::new();
            let mut codec = crate::compress::Codec::default();
            crate::frame::encode_frame(body, Some(256), &mut codec, &mut frame).unwrap();
            frame
        });
        let compacted = packet.compacted().unwrap();
        let translate = |b: &[u8]| {
            assert_eq!(b, body);
            Some(vec![2; 500])
        };
        let frame = compacted.translated(1, Some(256), translate, |_| vec![1]);
        assert_eq!(frame, Some(Some(Encoded::Frame(&[1]))));
        assert!(compacted.body.get().is_none());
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

    /// The limits count what still waits, also after the world took some or put some back, and
    /// hold nobody once the world dropped the queue.
    #[test]
    fn backpressure_counts_what_waits() {
        let limit = |packets, bytes| Backpressure { packets, bytes };
        let (tx, rx) = inbound_queue(16);
        for (seq, size) in [(1, 5000), (2, 10), (3, 1000)] {
            assert!(matches!(tx.offer(packet(seq), size), Offer::Queued));
        }
        assert!(tx.reaches(limit(3, 0)) && !tx.reaches(limit(4, 0)));
        assert!(tx.reaches(limit(0, 6010)) && !tx.reaches(limit(0, 6011)));
        assert!(!tx.reaches(limit(0, 0)), "0 = off");
        let mut out = Vec::new();
        assert_eq!(rx.take(2, &mut out), Ok(()));
        assert!(tx.reaches(limit(0, 1000)) && !tx.reaches(limit(0, 1001)));
        rx.put_back(out.drain(1..));
        assert!(tx.reaches(limit(2, 0)) && !tx.reaches(limit(0, 1011)));
        assert!(matches!(tx.offer(packet(4), 500), Offer::Queued));
        assert!(tx.reaches(limit(0, 1500)));
        drop(rx);
        assert!(!tx.reaches(limit(1, 1)));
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
}
