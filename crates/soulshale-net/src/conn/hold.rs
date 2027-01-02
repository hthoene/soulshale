//! Backpressure: while as many packets or bytes of a player wait for the world as
//! [`crate::NetConfig::inbound_backpressure`] allows, the connection is not read. What the client
//! sends meanwhile waits in the network instead of in the server's memory, in its order.
//!
//! The time held counts neither for the timeouts nor for the rate limits: a keepalive answer that
//! waits in the network counts as in time once it is read, and what gathered there may come at
//! once. Keepalives go out meanwhile, so the client does not time out either.

use super::playing::QUEUE_RETRY;
use super::{Conn, End, Result, Source, handover};
use soulshale_protocol::{Backpressure, InboundSender};
use std::pin::pin;
use std::task::{Context, Poll, Waker};
use tokio::time::Instant;

impl Source {
    /// Whether the client closed the connection; seen without reading what it sent before.
    fn ended(&self) -> bool {
        match self {
            Self::Tcp { read, .. } => {
                let ready = pin!(read.ready(tokio::io::Interest::READABLE));
                let ready = ready.poll(&mut Context::from_waker(Waker::noop()));
                matches!(ready, Poll::Ready(Ok(ready)) if ready.is_read_closed())
            }
            Self::Virtual { rx, .. } => rx.is_closed(),
        }
    }
}

impl Conn {
    /// Waits while the packets in `tx` reach the limits. Ends with the connection, a handover
    /// or the player's session. A client that left or is lost ([`crate::Outbound::is_lost`]) is
    /// read to its end: it sends no more.
    pub(super) async fn hold(&mut self, tx: &InboundSender) -> Result<()> {
        let config = &self.shared.config;
        let Backpressure { packets, bytes } = config.inbound_backpressure;
        let limit = Backpressure {
            // Before the full queue ends the connection.
            packets: packets.min(config.max_inbound_packets),
            bytes,
        };
        if !tx.reaches(limit) || self.source.ended() || self.out.is_lost() {
            return Ok(());
        }
        let since = Instant::now();
        let mut seen = since;
        while tx.reaches(limit) && !self.source.ended() && !self.out.is_lost() {
            tokio::select! {
                () = tokio::time::sleep(QUEUE_RETRY) => {}
                () = handover::detaching(&mut self.detach) => return Err(End::Detach),
            }
            if self.closed_by_server() {
                return Err(End::Closed(None));
            }
            seen = self.excuse_timeouts(seen);
            // The next keepalive; no timeout, as the time stands still for them.
            self.tick()?;
        }
        self.excuse_rates(since);
        Ok(())
    }

    /// The time since `seen` does not count for the timeouts. Returns now.
    fn excuse_timeouts(&mut self, seen: Instant) -> Instant {
        let now = Instant::now();
        let held = now.saturating_duration_since(seen);
        let later = |at: Instant| at.checked_add(held).map_or(now, |at| at.min(now));
        self.last_read = later(self.last_read);
        for (_, sent) in &mut self.keepalive.pending {
            *sent = later(*sent);
        }
        now
    }

    /// What the client may send in the time since `since` may come at once.
    fn excuse_rates(&mut self, since: Instant) {
        self.rate.excuse();
        if let Some(bytes) = &mut self.bytes {
            bytes.excuse();
        }
        let seconds = u32::try_from(since.elapsed().as_secs()).unwrap_or(u32::MAX);
        let packets = self.shared.config.rate_limit.saturating_mul(seconds);
        self.packet_rate.excused = self.packet_rate.excused.saturating_add(packets);
    }
}

#[cfg(test)]
mod tests;
