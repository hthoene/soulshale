//! Whole stacks of Perlin octaves over a volume, eight columns at a time (AVX2).
//!
//! The values are those of the octaves one after the other (`addToVolume`, the four-lane path in
//! [`super::perlin`]), bit for bit. What makes them cheaper:
//!
//! - The columns that hold a needed point are packed into groups of eight once per stack, and
//!   the octaves add to sums in the groups' layout, which go back to the volume at the end.
//! - The lattice positions along each axis are computed once per octave and axis, not once per
//!   column.
//! - A gradient component is 1, -1 or 0. Twice that differs in the highest byte of the `f32`
//!   only (2.0, -2.0, 0.0), so a byte shuffle looks it up. The factor two goes into the
//!   coordinate it is multiplied with, halved before: halving and doubling a `f32` is exact, so
//!   the products are the same.

use std::arch::x86_64::{
    __m256, __m256d, __m256i, _CMP_GE_OQ, _CMP_LT_OQ, _mm256_add_epi32, _mm256_add_pd,
    _mm256_add_ps, _mm256_and_pd, _mm256_and_si256, _mm256_andnot_pd, _mm256_blendv_pd,
    _mm256_blendv_ps, _mm256_broadcastsi128_si256, _mm256_castps_si256, _mm256_castsi256_ps,
    _mm256_cmp_pd, _mm256_cvtpd_ps, _mm256_cvttpd_epi32, _mm256_div_pd, _mm256_floor_pd,
    _mm256_i32gather_epi32, _mm256_movemask_pd, _mm256_mul_pd, _mm256_mul_ps,
    _mm256_permute2f128_ps, _mm256_permutevar8x32_ps, _mm256_set_m128, _mm256_set_m128i,
    _mm256_set1_epi32, _mm256_set1_pd, _mm256_set1_ps, _mm256_setzero_pd, _mm256_setzero_ps,
    _mm256_setzero_si256, _mm256_shuffle_epi8, _mm256_shuffle_ps, _mm256_slli_epi32,
    _mm256_srli_epi32, _mm256_sub_pd, _mm256_sub_ps, _mm256_unpackhi_ps, _mm256_unpacklo_ps,
};

use soulshale_base::jcast;

use super::gradient::{GradientNoise, HALF_ROUND_OFF, PAIR_GRADIENT, ROUND_OFF};
use super::lanes::{Avx2, convert};
use super::stack::Layer;
use crate::volume::DensityVolume;

/// Columns per group.
const LANES: usize = 8;

/// The most columns along X and along Z.
const MAX_COLUMNS: usize = 2 * LANES;

/// What the kernel needs of an octave.
#[derive(Clone, Copy)]
pub(super) struct LaneOctave<'a> {
    pub noise: &'a GradientNoise,
    /// The grid Y is snapped to (`fudgeYScale` of `SmearedPerlinNoise`) and the epsilon of the
    /// snapping.
    pub smear: Option<(f64, f64)>,
}

/// Components of the gradients [`GradientNoise::pairs`] names, times two.
#[derive(Clone, Copy)]
pub(super) struct Gradients {
    x: __m256i,
    y: __m256i,
    z: __m256i,
}

impl Gradients {
    /// The highest bytes of twice a component, by the number of the gradient.
    const fn bytes(component: usize) -> [u8; 16] {
        let mut bytes = [0; 16];
        let mut i = 0;
        while i < 16 {
            bytes[i] = (2.0 * PAIR_GRADIENT[i][component]).to_be_bytes()[0];
            i += 1;
        }
        bytes
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    pub fn new() -> Self {
        const X: [u8; 16] = Gradients::bytes(0);
        const Y: [u8; 16] = Gradients::bytes(1);
        const Z: [u8; 16] = Gradients::bytes(2);
        let table = |bytes: [u8; 16]| _mm256_broadcastsi128_si256(bytemuck::cast(bytes));
        Self {
            x: table(X),
            y: table(Y),
            z: table(Z),
        }
    }

    /// The gradient numbers of the first index of `pairs`, for [`Self::x`] and the others.
    #[inline]
    #[target_feature(enable = "avx2")]
    pub fn first(pairs: __m256i) -> __m256i {
        Self::second(_mm256_slli_epi32::<8>(pairs))
    }

    /// The gradient numbers of the second index of `pairs`: in the highest byte, the others
    /// name gradient 0, whose components are zero.
    #[inline]
    #[target_feature(enable = "avx2")]
    pub fn second(pairs: __m256i) -> __m256i {
        _mm256_and_si256(pairs, _mm256_set1_epi32(0xFF << 24))
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    pub fn x(self, gradient: __m256i) -> __m256 {
        _mm256_castsi256_ps(_mm256_shuffle_epi8(self.x, gradient))
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    pub fn y(self, gradient: __m256i) -> __m256 {
        _mm256_castsi256_ps(_mm256_shuffle_epi8(self.y, gradient))
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    pub fn z(self, gradient: __m256i) -> __m256 {
        _mm256_castsi256_ps(_mm256_shuffle_epi8(self.z, gradient))
    }
}

#[inline]
#[target_feature(enable = "avx2")]
pub(super) fn lerp(alpha: __m256, p0: __m256, p1: __m256) -> __m256 {
    _mm256_add_ps(p0, _mm256_mul_ps(alpha, _mm256_sub_ps(p1, p0)))
}

/// `Mth.smoothstep(float)` per lane.
#[inline]
#[target_feature(enable = "avx2")]
pub(super) fn smoothstep(x: __m256) -> __m256 {
    let cubed = _mm256_mul_ps(_mm256_mul_ps(x, x), x);
    let inner = _mm256_sub_ps(_mm256_mul_ps(x, _mm256_set1_ps(6.0)), _mm256_set1_ps(15.0));
    let factor = _mm256_add_ps(_mm256_mul_ps(x, inner), _mm256_set1_ps(10.0));
    _mm256_mul_ps(cubed, factor)
}

/// `pairs[index & 255]` per lane.
#[inline]
#[target_feature(enable = "avx2")]
pub(super) fn gather_pairs(pairs: &[u32; 256], index: __m256i) -> __m256i {
    let index = _mm256_and_si256(index, _mm256_set1_epi32(0xFF));
    // SAFETY: every index is masked to `0..256` just above, so each lane reads one `u32`
    // inside `pairs` (the `i32` gather reads the same four bytes).
    unsafe { _mm256_i32gather_epi32::<4>(pairs.as_ptr().cast::<i32>(), index) }
}

/// The permutation of the first index of each pair.
#[inline]
#[target_feature(enable = "avx2")]
pub(super) fn first(pairs: __m256i) -> __m256i {
    _mm256_and_si256(pairs, _mm256_set1_epi32(0xFF))
}

/// The permutation of the second index of each pair.
#[inline]
#[target_feature(enable = "avx2")]
pub(super) fn second(pairs: __m256i) -> __m256i {
    _mm256_and_si256(_mm256_srli_epi32::<8>(pairs), _mm256_set1_epi32(0xFF))
}

/// `GradientNoise.wrap(x) + offset` in four lanes: its floor and the rest; `None` if an `x` is
/// so large that wrapping does not bring it near zero (or is no number).
#[inline]
#[target_feature(enable = "avx2")]
fn split_4(x: __m256d, offset: f64) -> Option<(__m256d, __m256d)> {
    let within = |x: __m256d, limit: f64| {
        let absolute = _mm256_andnot_pd(_mm256_set1_pd(-0.0), x);
        _mm256_cmp_pd::<_CMP_LT_OQ>(absolute, _mm256_set1_pd(limit))
    };
    let mut x = x;
    let near = within(x, HALF_ROUND_OFF);
    if _mm256_movemask_pd(near) != 0b1111 {
        let period = _mm256_set1_pd(ROUND_OFF);
        let periods = _mm256_floor_pd(_mm256_add_pd(_mm256_div_pd(x, period), _mm256_set1_pd(0.5)));
        let wrapped = _mm256_sub_pd(x, _mm256_mul_pd(periods, period));
        x = _mm256_blendv_pd(wrapped, x, near);
        if _mm256_movemask_pd(within(x, ROUND_OFF)) != 0b1111 {
            return None;
        }
    }
    let x = _mm256_add_pd(x, _mm256_set1_pd(offset));
    let floor = _mm256_floor_pd(x);
    Some((floor, _mm256_sub_pd(x, floor)))
}

/// Two halves as one vector of `i32`.
#[inline]
#[target_feature(enable = "avx2")]
fn join_i32(low: __m256d, high: __m256d) -> __m256i {
    _mm256_set_m128i(_mm256_cvttpd_epi32(high), _mm256_cvttpd_epi32(low))
}

/// Two halves as one vector of `f32`.
#[inline]
#[target_feature(enable = "avx2")]
fn join_f32(low: __m256d, high: __m256d) -> __m256 {
    _mm256_set_m128(_mm256_cvtpd_ps(high), _mm256_cvtpd_ps(low))
}

/// `x + offset` in eight lanes, split as by [`split_4`].
#[inline]
#[target_feature(enable = "avx2")]
pub(super) fn split(x: [__m256d; 2], offset: f64) -> Option<(__m256i, __m256)> {
    let (low_floor, low) = split_4(x[0], offset)?;
    let (high_floor, high) = split_4(x[1], offset)?;
    Some((join_i32(low_floor, high_floor), join_f32(low, high)))
}

/// Block coordinates along an axis, in vectors (filled up with the last one).
#[inline]
#[target_feature(enable = "avx2")]
fn coordinates(size: usize, at: impl Fn(i32) -> i32) -> impl Fn(usize) -> [__m256d; 2] {
    move |vector| {
        let half = |half: usize| {
            convert::m256d(std::array::from_fn(|i| {
                let index = (vector * LANES + half * 4 + i).min(size - 1);
                f64::from(at(jcast::len(index)))
            }))
        };
        [half(0), half(1)]
    }
}

/// Up to [`MAX_COLUMNS`] values along X or Z.
type Table = [__m256; 2];

/// The values of `table` at `index` (`0..16`); `wide`: whether any is at 8 or above.
#[inline]
#[target_feature(enable = "avx2")]
fn pick(table: &Table, index: __m256i, wide: bool) -> __m256 {
    let low = _mm256_permutevar8x32_ps(table[0], index);
    if !wide {
        return low;
    }
    let high = _mm256_permutevar8x32_ps(table[1], index);
    // Bit 3 of the index, moved to the sign bit, picks the half.
    let half = _mm256_castsi256_ps(_mm256_slli_epi32::<28>(index));
    _mm256_blendv_ps(low, high, half)
}

/// The positions of an octave along X or Z.
struct Axis {
    /// The lattice cells, as bits.
    floor: Table,
    relative: Table,
    alpha: Table,
}

impl Axis {
    #[inline]
    #[target_feature(enable = "avx2")]
    fn new(blocks: &[[__m256d; 2]], scale: f64, offset: f64) -> Option<Self> {
        let zero = [_mm256_setzero_ps(); 2];
        let mut axis = Self {
            floor: zero,
            relative: zero,
            alpha: zero,
        };
        let scale = _mm256_set1_pd(scale);
        for (i, &[low, high]) in blocks.iter().enumerate().take(2) {
            let x = [_mm256_mul_pd(low, scale), _mm256_mul_pd(high, scale)];
            let (floor, relative) = split(x, offset)?;
            axis.floor[i] = _mm256_castsi256_ps(floor);
            axis.relative[i] = relative;
            axis.alpha[i] = smoothstep(relative);
        }
        Some(axis)
    }
}

/// The rows of an octave: the lattice cell, half the position inside it that the gradients
/// are multiplied with (`y`, and `y - 1`), and the smoothstep.
struct Rows {
    floor: Vec<[i32; LANES]>,
    low: Vec<[f32; LANES]>,
    high: Vec<[f32; LANES]>,
    alpha: Vec<[f32; LANES]>,
}

impl Rows {
    fn new(vectors: usize) -> Self {
        Self {
            floor: vec![[0; LANES]; vectors],
            low: vec![[0.0; LANES]; vectors],
            high: vec![[0.0; LANES]; vectors],
            alpha: vec![[0.0; LANES]; vectors],
        }
    }

    /// Fills in the rows at `blocks` for an octave. `None` as from [`split_4`].
    #[inline]
    #[target_feature(enable = "avx2")]
    fn fill(&mut self, blocks: &[[__m256d; 2]], scale: f64, octave: &LaneOctave<'_>) -> Option<()> {
        let scale = _mm256_set1_pd(scale);
        let half = _mm256_set1_ps(0.5);
        for (i, blocks) in blocks.iter().enumerate() {
            let y = blocks.map(|y| _mm256_mul_pd(y, scale));
            let (low_floor, low) = split_4(y[0], octave.noise.offset_y)?;
            let (high_floor, high) = split_4(y[1], octave.noise.offset_y)?;
            let relative = join_f32(low, high);
            let snapped = match octave.smear {
                None => relative,
                Some((grid, epsilon)) => {
                    let snap = |y: __m256d, relative: __m256d| {
                        // `computeFudgeY`
                        let below = _mm256_and_pd(
                            _mm256_cmp_pd::<_CMP_GE_OQ>(y, _mm256_setzero_pd()),
                            _mm256_cmp_pd::<_CMP_LT_OQ>(y, relative),
                        );
                        let limit = _mm256_blendv_pd(relative, y, below);
                        let grid = _mm256_set1_pd(grid);
                        let steps = _mm256_floor_pd(_mm256_add_pd(
                            _mm256_div_pd(limit, grid),
                            _mm256_set1_pd(epsilon),
                        ));
                        _mm256_sub_pd(relative, _mm256_mul_pd(steps, grid))
                    };
                    join_f32(snap(y[0], low), snap(y[1], high))
                }
            };
            self.floor[i] = bytemuck::cast(join_i32(low_floor, high_floor));
            self.low[i] = convert::from_m256(_mm256_mul_ps(snapped, half));
            let above = _mm256_sub_ps(snapped, _mm256_set1_ps(1.0));
            self.high[i] = convert::from_m256(_mm256_mul_ps(above, half));
            self.alpha[i] = convert::from_m256(smoothstep(relative));
        }
        Some(())
    }
}

/// Up to eight columns that hold needed points.
struct Group {
    count: usize,
    /// Per column: `x + z * size_x`.
    columns: [usize; LANES],
    x: __m256i,
    z: __m256i,
    /// The rows one of the columns needs, in [`Groups::rows`].
    rows: (usize, usize),
}

/// The columns of a volume that hold needed points.
struct Groups {
    groups: Vec<Group>,
    rows: Vec<u16>,
}

impl Groups {
    #[inline]
    #[target_feature(enable = "avx2")]
    fn new(volume: &DensityVolume, mask: Option<&[bool]>) -> Self {
        let size_x = jcast::index(volume.size_x);
        let size_y = jcast::index(volume.size_y);
        let columns = size_x * jcast::index(volume.size_z);
        let mut out = Self {
            groups: Vec::with_capacity(columns.div_ceil(LANES)),
            rows: Vec::with_capacity(size_y * if mask.is_some() { 4 } else { 1 }),
        };
        let mut needed = vec![mask.is_none(); size_y];
        let mut lanes = [0; LANES];
        let mut count = 0;
        for column in 0..columns {
            if let Some(mask) = mask {
                let points = &mask[column * size_y..][..size_y];
                if points.contains(&true) {
                    for (needed, &point) in needed.iter_mut().zip(points) {
                        *needed |= point;
                    }
                    lanes[count] = column;
                    count += 1;
                }
            } else {
                lanes[count] = column;
                count += 1;
            }
            if count == LANES || (column + 1 == columns && count > 0) {
                let from = out.rows.len();
                let rows = if mask.is_none() && from > 0 {
                    // The same for every group.
                    (0, from)
                } else {
                    let rows = (0_u16..).zip(&needed);
                    out.rows
                        .extend(rows.filter(|&(_, &needed)| needed).map(|(y, _)| y));
                    (from, out.rows.len())
                };
                if mask.is_some() {
                    needed.fill(false);
                }
                let along = |of: fn(usize, usize) -> usize| -> __m256i {
                    convert::m256i(lanes.map(|column| jcast::len(of(column, size_x))))
                };
                out.groups.push(Group {
                    count,
                    columns: lanes,
                    x: along(|column, size_x| column % size_x),
                    z: along(|column, size_x| column / size_x),
                    rows,
                });
                count = 0;
            }
        }
        out
    }
}

/// An eight by eight transposition.
#[inline]
#[target_feature(enable = "avx2")]
fn transpose(rows: [__m256; LANES]) -> [__m256; LANES] {
    let pairs: [__m256; LANES] = std::array::from_fn(|i| {
        let (a, b) = (rows[i & !3 | (i & 1) << 1], rows[i & !3 | (i & 1) << 1 | 1]);
        if i & 2 == 0 {
            _mm256_unpacklo_ps(a, b)
        } else {
            _mm256_unpackhi_ps(a, b)
        }
    });
    // Columns 0 to 3 of each half of the rows (and 4 to 7 in the upper half of the lanes).
    let fours: [__m256; LANES] = std::array::from_fn(|i| {
        let (a, b) = (pairs[i & !1], pairs[i & !1 | 1]);
        if i & 1 == 0 {
            _mm256_shuffle_ps::<0x44>(a, b)
        } else {
            _mm256_shuffle_ps::<0xEE>(a, b)
        }
    });
    std::array::from_fn(|l| {
        let (a, b) = (fours[l & 3], fours[l & 3 | 4]);
        if l < 4 {
            _mm256_permute2f128_ps::<0x20>(a, b)
        } else {
            _mm256_permute2f128_ps::<0x31>(a, b)
        }
    })
}

/// Copies between the columns of a volume of `size_y` points each and the rows of `sums`.
#[inline]
#[target_feature(enable = "avx2")]
fn load(group: &Group, buffer: &[f32], sums: &mut [[f32; LANES]]) {
    let size_y = sums.len();
    let whole = size_y / LANES * LANES;
    for (block, rows) in sums[..whole]
        .as_chunks_mut::<LANES>()
        .0
        .iter_mut()
        .enumerate()
    {
        let mut columns = [_mm256_setzero_ps(); LANES];
        for (lane, &column) in columns.iter_mut().zip(&group.columns).take(group.count) {
            let points = buffer[column * size_y + block * LANES..].first_chunk();
            *lane = convert::m256(points.copied().unwrap_or_default());
        }
        for (row, values) in rows.iter_mut().zip(transpose(columns)) {
            *row = convert::from_m256(values);
        }
    }
    for (y, row) in sums.iter_mut().enumerate().skip(whole) {
        for (value, &column) in row.iter_mut().zip(&group.columns).take(group.count) {
            *value = buffer[column * size_y + y];
        }
    }
}

/// The reverse of [`load`].
#[inline]
#[target_feature(enable = "avx2")]
fn store(group: &Group, buffer: &mut [f32], sums: &[[f32; LANES]]) {
    let size_y = sums.len();
    let whole = size_y / LANES * LANES;
    for (block, rows) in sums[..whole].as_chunks::<LANES>().0.iter().enumerate() {
        let columns = transpose(std::array::from_fn(|i| convert::m256(rows[i])));
        for (values, &column) in columns.into_iter().zip(&group.columns).take(group.count) {
            if let Some(points) = buffer[column * size_y + block * LANES..].first_chunk_mut() {
                *points = convert::from_m256(values);
            }
        }
    }
    for (y, row) in sums.iter().enumerate().skip(whole) {
        for (&value, &column) in row.iter().zip(&group.columns).take(group.count) {
            buffer[column * size_y + y] = value;
        }
    }
}

/// Adds `layers`, each with its octave, to `buffer` as `addToVolume` of one after the other
/// would, at least at the points of `mask`. Returns `false`, with nothing done, if the volume is
/// too wide or a coordinate too far out ([`split_4`]).
#[inline]
pub(super) fn add_stack<'a, N: 'a>(
    _avx2: Avx2,
    layers: impl Iterator<Item = (&'a Layer<N>, LaneOctave<'a>)>,
    buffer: &mut [f32],
    volume: &DensityVolume,
    scale: (f64, f64),
    amplitude: f32,
    mask: Option<&[bool]>,
) -> bool {
    // SAFETY: an `Avx2` exists only on CPUs that support AVX2.
    unsafe { kernel(layers, buffer, volume, scale, amplitude, mask) }.is_some()
}

#[target_feature(enable = "avx2")]
fn kernel<'a, N: 'a>(
    layers: impl Iterator<Item = (&'a Layer<N>, LaneOctave<'a>)>,
    buffer: &mut [f32],
    volume: &DensityVolume,
    (xz_scale, y_scale): (f64, f64),
    amplitude: f32,
    mask: Option<&[bool]>,
) -> Option<()> {
    let size = [volume.size_x, volume.size_y, volume.size_z].map(jcast::index);
    let [size_x, size_y, size_z] = size;
    if size_x > MAX_COLUMNS || size_z > MAX_COLUMNS || size_y > usize::from(u16::MAX) {
        return None;
    }
    let groups = Groups::new(volume, mask);
    if groups.groups.is_empty() {
        return Some(());
    }
    let (wide_x, wide_z) = (size_x > LANES, size_z > LANES);
    let (at_x, at_z) = (
        coordinates(size_x, |x| volume.block_x(x)),
        coordinates(size_z, |z| volume.block_z(z)),
    );
    let blocks_x = [at_x(0), at_x(1)];
    let blocks_z = [at_z(0), at_z(1)];
    let (blocks_x, blocks_z) = (
        &blocks_x[..=usize::from(wide_x)],
        &blocks_z[..=usize::from(wide_z)],
    );
    let at_y = coordinates(size_y, |y| volume.block_y(y));
    let blocks_y: Vec<_> = (0..size_y.div_ceil(LANES)).map(at_y).collect();
    let mut rows = Rows::new(blocks_y.len());
    let mut sums = vec![[0.0_f32; LANES]; groups.groups.len() * size_y];
    for (group, sums) in groups.groups.iter().zip(sums.chunks_exact_mut(size_y)) {
        load(group, buffer, sums);
    }

    let gradients = Gradients::new();
    let (one, half) = (_mm256_set1_ps(1.0), _mm256_set1_ps(0.5));
    for (layer, octave) in layers {
        let noise = octave.noise;
        let pair = |index: __m256i| gather_pairs(&noise.pairs, index);
        let xz_scale = xz_scale * layer.frequency;
        let x = Axis::new(blocks_x, xz_scale, noise.offset_x)?;
        let z = Axis::new(blocks_z, xz_scale, noise.offset_z)?;
        rows.fill(&blocks_y, y_scale * layer.frequency, &octave)?;
        let amplitude = _mm256_set1_ps(amplitude * layer.amplitude);
        let xs = [0, 1].map(|i| {
            if i == 0 || wide_x {
                pair(_mm256_castps_si256(x.floor[i]))
            } else {
                _mm256_setzero_si256()
            }
        });
        let xs = xs.map(|pairs| _mm256_castsi256_ps(pairs));
        let (floor, low) = (rows.floor.as_flattened(), rows.low.as_flattened());
        let (high, alpha) = (rows.high.as_flattened(), rows.alpha.as_flattened());
        for (group, sums) in groups.groups.iter().zip(sums.chunks_exact_mut(size_y)) {
            let pairs = _mm256_castps_si256(pick(&xs, group.x, wide_x));
            let (x0, x1) = (first(pairs), second(pairs));
            let floor_z = _mm256_castps_si256(pick(&z.floor, group.z, wide_z));
            let (rx, rz) = (
                pick(&x.relative, group.x, wide_x),
                pick(&z.relative, group.z, wide_z),
            );
            let (alpha_x, alpha_z) = (
                pick(&x.alpha, group.x, wide_x),
                pick(&z.alpha, group.z, wide_z),
            );
            // Halved for the doubled gradients.
            let (rx0, rz0) = (_mm256_mul_ps(rx, half), _mm256_mul_ps(rz, half));
            let rx1 = _mm256_mul_ps(_mm256_sub_ps(rx, one), half);
            let rz1 = _mm256_mul_ps(_mm256_sub_ps(rz, one), half);
            // The XZ parts of the eight corner dot products and the corner gradients' Y
            // components, in `lerp3` order, while the lattice cell's Y does not change.
            let (mut xz, mut gy) = ([_mm256_setzero_ps(); 8], [_mm256_setzero_ps(); 8]);
            let mut last_floor_y = i32::MIN;
            for &y in &groups.rows[group.rows.0..group.rows.1] {
                let y = usize::from(y);
                if last_floor_y != floor[y] {
                    last_floor_y = floor[y];
                    let floor_y = _mm256_set1_epi32(last_floor_y);
                    let xy0 = pair(_mm256_add_epi32(x0, floor_y));
                    let xy1 = pair(_mm256_add_epi32(x1, floor_y));
                    let corners = [
                        (first(xy0), rx0),
                        (first(xy1), rx1),
                        (second(xy0), rx0),
                        (second(xy1), rx1),
                    ];
                    for (i, (xy, rx)) in corners.into_iter().enumerate() {
                        let xyz = pair(_mm256_add_epi32(xy, floor_z));
                        let (g0, g1) = (Gradients::first(xyz), Gradients::second(xyz));
                        // `dotXz`
                        let dot = |g: __m256i, rz: __m256| {
                            _mm256_add_ps(
                                _mm256_mul_ps(gradients.x(g), rx),
                                _mm256_mul_ps(gradients.z(g), rz),
                            )
                        };
                        xz[i] = dot(g0, rz0);
                        gy[i] = gradients.y(g0);
                        xz[i + 4] = dot(g1, rz1);
                        gy[i + 4] = gradients.y(g1);
                    }
                }
                let (ry0, ry1) = (_mm256_set1_ps(low[y]), _mm256_set1_ps(high[y]));
                let corner = |i: usize, ry: __m256| _mm256_add_ps(xz[i], _mm256_mul_ps(gy[i], ry));
                let alpha_y = _mm256_set1_ps(alpha[y]);
                let lerp2 = |i: usize| {
                    lerp(
                        alpha_y,
                        lerp(alpha_x, corner(i, ry0), corner(i + 1, ry0)),
                        lerp(alpha_x, corner(i + 2, ry1), corner(i + 3, ry1)),
                    )
                };
                let value = _mm256_mul_ps(amplitude, lerp(alpha_z, lerp2(0), lerp2(4)));
                sums[y] = convert::from_m256(_mm256_add_ps(convert::m256(sums[y]), value));
            }
        }
    }
    for (group, sums) in groups.groups.iter().zip(sums.chunks_exact(size_y)) {
        store(group, buffer, sums);
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use soulshale_base::random::{LegacyRandom, RandomSource};

    use super::super::lanes::avx2;
    use super::super::perlin::{PerlinNoise, SmearedPerlinNoise};
    use super::super::stack::Octave;
    use super::*;

    /// A stack through the kernel gives the bits of its octaves one after the other (the
    /// four-lane path), with and without masks.
    fn check<N: Octave>(octaves: impl Fn(&mut LegacyRandom, f64) -> N) {
        let Some(avx2) = avx2() else {
            return;
        };
        let mut random = LegacyRandom::new(12345);
        let layers: Vec<Layer<N>> = (0..6)
            .map(|octave| {
                let frequency = 0.5_f64.powi(octave);
                Layer {
                    noise: octaves(&mut random, frequency),
                    frequency,
                    amplitude: 0.1 * jcast::i2f(octave + 1),
                }
            })
            .collect();
        for (volume, runs) in [
            (
                DensityVolume::with_step(5, 49, 5, -16, -64, 32, 4, 8, 4),
                true,
            ),
            (DensityVolume::new(16, 23, 16, 1003, -17, -2050), true),
            (
                DensityVolume::new(16, 1, 16, -1_000_016, 0, 1_000_000),
                true,
            ),
            (DensityVolume::new(3, 70, 9, 300, 5, 16_770_000), true),
            (DensityVolume::new(1, 384, 1, 7, -64, 7), true),
            (DensityVolume::new(17, 4, 2, 0, 0, 0), false),
            (
                DensityVolume::new(3, 70, 7, -33_554_430, 5, 16_777_300),
                true,
            ),
        ] {
            for (xz_scale, y_scale) in [(1.0, 1.0), (0.25, 0.125), (6.844, 3.7), (171.103, 85.5)] {
                for density in [0, 1, 5, 40, 100] {
                    let mask: Vec<bool> = (0..volume.len())
                        .map(|_| random.next_int_bounded(100) < density)
                        .collect();
                    let mask = (density < 100).then_some(&mask[..]);
                    let start: Vec<f32> = (0..volume.len()).map(|_| random.next_float()).collect();
                    let mut expected = start.clone();
                    for layer in &layers {
                        let (xz, y) = (xz_scale * layer.frequency, y_scale * layer.frequency);
                        let amplitude = 0.75 * layer.amplitude;
                        let noise = &layer.noise;
                        match mask {
                            Some(mask) => noise.add_to_volume_masked(
                                &mut expected,
                                &volume,
                                xz,
                                y,
                                amplitude,
                                mask,
                            ),
                            None => noise.add_to_volume(&mut expected, &volume, xz, y, amplitude),
                        }
                    }
                    let mut buffer = start.clone();
                    let lanes = layers
                        .iter()
                        .map(|layer| (layer, layer.noise.lanes().unwrap()));
                    let scale = (xz_scale, y_scale);
                    let ran = add_stack(avx2, lanes, &mut buffer, &volume, scale, 0.75, mask);
                    if density == 100 && xz_scale == 1.0 {
                        assert_eq!(ran, runs, "{volume:?}");
                    }
                    if !ran {
                        assert_eq!(buffer, start);
                        continue;
                    }
                    for (i, (value, expected)) in buffer.iter().zip(&expected).enumerate() {
                        if mask.is_none_or(|mask| mask[i]) {
                            assert_eq!(
                                value.to_bits(),
                                expected.to_bits(),
                                "point {i} of {volume:?}, scale {scale:?}, {density} %"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn perlin_stacks_match_their_octaves() {
        check(|random, _| PerlinNoise::new(random));
    }

    #[test]
    fn smeared_stacks_match_their_octaves() {
        check(|random, frequency| SmearedPerlinNoise::new(random, 0.37 * frequency * 8.0));
    }
}
