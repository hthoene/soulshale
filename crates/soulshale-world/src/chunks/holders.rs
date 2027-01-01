//! The chunk holders of a world, with a per-thread cache of the section the last block was
//! read from: block reads (redstone, explosions, collisions, path finding) mostly hit the
//! section of the read before, and the cache saves the map lookup and the pointer chain to the
//! section.

use std::cell::Cell;
use std::ops::Deref;
use std::ptr;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use soulshale_base::hash::FxHashMap;
use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::{BlockStateId, ChunkStatus, Section};

use super::{FULL_LEVEL, Holder};

/// Source of the table ids; 0 is never handed out, so the empty cache entry matches nothing.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// The bits of a tracked cache entry's id that hold the table id; above them it holds
/// [`TRACKED`] and the purge it was filled in ([`Holders::tracked`]).
const ID_MASK: u64 = (1 << 32) - 1;
/// Marks the id of a tracked cache entry.
const TRACKED: u64 = 1 << 32;

/// The read stamp of a chunk read by a tracked read since the last purge and before it
/// ([`Holders::recent_read`]); new holders start two purges back, so they count as unread.
pub(super) struct ReadStamp(AtomicU32);

impl Default for ReadStamp {
    fn default() -> Self {
        Self(AtomicU32::new(0))
    }
}

impl std::fmt::Debug for ReadStamp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.load(Ordering::Relaxed).fmt(f)
    }
}

/// A section a thread read a block from.
#[derive(Clone, Copy)]
struct Slot {
    chunk: ChunkPos,
    /// Section y (block y >> 4).
    section_y: i32,
    /// The chunk's level is at most full (`load_now` needs no load).
    loaded_now: bool,
    /// Null in an empty slot.
    section: *const Section,
}

const NO_SLOT: Slot = Slot {
    chunk: ChunkPos { x: 0, z: 0 },
    section_y: 0,
    loaded_now: false,
    section: ptr::null(),
};

/// Slots of [`SectionCache::recent`].
const RECENT_LEN: usize = 8;

/// One thread's cache of one kind of reads.
struct SectionCache {
    /// The table ([`Holders::id`], [`Holders::tracked`] in [`LAST_TRACKED`]) and its state
    /// ([`Holders::epoch`]) all entries were taken from.
    key: Cell<(u64, u64)>,
    /// The section the last block was read from (also in `recent`); filled whenever `key`
    /// matches a table.
    last: Cell<Slot>,
    /// The sections looked up last, by [`slot`], for reads that go back and forth between a
    /// few sections when `last` misses (block updates at a chunk's edge or corner read the
    /// chunks beside it in turn).
    recent: [Cell<Slot>; RECENT_LEN],
}

thread_local! {
    /// The cache of untracked reads ([`Holders::full_block`] without `TRACK`).
    static LAST: SectionCache = const { SectionCache::EMPTY };
    /// The cache of tracked reads: its entries count only in the purge they were filled in, so
    /// a hit needs no stamp (#432), and both kinds of reads keep exact id checks.
    static LAST_TRACKED: SectionCache = const { SectionCache::EMPTY };
}

impl SectionCache {
    #[allow(
        clippy::declare_interior_mutable_const,
        reason = "only the initial value of the thread locals"
    )]
    const EMPTY: SectionCache = SectionCache {
        key: Cell::new((0, 0)),
        last: Cell::new(NO_SLOT),
        recent: [const { Cell::new(NO_SLOT) }; RECENT_LEN],
    };
}

/// The slot of a section in [`SectionCache::recent`]: the four chunks around a chunk corner
/// and two sections above each other never share one.
#[inline]
fn slot(chunk: ChunkPos, section_y: i32) -> usize {
    ((chunk.x & 1) | ((chunk.z & 1) << 1) | ((section_y & 1) << 2)).cast_unsigned() as usize
}

/// Entries of [`STAMPED`].
const STAMPED_LEN: usize = 16;

thread_local! {
    /// Chunks this thread stamped through [`Holders::stamp_chunk`], with the
    /// [`Holders::tracked`] key of their table and purge, by a hash of the position.
    static STAMPED: [Cell<(u64, ChunkPos)>; STAMPED_LEN] =
        const { [const { Cell::new((0, ChunkPos { x: 0, z: 0 })) }; STAMPED_LEN] };
}

/// The entry of `chunk` in [`STAMPED`].
#[inline]
fn stamped_slot(chunk: ChunkPos) -> usize {
    (chunk.x.cast_unsigned() ^ chunk.z.cast_unsigned().wrapping_mul(5)) as usize % STAMPED_LEN
}

/// The cache of `TRACK` reads.
#[allow(
    clippy::inline_always,
    reason = "part of the per-block read path; must fold into the const-generic caller"
)]
#[inline(always)]
fn cache<const TRACK: bool>() -> &'static std::thread::LocalKey<SectionCache> {
    if TRACK { &LAST_TRACKED } else { &LAST }
}

/// The low bits of a [`Holders::change_mark`] hold the epoch, the others the table's id.
const MARK_EPOCH_BITS: u32 = 48;
const MARK_EPOCH: u64 = (1 << MARK_EPOCH_BITS) - 1;

/// The epoch of the last change by place, so work that depends on a few blocks can tell that
/// they are as they were without reading them. Places share stamps: tables of fixed size
/// (6 KiB), and in a large world ([`LARGE_WORLD`]) larger ones instead, where the changes all
/// over it would soon stand in every stamp.
struct ChangeStamps {
    /// The last change that may have been anywhere.
    all: u64,
    /// The last change of a chunk as a whole, by [`chunk_stamp`].
    chunks: [u64; 256],
    /// The last block written in a section, by [`section_stamp`].
    sections: [u64; 512],
    /// Used instead of the two tables once it is there.
    large: Option<LargeStamps>,
}

/// Holders above which a world has [`LargeStamps`].
const LARGE_WORLD: usize = 16384;

/// The stamps of a large world (544 KiB).
struct LargeStamps {
    /// By [`large_stamp`].
    chunks: Box<[u64]>,
    /// By [`large_stamp`] and the low four bits of the section's Y.
    sections: Box<[u64]>,
}

impl Default for ChangeStamps {
    fn default() -> Self {
        ChangeStamps {
            all: 0,
            chunks: [0; 256],
            sections: [0; 512],
            large: None,
        }
    }
}

impl ChangeStamps {
    /// Moves to the large tables. Everything counts as changed in `epoch`, the current one.
    #[cold]
    fn enlarge(&mut self, epoch: u64) {
        self.large = Some(LargeStamps {
            chunks: vec![0; 1 << 12].into_boxed_slice(),
            sections: vec![0; 1 << 16].into_boxed_slice(),
        });
        self.all = epoch;
    }

    #[inline]
    fn set_chunk(&mut self, chunk: ChunkPos, epoch: u64) {
        match &mut self.large {
            None => self.chunks[chunk_stamp(chunk)] = epoch,
            Some(large) => large.chunks[large_stamp(chunk)] = epoch,
        }
    }

    #[inline]
    fn set_section(&mut self, chunk: ChunkPos, section_y: i32, epoch: u64) {
        match &mut self.large {
            None => self.sections[section_stamp(chunk, section_y)] = epoch,
            Some(large) => large.sections[large_section_stamp(chunk, section_y)] = epoch,
        }
    }
}

impl LargeStamps {
    /// [`Holders::unchanged_since`] by these tables; out of line, small worlds do without it.
    #[inline(never)]
    fn unchanged_since(&self, mark: u64, min: BlockPos, max: BlockPos) -> bool {
        (min.x >> 4..=max.x >> 4).all(|x| {
            (min.z >> 4..=max.z >> 4).all(|z| {
                let chunk = ChunkPos::new(x, z);
                self.chunks[large_stamp(chunk)] <= mark
                    && (min.y >> 4..=max.y >> 4)
                        .all(|y| self.sections[large_section_stamp(chunk, y)] <= mark)
            })
        })
    }
}

/// The place of `chunk` in [`ChangeStamps::chunks`]: chunks less than 16 apart never share one.
#[inline]
fn chunk_stamp(chunk: ChunkPos) -> usize {
    ((chunk.x & 15) | ((chunk.z & 15) << 4)).cast_unsigned() as usize
}

/// The place of a section in [`ChangeStamps::sections`]: sections less than 8 apart never share
/// one.
#[inline]
fn section_stamp(chunk: ChunkPos, section_y: i32) -> usize {
    ((chunk.x & 7) | ((chunk.z & 7) << 3) | ((section_y & 7) << 6)).cast_unsigned() as usize
}

/// The place of `chunk` in [`LargeStamps::chunks`]: chunks in the same square of 64 never share
/// one. The other bits are mixed in, so that areas at regular distances do not meet.
#[inline]
fn large_stamp(chunk: ChunkPos) -> usize {
    let (x, z) = (chunk.x.cast_unsigned(), chunk.z.cast_unsigned());
    let far = (x >> 6).wrapping_mul(0x9E37_79B1) ^ (z >> 6).wrapping_mul(0x85EB_CA77);
    (((x & 63) | ((z & 63) << 6)) ^ (far.wrapping_mul(0xC2B2_AE3D) >> 20)) as usize
}

/// The place of a section in [`LargeStamps::sections`].
#[inline]
fn large_section_stamp(chunk: ChunkPos, section_y: i32) -> usize {
    large_stamp(chunk) | (((section_y & 15).cast_unsigned() as usize) << 12)
}

/// The holders by chunk position. Reads go through `Deref`; every mutable access goes through
/// [`Holders::map_mut`] or [`Holders::holder_mut`], which move the table to a new epoch.
pub(super) struct Holders {
    map: FxHashMap<ChunkPos, Holder>,
    id: u64,
    /// The id of tracked cache entries ([`LAST_TRACKED`]) filled since the last purge: such an
    /// entry proves its chunk was stamped in this purge (or is above full level), so tracked
    /// reads that hit it need not stamp again. It changes with every purge.
    tracked: u64,
    /// How many `unknown` ticket purges ran ([`Holders::next_purge`]); starts at 2 so that
    /// new holders ([`ReadStamp`] 0) count as not read.
    purge: u32,
    epoch: u64,
    /// The epoch [`Holders::epoch`] reports while it stands still ([`Holders::freeze_epoch`]).
    frozen: Option<u64>,
    /// Where blocks changed last ([`Holders::unchanged_since`]).
    stamps: Box<ChangeStamps>,
}

impl Holders {
    pub(super) fn new() -> Self {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        debug_assert!(id <= ID_MASK);
        Self {
            map: FxHashMap::default(),
            id,
            tracked: id | TRACKED | (2 << 33),
            purge: 2,
            epoch: 0,
            frozen: None,
            stamps: Box::default(),
        }
    }

    /// The epoch: it moves on with every mutable access ([`Holders::map_mut`]), so equal
    /// epochs see equal chunks.
    #[inline]
    pub(super) fn epoch(&self) -> u64 {
        self.frozen.unwrap_or(self.epoch)
    }

    /// Lets [`Holders::epoch`] stand still at its value now (`true`) or move again.
    pub(super) fn freeze_epoch(&mut self, frozen: bool) {
        self.frozen = frozen.then_some(self.epoch);
    }

    /// The map for changes. Every section pointer a thread cached before is stale from now on.
    #[inline]
    pub(super) fn map_mut(&mut self) -> &mut FxHashMap<ChunkPos, Holder> {
        self.epoch += 1;
        self.stamps.all = self.epoch;
        &mut self.map
    }

    /// The holder of `chunk` for changes, a new epoch like [`Holders::map_mut`]: only this chunk
    /// may change.
    #[inline]
    pub(super) fn holder_mut(&mut self, chunk: ChunkPos) -> Option<&mut Holder> {
        self.map_mut_of(chunk).get_mut(&chunk)
    }

    /// [`Holders::map_mut`] where only the blocks of `chunk` may change.
    #[inline]
    fn map_mut_of(&mut self, chunk: ChunkPos) -> &mut FxHashMap<ChunkPos, Holder> {
        self.epoch += 1;
        self.stamps.set_chunk(chunk, self.epoch);
        &mut self.map
    }

    /// The table now, for [`Holders::unchanged_since`]: its id and epoch.
    #[inline]
    pub(super) fn change_mark(&self) -> u64 {
        self.id << MARK_EPOCH_BITS | self.epoch & MARK_EPOCH
    }

    /// Whether no block in the box from `min` to `max` (inclusive) can have changed since
    /// [`Holders::change_mark`] gave `mark` for this table, by a write, a load or an unload.
    /// `false` may be a false alarm (another change in the same section, or in one that shares
    /// its stamp), `true` never is.
    #[inline]
    pub(super) fn unchanged_since(&self, mark: u64, min: BlockPos, max: BlockPos) -> bool {
        if (mark ^ self.id << MARK_EPOCH_BITS) & !MARK_EPOCH != 0 {
            return false;
        }
        let mark = mark & MARK_EPOCH;
        let stamps = &*self.stamps;
        if let Some(large) = &stamps.large {
            return stamps.all <= mark && large.unchanged_since(mark, min, max);
        }
        stamps.all <= mark
            && (min.x >> 4..=max.x >> 4).all(|x| {
                (min.z >> 4..=max.z >> 4).all(|z| {
                    let chunk = ChunkPos::new(x, z);
                    stamps.chunks[chunk_stamp(chunk)] <= mark
                        && (min.y >> 4..=max.y >> 4)
                            .all(|y| stamps.sections[section_stamp(chunk, y)] <= mark)
                })
            })
    }

    /// The block at `pos` has another collision shape than before without a block change.
    pub(super) fn shape_changed(&mut self, pos: BlockPos) {
        // Marks taken before the next change count as older too.
        (self.stamps).set_section(pos.chunk(), pos.y >> 4, self.epoch + 1);
    }

    /// [`Holders::map_mut`] for a block write into one chunk: the epoch moves on once the write
    /// goes ahead ([`WriteEpoch::begin`]).
    #[inline]
    pub(super) fn map_mut_for_write(
        &mut self,
    ) -> (&mut FxHashMap<ChunkPos, Holder>, WriteEpoch<'_>) {
        let epoch = WriteEpoch {
            id: self.id,
            tracked: self.tracked,
            epoch: &mut self.epoch,
            stamps: &mut self.stamps,
        };
        (&mut self.map, epoch)
    }

    /// Adds the holder of `pos` (a new epoch) and keeps the neighbour counts
    /// ([`Holder::neighbours`]) of it and of the chunks around it.
    pub(super) fn insert(&mut self, pos: ChunkPos, mut holder: Holder) -> Option<Holder> {
        let map = self.map_mut_of(pos);
        let old = map.remove(&pos);
        holder.neighbours = 0;
        for next in neighbours(pos) {
            if let Some(other) = map.get_mut(&next) {
                holder.neighbours += 1;
                if old.is_none() {
                    other.neighbours += 1;
                }
            }
        }
        map.insert(pos, holder);
        if self.map.len() > LARGE_WORLD && self.stamps.large.is_none() {
            self.stamps.enlarge(self.epoch);
        }
        old
    }

    /// Removes the holder of `pos` (a new epoch), like [`Holders::insert`].
    pub(super) fn remove(&mut self, pos: ChunkPos) -> Option<Holder> {
        let map = self.map_mut_of(pos);
        let old = map.remove(&pos)?;
        for next in neighbours(pos) {
            if let Some(other) = map.get_mut(&next) {
                other.neighbours -= 1;
            }
        }
        Some(old)
    }

    /// Marks the chunk unsaved ([`Holder::touch`]) without moving the epoch: the mark changes
    /// no block, no chunk and not the set of full chunks, so read keys and the section pointers
    /// threads cached stay valid (the sections live in the chunk, not in the holder).
    pub(super) fn touch(&mut self, chunk: ChunkPos, changed: &mut Vec<ChunkPos>) {
        if let Some(holder) = self.map.get_mut(&chunk) {
            holder.touch(chunk, changed);
        }
    }

    /// [`Holders::touch`] for light alone ([`Holder::touch_made_again`]).
    pub(super) fn touch_light(&mut self, chunk: ChunkPos, changed: &mut Vec<ChunkPos>) {
        if let Some(holder) = self.map.get_mut(&chunk) {
            holder.touch_made_again(chunk, changed);
        }
    }

    /// Marks the chunk sent to a player ([`Holder::sent`]) without moving the epoch, like
    /// [`Holders::touch`]: the mark is no block data.
    pub(super) fn mark_sent(&mut self, chunk: ChunkPos) {
        if let Some(holder) = self.map.get_mut(&chunk) {
            holder.sent = true;
        }
    }

    /// `incrementInhabitedTime` of a full chunk without moving the epoch, like
    /// [`Holders::touch`]: the time is no block data.
    pub(super) fn add_inhabited(&mut self, chunk: ChunkPos) {
        if let Some(holder) = self.map.get_mut(&chunk) {
            holder.inhabited = holder.inhabited.saturating_add(1);
        }
    }

    /// [`Holders::add_inhabited`] if the chunk is loaded to block ticking and its neighbours
    /// are full, with its stored entities live if `with_entities`; whether it is.
    pub(super) fn add_inhabited_ticking(&mut self, chunk: ChunkPos, with_entities: bool) -> bool {
        let Some(holder) = self.map.get_mut(&chunk) else {
            return false;
        };
        let ticking = holder.level <= super::BLOCK_TICKING_LEVEL
            && holder.neighbours == 8
            && (holder.entities_loaded || !with_entities);
        if ticking {
            holder.inhabited = holder.inhabited.saturating_add(1);
        }
        ticking
    }

    /// `TicketStorage.purgeStaleTickets` ran: reads from now on stamp their chunks again.
    pub(super) fn next_purge(&mut self) {
        self.purge = self.purge.wrapping_add(1);
        self.tracked = self.id | TRACKED | (u64::from(self.purge) << 33);
    }

    /// Stamps a holder read by a tracked read (`ServerChunkCache.getChunk(x, z, FULL, true)`
    /// of an accessible chunk, #432): Vanilla resets the chunk's `unknown` ticket then, which
    /// only matters once the chunk's other tickets go ([`Holders::recent_read`]).
    #[inline]
    pub(super) fn stamp(&self, holder: &Holder) {
        if holder.read.0.load(Ordering::Relaxed) != self.purge {
            holder.read.0.store(self.purge, Ordering::Relaxed);
        }
    }

    /// The `unknown` ticket Vanilla's reads keep on a chunk: `Some(true)` if it was read since
    /// the last purge (ticks left 1), `Some(false)` if only before it (ticks left 0), `None`
    /// if not since the purge before (no ticket).
    pub(super) fn recent_read(&self, holder: &Holder) -> Option<bool> {
        match self
            .purge
            .wrapping_sub(holder.read.0.load(Ordering::Relaxed))
        {
            0 => Some(true),
            1 => Some(false),
            _ => None,
        }
    }

    /// The table's id and its epoch as it is (never frozen): two reads under the same pair
    /// see the same chunks and blocks.
    #[inline]
    pub(super) fn read_key(&self) -> (u64, u64) {
        (self.id, self.epoch)
    }

    /// The block state at `pos` in a full chunk and whether the chunk's level is at most full;
    /// `None` outside full chunks and the build height. A `TRACK` read (the world thread's
    /// `getBlockState`) stamps the chunk if its level is at most full ([`Holders::stamp`]); no
    /// other side effects.
    #[allow(
        clippy::inline_always,
        reason = "the hottest block read (collisions, redstone, path finding): the cache hit must \
                  inline into every caller"
    )]
    #[inline(always)]
    pub(super) fn full_block<const TRACK: bool>(
        &self,
        pos: BlockPos,
    ) -> Option<(BlockStateId, bool)> {
        let chunk = pos.chunk();
        let section_y = pos.y >> 4;
        let (key, last) = cache::<TRACK>().with(|c| (c.key.get(), c.last.get()));
        let (section, loaded_now) = if key == (self.key::<TRACK>(), self.epoch)
            && last.chunk == chunk
            && last.section_y == section_y
        {
            (last.section, last.loaded_now)
        } else {
            let found = self.lookup::<TRACK>(chunk, section_y)?;
            (found.section, found.loaded_now)
        };
        // SAFETY: the pointer was taken from a section of a chunk in this table (same id) in
        // the same epoch (the cache entry's or the lookup's). Every mutable access to the
        // table, and so to its chunks and sections, starts a new epoch ([`Holders::map_mut`]),
        // and the table owns the chunk (`Arc`) the section is in for as long as the epoch
        // lasts; an entry goes on into the next epoch only with a section the table holds
        // ([`CacheCarry::keep`]). `&self` keeps the table from changing while the reference
        // lives.
        let section = unsafe { &*section };
        Some((
            level_block(soulshale_chunk::SectionBlocks::Paletted(section), pos),
            loaded_now,
        ))
    }

    /// The section at `section_y` of a full chunk; `None` outside full chunks and the build
    /// height. Shares the per-thread cache of untracked [`Holders::full_block`] reads.
    #[inline]
    pub(super) fn full_section(&self, chunk: ChunkPos, section_y: i32) -> Option<&Section> {
        let (key, last) = LAST.with(|c| (c.key.get(), c.last.get()));
        let section =
            if key == (self.id, self.epoch) && last.chunk == chunk && last.section_y == section_y {
                last.section
            } else {
                self.lookup::<false>(chunk, section_y)?.section
            };
        // SAFETY: as in [`Holders::full_block`].
        Some(unsafe { &*section })
    }

    /// The id of this table's entries in the cache of `TRACK` reads.
    #[allow(
        clippy::inline_always,
        reason = "part of the per-block read path; must fold into the const-generic caller"
    )]
    #[inline(always)]
    fn key<const TRACK: bool>(&self) -> u64 {
        if TRACK { self.tracked } else { self.id }
    }

    /// Stamps `chunk` like a tracked read if it is full at a level up to full (and accessible
    /// with `accessible_only`): reads that are skipped (palette shortcuts) keep their effect.
    /// A per-thread memo of the chunks stamped in this purge saves the map lookup; a chunk
    /// unloaded and loaded again within the purge may then miss its stamp.
    #[inline]
    pub(super) fn stamp_chunk(&self, chunk: ChunkPos, accessible_only: bool) {
        let slot = stamped_slot(chunk);
        if STAMPED.with(|s| s[slot].get()) != (self.tracked, chunk) {
            self.stamp_chunk_slow(chunk, slot, accessible_only);
        }
    }

    #[inline(never)]
    fn stamp_chunk_slow(&self, chunk: ChunkPos, slot: usize, accessible_only: bool) {
        if let Some(holder) = self.map.get(&chunk)
            && (holder.accessible || !accessible_only)
            && holder.level <= FULL_LEVEL
        {
            self.stamp(holder);
            STAMPED.with(|s| s[slot].set((self.tracked, chunk)));
        }
    }

    /// Whether a tracked read of `chunk` would change nothing: it has its stamp of this purge
    /// already, or is not full at a level up to full. Remembers stamped chunks like
    /// [`Holders::stamp_chunk`].
    #[inline]
    pub(super) fn stamped(&self, chunk: ChunkPos) -> bool {
        let slot = stamped_slot(chunk);
        if STAMPED.with(|s| s[slot].get()) == (self.tracked, chunk) {
            return true;
        }
        let Some(holder) = self.map.get(&chunk).filter(|h| h.level <= FULL_LEVEL) else {
            return true;
        };
        let stamped = holder.read.0.load(Ordering::Relaxed) == self.purge;
        if stamped {
            STAMPED.with(|s| s[slot].set((self.tracked, chunk)));
        }
        stamped
    }

    /// [`Holders::full_block`] through the recent sections ([`SectionCache::recent`]), then
    /// the map; caches the section for the next read. The section is one of this table in
    /// this epoch.
    #[inline(never)]
    fn lookup<const TRACK: bool>(&self, chunk: ChunkPos, section_y: i32) -> Option<Slot> {
        let key = (self.key::<TRACK>(), self.epoch);
        let at = slot(chunk, section_y);
        let cache = cache::<TRACK>();
        let (cached, s) = cache.with(|c| (c.key.get(), c.recent[at].get()));
        let found = if cached == key
            && s.chunk == chunk
            && s.section_y == section_y
            && !s.section.is_null()
        {
            s
        } else {
            let found = self.lookup_map::<TRACK>(chunk, section_y)?;
            cache.with(|c| {
                if c.key.get() != key {
                    c.recent.iter().for_each(|s| s.set(NO_SLOT));
                    c.key.set(key);
                }
                c.recent[at].set(found);
            });
            found
        };
        cache.with(|c| c.last.set(found));
        Some(found)
    }

    /// [`Holders::lookup`] through the map.
    #[inline(never)]
    fn lookup_map<const TRACK: bool>(&self, chunk: ChunkPos, section_y: i32) -> Option<Slot> {
        let holder = self.map.get(&chunk)?;
        let proto = holder.chunk.as_ref()?;
        let index = usize::try_from(section_y - proto.chunk.min_section()).ok()?;
        let section: &Section = proto.chunk.sections().get(index)?;
        let loaded_now = holder.level <= FULL_LEVEL;
        if TRACK && loaded_now {
            self.stamp(holder);
        }
        Some(Slot {
            chunk,
            section_y,
            loaded_now,
            section,
        })
    }
}

/// The epoch of a table before a block write ([`Holders::map_mut_for_write`]).
pub(super) struct WriteEpoch<'a> {
    id: u64,
    tracked: u64,
    epoch: &'a mut u64,
    stamps: &'a mut ChangeStamps,
}

impl WriteEpoch<'_> {
    /// The table is about to change: every section pointer a thread cached before is stale
    /// from now on, but for what [`CacheCarry::keep`] keeps. Only blocks of section `section_y`
    /// of `chunk` change.
    #[inline]
    pub(super) fn begin(self, chunk: ChunkPos, section_y: i32) -> CacheCarry {
        let from = *self.epoch;
        *self.epoch += 1;
        (self.stamps).set_section(chunk, section_y, *self.epoch);
        CacheCarry {
            id: self.id,
            tracked: self.tracked,
            from,
            to: from + 1,
        }
    }
}

/// The cache keys of a table around one [`Holders::map_mut_for_write`].
pub(super) struct CacheCarry {
    id: u64,
    tracked: u64,
    from: u64,
    to: u64,
}

impl CacheCarry {
    /// After a write that changed blocks of section `section_y` of `chunk` only (no other
    /// chunk or section, no holder added or removed): this thread's cache entries of the epoch
    /// before point to sections the table still holds, except the written one, which a
    /// snapshot may have made the chunk copy (`section` is the one there now). They go on in
    /// the new epoch with that section, so the reads after a block write need no lookups.
    #[inline]
    pub(super) fn keep(&self, chunk: ChunkPos, section_y: i32, section: &Section) {
        let section: *const Section = section;
        self.keep_in(&LAST, self.id, chunk, section_y, section);
        self.keep_in(&LAST_TRACKED, self.tracked, chunk, section_y, section);
    }

    /// [`CacheCarry::keep`] in one cache, with the table's key `key` there.
    #[inline]
    fn keep_in(
        &self,
        cache: &'static std::thread::LocalKey<SectionCache>,
        key: u64,
        chunk: ChunkPos,
        section_y: i32,
        section: *const Section,
    ) {
        if cache.with(|c| c.key.get()) != (key, self.from) {
            return;
        }
        let at = slot(chunk, section_y);
        cache.with(|c| {
            c.key.set((key, self.to));
            for entry in [&c.last, &c.recent[at]] {
                let mut slot = entry.get();
                if slot.chunk == chunk && slot.section_y == section_y && !slot.section.is_null() {
                    slot.section = section;
                    entry.set(slot);
                }
            }
        });
    }
}

/// The eight chunks around `pos`.
fn neighbours(pos: ChunkPos) -> impl Iterator<Item = ChunkPos> {
    (-1..=1)
        .flat_map(|dz| (-1..=1).map(move |dx| (dx, dz)))
        .filter(|&d| d != (0, 0))
        .map(move |(dx, dz)| ChunkPos::new(pos.x.wrapping_add(dx), pos.z.wrapping_add(dz)))
}

impl Deref for Holders {
    type Target = FxHashMap<ChunkPos, Holder>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.map
    }
}

impl super::Chunks {
    /// Sets the `InhabitedTime` of a full chunk (Bukkit's `Chunk.setInhabitedTime`) and marks
    /// it unsaved; false when the chunk is not full.
    pub fn set_inhabited_time(&mut self, pos: ChunkPos, ticks: i64) -> bool {
        let Some(holder) = self.holders.map.get_mut(&pos) else {
            return false;
        };
        let Some(saved) = holder
            .chunk
            .meta()
            .filter(|c| c.status == ChunkStatus::Full)
            .map(|c| c.inhabited_time)
        else {
            return false;
        };
        holder.inhabited = ticks.saturating_sub(saved);
        holder.touch(pos, &mut self.changed);
        true
    }

    /// Calls `f` with every full chunk's position (Bukkit's `World.getLoadedChunks`).
    pub fn for_each_full(&self, f: &mut dyn FnMut(ChunkPos)) {
        for &pos in self.holders.map.keys() {
            f(pos);
        }
    }
}

/// LevelChunk.getBlockState hides stored air variants until the section has a non-air block.
#[inline]
pub(super) fn level_block(
    section: soulshale_chunk::SectionBlocks<'_>,
    pos: BlockPos,
) -> BlockStateId {
    if section.is_empty() {
        return soulshale_data::block::BlockState::AIR.0;
    }
    section.block(
        (pos.x & 15).cast_unsigned(),
        (pos.y & 15).cast_unsigned(),
        (pos.z & 15).cast_unsigned(),
    )
}

#[inline]
pub(super) fn chunk_block(chunk: &soulshale_chunk::Chunk, pos: BlockPos) -> Option<BlockStateId> {
    let index = usize::try_from((pos.y >> 4) - chunk.min_section()).ok()?;
    (index < chunk.section_count()).then(|| level_block(chunk.section_blocks(index), pos))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A change shows in its own section whatever the size of the world, and in a large one
    /// changes elsewhere leave nearly all other places alone.
    #[test]
    fn change_stamps_grow_with_the_world() {
        let mut holders = Holders::new();
        let here = BlockPos::new(8, 64, 8);
        let first = holders.change_mark();
        // 100 players 32 chunks apart.
        let spots: Vec<BlockPos> = (0..100)
            .map(|i| BlockPos::new(i % 10 * 512 + 8, 64, i / 10 * 512 + 8))
            .collect();
        for spot in &spots {
            let at = spot.chunk();
            for (x, z) in (-10..=10).flat_map(|x| (-10..=10).map(move |z| (x, z))) {
                holders.insert(ChunkPos::new(at.x + x, at.z + z), Holder::default());
            }
        }
        assert!(!holders.unchanged_since(first, here, here));

        let mark = holders.change_mark();
        assert!(spots.iter().all(|&s| holders.unchanged_since(mark, s, s)));
        for (i, &spot) in spots.iter().enumerate() {
            holders.shape_changed(spot);
            assert!(!holders.unchanged_since(mark, spot, spot));
            let spared = (spots[i + 1..].iter())
                .filter(|&&s| holders.unchanged_since(mark, s, s))
                .count();
            assert!(spared * 10 >= (spots.len() - i - 1) * 9, "{i}: {spared}");
        }
    }
}
