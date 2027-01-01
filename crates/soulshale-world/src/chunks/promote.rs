//! Chunks that became full going live (`ChunkHolder` → `LevelChunk`): their stored ticks join
//! the world's queues once they tick, their post-processing waits for the neighbours.

use std::sync::Arc;

use soulshale_base::ChunkPos;

use super::{BLOCK_TICKING_LEVEL, Chunks, FULL_LEVEL};

impl Chunks {
    /// Makes a chunk that just became full live: its stored ticks move into the world's tick
    /// queues (and the chunk is saved again for them) and its post-processing marks wait for
    /// its neighbours.
    pub(super) fn go_live(&mut self, pos: ChunkPos) {
        // The chunk itself may tick now, or one that waited for it as a neighbour.
        let ticks = |x, z| {
            let holder = self.holders.get(&ChunkPos::new(pos.x + x, pos.z + z));
            holder.is_some_and(|holder| holder.level <= BLOCK_TICKING_LEVEL)
        };
        if (-1..=1).any(|z| (-1..=1).any(|x| ticks(x, z))) {
            self.may_start_ticking();
        }
        if let Some(holder) = self.holders.holder_mut(pos) {
            holder.unpromoted = holder.level > FULL_LEVEL;
            if holder.unpromoted {
                return;
            }
        }
        let Some(chunk) = self.holders.holder_mut(pos).and_then(|h| h.chunk.as_mut()) else {
            return;
        };
        let chunk = Arc::make_mut(chunk);
        self.visibility_check.push(pos);
        let blocks = std::mem::take(&mut chunk.block_ticks);
        let fluids = std::mem::take(&mut chunk.fluid_ticks);
        if !chunk.post_processing.is_empty() || chunk.upgrade_pending {
            self.post_process.push(pos);
        }
        self.promoted.push(pos);
        self.waste.made_full += 1;
        // Stored ticks hold delays relative to the save and stay pending until the chunk ticks;
        // the next save writes them anew, even if nothing else changes (the new `LevelChunk` is
        // unsaved).
        let ticks = !blocks.is_empty() || !fluids.is_empty();
        self.block_ticks.add_container(pos, blocks);
        self.fluid_ticks.add_container(pos, fluids);
        if ticks {
            self.unpack_ticks.push(pos);
            self.mark_dirty(pos);
        }
    }

    /// `ChunkMap.prepareTickingChunk` → `startTickingChunk`: the stored ticks of chunks that
    /// started ticking join the world's queues at the current game time, in the order the
    /// chunks became full.
    pub(super) fn start_ticking(&mut self) {
        if self.defer_ticking {
            return;
        }
        for pos in self.unpack_ticks.take_due() {
            if self.is_ticking_chunk(pos) {
                self.start_ticking_chunk(pos);
            }
        }
    }

    /// A chunk that waits for block ticking may have reached it: its level or its last missing
    /// neighbour is there.
    pub(super) fn may_start_ticking(&mut self) {
        self.post_process.may_start = true;
        self.unpack_ticks.may_start = true;
    }

    /// Vanilla's `runDistanceManagerUpdates` between ticks: the chunks take the levels of the
    /// tickets moved since the last [`Chunks::tick`], and those that start ticking with them
    /// have their stored ticks join the queues at the current game time, before the next tick
    /// runs them (#774). Loading and generation wait for the next [`Chunks::tick`].
    pub fn apply_tickets_between_ticks(&mut self) {
        self.with_system(|system, world| world.apply_level_changes(system));
        self.start_ticking();
        self.check_visibility(false);
    }

    /// Whether chunks wait for [`Chunks::apply_tickets_between_ticks`] to take their levels: a
    /// ticket moved, or the generation of a chunk that started now needs the chunks around it.
    pub fn levels_wait(&self) -> bool {
        !self.level_changes.is_empty()
    }

    /// Whether a chunk that became live since the start of the last [`Chunks::tick`] was
    /// generated then rather than loaded (plugins' `ChunkLoadEvent.isNewChunk`).
    pub fn generated_now(&self, pos: ChunkPos) -> bool {
        self.generated_full.contains(&pos)
    }

    /// Chunks that became live since the last call (the game loads their block entities).
    pub fn take_promoted(&mut self, out: &mut Vec<ChunkPos>) {
        out.append(&mut self.promoted);
    }

    /// Live chunks that got blocks with a block entity, but not the block entities, from the
    /// generation of the chunks next to them since the last call.
    pub fn take_patched(&mut self) -> Vec<ChunkPos> {
        std::mem::take(&mut self.patched)
    }

    /// Whether the chunk became live since the last [`Chunks::take_promoted`]: the game has not
    /// loaded its block entities yet.
    pub fn awaits_block_entities(&self, pos: ChunkPos) -> bool {
        self.promoted.contains(&pos)
    }

    /// The chunks that may have become ready to be sent ([`Chunks::is_ready_to_send`], or
    /// full with `fast-view-fill`) since the last call: every chunk that was not ready at the
    /// last call and is now is among them (or `all` is set). The players' chunk sending
    /// checks only these and the chunks that entered a view.
    pub fn take_ready_changes(&mut self, out: &mut super::ReadyChanges) {
        self.ready.take(out);
    }

    /// The chunks [`Self::take_ready_changes`] would give now, unsorted and with duplicates;
    /// `None` when any chunk may have become ready. Leaves them for the take.
    pub fn peek_ready_changes(&self) -> Option<&[ChunkPos]> {
        self.ready.peek()
    }

    /// Test harnesses (the scenario recorder's settle of a snapshot): while set, chunks that
    /// reach block ticking neither unpack their stored ticks nor post-process their
    /// generation; [`Self::ticking_starts`] lists them for doing both one chunk after another
    /// in a fixed order. Vanilla does both in one main thread task per chunk
    /// (`ChunkMap.prepareTickingChunk`), in an order that follows its loading threads.
    pub fn set_defer_ticking(&mut self, defer: bool) {
        self.defer_ticking = defer;
        self.may_start_ticking();
    }

    /// The chunks that tick and wait for their post-processing or the unpacking of their
    /// stored ticks, by x, then z ([`Self::set_defer_ticking`]).
    pub fn ticking_starts(&self) -> Vec<ChunkPos> {
        let mut out: Vec<ChunkPos> = self
            .post_process
            .iter()
            .chain(self.unpack_ticks.iter())
            .filter(|&pos| self.is_ticking_chunk(pos))
            .collect();
        out.sort_unstable_by_key(|pos| (pos.x, pos.z));
        out.dedup();
        out
    }

    /// `LevelChunk.unpackTicks` of one of [`Self::ticking_starts`]: its stored ticks join the
    /// queues at the current game time.
    pub fn start_ticking_chunk(&mut self, pos: ChunkPos) {
        if !self.unpack_ticks.remove(pos) {
            return;
        }
        self.block_ticks.unpack(pos, self.game_time);
        self.fluid_ticks.unpack(pos, self.game_time);
    }
}
