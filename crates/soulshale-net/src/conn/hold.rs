//! Backpressure (`inbound-backpressure-*`): while the world has the limit of a player's packets
//! waiting, the connection is not read. The client's further packets wait in the network (TCP
//! flow control) instead of in the server's memory; none is lost or reordered. Only a server
//! far behind its tick rate holds a connection: the world takes up to a tick budget of every
//! player's packets each tick, more than the limits let wait.
//!
//! The time held does not count for the read and keepalive timeouts: a keepalive answer that
//! waits in the network is read once the world took packets. Keepalives are still sent while
//! held. A client that got nothing from the server for [`SILENCE`] (a world that stopped
//! ticking) would time out on its own, so the connection is then read on until the answer to
//! the pending keepalive came, with the queue bounded by `max-inbound-packets` as without
//! backpressure.

use super::{Conn, End, Result, Source, evicted, handover};
use soulshale_protocol::InboundSender;
use tokio::time::Instant;

/// How long a held client may get nothing from the server before the connection is read
/// until its keepalive answer: well below a client's 30 s read timeout, with the next
/// keepalive sent right after the answer.
const SILENCE: std::time::Duration = std::time::Duration::from_secs(10);

/// Receive buffer of a connection once it was held (the system doubles it): what the client
/// sends meanwhile waits in its own memory, not the server's.
const HELD_RECEIVE_BUFFER: u32 = 16 * 1024;

/// The backpressure state of a connection.
#[derive(Debug, Default)]
pub(super) struct Held {
    /// The body size of the packet received last, counted when it is queued.
    pub(super) received: usize,
    /// The receive buffer was made small at the first hold.
    small_buffer: bool,
    /// The client got nothing for [`SILENCE`] while held: read on until the pending keepalive
    /// is answered.
    read_through: bool,
}

impl Conn {
    /// Waits, without reading the connection, while the packets in `tx` reach the
    /// backpressure limits; nothing when they do not.
    pub(super) async fn hold(&mut self, tx: &InboundSender) -> Result<()> {
        if !tx.holds() || (self.held.read_through && self.keepalive.pending.is_some()) {
            return Ok(());
        }
        self.held.read_through = false;
        if !self.held.small_buffer {
            self.held.small_buffer = true;
            if let Source::Tcp { read, .. } = &self.source {
                let _ = soulshale_platform::net::limit_unread(read.as_ref(), HELD_RECEIVE_BUFFER);
            }
        }
        let since = Instant::now();
        let sent = self.out.sent_log();
        let mut written = (sent.written(), since);
        let result = loop {
            let mut wake = written.1.checked_add(SILENCE).unwrap_or(since);
            if self.keepalive.pending.is_none() && self.keepalive.next > Instant::now() {
                wake = wake.min(self.keepalive.next);
            }
            tokio::select! {
                () = tx.room() => break Ok(()),
                () = tokio::time::sleep_until(wake) => {
                    let now = Instant::now();
                    if let Err(e) = self.keepalive_tick(now, false) {
                        break Err(e);
                    }
                    if sent.written() != written.0 {
                        written = (sent.written(), now);
                    } else if self.keepalive.pending.is_some()
                        && now.saturating_duration_since(written.1) >= SILENCE
                    {
                        self.held.read_through = true;
                        break Ok(());
                    }
                }
                () = evicted(self.guard.as_ref()) => break Err(End::Timeout),
                () = handover::detaching(&mut self.detach) => break Err(End::Detach),
            }
        };
        self.excuse(since);
        result
    }

    /// The time since `since` does not count for the read timeout and the pending keepalive.
    fn excuse(&mut self, since: Instant) {
        let now = Instant::now();
        let held = now.saturating_duration_since(since);
        self.last_read = self.last_read.checked_add(held).unwrap_or(now).min(now);
        if let Some((_, sent)) = &mut self.keepalive.pending {
            let waited = now.saturating_duration_since((*sent).max(since));
            *sent = sent.checked_add(waited).unwrap_or(now).min(now);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects,
        reason = "a test may unwrap, index and compute with what it built"
    )]

    use soulshale_protocol::client::TestClient;
    use soulshale_protocol::packets::handshake::Intent;
    use soulshale_protocol::packets::play::{clientbound, serverbound};
    use soulshale_protocol::sets::{ClientboundPlay, ServerboundPlay};
    use soulshale_protocol::{Hold, Inbound};
    use std::time::{Duration, Instant};

    const SENT: u64 = 40;
    const KEEPALIVE: Duration = Duration::from_millis(300);

    /// What the world took of a client that sent [`SENT`] packets at once while the world
    /// took nothing for several keepalive intervals, then everything every 200 ms; and
    /// whether the client was disconnected.
    fn world_late(hold: Hold) -> (Vec<Vec<Inbound>>, bool) {
        let config = crate::NetConfig {
            bind: ([127, 0, 0, 1], 0).into(),
            online_mode: false,
            keepalive_interval: KEEPALIVE,
            inbound_backpressure: hold,
            ..crate::NetConfig::default()
        };
        let tags = soulshale_protocol::packets::configuration::clientbound::UpdateTags {
            registries: Vec::new(),
        };
        let configuration = crate::ConfigurationData::new(Vec::new(), Vec::new(), &[], &[], &tags);
        let (network, arrivals) =
            crate::Network::start(config, &crate::StatusInfo::default(), configuration, None)
                .expect("start");
        let addr = network.local_addr();
        let world = soulshale_platform::thread::named("world".into()).spawn(move || {
            arrivals.logins.recv().expect("login").admit(false);
            let joined = arrivals.joins.recv().expect("join");
            // The game's first packet starts the play keepalives.
            joined.outbound.send(&clientbound::PongResponse { time: 0 });
            std::thread::sleep(KEEPALIVE * 4);
            let mut takes = Vec::new();
            let end = Instant::now() + Duration::from_secs(2);
            while Instant::now() < end {
                let mut taken = Vec::new();
                let _ = joined.inbound.take(usize::MAX, &mut taken);
                if !taken.is_empty() {
                    takes.push(taken);
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            (takes, joined.outbound.is_closed())
        });
        let world = world.expect("world thread");
        let stream = std::net::TcpStream::connect(addr).expect("connect");
        let mut client = TestClient::new(stream);
        client
            .handshake("localhost", addr.port(), Intent::Login)
            .unwrap();
        client.login("Held", None).unwrap();
        client.configure().unwrap();
        for _ in 0..SENT {
            client.send(&serverbound::ClientTickEnd).unwrap();
        }
        client
            .stream_mut()
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let mut disconnected = false;
        let end = Instant::now() + KEEPALIVE * 4 + Duration::from_secs(2);
        while Instant::now() < end && !disconnected {
            match client.recv_raw() {
                Ok(body) => match ClientboundPlay::decode(&body) {
                    Ok(ClientboundPlay::KeepAlive(k)) => {
                        client.send(&serverbound::KeepAlive { id: k.id }).unwrap();
                    }
                    Ok(ClientboundPlay::Disconnect(_)) => disconnected = true,
                    _ => {}
                },
                Err(soulshale_protocol::client::ClientError::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => disconnected = true,
            }
        }
        let (takes, closed) = world.join().expect("world");
        network.shutdown();
        (takes, disconnected || closed)
    }

    fn check_all_in_order(takes: &[Vec<Inbound>]) {
        let all: Vec<_> = takes.iter().flatten().collect();
        assert_eq!(all.len(), usize::try_from(SENT).unwrap(), "none lost");
        for (i, inbound) in all.iter().enumerate() {
            assert_eq!(inbound.seq, u64::try_from(i).unwrap() + 1, "in order");
            assert!(matches!(inbound.packet, ServerboundPlay::ClientTickEnd(_)));
        }
    }

    /// A held connection: at most the limit waits, nothing is lost or reordered, and the
    /// keepalive answer that waited behind the held packets for longer than the keepalive
    /// interval does not time the client out.
    #[test]
    fn held_connection_loses_nothing_and_does_not_time_out() {
        let (takes, disconnected) = world_late(Hold {
            packets: 8,
            bytes: 0,
        });
        assert!(!disconnected, "the client was disconnected");
        assert_eq!(takes[0].len(), 8, "{:?}", takes.iter().map(Vec::len));
        assert!(takes.iter().all(|t| t.len() <= 8));
        check_all_in_order(&takes);
    }

    /// Without backpressure everything the client sent waits for the world, as before.
    #[test]
    fn without_backpressure_all_packets_wait() {
        let (takes, disconnected) = world_late(Hold::default());
        assert!(!disconnected, "the client was disconnected");
        assert_eq!(takes[0].len(), usize::try_from(SENT).unwrap());
        check_all_in_order(&takes);
    }
}
