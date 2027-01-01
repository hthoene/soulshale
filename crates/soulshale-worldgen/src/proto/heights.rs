//! The heightmaps of a chunk during generation.

use std::sync::{Arc, OnceLock};

use soulshale_base::jcast;
use soulshale_chunk::{Heightmap, HeightmapKind, facts};
use soulshale_data::block::BlockState;

use super::{ProtoChunk, WgHeightmap};

/// The heights of one heightmap by column (`x + z * 16`). Every chunk waiting for its neighbours
/// keeps them: as small as the build height allows.
pub(super) type Columns = [i16; 256];

/// The heights of every heightmap of a chunk, by [`HeightmapKind::id`].
pub(super) type Heights = [Columns; 6];

/// A height as [`Columns`] have it.
#[allow(
    clippy::cast_possible_truncation,
    reason = "the build height lies within ±2032 (`DimensionType.MIN_Y`, `Y_SIZE`)"
)]
#[inline]
pub(super) fn narrow(height: i32) -> i16 {
    debug_assert!(i16::try_from(height).is_ok(), "height {height}");
    height as i16
}

/// The heights of a chunk without blocks. Most chunks around the players wait for a long time with
/// nothing but their structure starts: all of them share these.
pub(super) fn flat_heights(min_y: i32) -> Arc<Heights> {
    /// By the lowest section, which lies within ±128 (`DimensionType.MIN_Y`).
    static FLAT: [OnceLock<Arc<Heights>>; 256] = [const { OnceLock::new() }; 256];
    let new = || Arc::new([[narrow(min_y); 256]; 6]);
    let slot = usize::try_from((min_y >> 4) + 128);
    match slot.ok().and_then(|slot| FLAT.get(slot)) {
        Some(flat) => Arc::clone(flat.get_or_init(new)),
        None => new(),
    }
}

impl ProtoChunk {
    /// A chunk past the terrain stage from storage whose record has no world generation
    /// heightmaps ([`Self::restore_wg_heightmaps`]): Vanilla's `ProtoChunk.getHeight` primes such
    /// a heightmap from the blocks at its first use and keeps it (block changes update only the
    /// final ones). Features placed in the meantime count, the trees before the grass of the
    /// same decoration (#499).
    pub fn defer_wg_heightmaps(&mut self) {
        if self.terrain_done {
            self.lazy_wg = Some(Box::default());
        }
    }

    /// A chunk past the terrain stage from storage whose world generation heightmaps were stored
    /// (`SerializableChunkData` writes and reads every heightmap a chunk has): it goes on as if it
    /// had stayed in memory.
    pub(crate) fn restore_wg_heightmaps(&mut self, maps: [&Heightmap; 2]) {
        self.lazy_wg = None;
        for (kind, map) in [HeightmapKind::WorldSurfaceWg, HeightmapKind::OceanFloorWg]
            .into_iter()
            .zip(maps)
        {
            let heights = &mut Arc::make_mut(&mut self.heightmaps)[usize::from(kind.id())];
            for (height, column) in heights.iter_mut().zip(0u32..) {
                *height = narrow(self.min_y + map.get(column & 15, column >> 4).cast_signed());
            }
        }
    }

    /// The world generation heightmaps to store with a chunk past the terrain stage; `None`
    /// while they are [deferred](Self::defer_wg_heightmaps). `height` is the chunk's: between the
    /// steps its sections are not here.
    pub(crate) fn stored_wg_heightmaps(&self, height: u32) -> Option<[Heightmap; 2]> {
        let known = |lazy: &[OnceLock<_>; 2]| lazy.iter().all(|map| map.get().is_some());
        if !self.terrain_done || !self.lazy_wg.as_deref().is_none_or(known) {
            return None;
        }
        Some(
            [HeightmapKind::WorldSurfaceWg, HeightmapKind::OceanFloorWg].map(|kind| {
                Heightmap::from_heights(height, &self.above_bottom(self.heights(kind)))
            }),
        )
    }

    /// `heights` counted from the chunk's bottom, as [`Heightmap::from_heights`] takes them.
    pub(crate) fn above_bottom(&self, heights: &Columns) -> [u32; 256] {
        heights.map(|y| (i32::from(y) - self.min_y).cast_unsigned())
    }

    /// A chunk past the terrain stage from storage that Vanilla loads at an earlier status (a
    /// chunk of an older version, `MoveNoiseBiomesFix` retrogen): `heightmapsAfter` of that
    /// status are the world generation heightmaps, so they are primed from the blocks when it
    /// loads, before anything is placed in it.
    pub fn prime_wg_heightmaps(&mut self) {
        self.lazy_wg = None;
        self.prime(&[HeightmapKind::WorldSurfaceWg, HeightmapKind::OceanFloorWg]);
    }

    /// `Heightmap.primeHeightmaps` for `kinds`: each column's highest matching block.
    pub(super) fn prime(&mut self, kinds: &[HeightmapKind]) {
        let top = (self.highest_filled_section_index() + 1) * 16 + self.min_y;
        if top == self.min_y {
            if kinds.iter().all(|&kind| self.is_flat(kind)) {
                return;
            }
        }
        let mut heightmaps = std::mem::replace(&mut self.heightmaps, flat_heights(self.min_y));
        let heights = Arc::make_mut(&mut heightmaps);
        let mut set = |kind: HeightmapKind, column: usize, height| {
            heights[kind.id() as usize][column] = narrow(height);
        };
        for column in 0..256 {
            let (x, z) = (jcast::len(column & 15), jcast::len(column >> 4));
            for &kind in kinds {
                set(kind, column, self.min_y);
            }
            let mut remaining = kinds.len();
            let mut done = [false; 6];
            for y in (self.min_y..top).rev() {
                let state = self.block(x, y, z);
                if state == BlockState::AIR {
                    continue;
                }
                let flags = facts::block_flags(state.0);
                for (i, &kind) in kinds.iter().enumerate() {
                    if !done[i] && kind.matches(flags) {
                        done[i] = true;
                        remaining -= 1;
                        set(kind, column, y + 1);
                    }
                }
                if remaining == 0 {
                    break;
                }
            }
        }
        self.heightmaps = heightmaps;
    }

    /// Whether a heightmap has no block in any column.
    pub(super) fn is_flat(&self, kind: HeightmapKind) -> bool {
        let bottom = narrow(self.min_y);
        (self.heightmaps[kind.id() as usize].iter()).all(|&height| height == bottom)
    }

    /// `getHeight(type, x, z)` of a world generation heightmap: the highest matching block Y,
    /// or `min_y - 1`. Local x/z.
    #[inline]
    pub fn height_at(&self, map: WgHeightmap, x: usize, z: usize) -> i32 {
        self.heightmap(map.kind(), x, z)
    }

    /// `getHeight(type, x, z)`: the highest matching block Y, or `min_y - 1`. Local x/z. The
    /// final heightmaps are only valid after [`Self::finish_terrain`].
    #[inline]
    pub fn heightmap(&self, kind: HeightmapKind, x: usize, z: usize) -> i32 {
        i32::from(self.heights(kind)[x + z * 16]) - 1
    }

    /// The heights of every column of a heightmap (`x + z * 16`): [`Self::heightmap`] + 1.
    #[inline]
    pub fn heights(&self, kind: HeightmapKind) -> &[i16; 256] {
        if let Some(lazy) = &self.lazy_wg {
            let map = match kind {
                HeightmapKind::WorldSurfaceWg => Some(&lazy[0]),
                HeightmapKind::OceanFloorWg => Some(&lazy[1]),
                _ => None,
            };
            if let Some(map) = map {
                return map.get_or_init(|| self.primed(kind));
            }
        }
        &self.heightmaps[kind.id() as usize]
    }

    /// `Heightmap.primeHeightmaps` of one heightmap without keeping it.
    #[cold]
    fn primed(&self, kind: HeightmapKind) -> Columns {
        let top = (self.highest_filled_section_index() + 1) * 16 + self.min_y;
        let mut map = [narrow(self.min_y); 256];
        // Column order `x | z << 4`: z outer, x inner.
        let columns = (0..16).flat_map(|z| (0..16).map(move |x| (x, z)));
        for (height, (x, z)) in map.iter_mut().zip(columns) {
            *height = (self.min_y..top)
                .rev()
                .find(|&y| {
                    let state = self.block(x, y, z);
                    state != BlockState::AIR && kind.matches(facts::block_flags(state.0))
                })
                .map_or(narrow(self.min_y), |y| narrow(y + 1));
        }
        map
    }

    /// `Heightmap.update(x, y, z, state)` of a world generation heightmap with local x/z and
    /// world y.
    pub fn update_heightmap(
        &mut self,
        map: WgHeightmap,
        x: usize,
        y: i32,
        z: usize,
        state: BlockState,
    ) {
        self.update_kind(map.kind(), x, y, z, state);
    }

    #[inline]
    pub(super) fn update_kind(
        &mut self,
        kind: HeightmapKind,
        x: usize,
        y: i32,
        z: usize,
        state: BlockState,
    ) {
        // Below the top block of the column nothing changes: the common case.
        if y <= i32::from(self.heightmaps[kind.id() as usize][x + z * 16]) - 2 {
            return;
        }
        self.update_kind_at_top(kind, x, y, z, state);
    }

    /// [`Self::update_kind`] at or above the column's top block.
    #[inline(never)]
    fn update_kind_at_top(
        &mut self,
        kind: HeightmapKind,
        x: usize,
        y: i32,
        z: usize,
        state: BlockState,
    ) {
        let index = kind.id() as usize;
        let column = x + z * 16;
        let first_available = i32::from(self.heightmaps[index][column]);
        if kind.matches(facts::block_flags(state.0)) {
            if y >= first_available {
                Arc::make_mut(&mut self.heightmaps)[index][column] = narrow(y + 1);
            }
        } else if first_available - 1 == y {
            let mut found = self.min_y;
            for below in (self.min_y..y).rev() {
                if kind.matches(facts::block_flags(
                    self.block(jcast::len(x), below, jcast::len(z)).0,
                )) {
                    found = below + 1;
                    break;
                }
            }
            Arc::make_mut(&mut self.heightmaps)[index][column] = narrow(found);
        }
    }
}
