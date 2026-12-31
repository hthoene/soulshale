//! `PerlinNoise` and its smeared variant `SmearedPerlinNoise` (one octave each).
//!
//! `get` and the batched `add_to_volume` round differently (`addToVolume` sums the XZ part of each
//! corner's dot product first), exactly as in Vanilla, so both are ported separately.

use soulshale_base::jcast;
use soulshale_base::math::floor;
use soulshale_base::random::RandomSource;

#[cfg(target_arch = "x86_64")]
use super::columns::LaneOctave;
use super::gradient::{GradientNoise, dot_xz, smoothstep, wrap};
use super::lanes::F32x4;
use super::stack::{Octave, POINT_LANES, PointLanes};
use crate::interval::Interval;
use crate::mth::lerp_f;
use crate::volume::DensityVolume;

/// `SmearedPerlinNoise.SHIFT_UP_EPSILON`, a `float` widened to `double` where it is used.
const SHIFT_UP_EPSILON: f32 = 1.0e-7;

/// One octave of improved Perlin noise (`PerlinNoise`).
#[derive(Clone, Debug)]
pub(super) struct PerlinNoise {
    base: GradientNoise,
}

/// The XZ parts of the eight corner dot products and the corner gradients' Y components of the
/// lattice cells of the lanes of [`add_columns`], corner by corner, cached while the cells' Y
/// does not change (`addToVolume`).
#[derive(Clone, Copy, Default)]
struct Cells {
    xz: [[f32; LANES]; 8],
    gy: [[f32; LANES]; 8],
}

impl Cells {
    /// Sets lane `lane` to the corner values of the cell at `floor_y` above `column`, in
    /// `lerp3` order.
    #[inline(always)]
    fn set(&mut self, lane: usize, noise: &GradientNoise, column: &Column, floor_y: i32) {
        let (x0, x1, floor_z) = (column.x0, column.x1, column.z.floor);
        let (rx, rz) = (column.x.relative, column.z.relative);
        // (Each pair holds the permutations of an index and of the next one.)
        let xy0 = noise.pair(x0.wrapping_add(floor_y));
        let xy1 = noise.pair(x1.wrapping_add(floor_y));
        let rx1 = rx - 1.0;
        let rz1 = rz - 1.0;
        // The corners with `y`, `y + 1` at `x` and at `x + 1`, each at `z` and `z + 1`.
        let corners = [
            (xy0.first(), rx),
            (xy1.first(), rx1),
            (xy0.second(), rx),
            (xy1.second(), rx1),
        ];
        for (i, (xy, cx)) in corners.into_iter().enumerate() {
            let xyz = noise.pair(xy.wrapping_add(floor_z));
            let (g, g1) = (xyz.first_grad(), xyz.second_grad());
            self.xz[i][lane] = dot_xz(g, cx, rz);
            self.gy[i][lane] = g[1];
            self.xz[i + 4][lane] = dot_xz(g1, cx, rz1);
            self.gy[i + 4][lane] = g1[1];
        }
    }
}

/// A wrapped, offset coordinate split into its lattice cell, the `float` position inside the
/// cell and its smoothstep.
#[derive(Clone, Copy)]
struct Lattice {
    floor: i32,
    relative: f32,
    alpha: f32,
}

impl Lattice {
    #[inline(always)]
    fn new(coordinate: f64, offset: f64) -> Self {
        let c = wrap(coordinate) + offset;
        let floor = floor(c);
        let relative = jcast::d2f(c - f64::from(floor));
        Self {
            floor,
            relative,
            alpha: smoothstep(relative),
        }
    }
}

/// The X and Z values of one (Z, X) column in `addToVolume`, with the X permutations.
#[derive(Clone, Copy)]
struct Column {
    x: Lattice,
    z: Lattice,
    x0: i32,
    x1: i32,
}

/// The Y values of one row of a volume in `addToVolume`: the lattice cell, the position inside
/// it the corner gradients are multiplied with, and the smoothstep. They are the same in every
/// column, so each row computes them once per call.
#[derive(Clone, Copy, Default)]
struct Row {
    known: bool,
    floor: i32,
    relative: f32,
    alpha: f32,
}

/// The rows of a volume, computed when a column first needs them.
struct Rows {
    short: [Row; Self::SHORT],
    long: Vec<Row>,
}

impl Rows {
    /// Volumes up to this height keep their rows on the stack.
    const SHORT: usize = 64;

    #[inline(always)]
    fn new(size_y: usize) -> Self {
        Self {
            short: [Row::default(); Self::SHORT],
            long: if size_y > Self::SHORT {
                vec![Row::default(); size_y]
            } else {
                Vec::new()
            },
        }
    }

    /// Row `index`, from `compute` at its first use.
    #[inline(always)]
    fn get(&mut self, index: usize, compute: impl FnOnce() -> (i32, f32, f32)) -> Row {
        let row = if self.long.is_empty() {
            &mut self.short[index]
        } else {
            &mut self.long[index]
        };
        if !row.known {
            let (floor, relative, alpha) = compute();
            *row = Row {
                known: true,
                floor,
                relative,
                alpha,
            };
        }
        *row
    }
}

/// The points of a volume `add_to_volume` computes: all, or those of a mask.
trait Points: Copy {
    /// Whether any point of the column starting at `start` (`len` points) is needed.
    fn any(self, start: usize, len: usize) -> bool;
    /// The points of the column starting at `start` (`len` points), indexed from 0.
    fn column(self, start: usize, len: usize) -> Self;
    /// Whether point `index` is needed.
    fn has(self, index: usize) -> bool;
}

/// Every point.
#[derive(Clone, Copy)]
struct All;

impl Points for All {
    #[inline(always)]
    fn any(self, _: usize, _: usize) -> bool {
        true
    }

    #[inline(always)]
    fn column(self, _: usize, _: usize) -> Self {
        self
    }

    #[inline(always)]
    fn has(self, _: usize) -> bool {
        true
    }
}

impl Points for &[bool] {
    #[inline(always)]
    fn any(self, start: usize, len: usize) -> bool {
        self[start..start + len].contains(&true)
    }

    #[inline(always)]
    fn column(self, start: usize, len: usize) -> Self {
        &self[start..start + len]
    }

    #[inline(always)]
    fn has(self, index: usize) -> bool {
        self[index]
    }
}

/// The columns [`add_columns`] samples together, one per lane of its vector steps.
const LANES: usize = 4;

/// The column of `volume` at `column` (`x + z * size_x`), if any of its points is needed.
#[inline(always)]
fn column_at<P: Points>(
    noise: &GradientNoise,
    volume: &DensityVolume,
    xz_scale: f64,
    points: P,
    column: usize,
) -> Option<(Column, P)> {
    let size_y = jcast::index(volume.size_y);
    points.any(column * size_y, size_y).then(|| {
        (
            column_of(noise, volume, xz_scale, column),
            points.column(column * size_y, size_y),
        )
    })
}

/// The column of `volume` at `column` (`x + z * size_x`).
#[inline(always)]
fn column_of(
    noise: &GradientNoise,
    volume: &DensityVolume,
    xz_scale: f64,
    column: usize,
) -> Column {
    let size_x = jcast::index(volume.size_x.max(0));
    let (index_x, index_z) = (jcast::len(column % size_x), jcast::len(column / size_x));
    let x = Lattice::new(
        f64::from(volume.block_x(index_x)) * xz_scale,
        noise.offset_x,
    );
    let z = Lattice::new(
        f64::from(volume.block_z(index_z)) * xz_scale,
        noise.offset_z,
    );
    let xs = noise.pair(x.floor);
    Column {
        x0: xs.first(),
        x1: xs.second(),
        x,
        z,
    }
}

/// `addToVolume` at `points`, the outer loops and the cell interpolation of both Perlin noise
/// kinds: `row_of(index_y)` gives a row's lattice cell, relative Y and alpha. Runs of
/// consecutive (Z, X) columns go through the rows together, four at a time (SSE2), each lane
/// doing exactly the arithmetic of one column. A column's cell is computed when its Y cell
/// changes at a needed point of any lane, so the values do not depend on which points are
/// skipped. With AVX2 most volumes go through [`super::columns`] instead.
#[inline(always)]
fn add_columns<P: Points>(
    noise: &GradientNoise,
    buffer: &mut [f32],
    volume: &DensityVolume,
    xz_scale: f64,
    amplitude: f32,
    points: P,
    mut row_of: impl FnMut(i32) -> (i32, f32, f32),
) {
    let size_y = jcast::index(volume.size_y);
    let size_x = jcast::index(volume.size_x.max(0));
    let columns = size_x * jcast::index(volume.size_z.max(0));
    if size_y == 0 || columns == 0 {
        return;
    }
    let mut rows = Rows::new(size_y);
    let amplitude = F32x4::splat(amplitude);
    for (group_index, group) in buffer[..columns * size_y]
        .chunks_mut(LANES * size_y)
        .enumerate()
    {
        let start = group_index * LANES;
        let count = group.len() / size_y;
        let mut lanes: [Option<Column>; LANES] = [None; LANES];
        let mut lane_points = [points; LANES];
        for (l, (lane, lane_points)) in lanes.iter_mut().zip(&mut lane_points).enumerate() {
            if l >= count {
                continue;
            }
            if let Some((column, column_points)) =
                column_at(noise, volume, xz_scale, points, start + l)
            {
                *lane = Some(column);
                *lane_points = column_points;
            }
        }
        if lanes.iter().all(Option::is_none) {
            continue;
        }
        let (mut alpha_x, mut alpha_z) = ([0.0f32; LANES], [0.0f32; LANES]);
        for (l, lane) in lanes.iter().enumerate() {
            if let Some(column) = lane {
                alpha_x[l] = column.x.alpha;
                alpha_z[l] = column.z.alpha;
            }
        }
        let (alpha_x, alpha_z) = (F32x4::new(alpha_x), F32x4::new(alpha_z));
        let mut cells = Cells::default();
        let (mut xz, mut gy) = ([F32x4::splat(0.0); 8], [F32x4::splat(0.0); 8]);
        let mut last_floor_y = i32::MIN;
        for index_y in 0..size_y {
            let mut needed = [false; LANES];
            for ((need, lane), lane_points) in needed.iter_mut().zip(&lanes).zip(lane_points) {
                *need = lane.is_some() && lane_points.has(index_y);
            }
            if !needed.contains(&true) {
                continue;
            }
            let row = rows.get(index_y, || row_of(jcast::len(index_y)));
            if last_floor_y != row.floor {
                for (l, lane) in lanes.iter().enumerate() {
                    if let Some(column) = lane {
                        cells.set(l, noise, column, row.floor);
                    }
                }
                for corner in 0..8 {
                    xz[corner] = F32x4::new(cells.xz[corner]);
                    gy[corner] = F32x4::new(cells.gy[corner]);
                }
                last_floor_y = row.floor;
            }
            // `lerp3` of the corners `xz + gy * ry` (`ry - 1` at `y + 1`), as `CellColumn` of
            // one column would compute it.
            let (ry, ry1) = (F32x4::splat(row.relative), F32x4::splat(row.relative - 1.0));
            let corner = |i: usize, ry: F32x4| xz[i].add(gy[i].mul(ry));
            let alpha_y = F32x4::splat(row.alpha);
            let lerp2 = |x00: F32x4, x10: F32x4, x01: F32x4, x11: F32x4| {
                F32x4::lerp(
                    alpha_y,
                    F32x4::lerp(alpha_x, x00, x10),
                    F32x4::lerp(alpha_x, x01, x11),
                )
            };
            let value = F32x4::lerp(
                alpha_z,
                lerp2(corner(0, ry), corner(1, ry), corner(2, ry1), corner(3, ry1)),
                lerp2(corner(4, ry), corner(5, ry), corner(6, ry1), corner(7, ry1)),
            );
            let values = amplitude.mul(value).to_array();
            for (l, (need, value)) in needed.into_iter().zip(values).enumerate() {
                if need {
                    group[l * size_y + index_y] += value;
                }
            }
        }
    }
}

/// `get` at eight points (AVX2).
#[cfg(target_arch = "x86_64")]
mod avx2 {
    use std::arch::x86_64::{
        __m256, __m256i, _mm256_add_epi32, _mm256_add_ps, _mm256_mul_ps, _mm256_set1_ps,
        _mm256_setzero_si256, _mm256_sub_ps,
    };

    use super::super::columns::{Gradients, first, gather_pairs, lerp, second, smoothstep, split};
    use super::super::lanes::{Avx2, convert};
    use super::super::stack::POINT_LANES;
    use super::{GradientNoise, PointLanes};

    /// `get` at eight points; `None` if a coordinate is too far out (or is no number).
    #[inline]
    pub(super) fn get(
        _avx2: Avx2,
        noise: &GradientNoise,
        points: &PointLanes,
    ) -> Option<[f32; POINT_LANES]> {
        // SAFETY: an `Avx2` exists only on CPUs that support AVX2.
        unsafe { get_kernel(noise, points) }
    }

    /// `PerlinNoise::sample_and_lerp` in eight lanes.
    #[target_feature(enable = "avx2")]
    fn get_kernel(noise: &GradientNoise, points: &PointLanes) -> Option<[f32; POINT_LANES]> {
        let halves = |x: &[f64; POINT_LANES]| bytemuck::cast(*x);
        let (floor_x, rx) = split(halves(&points.x), noise.offset_x)?;
        let (floor_y, ry) = split(halves(&points.y), noise.offset_y)?;
        let (floor_z, rz) = split(halves(&points.z), noise.offset_z)?;
        let gradients = Gradients::new();
        let pair = |a: __m256i, b: __m256i| gather_pairs(&noise.pairs, _mm256_add_epi32(a, b));
        let xs = pair(floor_x, _mm256_setzero_si256());
        let (one, half) = (_mm256_set1_ps(1.0), _mm256_set1_ps(0.5));
        // Halved for the doubled gradients.
        let low = |r: __m256| _mm256_mul_ps(r, half);
        let high = |r: __m256| _mm256_mul_ps(_mm256_sub_ps(r, one), half);
        let dot = |g: __m256i, x: __m256, y: __m256, z: __m256| {
            let xy = _mm256_add_ps(
                _mm256_mul_ps(gradients.x(g), x),
                _mm256_mul_ps(gradients.y(g), y),
            );
            _mm256_add_ps(xy, _mm256_mul_ps(gradients.z(g), z))
        };
        let (xy0, xy1) = (pair(first(xs), floor_y), pair(second(xs), floor_y));
        let alpha_x = smoothstep(rx);
        // The edge along X at `y` and `y + 1`, each at `z` and `z + 1`.
        let edges = |permutations: (__m256i, __m256i), y: __m256| {
            let (c0, c1) = (pair(permutations.0, floor_z), pair(permutations.1, floor_z));
            (
                lerp(
                    alpha_x,
                    dot(Gradients::first(c0), low(rx), y, low(rz)),
                    dot(Gradients::first(c1), high(rx), y, low(rz)),
                ),
                lerp(
                    alpha_x,
                    dot(Gradients::second(c0), low(rx), y, high(rz)),
                    dot(Gradients::second(c1), high(rx), y, high(rz)),
                ),
            )
        };
        let (y0z0, y0z1) = edges((first(xy0), first(xy1)), low(ry));
        let (y1z0, y1z1) = edges((second(xy0), second(xy1)), high(ry));
        let alpha_y = smoothstep(ry);
        let value = lerp(
            smoothstep(rz),
            lerp(alpha_y, y0z0, y1z0),
            lerp(alpha_y, y0z1, y1z1),
        );
        Some(convert::from_m256(value))
    }
}

impl PerlinNoise {
    /// `new PerlinNoise(random)`.
    pub fn new(random: &mut impl RandomSource) -> Self {
        Self {
            base: GradientNoise::new(random, 256.0),
        }
    }

    /// `sampleAndLerp(x, y, z, relativeX, relativeY, relativeZ, originalRelativeY)`.
    #[allow(clippy::too_many_arguments, reason = "Vanilla's method parameters")]
    #[inline(always)]
    fn sample_and_lerp(
        &self,
        x: i32,
        y: i32,
        z: i32,
        rx: f32,
        ry: f32,
        rz: f32,
        original_ry: f32,
    ) -> f32 {
        let n = &self.base;
        // (Each pair holds the permutations of an index and of the next one.)
        let xs = n.pair(x);
        let xy0 = n.pair(xs.first().wrapping_add(y));
        let xy1 = n.pair(xs.second().wrapping_add(y));
        let c00 = n.pair(xy0.first().wrapping_add(z));
        let c10 = n.pair(xy1.first().wrapping_add(z));
        let c01 = n.pair(xy0.second().wrapping_add(z));
        let c11 = n.pair(xy1.second().wrapping_add(z));
        // The corners' dot products in lanes, `x` and `x + 1` apart: (y, z), (y + 1, z),
        // (y, z + 1), (y + 1, z + 1); each lane computes `dot` of one corner.
        let (rx1, ry1, rz1) = (rx - 1.0, ry - 1.0, rz - 1.0);
        let (ys, zs) = (
            F32x4::new([ry, ry1, ry, ry1]),
            F32x4::new([rz, rz, rz1, rz1]),
        );
        let dots = |g: [&[f32; 3]; 4], xs: F32x4| {
            let component = |i: usize| F32x4::new([g[0][i], g[1][i], g[2][i], g[3][i]]);
            component(0)
                .mul(xs)
                .add(component(1).mul(ys))
                .add(component(2).mul(zs))
        };
        let low = dots(
            [
                c00.first_grad(),
                c01.first_grad(),
                c00.second_grad(),
                c01.second_grad(),
            ],
            F32x4::splat(rx),
        );
        let high = dots(
            [
                c10.first_grad(),
                c11.first_grad(),
                c10.second_grad(),
                c11.second_grad(),
            ],
            F32x4::splat(rx1),
        );
        let [x_alpha, y_alpha, z_alpha, _] = F32x4::new([rx, original_ry, rz, 0.0])
            .smoothstep()
            .to_array();
        // `lerp3`: along X in the lanes, then along Y and Z.
        let [x00, x10, x01, x11] = F32x4::lerp(F32x4::splat(x_alpha), low, high).to_array();
        lerp_f(
            z_alpha,
            lerp_f(y_alpha, x00, x10),
            lerp_f(y_alpha, x01, x11),
        )
    }
}

impl Octave for PerlinNoise {
    fn range(&self) -> Interval {
        Interval::of_symmetric(2.0)
    }

    fn get(&self, x: f64, y: f64, z: f64) -> f32 {
        let x = wrap(x) + self.base.offset_x;
        let y = wrap(y) + self.base.offset_y;
        let z = wrap(z) + self.base.offset_z;
        let floor_x = floor(x);
        let floor_y = floor(y);
        let floor_z = floor(z);
        let rx = jcast::d2f(x - f64::from(floor_x));
        let ry = jcast::d2f(y - f64::from(floor_y));
        let rz = jcast::d2f(z - f64::from(floor_z));
        self.sample_and_lerp(floor_x, floor_y, floor_z, rx, ry, rz, ry)
    }

    fn get_lanes(&self, points: &PointLanes) -> [f32; POINT_LANES] {
        #[cfg(target_arch = "x86_64")]
        if let Some(avx2) = super::lanes::avx2()
            && let Some(values) = avx2::get(avx2, &self.base, points)
        {
            return values;
        }
        points.each(|x, y, z| self.get(x, y, z))
    }

    fn get2(&self, x: f64, y: f64) -> f32 {
        self.get(wrap(x), 0.0, wrap(y))
    }

    #[cfg(target_arch = "x86_64")]
    fn lanes(&self) -> Option<LaneOctave<'_>> {
        Some(LaneOctave {
            noise: &self.base,
            smear: None,
        })
    }

    fn add_to_volume(
        &self,
        buffer: &mut [f32],
        volume: &DensityVolume,
        xz_scale: f64,
        y_scale: f64,
        amplitude: f32,
    ) {
        self.add_points(buffer, volume, xz_scale, y_scale, amplitude, All);
    }

    fn add_to_volume_masked(
        &self,
        buffer: &mut [f32],
        volume: &DensityVolume,
        xz_scale: f64,
        y_scale: f64,
        amplitude: f32,
        mask: &[bool],
    ) {
        self.add_points(buffer, volume, xz_scale, y_scale, amplitude, mask);
    }
}

impl PerlinNoise {
    /// `addToVolume` at `points`: the cell column is computed when a needed point enters a new
    /// cell, so the values do not depend on which points are skipped.
    #[inline(always)]
    fn add_points(
        &self,
        buffer: &mut [f32],
        volume: &DensityVolume,
        xz_scale: f64,
        y_scale: f64,
        amplitude: f32,
        points: impl Points,
    ) {
        let n = &self.base;
        add_columns(n, buffer, volume, xz_scale, amplitude, points, |index_y| {
            let y = wrap(f64::from(volume.block_y(index_y)) * y_scale) + n.offset_y;
            let floor_y = floor(y);
            let ry = jcast::d2f(y - f64::from(floor_y));
            (floor_y, ry, smoothstep(ry))
        });
    }
}

/// One octave of Perlin noise whose Y is snapped to a grid (`SmearedPerlinNoise`), used by the
/// legacy blended terrain noise.
#[derive(Clone, Debug)]
pub(super) struct SmearedPerlinNoise {
    perlin: PerlinNoise,
    fudge_y_scale: f64,
}

impl SmearedPerlinNoise {
    /// `new SmearedPerlinNoise(random, fudgeYScale)`.
    pub fn new(random: &mut impl RandomSource, fudge_y_scale: f64) -> Self {
        Self {
            perlin: PerlinNoise::new(random),
            fudge_y_scale,
        }
    }

    /// `SmearedPerlinNoise.range(fudgeYScale)`.
    pub fn range_of(fudge_y_scale: f64) -> Interval {
        Interval::of_symmetric(jcast::d2f(fudge_y_scale.abs() + 2.0))
    }

    /// `computeFudgeY(originalY, relativeY)`.
    #[inline(always)]
    fn compute_fudge_y(&self, original_y: f64, relative_y: f64) -> f64 {
        let fudge_limit = if original_y >= 0.0 && original_y < relative_y {
            original_y
        } else {
            relative_y
        };
        f64::from(floor(
            fudge_limit / self.fudge_y_scale + f64::from(SHIFT_UP_EPSILON),
        )) * self.fudge_y_scale
    }
}

impl Octave for SmearedPerlinNoise {
    fn range(&self) -> Interval {
        Self::range_of(self.fudge_y_scale)
    }

    fn get(&self, original_x: f64, original_y: f64, original_z: f64) -> f32 {
        let n = &self.perlin.base;
        let x = wrap(original_x) + n.offset_x;
        let y = wrap(original_y) + n.offset_y;
        let z = wrap(original_z) + n.offset_z;
        let floor_x = floor(x);
        let floor_y = floor(y);
        let floor_z = floor(z);
        let rx = jcast::d2f(x - f64::from(floor_x));
        let ry = y - f64::from(floor_y);
        let rz = jcast::d2f(z - f64::from(floor_z));
        let fudged_ry = jcast::d2f(ry - self.compute_fudge_y(original_y, ry));
        self.perlin
            .sample_and_lerp(floor_x, floor_y, floor_z, rx, fudged_ry, rz, jcast::d2f(ry))
    }

    /// `PerlinNoise.get(x, y)`, which calls the smeared `get(x, y, z)`.
    fn get2(&self, x: f64, y: f64) -> f32 {
        self.get(wrap(x), 0.0, wrap(y))
    }

    #[cfg(target_arch = "x86_64")]
    fn lanes(&self) -> Option<LaneOctave<'_>> {
        // (So fine a grid would leave the range `floor` is exact in.)
        (self.fudge_y_scale.abs() > 1.0e-6).then(|| LaneOctave {
            noise: &self.perlin.base,
            smear: Some((self.fudge_y_scale, f64::from(SHIFT_UP_EPSILON))),
        })
    }

    fn add_to_volume(
        &self,
        buffer: &mut [f32],
        volume: &DensityVolume,
        xz_scale: f64,
        y_scale: f64,
        amplitude: f32,
    ) {
        self.add_points(buffer, volume, xz_scale, y_scale, amplitude, All);
    }

    fn add_to_volume_masked(
        &self,
        buffer: &mut [f32],
        volume: &DensityVolume,
        xz_scale: f64,
        y_scale: f64,
        amplitude: f32,
        mask: &[bool],
    ) {
        self.add_points(buffer, volume, xz_scale, y_scale, amplitude, mask);
    }
}

impl SmearedPerlinNoise {
    /// `addToVolume` at `points` (see [`PerlinNoise::add_points`]).
    #[inline(always)]
    fn add_points(
        &self,
        buffer: &mut [f32],
        volume: &DensityVolume,
        xz_scale: f64,
        y_scale: f64,
        amplitude: f32,
        points: impl Points,
    ) {
        let n = &self.perlin.base;
        add_columns(n, buffer, volume, xz_scale, amplitude, points, |index_y| {
            let original_y = f64::from(volume.block_y(index_y)) * y_scale;
            let y = wrap(original_y) + n.offset_y;
            let floor_y = floor(y);
            let ry = y - f64::from(floor_y);
            let fudged_ry = jcast::d2f(ry - self.compute_fudge_y(original_y, ry));
            (floor_y, fudged_ry, smoothstep(jcast::d2f(ry)))
        });
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use soulshale_base::random::LegacyRandom;

    use super::*;

    /// Eight points at once give the bits of `get` one by one, also where coordinates wrap.
    #[test]
    fn point_lanes_match_single_points() {
        let mut random = LegacyRandom::new(4711);
        let noise = PerlinNoise::new(&mut random);
        for scale in [0.3, 97.0, 250_000.0, 40_000_000.0, 1.0e30] {
            for round in 0..200 {
                let mut lane = || (random.next_double() - 0.5) * scale;
                let mut points = PointLanes {
                    x: std::array::from_fn(|_| lane()),
                    y: std::array::from_fn(|_| lane()),
                    z: std::array::from_fn(|_| lane()),
                };
                if round % 3 == 0 {
                    points.y = [0.0; POINT_LANES];
                    points.x[round % POINT_LANES] = -points.x[0].floor();
                }
                let expected = points.each(|x, y, z| noise.get(x, y, z));
                let lanes = noise.get_lanes(&points);
                assert_eq!(lanes.map(f32::to_bits), expected.map(f32::to_bits));
            }
        }
    }
}
