//! The biome zoom of Vanilla 26.4: a chunk's biomes per block from the noise biomes (one per
//! 4×4×4 quart) of the chunk and the quarts one beyond its edges.
//!
//! Vanilla: `CachedChunkBiomeResolver` (the `biomes` generation step, retrogen of older chunks),
//! `BiomeManager.obfuscateSeed`, `getFiddle`, `LinearCongruentialGenerator`.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "indices within the 6×6 quart area of a chunk and offsets within a section: small, non-negative values"
)]

use std::cell::Cell;
use std::ops::RangeInclusive;

use soulshale_base::ChunkPos;
use wide::{i32x4, i32x8};

use crate::container::{Biomes, BlockBiomes, PalettedContainer, Strategy};
use crate::facts::BiomeId;
use crate::slots::ProtoChunk;

/// Quarts on each side beyond the chunk.
const MARGIN: i32 = 1;
/// Quarts across the area in X and Z.
const SIZE: i32 = 4 + 2 * MARGIN;
/// Cells between the quarts of the area in X and Z.
const CELLS: i32 = SIZE - 1;

/// The noise biomes of a chunk's area (6 × (4 per section + 2) × 6 quarts) with the zoom's
/// jitter per quart (`CachedChunkBiomeResolver`).
///
/// The jitter is a pure function of the seed and the quart; it is computed when a cell that
/// is not uniform first needs it (NaN until then), as most cells are uniform.
#[derive(Debug, Default)]
pub struct ChunkBiomeZoom {
    noise: Vec<BiomeId>,
    /// Per quart the numerators of the jitter ([`jitter`]).
    fiddle: Vec<Cell<[i16; 3]>>,
    /// Per cell between eight quarts (5 × 5 columns, x outer, each bottom up), 0 where the
    /// eight hold one biome.
    cell_mix: Vec<u16>,
    /// Per cell layer, 0 where all its 5 × 5 cells hold one biome each.
    layer_mix: Vec<u16>,
    y_size: i32,
    min_quart: [i32; 3],
    seed: i64,
}

impl ChunkBiomeZoom {
    /// Reads the noise biomes of the area of chunk `(chunk_x, chunk_z)` with `sections` sections
    /// from `min_section` through `noise(quart_x, quart_y, quart_z)`, in Vanilla's order (X,
    /// then Z, then Y), and prepares the jitter of the zoom seed `biome_zoom_seed`.
    pub fn new(
        chunk: (i32, i32),
        min_section: i32,
        sections: usize,
        biome_zoom_seed: i64,
        noise: impl FnMut(i32, i32, i32) -> BiomeId,
    ) -> Self {
        let mut zoom = Self::default();
        zoom.refill(chunk, min_section, sections, biome_zoom_seed, noise);
        zoom
    }

    /// [`Self::new`] into this zoom, keeping its buffers: a generator thread reuses one zoom
    /// for every chunk instead of allocating fresh memory per chunk.
    pub fn refill(
        &mut self,
        chunk: (i32, i32),
        min_section: i32,
        sections: usize,
        biome_zoom_seed: i64,
        mut noise: impl FnMut(i32, i32, i32) -> BiomeId,
    ) {
        self.refill_columns(
            chunk,
            min_section,
            sections,
            biome_zoom_seed,
            |(qx, qz), min_qy, column| {
                for (qy, biome) in (min_qy..).zip(column) {
                    *biome = noise(qx, qy, qz);
                }
            },
        );
    }

    /// [`Self::refill`] a quart column at a time: `column((quart_x, quart_z), min_quart_y,
    /// out)` writes the noise biomes of the quarts from `min_quart_y` up into `out` (the noise
    /// biomes are a pure function of the quart, so the order of the reads does not matter).
    pub fn refill_columns(
        &mut self,
        (chunk_x, chunk_z): (i32, i32),
        min_section: i32,
        sections: usize,
        biome_zoom_seed: i64,
        mut column: impl FnMut((i32, i32), i32, &mut [BiomeId]),
    ) {
        let min_quart = [
            chunk_x * 4 - MARGIN,
            min_section * 4 - MARGIN,
            chunk_z * 4 - MARGIN,
        ];
        let y_size = sections as i32 * 4 + 2 * MARGIN;
        let count = (SIZE * y_size * SIZE) as usize;
        self.y_size = y_size;
        self.min_quart = min_quart;
        self.seed = biome_zoom_seed;
        // Every entry is written below.
        self.noise.resize(count, 0);
        self.fiddle.clear();
        self.fiddle.resize(count, Cell::new([UNKNOWN; 3]));
        for x in 0..SIZE {
            for z in 0..SIZE {
                let from = self.index(x, 0, z);
                column(
                    (min_quart[0] + x, min_quart[2] + z),
                    min_quart[1],
                    &mut self.noise[from..from + y_size as usize],
                );
            }
        }
        self.find_mixed_cells();
    }

    /// Fills `cell_mix` and `layer_mix` from the noise biomes.
    fn find_mixed_cells(&mut self) {
        let quarts = self.y_size as usize;
        let layers = quarts - 1;
        let mut cell_mix = std::mem::take(&mut self.cell_mix);
        let mut layer_mix = std::mem::take(&mut self.layer_mix);
        // Every entry is written below.
        cell_mix.resize((CELLS * CELLS) as usize * layers, 0);
        layer_mix.clear();
        layer_mix.resize(layers, 0);
        let mut cells = cell_mix.chunks_exact_mut(layers);
        for x in 0..CELLS {
            for z in 0..CELLS {
                let corner = |x: i32, z: i32| {
                    let from = self.index(x, 0, z);
                    let column = &self.noise[from..from + quarts];
                    (&column[..layers], &column[1..])
                };
                let (a, a_up) = corner(x, z);
                let (b, b_up) = corner(x, z + 1);
                let (c, c_up) = corner(x + 1, z);
                let (d, d_up) = corner(x + 1, z + 1);
                let cells = cells.next().unwrap_or_default();
                for (y, (cell, layer)) in cells.iter_mut().zip(&mut layer_mix).enumerate() {
                    let first = a[y];
                    let low = (first ^ b[y]) | (first ^ c[y]) | (first ^ d[y]);
                    let high = (first ^ a_up[y])
                        | (first ^ b_up[y])
                        | (first ^ c_up[y])
                        | (first ^ d_up[y]);
                    *cell = low | high;
                    *layer |= *cell;
                }
            }
        }
        self.cell_mix = cell_mix;
        self.layer_mix = layer_mix;
    }

    /// The jitter of the quart at area indices `(x, y, z)`, as numerators ([`jitter`]).
    #[inline]
    fn fiddle_at(&self, x: i32, y: i32, z: i32) -> [i16; 3] {
        let cell = &self.fiddle[self.index(x, y, z)];
        let cached = cell.get();
        if cached[0] != UNKNOWN {
            return cached;
        }
        let seed = self.seed;
        let (qx, qy, qz) = (
            self.min_quart[0] + x,
            self.min_quart[1] + y,
            self.min_quart[2] + z,
        );
        let mut rval = prepare_fiddle_seed(seed, qx, qy, qz);
        let fx = fiddle_numerator(rval);
        rval = lcg_next(rval, seed);
        let fy = fiddle_numerator(rval);
        rval = lcg_next(rval, seed);
        let value = [fx, fy, fiddle_numerator(rval)];
        cell.set(value);
        value
    }

    #[inline]
    fn index(&self, x: i32, y: i32, z: i32) -> usize {
        ((x * SIZE + z) * self.y_size + y) as usize
    }

    #[inline]
    fn noise_at(&self, x: i32, y: i32, z: i32) -> BiomeId {
        self.noise[self.index(x, y, z)]
    }

    /// `fillSection`: the biomes of section `section_y` per block. The palette holds the noise
    /// biome of the section's first quart column and every biome its blocks get, with as many
    /// bits as the biomes of the 6×6×6 quarts around the section need.
    pub fn section(&self, section_y: i32) -> PalettedContainer<BlockBiomes> {
        let min_quart_y = section_y * 4 - self.min_quart[1];
        let first = self.noise_at(1, min_quart_y, 1);
        let below = min_quart_y - 1;
        // Neighbouring cells share quarts: cells of one biome each all hold the same one.
        let layers = &self.layer_mix[below as usize..][..CELLS as usize];
        if layers.iter().all(|&mix| mix == 0) {
            return PalettedContainer::with_bits(first, 0);
        }
        let mut possible: Vec<BiomeId> = Vec::with_capacity(4);
        let mut last = None;
        for x in 0..SIZE {
            for z in 0..SIZE {
                // The six quarts of the column, consecutive in the area.
                let from = self.index(x, min_quart_y - 1, z);
                for &biome in &self.noise[from..from + 6] {
                    if last != Some(biome) {
                        last = Some(biome);
                        if !possible.contains(&biome) {
                            possible.push(biome);
                        }
                    }
                }
            }
        }
        let bits = ceil_log2(possible.len());
        if bits <= 4
            && let Some(stored) = BlockBiomes::indirect_bits(bits)
        {
            // The palette indices straight away; the palette fills in the order the writes
            // below would fill it.
            let mut palette = Vec::with_capacity(1 << stored);
            palette.push(first);
            let rows = self.upscaled_rows(&mut palette, below);
            return PalettedContainer::indirect_from_rows(stored, palette, &rows);
        }
        let mut biomes = PalettedContainer::with_bits(first, bits);
        self.fill_upscaled(&mut biomes, section_y, below);
        biomes
    }

    /// [`fill_upscaled`](Self::fill_upscaled) as palette indices, with the palette growing as
    /// the writes there grow it (to at most 16 biomes): per row `(y << 4) | z` of a section,
    /// the index of block `x` in the four bits from `4 * x`.
    fn upscaled_rows(&self, palette: &mut Vec<BiomeId>, below: i32) -> [u64; 256] {
        let mut rows = [0u64; 256];
        // The row every block row of a cell column in X gets from the uniform cells.
        let mut uniform = [[0u64; CELLS as usize]; CELLS as usize];
        for qx in 0..CELLS {
            let (from_x, to_x) = cell_blocks(qx);
            // Bit 0 of every index of the cell's blocks.
            let blocks =
                (0x1111_1111_1111_1111u64 >> (4 * (15 - to_x))) & (u64::MAX << (4 * from_x));
            for qz in 0..CELLS {
                for qy in 0..CELLS {
                    if let Some(biome) = self.uniform_cell(qx, below + qy, qz) {
                        uniform[qy as usize][qz as usize] |= blocks * index_in(palette, biome);
                    } else {
                        self.zoom_cell([qx, qy, qz], below, &mut rows, palette);
                    }
                }
            }
        }
        for (qy, row) in (0..).zip(&uniform) {
            let (from_y, to_y) = cell_blocks(qy);
            for (qz, &row) in (0..).zip(row).filter(|(_, row)| **row != 0) {
                let (from_z, to_z) = cell_blocks(qz);
                for y in from_y..=to_y {
                    for slot in &mut rows[((y << 4) | from_z) as usize..=((y << 4) | to_z) as usize]
                    {
                        *slot |= row;
                    }
                }
            }
        }
        rows
    }

    /// Zooms the blocks of the cell `(qx, qy, qz)` of a section whose lowest cells are at `below`
    /// into `rows` ([`Self::upscaled_rows`]), each with the biome of [`Self::biome`].
    fn zoom_cell(
        &self,
        [qx, qy, qz]: [i32; 3],
        below: i32,
        rows: &mut [u64; 256],
        palette: &mut Vec<BiomeId>,
    ) {
        let mut jitter = [[0; 3]; 8];
        let mut biomes = [0; 8];
        for (i, (jitter, biome)) in (0..).zip(jitter.iter_mut().zip(&mut biomes)) {
            let (x, y, z) = (qx + (i >> 2), below + qy + ((i >> 1) & 1), qz + (i & 1));
            *jitter = self.fiddle_at(x, y, z);
            *biome = self.noise_at(x, y, z);
        }
        let (from_x, to_x) = cell_blocks(qx);
        let (from_y, to_y) = cell_blocks(qy);
        let (from_z, to_z) = cell_blocks(qz);
        let offset = |block: i32| ((block - 2) & 3) as usize;
        let rows_y = offset(from_y)..=offset(to_y);
        let (nearest, tied) = nearest_corners(&jitter, rows_y, offset(from_z)..=offset(to_z));
        if tied {
            // The rounding of the sums decides between equally near corners.
            let [min_x, min_y, min_z] = [
                self.min_quart[0] + MARGIN,
                self.min_quart[1] + below + MARGIN,
                self.min_quart[2] + MARGIN,
            ];
            for x in from_x..=to_x {
                for z in from_z..=to_z {
                    for y in from_y..=to_y {
                        let biome = self.biome(min_x * 4 + x, min_y * 4 + y, min_z * 4 + z);
                        rows[((y << 4) | z) as usize] |= index_in(palette, biome) << (4 * x);
                    }
                }
            }
            return;
        }
        if biomes.iter().any(|biome| !palette.contains(biome)) {
            // New biomes enter the palette in the order of the blocks.
            let mut seen = 0u8;
            for x in from_x..=to_x {
                for z in from_z..=to_z {
                    for y in from_y..=to_y {
                        let corner = nearest[offset(y) * 4 + offset(z)][offset(x)] & 7;
                        if seen & (1 << corner) == 0 {
                            seen |= 1 << corner;
                            index_in(palette, biomes[corner as usize]);
                        }
                    }
                }
            }
        }
        // (A corner no block of the section is nearest to may have none: its index is not read.)
        let ids = biomes.map(|biome| palette.iter().position(|&b| b == biome).unwrap_or(0) as u64);
        for y in from_y..=to_y {
            for z in from_z..=to_z {
                let [a, b, c, d] =
                    nearest[offset(y) * 4 + offset(z)].map(|corner| ids[(corner & 7) as usize]);
                let four = a | (b << 4) | (c << 8) | (d << 12);
                // The cell's first block is at `4 * qx - 2`: the section cuts off the rest.
                let row = if qx == 0 {
                    four >> 8
                } else {
                    four << (16 * qx - 8)
                };
                rows[((y << 4) | z) as usize] |= row;
            }
        }
    }

    /// `fillUpscaledBiomes`: the 5×5×5 cells between quart corners; a cell with eight equal
    /// corners takes their biome, the others are zoomed block by block.
    fn fill_upscaled(
        &self,
        biomes: &mut PalettedContainer<BlockBiomes>,
        section_y: i32,
        below: i32,
    ) {
        let min_x = (self.min_quart[0] + MARGIN) * 4;
        let min_z = (self.min_quart[2] + MARGIN) * 4;
        let min_y = section_y * 16;
        for qx in 0..5 {
            let (from_x, to_x) = cell_blocks(qx);
            for qz in 0..5 {
                let (from_z, to_z) = cell_blocks(qz);
                for qy in 0..5 {
                    let (from_y, to_y) = cell_blocks(qy);
                    if let Some(biome) = self.uniform_cell(qx, below + qy, qz) {
                        // `fillUnchecked`: the palette entry first, then the blocks.
                        biomes.ensure_in_palette(biome);
                        for z in from_z..=to_z {
                            for y in from_y..=to_y {
                                for x in from_x..=to_x {
                                    biomes.set_at(x as u32, y as u32, z as u32, biome);
                                }
                            }
                        }
                        continue;
                    }
                    for x in from_x..=to_x {
                        for z in from_z..=to_z {
                            for y in from_y..=to_y {
                                let biome = self.biome(min_x + x, min_y + y, min_z + z);
                                biomes.set_at(x as u32, y as u32, z as u32, biome);
                            }
                        }
                    }
                }
            }
        }
    }

    /// `isUniformCell`: the biome of the eight quarts from `(x, y, z)` (area indices), if they
    /// hold one.
    #[inline]
    fn uniform_cell(&self, x: i32, y: i32, z: i32) -> Option<BiomeId> {
        let cell = ((x * CELLS + z) * (self.y_size - 1) + y) as usize;
        (self.cell_mix[cell] == 0).then(|| self.noise_at(x, y, z))
    }

    /// `getBiome(x, y, z)`: the zoomed biome of a block of the chunk (world coordinates).
    pub fn biome(&self, x: i32, y: i32, z: i32) -> BiomeId {
        let (abs_x, abs_y, abs_z) = (x - 2, y - 2, z - 2);
        let parent = [
            (abs_x >> 2) - self.min_quart[0],
            (abs_y >> 2) - self.min_quart[1],
            (abs_z >> 2) - self.min_quart[2],
        ];
        let fract = [
            f64::from(abs_x & 3) / 4.0,
            f64::from(abs_y & 3) / 4.0,
            f64::from(abs_z & 3) / 4.0,
        ];
        let corner = |axis: usize, odd: bool| {
            if odd {
                (parent[axis] + 1, fract[axis] - 1.0)
            } else {
                (parent[axis], fract[axis])
            }
        };
        let mut min_i = 0;
        let mut min_distance = f64::INFINITY;
        for i in 0..8 {
            let (cx, dx) = corner(0, i & 4 != 0);
            let (cy, dy) = corner(1, i & 2 != 0);
            let (cz, dz) = corner(2, i & 1 != 0);
            let [fx, fy, fz] = self.fiddle_at(cx, cy, cz).map(jitter);
            let next = square(dx + fx) + square(dy + fy) + square(dz + fz);
            if min_distance > next {
                min_i = i;
                min_distance = next;
            }
        }
        self.noise_at(
            corner(0, min_i & 4 != 0).0,
            corner(1, min_i & 2 != 0).0,
            corner(2, min_i & 1 != 0).0,
        )
    }
}

impl ChunkBiomeZoom {
    /// `ChunkAccess.getBiome(x, y, z)` of the chunk whose sections [`Self::section`] filled,
    /// without the sections: the biome of the block at `(x & 15, z & 15)` of the chunk with
    /// `y` clamped to the chunk.
    pub fn block_biome(&self, x: i32, y: i32, z: i32) -> BiomeId {
        let x = (self.min_quart[0] + MARGIN) * 4 + (x & 15);
        let z = (self.min_quart[2] + MARGIN) * 4 + (z & 15);
        let min_y = (self.min_quart[1] + MARGIN) * 4;
        let max_y = min_y + (self.y_size - 2 * MARGIN) * 4 - 1;
        let y = y.clamp(min_y, max_y);
        let parent = [
            ((x - 2) >> 2) - self.min_quart[0],
            ((y - 2) >> 2) - self.min_quart[1],
            ((z - 2) >> 2) - self.min_quart[2],
        ];
        // A cell with eight equal corners has their biome everywhere.
        match self.uniform_cell(parent[0], parent[1], parent[2]) {
            Some(biome) => biome,
            None => self.biome(x, y, z),
        }
    }
}

/// The first and last section-local block (of one axis) of the cell `q` of a section: cells lie
/// between quart centres, so the outer two are cut in half.
fn cell_blocks(q: i32) -> (i32, i32) {
    ((q * 4 - 2).max(0), (q * 4 + 1).min(15))
}

/// The index of `biome` in `palette`, which it enters if it is missing.
#[inline]
fn index_in(palette: &mut Vec<BiomeId>, biome: BiomeId) -> u64 {
    let known = palette.iter().position(|&b| b == biome);
    known.unwrap_or_else(|| {
        palette.push(biome);
        palette.len() - 1
    }) as u64
}

/// Per block of a cell between quart centres (`[y * 4 + z][x]`), the corner (`i & 4`: +X,
/// `i & 2`: +Y, `i & 1`: +Z) whose jittered place is nearest, for the corners' jitter
/// numerators; whether two corners may be equally near somewhere. Only for the offsets `rows_y`
/// and `rows_z`, the latter in whole halves of the cell; the other rows stay 0.
///
/// A distance along an axis is `offset / 4 - upper + (numerator / 1024 - 0.5) * 0.9`, so
/// 10240 times it is a whole number and the squares are compared exactly. The `f64` sums of
/// [`ChunkBiomeZoom::biome`] are off by far less than one unit: only a tie may differ.
#[inline]
fn nearest_corners(
    jitter: &[[i16; 3]; 8],
    rows_y: RangeInclusive<usize>,
    rows_z: RangeInclusive<usize>,
) -> ([[i32; 4]; 16], bool) {
    // Per axis, corner and offset.
    let mut squares = [[[0i32; 4]; 8]; 3];
    for (i, jitter) in jitter.iter().enumerate() {
        let upper = [i >> 2, (i >> 1) & 1, i & 1];
        for axis in 0..3 {
            let base = 9 * (i32::from(jitter[axis]) - 512) - 10240 * upper[axis] as i32;
            let along = i32x4::splat(base) + i32x4::new([0, 2560, 5120, 7680]);
            squares[axis][i] = (along * along).to_array();
        }
    }
    let [along_x, along_y, along_z] = &squares;
    let mut nearest = [[0i32; 4]; 16];
    let mut tie = i32x8::ZERO;
    let (rows, _) = nearest.as_chunks_mut::<2>();
    for z in rows_z.step_by(2) {
        // Eight blocks at once: four along X, for this Z and the next.
        let along_xz: [i32x8; 8] = std::array::from_fn(|i| {
            let [a, b, c, d] = along_x[i];
            let (z, next) = (along_z[i][z], along_z[i][z + 1]);
            i32x8::new([a, b, c, d, a, b, c, d]) + i32x8::new([z, z, z, z, next, next, next, next])
        });
        for y in rows_y.clone() {
            let mut min = along_xz[0] + i32x8::splat(along_y[0][y]);
            let mut corner = i32x8::ZERO;
            for i in 1..8 {
                let distance = along_xz[i] + i32x8::splat(along_y[i][y]);
                let closer = distance.simd_lt(min);
                // Also set where a later corner is nearer than both: rare, and only slower.
                tie |= distance.simd_eq(min);
                corner = closer.bitselect(i32x8::splat(i as i32), corner);
                min = closer.bitselect(distance, min);
            }
            let (halves, _) = rows[y * 2 + z / 2].as_flattened_mut().as_chunks_mut::<8>();
            for half in halves {
                *half = corner.to_array();
            }
        }
    }
    (nearest, tie.any())
}

/// The biomes per block of `chunk` zoomed again for an upgraded chunk (`MoveNoiseBiomesFix`,
/// [`upscale`]). Clears [`ProtoChunk::biome_retrogen`]; the noise biomes stay for the
/// neighbours' retrogen (Vanilla drops them once the chunk is full).
pub fn retrogen<'a>(
    chunk: &mut ProtoChunk,
    biome_zoom_seed: i64,
    neighbour: impl Fn(ChunkPos) -> Option<&'a ProtoChunk>,
) {
    upscale(chunk, biome_zoom_seed, neighbour);
    chunk.biome_retrogen = false;
}

/// The biomes per block of `chunk` zoomed from its noise biomes and those around it (Vanilla's
/// `biomes` step, `ChunkStatusTasks.upscaleBiomes`): a neighbour with noise biomes gives them,
/// one without gives the biome of each quart's first block, a missing one (`neighbour` returns
/// `None`) counts as the nearest quarts of `chunk`.
pub fn upscale<'a>(
    chunk: &mut ProtoChunk,
    biome_zoom_seed: i64,
    neighbour: impl Fn(ChunkPos) -> Option<&'a ProtoChunk>,
) {
    let pos = chunk.pos;
    if let Some(biome) = one_biome(chunk, &neighbour) {
        for index in 0..chunk.chunk.section_count() {
            if chunk.chunk.biome_sections()[index].biomes().single() != Some(biome) {
                *chunk.chunk.biomes_mut(index) = PalettedContainer::new(biome);
            }
        }
        return;
    }
    let min_section = chunk.chunk.min_section();
    let sections = chunk.chunk.section_count();
    let zoom = ChunkBiomeZoom::new(
        (pos.x, pos.z),
        min_section,
        sections,
        biome_zoom_seed,
        |qx, qy, qz| {
            let at = ChunkPos::new(qx >> 2, qz >> 2);
            match (at != pos).then(|| neighbour(at)).flatten() {
                Some(other) => noise_biome(other, qx, qy, qz),
                None => noise_biome(
                    chunk,
                    qx.clamp(pos.x * 4, pos.x * 4 + 3),
                    qy,
                    qz.clamp(pos.z * 4, pos.z * 4 + 3),
                ),
            }
        },
    );
    for index in 0..sections {
        *chunk.chunk.biomes_mut(index) = zoom.section(min_section + index as i32);
    }
}

/// The biome of `chunk` and the chunks around it if they are known to hold only one: the zoom
/// then gives it everywhere.
fn one_biome<'a>(
    chunk: &ProtoChunk,
    neighbour: &impl Fn(ChunkPos) -> Option<&'a ProtoChunk>,
) -> Option<BiomeId> {
    let biome = chunk.noise_biomes.as_deref()?.first()?.single()?;
    let only = |chunk: &ProtoChunk| {
        let noise = chunk.noise_biomes.as_deref();
        if let Some(noise) = noise.or(chunk.retrogen_noise_biomes.as_deref()) {
            return noise.iter().all(|cells| cells.single() == Some(biome));
        }
        let mut sections = chunk.chunk.biome_sections().iter();
        sections.all(|section| section.biomes().single() == Some(biome))
    };
    let around = (-1..=1).all(|dz| {
        (-1..=1).all(|dx| {
            let at = ChunkPos::new(chunk.pos.x + dx, chunk.pos.z + dz);
            at == chunk.pos || neighbour(at).is_none_or(only)
        })
    });
    (only(chunk) && around).then_some(biome)
}

/// Zooms the biomes of a chunk still waiting for [`retrogen`] from its own noise biomes alone,
/// so its blocks have biomes until the world zooms them with its neighbours; the noise biomes and
/// the mark stay.
pub fn provisional(chunk: &mut ProtoChunk, biome_zoom_seed: i64) {
    retrogen(chunk, biome_zoom_seed, |_| None);
    chunk.biome_retrogen = true;
}

/// The noise biomes of a chunk per section (`NoiseBiomeResolver` of the `biomes` step): its
/// noise biomes, or without them the biome of each quart's first block.
pub fn noise_sections(chunk: &ProtoChunk) -> Vec<PalettedContainer<Biomes>> {
    let sections = chunk.chunk.biome_sections();
    if let Some(noise) = chunk.noise_biomes.as_deref()
        && noise.len() == sections.len()
    {
        return noise.to_vec();
    }
    let mut values = [0u16; 64];
    sections
        .iter()
        .map(|section| {
            if let Some(single) = section.biomes().single() {
                return PalettedContainer::new(single);
            }
            for (i, value) in values.iter_mut().enumerate() {
                let (x, z, y) = (i as u32 & 3, (i as u32 >> 2) & 3, i as u32 >> 4);
                *value = section.biome(x << 2, y << 2, z << 2);
            }
            PalettedContainer::from_values(&values)
        })
        .collect()
}

/// `getNoiseBiome` of a stored chunk (Y clamped to it): its noise biomes (also those it kept
/// for its neighbours' retrogen), or without them the biome of the quart's first block.
fn noise_biome(chunk: &ProtoChunk, qx: i32, qy: i32, qz: i32) -> BiomeId {
    let min_quart = chunk.chunk.min_section() * 4;
    let count = chunk.chunk.section_count() as i32;
    let qy = qy.clamp(min_quart, min_quart + count * 4 - 1);
    let index = ((qy >> 2) - chunk.chunk.min_section()) as usize;
    let noise = chunk
        .noise_biomes
        .as_deref()
        .or(chunk.retrogen_noise_biomes.as_deref());
    match noise.and_then(|n| n.get(index)) {
        Some(noise) => noise.get_at((qx & 3) as u32, (qy & 3) as u32, (qz & 3) as u32),
        None => chunk.chunk.biome_sections()[index].biome(
            ((qx & 3) << 2) as u32,
            ((qy & 3) << 2) as u32,
            ((qz & 3) << 2) as u32,
        ),
    }
}

/// `Mth.ceillog2`.
fn ceil_log2(n: usize) -> u8 {
    u8::try_from(n.max(1).saturating_sub(1).bit_width()).unwrap_or(u8::MAX)
}

#[inline]
fn square(d: f64) -> f64 {
    d * d
}

/// `BiomeManager.prepareFiddleSeed`.
#[inline]
fn prepare_fiddle_seed(seed: i64, x: i32, y: i32, z: i32) -> i64 {
    let (x, y, z) = (i64::from(x), i64::from(y), i64::from(z));
    let mut rval = lcg_next(seed, x);
    rval = lcg_next(rval, y);
    rval = lcg_next(rval, z);
    rval = lcg_next(rval, x);
    rval = lcg_next(rval, y);
    lcg_next(rval, z)
}

/// `getFiddle(rval)`.
#[inline]
pub fn fiddle(rval: i64) -> f64 {
    jitter(fiddle_numerator(rval))
}

/// No numerator: they are below 1024.
const UNKNOWN: i16 = -1;

/// The random part of [`fiddle`], `0..1024`.
#[inline]
fn fiddle_numerator(rval: i64) -> i16 {
    ((rval >> 24) & 1023) as i16
}

/// [`fiddle`] from its random part.
#[inline]
fn jitter(numerator: i16) -> f64 {
    let uniform = f64::from(numerator) / 1024.0;
    (uniform - 0.5) * 0.9
}

/// `LinearCongruentialGenerator.next(rval, c)`.
#[inline]
pub fn lcg_next(rval: i64, c: i64) -> i64 {
    let rval = rval.wrapping_mul(
        rval.wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407),
    );
    rval.wrapping_add(c)
}

/// `BiomeManager.obfuscateSeed(seed)`: the first 8 bytes (little endian) of the SHA-256 of the
/// seed's 8 little-endian bytes (Guava's `Hashing.sha256().hashLong(seed).asLong()`).
pub fn obfuscate_seed(seed: i64) -> i64 {
    let [b0, b1, b2, b3, b4, b5, b6, b7, ..] = sha256(&seed.to_le_bytes());
    i64::from_le_bytes([b0, b1, b2, b3, b4, b5, b6, b7])
}

/// SHA-256 (FIPS 180-4) of a short message.
#[expect(
    clippy::many_single_char_names,
    reason = "the working variables a..h of FIPS 180-4"
)]
fn sha256(message: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut padded = message.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&((message.len() as u64) * 8).to_be_bytes());
    for block in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (state, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *state = state.wrapping_add(v);
        }
    }
    let mut out = [0u8; 32];
    for (chunk, v) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *chunk = v.to_be_bytes();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_vectors() {
        let hex = |d: [u8; 32]| {
            d.iter().fold(String::new(), |mut out, b| {
                use std::fmt::Write as _;
                let _ = write!(out, "{b:02x}");
                out
            })
        };
        assert_eq!(
            hex(sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn sections_match_block_zoom() {
        // Three biomes in patches of a few quarts, so most sections mix them.
        let zoom = ChunkBiomeZoom::new((5, -3), -4, 24, 1_234_567, |x, y, z| {
            ((x / 2 + y / 3 * 3 + z / 2 * 7).rem_euclid(3)) as BiomeId
        });
        for section_y in -4..20 {
            let biomes = zoom.section(section_y);
            for (x, y, z) in
                (0..16).flat_map(|x| (0..16).flat_map(move |y| (0..16).map(move |z| (x, y, z))))
            {
                let expected = zoom.biome(5 * 16 + x, section_y * 16 + y, -3 * 16 + z);
                assert_eq!(
                    biomes.get_at(x as u32, y as u32, z as u32),
                    expected,
                    "{x} {y} {z} in {section_y}"
                );
            }
        }
    }

    /// The section filled block by block, each block's biome by [`ChunkBiomeZoom::biome`].
    fn written_section(zoom: &ChunkBiomeZoom, section_y: i32) -> PalettedContainer<BlockBiomes> {
        let from = section_y * 4 - zoom.min_quart[1];
        let mut possible: Vec<BiomeId> = (0..SIZE * SIZE * 6)
            .map(|i| zoom.noise_at(i / 36, from - 1 + i % 6, i / 6 % 6))
            .collect();
        possible.sort_unstable();
        possible.dedup();
        let first = zoom.noise_at(1, from, 1);
        let mut written = PalettedContainer::with_bits(first, ceil_log2(possible.len()));
        if possible.len() > 1 {
            zoom.fill_upscaled(&mut written, section_y, from - 1);
        }
        written
    }

    /// `SplitMix64`.
    fn next_random(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// The whole-number distances against the `f64` sums: random seeds and chunks, near the
    /// origin and up to the world border on every side.
    #[test]
    fn random_sections_equal_the_written_ones() {
        let state = &mut 0x5eed;
        for round in 0..4_000 {
            let reach = [8, 5_000, 1_875_000][round % 3];
            let mut chunk = || (next_random(state) % (2 * reach + 1)) as i32 - reach as i32;
            let chunk = (chunk(), chunk());
            let section_y = (next_random(state) % 24) as i32 - 4;
            let seed = next_random(state) as i64;
            let biomes = next_random(state) % 15 + 2;
            // Single quarts or patches of two.
            let patch = (next_random(state) % 2) as i32;
            let zoom = ChunkBiomeZoom::new(chunk, section_y, 1, seed, |x, y, z| {
                let mut quart = seed as u64;
                for at in [x, y, z] {
                    quart ^= (at >> patch) as u64;
                    quart = next_random(&mut quart);
                }
                (quart % biomes) as BiomeId
            });
            assert!(
                zoom.section(section_y) == written_section(&zoom, section_y),
                "chunk {chunk:?}, section {section_y}, seed {seed}, {biomes} biomes"
            );
        }
    }

    /// [`nearest_corners`] against the `f64` sums over random jitters, their extremes included.
    #[test]
    fn nearest_corners_equal_the_sums() {
        let state = &mut 0xc0de;
        let mut compared = 0;
        for _ in 0..50_000 {
            let numerators: [[i16; 3]; 8] = std::array::from_fn(|_| {
                std::array::from_fn(|_| match next_random(state) % 16 {
                    0 => 0,
                    1 => 1023,
                    _ => (next_random(state) % 1024) as i16,
                })
            });
            let (nearest, tied) = nearest_corners(&numerators, 0..=3, 0..=3);
            if tied {
                continue;
            }
            compared += 1;
            for block in 0..64 {
                let at = [block & 3, block >> 4, (block >> 2) & 3];
                let mut min = (f64::INFINITY, 0);
                for (i, numerators) in (0..).zip(&numerators) {
                    let upper = [i >> 2, (i >> 1) & 1, i & 1];
                    let [x, y, z] = std::array::from_fn(|axis| {
                        let offset = at[axis] as f64 / 4.0 - f64::from(upper[axis]);
                        square(offset + jitter(numerators[axis]))
                    });
                    if min.0 > x + y + z {
                        min = (x + y + z, i);
                    }
                }
                assert_eq!(
                    nearest[block >> 2][block & 3],
                    min.1,
                    "{numerators:?} {block}"
                );
            }
        }
        assert!(compared > 45_000, "only {compared} without a tie");
    }

    /// The sections as Vanilla's writes fill them, palette order included, also with more biomes
    /// than four bits hold.
    #[test]
    fn sections_equal_the_written_ones() {
        for biomes in [2, 4, 7, 40] {
            let zoom = ChunkBiomeZoom::new((-2, 9), -4, 24, -77, |x, y, z| {
                let patch = (x / 2 * 5 + z / 3 * 3 + y / 9).rem_euclid(biomes);
                if y > 40 { 1 } else { patch as BiomeId }
            });
            for section_y in -4..20 {
                let expected = written_section(&zoom, section_y);
                assert!(
                    zoom.section(section_y) == expected,
                    "{biomes} in {section_y}"
                );
            }
        }
    }

    /// Corners equally near a block: the rounding of the `f64` sums picks one.
    #[test]
    fn ties_follow_the_sums() {
        let mut zoom = ChunkBiomeZoom::new((0, 0), 0, 1, 5, |x, y, z| {
            (((x & 1) << 2) | ((y & 1) << 1) | (z & 1)) as BiomeId
        });
        // Jitters that differ from quart to quart, but the same for the two quarts along X
        // half a block off: `offset / 4 + a = 1 - offset / 4 - b` for some offset.
        let numerator = |n: i32| (512 + n) as i16;
        for x in 0..SIZE {
            for y in 0..zoom.y_size {
                for z in 0..SIZE {
                    let at = zoom.index(x, y, z);
                    zoom.fiddle[at] = Cell::new([
                        numerator(0),
                        numerator(37 * y % 100 - z),
                        numerator(53 * z % 90 + y),
                    ]);
                }
            }
        }
        let jitter: [[i16; 3]; 8] = std::array::from_fn(|i| {
            let i = i as i32;
            zoom.fiddle_at(1 + (i >> 2), 1 + ((i >> 1) & 1), 1 + (i & 1))
        });
        assert!(
            nearest_corners(&jitter, 0..=3, 0..=3).1,
            "the middle offset is a tie"
        );
        let biomes = zoom.section(0);
        for i in 0..4096 {
            let (x, y, z) = (i & 15, i >> 8, (i >> 4) & 15);
            let got = biomes.get_at(x as u32, y as u32, z as u32);
            assert_eq!(got, zoom.biome(x, y, z), "{x} {y} {z}");
        }
    }

    #[test]
    fn ceil_log2_matches_mth() {
        assert_eq!([1, 2, 3, 4, 5, 8, 9].map(ceil_log2), [0, 1, 2, 2, 3, 3, 4]);
    }
}
