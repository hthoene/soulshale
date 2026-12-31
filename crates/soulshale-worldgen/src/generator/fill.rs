//! `doFill`: the noise step of the terrain stage.
//!
//! The final density of a Vanilla dimension is made of interpolations over cells of blocks, and
//! most cells are solid or open as a whole. The step therefore works by cells
//! ([`TerrainGenerator::fill_by_cells`]): the corners decide what they can, and only the cells
//! they leave open are sampled block by block. A density that is not made that way, or a chunk
//! that borders old terrain, is filled block by block as Vanilla does it, with the same result.

use std::rc::Rc;

use soulshale_base::jcast;
use soulshale_chunk::facts;
use soulshale_data::block::BlockState;
use wide::f32x4;

use super::TerrainGenerator;
use crate::aquifer::Aquifer;
use crate::density::{Program, SamplerContext, Sign};
use crate::noise_columns::NoiseColumns;
use crate::proto::{ProtoChunk, WgHeightmap};
use crate::volume::DensityVolume;

/// The blocks of `size` cells of `lattice` above each other, from the one with the lowest corner
/// `(x, y, z)` up.
fn cell_volume(lattice: &DensityVolume, [x, y, z]: [i32; 3], size: i32) -> DensityVolume {
    DensityVolume::new(
        lattice.step_x,
        lattice.step_y * size,
        lattice.step_z,
        lattice.block_x(x),
        lattice.block_y(y),
        lattice.block_z(z),
    )
}

/// The values above zero, as bits (at most 64 values).
#[inline]
fn positive(values: &[f32]) -> u64 {
    let (quads, rest) = values.as_chunks::<4>();
    let mut bits = 0;
    for (i, &quad) in quads.iter().enumerate() {
        let above = f32x4::new(quad).simd_gt(f32x4::ZERO);
        bits |= u64::from(above.to_bitmask()) << (4 * i);
    }
    for (i, &value) in rest.iter().enumerate() {
        bits |= u64::from(value > 0.0) << (4 * quads.len() + i);
    }
    bits
}

/// Writes the cells of a chunk: notes them in the columns, from which the solid blocks are
/// written in the end ([`ProtoChunk::finish_noise`]), and writes their fluids.
struct CellWriter<'a> {
    chunk: &'a mut ProtoChunk,
    columns: &'a mut NoiseColumns,
    /// From this Y up a block that is not solid is air.
    air_from_y: i32,
    /// What fills the rows of the current cell where it is not solid ([`Self::uniform_rows`]).
    rows: Vec<BlockState>,
}

impl CellWriter<'_> {
    /// The columns of `cell` (`x + z * 16`) with their X and Z in it.
    fn columns_of(cell: &DensityVolume) -> impl Iterator<Item = (usize, i32, i32)> + use<> {
        let (min_x, min_z) = (cell.min_x & 15, cell.min_z & 15);
        let size_x = cell.size_x;
        (0..cell.size_z).flat_map(move |z| {
            (0..size_x).map(move |x| (jcast::index(min_x + x + (min_z + z) * 16), x, z))
        })
    }

    fn fill_solid(&mut self, cell: &DensityVolume) {
        let row = jcast::index(cell.min_y - self.columns.min_y());
        let bits = u64::MAX >> (64 - cell.size_y);
        for (column, _, _) in Self::columns_of(cell) {
            self.columns.add_solid(column, row, bits);
        }
    }

    /// Finds what fills each row of `cell` where it is not solid, where that is one block per
    /// row; returns those rows as bits ([`Aquifer::uniform_rows`]).
    fn uniform_rows(
        &mut self,
        program: &Program,
        ctx: &mut SamplerContext,
        aquifer: &mut Aquifer,
        cell: &DensityVolume,
    ) -> u64 {
        let asked = (self.air_from_y.max(cell.min_y) - cell.min_y).min(cell.size_y);
        let (below, above) = self.rows.split_at_mut(jcast::index(asked));
        above.fill(BlockState::AIR);
        if below.is_empty() {
            u64::MAX
        } else {
            aquifer.uniform_rows(program, ctx, cell, below)
        }
    }

    /// The rows of the current cell that hold a fluid, as bits.
    fn fluid_rows(&self) -> u64 {
        let rows = self.rows.iter().enumerate();
        rows.fold(0, |bits, (row, &state)| {
            bits | u64::from(state != BlockState::AIR) << row
        })
    }

    /// Fills `cell`, which has no solid block, with its rows.
    fn fill_open(&mut self, cell: &DensityVolume) {
        let fluid = self.fluid_rows();
        if fluid == 0 {
            return;
        }
        for (column, _, _) in Self::columns_of(cell) {
            self.put_fluid(cell, column, fluid);
        }
    }

    /// Fills the rows `fluid` of a column of `cell` with the fluids of the current rows.
    #[inline]
    fn put_fluid(&mut self, cell: &DensityVolume, column: usize, fluid: u64) {
        let row = jcast::index(cell.min_y - self.columns.min_y());
        self.columns.add_fluid(column, row, fluid);
        let blocks = &mut self.chunk.noise_column_mut(column)[row..][..self.rows.len()];
        for (row, (block, state)) in blocks.iter_mut().zip(&self.rows).enumerate() {
            if fluid >> row & 1 != 0 {
                *block = state.0;
            }
        }
    }

    /// Fills `cell`, one of the cells of `run`, by the density of its blocks (`density`, over
    /// `run`).
    fn fill_mixed(
        &mut self,
        program: &Program,
        ctx: &mut SamplerContext,
        aquifer: &mut Aquifer,
        cell: &DensityVolume,
        run: &DensityVolume,
        density: &[f32],
    ) {
        let known = self.uniform_rows(program, ctx, aquifer, cell);
        let fluid = self.fluid_rows() & known;
        let unknown = !known & u64::MAX >> (64 - self.rows.len());
        let row = jcast::index(cell.min_y - self.columns.min_y());
        for (column, x, z) in Self::columns_of(cell) {
            let start = run.index(x, cell.min_y - run.min_y, z);
            let density = &density[start..start + self.rows.len()];
            let solid = positive(density);
            self.columns.add_solid(column, row, solid);
            if fluid & !solid != 0 {
                self.put_fluid(cell, column, fluid & !solid);
            }
            let mut asked = unknown & !solid;
            // Top down, as Vanilla fills a column.
            while asked != 0 {
                let y = 63 - asked.leading_zeros() as usize;
                asked ^= 1 << y;
                let block_y = cell.min_y + jcast::len(y);
                let (block_x, block_z) = (cell.block_x(x), cell.block_z(z));
                let density = f64::from(density[y]);
                match aquifer.compute_substance(program, ctx, block_x, block_y, block_z, density) {
                    None => self.columns.add_solid(column, row + y, 1),
                    Some(BlockState::AIR) => {}
                    Some(fluid) => {
                        self.columns.add_fluid(column, row + y, 1);
                        self.chunk.noise_column_mut(column)[row + y] = fluid.0;
                        if aquifer.should_schedule_fluid_update() {
                            self.columns.add_marks(column, row + y, 1);
                        }
                    }
                }
            }
        }
    }
}

impl TerrainGenerator {
    /// `doFill`: the final density over the chunk volume, turned into blocks by the aquifer.
    /// `bounds` is the context the density bounds are computed in; `density` and `states` are
    /// reused buffers. Without `columns` it goes block by block. Returns whether it noted the
    /// blocks in `columns`.
    #[allow(clippy::too_many_arguments, reason = "hot path: plain inputs")]
    pub(super) fn fill_from_noise(
        &self,
        chunk: &mut ProtoChunk,
        volume: &DensityVolume,
        aquifer: &mut Aquifer,
        ctx: &mut SamplerContext,
        bounds: &mut SamplerContext,
        columns: Option<&mut NoiseColumns>,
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
        if let Some(columns) = columns
            && self.fill_by_cells(chunk, volume, aquifer, ctx, columns, density, air_from_y)
        {
            return true;
        }
        self.fill_by_blocks(chunk, volume, aquifer, ctx, (density, states), air_from_y);
        false
    }

    /// The noise step cell by cell (the cells of the final density's interpolations): a cell
    /// whose corners prove it solid, or open and filled with one fluid or air per row, is
    /// written as a whole; the others get the density of their blocks. Notes the blocks in
    /// `columns`. Returns `false` (nothing done) if the density, the aquifer or the chunk do
    /// not allow it.
    #[allow(clippy::too_many_arguments, reason = "hot path: plain inputs")]
    fn fill_by_cells(
        &self,
        chunk: &mut ProtoChunk,
        volume: &DensityVolume,
        aquifer: &mut Aquifer,
        ctx: &mut SamplerContext,
        columns: &mut NoiseColumns,
        density: &mut Vec<f32>,
        air_from_y: i32,
    ) -> bool {
        let solid = self.material.default_block();
        if !aquifer.any_order() || !chunk.takes_noise_columns(solid, &aquifer.fluids()) {
            return false;
        }
        let (program, f) = (&self.program, self.final_density);
        let Some(lattice) = program.begin_cells(ctx, f, volume) else {
            return false;
        };
        columns.reset(chunk.min_y(), jcast::index(chunk.height()));
        let mut cells = CellWriter {
            rows: vec![BlockState::AIR; jcast::index(lattice.step_y)],
            chunk,
            columns,
            air_from_y,
        };
        let count = [lattice.size_x - 1, lattice.size_y - 1, lattice.size_z - 1];
        let mut asked = vec![false; lattice.len()];
        for z in 0..count[2] {
            for x in 0..count[0] {
                let start = lattice.index(x, 0, z);
                asked[start..start + jcast::index(count[1])].fill(true);
            }
        }
        let mut signs = Vec::new();
        program.cell_signs(ctx, f, &lattice, &Rc::new(asked), &mut signs);
        // The cells whose blocks need their density.
        let mut open = vec![false; lattice.len()];
        for z in 0..count[2] {
            for x in 0..count[0] {
                for y in 0..count[1] {
                    let index = lattice.index(x, y, z);
                    let cell = cell_volume(&lattice, [x, y, z], 1);
                    open[index] = match signs[index] {
                        Sign::Solid => {
                            cells.fill_solid(&cell);
                            false
                        }
                        Sign::Open => {
                            let uniform =
                                cells.uniform_rows(program, ctx, aquifer, &cell) == u64::MAX;
                            if uniform {
                                cells.fill_open(&cell);
                            }
                            !uniform
                        }
                        Sign::Unknown => true,
                    };
                }
            }
        }
        let open = Rc::new(open);
        program.prepare_cells(ctx, f, &lattice, &open);
        for z in 0..count[2] {
            for x in 0..count[0] {
                let start = lattice.index(x, 0, z);
                let column = &open[start..start + jcast::index(count[1])];
                let mut y = 0;
                // The open cells above each other are sampled together.
                for run in column.chunk_by(|a, b| a == b) {
                    let (from, size) = (y, jcast::len(run.len()));
                    y += size;
                    if !run[0] {
                        continue;
                    }
                    let run = cell_volume(&lattice, [x, from, z], size);
                    if density.len() < run.len() {
                        density.resize(run.len(), 0.0);
                    }
                    let density = &mut density[..run.len()];
                    program.sample_volume(ctx, f, density, &run);
                    for y in (from..from + size).rev() {
                        let cell = cell_volume(&lattice, [x, y, z], 1);
                        cells.fill_mixed(program, ctx, aquifer, &cell, &run, density);
                    }
                }
            }
        }
        ctx.end_cells();
        chunk.finish_noise(columns, solid);
        columns.solid_block = Some(solid);
        true
    }

    /// The noise step block by block, for what [`Self::fill_by_cells`] does not take.
    fn fill_by_blocks(
        &self,
        chunk: &mut ProtoChunk,
        volume: &DensityVolume,
        aquifer: &mut Aquifer,
        ctx: &mut SamplerContext,
        (density, states): (&mut Vec<f32>, &mut Vec<BlockState>),
        air_from_y: i32,
    ) {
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
