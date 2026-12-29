//! `doFill`: the noise step of the terrain stage.

use soulshale_base::jcast;
use soulshale_chunk::facts;
use soulshale_data::block::BlockState;

use super::TerrainGenerator;
use crate::aquifer::Aquifer;
use crate::density::SamplerContext;
use crate::noise_columns::NoiseColumns;
use crate::proto::{ProtoChunk, WgHeightmap};
use crate::volume::DensityVolume;

impl TerrainGenerator {
    /// `doFill`: the final density over the chunk volume, turned into blocks by the aquifer.
    /// `bounds` is the context the density bounds are computed in; `density` and `states` are
    /// reused buffers. Returns whether it noted the blocks in `columns`.
    #[allow(clippy::too_many_arguments, reason = "hot path: plain inputs")]
    pub(super) fn fill_from_noise(
        &self,
        chunk: &mut ProtoChunk,
        volume: &DensityVolume,
        aquifer: &mut Aquifer,
        ctx: &mut SamplerContext,
        bounds: &mut SamplerContext,
        _columns: &mut NoiseColumns,
        (density, states): (&mut Vec<f32>, &mut Vec<BlockState>),
    ) -> bool {
        // From this Y up a block that is not solid is air, without asking the aquifer.
        let air_from_y = aquifer.air_from_y();
        // And from `top` up the density is proven not to be positive: it is only sampled
        // below, which gives the same values there.
        let top = self.program.not_positive_from(
            bounds,
            self.final_density,
            volume,
            air_from_y,
            ctx.has_beardifier() || ctx.has_blender(),
        );
        let whole = *volume;
        let volume = &if top > whole.min_y && top <= whole.max_y() {
            DensityVolume::new(
                whole.size_x,
                top - whole.min_y,
                whole.size_z,
                whole.min_x,
                whole.min_y,
                whole.min_z,
            )
        } else {
            whole
        };
        // Every value is written by the sampling (the buffer only grows, never cleared).
        if density.len() < volume.len() {
            density.resize(volume.len(), 0.0);
        }
        let density = &mut density[..volume.len()];
        self.program
            .sample_volume(ctx, self.final_density, density, volume);
        let default_block = self.material.default_block();
        // Every row is written per column before the column is read.
        if states.len() < jcast::index(volume.size_y) {
            states.resize(jcast::index(volume.size_y), BlockState::AIR);
        }
        let states = &mut states[..jcast::index(volume.size_y)];
        for z in 0..volume.size_z {
            let block_z = volume.block_z(z);
            for x in 0..volume.size_x {
                let block_x = volume.block_x(x);
                let start = volume.index(x, 0, z);
                let column = &density[start..start + jcast::index(volume.size_y)];
                // The column's blocks, top down as Vanilla fills it (the aquifer and the
                // post-processing marks follow that order).
                for y in (0..volume.size_y).rev() {
                    let block_y = volume.block_y(y);
                    let value = column[jcast::index(y)];
                    states[jcast::index(y)] = if value > 0.0 {
                        default_block
                    } else if block_y >= air_from_y {
                        // (Also for a NaN density, which is not solid in the aquifer either.)
                        BlockState::AIR
                    } else {
                        let state = aquifer
                            .compute_substance(
                                &self.program,
                                ctx,
                                block_x,
                                block_y,
                                block_z,
                                f64::from(value),
                            )
                            .unwrap_or(default_block);
                        if !state.fluid_state().is_empty() && aquifer.should_schedule_fluid_update()
                        {
                            chunk.mark_post_processing(block_x, block_y, block_z);
                        }
                        state
                    };
                }
                if !chunk.write_empty_column(block_x, block_z, volume.min_y, states) {
                    self.write_column(chunk, block_x, block_z, volume.min_y, states);
                }
            }
        }
        false
    }

    /// Sets the blocks of a column block by block, top down, with the heightmap updates of
    /// `doFill` (for a chunk that already holds blocks).
    #[allow(
        clippy::unused_self,
        reason = "Vanilla instance method, kept as a method of its type like in Java"
    )]
    fn write_column(
        &self,
        chunk: &mut ProtoChunk,
        block_x: i32,
        block_z: i32,
        min_y: i32,
        states: &[BlockState],
    ) {
        let (lx, lz) = (jcast::index(block_x & 15), jcast::index(block_z & 15));
        // Below the first block a heightmap matches, its updates change nothing.
        let (mut surface_done, mut ocean_floor_done) = (false, false);
        for (row, &state) in states.iter().enumerate().rev() {
            if state == BlockState::AIR {
                continue;
            }
            let block_y = min_y + jcast::len(row);
            chunk.set_block_raw(block_x, block_y, block_z, state);
            if !(surface_done && ocean_floor_done) {
                let flags = facts::block_flags(state.0);
                if !ocean_floor_done {
                    chunk.update_heightmap(WgHeightmap::OceanFloor, lx, block_y, lz, state);
                    ocean_floor_done = WgHeightmap::OceanFloor.kind().matches(flags);
                }
                if !surface_done {
                    chunk.update_heightmap(WgHeightmap::WorldSurface, lx, block_y, lz, state);
                    surface_done = WgHeightmap::WorldSurface.kind().matches(flags);
                }
            }
        }
    }
}
