//! The game's side of a player connection: a sink for clientbound packets.

use std::sync::Arc;

use soulshale_protocol::frame::{encode_body, for_each_body};
use soulshale_protocol::packets::play::clientbound::Disconnect;
use soulshale_protocol::tap::BatchMark;
use soulshale_protocol::text::Component;
use soulshale_protocol::{Packet, SharedGroup, SharedPacket};

/// How a player's connection ended ([`PacketSink::ended`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// The client closed it.
    Closed,
    /// Nothing came from the client any more.
    TimedOut,
    /// The client still sent, but did not answer the keepalive.
    KeepAliveMissed,
    /// Reading from the socket failed.
    Failed,
    /// A packet could not be read; what the client was told.
    Unreadable(Box<Component>),
    /// The client sent too much; what it was told. No kick for the leave event, as on Paper.
    Flooded(Box<Component>),
    /// The server kicked the player for this reason ([`PacketSink::set_kicked`]).
    Kicked(Box<Component>),
}

/// Where a player's clientbound packets go. The network layer implements it for its connections
/// (the game never depends on the network crate); tests implement it in memory. Sends never
/// block; a connection that cannot keep up is closed by the implementation (SEC-17).
pub trait PacketSink: Send + Sync {
    /// Queues an encoded packet body (`id` + fields). Returns `false` if the connection is gone.
    fn send_body(&self, body: Vec<u8>) -> bool;
    /// Queues a packet encoded once for many receivers.
    fn send_shared(&self, packet: &Arc<SharedPacket>) -> bool;
    /// Queues packets that belong together as one entry. The default queues them one by one.
    fn send_group(&self, group: &Arc<SharedGroup>) -> bool {
        group.packets().iter().all(|p| self.send_shared(p))
    }
    /// Whether the connection cannot take more now: its writer waits for the socket (the
    /// link is slower than what was sent) or much is queued for it already. Chunks are held back meanwhile, so the ones sent
    /// next are the nearest at that time. The default never is.
    fn is_congested(&self) -> bool {
        false
    }
    /// The bytes queued for the connection and not written yet, and how many may be before it
    /// is closed. The default takes everything.
    fn backlog(&self) -> (usize, usize) {
        (0, usize::MAX)
    }
    /// Queues many packets as one entry: frames built with
    /// [`soulshale_protocol::frame::encode_frame`] for `threshold`, best the one of
    /// [`PacketSink::frame_threshold`]. The default queues the bodies one by one. Packet
    /// listeners of plugins see a batch's packets per receiver only: whoever encodes them for
    /// many receivers runs the broadcast stage ([`soulshale_protocol::tap::PacketTap::shared`]).
    /// `mark` tells the receiver stage whether it has to look into the batch
    /// ([`soulshale_protocol::tap::PacketTap::batch_mark`]).
    fn send_batch(&self, frames: Vec<u8>, threshold: Option<usize>, mark: BatchMark) -> bool {
        let _ = mark;
        let mut open = true;
        let _ = for_each_body(&frames, threshold, |body| {
            open = self.send_body(body.to_vec());
            Ok(open)
        });
        open
    }

    /// Queues `packets` small packets for many receivers at once: their `frames` for `threshold`
    /// ([`soulshale_protocol::frame::small_frame`]), each of a body below 256 bytes and the
    /// threshold. `false`: nothing was queued, the caller sends the packets one by one. The
    /// default takes none.
    fn send_small_frames(&self, frames: &[u8], packets: u32, threshold: Option<usize>) -> bool {
        let _ = (frames, packets, threshold);
        false
    }

    /// Queues an encoded packet body past the packet listeners of plugins (a packet a plugin
    /// sends itself). The default has no listeners to pass.
    fn send_untapped(&self, body: Vec<u8>) -> bool {
        self.send_body(body)
    }

    /// Feeds a serverbound play packet body into the connection as if the client sent it
    /// (packet listeners, validation and rate limits included; past the listeners with
    /// `skip_listeners`). Returns `false` if the connection is gone, too many fed packets wait,
    /// or the sink has no client to feed.
    fn inject(&self, body: Vec<u8>, skip_listeners: bool) -> bool {
        let _ = (body, skip_listeners);
        false
    }

    /// The compression threshold batches for this sink are best framed with: then they are
    /// written without re-framing.
    fn frame_threshold(&self) -> Option<usize> {
        None
    }

    /// Queues the play `login` packet (encoded body) that starts the game on the client. Before
    /// it, a client has no level and fails on most play packets (`set_time` ends in "Network
    /// Protocol Error"), and Vanilla lists a player only after sending `login`: implementations
    /// for clients drop every packet but `disconnect` until this call. The default sends it.
    fn send_login(&self, body: Vec<u8>) -> bool {
        self.send_body(body)
    }

    /// Asks for the player to go back to configuration (Paper's `reenterConfiguration`):
    /// `holder` keeps it there until it releases the connection; the player's world takes it
    /// out when it next handles its packets ([`Self::reconfigure_requested`]). False when the
    /// sink cannot (no network connection in play). The default cannot.
    fn request_reconfigure(&self, holder: u32) -> bool {
        let _ = holder;
        false
    }
    /// Whether the player is to go back to configuration.
    fn reconfigure_requested(&self) -> bool {
        false
    }
    /// Sends `start_configuration` once the world took the player out (`switchToConfig`):
    /// nothing sent through the sink reaches the client after it, and the connection stays
    /// open for the configuration and the next join.
    fn start_configuration(&self) {}

    /// Writes what is queued. The world calls this once per tick after the tick's packets;
    /// a sink may hold packets back until then (one write per tick). The default does nothing.
    fn flush(&self) {}
    /// Flushes what is queued and closes the connection.
    fn close(&self);
    /// Whether the connection is closed.
    fn is_closed(&self) -> bool;
    /// Whether it is closed only because nothing reaches the client any more: what the client
    /// sent before still comes, and the player leaves once its inbound queue ends.
    fn is_lost(&self) -> bool {
        false
    }
    /// How the connection ended without the world closing it.
    fn ended(&self) -> Ended {
        Ended::Closed
    }
    /// The server kicks the player for `reason`: from now on [`Self::ended`] says so. Called
    /// before the connection closes. The default does not keep it.
    fn set_kicked(&self, _reason: &Component) {}
    /// The smoothed keepalive round trip in milliseconds.
    fn latency_ms(&self) -> u32;
    /// The oldest packet body a connection without a client keeps for the plugin that holds
    /// its player (the motion of its own entity); `None` when none is left or it keeps none.
    fn take_kept(&self) -> Option<Vec<u8>> {
        None
    }
}

/// Sends `packets`, which belong together, to each of `sinks`: nothing another thread sends gets
/// between them, as with Vanilla's `ClientboundBundlePacket`.
pub fn send_together<'a>(
    sinks: impl IntoIterator<Item = &'a Arc<dyn PacketSink>>,
    packets: &[Arc<SharedPacket>],
) {
    let mut group = None;
    for sink in sinks {
        match packets {
            [] => return,
            [packet] => sink.send_shared(packet),
            _ => sink.send_group(group.get_or_insert_with(|| SharedGroup::new(packets))),
        };
    }
}

impl dyn PacketSink + '_ {
    /// Encodes and queues a packet.
    pub fn send<P: Packet>(&self, packet: &P) -> bool {
        self.send_body(encode_body(packet))
    }

    /// Sends the play `disconnect` packet and closes the connection: the leave event says that
    /// the player was kicked.
    pub fn kick(&self, reason: Component) {
        self.set_kicked(&reason);
        self.send(&Disconnect { reason });
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// The packets of each entry queued.
    #[derive(Default)]
    struct Entries(Mutex<Vec<usize>>);

    impl Entries {
        fn add(&self, packets: usize) -> bool {
            if let Ok(mut entries) = self.0.lock() {
                entries.push(packets);
            }
            true
        }
    }

    impl PacketSink for Entries {
        fn send_body(&self, _: Vec<u8>) -> bool {
            self.add(1)
        }
        fn send_shared(&self, _: &Arc<SharedPacket>) -> bool {
            self.add(1)
        }
        fn send_group(&self, group: &Arc<SharedGroup>) -> bool {
            self.add(group.packets().len())
        }
        fn close(&self) {}
        fn is_closed(&self) -> bool {
            false
        }
        fn latency_ms(&self) -> u32 {
            0
        }
    }

    /// A bundle is one entry of each receiver's queue, also of a single receiver: no packet of
    /// another thread gets into it.
    #[test]
    fn a_bundle_stays_together_for_any_number_of_receivers() {
        let packets: Vec<_> = (0..4)
            .map(|id| Arc::new(SharedPacket::new(vec![id])))
            .collect();
        for receivers in [1, 2] {
            let entries: Vec<_> = (0..receivers)
                .map(|_| Arc::new(Entries::default()))
                .collect();
            let sinks: Vec<Arc<dyn PacketSink>> = entries
                .iter()
                .map(|e| Arc::clone(e) as Arc<dyn PacketSink>)
                .collect();
            send_together(&sinks, &packets);
            send_together(&sinks, &packets[..1]);
            for entry in &entries {
                assert_eq!(entry.0.lock().map(|e| e.clone()).ok(), Some(vec![4, 1]));
            }
        }
    }
}
