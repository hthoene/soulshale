//! The blocks of the noise step written by columns of bits ([`NoiseColumns`]).

use std::sync::Arc;

use soulshale_base::jcast;
use soulshale_chunk::{HeightmapKind, facts};
use soulshale_data::block::BlockState;

use super::ProtoChunk;
use crate::noise_columns::{BlockKind, NoiseColumns};

impl ProtoChunk {
    /// Whether the noise step may write its blocks by [`Self::noise_column_mut`] and
    /// [`Self::finish_noise`]: the terrain is built in the dense buffer, which holds only air,
    /// and the bits tell what the heightmaps need: `solid` counts for both of them, `fluids`
    /// (unless air) for the surface alone.
    pub(crate) fn takes_noise_columns(&self, solid: BlockState, fluids: &[BlockState]) -> bool {
        let matches = |state: BlockState| {
            let flags = facts::block_flags(state.0);
            [HeightmapKind::WorldSurfaceWg, HeightmapKind::OceanFloorWg]
                .map(|kind| kind.matches(flags))
        };
        let empty = |kind: HeightmapKind| {
            let heights = &self.heightmaps[kind.id() as usize];
            heights.iter().all(|&height| height == self.min_y)
        };
        !self.terrain_done
            && (self.columns.as_ref()).is_some_and(|dense| dense.non_air.iter().all(|&n| n == 0))
            && empty(HeightmapKind::WorldSurfaceWg)
            && empty(HeightmapKind::OceanFloorWg)
            && BlockKind::of(solid) == BlockKind::Solid
            && matches(solid) == [true, true]
            && fluids.iter().all(|&fluid| {
                fluid == BlockState::AIR
                    || (BlockKind::of(fluid) == BlockKind::Fluid && matches(fluid) == [true, false])
            })
    }

    /// The blocks of a column (`x + z * 16`, bottom up) while the noise step fills a chunk that
    /// [`Self::takes_noise_columns`]; what is written here must be noted in the columns given
    /// to [`Self::finish_noise`].
    #[inline]
    pub(crate) fn noise_column_mut(&mut self, column: usize) -> &mut [u16] {
        match &mut self.columns {
            Some(dense) => {
                let height = dense.height;
                &mut dense.states[column * height..][..height]
            }
            None => &mut [],
        }
    }

    /// Ends the noise step: writes `solid` where `columns` says so (the fluids are written
    /// already), counts the blocks and sets the two world generation heightmaps.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "bits of 16 rows: at most 16"
    )]
    pub(crate) fn finish_noise(&mut self, columns: &NoiseColumns, solid: BlockState) {
        let min_y = self.min_y;
        let Some(dense) = &mut self.columns else {
            return;
        };
        let heights = Arc::make_mut(&mut self.heightmaps);
        let mut set = |kind: HeightmapKind, column: usize, height| {
            heights[kind.id() as usize][column] = height;
        };
        for column in 0..256 {
            let states = &mut dense.states[column * dense.height..][..dense.height];
            let (mut surface, mut floor) = (min_y, min_y);
            for run in columns.runs(column) {
                if run.kind != BlockKind::Air {
                    surface = surface.max(run.top + 1);
                }
                if run.kind == BlockKind::Solid {
                    floor = floor.max(run.top + 1);
                    let rows = jcast::index(run.bottom - min_y)..=jcast::index(run.top - min_y);
                    states[rows].fill(solid.0);
                }
            }
            set(HeightmapKind::WorldSurfaceWg, column, surface);
            set(HeightmapKind::OceanFloorWg, column, floor);
            let words = columns.solid(column).iter().zip(columns.fluid(column));
            for (sections, (solid, fluid)) in dense.non_air.chunks_mut(4).zip(words) {
                let mut filled = solid | fluid;
                if filled == u64::MAX {
                    // (Most words are full or empty.)
                    for count in sections {
                        *count += 16;
                    }
                    continue;
                } else if filled == 0 {
                    continue;
                }
                for count in sections {
                    *count += (filled & 0xffff).count_ones() as u16;
                    filled >>= 16;
                }
            }
        }
    }
}
