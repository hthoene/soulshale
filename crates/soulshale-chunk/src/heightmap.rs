//! Heightmaps in Vanilla's packed layout.
//!
//! Vanilla: `net.minecraft.world.level.levelgen.Heightmap`. Each of the 256 columns (index
//! `x + z * 16`) stores the first free Y above the highest matching block, minus the chunk's
//! minimum Y, in `ceil_log2(height + 1)` bits.

use crate::bits::{self, Word};
use crate::facts;

/// Heightmap types with their protocol ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum HeightmapKind {
    /// Non-air blocks, during generation.
    WorldSurfaceWg = 0,
    /// Non-air blocks.
    WorldSurface = 1,
    /// Motion-blocking blocks, during generation.
    OceanFloorWg = 2,
    /// Motion-blocking blocks.
    OceanFloor = 3,
    /// Motion-blocking blocks or fluids.
    MotionBlocking = 4,
    /// Motion-blocking blocks except leaves, or fluids.
    MotionBlockingNoLeaves = 5,
}

impl HeightmapKind {
    /// All types in id order.
    pub const ALL: [Self; 6] = [
        Self::WorldSurfaceWg,
        Self::WorldSurface,
        Self::OceanFloorWg,
        Self::OceanFloor,
        Self::MotionBlocking,
        Self::MotionBlockingNoLeaves,
    ];

    /// Types a live (full) chunk keeps, in the order `LevelChunk.setBlockState` updates them.
    pub const LIVE: [Self; 4] = [
        Self::MotionBlocking,
        Self::MotionBlockingNoLeaves,
        Self::OceanFloor,
        Self::WorldSurface,
    ];

    /// Protocol id.
    #[inline]
    pub const fn id(self) -> u8 {
        self as u8
    }

    /// Sent to the client (`Usage.CLIENT`).
    #[inline]
    pub const fn sent_to_client(self) -> bool {
        matches!(
            self,
            Self::WorldSurface | Self::MotionBlocking | Self::MotionBlockingNoLeaves
        )
    }

    /// Whether a block with these flags counts for this heightmap (`isOpaque` predicate).
    #[inline]
    pub const fn matches(self, flags: u8) -> bool {
        match self {
            Self::WorldSurfaceWg | Self::WorldSurface => flags & facts::AIR == 0,
            Self::OceanFloorWg | Self::OceanFloor => flags & facts::BLOCKS_MOTION != 0,
            Self::MotionBlocking => flags & (facts::BLOCKS_MOTION | facts::FLUID) != 0,
            Self::MotionBlockingNoLeaves => {
                flags & (facts::BLOCKS_MOTION_NO_LEAVES | facts::FLUID) != 0
            }
        }
    }
}

/// Words of a heightmap with all columns at the minimum Y (more than any height needs).
static FLAT: [Word; 128] = [[0; 8]; 128];

/// One heightmap: 256 heights relative to the chunk's minimum Y.
#[derive(Debug, Clone)]
pub struct Heightmap {
    bits: u8,
    /// Empty while all columns are at the minimum Y and none was set: a chunk without blocks yet.
    data: Box<[Word]>,
}

impl PartialEq for Heightmap {
    fn eq(&self, other: &Self) -> bool {
        self.bits == other.bits && self.raw() == other.raw()
    }
}

impl Eq for Heightmap {}

impl Heightmap {
    /// A heightmap for a chunk of `height` blocks, all columns at the minimum Y.
    pub fn new(height: u32) -> Self {
        let bits = facts::ceil_log2(height + 1);
        Self {
            bits,
            data: Box::default(),
        }
    }

    /// The packed words for writing.
    #[inline]
    fn words_mut(&mut self) -> &mut [Word] {
        if self.data.is_empty() {
            self.data = bits::zeroed(256, self.bits);
        }
        &mut self.data
    }

    /// A heightmap for a chunk of `height` blocks with the given heights relative to the
    /// minimum Y, by column (`x + z * 16`).
    pub fn from_heights(height: u32, heights: &[u32; 256]) -> Self {
        let mut map = Self::new(height);
        let bits = map.bits;
        for (word, heights) in
            (map.words_mut().iter_mut()).zip(heights.chunks(bits::per_word(bits)))
        {
            let packed = (heights.iter().rev()).fold(0, |packed, &relative| {
                debug_assert!(relative <= height);
                packed << bits | u64::from(relative)
            });
            *word = packed.to_be_bytes();
        }
        map
    }

    /// A heightmap from stored packed words (`Heightmap.setRawData`) for a chunk of `height`
    /// blocks; `None` if the word count does not match or a height lies above the chunk.
    pub fn from_raw(height: u32, words: &[Word]) -> Option<Self> {
        let mut map = Self::new(height);
        if words.len() != bits::words_for(256, map.bits) {
            return None;
        }
        map.data = words.into();
        (0..256)
            .all(|i| bits::get(&map.data, map.bits, i) <= height)
            .then_some(map)
    }

    /// Bits per entry.
    #[inline]
    pub fn bits(&self) -> u8 {
        self.bits
    }

    /// Packed words, big-endian (`getRawData`).
    #[inline]
    pub fn raw(&self) -> &[Word] {
        if self.data.is_empty() {
            &FLAT[..bits::words_for(256, self.bits)]
        } else {
            &self.data
        }
    }

    /// Height of a column relative to the minimum Y.
    #[inline]
    pub fn get(&self, x: u32, z: u32) -> u32 {
        if self.data.is_empty() {
            return 0;
        }
        bits::get(&self.data, self.bits, ((z & 15) * 16 + (x & 15)) as usize)
    }

    /// Prefetch hint for the whole heightmap.
    #[inline]
    pub fn prefetch(&self) {
        for word in self.data.iter().step_by(8).chain(self.data.last()) {
            soulshale_base::prefetch::read(word);
        }
    }

    /// Sets the height of a column relative to the minimum Y.
    #[inline]
    pub fn set(&mut self, x: u32, z: u32, relative: u32) {
        if relative == 0 && self.data.is_empty() {
            return;
        }
        let bits = self.bits;
        bits::set(
            self.words_mut(),
            bits,
            ((z & 15) * 16 + (x & 15)) as usize,
            relative,
        );
    }
}

/// The heightmaps a chunk keeps, by type.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Heightmaps {
    maps: [Option<Heightmap>; 6],
}

impl Heightmaps {
    /// Heap bytes of the heightmaps' data (`/soulshale memory`).
    pub fn heap_bytes(&self) -> usize {
        self.maps
            .iter()
            .flatten()
            .map(|m| std::mem::size_of_val::<[Word]>(&m.data))
            .sum()
    }

    /// Heightmaps of the given types for a chunk of `height` blocks.
    pub fn new(height: u32, kinds: &[HeightmapKind]) -> Self {
        let mut maps = Self::default();
        for &kind in kinds {
            maps.maps[usize::from(kind.id())] = Some(Heightmap::new(height));
        }
        maps
    }

    /// The heightmap of a type, if kept.
    #[inline]
    pub fn get(&self, kind: HeightmapKind) -> Option<&Heightmap> {
        self.maps[usize::from(kind.id())].as_ref()
    }

    /// The heightmap of a type, mutable, if kept.
    #[inline]
    pub fn get_mut(&mut self, kind: HeightmapKind) -> Option<&mut Heightmap> {
        self.maps[usize::from(kind.id())].as_mut()
    }

    /// Keeps `map` as the heightmap of a type, or none.
    pub(crate) fn keep(&mut self, kind: HeightmapKind, map: Option<Heightmap>) {
        self.maps[usize::from(kind.id())] = map;
    }

    /// Kept heightmaps in id order.
    pub fn iter(&self) -> impl Iterator<Item = (HeightmapKind, &Heightmap)> {
        HeightmapKind::ALL
            .into_iter()
            .zip(&self.maps)
            .filter_map(|(kind, map)| map.as_ref().map(|map| (kind, map)))
    }
}

#[cfg(test)]
mod tests {
    use super::Heightmap;

    #[test]
    fn heights_at_once_are_the_heights_one_by_one() {
        for height in [1, 16, 128, 384, 4064] {
            let mut heights = [0; 256];
            let mut expected = Heightmap::new(height);
            for (i, relative) in (0..).zip(&mut heights) {
                *relative = i * 37 % (height + 1);
                expected.set(i & 15, i >> 4, *relative);
            }
            assert_eq!(Heightmap::from_heights(height, &heights), expected);
        }
    }
}
