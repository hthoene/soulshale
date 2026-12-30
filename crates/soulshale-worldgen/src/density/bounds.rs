//! Bounds of a function over the cells of its interpolation lattice, to find the height above
//! which a chunk is provably empty without sampling the function there.
//!
//! [`Program::not_positive_from`] runs the instructions with intervals instead of values: a 3D
//! noise counts with its whole range, everything that depends on the column only (the 2D
//! terrain shape) is sampled exactly at the lattice points, and an interpolation is bounded by
//! the corners of each cell. Every rule widens its result a little, so the bounds hold for the
//! rounded `float` values the interpreter computes; an instruction without a rule counts with
//! its static range or as unbounded. A function the rules cannot bound simply proves nothing.
//!
//! The cells of a chunk's final density are bounded the same way from their exact corners
//! ([`Program::cell_signs`]): there a cell's interpolations are sampled only where the bounds
//! found so far leave them a say.

use soulshale_base::jcast;
use soulshale_base::math::floor_div;
use std::rc::Rc;

use super::exec::{SamplerContext, gradient};
use super::function::{Axis, leaky_relu, squeeze};
use super::program::{ContextField, GradientTiling, Op, OpIndex, Program};
use super::{FnId, spline::SplineProgram};
use crate::mth::{clamp_f, lerp_f, max_f, min_f};
use crate::volume::DensityVolume;

/// Lower and upper bounds, per lattice point or per cell (indexed by its lowest corner).
#[derive(Clone, Debug)]
struct Bounds {
    lo: Vec<f32>,
    hi: Vec<f32>,
}

impl Bounds {
    fn constant(len: usize, value: f32) -> Self {
        Self {
            lo: vec![value; len],
            hi: vec![value; len],
        }
    }

    fn unknown(len: usize) -> Self {
        Self {
            lo: vec![f32::NEG_INFINITY; len],
            hi: vec![f32::INFINITY; len],
        }
    }

    /// Each pair of bounds mapped by `f` (a rule that selects or orders values without
    /// rounding; rules that compute use [`Self::widened`] on the result).
    fn map(&self, f: impl Fn(f32, f32) -> (f32, f32)) -> Self {
        let mut out = Self::constant(self.lo.len(), 0.0);
        let pairs = self.lo.iter().zip(&self.hi);
        for ((&lo, &hi), (out_lo, out_hi)) in pairs.zip(out.lo.iter_mut().zip(&mut out.hi)) {
            (*out_lo, *out_hi) = sane(f(lo, hi));
        }
        out
    }

    /// Each pair of bounds of `self` and `other` combined by `f` (see [`Self::map`]).
    fn zip(&self, other: &Self, f: impl Fn((f32, f32), (f32, f32)) -> (f32, f32)) -> Self {
        let mut out = Self::constant(self.lo.len(), 0.0);
        let left = self.lo.iter().zip(&self.hi);
        let right = other.lo.iter().zip(&other.hi);
        let pairs = left.zip(right);
        for (((&a_lo, &a_hi), (&b_lo, &b_hi)), (out_lo, out_hi)) in
            pairs.zip(out.lo.iter_mut().zip(&mut out.hi))
        {
            (*out_lo, *out_hi) = sane(f((a_lo, a_hi), (b_lo, b_hi)));
        }
        out
    }

    /// The bounds moved apart a little (see [`widen`]).
    fn widened(mut self) -> Self {
        for (lo, hi) in self.lo.iter_mut().zip(&mut self.hi) {
            (*lo, *hi) = widen((*lo, *hi));
        }
        self
    }
}

/// Unordered or NaN bounds become unbounded.
#[inline]
fn sane((lo, hi): (f32, f32)) -> (f32, f32) {
    // (False for a NaN on either side.)
    if lo <= hi {
        (lo, hi)
    } else {
        (f32::NEG_INFINITY, f32::INFINITY)
    }
}

/// Bounds moved apart by a few units in the last place, so that they also hold for values
/// rounded differently than the bounds were; unordered or NaN bounds become unbounded.
#[inline]
fn widen((lo, hi): (f32, f32)) -> (f32, f32) {
    const RELATIVE: f32 = 1.0e-6;
    // (An infinite bound stays as it is; a NaN on either side fails the comparison.)
    if lo <= hi {
        (
            lo - (lo.abs() * RELATIVE + f32::MIN_POSITIVE),
            hi + (hi.abs() * RELATIVE + f32::MIN_POSITIVE),
        )
    } else {
        (f32::NEG_INFINITY, f32::INFINITY)
    }
}

/// The lower of two values, either one if one is a NaN: a single instruction.
#[inline(always)]
fn lower(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}

/// The higher of two values, as [`lower`].
#[inline(always)]
fn higher(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

/// The hull of two intervals.
#[inline]
fn hull(a: (f32, f32), b: (f32, f32)) -> (f32, f32) {
    (a.0.min(b.0), a.1.max(b.1))
}

#[allow(
    clippy::needless_bitwise_bool,
    reason = "without branches, so it vectorises"
)]
impl Asked {
    /// The same for the cells whose `bounds` (lower, upper) pass `test`.
    fn only(&self, bounds: &Bounds, test: impl Fn(f32, f32) -> bool) -> Self {
        let mut cells = vec![false; self.cells.len()];
        let bounds = bounds.lo.iter().zip(&bounds.hi);
        for ((only, &asked), (&lo, &hi)) in cells.iter_mut().zip(&*self.cells).zip(bounds) {
            *only = asked & test(lo, hi);
        }
        Self {
            cells: Rc::new(cells),
            sign: self.sign,
        }
    }
}

/// Fills `out` with `f` of the values of four columns in each row. (One output per loop: with
/// more the loops do not vectorise.)
#[inline]
fn per_row(out: &mut [f32], columns: [&[f32]; 4], f: impl Fn([f32; 4]) -> f32) {
    let [a, b, c, d] = columns.map(|column| &column[..out.len()]);
    for (y, out) in out.iter_mut().enumerate() {
        *out = f([a[y], b[y], c[y], d[y]]);
    }
}

/// Bounds of an interpolation over the cells of `lattice` (those of `asked`, if given) from the
/// bounds `lo` and `hi` of its corners: the hull of each cell's eight corners. The other cells
/// stay as they are.
#[allow(
    clippy::needless_bitwise_bool,
    reason = "without branches, so it vectorises"
)]
fn cell_hulls(
    lattice: &DensityVolume,
    (lo, hi): (&[f32], &[f32]),
    asked: Option<&[bool]>,
    out: &mut Bounds,
) {
    let rows = jcast::index(lattice.size_y);
    // Of the four corners of each row of a column of cells: the lowest, the highest and a sum
    // that is only finite if all of them are.
    let mut lows = vec![0.0_f32; rows];
    let mut highs = vec![0.0_f32; rows];
    let mut sums = vec![0.0_f32; rows];
    let mut high_sums = vec![0.0_f32; rows];
    for z in 0..lattice.size_z - 1 {
        for x in 0..lattice.size_x - 1 {
            let start = lattice.index(x, 0, z);
            if asked.is_some_and(|asked| !asked[start..start + rows].contains(&true)) {
                continue;
            }
            let starts =
                [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dz)| lattice.index(x + dx, 0, z + dz));
            let (lo, hi) = (
                starts.map(|start| &lo[start..][..rows]),
                starts.map(|start| &hi[start..][..rows]),
            );
            per_row(&mut lows, lo, |[a, b, c, d]| {
                lower(lower(a, b), lower(c, d))
            });
            per_row(&mut highs, hi, |[a, b, c, d]| {
                higher(higher(a, b), higher(c, d))
            });
            per_row(&mut sums, lo, |[a, b, c, d]| a + b + c + d);
            per_row(&mut high_sums, hi, |[a, b, c, d]| a + b + c + d);
            for (sum, &high) in sums.iter_mut().zip(&high_sums) {
                *sum += high;
            }
            let cells = rows - 1;
            let next = [&lows[1..], &highs[1..], &sums[1..]].map(|next| &next[..cells]);
            let (lows, highs, sums) = (&lows[..cells], &highs[..cells], &sums[..cells]);
            let (out_lo, out_hi) = (&mut out.lo[start..][..cells], &mut out.hi[start..][..cells]);
            for y in 0..cells {
                let lo = lower(lows[y], next[0][y]);
                let hi = higher(highs[y], next[1][y]);
                // The interpolation rounds at every step, relative to its largest corner. With
                // a NaN (which `lower` and `higher` may miss), an infinite or a huge corner its
                // steps may not even be numbers.
                let slack = higher(lo.abs(), hi.abs()) * 1.0e-5;
                let (lo, hi) = widen((lo - slack, hi + slack));
                let sum = (sums[y] + next[2][y]).abs();
                let sound = (sum < 1.0e30) & (lo > -1.0e30) & (hi < 1.0e30);
                out_lo[y] = if sound { lo } else { f32::NEG_INFINITY };
                out_hi[y] = if sound { hi } else { f32::INFINITY };
            }
        }
    }
}

/// Whether bounds are evaluated at the lattice points/// Whether bounds are evaluated at the lattice points or over whole cells.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Points,
    Cells,
}

/// The blocks of the cell of `lattice` with the lowest corner `(x, y, z)`.
fn cell_volume(lattice: &DensityVolume, x: i32, y: i32, z: i32) -> DensityVolume {
    DensityVolume::new(
        lattice.step_x,
        lattice.step_y,
        lattice.step_z,
        lattice.block_x(x),
        lattice.block_y(y),
        lattice.block_z(z),
    )
}

struct Evaluator<'a> {
    program: &'a Program,
    scratch: &'a mut SamplerContext,
    /// The corner points of the cells.
    lattice: DensityVolume,
    beardifier_bound: bool,
    /// How many instructions that read a single noise may still be sampled exactly at the
    /// lattice points (those reading none always are).
    exact_noises: u32,
    /// Whether a range choice looks at both branches where the choice is open (else it counts
    /// with its static range there, which keeps large functions cheap).
    open_branches: bool,
    /// Bounds at the lattice points by instruction.
    points: Vec<Option<Rc<Bounds>>>,
    /// Bounds cells from the exact corners of the interpolations ([`CellGrids`], in `scratch`).
    exact: Option<Asked>,
}

/// What is asked of exact bounds ([`Evaluator::exact`]).
#[derive(Clone, Debug)]
struct Asked {
    /// The cells whose bounds are read, by their lowest corner; the others hold anything.
    cells: Rc<Vec<bool>>,
    /// Whether only the sign is asked: a lower bound above zero and an upper bound not above
    /// zero hold, any other bound says nothing.
    sign: bool,
}

impl Evaluator<'_> {
    fn len(&self) -> usize {
        self.lattice.len()
    }

    /// The static range of an instruction as bounds.
    fn static_range(&self, op: OpIndex) -> Bounds {
        let range = self.program.ranges[op as usize];
        if range.is_nai() {
            Bounds::unknown(self.len())
        } else {
            let (lo, hi) = widen((range.min(), range.max()));
            Bounds {
                lo: vec![lo; self.len()],
                hi: vec![hi; self.len()],
            }
        }
    }

    /// Bounds of `op` at the lattice points.
    fn points(&mut self, op: OpIndex) -> Rc<Bounds> {
        if let Some(bounds) = &self.points[op as usize] {
            return Rc::clone(bounds);
        }
        let mut cheap = !self.program.maskable[op as usize];
        if !cheap && self.exact_noises > 0 && self.program.noise_ops[op as usize] <= 1 {
            self.exact_noises -= 1;
            cheap = true;
        }
        let bounds = if cheap {
            // Cheap (no 3D noise): the exact values, in a context of their own so the
            // chunk's cache cells stay as they are.
            let mut values = vec![0.0; self.len()];
            let lattice = self.lattice;
            self.program
                .sample_volume(self.scratch, FnId(op), &mut values, &lattice);
            Bounds {
                lo: values.clone(),
                hi: values,
            }
            .map(|lo, hi| (lo, hi))
        } else {
            self.eval(op, Mode::Points)
        };
        let bounds = Rc::new(bounds);
        self.points[op as usize] = Some(Rc::clone(&bounds));
        bounds
    }

    /// Bounds of `op` in `mode` (cells are not memoised: few instructions are evaluated on
    /// them, each once per reader).
    fn get(&mut self, op: OpIndex, mode: Mode) -> Rc<Bounds> {
        match mode {
            Mode::Points => self.points(op),
            Mode::Cells => Rc::new(self.eval(op, Mode::Cells)),
        }
    }

    /// The range of a Y gradient over each cell (`Mode::Cells`) for a clamped tiling, which is
    /// monotone: its values at the cell's lowest and highest block.
    fn gradient_cells(
        &self,
        axis: Axis,
        tiling: GradientTiling,
        from_coordinate: i32,
        from_value: f32,
        factor: f32,
    ) -> Option<Bounds> {
        if !matches!(tiling, GradientTiling::Clamped { .. }) {
            return None;
        }
        let l = &self.lattice;
        let at = |c: i32| gradient(tiling, from_coordinate, from_value, factor, c);
        let mut out = Bounds::unknown(self.len());
        for z in 0..l.size_z {
            for x in 0..l.size_x {
                for y in 0..l.size_y {
                    let (low, high) = match axis {
                        Axis::X => (l.block_x(x), l.block_x(x) + l.step_x - 1),
                        Axis::Y => (l.block_y(y), l.block_y(y) + l.step_y - 1),
                        Axis::Z => (l.block_z(z), l.block_z(z) + l.step_z - 1),
                    };
                    let (a, b) = (at(low), at(high));
                    let i = l.index(x, y, z);
                    (out.lo[i], out.hi[i]) = sane((a.min(b), a.max(b)));
                }
            }
        }
        Some(out)
    }

    /// Bounds of an interpolation over each cell: the hull of the cell's eight corners.
    fn interpolated_cells(&mut self, input: OpIndex) -> Bounds {
        let corners = self.points(input);
        let mut out = Bounds::unknown(self.len());
        cell_hulls(&self.lattice, (&corners.lo, &corners.hi), None, &mut out);
        out
    }

    /// The exact bounds of `op` over the cells `asked` for.
    fn exact(&mut self, op: OpIndex, asked: Asked) -> Rc<Bounds> {
        if !asked.cells.contains(&true) {
            return Rc::new(Bounds::unknown(self.len()));
        }
        let before = self.exact.replace(asked);
        let bounds = self.get(op, Mode::Cells);
        self.exact = before;
        bounds
    }

    /// The exact bounds of an interpolation over each cell asked for: the hull of the values
    /// at its corners.
    fn exact_cells(&mut self, op: OpIndex, asked: &Asked) -> Bounds {
        let mut out = Bounds::unknown(self.len());
        let corners = self.program.cell_corners(self.scratch, op, &asked.cells);
        cell_hulls(
            &self.lattice,
            (corners, corners),
            Some(&asked.cells),
            &mut out,
        );
        out
    }

    /// Exact bounds of the instructions that ask less of their inputs than every cell's bounds;
    /// `None` for the others, which their rule covers.
    #[allow(
        clippy::needless_bitwise_bool,
        reason = "without branches, so it vectorises"
    )]
    fn exact_rule(&mut self, op: OpIndex, asked: &Asked) -> Option<Bounds> {
        let len = self.len();
        let whole = Asked {
            sign: false,
            ..asked.clone()
        };
        Some(match self.program.ops[op as usize] {
            Op::Interpolated { .. } => self.exact_cells(op, asked),
            Op::ContextBound { field, fallback } => {
                let mut out = Bounds::constant(len, fallback);
                if field == ContextField::Beardifier && self.beardifier_bound {
                    let l = self.lattice;
                    for z in 0..l.size_z - 1 {
                        for x in 0..l.size_x - 1 {
                            for y in 0..l.size_y - 1 {
                                let i = l.index(x, y, z);
                                let zero = asked.cells[i]
                                    && self
                                        .scratch
                                        .beardifier_is_zero_in(&cell_volume(&l, x, y, z));
                                (out.lo[i], out.hi[i]) = if zero {
                                    (0.0, 0.0)
                                } else {
                                    (f32::NEG_INFINITY, f32::INFINITY)
                                };
                            }
                        }
                    }
                }
                out
            }
            // `x + 0` has the sign of `x`: a sum with something that is zero nearly everywhere
            // (the beardifier) asks no more of `x` than its sign.
            Op::Add { left, right } if asked.sign => {
                let r = self.exact(right, whole);
                let mut asked =
                    asked.only(&r, |lo, hi| (lo > f32::NEG_INFINITY) | (hi < f32::INFINITY));
                let bounds = asked.cells.iter().zip(r.lo.iter().zip(&r.hi));
                let zero = bounds.fold(true, |zero, (&asked, (&lo, &hi))| {
                    zero & (!asked | ((lo == 0.0) & (hi == 0.0)))
                });
                asked.sign = zero;
                let l = self.exact(left, asked);
                let sum = |a: (f32, f32), b: (f32, f32)| (a.0 + b.0, a.1 + b.1);
                if zero {
                    // Unwidened: where `right` is zero the sum is `left`.
                    l.zip(&r, sum)
                } else {
                    l.zip(&r, sum).widened()
                }
            }
            Op::Min {
                left,
                right,
                right_min,
            } => {
                let l = self.exact(left, asked.clone());
                // Where `left` is not above zero, neither is the minimum; and where it is not
                // above anything `right` can be, it is the minimum.
                let sign = asked.sign;
                let asks = |lo: f32, hi: f32| if sign { lo > 0.0 } else { hi > right_min };
                let r = self.exact(right, asked.only(&l, asks));
                l.zip(&r, |a, b| {
                    if asks(a.0, a.1) {
                        (lower(a.0, b.0), lower(a.1, b.1))
                    } else {
                        a
                    }
                })
            }
            Op::Max {
                left,
                right,
                right_max,
            } => {
                let l = self.exact(left, asked.clone());
                let sign = asked.sign;
                let asks = |lo: f32, hi: f32| if sign { hi <= 0.0 } else { lo < right_max };
                let r = self.exact(right, asked.only(&l, asks));
                l.zip(&r, |a, b| {
                    if asks(a.0, a.1) {
                        (higher(a.0, b.0), higher(a.1, b.1))
                    } else {
                        a
                    }
                })
            }
            Op::RangeChoice {
                input,
                min_inclusive,
                max_exclusive,
                when_in_range,
                when_out_of_range,
            } => {
                let input = self.exact(input, whole);
                let may_be_in = |lo: f32, hi: f32| (hi >= min_inclusive) & (lo < max_exclusive);
                let may_be_out = |lo: f32, hi: f32| (lo < min_inclusive) | (hi >= max_exclusive);
                let inside = self.exact(when_in_range, asked.only(&input, may_be_in));
                let outside = self.exact(when_out_of_range, asked.only(&input, may_be_out));
                // A branch that is never chosen has empty bounds: the hull is the other's.
                let none = (f32::INFINITY, f32::NEG_INFINITY);
                let mut out = Bounds::unknown(len);
                let (input_lo, input_hi) = (&input.lo[..len], &input.hi[..len]);
                let (a_lo, a_hi) = (&inside.lo[..len], &inside.hi[..len]);
                let (b_lo, b_hi) = (&outside.lo[..len], &outside.hi[..len]);
                let (out_lo, out_hi) = (&mut out.lo[..len], &mut out.hi[..len]);
                for i in 0..len {
                    let (lo, hi) = (input_lo[i], input_hi[i]);
                    let a = if may_be_in(lo, hi) {
                        (a_lo[i], a_hi[i])
                    } else {
                        none
                    };
                    let b = if may_be_out(lo, hi) {
                        (b_lo[i], b_hi[i])
                    } else {
                        none
                    };
                    (out_lo[i], out_hi[i]) = sane((lower(a.0, b.0), higher(a.1, b.1)));
                }
                out
            }
            Op::RangeChoiceConst {
                input,
                min_inclusive,
                max_exclusive,
                when_in_range,
                when_out_of_range,
            } => self.exact(input, whole).map(|lo, hi| {
                if lo >= min_inclusive && hi < max_exclusive {
                    (when_in_range, when_in_range)
                } else if hi < min_inclusive || lo >= max_exclusive {
                    (when_out_of_range, when_out_of_range)
                } else {
                    let (a, b) = (when_in_range, when_out_of_range);
                    (a.min(b), a.max(b))
                }
            }),
            // These keep the sign of their input.
            Op::Squeeze { .. } | Op::Cube { .. } => return None,
            Op::ConstMul { value, .. } if value > 0.0 => return None,
            _ if asked.sign => {
                let bounds = self.exact(op, whole);
                return Some(bounds.as_ref().clone());
            }
            _ => return None,
        })
    }

    /// Bounds of `op`: by its rule, within its static range where the compiler knows one.
    fn eval(&mut self, op: OpIndex, mode: Mode) -> Bounds {
        let range = self.program.ranges[op as usize];
        let exact = self.exact.clone().filter(|_| mode == Mode::Cells);
        if let Some(bounds) = exact.as_ref().and_then(|asked| self.exact_rule(op, asked)) {
            return bounds;
        }
        if exact.is_none() && !range.is_nai() && !self.program.positional[op as usize] {
            // Noises and constants only: the rules would find nothing tighter.
            return self.static_range(op);
        }
        let mut bounds = self.rule(op, mode);
        if !range.is_nai() && (range.min().is_finite() || range.max().is_finite()) {
            let (min, max) = widen((range.min(), range.max()));
            for (lo, hi) in bounds.lo.iter_mut().zip(&mut bounds.hi) {
                // (An empty intersection would mean a value outside the static range: keep
                // the rule's bounds then.)
                let within = (higher(*lo, min), lower(*hi, max));
                (*lo, *hi) = if within.0 <= within.1 {
                    within
                } else {
                    (*lo, *hi)
                };
            }
        }
        bounds
    }

    /// Bounds of `op` by its rule.
    fn rule(&mut self, op: OpIndex, mode: Mode) -> Bounds {
        let len = self.len();
        let program = self.program;
        match program.ops[op as usize] {
            Op::Constant { value } => Bounds::constant(len, value),
            // Nothing is bound (`not_positive_from` gives up with a bound beardifier).
            Op::ContextBound { .. } if self.beardifier_bound => Bounds::unknown(len),
            Op::ContextBound { fallback, .. } => Bounds::constant(len, fallback),
            Op::Gradient {
                axis,
                tiling,
                from_coordinate,
                from_value,
                factor,
            } => match mode {
                // Not maskable: `points` samples it exactly.
                Mode::Points => self.static_range(op),
                Mode::Cells => self
                    .gradient_cells(axis, tiling, from_coordinate, from_value, factor)
                    .unwrap_or_else(|| self.static_range(op)),
            },
            Op::Interpolated {
                input,
                cell_size_xz,
                cell_size_y,
                ..
            } => {
                let l = self.lattice;
                if (cell_size_xz, cell_size_y, cell_size_xz) != (l.step_x, l.step_y, l.step_z) {
                    return self.static_range(op);
                }
                match mode {
                    // A lattice point is a cell corner: the input's value there.
                    Mode::Points => self.points(input).as_ref().clone().widened(),
                    Mode::Cells => self.interpolated_cells(input),
                }
            }
            Op::Cached { input, .. } | Op::BlendDensity { input } => {
                self.get(input, mode).as_ref().clone()
            }
            Op::Add { left, right } => {
                let (l, r) = (self.get(left, mode), self.get(right, mode));
                l.zip(&r, |a, b| (a.0 + b.0, a.1 + b.1)).widened()
            }
            Op::Sub { left, right } => {
                let (l, r) = (self.get(left, mode), self.get(right, mode));
                l.zip(&r, |a, b| (a.0 - b.1, a.1 - b.0)).widened()
            }
            Op::Mul { left, right } => {
                let (l, r) = (self.get(left, mode), self.get(right, mode));
                l.zip(&r, |a, b| {
                    let products = [a.0 * b.0, a.0 * b.1, a.1 * b.0, a.1 * b.1];
                    // `0 * inf` is NaN: `widen` then gives up.
                    products
                        .into_iter()
                        .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| {
                            if p.is_nan() {
                                (f32::NAN, f32::NAN)
                            } else {
                                (lo.min(p), hi.max(p))
                            }
                        })
                })
                .widened()
            }
            Op::Min { left, right, .. } => {
                // The left side decides how low the minimum is; the right side (often a
                // large function of its own) counts with its static range if it has one.
                let l = self.get(left, mode);
                let r = if program.ranges[right as usize].is_nai() {
                    self.get(right, mode)
                } else {
                    Rc::new(self.static_range(right))
                };
                l.zip(&r, |a, b| (a.0.min(b.0), a.1.min(b.1)))
            }
            Op::Max { left, right, .. } => {
                let (l, r) = (self.get(left, mode), self.get(right, mode));
                l.zip(&r, |a, b| (a.0.max(b.0), a.1.max(b.1)))
            }
            _ => self.rule_unary(op, mode),
        }
    }

    /// Bounds of `op` by its rule: the unary instructions (`rule` continued).
    fn rule_unary(&mut self, op: OpIndex, mode: Mode) -> Bounds {
        let program = self.program;
        match program.ops[op as usize] {
            Op::ConstAdd { input, value } => self
                .get(input, mode)
                .map(|lo, hi| (lo + value, hi + value))
                .widened(),
            Op::ConstSub { value, input } => self
                .get(input, mode)
                .map(|lo, hi| (value - hi, value - lo))
                .widened(),
            Op::ConstMul { input, value } => self
                .get(input, mode)
                .map(|lo, hi| {
                    if value >= 0.0 {
                        (lo * value, hi * value)
                    } else {
                        (hi * value, lo * value)
                    }
                })
                .widened(),
            Op::ConstMin { input, value } => self
                .get(input, mode)
                .map(|lo, hi| (min_f(lo, value), min_f(hi, value))),
            Op::ConstMax { input, value } => self
                .get(input, mode)
                .map(|lo, hi| (max_f(lo, value), max_f(hi, value))),
            Op::Abs { input } => self.get(input, mode).map(|lo, hi| {
                if lo >= 0.0 {
                    (lo, hi)
                } else if hi <= 0.0 {
                    (-hi, -lo)
                } else {
                    (0.0, (-lo).max(hi))
                }
            }),
            Op::Square { input } => self
                .get(input, mode)
                .map(|lo, hi| {
                    if lo >= 0.0 {
                        (lo * lo, hi * hi)
                    } else if hi <= 0.0 {
                        (hi * hi, lo * lo)
                    } else {
                        (0.0, (lo * lo).max(hi * hi))
                    }
                })
                .widened(),
            Op::Cube { input } => self
                .get(input, mode)
                .map(|lo, hi| (lo * lo * lo, hi * hi * hi))
                .widened(),
            Op::LeakyRelu {
                input,
                negative_factor,
            } if negative_factor >= 0.0 => self
                .get(input, mode)
                .map(|lo, hi| {
                    (
                        leaky_relu(negative_factor, lo),
                        leaky_relu(negative_factor, hi),
                    )
                })
                .widened(),
            Op::Negate { input } => self.get(input, mode).map(|lo, hi| (-hi, -lo)),
            Op::Squeeze { input } => self
                .get(input, mode)
                .map(|lo, hi| (squeeze(lo), squeeze(hi)))
                .widened(),
            Op::Clamp { input, min, max } => self
                .get(input, mode)
                .map(|lo, hi| (clamp_f(lo, min, max), clamp_f(hi, min, max))),
            _ => self.rule_choice(op, mode),
        }
    }

    /// Bounds of `op` by its rule: lerps, range choices and splines (`rule` continued).
    fn rule_choice(&mut self, op: OpIndex, mode: Mode) -> Bounds {
        let len = self.len();
        let program = self.program;
        match program.ops[op as usize] {
            Op::Lerp {
                alpha,
                first,
                second,
            } => {
                let alpha = self.get(alpha, mode);
                let (f, s) = (self.get(first, mode), self.get(second, mode));
                let mut out = f.zip(&s, hull).widened();
                for i in 0..len {
                    if !(alpha.lo[i] >= 0.0 && alpha.hi[i] <= 1.0) {
                        (out.lo[i], out.hi[i]) = (f32::NEG_INFINITY, f32::INFINITY);
                    }
                }
                out
            }
            Op::LerpConstFirst {
                alpha,
                first,
                second,
            } => {
                let alpha = self.get(alpha, mode);
                let second = self.get(second, mode);
                let mut out = Bounds::unknown(len);
                for i in 0..len {
                    let (a_lo, a_hi) = (alpha.lo[i], alpha.hi[i]);
                    let s = (second.lo[i], second.hi[i]);
                    let bounds = if a_lo == 0.0 && a_hi == 0.0 {
                        (first, first)
                    } else if a_lo == 1.0 && a_hi == 1.0 {
                        s
                    } else if a_lo == a_hi && a_lo > 0.0 && a_lo < 1.0 {
                        // `first + alpha * (second - first)` grows with `second`.
                        (lerp_f(a_lo, first, s.0), lerp_f(a_lo, first, s.1))
                    } else if a_lo >= 0.0 && a_hi <= 1.0 {
                        hull((first, first), s)
                    } else {
                        (f32::NEG_INFINITY, f32::INFINITY)
                    };
                    (out.lo[i], out.hi[i]) = widen(bounds);
                }
                out
            }
            Op::LerpConstSecond {
                alpha,
                first,
                second,
            } => {
                let alpha = self.get(alpha, mode);
                let first = self.get(first, mode);
                let mut out = Bounds::unknown(len);
                for i in 0..len {
                    if alpha.lo[i] >= 0.0 && alpha.hi[i] <= 1.0 {
                        (out.lo[i], out.hi[i]) =
                            widen(hull((first.lo[i], first.hi[i]), (second, second)));
                    }
                }
                out
            }
            Op::RangeChoice {
                input,
                min_inclusive,
                max_exclusive,
                when_in_range,
                when_out_of_range,
            } => {
                let input = self.get(input, mode);
                let is_in = |i: usize| input.lo[i] >= min_inclusive && input.hi[i] < max_exclusive;
                let is_out = |i: usize| input.hi[i] < min_inclusive || input.lo[i] >= max_exclusive;
                // A branch is only looked at where it is certainly chosen; where the choice
                // is open the instruction counts with its static range.
                let open = self.open_branches;
                let inside = (0..len)
                    .any(|i| is_in(i) || (open && !is_out(i)))
                    .then(|| self.get(when_in_range, mode));
                let outside = (0..len)
                    .any(|i| is_out(i) || (open && !is_in(i)))
                    .then(|| self.get(when_out_of_range, mode));
                let mut out = self.static_range(op);
                for i in 0..len {
                    let a = inside.as_ref().map(|b| (b.lo[i], b.hi[i]));
                    let b = outside.as_ref().map(|b| (b.lo[i], b.hi[i]));
                    let bounds = match (is_in(i), is_out(i), a, b) {
                        (true, _, Some(a), _) => Some(a),
                        (_, true, _, Some(b)) => Some(b),
                        (false, false, Some(a), Some(b)) if open => Some(hull(a, b)),
                        _ => None,
                    };
                    if let Some(bounds) = bounds {
                        (out.lo[i], out.hi[i]) = bounds;
                    }
                }
                out
            }
            Op::RangeChoiceConst {
                when_in_range,
                when_out_of_range,
                ..
            } => Bounds {
                lo: vec![when_in_range.min(when_out_of_range); len],
                hi: vec![when_in_range.max(when_out_of_range); len],
            },
            Op::Spline { spline } => self.spline_range(op, &program.splines[spline as usize]),
            _ => self.static_range(op),
        }
    }

    /// A spline has no rule: its static range.
    fn spline_range(&self, op: OpIndex, _spline: &SplineProgram) -> Bounds {
        self.static_range(op)
    }
}

/// The cells of a volume where a function may be positive ([`Program::positive_cells`]).
#[derive(Debug)]
pub struct PositiveCells {
    /// The corner points of the cells.
    lattice: DensityVolume,
    /// Per cell, by its lowest corner.
    open: Vec<bool>,
    /// The smallest box around those cells; `None` if there are none.
    pub hull: Option<DensityVolume>,
}

impl PositiveCells {
    /// The boxes one cell wide around those cells: one per column of cells that has any, widened
    /// to multiples of `y_period` as far as `volume` reaches.
    pub fn columns(
        &self,
        volume: &DensityVolume,
        y_period: i32,
    ) -> impl Iterator<Item = DensityVolume> + '_ {
        let l = &self.lattice;
        let (bottom, top) = (volume.min_y, volume.min_y + volume.size_y);
        let columns = (0..l.size_z - 1).flat_map(move |z| (0..l.size_x - 1).map(move |x| (x, z)));
        columns.filter_map(move |(x, z)| {
            let start = l.index(x, 0, z);
            let cells = &self.open[start..][..jcast::index(l.size_y - 1)];
            let lowest = l.block_y(jcast::len(cells.iter().position(|&open| open)?));
            let highest = l.block_y(jcast::len(cells.iter().rposition(|&open| open)?) + 1) - 1;
            let from = (floor_div(lowest, y_period) * y_period).max(bottom);
            let to = ((floor_div(highest, y_period) + 1) * y_period).min(top);
            Some(DensityVolume::new(
                l.step_x,
                to - from,
                l.step_z,
                l.block_x(x),
                from,
                l.block_z(z),
            ))
        })
    }
}

impl Program {
    /// The lowest block Y `top >= from_y` such that the masked-cache root `f` is proven to be
    /// `<= 0` at every block of `volume` from `top` up; `top` is a whole number of cell rows
    /// above the volume's bottom, and `volume.max_y() + 1` if nothing is proven (always for
    /// volumes that are not made of whole cells, as single columns).
    ///
    /// `scratch` is a context of the caller's other than the chunk's (its contents are
    /// irrelevant); `beardifier_bound` says whether the chunk's context binds the beardifier.
    pub fn not_positive_from(
        &self,
        scratch: &mut SamplerContext,
        f: FnId,
        volume: &DensityVolume,
        from_y: i32,
        beardifier_bound: bool,
    ) -> i32 {
        let top = volume.max_y() + 1;
        let Some((root, xz, cy)) = self.root_lattice else {
            return top;
        };
        if beardifier_bound {
            // Structures add density wherever their pieces are.
            return top;
        }
        let aligned =
            |min: i32, size: i32, cell: i32| min.rem_euclid(cell) == 0 && size % cell == 0;
        if root != f
            || (volume.step_x, volume.step_y, volume.step_z) != (1, 1, 1)
            || !aligned(volume.min_x, volume.size_x, xz)
            || !aligned(volume.min_y, volume.size_y, cy)
            || !aligned(volume.min_z, volume.size_z, xz)
        {
            return top;
        }
        // The first cell row whose blocks are all at or above `from_y`.
        let rows = volume.size_y / cy;
        let first = jcast::l2i(
            (i64::from(from_y) - i64::from(volume.min_y) + i64::from(cy) - 1)
                .div_euclid(i64::from(cy))
                .clamp(0, i64::from(rows)),
        );
        if first >= rows {
            return top;
        }
        let lattice = DensityVolume::with_step(
            volume.size_x / xz + 1,
            rows - first + 1,
            volume.size_z / xz + 1,
            volume.min_x,
            volume.min_y + first * cy,
            volume.min_z,
            xz,
            cy,
            xz,
        );
        scratch.reset();
        let mut evaluator = Evaluator {
            program: self,
            scratch,
            lattice,
            beardifier_bound,
            exact_noises: 0,
            open_branches: false,
            points: vec![None; self.ops.len()],
            exact: None,
        };
        let bounds = evaluator.eval(f.0, Mode::Cells);
        // From the top down: the rows whose cells are all proven.
        let mut proven = lattice.size_y - 1;
        'rows: while proven > 0 {
            let y = proven - 1;
            for z in 0..lattice.size_z - 1 {
                for x in 0..lattice.size_x - 1 {
                    // (A NaN bound proves nothing.)
                    let hi = bounds.hi[lattice.index(x, y, z)];
                    if hi > 0.0 || hi.is_nan() {
                        break 'rows;
                    }
                }
            }
            proven = y;
        }
        lattice.block_y(proven)
    }

    /// The cells of `volume` where `f` may be positive: everywhere else it is proven to be
    /// `<= 0`. For small functions (the ore veins): the first noises the bounds meet are sampled
    /// exactly at the corners of the interpolation cells, which costs a fraction of sampling the
    /// volume. `None` if the volume is not made of whole cells.
    ///
    /// `scratch` is a context of the caller's other than the one `f` is sampled in.
    pub fn positive_cells(
        &self,
        scratch: &mut SamplerContext,
        f: FnId,
        volume: &DensityVolume,
    ) -> Option<PositiveCells> {
        let (lattice, bounds) = self.vein_bounds(scratch, f, volume)?;
        let (mut lo, mut hi) = ([i32::MAX; 3], [i32::MIN; 3]);
        // (A NaN bound proves nothing.)
        let open = bounds.hi.iter().map(|&hi| hi > 0.0 || hi.is_nan());
        let open: Vec<bool> = open.collect();
        for z in 0..lattice.size_z - 1 {
            for x in 0..lattice.size_x - 1 {
                for y in 0..lattice.size_y - 1 {
                    if open[lattice.index(x, y, z)] {
                        for (axis, v) in [x, y, z].into_iter().enumerate() {
                            lo[axis] = lo[axis].min(v);
                            hi[axis] = hi[axis].max(v);
                        }
                    }
                }
            }
        }
        let hull = (lo[0] <= hi[0]).then(|| {
            let (min_x, min_y, min_z) = (
                lattice.block_x(lo[0]),
                lattice.block_y(lo[1]),
                lattice.block_z(lo[2]),
            );
            DensityVolume::new(
                lattice.block_x(hi[0] + 1) - min_x,
                lattice.block_y(hi[1] + 1) - min_y,
                lattice.block_z(hi[2] + 1) - min_z,
                min_x,
                min_y,
                min_z,
            )
        });
        Some(PositiveCells {
            lattice,
            open,
            hull,
        })
    }

    /// The interpolation lattice of `volume` for `f` and the bounds of `f` per cell (by the
    /// cell's lowest corner), for the small functions of [`Self::positive_cells`]; `None` if
    /// the volume is not made of whole cells.
    fn vein_bounds(
        &self,
        scratch: &mut SamplerContext,
        f: FnId,
        volume: &DensityVolume,
    ) -> Option<(DensityVolume, Bounds)> {
        let (xz, cy) = self.interpolation_lattice(f)?;
        let aligned =
            |min: i32, size: i32, cell: i32| min.rem_euclid(cell) == 0 && size % cell == 0;
        if (volume.step_x, volume.step_y, volume.step_z) != (1, 1, 1)
            || !aligned(volume.min_x, volume.size_x, xz)
            || !aligned(volume.min_y, volume.size_y, cy)
            || !aligned(volume.min_z, volume.size_z, xz)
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
        scratch.reset();
        let mut evaluator = Evaluator {
            program: self,
            scratch,
            lattice,
            beardifier_bound: true,
            // The first noise met decides for most chunks (whether there is a vein at all);
            // where it leaves cells open, the two that shape the vein close most of them.
            exact_noises: 3,
            open_branches: true,
            points: vec![None; self.ops.len()],
            exact: None,
        };
        Some((lattice, evaluator.eval(f.0, Mode::Cells)))
    }

    /// The signs of the function being sampled cell by cell ([`Self::begin_cells`] returned
    /// `lattice`) in the cells of `asked` (by their lowest corner), as far as the corners of
    /// its interpolations prove them; [`Sign::Open`] or [`Sign::Solid`] hold for every block of
    /// the cell. The other cells get [`Sign::Unknown`].
    pub fn cell_signs(
        &self,
        ctx: &mut SamplerContext,
        f: FnId,
        lattice: &DensityVolume,
        asked: &Rc<Vec<bool>>,
        signs: &mut Vec<Sign>,
    ) {
        let bounds = self.cell_bounds(ctx, f, lattice, asked, true);
        signs.clear();
        let bounds = bounds.lo.iter().zip(&bounds.hi);
        signs.extend(asked.iter().zip(bounds).map(|(&asked, (&lo, &hi))| {
            if asked && lo > 0.0 {
                Sign::Solid
            } else if asked && hi <= 0.0 {
                Sign::Open
            } else {
                Sign::Unknown
            }
        }));
    }

    /// Samples the corners that sampling the function over the cells of `asked` will need, all
    /// at once (as [`Self::cell_signs`], for the values).
    pub fn prepare_cells(
        &self,
        ctx: &mut SamplerContext,
        f: FnId,
        lattice: &DensityVolume,
        asked: &Rc<Vec<bool>>,
    ) {
        self.cell_bounds(ctx, f, lattice, asked, false);
    }

    fn cell_bounds(
        &self,
        ctx: &mut SamplerContext,
        f: FnId,
        lattice: &DensityVolume,
        asked: &Rc<Vec<bool>>,
        sign: bool,
    ) -> Rc<Bounds> {
        let beardifier_bound = ctx.has_beardifier();
        let mut evaluator = Evaluator {
            program: self,
            scratch: ctx,
            lattice: *lattice,
            beardifier_bound,
            exact_noises: 0,
            open_branches: true,
            points: Vec::new(),
            exact: None,
        };
        let cells = Rc::clone(asked);
        evaluator.exact(f.0, Asked { cells, sign })
    }
}

/// What the corners of a cell prove about a function in it ([`Program::cell_signs`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    /// Above zero at every block.
    Solid,
    /// Not above zero (and a number) at every block.
    Open,
    Unknown,
}
