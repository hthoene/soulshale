//! What a session sends: packets gathered into batches, large ones shared with other players.

use std::sync::Arc;

use super::{Link, Phase, Session};
use crate::batch;
use crate::packets::id;
use crate::shared_batch::Key;

/// Plain bytes after which a batch goes out: chunks that arrive together fill several.
const BATCH: usize = 256 << 10;
/// Largest batch buffer a session keeps for its next packets.
const KEPT_BATCH: usize = 32 << 10;
/// Lists from this size on are worth looking up in the shared batches.
const SHARED_MIN: usize = 4 << 10;

impl Session {
    pub(super) fn send(&mut self, packet: u32, body: &[u8]) {
        self.send_keyed(packet, body, None);
    }

    /// Sends a packet; with a `key` ([`SharedBatches`](crate::shared_batch::SharedBatches)) it
    /// goes out in a batch of its own, compressed once for every player who gets the same one.
    pub(super) fn send_keyed(&mut self, packet: u32, body: &[u8], key: Option<Key>) {
        if self.done {
            return;
        }
        if self.phase == Phase::Joining
            && packet != id::DISCONNECT
            && self.world.as_ref().is_none_or(|w| !w.started)
        {
            self.held_bytes = self.held_bytes.saturating_add(body.len());
            if self.held_bytes > self.shared.config.raknet.max_send_queue {
                self.close_silently("too much data before the start of the game");
                return;
            }
            self.held.push((packet, body.to_vec()));
            self.held_chunks.extend(key);
            return;
        }
        self.sent_ids.push(packet);
        self.dump_packet(crate::dump::CLIENTBOUND, packet, body);
        let same_for_others = body.len() >= SHARED_MIN
            && matches!(
                packet,
                id::ITEM_REGISTRY
                    | id::BIOME_DEFINITION_LIST
                    | id::AVAILABLE_ACTOR_IDENTIFIERS
                    | id::CREATIVE_CONTENT
                    | id::CRAFTING_DATA
                    | id::PLAYER_LIST
            );
        let batches = Arc::clone(&self.shared.batches);
        let key = key.or_else(|| same_for_others.then(|| batches.key(packet, body)));
        if let Some(key) = key.filter(|_| self.sharing.is_some())
            && let Some(batch) = batches.get(key, || {
                let mut plain = Vec::with_capacity(body.len().saturating_add(16));
                batch::push_packet(&mut plain, packet, body);
                self.codec.compress(&plain)
            })
        {
            self.flush_batch();
            let payload = self.codec.seal(batch.to_vec());
            self.send_batch(&payload);
            return;
        }
        batch::push_packet(&mut self.batch, packet, body);
        if self.batch.len() >= self.shared.config.max_batch_size.min(BATCH) {
            self.flush_batch();
        }
    }

    pub(super) fn dump_packet(&mut self, kind: u8, packet: u32, body: &[u8]) {
        if let Some(d) = &mut self.dump
            && !d.record(kind, packet, body)
        {
            self.dump = None;
        }
    }

    /// Encodes the pending packets as one batch.
    pub(super) fn flush_batch(&mut self) {
        if self.batch.is_empty() {
            return;
        }
        let mut batch = std::mem::take(&mut self.batch);
        let payload = self.codec.encode(&batch);
        if batch.capacity() <= KEPT_BATCH {
            batch.clear();
            self.batch = batch;
        }
        self.send_batch(&payload);
    }

    /// Sends one packet right away in a batch of its own that is not compressed: for data that
    /// is compressed already.
    pub(super) fn send_stored(&mut self, packet: u32, body: &[u8]) {
        self.flush_batch();
        self.sent_ids.push(packet);
        // Only its id goes to the dump: the data would fill it.
        self.dump_packet(crate::dump::CLIENTBOUND, packet, &[]);
        let mut batch = Vec::with_capacity(body.len().saturating_add(16));
        batch::push_packet(&mut batch, packet, body);
        let payload = self.codec.encode_stored(&batch);
        self.send_batch(&payload);
    }

    pub(super) fn send_batch(&mut self, payload: &[u8]) {
        let overloaded = match &mut self.link {
            Link::Rak(rak) => {
                rak.send_game(payload);
                rak.overloaded()
            }
            Link::Net(net) => {
                net.send_game(payload);
                net.overloaded(self.shared.config.raknet.max_send_queue)
            }
        };
        if overloaded && self.closing.is_none() {
            self.close_silently("the client does not keep up with the data sent");
        }
    }
}
