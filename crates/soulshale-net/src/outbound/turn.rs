//! The turns of the connections on their network thread.

use super::Out;
use soulshale_protocol::Packet;
use std::time::Duration;

/// How long a writer prepares packets (compression, plugins' packet listeners) before the other
/// connections of its network thread have their turn: a join's chunks take tens of milliseconds,
/// and what the other players send would wait for all joining ones.
pub(super) const TURN: Duration = Duration::from_millis(2);

/// A writer's turn on its network thread.
pub(super) struct Turn {
    pub(super) began: soulshale_platform::time::Instant,
    /// [`TURN`] passed since the last write to the socket.
    pub(super) over: bool,
    /// Between `chunk_batch_start` and `chunk_batch_finished`: a client works out how many
    /// chunks it takes per tick from the time between them, so they are not sent apart.
    in_batch: bool,
}

impl Turn {
    pub(super) fn new() -> Self {
        Self {
            began: soulshale_platform::time::now(),
            over: false,
            in_batch: false,
        }
    }

    /// The next write is prepared from here.
    pub(super) fn begin(&mut self) {
        self.began = soulshale_platform::time::now();
        self.over = false;
    }

    /// `msg` is the next one to prepare.
    pub(super) fn note(&mut self, msg: &Out) {
        use soulshale_protocol::packets::play::clientbound::{ChunkBatchFinished, ChunkBatchStart};
        if let Out::Body(body) = msg {
            match soulshale_protocol::Reader::new(body).varint() {
                Ok(ChunkBatchStart::ID) => self.in_batch = true,
                Ok(ChunkBatchFinished::ID) => self.in_batch = false,
                _ => {}
            }
        }
    }

    /// Whether to prepare more before the write. Lets the others go first inside a batch of
    /// chunks, too.
    pub(super) async fn goes_on(&mut self) -> bool {
        let now = self.began.elapsed() >= TURN;
        self.over |= now;
        if now && self.in_batch {
            tokio::task::yield_now().await;
            self.began = soulshale_platform::time::now();
        }
        self.in_batch || !self.over
    }
}
