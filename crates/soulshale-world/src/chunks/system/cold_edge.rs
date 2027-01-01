//! Cold chunks below full (#298): the ring around the full chunks of a view waits lit but without
//! light of its own for as long as the view stays, and nothing reads it. It is packed like a full
//! chunk that does not tick.

use std::sync::Arc;

use soulshale_base::ChunkPos;
use soulshale_chunk::{ChunkStatus, ColdCodec};

use super::cold::{self, Slot};
use super::{ChunkSystem, MAX_LEVEL, ProtoHolder, SystemDone, required_status};
use crate::chunks::order::job_priority;

impl ProtoHolder {
    /// Whether the chunk is cold: no job works on it and its level asks for no more than it has.
    /// Not before its light is initialised: such a chunk only waits for a chunk that is generated
    /// now, and goes when that is done. A refused one has nothing to pack.
    fn is_cold(&self) -> bool {
        let needed = required_status(self.level).max(Some(ChunkStatus::InitializeLight));
        self.level <= MAX_LEVEL && !self.busy && !self.refused && self.status() >= needed
    }
}

impl ChunkSystem {
    /// A chunk may have become cold, or was unpacked: it is packed once it stayed cold for
    /// `cold-after` ticks.
    pub(super) fn note_cold(&mut self, pos: ChunkPos, tick: u64) {
        if self.settings.cold_chunks.is_none() {
            return;
        }
        if let Some(holder) = self.protos.get_mut(&pos)
            && !holder.chunk.is_cold()
            && holder.is_cold()
        {
            holder.warm_since = tick;
            self.cold
                .due
                .push_back((tick + self.settings.cold_after, pos));
        }
    }

    /// Makes the chunks read since they were packed live again, and starts the jobs that pack the
    /// chunks cold for long enough.
    pub(in crate::chunks) fn run_cold(&mut self, codec: ColdCodec, tick: u64) {
        let mut thawed = Vec::new();
        self.cold.thawed.take(&mut thawed);
        for pos in thawed {
            if let Some(holder) = self.protos.get_mut(&pos) {
                holder.chunk.settle();
            }
            self.note_cold(pos, tick);
        }
        while let Some(pos) = self.cold.next(tick) {
            let Some(holder) = self.protos.get_mut(&pos) else {
                continue;
            };
            if holder.packing
                || holder.warm_since + self.settings.cold_after > tick
                || !holder.is_cold()
            {
                continue;
            }
            let Slot::Live(chunk) = &holder.chunk else {
                continue;
            };
            if Arc::strong_count(chunk) > 1 {
                // A job or a save holds it: try again in a second.
                self.cold.due.push_back((tick + 20, pos));
                continue;
            }
            let chunk = Arc::clone(chunk);
            holder.packing = true;
            let tx = self.done_tx.clone();
            self.slots.executor.spawn(
                job_priority(MAX_LEVEL + 1, MAX_LEVEL + 1, 0),
                Box::new(move || tx.send(SystemDone::Packed(cold::pack(chunk, codec)))),
            );
        }
    }

    /// Packs a chunk with what its job made, if it is still cold and unchanged.
    pub(super) fn apply_packed(&mut self, packed: cold::Packed, tick: u64) {
        let pos = packed.chunk.pos;
        let Some(holder) = self.protos.get_mut(&pos) else {
            return;
        };
        holder.packing = false;
        if holder.is_cold() && !holder.chunk.freeze(packed, &self.cold.thawed) {
            // Changed or shared meanwhile: it is packed again later.
            self.cold
                .due
                .push_back((tick + self.settings.cold_after, pos));
        }
    }
}
