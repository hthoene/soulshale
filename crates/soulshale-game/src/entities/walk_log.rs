//! The walk logs of an entity round: what reaches the players' connections, in the serial
//! walk's order.
//!
//! In the serial walk a connection gets the packets its player's code sends at once, and at
//! every delivery (`WorldSurvival::deliver`, at a few points of the walk) the effects settled
//! since the last delivery, sent to the receivers where they stand at that moment and only
//! for the entities still there. A round keeps all of that in one log per runner, in the
//! runner's order, each entry with its unit ([`soulshale_base::order::Runs`]):
//!
//! - [`Logged::Sent`]: a call of the sink of a player the runner holds ([`RecordingSink`]);
//! - [`Logged::Moved`]: a player the runner holds moved;
//! - [`Logged::Removed`]: an entity left the world;
//! - [`Logged::Effects`]: effects settled, waiting for the next delivery;
//! - [`Logged::Delivery`]: a delivery of the effects so far.
//!
//! At the end of the round the logs merge in walk order and the world replays them on its
//! thread: no byte reaches a socket during a round, every connection gets the serial walk's
//! bytes, and every delivery sees the receivers and entities of its moment.

use std::sync::{Arc, Mutex, PoisonError};

use soulshale_base::Vec3;
use soulshale_protocol::SharedPacket;
use soulshale_protocol::tap::BatchMark;
use soulshale_world::entity::EntityId;

use crate::player::{PacketSink, PlayerData};
use crate::survival::Effect;

/// One entry of a walk log.
#[derive(Debug)]
pub enum Logged {
    /// A call of a held player's packet sink.
    Sent(EntityId, Sent),
    /// A held player moved from `from` to `to`.
    Moved {
        player: EntityId,
        from: Vec3,
        to: Vec3,
    },
    /// An entity left the world at `pos`.
    Removed { entity: EntityId, pos: Vec3 },
    /// Effects settled since the last entry of this kind; they wait for the next delivery.
    Effects(Vec<Effect>),
    /// A delivery: the effects settled so far go out.
    Delivery,
}

/// One call of a packet sink, as its connection gets it when the log is replayed.
#[derive(Debug)]
pub enum Sent {
    Body(Vec<u8>),
    Shared(Arc<SharedPacket>),
    Batch(Vec<u8>, Option<usize>, BatchMark),
    Untapped(Vec<u8>),
    Inject(Vec<u8>, bool),
    Login(Vec<u8>),
    StartConfiguration,
    Flush,
    Close,
}

impl Sent {
    /// Makes the call on `sink`; returns what the call returns (`true` for those without).
    pub fn send(self, sink: &dyn PacketSink) -> bool {
        match self {
            Sent::Body(body) => sink.send_body(body),
            Sent::Shared(packet) => sink.send_shared(&packet),
            Sent::Batch(frames, threshold, mark) => sink.send_batch(frames, threshold, mark),
            Sent::Untapped(body) => sink.send_untapped(body),
            Sent::Inject(body, skip) => sink.inject(body, skip),
            Sent::Login(body) => sink.send_login(body),
            Sent::StartConfiguration => {
                sink.start_configuration();
                true
            }
            Sent::Flush => {
                sink.flush();
                true
            }
            Sent::Close => {
                sink.close();
                true
            }
        }
    }
}

/// One runner's log, written by the runner and by the sinks of its players.
#[derive(Debug)]
pub(crate) struct WalkLog {
    /// The entries so far; `None` once the round took them.
    entries: Mutex<Option<Vec<Logged>>>,
}

impl Default for WalkLog {
    /// An open log.
    fn default() -> Self {
        WalkLog {
            entries: Mutex::new(Some(Vec::new())),
        }
    }
}

impl WalkLog {
    /// Appends `entry`; gives it back once the log is closed.
    pub(crate) fn push(&self, entry: Logged) -> Result<(), Logged> {
        match self
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            Some(entries) => {
                entries.push(entry);
                Ok(())
            }
            None => Err(entry),
        }
    }

    /// The number of entries so far.
    pub(crate) fn len(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map_or(0, Vec::len)
    }

    /// Takes the entries and closes the log.
    pub(crate) fn close(&self) -> Vec<Logged> {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .unwrap_or_default()
    }
}

/// The sink of a player while a runner of a round holds it: its calls go to the runner's log;
/// questions about the connection go to the connection. Once the log is closed, calls pass on
/// at once (a clone kept past the round loses nothing).
pub struct RecordingSink {
    inner: Arc<dyn PacketSink>,
    player: EntityId,
    log: Arc<WalkLog>,
}

impl std::fmt::Debug for RecordingSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecordingSink")
            .field("player", &self.player)
            .finish_non_exhaustive()
    }
}

impl RecordingSink {
    fn record(&self, call: Sent) -> bool {
        match self.log.push(Logged::Sent(self.player, call)) {
            Ok(()) => !self.inner.is_closed(),
            Err(Logged::Sent(_, call)) => call.send(self.inner.as_ref()),
            Err(_) => false,
        }
    }
}

impl PacketSink for RecordingSink {
    fn send_body(&self, body: Vec<u8>) -> bool {
        self.record(Sent::Body(body))
    }
    fn send_shared(&self, packet: &Arc<SharedPacket>) -> bool {
        self.record(Sent::Shared(Arc::clone(packet)))
    }
    fn is_congested(&self) -> bool {
        self.inner.is_congested()
    }
    fn send_batch(&self, frames: Vec<u8>, threshold: Option<usize>, mark: BatchMark) -> bool {
        self.record(Sent::Batch(frames, threshold, mark))
    }
    fn send_untapped(&self, body: Vec<u8>) -> bool {
        self.record(Sent::Untapped(body))
    }
    fn inject(&self, body: Vec<u8>, skip_listeners: bool) -> bool {
        self.record(Sent::Inject(body, skip_listeners))
    }
    fn frame_threshold(&self) -> Option<usize> {
        self.inner.frame_threshold()
    }
    fn send_login(&self, body: Vec<u8>) -> bool {
        self.record(Sent::Login(body))
    }
    fn request_reconfigure(&self, holder: u32) -> bool {
        self.inner.request_reconfigure(holder)
    }
    fn reconfigure_requested(&self) -> bool {
        self.inner.reconfigure_requested()
    }
    fn start_configuration(&self) {
        self.record(Sent::StartConfiguration);
    }
    fn flush(&self) {
        self.record(Sent::Flush);
    }
    fn close(&self) {
        self.record(Sent::Close);
    }
    fn is_closed(&self) -> bool {
        self.inner.is_closed()
    }
    fn latency_ms(&self) -> u32 {
        self.inner.latency_ms()
    }
}

/// Points the sink of `player` (entity `id`) to `log` while a runner holds it.
pub(crate) fn record(player: &mut PlayerData, id: EntityId, log: &Arc<WalkLog>) {
    if player.connection.recording.is_some() {
        return;
    }
    let recording = Arc::new(RecordingSink {
        inner: Arc::clone(&player.connection.sink),
        player: id,
        log: Arc::clone(log),
    });
    player.connection.sink = Arc::clone(&recording) as Arc<dyn PacketSink>;
    player.connection.recording = Some(recording);
}

/// Gives the player its sink back ([`record`]); what it sent is in the log.
pub(crate) fn stop_recording(player: &mut PlayerData) {
    if let Some(recording) = player.connection.recording.take() {
        player.connection.sink = Arc::clone(&recording.inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use soulshale_base::slot_map::{RawKey, SlotKey};

    /// A sink that keeps the bodies it gets.
    #[derive(Default)]
    struct Kept(Mutex<Vec<Vec<u8>>>);

    impl PacketSink for Kept {
        fn send_body(&self, body: Vec<u8>) -> bool {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(body);
            true
        }
        fn send_shared(&self, packet: &Arc<SharedPacket>) -> bool {
            self.send_body(packet.body().to_vec())
        }
        fn close(&self) {}
        fn is_closed(&self) -> bool {
            false
        }
        fn latency_ms(&self) -> u32 {
            0
        }
    }

    fn bodies(kept: &Kept) -> Vec<Vec<u8>> {
        kept.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    #[test]
    fn nothing_reaches_the_connection_before_the_replay() {
        let kept = Arc::new(Kept::default());
        let id = EntityId::from_raw(RawKey::from_bits(1 << 32 | 3).expect("live key"));
        let mut player = PlayerData::placeholder();
        player.connection.sink = Arc::clone(&kept) as Arc<dyn PacketSink>;
        let log = Arc::new(WalkLog::default());
        record(&mut player, id, &log);
        let held = Arc::clone(&player.connection.sink);
        assert!(player.connection.sink.send_body(vec![1]));
        assert!(player.connection.sink.send_body(vec![2]));
        assert_eq!(bodies(&kept), Vec::<Vec<u8>>::new());
        stop_recording(&mut player);
        for entry in log.close() {
            let Logged::Sent(to, call) = entry else {
                panic!("only sends were logged");
            };
            assert_eq!(to, id);
            call.send(player.connection.sink.as_ref());
        }
        assert_eq!(bodies(&kept), [vec![1], vec![2]]);
        // A clone kept past the round passes on at once instead of losing anything.
        held.send_body(vec![3]);
        player.connection.sink.send_body(vec![4]);
        assert_eq!(bodies(&kept), [vec![1], vec![2], vec![3], vec![4]]);
    }
}
