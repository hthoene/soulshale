//! Chunk sections: 16³ block states, 16³ biomes and a summary.
//!
//! Vanilla: `net.minecraft.world.level.chunk.LevelChunkSection`.

use crate::bits;
use crate::container::{BlockBiomes, BlockStates, ContainerData, PalettedContainer, Strategy};
use crate::facts::{self, BiomeId, BlockStateId};
use crate::wire::{self, DecodeError};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use soulshale_base::prefetch;

/// Counts kept up to date on every block change, so systems can skip sections.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SectionSummary {
    /// Non-air blocks (`nonEmptyBlockCount`).
    pub non_air: u16,
    /// Non-air blocks with a fluid (`fluidCount`).
    pub fluids: u16,
    /// Randomly ticking blocks (`tickingBlockCount`).
    pub ticking_blocks: u16,
    /// Randomly ticking fluids (`tickingFluidCount`).
    pub ticking_fluids: u16,
    /// Blocks with a special collision shape (not empty, not a full cube, or dynamic).
    pub special_collision: u16,
    /// Redstone conductors (`isRedstoneConductor`).
    pub conductors: u16,
}

impl SectionSummary {
    /// Summary of `count` blocks with the given flags.
    #[inline]
    fn add(&mut self, flags: u8, count: u16) {
        if flags & facts::AIR != 0 {
            return;
        }
        self.non_air = self.non_air.wrapping_add(count);
        if flags & facts::RANDOM_TICKING != 0 {
            self.ticking_blocks = self.ticking_blocks.wrapping_add(count);
        }
        if flags & facts::FLUID != 0 {
            self.fluids = self.fluids.wrapping_add(count);
            if flags & facts::FLUID_RANDOM_TICKING != 0 {
                self.ticking_fluids = self.ticking_fluids.wrapping_add(count);
            }
        }
        if flags & facts::SPECIAL_COLLISION != 0 {
            self.special_collision = self.special_collision.wrapping_add(count);
        }
        if flags & facts::CONDUCTOR != 0 {
            self.conductors = self.conductors.wrapping_add(count);
        }
    }

    #[inline]
    fn remove(&mut self, flags: u8) {
        // Subtracting one is adding `u16::MAX` in wrapping arithmetic.
        self.add(flags, u16::MAX);
    }

    /// Only air in the section (`hasOnlyAir`).
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.non_air == 0
    }

    /// Every block of the section is a redstone conductor.
    #[inline]
    pub fn all_conductors(&self) -> bool {
        usize::from(self.conductors) == 4096
    }

    /// Any randomly ticking block or fluid (`isRandomlyTicking`).
    #[inline]
    pub fn is_randomly_ticking(&self) -> bool {
        self.ticking_blocks > 0 || self.ticking_fluids > 0
    }
}

/// Which entries of a block palette tick randomly ([`Section::any_ticks_randomly`]).
#[derive(Debug, Clone)]
pub struct TickingPalette {
    palette: Vec<BlockStateId>,
    ticks: [bool; 256],
}

impl Default for TickingPalette {
    fn default() -> Self {
        Self {
            palette: Vec::new(),
            ticks: [false; 256],
        }
    }
}

impl TickingPalette {
    #[inline]
    fn update(&mut self, palette: &[BlockStateId]) {
        if self.palette != palette {
            self.palette.clear();
            self.palette.extend_from_slice(palette);
            for (ticks, &state) in self.ticks.iter_mut().zip(palette) {
                let ticking = facts::RANDOM_TICKING | facts::FLUID_RANDOM_TICKING;
                *ticks = facts::block_flags(state) & ticking != 0;
            }
        }
    }
}

/// Where the randomly ticking blocks and fluids of a section can be: the low 16 bits are its
/// layers (bit `y`), the high 16 its columns in cells of 4×4 (bit `z / 4 * 4 + x / 4`). Most
/// random picks miss both and need no look at the block, which is seldom in the cache. A set bit
/// may be stale, a clear one never is. 0: not worked out yet; the first pick does that
/// ([`Section::may_tick_at`]). A cache of the blocks: all sections are equal in it.
#[derive(Debug, Default)]
struct TickPlaces(AtomicU32);

impl TickPlaces {
    /// The bits of the block at local coordinates.
    #[inline(always)]
    fn bits(x: u32, y: u32, z: u32) -> u32 {
        1 << (y & 15) | 1 << (16 + ((z & 0b1100) | (x >> 2 & 0b11)))
    }
}

impl Clone for TickPlaces {
    fn clone(&self) -> Self {
        // Relaxed: the value depends on nothing but the blocks, which nobody writes meanwhile.
        Self(AtomicU32::new(self.0.load(Ordering::Relaxed)))
    }
}

impl PartialEq for TickPlaces {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for TickPlaces {}

/// One 16×16×16 section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    blocks: PalettedContainer<BlockStates>,
    biomes: PalettedContainer<BlockBiomes>,
    summary: SectionSummary,
    tick_places: TickPlaces,
}

impl Section {
    /// A section from parts this crate took from a section itself (cold chunks): not checked,
    /// the summary not counted again.
    pub(crate) fn from_trusted(
        blocks: PalettedContainer<BlockStates>,
        biomes: PalettedContainer<BlockBiomes>,
        summary: SectionSummary,
    ) -> Self {
        Self {
            blocks,
            biomes,
            summary,
            tick_places: TickPlaces::default(),
        }
    }

    /// The section in an allocation of its own, or `previous` if it is the same and holds one block
    /// and one biome: most of a chunk's sections are air below each other, which share one until
    /// a block is written there.
    pub fn shared(self, previous: Option<&Arc<Section>>) -> Arc<Section> {
        let uniform = self.blocks.single().is_some() && self.biomes.single().is_some();
        match previous {
            Some(previous) if uniform && **previous == self => Arc::clone(previous),
            _ => Arc::new(self),
        }
    }

    /// Heap bytes of the section with its containers (`/soulshale memory`).
    pub fn heap_bytes(&self) -> usize {
        size_of::<Section>() + self.blocks.heap_bytes() + self.biomes.heap_bytes()
    }

    /// A section filled with one block state and one biome.
    pub fn new(block: BlockStateId, biome: BiomeId) -> Self {
        Self::from_containers(PalettedContainer::new(block), PalettedContainer::new(biome))
    }

    /// A section from stored parts: block palette and packed data as on the wire (validated
    /// like [`PalettedContainer::from_parts`]) and the biomes. The summary is counted in the
    /// same pass that checks the block indices.
    pub fn from_parts(
        bits: u8,
        palette: &[u16],
        data: &[crate::bits::Word],
        biomes: PalettedContainer<BlockBiomes>,
    ) -> Result<Self, DecodeError> {
        let mut counts = [0u32; 256];
        let blocks = PalettedContainer::from_parts_counted(bits, palette, data, &mut counts)?;
        let mut section = Self {
            blocks,
            biomes,
            summary: SectionSummary::default(),
            tick_places: TickPlaces::default(),
        };
        match section.blocks.data() {
            ContainerData::Indirect { palette, .. } => {
                for (&state, &count) in palette.iter().zip(&counts) {
                    if count > 0 {
                        section.summary.add(
                            facts::block_flags(state),
                            u16::try_from(count).unwrap_or(u16::MAX),
                        );
                    }
                }
            }
            _ => section.recalculate_summary(),
        }
        Ok(section)
    }

    /// A section of block states stored column by column (`column(c)`: the 16 states of column
    /// `x + z * 16` bottom up, [`PalettedContainer::from_columns_counted`]) and `biomes`; the
    /// summary is counted while the palette is built.
    #[inline]
    pub fn from_columns<'a>(
        column: impl Fn(usize) -> &'a [BlockStateId; 16],
        biomes: PalettedContainer<BlockBiomes>,
    ) -> Self {
        let mut counts = [0u32; 256];
        let blocks = PalettedContainer::from_columns_counted(column, &mut counts);
        let mut section = Self {
            blocks,
            biomes,
            summary: SectionSummary::default(),
            tick_places: TickPlaces::default(),
        };
        match section.blocks.data() {
            ContainerData::Indirect { palette, .. } => {
                for (&state, &count) in palette.iter().zip(&counts) {
                    if count > 0 {
                        section.summary.add(
                            facts::block_flags(state),
                            u16::try_from(count).unwrap_or(u16::MAX),
                        );
                    }
                }
            }
            _ => section.recalculate_summary(),
        }
        section
    }

    /// A section from containers; the summary is computed.
    pub fn from_containers(
        blocks: PalettedContainer<BlockStates>,
        biomes: PalettedContainer<BlockBiomes>,
    ) -> Self {
        let mut section = Self {
            blocks,
            biomes,
            summary: SectionSummary::default(),
            tick_places: TickPlaces::default(),
        };
        section.recalculate_summary();
        section
    }

    /// Block states.
    #[inline]
    pub fn blocks(&self) -> &PalettedContainer<BlockStates> {
        &self.blocks
    }

    /// Biomes, one per block (Vanilla 26.4 `LevelChunkSection.biomes`).
    #[inline]
    pub fn biomes(&self) -> &PalettedContainer<BlockBiomes> {
        &self.biomes
    }

    /// Biomes, mutable (biomes do not affect the summary).
    #[inline]
    pub fn biomes_mut(&mut self) -> &mut PalettedContainer<BlockBiomes> {
        &mut self.biomes
    }

    /// The summary.
    #[inline]
    pub fn summary(&self) -> SectionSummary {
        self.summary
    }

    /// Block state at local coordinates (0..16).
    #[inline(always)]
    pub fn block(&self, x: u32, y: u32, z: u32) -> BlockStateId {
        self.blocks.get_at(x, y, z)
    }

    /// Whether a block at one of `picks` (local coordinates, 0..16), or its fluid, ticks
    /// randomly; no pick after the first such one is taken. `None`, with no pick taken, for a
    /// section without a palette.
    ///
    /// For many picks per section: `ticking` holds which entries of the palette tick, so a pick
    /// reads only its packed index. It is made anew only for another palette.
    #[inline]
    pub fn any_ticks_randomly(
        &self,
        ticking: &mut TickingPalette,
        picks: impl Iterator<Item = (u32, u32, u32)>,
    ) -> Option<bool> {
        let ContainerData::Indirect {
            bits,
            palette,
            data,
        } = self.blocks.data()
        else {
            return None;
        };
        ticking.update(palette);
        let picks = picks.map(|(x, y, z)| BlockStates::index(x, y, z));
        Some(bits::any(data, *bits, picks, |id| {
            ticking.ticks[(id & 255) as usize]
        }))
    }

    /// Whether the block at local coordinates (0..16) or its fluid may tick randomly; `false` is
    /// certain. Reads no block but in the first call for a section.
    #[inline(always)]
    pub fn may_tick_at(&self, x: u32, y: u32, z: u32) -> bool {
        let mut places = self.tick_places.0.load(Ordering::Relaxed);
        if places == 0 {
            places = self.find_tick_places();
        }
        let bits = TickPlaces::bits(x, y, z);
        places & bits == bits
    }

    /// Works out [`TickPlaces`]. Several threads may do it at once: they find the same.
    #[cold]
    #[inline(never)]
    fn find_tick_places(&self) -> u32 {
        const TICKING: u8 = facts::RANDOM_TICKING | facts::FLUID_RANDOM_TICKING;
        let mut states = [0; 4096];
        self.blocks.copy_to(&mut states);
        let mut places = 0;
        // Runs of the same state are long, so most entries repeat the one before.
        let (mut last, mut ticks) = (states[0], facts::block_flags(states[0]) & TICKING != 0);
        for (y, layer) in (0..).zip(states.as_chunks::<256>().0) {
            for (z, row) in (0..).zip(layer.as_chunks::<16>().0) {
                for (x, &state) in (0..).zip(row) {
                    if state != last {
                        (last, ticks) = (state, facts::block_flags(state) & TICKING != 0);
                    }
                    if ticks {
                        places |= TickPlaces::bits(x, y, z);
                    }
                }
            }
        }
        if places == 0 {
            // Nothing ticks: any one layer without a cell says so and is not 0.
            places = 1;
        }
        self.tick_places.0.store(places, Ordering::Relaxed);
        places
    }

    /// Prefetch hint for the block at local coordinates (0..16).
    #[inline(always)]
    pub fn prefetch_block(&self, x: u32, y: u32, z: u32) {
        self.blocks.prefetch_at(x, y, z);
    }

    /// Prefetch hint for the blocks of the whole section.
    #[inline]
    pub fn prefetch_blocks(&self) {
        match self.blocks.data() {
            ContainerData::Single(_) => {}
            ContainerData::Indirect { palette, data, .. } => {
                prefetch::lines(palette.as_slice());
                prefetch::lines(&**data);
            }
            ContainerData::Direct { data, .. } => prefetch::lines(&**data),
        }
    }

    /// Sets a block state and returns the previous one; the summary follows.
    #[inline]
    pub fn set_block(&mut self, x: u32, y: u32, z: u32, state: BlockStateId) -> BlockStateId {
        let old = self.blocks.set_at(x, y, z, state);
        if old != state {
            let (old_flags, new_flags) = (facts::block_flags(old), facts::block_flags(state));
            if old_flags != new_flags {
                self.summary.remove(old_flags);
                self.summary.add(new_flags, 1);
            }
            let places = self.tick_places.0.get_mut();
            if *places != 0
                && new_flags & (facts::RANDOM_TICKING | facts::FLUID_RANDOM_TICKING) != 0
            {
                *places |= TickPlaces::bits(x, y, z);
            }
        }
        old
    }

    /// Replaces every block state (`values` in index order) with a container made for them:
    /// no unused palette entries and the fewest bits.
    pub(crate) fn replace_blocks(&mut self, values: &[BlockStateId; 4096]) {
        self.blocks = PalettedContainer::from_values(values);
        self.recalculate_summary();
    }

    /// Fills the section with one block state.
    pub fn fill_blocks(&mut self, state: BlockStateId) {
        self.blocks.fill(state);
        self.recalculate_summary();
    }

    /// Biome at local block coordinates (0..16).
    #[inline]
    pub fn biome(&self, x: u32, y: u32, z: u32) -> BiomeId {
        self.biomes.get_at(x, y, z)
    }

    /// Recomputes the summary from the block states (`recalcBlockCounts`).
    pub fn recalculate_summary(&mut self) {
        let mut summary = SectionSummary::default();
        self.blocks.for_each_count(|state, count| {
            summary.add(
                facts::block_flags(state),
                u16::try_from(count).unwrap_or(u16::MAX),
            );
        });
        self.summary = summary;
        self.tick_places = TickPlaces::default();
    }

    /// Bytes [`write`](Self::write) appends.
    #[inline]
    pub fn serialized_size(&self) -> usize {
        4 + self.blocks.serialized_size() + self.biomes.serialized_size()
    }

    /// Appends the wire form (`LevelChunkSection.write`).
    pub fn write(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.summary.non_air.to_be_bytes());
        out.extend_from_slice(&self.summary.fluids.to_be_bytes());
        self.blocks.write(out);
        self.biomes.write(out);
    }

    /// Reads the wire form; the summary is recomputed, the sent counts are ignored.
    pub fn read(input: &mut &[u8]) -> Result<Self, DecodeError> {
        wire::read_array::<4>(input)?;
        let blocks = PalettedContainer::read(input)?;
        let biomes = PalettedContainer::read(input)?;
        Ok(Self::from_containers(blocks, biomes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{self, AIR, STONE, TICKING, WATER};

    #[test]
    fn summary_follows_changes() {
        test_support::install();
        let mut section = Section::new(AIR, 0);
        assert!(section.summary().is_empty());
        section.set_block(0, 0, 0, STONE);
        section.set_block(1, 0, 0, WATER);
        section.set_block(2, 0, 0, TICKING);
        section.set_block(2, 0, 0, TICKING);
        section.set_block(3, 0, 0, STONE);
        section.set_block(3, 0, 0, AIR);
        let summary = section.summary();
        assert_eq!(summary.non_air, 3);
        assert_eq!(summary.fluids, 1);
        assert_eq!(summary.ticking_fluids, 1);
        assert_eq!(summary.ticking_blocks, 1);
        assert!(summary.is_randomly_ticking());
        let mut copy = section.clone();
        copy.recalculate_summary();
        assert_eq!(copy.summary(), summary);
    }

    /// No block that ticks is ever left out, whatever was written before and after the places
    /// were worked out, and places without one are told apart.
    #[test]
    fn places_of_ticking_blocks_follow_every_write() {
        test_support::install();
        let check = |section: &Section| {
            for i in 0..4096u32 {
                let (x, y, z) = (i & 15, i >> 8, i >> 4 & 15);
                let flags = facts::block_flags(section.block(x, y, z));
                let ticks = flags & (facts::RANDOM_TICKING | facts::FLUID_RANDOM_TICKING) != 0;
                assert!(section.may_tick_at(x, y, z) || !ticks, "{x} {y} {z}");
            }
        };
        assert_eq!(size_of::<TickPlaces>(), 4);
        let mut section = Section::new(STONE, 0);
        assert!(!section.may_tick_at(0, 0, 0));
        section.set_block(5, 9, 14, TICKING);
        assert!(section.may_tick_at(5, 9, 14));
        assert!(!section.may_tick_at(5, 8, 14) && !section.may_tick_at(8, 9, 14));
        let mut seed = 1u32;
        for round in 0..3000 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let at = seed >> 12;
            let state = [AIR, STONE, WATER, TICKING][(seed >> 28 & 3) as usize];
            section.set_block(at & 15, at >> 4 & 15, at >> 8 & 15, state);
            if round % 300 == 0 {
                check(&section);
                check(&section.clone());
            }
        }
        let mut values = [STONE; 4096];
        values[77] = TICKING;
        section.replace_blocks(&values);
        check(&section);
        section.fill_blocks(TICKING);
        check(&section);
    }

    #[test]
    fn picks_stop_at_the_first_ticking_block() {
        test_support::install();
        let mut ticking = TickingPalette::default();
        assert_eq!(
            Section::new(TICKING, 0).any_ticks_randomly(&mut ticking, std::iter::empty()),
            None
        );
        let mut section = Section::new(STONE, 0);
        // More states than fit in 4 bits, so the palette grows after the first round.
        for states in [2, 20] {
            for (x, state) in (0..states).zip(STONE + 1..) {
                section.set_block(x % 16, 9, x / 16, state);
            }
            section.set_block(3, 4, 5, TICKING);
            section.set_block(6, 7, 8, WATER);
            let mut all = (0..4096).map(|i| (i & 15, i >> 8, i >> 4 & 15));
            loop {
                let from = all.clone();
                let found = section.any_ticks_randomly(&mut ticking, &mut all).unwrap();
                let ticks = |&(x, y, z): &(u32, u32, u32)| {
                    let flags = facts::block_flags(section.block(x, y, z));
                    flags & (facts::RANDOM_TICKING | facts::FLUID_RANDOM_TICKING) != 0
                };
                let mut rest = from;
                assert_eq!(found, rest.any(|p| ticks(&p)));
                assert!(rest.eq(all.clone()), "no pick more or less is taken");
                if !found {
                    break;
                }
            }
        }
    }

    #[test]
    fn wire_form() {
        test_support::install();
        let mut out = vec![];
        Section::new(AIR, 5).write(&mut out);
        assert_eq!(out, [0, 0, 0, 0, 0, 0, 0, 5]);

        let mut section = Section::new(STONE, 1);
        section.set_block(4, 5, 6, WATER);
        out.clear();
        section.write(&mut out);
        assert_eq!(out.len(), section.serialized_size());
        assert_eq!(&out[..4], [0x10, 0x00, 0, 1]);
        let read = Section::read(&mut out.as_slice()).unwrap();
        assert_eq!(read, section);
    }
}
