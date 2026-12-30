//! Which closed edges a column's sky light sources go on below.
//!
//! Sources taken from the blocks at once (`ChunkSkyLightSources.fillFrom`, when a chunk is first
//! lit and when it is loaded) go on below a block with a full bottom face (a bottom slab,
//! stairs) that lies right above an empty section or the bottom of the world: that edge is not
//! tested. `ChunkSkyLightSources.update` tests it, after a change beside the edge and when a
//! column opens from above. So whether the sources go on depends on the column's history.

use std::ops::Range;

use soulshale_base::{BlockPos, jcast};
use soulshale_chunk::Chunk;
use soulshale_chunk::facts::{AIR, block_flags};

use super::View;

/// The changes of a chunk and the sky light it held before them. Heights are in cells above the
/// bottom of the world.
pub(super) struct Before<'a> {
    pub(super) chunk: &'a Chunk,
    pub(super) min_y: i32,
    /// Sorted by x, z, then y.
    pub(super) changes: &'a [BlockPos],
    /// The sky light of the sections, and of the layer below the world.
    pub(super) sections: Vec<View<'a>>,
    pub(super) below: View<'a>,
}

impl Before<'_> {
    /// Whether the sources of column x/z go on below the closed `edge` (between the cell at it
    /// and an air cell below). `through`: the last edge above that sources taken at load passed.
    #[cold]
    pub(super) fn goes_on(
        &self,
        (x, z): (usize, usize),
        edge: usize,
        through: &mut Option<i32>,
    ) -> bool {
        let edge = jcast::len(edge);
        let column = (jcast::len(x), jcast::len(z));
        let of = |pos: &BlockPos| (pos.x & 15, pos.z & 15);
        let start = self.changes.partition_point(|pos| of(pos) < column);
        let end = self.changes.partition_point(|pos| of(pos) <= column);
        let changes = &self.changes[start..end];
        let changed = |cells: Range<i32>| {
            changes
                .iter()
                .any(|pos| cells.contains(&(pos.y - self.min_y)))
        };
        if changed(edge - 1..edge + 1) {
            return false;
        }
        // Only sources hold level 15.
        let source = |y: i32| {
            let (layer, y) = match usize::try_from(y) {
                Ok(y) => (&self.sections[y >> 4], y & 15),
                Err(_) => (&self.below, 15),
            };
            layer.get(x, y, z) == 15
        };
        if source(edge) && source(edge - 1) {
            return true;
        }
        // The stored light of a chunk loaded with it does not show yet what its sources, taken
        // from the blocks then, reach: a change in the column does.
        let loaded = !changes.is_empty()
            && self.chunk.light().sky_sources_reset(z * 16 + x)
            && (source(edge) || through.is_some_and(|above| !changed(edge..above)))
            && self.was_empty(edge / 16 - 1);
        if loaded {
            *through = Some(edge);
        }
        loaded
    }

    /// Whether a section (-1: below the world) held no blocks before the changes.
    fn was_empty(&self, section: i32) -> bool {
        let Ok(index) = usize::try_from(section) else {
            return true;
        };
        let blocks = self.chunk.section_blocks(index);
        let low = self.min_y + section * 16;
        let mut changed = self
            .changes
            .iter()
            .filter(|pos| (low..low + 16).contains(&pos.y))
            .peekable();
        if blocks.is_empty() {
            return changed.peek().is_none();
        }
        let mut states = [0; 4096];
        blocks.copy_to(&mut states);
        for pos in changed {
            states[jcast::index(((pos.y - low) << 8) | ((pos.z & 15) << 4) | (pos.x & 15))] = 0;
        }
        states.iter().all(|&state| block_flags(state) & AIR != 0)
    }
}
