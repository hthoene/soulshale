//! Sampling a function cell by cell: the corners of its interpolations are kept in grids over
//! the whole volume, each sampled when a cell first asks for it.

use super::super::FnId;
use super::super::program::{Op, OpIndex, Program};
use super::cells::{InterpolationCell, fill_cell, fill_full_cell, full_cells};
use super::{Mask, SamplerContext};
use crate::volume::DensityVolume;
use soulshale_base::jcast;

/// The corner grids of a volume that is sampled cell by cell ([`Program::begin_cells`]).
#[derive(Debug, Default)]
pub(super) struct CellGrids {
    /// The corner points of the volume's cells, while it is being sampled.
    lattice: Option<DensityVolume>,
    grids: Vec<CornerGrid>,
}

/// The corners of one interpolation.
#[derive(Debug)]
struct CornerGrid {
    /// The [`Op::Interpolated`].
    op: OpIndex,
    values: Vec<f32>,
    known: Vec<bool>,
}

impl CellGrids {
    /// Forgets the grids (keeps their allocations).
    pub(super) fn end(&mut self) {
        self.lattice = None;
    }

    /// The index of the grid of `op`, made empty on its first use.
    fn grid(&mut self, op: OpIndex, len: usize) -> usize {
        self.grids
            .iter()
            .position(|grid| grid.op == op)
            .unwrap_or_else(|| {
                self.grids.push(CornerGrid {
                    op,
                    values: vec![0.0; len],
                    known: vec![false; len],
                });
                self.grids.len() - 1
            })
    }
}

impl SamplerContext {
    /// Ends [`Program::begin_cells`].
    pub fn end_cells(&mut self) {
        self.grids.end();
    }

    /// Whether the bound beardifier adds nothing in `volume`.
    pub(in super::super) fn beardifier_is_zero_in(&self, volume: &DensityVolume) -> bool {
        self.beardifier
            .as_ref()
            .is_none_or(|beardifier| beardifier.is_zero_in(volume))
    }
}

/// Marks the eight corners of the cell with the lowest corner `(x, y, z)`.
#[inline]
fn mark_corners(corners: &mut [bool], lattice: &DensityVolume, [x, y, z]: [i32; 3]) {
    for (dx, dz) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        let low = lattice.index(x + dx, y, z + dz);
        corners[low] = true;
        corners[low + 1] = true;
    }
}

impl Program {
    /// Starts sampling the masked-cache root `f` over `volume` cell by cell, if that gives the
    /// values of sampling the volume as a whole and pays off: the volume is made of whole cells
    /// of `f`'s lattice, no blender is bound, and what `f` computes per block outside its
    /// interpolations is cheap. Returns the corner points of the cells; until
    /// [`SamplerContext::end_cells`], [`Self::sample_volume`] of `f` over whole cells of the volume
    /// takes its corners from the context, and so does [`Self::cell_signs`].
    pub fn begin_cells(
        &self,
        ctx: &mut SamplerContext,
        f: FnId,
        volume: &DensityVolume,
    ) -> Option<DensityVolume> {
        let (root, xz, cy) = self.root_lattice?;
        let whole = |min: i32, size: i32, cell: i32| min.rem_euclid(cell) == 0 && size % cell == 0;
        if root != f
            || !self.by_cell
            || ctx.has_blender()
            || (volume.step_x, volume.step_y, volume.step_z) != (1, 1, 1)
            || !whole(volume.min_x, volume.size_x, xz)
            || !whole(volume.min_y, volume.size_y, cy)
            || !whole(volume.min_z, volume.size_z, xz)
        {
            return None;
        }
        let lattice = DensityVolume::with_step(
            volume.size_x / xz + 1,
            volume.size_y / cy + 1,
            volume.size_z / xz + 1,
            volume.min_x,
            volume.min_y,
            volume.min_z,
            xz,
            cy,
            xz,
        );
        let grids = &mut ctx.grids;
        grids.lattice = Some(lattice);
        for grid in &mut grids.grids {
            grid.values.resize(lattice.len(), 0.0);
            grid.known.clear();
            grid.known.resize(lattice.len(), false);
        }
        Some(lattice)
    }

    /// The corner values of the interpolation `op` over the lattice of [`Self::begin_cells`]:
    /// exact at the corners of `cells` (by their lowest corner), others may hold anything.
    pub(in super::super) fn cell_corners<'a>(
        &self,
        ctx: &'a mut SamplerContext,
        op: OpIndex,
        cells: &[bool],
    ) -> &'a [f32] {
        let Some(lattice) = ctx.grids.lattice else {
            unreachable!("cells are being sampled");
        };
        let grid = ctx.grids.grid(op, lattice.len());
        let mut asked = ctx.acquire_mask();
        asked.resize(lattice.len(), false);
        for z in 0..lattice.size_z - 1 {
            for x in 0..lattice.size_x - 1 {
                for y in 0..lattice.size_y - 1 {
                    if cells[lattice.index(x, y, z)] {
                        mark_corners(&mut asked, &lattice, [x, y, z]);
                    }
                }
            }
        }
        self.sample_corners(ctx, grid, &lattice, &mut asked);
        ctx.release_mask(asked);
        &ctx.grids.grids[grid].values
    }

    /// Samples the corners `asked` of `grid` that it does not hold yet.
    fn sample_corners(
        &self,
        ctx: &mut SamplerContext,
        grid: usize,
        lattice: &DensityVolume,
        asked: &mut [bool],
    ) {
        let known = &mut ctx.grids.grids[grid].known;
        let (mut some, mut all) = (false, true);
        for (asked, known) in asked.iter_mut().zip(known.iter_mut()) {
            *asked &= !*known;
            *known |= *asked;
            some |= *asked;
            all &= *asked;
        }
        if !some {
            return;
        }
        let op = ctx.grids.grids[grid].op;
        let Some(cell) = self.interpolation(op) else {
            unreachable!("only interpolations have corners");
        };
        // The input is sampled over corners, whose own interpolations are not these.
        let grids = std::mem::take(&mut ctx.grids);
        let mask: Mask<'_> = (!all).then_some(&*asked);
        let mut fresh = ctx.acquire(lattice.len());
        let shared = ctx
            .corners
            .as_ref()
            .and_then(|cache| cache.slot(self, &cell, lattice));
        if shared.is_some() {
            self.shared_corners(ctx, cell.input, shared, &mut fresh, lattice, mask);
        } else {
            self.volume_masked(ctx, cell.input, &mut fresh, lattice, mask);
        }
        ctx.grids = grids;
        let values = &mut ctx.grids.grids[grid].values;
        for ((value, &fresh), &asked) in values.iter_mut().zip(fresh.iter()).zip(&*asked) {
            if asked {
                *value = fresh;
            }
        }
        ctx.release(fresh);
    }

    fn interpolation(&self, op: OpIndex) -> Option<InterpolationCell> {
        match self.ops[op as usize] {
            Op::Interpolated {
                input,
                cell_size_xz,
                cell_size_y,
                cell_size_y_inv,
                ..
            } => Some(InterpolationCell {
                input,
                size_xz: cell_size_xz,
                size_y: cell_size_y,
                size_y_inv: cell_size_y_inv,
            }),
            _ => None,
        }
    }

    /// The interpolation `op` over `v` from the corner grids, if `v` is made of whole cells of
    /// the volume being sampled ([`Self::begin_cells`]). Returns whether it was.
    pub(super) fn grid_volume(
        &self,
        ctx: &mut SamplerContext,
        op: OpIndex,
        out: &mut [f32],
        v: &DensityVolume,
        mask: Mask<'_>,
    ) -> bool {
        let (Some(lattice), Some(cell)) = (ctx.grids.lattice, self.interpolation(op)) else {
            return false;
        };
        let inside = |min: i32, size: i32, from: i32, count: i32, cell: i32| {
            min >= from
                && (min - from) % cell == 0
                && size % cell == 0
                && (min - from + size) / cell < count
        };
        let (xz, cy) = (cell.size_xz, cell.size_y);
        if (v.step_x, v.step_y, v.step_z) != (1, 1, 1)
            || (lattice.step_x, lattice.step_y) != (xz, cy)
            || !inside(v.min_x, v.size_x, lattice.min_x, lattice.size_x, xz)
            || !inside(v.min_y, v.size_y, lattice.min_y, lattice.size_y, cy)
            || !inside(v.min_z, v.size_z, lattice.min_z, lattice.size_z, xz)
        {
            return false;
        }
        // The cells of `v`: their corners, and the first of them in the lattice.
        let cells = DensityVolume::with_step(
            v.size_x / xz + 1,
            v.size_y / cy + 1,
            v.size_z / xz + 1,
            v.min_x,
            v.min_y,
            v.min_z,
            xz,
            cy,
            xz,
        );
        let first = [
            (v.min_x - lattice.min_x) / xz,
            (v.min_y - lattice.min_y) / cy,
            (v.min_z - lattice.min_z) / xz,
        ];
        let count = [cells.size_x - 1, cells.size_y - 1, cells.size_z - 1];
        // Which cells a mask asks for is looked up per cell: there are only a few.
        let needed = |x: i32, y: i32, z: i32| {
            mask.is_none_or(|mask| {
                let mut columns = (0..xz).flat_map(|dz| (0..xz).map(move |dx| (dx, dz)));
                columns.any(|(dx, dz)| {
                    let start = v.index(x * xz + dx, y * cy, z * xz + dz);
                    mask[start..start + jcast::index(cy)].contains(&true)
                })
            })
        };
        let grid = ctx.grids.grid(op, lattice.len());
        let corner =
            |x: i32, y: i32, z: i32| lattice.index(first[0] + x, first[1] + y, first[2] + z);
        // The corners of most cells are known from their bounds.
        let known = &ctx.grids.grids[grid].known;
        let missing = |x: i32, y: i32, z: i32| {
            [(0, 0), (1, 0), (0, 1), (1, 1)].iter().any(|&(dx, dz)| {
                let low = corner(x + dx, y, z + dz);
                !(known[low] && known[low + 1])
            })
        };
        let mut asked = Vec::new();
        for z in 0..count[2] {
            for x in 0..count[0] {
                for y in 0..count[1] {
                    if needed(x, y, z) && missing(x, y, z) {
                        asked.resize(lattice.len(), false);
                        let at = [first[0] + x, first[1] + y, first[2] + z];
                        mark_corners(&mut asked, &lattice, at);
                    }
                }
            }
        }
        if !asked.is_empty() {
            self.sample_corners(ctx, grid, &lattice, &mut asked);
        }
        let values = &ctx.grids.grids[grid].values;
        let full = full_cells(&cell, v, &cells);
        for z in 0..count[2] {
            for x in 0..count[0] {
                for y in 0..count[1] {
                    if !needed(x, y, z) {
                        continue;
                    }
                    let at = |dx: i32, dy: i32, dz: i32| values[corner(x + dx, y + dy, z + dz)];
                    let corners = [
                        at(0, 0, 0),
                        at(1, 0, 0),
                        at(0, 1, 0),
                        at(1, 1, 0),
                        at(0, 0, 1),
                        at(1, 0, 1),
                        at(0, 1, 1),
                        at(1, 1, 1),
                    ];
                    match &full {
                        Some(alphas) => {
                            fill_full_cell(&cell, alphas, out, v, &cells, [x, y, z], corners);
                        }
                        None => fill_cell(&cell, out, v, &cells, [x, y, z], corners),
                    }
                }
            }
        }
        true
    }
}
