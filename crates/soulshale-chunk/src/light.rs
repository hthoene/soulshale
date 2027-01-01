//! Light nibbles per section.
//!
//! Vanilla: `net.minecraft.world.level.chunk.DataLayer`. Index `y << 8 | z << 4 | x`, two levels
//! per byte, the even index in the low nibble.

use soulshale_base::SharedArray;

use crate::packet::SectionMask;

/// Bytes of one full nibble array.
pub const NIBBLE_BYTES: usize = 2048;

/// Light levels of one section.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum LightNibbles {
    /// No light data for this section. On the wire neither mask bit is set; for sky light the
    /// client then uses the data above (full sky light above the highest data layer).
    #[default]
    Absent,
    /// The same level everywhere, without an array.
    Uniform(u8),
    /// Full array, shared copy-on-write.
    Data(SharedArray<[u8; NIBBLE_BYTES]>),
}

#[inline]
const fn nibble_index(x: u32, y: u32, z: u32) -> usize {
    (((y & 15) << 8) | ((z & 15) << 4) | (x & 15)) as usize
}

impl LightNibbles {
    /// A new sky layer under the layers `above` (`SkyLightSectionStorage.createDataLayer`): the
    /// bottom row of the next data above, full sky light above all data. An absent sky layer
    /// reads as this.
    pub fn sky_below(above: &[LightNibbles]) -> LightNibbles {
        let next = above.iter().find_map(|layer| match layer {
            LightNibbles::Absent => None,
            other => Some(other),
        });
        match next {
            None => LightNibbles::Uniform(15),
            Some(LightNibbles::Data(data)) => {
                let row = &data[..128];
                let first = row[0];
                if first & 15 == first >> 4 && row.iter().all(|&byte| byte == first) {
                    return LightNibbles::Uniform(first & 15);
                }
                let mut bytes = [0; NIBBLE_BYTES];
                for rows in bytes.as_chunks_mut::<128>().0 {
                    rows.copy_from_slice(row);
                }
                LightNibbles::Data(SharedArray::new(bytes))
            }
            Some(other) => other.clone(),
        }
    }

    /// Whether both hold the same levels (an absent layer reads as 0).
    pub fn same_levels(&self, other: &LightNibbles) -> bool {
        let uniform = |layer: &LightNibbles| match layer {
            LightNibbles::Absent => Some(0),
            LightNibbles::Uniform(level) => Some(*level),
            LightNibbles::Data(_) => None,
        };
        match (self, other) {
            (LightNibbles::Data(a), LightNibbles::Data(b)) => a == b,
            (LightNibbles::Data(data), layer) | (layer, LightNibbles::Data(data)) => {
                let byte = uniform(layer).unwrap_or(0) * 17;
                data.iter().all(|&b| b == byte)
            }
            (a, b) => uniform(a) == uniform(b),
        }
    }

    /// Level at local coordinates; `Absent` reads as 0.
    #[inline]
    pub fn get(&self, x: u32, y: u32, z: u32) -> u8 {
        match self {
            Self::Absent => 0,
            Self::Uniform(level) => *level,
            Self::Data(data) => {
                let index = nibble_index(x, y, z);
                (data[index >> 1] >> ((index & 1) * 4)) & 15
            }
        }
    }

    /// Sets the level at local coordinates; a uniform layer gets an array only when it changes.
    #[inline]
    pub fn set(&mut self, x: u32, y: u32, z: u32, level: u8) {
        if let Self::Uniform(current) = self
            && *current == level
        {
            return;
        }
        let data = self.data_mut();
        let index = nibble_index(x, y, z);
        let shift = (index & 1) * 4;
        let byte = &mut data[index >> 1];
        *byte = (*byte & !(15 << shift)) | ((level & 15) << shift);
    }

    /// Sets every level (`DataLayer.fill`).
    #[inline]
    pub fn fill(&mut self, level: u8) {
        *self = Self::Uniform(level & 15);
    }

    /// The array, created from the uniform level or zero if needed, copied if shared.
    pub fn data_mut(&mut self) -> &mut [u8; NIBBLE_BYTES] {
        if !matches!(self, Self::Data(_)) {
            *self = Self::Data(SharedArray::new(self.to_bytes()));
        }
        match self {
            Self::Data(data) => SharedArray::make_mut(data),
            _ => unreachable!(),
        }
    }

    /// Raises every level to at least the level of `other` at the same position.
    pub fn merge_max(&mut self, other: &LightNibbles) {
        match (&*self, other) {
            (_, Self::Absent) => {}
            (Self::Absent, _) => *self = other.clone(),
            (Self::Uniform(a), Self::Uniform(b)) => *self = Self::Uniform((*a).max(*b)),
            (Self::Uniform(15), _) | (_, Self::Uniform(0)) => {}
            (Self::Data(a), Self::Data(b)) if SharedArray::ptr_eq(a, b) => {}
            _ => {
                let theirs = other.to_bytes();
                let mine = self.data_mut();
                for (mine, theirs) in mine.iter_mut().zip(theirs) {
                    let low = (*mine & 15).max(theirs & 15);
                    let high = (*mine >> 4).max(theirs >> 4);
                    *mine = high << 4 | low;
                }
            }
        }
    }

    /// The full array (materialised for uniform and absent layers).
    pub fn to_bytes(&self) -> [u8; NIBBLE_BYTES] {
        match self {
            Self::Absent => [0; NIBBLE_BYTES],
            Self::Uniform(level) => [(level & 15) * 0x11; NIBBLE_BYTES],
            Self::Data(data) => **data,
        }
    }
}

/// Most layers a chunk has (a section and its two borders more than [`crate::chunk::MAX_SECTIONS`]).
const MAX_LAYERS: usize = crate::chunk::MAX_SECTIONS + 2;

/// What [`Layers`] without a list read as.
static ABSENT: [LightNibbles; MAX_LAYERS] = [const { LightNibbles::Absent }; MAX_LAYERS];

/// The layers of one light type. A chunk not lit yet and one without sky light have no data in
/// any: they keep no list.
#[derive(Clone)]
struct Layers {
    /// Empty while all layers are absent and none was written.
    list: Box<[LightNibbles]>,
    len: usize,
}

impl Layers {
    fn absent(len: usize) -> Self {
        assert!(len <= MAX_LAYERS, "too many light layers");
        Self {
            list: Box::default(),
            len,
        }
    }
}

impl std::ops::Deref for Layers {
    type Target = [LightNibbles];

    #[inline]
    fn deref(&self) -> &[LightNibbles] {
        if self.list.is_empty() {
            &ABSENT[..self.len]
        } else {
            &self.list
        }
    }
}

impl std::ops::DerefMut for Layers {
    #[inline]
    fn deref_mut(&mut self) -> &mut [LightNibbles] {
        if self.list.is_empty() {
            self.list = ABSENT[..self.len].into();
        }
        &mut self.list
    }
}

impl PartialEq for Layers {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for Layers {}

impl std::fmt::Debug for Layers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

/// Sky and block light of a chunk: one layer per section plus one below and one above.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkLight {
    sky: Layers,
    block: Layers,
    /// Columns (bit `x + z * 16`) whose sky light sources were taken from the blocks when the
    /// chunk was loaded and that had no block change since (`ChunkSkyLightSources.fillFrom`
    /// tests no edge below the bottom block): a change there treats the column as open below
    /// the world if it is open down to its bottom block, whatever the stored light says.
    reset_sources: Option<Box<[u64; 4]>>,
    /// The light the lit chunks around carry into this chunk is missing: its light was
    /// initialised again after they were lit (a chunk stored before its light step and loaded
    /// again), or sky layers were added after they were lit. Its light step gathers that light
    /// ([`Self::set_gathers_lit_neighbours`]). Not stored.
    gather: bool,
}

impl ChunkLight {
    /// Copies the layer arrays nothing else shares into new allocations
    /// ([`crate::chunk::Chunk::compact`]).
    pub fn compact(&mut self) {
        let copy = |layers: &Layers| Layers {
            len: layers.len,
            list: layers
                .list
                .iter()
                .map(|layer| match layer {
                    LightNibbles::Data(data) if SharedArray::is_unique(data) => {
                        LightNibbles::Data(SharedArray::new(**data))
                    }
                    other => other.clone(),
                })
                .collect(),
        };
        self.sky = copy(&self.sky);
        self.block = copy(&self.block);
    }

    /// Heap bytes of the light arrays (shared arrays count fully; `/soulshale memory`).
    pub fn heap_bytes(&self) -> usize {
        let layer = |n: &LightNibbles| match n {
            LightNibbles::Data(_) => NIBBLE_BYTES,
            LightNibbles::Absent | LightNibbles::Uniform(_) => 0,
        };
        (self.sky.list.len() + self.block.list.len()) * size_of::<LightNibbles>()
            + self
                .sky
                .iter()
                .chain(self.block.iter())
                .map(layer)
                .sum::<usize>()
    }

    /// Light for `section_count` sections, all absent. Without sky light the sky layers stay
    /// absent.
    pub fn new(section_count: usize) -> Self {
        let layers = section_count + 2;
        Self {
            sky: Layers::absent(layers),
            block: Layers::absent(layers),
            reset_sources: None,
            gather: false,
        }
    }

    /// Sets whether the next light step of the chunk also propagates the sources of its lit
    /// neighbours into it, because the light they carry into it is missing.
    pub fn set_gathers_lit_neighbours(&mut self, gather: bool) {
        self.gather = gather;
    }

    /// See [`Self::set_gathers_lit_neighbours`].
    #[inline]
    pub fn gathers_lit_neighbours(&self) -> bool {
        self.gather
    }

    /// Marks the sky light sources of every column as taken from the blocks (a chunk loaded
    /// with its light, `ChunkSkyLightSources.fillFrom`).
    pub fn reset_sky_sources(&mut self) {
        self.reset_sources = Some(Box::new([u64::MAX; 4]));
    }

    /// Whether the sky light sources of column `x + z * 16` are still the ones taken from the
    /// blocks at load ([`Self::reset_sky_sources`]).
    #[inline]
    pub fn sky_sources_reset(&self, column: usize) -> bool {
        self.reset_sources.as_ref().is_some_and(|bits| {
            bits.get(column >> 6)
                .is_some_and(|word| word & (1 << (column & 63)) != 0)
        })
    }

    /// Ends [`Self::sky_sources_reset`] for a column (a block of it changed). Returns whether
    /// it was set.
    pub fn clear_sky_sources_reset(&mut self, column: usize) -> bool {
        let Some(bits) = self.reset_sources.as_mut() else {
            return false;
        };
        let Some(word) = bits.get_mut(column >> 6) else {
            return false;
        };
        let bit = 1 << (column & 63);
        let was = *word & bit != 0;
        *word &= !bit;
        if bits.iter().all(|&word| word == 0) {
            self.reset_sources = None;
        }
        was
    }

    /// Number of light sections (sections + 2); index 0 is the section below the chunk.
    #[inline]
    pub fn len(&self) -> usize {
        self.sky.len()
    }

    /// Always false; a chunk has at least the two border layers.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.sky.is_empty()
    }

    /// Sky light layers.
    #[inline]
    pub fn sky(&self) -> &[LightNibbles] {
        &self.sky
    }

    /// Sky light layers, mutable.
    #[inline]
    pub fn sky_mut(&mut self) -> &mut [LightNibbles] {
        &mut self.sky
    }

    /// Makes all sky light layers absent.
    pub fn clear_sky(&mut self) {
        self.sky = Layers::absent(self.sky.len);
    }

    /// Block light layers.
    #[inline]
    pub fn block(&self) -> &[LightNibbles] {
        &self.block
    }

    /// Raises every level of both light types to at least the level in `other` (same layout).
    /// An absent sky layer counts as full sky light and stays absent; an absent block layer
    /// below or above the chunk (one it keeps no light in) stays absent as well, and so does
    /// one inside it that gets no light.
    pub fn merge_max(&mut self, other: &ChunkLight) {
        for (mine, theirs) in self.sky.list.iter_mut().zip(other.sky.iter()) {
            if *mine != LightNibbles::Absent {
                mine.merge_max(theirs);
            }
        }
        let top = self.block.len() - 1;
        for (index, (mine, theirs)) in self.block.iter_mut().zip(other.block.iter()).enumerate() {
            if *mine == LightNibbles::Absent
                && (index == 0 || index == top || *theirs == LightNibbles::Uniform(0))
            {
                continue;
            }
            mine.merge_max(theirs);
        }
    }

    /// The sky and block light layers with data.
    pub fn present_layers(&self) -> (SectionMask, SectionMask) {
        let present = |layers: &[LightNibbles]| {
            let mut mask = SectionMask::default();
            for (index, layer) in layers.iter().take(MASK_BITS).enumerate() {
                if *layer != LightNibbles::Absent {
                    mask.set(index);
                }
            }
            mask
        };
        (present(&self.sky), present(&self.block))
    }

    /// This light without the data of `layers`.
    #[must_use]
    pub fn without_layers(&self, layers: &SectionMask) -> ChunkLight {
        let mut light = self.clone();
        for index in (0..light.len().min(MASK_BITS)).filter(|&i| layers.contains(i)) {
            light.sky[index] = LightNibbles::Absent;
            light.block[index] = LightNibbles::Absent;
        }
        light
    }

    /// Whether both keep data for the same layers.
    pub fn same_layers(&self, other: &ChunkLight) -> bool {
        let kept = |layers: &[LightNibbles]| {
            layers
                .iter()
                .map(|l| !matches!(l, LightNibbles::Absent))
                .collect::<Vec<_>>()
        };
        kept(self.sky()) == kept(other.sky()) && kept(self.block()) == kept(other.block())
    }

    /// Makes the layers of this light those of `other`, which holds all of its own light
    /// (same layout).
    pub fn adopt_layers(&mut self, other: &ChunkLight) {
        let mine = self.sky.iter_mut().chain(self.block.iter_mut());
        for (mine, theirs) in mine.zip(other.sky.iter().chain(other.block.iter())) {
            if *theirs == LightNibbles::Absent {
                *mine = LightNibbles::Absent;
            } else if *mine == LightNibbles::Absent {
                *mine = theirs.clone();
            }
        }
    }

    /// Adds the layers `other` keeps and this light lacks, where `other` holds only the light
    /// that is merged into this one (same layout). A sky layer continues the light above, as
    /// its levels read while it was absent: `other` may hold it dark, as this light may have
    /// lost it since ([`forget_unkept_light`]).
    pub fn add_layers(&mut self, other: &ChunkLight) {
        for (index, theirs) in other.sky.iter().enumerate().rev() {
            if *theirs != LightNibbles::Absent && self.sky[index] == LightNibbles::Absent {
                let mut layer = LightNibbles::sky_below(&self.sky[index + 1..]);
                layer.merge_max(theirs);
                self.sky[index] = layer;
            }
        }
        for (mine, theirs) in self.block.iter_mut().zip(other.block.iter()) {
            if *mine == LightNibbles::Absent {
                mine.clone_from(theirs);
            }
        }
    }

    /// Sets every level to 0; absent layers stay absent.
    pub fn darken(&mut self) {
        for layer in (self.sky.list.iter_mut()).chain(self.block.list.iter_mut()) {
            if *layer != LightNibbles::Absent {
                *layer = LightNibbles::Uniform(0);
            }
        }
    }

    /// Block light layers, mutable.
    #[inline]
    pub fn block_mut(&mut self) -> &mut [LightNibbles] {
        &mut self.block
    }
}

/// Layers a [`SectionMask`] holds.
pub const MASK_BITS: usize = 256;

/// The light layers kept around the sections with blocks of `chunks` (a chunk and its
/// neighbours): layer `i + 1` is section `i`.
pub fn kept_layers<'c>(chunks: impl IntoIterator<Item = &'c crate::Chunk>) -> SectionMask {
    let mut filled = SectionMask::default();
    for chunk in chunks {
        filled = filled.or(&chunk.filled_sections());
    }
    let above = filled.raised();
    filled.or(&above).or(&above.raised())
}

/// The layers `light` has data for although no block of `area` keeps them ([`kept_layers`]): the
/// light of blocks that are gone, until the light is computed again. `area` is the chunk of the
/// light first, then its eight neighbours; no layers if one of those that matter is unknown.
pub fn unkept_layers<'c>(
    light: &ChunkLight,
    area: impl IntoIterator<Item = Option<&'c crate::Chunk>>,
) -> SectionMask {
    let mut left = SectionMask::default();
    let layers = light.sky().iter().zip(light.block()).take(MASK_BITS);
    for (index, (sky, block)) in layers.enumerate() {
        if *sky != LightNibbles::Absent || *block != LightNibbles::Absent {
            left.set(index);
        }
    }
    for chunk in area {
        let Some(chunk) = chunk else {
            return SectionMask::default();
        };
        left = left.without(&kept_layers([chunk]));
        // Mostly after the chunk's own blocks.
        if left.is_empty() {
            break;
        }
    }
    left
}

/// The layers `light` has data for that only blocks around its `chunk` can keep: a client that
/// lacks the chunks around does not keep them, and stores the data for later. Not those that are
/// right whatever the light to come brings: full sky light with no blocks of the chunk above, and
/// no block light.
pub fn borrowed_layers(light: &ChunkLight, chunk: &crate::Chunk) -> SectionMask {
    let own = kept_layers([chunk]);
    let mut borrowed = SectionMask::default();
    let mut open = true;
    let layers = light.sky().iter().zip(light.block()).take(MASK_BITS);
    for (index, (sky, block)) in layers.enumerate().rev() {
        if own.contains(index) {
            open = false;
            continue;
        }
        let sky_stays =
            *sky == LightNibbles::Absent || (open && sky.same_levels(&LightNibbles::Uniform(15)));
        if !sky_stays || !block.same_levels(&LightNibbles::Absent) {
            borrowed.set(index);
        }
    }
    borrowed
}

/// What a chunk's light keeps when a neighbour unloads (`ThreadedLevelLightEngine
/// .updateChunkStatus`): Vanilla keeps light data for a section while a section within one
/// section of it, also in the neighbouring chunks, holds blocks; a section that only the
/// unloaded chunk kept loses its light (block light reads 0, sky light continues the layer
/// above). It does not come back when the neighbour loads again.
///
/// `lost` are the layers the unloaded chunk keeps ([`kept_layers`]) and neither the chunk
/// itself nor another chunk around it. Returns whether the light changed.
pub fn forget_unkept_light(light: &mut ChunkLight, lost: &SectionMask) -> bool {
    let top = light.len() - 1;
    let mut changed = false;
    for layer in (0..light.len()).filter(|&layer| lost.contains(layer)) {
        let forgotten = if layer == 0 || layer == top {
            LightNibbles::Absent
        } else {
            LightNibbles::Uniform(0)
        };
        if light.block[layer] != forgotten {
            light.block[layer] = forgotten;
            changed = true;
        }
        if light.sky[layer] != LightNibbles::Absent {
            light.sky[layer] = LightNibbles::Absent;
            changed = true;
        }
    }
    changed
}

/// What a chunk's light gets back when a neighbour loads again, the reverse of
/// [`forget_unkept_light`]: Vanilla creates the data layers of the sections it keeps again
/// because of the neighbour (block light empty, sky light a copy of the bottom row of the data
/// above, `SkyLightSectionStorage.createDataLayer`) and sends them to clients. Sky light layers
/// above all data and the one above the world stay absent (full sky light either way).
///
/// `created` are the layers the loaded chunk keeps and none of the others around.
pub fn restore_kept_light(light: &mut ChunkLight, created: &SectionMask) {
    let top = light.len() - 1;
    for layer in (0..light.len()).filter(|&layer| created.contains(layer)) {
        if light.block[layer] == LightNibbles::Absent {
            light.block[layer] = LightNibbles::Uniform(0);
        }
        if layer == top || light.sky[layer] != LightNibbles::Absent {
            continue;
        }
        let above = light.sky[layer + 1..]
            .iter()
            .find(|above| **above != LightNibbles::Absent);
        light.sky[layer] = match above {
            None => continue,
            Some(LightNibbles::Data(data)) => {
                let mut bytes = [0; NIBBLE_BYTES];
                for row in bytes.as_chunks_mut::<128>().0 {
                    row.copy_from_slice(&data[..128]);
                }
                LightNibbles::Data(SharedArray::new(bytes))
            }
            Some(uniform) => uniform.clone(),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{self, AIR, STONE};

    /// A sky layer lost while a neighbour's light step held it dark comes back with the light
    /// above it, not dark.
    #[test]
    fn an_added_sky_layer_continues_the_light_above() {
        let mut light = ChunkLight::new(4);
        let mut step = ChunkLight::new(4);
        step.sky_mut()[3] = LightNibbles::Uniform(0);
        light.add_layers(&step);
        assert_eq!(light.sky()[3], LightNibbles::Uniform(15));
        light.sky_mut()[3] = LightNibbles::Uniform(9);
        step.sky_mut()[2] = LightNibbles::Uniform(0);
        light.add_layers(&step);
        assert_eq!(light.sky()[2], LightNibbles::Uniform(9));
        assert_eq!(light.sky()[3], LightNibbles::Uniform(9));
        assert_eq!(light.sky()[1], LightNibbles::Absent);
    }

    #[test]
    fn nibbles() {
        let mut layer = LightNibbles::Uniform(15);
        layer.set(1, 2, 3, 15);
        assert_eq!(layer, LightNibbles::Uniform(15));
        layer.set(1, 2, 3, 4);
        assert_eq!(layer.get(1, 2, 3), 4);
        assert_eq!(layer.get(0, 2, 3), 15);
        let bytes = layer.to_bytes();
        // Index 2 << 8 | 3 << 4 | 1 = 561: byte 280, high nibble.
        assert_eq!(bytes[280], 0x4f);
        let shared = layer.clone();
        layer.set(0, 0, 0, 0);
        assert_eq!(shared.get(0, 0, 0), 15);
        assert_eq!(layer.get(0, 0, 0), 0);
    }

    fn left_out(light: &ChunkLight, chunk: &crate::Chunk) -> Vec<usize> {
        let borrowed = borrowed_layers(light, chunk);
        (0..light.len())
            .filter(|&layer| borrowed.contains(layer))
            .collect()
    }

    /// Under an edit that is not lit yet, the dark reaches over several layers: all of them stay
    /// out, not only the highest.
    #[test]
    fn layers_below_a_borrowed_one_are_borrowed_too() {
        test_support::install();
        let chunk = crate::Chunk::new(0, 128, 0, AIR);
        let mut light = ChunkLight::new(8);
        light.sky_mut()[..5].fill(LightNibbles::Uniform(0));
        light.sky_mut()[5..].fill(LightNibbles::Uniform(15));
        assert_eq!(left_out(&light, &chunk), [0, 1, 2, 3, 4]);
        light.sky_mut()[9] = LightNibbles::Uniform(0);
        light.block_mut()[7] = LightNibbles::Uniform(3);
        assert_eq!(left_out(&light, &chunk), [0, 1, 2, 3, 4, 7, 9]);
    }

    /// Layers the chunk's own blocks keep go out. Those below them stay out also where they read
    /// the same: the light to come may change what is above them.
    #[test]
    fn layers_below_own_ones_are_borrowed() {
        test_support::install();
        let mut chunk = crate::Chunk::new(0, 128, 0, AIR);
        // Keeps the layers 5 to 7.
        chunk.set_block(0, 5 * 16, 0, STONE);
        let mut light = ChunkLight::new(8);
        light.sky_mut()[2..8].fill(LightNibbles::Uniform(0));
        light.sky_mut()[8..].fill(LightNibbles::Uniform(15));
        assert_eq!(left_out(&light, &chunk), [2, 3, 4]);
        light.sky_mut()[2..8].fill(LightNibbles::Uniform(15));
        assert_eq!(left_out(&light, &chunk), [2, 3, 4]);
    }
}
