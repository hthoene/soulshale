//! Flow control towards the server, and the end of a connection to it.
//!
//! A server that reads slower than the client sends fills the connection to it. Then only the
//! client is not read any more: what it sends waits in the network, in its order, while the
//! server's packets go on to the client. Nobody is disconnected for that; a dead server shows by
//! sending nothing.

use std::time::Duration;

use soulshale_protocol::codec::{Decode, Reader};
use soulshale_protocol::packets::play;
use soulshale_protocol::types::Identifier;
use tokio::time::Instant;

use super::{
    C_PLAY_ACK, C_PLAY_COMMAND, C_PLAY_INFO, C_PLAY_KEEPALIVE, C_PLAY_PAYLOAD, C_PLAY_SUGGEST,
    PROXY_KEEPALIVE, Phase, Session, after_id, packet_id,
};
use crate::backend::Backend;
use crate::bungee;
use crate::client::End;

/// Bytes queued for the server from which no more packets of the client are taken.
const MAX_WAITING: usize = 256 * 1024;
/// How often a client that is not read is checked for having left.
pub(super) const LOOK_INTERVAL: Duration = Duration::from_millis(250);
/// How long a switch waits for a server that is behind to take what the client sent to it.
const SETTLE_WAIT: Duration = Duration::from_secs(10);
/// Time a transferred client has to close its connection.
const TRANSFER_WAIT: Duration = Duration::from_secs(10);

impl Session {
    /// Whether the server did not take everything at the last [`Self::flush`].
    pub(super) fn backend_full(&self) -> bool {
        self.backend.as_ref().is_some_and(|b| b.tx.waiting() > 0)
    }

    /// Whether so much waits for the server that nothing may be added.
    pub(super) fn backend_behind(&self) -> bool {
        self.backend
            .as_ref()
            .is_some_and(|b| b.tx.waiting() >= MAX_WAITING)
    }

    /// Writes what is queued: to the server what it takes now, to the client everything. Goes on
    /// with what waited for the server.
    pub(super) async fn flush(&mut self) -> Result<(), End> {
        loop {
            if let Some(b) = self.backend.as_mut()
                && b.tx.write_ready().is_err()
            {
                self.backend_lost(&"connection lost".into())?;
            }
            self.client_tx
                .flush(self.timeout)
                .await
                .map_err(|_| End::Closed)?;
            if self.backend_full() {
                return Ok(());
            }
            if self.phase == Phase::Play && !self.held.is_empty() {
                for data in self.held.take() {
                    self.order(crate::Control::Payload(data))?;
                }
            } else if self.unread {
                self.client_frames()?;
            } else {
                return Ok(());
            }
        }
    }

    /// The player leaves the server for another one; it still gets what was sent to it.
    pub(super) fn part(&mut self) {
        if self.backend_full() {
            self.parted = self.backend.take();
        } else if let Some(b) = self.backend.take() {
            tokio::spawn(b.finish(self.timeout));
        }
    }

    /// After a switch away from a server that was behind: what the client sent before it
    /// acknowledged the switch still goes there. A server that stays behind does not keep the
    /// player for long; the rest is dropped then.
    pub(super) async fn settle(&mut self) -> Result<(), End> {
        let Some(mut old) = self.parted.take() else {
            return Ok(());
        };
        let acknowledged =
            tokio::time::timeout(SETTLE_WAIT, self.relay_rest(&mut old)).await == Ok(true);
        tokio::spawn(old.finish(self.timeout));
        let now = Instant::now();
        self.last_client_read = now;
        self.ack_since = now;
        if acknowledged {
            self.client_packet(C_PLAY_ACK)?;
        }
        // What came behind the acknowledgement.
        self.client_frames()?;
        self.flush().await
    }

    /// The session is over: the server gets everything the client sent, then the end.
    /// `closed`: the client closed the connection, so what it sent before is read to its end.
    pub(super) async fn leave(&mut self, closed: bool) {
        let Some(mut backend) = self.backend.take() else {
            return;
        };
        if closed && self.phase == Phase::Play && self.client_rx.ended() {
            self.relay_rest(&mut backend).await;
        }
        backend.finish(self.timeout).await;
    }

    /// Passes on what the client still sends to a server it leaves, no faster than that reads.
    /// `true` at the client's acknowledgement of a switch, `false` at the end of the connection or
    /// when the server is gone. Cancel-safe.
    async fn relay_rest(&mut self, backend: &mut Backend) -> bool {
        loop {
            while backend.tx.waiting() >= MAX_WAITING {
                if !backend.push(self.timeout).await {
                    return false;
                }
            }
            match self.client_rx.next_frame() {
                Ok(Some(frame)) => {
                    if !self.inbound.add(frame.len()) {
                        return false;
                    }
                    self.scratch.clear();
                    self.scratch.extend_from_slice(frame);
                    match packet_id(&self.scratch) {
                        Ok(C_PLAY_ACK) => return true,
                        // Remembered for the next server, too.
                        Ok(id @ (C_PLAY_INFO | C_PLAY_PAYLOAD)) => {
                            if self.client_packet(id).is_err() {
                                return false;
                            }
                        }
                        _ => {}
                    }
                    if self.last_words() && backend.tx.body(&self.scratch).is_err() {
                        return false;
                    }
                }
                Ok(None) => {
                    if backend.tx.write_ready().is_err() || !self.client_rx.fill().await {
                        return false;
                    }
                    self.inbound.read_at(Instant::now());
                }
                Err(_) => return false,
            }
        }
    }

    /// Whether the packet in `scratch` of a client that left is for the server, not the proxy.
    fn last_words(&self) -> bool {
        let Ok(id) = packet_id(&self.scratch) else {
            return false;
        };
        let mut r = Reader::new(after_id(&self.scratch));
        match id {
            C_PLAY_SUGGEST => false,
            C_PLAY_KEEPALIVE => r.i64().is_ok_and(|k| k != PROXY_KEEPALIVE),
            C_PLAY_PAYLOAD => {
                Identifier::decode(&mut r).is_ok_and(|c| c.as_str() != bungee::CHANNEL)
            }
            C_PLAY_COMMAND => play::serverbound::ChatCommand::decode(&mut r)
                .is_ok_and(|c| !self.proxy_command(&c.command)),
            _ => true,
        }
    }

    /// After the transfer packet: the server sees the player leave now, and the client closes
    /// the connection itself once it reconnects to the new proxy process.
    pub(super) async fn transferred(&mut self) {
        if let Some(p) = self.pending.take() {
            p.task.abort();
        }
        self.part();
        self.next = None;
        if self.client_tx.flush(self.timeout).await.is_err() {
            return;
        }
        let rx = &mut self.client_rx;
        let wait = async {
            while rx.fill().await {
                while let Ok(Some(_)) = rx.next_frame() {}
            }
        };
        let _ = tokio::time::timeout(TRANSFER_WAIT, wait).await;
    }
}
