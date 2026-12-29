//! The fluids of whole rows of blocks at once, from what the aquifer cells around them have in
//! common ([`AnchorSummary`]).

use soulshale_data::block::{BlockState, ids};

use super::{AnchorSummary, Aquifer, NoiseBasedAquifer, grid_x, grid_y, grid_z};
use crate::density::{Program, SamplerContext};
use crate::volume::DensityVolume;

impl Aquifer {
    /// What fills the blocks of `volume` that are not solid by their density, per row from its
    /// lowest up (into `rows`, at most 64), where that is one and the same block whatever the
    /// density and none of them schedules a fluid update. Returns the rows it knows that of as
    /// bits; ask [`Self::compute_substance`] for the blocks of the others.
    pub fn uniform_rows(
        &mut self,
        program: &Program,
        ctx: &mut SamplerContext,
        volume: &DensityVolume,
        rows: &mut [BlockState],
    ) -> u64 {
        match self {
            Self::Disabled(picker) => {
                for (y, row) in (volume.min_y..).zip(rows) {
                    *row = picker.compute_fluid(volume.min_x, y, volume.min_z).at(y);
                }
                u64::MAX
            }
            Self::NoiseBased(aquifer) => aquifer.uniform_rows(program, ctx, volume, rows),
        }
    }
}

impl NoiseBasedAquifer {
    /// [`Aquifer::uniform_rows`]: the blocks whose fluid [`Self::compute_fluid_substance`] finds
    /// without looking for their closest cells, from the summaries of all their anchors.
    fn uniform_rows(
        &mut self,
        program: &Program,
        ctx: &mut SamplerContext,
        volume: &DensityVolume,
        rows: &mut [BlockState],
    ) -> u64 {
        if !self.functions.cells_point_exact {
            return 0;
        }
        let mut unknown = 0;
        let air = ids::AIR.default_state();
        let (min_x, min_z) = (volume.min_x, volume.min_z);
        // The summary of all anchors of a row; rows next to each other often share them.
        let mut summary: Option<(i32, AnchorSummary)> = None;
        for (bit, (y, row)) in (volume.min_y..).zip(rows).enumerate() {
            let global = self.fluid_picker.compute_fluid(min_x, y, min_z).at(y);
            if y > self.skip_sampling_above_y || Self::is(global, ids::LAVA) {
                *row = global;
                continue;
            }
            let anchor_y = grid_y(y + 1);
            let around = match summary {
                Some((at, around)) if at == anchor_y => around,
                _ => {
                    let around = self.summary_around(program, ctx, volume, anchor_y);
                    summary = Some((anchor_y, around));
                    around
                }
            };
            if y >= around.max_fluid_level.saturating_add(5) {
                *row = air;
                continue;
            }
            let Some(status) = around.uniform else {
                unknown |= 1 << bit;
                continue;
            };
            *row = status.at(y);
            let below = self.fluid_picker.compute_fluid(min_x, y - 1, min_z);
            if Self::is(*row, ids::WATER) && Self::is(below.at(y - 1), ids::LAVA) {
                unknown |= 1 << bit;
            }
        }
        !unknown
    }

    /// What the cells of every anchor of `volume`'s blocks in the anchor row `anchor_y` have in
    /// common.
    fn summary_around(
        &mut self,
        program: &Program,
        ctx: &mut SamplerContext,
        volume: &DensityVolume,
        anchor_y: i32,
    ) -> AnchorSummary {
        let mut around: Option<AnchorSummary> = None;
        for z in grid_z(volume.min_z - 5)..=grid_z(volume.max_z() - 5) {
            for x in grid_x(volume.min_x - 5)..=grid_x(volume.max_x() - 5) {
                let summary = self.resolved_summary(program, ctx, (x, anchor_y, z));
                around = Some(match around {
                    None => summary,
                    Some(around) => AnchorSummary {
                        max_fluid_level: around.max_fluid_level.max(summary.max_fluid_level),
                        uniform: around.uniform.filter(|_| around.uniform == summary.uniform),
                    },
                });
            }
        }
        around.unwrap_or(AnchorSummary {
            max_fluid_level: i32::MAX,
            uniform: None,
        })
    }
}
