//! Block access, block changes, post-processing and light changes.
#![allow(
    clippy::cast_possible_truncation,
    reason = "section-relative coordinates are below 16"
)]

#[allow(clippy::wildcard_imports, reason = "moved out of the parent module")]
use super::*;
use soulshale_base::SectionPos;
use soulshale_chunk::SectionWrite;
use soulshale_chunk::light::{borrowed_layers, unkept_layers};
use soulshale_chunk::packet::SectionMask;

/// The 3 x 3 chunks around `pos`.
fn around(pos: ChunkPos) -> impl Iterator<Item = ChunkPos> {
    (-1..=1).flat_map(move |dz| (-1..=1).map(move |dx| ChunkPos::new(pos.x + dx, pos.z + dz)))
}

/// The most chunks of a world that wait for [`Chunks::relight_chunks`] at once: each is a full
/// light computation, and a flushing save and the stop wait for them.
pub const MAX_RELIGHT_CHUNKS: usize = 1024;

/// Why [`Chunks::relight_chunks`] did nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelightRefused {
    /// The world's light engine cannot light chunks from the blocks alone.
    Unsupported,
    /// One of the chunks is not loaded.
    NotLoaded,
    /// More than [`MAX_RELIGHT_CHUNKS`] would wait.
    Limit,
}

/// Reads of many scattered blocks ([`Chunks::block_reader`]) with one map lookup per chunk while
/// the blocks lie within 4 x 4 chunks, in any order.
#[derive(Debug)]
pub struct BlockReader<'a> {
    chunks: &'a Chunks,
    recent: [Option<(ChunkPos, Option<&'a ProtoChunk>)>; 16],
}

impl BlockReader<'_> {
    /// [`Chunks::accessible_block`].
    #[inline]
    pub fn block(&mut self, pos: BlockPos) -> Option<BlockStateId> {
        let chunk_pos = pos.chunk();
        let slot = ((chunk_pos.x & 3) | (chunk_pos.z & 3) << 2).cast_unsigned() as usize;
        let chunk = match self.recent[slot] {
            Some((at, chunk)) if at == chunk_pos => chunk,
            _ => {
                let chunk = self.chunks.read_accessible(chunk_pos);
                self.recent[slot] = Some((chunk_pos, chunk));
                chunk
            }
        };
        holders::chunk_block(&chunk?.chunk, pos)
    }
}

impl Chunks {
    /// A reader of many scattered blocks.
    pub fn block_reader(&self) -> BlockReader<'_> {
        BlockReader {
            chunks: self,
            recent: [None; 16],
        }
    }

    /// The chunk of a read ([`Chunks::accessible_block`]); `None` if it is not accessible.
    #[inline]
    fn read_accessible(&self, chunk_pos: ChunkPos) -> Option<&ProtoChunk> {
        let holder = self.holders.get(&chunk_pos)?;
        if !holder.accessible {
            return None;
        }
        let chunk = holder.chunk.as_ref()?;
        if holder.level <= FULL_LEVEL {
            self.holders.stamp(holder);
            self.note_read(chunk_pos);
        }
        Some(chunk)
    }

    /// A full chunk.
    #[inline]
    pub fn chunk(&self, pos: ChunkPos) -> Option<&Arc<ProtoChunk>> {
        self.holders.get(&pos).and_then(|h| h.chunk.as_ref())
    }

    /// Prefetch hint ahead of a loop over chunks, in stages a few chunks apart: stage 0 starts
    /// loading the chunk (its holder is read now), stage 1 its list of sections, stage 2 the
    /// sections that may tick randomly; stage 3 (natural spawning) the whole list of sections
    /// and the `WORLD_SURFACE` heightmap. No effect on anything but the caches.
    #[inline]
    pub fn prefetch(&self, pos: ChunkPos, stage: u8) {
        let Some(c) = self.holders.get(&pos).and_then(|h| h.chunk.live()) else {
            return;
        };
        match stage {
            0 => soulshale_base::prefetch::read(&raw const c.chunk),
            1 => c.chunk.prefetch_sections(),
            2 => c.chunk.prefetch_ticking_sections(),
            _ => c
                .chunk
                .prefetch_sections_and(soulshale_chunk::heightmap::HeightmapKind::WorldSurface),
        }
    }

    /// `ChunkAccess.getInhabitedTime` of a full chunk.
    pub fn inhabited_time(&self, pos: ChunkPos) -> Option<i64> {
        let holder = self.holders.get(&pos)?;
        let chunk = holder.chunk.meta()?;
        Some(chunk.inhabited_time.saturating_add(holder.inhabited))
    }

    /// `ChunkAccess.incrementInhabitedTime` of a full chunk. Like Vanilla it does not mark the
    /// chunk unsaved.
    pub fn increment_inhabited_time(&mut self, pos: ChunkPos) {
        self.holders.add_inhabited(pos);
    }

    /// [`Self::increment_inhabited_time`] if `pos` is a ticking chunk
    /// ([`Self::is_ticking_chunk`]), in one lookup; whether it is.
    pub fn inhabit_ticking_chunk(&mut self, pos: ChunkPos) -> bool {
        self.holders.add_inhabited_ticking(pos, false)
    }

    /// [`Self::increment_inhabited_time`] if scheduled ticks run in `pos`
    /// ([`Self::is_block_ticking`]). `simulated`: known to be within
    /// [`Self::block_ticking_reach`], which saves a lookup.
    pub fn inhabit_block_ticking(&mut self, pos: ChunkPos, simulated: bool) {
        if simulated || self.simulation.level(pos) <= super::BLOCK_TICKING_LEVEL {
            self.holders.add_inhabited_ticking(pos, true);
        }
    }

    /// Chunks around `pos` that are block ticking by simulation distance for certain, from its
    /// level alone (levels rise by at most one per chunk); negative for none.
    pub fn block_ticking_reach(&self, pos: ChunkPos) -> i32 {
        i32::from(super::BLOCK_TICKING_LEVEL) - i32::from(self.simulation.level(pos))
    }

    /// The block state at `pos`, `None` outside full chunks and the build height. This is
    /// the world thread's read (`getBlockState`): it keeps a synchronous load's `unknown`
    /// ticket alive. Reads that Vanilla does without tickets (collisions, path finding) use
    /// [`Chunks::view`]. Any thread may read through it ([`Chunks::unknown`]).
    #[inline(always)]
    pub fn block(&self, pos: BlockPos) -> Option<BlockStateId> {
        if self.reads_are_pure() {
            return self.holders.full_block::<true>(pos).map(|(state, _)| state);
        }
        self.tracked_block(pos)
    }

    /// [`Chunks::block`] while a ticket was not read yet: the cached section read of the
    /// untracked path, then the ticket (a spawn chunk's `unknown` ticket lives on while mobs
    /// read it, #422). A read outside the build height touches no chunk (`getBlockState`
    /// returns void air first).
    #[cold]
    #[inline(never)]
    pub(super) fn tracked_block(&self, pos: BlockPos) -> Option<BlockStateId> {
        let (state, loaded_now) = self.holders.full_block::<true>(pos)?;
        if loaded_now {
            self.mark_read(pos.chunk());
        }
        Some(state)
    }

    /// [`Chunks::load_now`] and [`Chunks::block`] in one read: the block state at `pos` if
    /// its chunk needs no load (full, level up to full) and reads are pure, so both have no
    /// side effects; `None` otherwise (also outside the build height).
    #[inline]
    pub fn loaded_now_block(&self, pos: BlockPos) -> Option<BlockStateId> {
        if !self.reads_are_pure() {
            return None;
        }
        match self.holders.full_block::<true>(pos) {
            Some((state, true)) => Some(state),
            _ => None,
        }
    }

    /// [`Chunks::block`] of every position in the box from `min` to `max` (inclusive), in X,
    /// then Z, then Y order (Y varies fastest), passed to `f`: one chunk lookup per chunk
    /// instead of one per block (collisions read boxes of blocks, which span several
    /// sections and chunks).
    pub fn blocks_in(&self, min: BlockPos, max: BlockPos, mut f: impl FnMut(Option<BlockStateId>)) {
        if !self.reads_are_pure() {
            for x in min.x..=max.x {
                for z in min.z..=max.z {
                    for y in min.y..=max.y {
                        f(self.tracked_block(BlockPos::new(x, y, z)));
                    }
                }
            }
            return;
        }
        full_blocks_in::<true>(&self.holders, min, max, f);
    }

    /// [`Chunks::block`] of an accessible chunk ([`Chunks::is_accessible`]) with one map
    /// lookup; `None` if the chunk is not accessible or `pos` is outside the build height.
    #[inline]
    pub fn accessible_block(&self, pos: BlockPos) -> Option<BlockStateId> {
        holders::chunk_block(&self.read_accessible(pos.chunk())?.chunk, pos)
    }

    /// [`Chunks::accessible_block`] of all 4096 blocks of a section, in section index order
    /// `(y * 16 + z) * 16 + x`, with one map lookup: `false` (nothing written) if the chunk is
    /// not accessible or the section is outside the chunk's height.
    pub fn accessible_section(
        &self,
        chunk_pos: ChunkPos,
        section_y: i32,
        out: &mut [u16; 4096],
    ) -> bool {
        let Some(holder) = self.holders.get(&chunk_pos) else {
            return false;
        };
        if !holder.accessible {
            return false;
        }
        let Some(chunk) = holder.chunk.as_ref() else {
            return false;
        };
        let index = usize::try_from(section_y - (chunk.chunk.min_y() >> 4))
            .ok()
            .filter(|&i| i < chunk.chunk.section_count());
        let Some(index) = index else {
            return false;
        };
        if holder.level <= FULL_LEVEL {
            self.holders.stamp(holder);
            self.note_read(chunk_pos);
        }
        let section = chunk.chunk.section_blocks(index);
        if section.is_empty() {
            out.fill(soulshale_data::block::BlockState::AIR.0);
        } else {
            section.copy_to(out);
        }
        true
    }

    /// A number that changes whenever a chunk, a block or a chunk's level may have changed:
    /// reads of the full chunks give the same answers while it stays the same. Work done
    /// ahead against the blocks stays valid as long as it is unchanged.
    #[inline]
    pub fn change_epoch(&self) -> u64 {
        self.holders.epoch()
    }

    /// Test hook of the stream-identity check (`soulshale-test`): with `true` the change
    /// epoch stands still, so work done ahead counts as current even after changes; the check
    /// proves that its streams differ then.
    #[doc(hidden)]
    pub fn freeze_change_epoch(&mut self, frozen: bool) {
        self.holders.freeze_epoch(frozen);
    }

    /// The pure read view of the full chunks: reads without side effects, shareable with
    /// other threads while nothing writes.
    #[inline]
    pub fn view(&self) -> ChunkView<'_> {
        ChunkView {
            holders: &self.holders,
        }
    }

    /// The blocks as they are now, for [`Chunks::unchanged_since`]; never 0.
    #[inline]
    pub fn change_mark(&self) -> u64 {
        self.holders.change_mark()
    }

    /// Whether every block (and collision shape) in the box from `min` to `max` (inclusive) is
    /// certainly as it was when [`Chunks::change_mark`] of these chunks gave `mark`; a change
    /// close by may give `false` too.
    #[inline]
    pub fn unchanged_since(&self, mark: u64, min: BlockPos, max: BlockPos) -> bool {
        self.holders.unchanged_since(mark, min, max)
    }

    /// The block at `pos` has another collision shape without a block change (a shulker box
    /// lid): [`Chunks::unchanged_since`] counts it as one.
    pub fn shape_changed(&mut self, pos: BlockPos) {
        self.holders.shape_changed(pos);
    }

    /// Sets a block state in a full chunk like `LevelChunk.setBlockState` (heightmaps follow,
    /// light is recomputed after the tick). Returns the previous state, `None` if nothing
    /// changed or the chunk is not loaded. No neighbour or shape updates: those are gameplay.
    pub fn set_block(&mut self, pos: BlockPos, state: BlockStateId) -> Option<BlockStateId> {
        let chunk_pos = pos.chunk();
        let (x, z) = ((pos.x & 15).cast_unsigned(), (pos.z & 15).cast_unsigned());
        let (map, epoch) = self.holders.map_mut_for_write();
        let holder = map.get_mut(&chunk_pos)?;
        let chunk = holder.chunk.as_mut()?;
        // The same block again neither copies a chunk a snapshot shares nor ends the epoch.
        if !chunk.chunk.block_changes(x, pos.y, z, state) {
            return None;
        }
        let carry = epoch.begin(chunk_pos, pos.y >> 4);
        let chunk = &mut Arc::make_mut(chunk).chunk;
        let old = chunk.replace_block(x, pos.y, z, state);
        if !chunk.is_dense()
            && let Some(section) = usize::try_from((pos.y >> 4) - chunk.min_section())
                .ok()
                .and_then(|i| chunk.sections().get(i))
        {
            carry.keep(chunk_pos, pos.y >> 4, section);
        }
        let old = old?;
        holder.touch(chunk_pos, &mut self.changed);
        self.block_changes.push(pos);
        if self.slots.light.changes_light(old, state) {
            self.relight.push(chunk_pos, pos);
        }
        Some(old)
    }

    /// [`Self::set_block`] for many blocks of one section of a full chunk, with one chunk
    /// lookup (batch edits): `new(index)` gives the state for section index
    /// `(y * 16 + z) * 16 + x` or `None` to keep the block. `write` holds what changed. The
    /// number of blocks that changed; `None` if the chunk is not loaded full.
    pub fn set_section_blocks(
        &mut self,
        section: SectionPos,
        new: impl FnMut(usize) -> Option<BlockStateId>,
        write: &mut SectionWrite,
    ) -> Option<usize> {
        let pos = section.chunk();
        let chunk = &self.holders.get(&pos)?.chunk.as_ref()?.chunk;
        let index = usize::try_from(section.y - chunk.min_section())
            .ok()
            .filter(|&index| index < chunk.section_count());
        // A write that changes nothing leaves the chunk and the epoch as they are.
        let count = index.map_or(0, |index| chunk.compare_section(index, new, write));
        if count == 0 {
            return Some(0);
        }
        let holder = self.holders.holder_mut(pos)?;
        Arc::make_mut(holder.chunk.as_mut()?)
            .chunk
            .apply_section(write);
        holder.touch(pos, &mut self.changed);
        if write.is_bulk() {
            self.block_changes
                .push_section(section, write.changed().clone());
        } else {
            for block in write.changed().positions(section) {
                self.block_changes.push(block);
            }
        }
        // Edits mostly change runs of blocks alike.
        let mut last = None;
        let mut relight = write.changed().clone();
        let mut left = count;
        for (index, old, new) in write.changes() {
            let changes_light = match last {
                Some((states, known)) if states == (old, new) => known,
                _ => self.slots.light.changes_light(old, new),
            };
            last = Some(((old, new), changes_light));
            if !changes_light {
                relight.remove(index);
                left -= 1;
            }
        }
        self.relight.add_section(section, &relight, left);
        Some(count)
    }

    /// The end of the block changes recorded since the last [`Self::take_block_changes`].
    pub fn block_change_mark(&self) -> BlockChangeMark {
        self.block_changes.mark()
    }

    /// The block changes recorded after `mark` (see [`Self::block_change_mark`]), without
    /// taking them.
    pub fn block_changes_since(
        &self,
        mark: BlockChangeMark,
    ) -> impl Iterator<Item = BlockPos> + '_ {
        self.block_changes.since(mark)
    }

    /// Blocks changed since the last call, in change order (for block update packets), in
    /// place of what `out` holds.
    pub fn take_block_changes(&mut self, out: &mut BlockChanges) {
        out.clear();
        std::mem::swap(out, &mut self.block_changes);
    }

    /// Live chunks whose post-processing marks can be handled now, with the marks; the marks
    /// are removed from the chunks. Vanilla runs `LevelChunk.postProcessGeneration` in
    /// `ChunkMap.prepareTickingChunk`: only once the chunk's level reaches block ticking and
    /// its 3 × 3 area is full. A full chunk at the border of the loaded area (level 33) keeps
    /// its marks even if its neighbours are loaded full, and generation's water does not flow
    /// nor do its leaves schedule ticks before it ticks.
    pub fn take_post_processing(&mut self, out: &mut Vec<(ChunkPos, Vec<BlockPos>)>) {
        if self.defer_ticking {
            return;
        }
        for pos in self.post_process.take_due() {
            if !self.is_ticking_chunk(pos) {
                continue;
            }
            // `UpgradeData` joins chests with those of the neighbours: their contents must be
            // live, or a half would keep the wrong ones.
            let mut around = (0..9).map(|i| ChunkPos::new(pos.x + i % 3 - 1, pos.z + i / 3 - 1));
            if self.meta(pos).is_some_and(|c| c.upgrade_pending)
                && around.any(|at| !self.is_promoted(at) || self.awaits_block_entities(at))
            {
                self.post_process.may_start = true;
                continue;
            }
            self.post_process.remove(pos);
            out.push((pos, self.take_marks(pos)));
        }
    }

    /// The post-processing marks of one of [`Chunks::ticking_starts`] (none if it has none),
    /// removed from the chunk.
    pub fn take_post_processing_of(&mut self, pos: ChunkPos) -> Vec<BlockPos> {
        if !self.post_process.remove(pos) {
            return Vec::new();
        }
        self.take_marks(pos)
    }

    fn take_marks(&mut self, pos: ChunkPos) -> Vec<BlockPos> {
        let Some(holder) = self.holders.holder_mut(pos) else {
            return Vec::new();
        };
        let Some(chunk) = holder.chunk.as_mut() else {
            return Vec::new();
        };
        let marks = std::mem::take(&mut Arc::make_mut(chunk).post_processing);
        holder.touch_made_again(pos, &mut self.changed);
        self.ready.changed(pos);
        marks
    }

    /// Changes a full chunk in place (`/fillbiome`'s `fillBiomesFromNoise`): the chunk is saved
    /// again and its cached packets are dropped. `None` if the chunk is not full.
    pub fn modify_chunk<R>(
        &mut self,
        pos: ChunkPos,
        f: impl FnOnce(&mut ProtoChunk) -> R,
    ) -> Option<R> {
        let holder = self.holders.holder_mut(pos)?;
        let chunk = holder.chunk.as_mut()?;
        let result = f(Arc::make_mut(chunk));
        // Also queues it for the save rounds: a chunk only marked dirty is never queued again.
        holder.touch(pos, &mut self.changed);
        // The packet cache drops chunks with block changes.
        self.block_changes
            .push(BlockPos::new(pos.x << 4, self.info.min_y, pos.z << 4));
        Some(result)
    }

    /// Chunks that passed the spawn step (were generated, not loaded) since the last call, for
    /// the mobs a fresh chunk starts with (`spawnMobsForChunkGeneration`).
    pub fn take_generated(&mut self, out: &mut Vec<ChunkPos>) {
        out.append(&mut self.generated);
    }

    /// Full chunks whose light changed since the last call (for light update packets).
    pub fn take_light_changes(&mut self, out: &mut Vec<(ChunkPos, LightChange)>) {
        out.extend(self.light_changes.drain());
        self.relight.round += 1;
        if let Some(system) = &mut self.system
            && !system.just_relit.is_empty()
        {
            system.just_relit.clear();
        }
    }

    /// The [`LightChange::stamp`] of a chunk's light change not taken yet, 0 without one: a
    /// chunk packet encoded now holds the light up to it.
    pub fn light_stamp(&self, pos: ChunkPos) -> u64 {
        self.light_changes
            .get(&pos)
            .map_or(0, |change| change.stamp)
    }

    /// Whether a light update still to be computed or applied may change the light of the chunk
    /// at `pos`.
    pub fn relight_reaches(&self, pos: ChunkPos) -> bool {
        self.system
            .as_ref()
            .is_some_and(|system| system.relight_reaches(pos, &self.relight))
    }

    /// How often the light changes were taken ([`Self::take_light_changes`]): the time
    /// [`Self::relight_since`] counts in.
    pub fn light_round(&self) -> u64 {
        self.relight.round
    }

    /// The [`Self::light_round`] in which the first of the changes was made whose light update
    /// may still change the light of the chunk at `pos` ([`Self::relight_reaches`]).
    pub fn relight_since(&self, pos: ChunkPos) -> Option<u64> {
        let system = self.system.as_ref()?;
        system.relight_since(pos, &self.relight)
    }

    /// Whether the blocks of the chunk at `pos` changed and their light is still to be computed
    /// or applied.
    pub fn light_queued(&self, pos: ChunkPos) -> bool {
        self.relight.contains(pos)
            || self
                .system
                .as_ref()
                .is_some_and(|system| system.relighting.contains_key(&pos))
    }

    /// Whether light updates of the chunk at `pos` or of a chunk next to it may still come for
    /// the blocks they have now: the light is still to be computed, or was not taken yet
    /// ([`Self::take_light_changes`]). The [`Self::light_round`] of the last of these changes.
    pub fn light_to_come(&self, pos: ChunkPos) -> Option<u64> {
        let comes = self.relight_reaches(pos)
            || self.system.as_ref().is_some_and(|system| {
                !system.just_relit.is_empty()
                    && around(pos).any(|at| system.just_relit.contains_key(&at))
            });
        comes.then_some(self.relight.round)
    }

    /// The light layers of a full chunk that belong to blocks that are gone, while the light of
    /// the change is still to come: the blocks of the 3 x 3 chunks as they are now do not keep
    /// them ([`unkept_layers`]). A client that has the blocks keeps no light there either; it
    /// would store the old levels and use them once something is built there. None where a
    /// neighbour is not full.
    pub fn stale_layers(&self, pos: ChunkPos) -> SectionMask {
        if !self.relight_reaches(pos) {
            return SectionMask::default();
        }
        let Some(chunk) = self.chunk(pos) else {
            return SectionMask::default();
        };
        let area = std::iter::once(pos).chain(around(pos).filter(|&at| at != pos));
        unkept_layers(
            chunk.chunk.light(),
            area.map(|at| self.chunk(at).map(|c| &c.chunk)),
        )
    }

    /// The light layers a chunk packet of a full chunk leaves out while light is still to come:
    /// the [`Self::stale_layers`] and those only blocks of the chunks around keep
    /// ([`borrowed_layers`]). The client may not have those chunks yet; if the blocks are gone
    /// by the time it gets them, nothing tells it to drop the levels it stored.
    pub fn packet_leaves_out(&self, pos: ChunkPos) -> SectionMask {
        if !self.relight_reaches(pos) {
            return SectionMask::default();
        }
        let Some(chunk) = self.chunk(pos) else {
            return SectionMask::default();
        };
        borrowed_layers(chunk.chunk.light(), &chunk.chunk).or(&self.stale_layers(pos))
    }

    /// Computes the light of loaded chunks anew from their blocks and those around them, whatever
    /// light they have, in the background like the light of changed blocks. The chunks around
    /// them keep theirs. Nothing is queued if one of them is refused.
    pub fn relight_chunks(&mut self, chunks: &[ChunkPos]) -> Result<(), RelightRefused> {
        if !(self.system.as_ref()).is_some_and(|system| system.lights_from_blocks()) {
            return Err(RelightRefused::Unsupported);
        }
        let mut new = FxHashSet::default();
        for &pos in chunks {
            if !self.is_loaded_full(pos) {
                return Err(RelightRefused::NotLoaded);
            }
            if !self.relight.is_whole(pos) {
                new.insert(pos);
                if self.relight.wholes() + new.len() > MAX_RELIGHT_CHUNKS {
                    return Err(RelightRefused::Limit);
                }
            }
        }
        for pos in new {
            self.relight.add_whole(pos);
        }
        Ok(())
    }

    /// Recomputes the light around changed chunks now and applies the results that are done:
    /// with an inline executor, all of them (scenario worlds observe settled light).
    pub fn flush_light(&mut self) {
        self.with_system(|system, world| {
            // Relights still to apply would hold back new ones of the same centres.
            world.drain_done(system);
            system.start_relights(world);
            world.drain_done(system);
        });
    }

    /// Starts the light recomputation around the chunks changed in a tick, at its end: the
    /// results are applied between ticks ([`Chunks::pump`]) or by the next [`Chunks::tick`],
    /// so the next tick sees the new light. Vanilla's light thread works the same way: the tick
    /// loop starts it while it waits for the next tick (`ServerChunkCache.pollTask`).
    ///
    /// Synchronous loads from now on count as in the next tick
    /// ([`Chunks::set_sync_loads_in_tick`]).
    pub fn end_tick(&mut self) {
        self.sync_loads_in_tick = true;
        self.with_system(system::ChunkSystem::start_relights);
    }
}
