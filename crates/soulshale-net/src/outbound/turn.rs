//! The turns of the connections on their network thread.

use super::Out;
use soulshale_protocol::Packet;
use std::time::Duration;

/// How long a writer prepares packets (compression, plugins' packet listeners) before the other
/// connections of its network thread have their turn: a join's chunks take tens of milliseconds,
/// and what the other players send would wait for all joining ones.
pub(super) const TURN: Duration = Duration::from_millis(2);

/// The clock is read after this many small messages: reading it takes longer than framing one.
const SMALL_MESSAGES: u32 = 32;
/// A message from this size on may be compressed, which takes time.
const LARGE: usize = 256;

/// A writer's turn on its network thread.
pub(super) struct Turn {
    pub(super) began: soulshale_platform::time::Instant,
    /// [`TURN`] passed since the last write to the socket.
    pub(super) over: bool,
    /// Between `chunk_batch_start` and `chunk_batch_finished`: a client works out how many
    /// chunks it takes per tick from the time between them, so they are not sent apart.
    in_batch: bool,
    /// Small messages since the clock was read.
    small: u32,
}

impl Turn {
    pub(super) fn new() -> Self {
        Self {
            began: soulshale_platform::time::now(),
            over: false,
            in_batch: false,
            small: 0,
        }
    }

    /// The next write is prepared from here.
    pub(super) fn begin(&mut self) {
        self.began = soulshale_platform::time::now();
        self.over = false;
        self.small = SMALL_MESSAGES;
    }

    /// `msg` is the next one to prepare; with `looked_into` listeners or a translation may take
    /// long with it, however small it is.
    pub(super) fn note(&mut self, msg: &Out, looked_into: bool) {
        use soulshale_protocol::packets::play::clientbound::{ChunkBatchFinished, ChunkBatchStart};
        let mut batch_done = false;
        if let Out::Body(body) = msg {
            match soulshale_protocol::Reader::new(body).varint() {
                Ok(ChunkBatchStart::ID) => self.in_batch = true,
                Ok(ChunkBatchFinished::ID) => {
                    self.in_batch = false;
                    batch_done = true;
                }
                _ => {}
            }
        }
        let copied = match msg {
            Out::Body(body) | Out::Untapped(body) | Out::Playing(body) => body.len() < LARGE,
            Out::Shared(packet) => packet.len() < LARGE,
            Out::Run(..) => true,
            _ => false,
        };
        self.small = if copied && !looked_into && !batch_done {
            self.small.saturating_add(1)
        } else {
            SMALL_MESSAGES
        };
    }

    /// Whether to prepare more before the write. Lets the others go first inside a batch of
    /// chunks, too.
    pub(super) async fn goes_on(&mut self) -> bool {
        if self.small < SMALL_MESSAGES {
            return self.in_batch || !self.over;
        }
        self.small = 0;
        let now = self.began.elapsed() >= TURN;
        self.over |= now;
        if now && self.in_batch {
            tokio::task::yield_now().await;
            self.began = soulshale_platform::time::now();
        }
        self.in_batch || !self.over
    }
}
