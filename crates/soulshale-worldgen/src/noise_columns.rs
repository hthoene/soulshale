//! The blocks of the noise step per column, as bits: what the terrain stage hands from the noise
//! step to the surface step.
//!
//! The noise step ([`crate::generator`]) writes the blocks into the chunk and notes here, for
//! each of the 256 columns, which rows are solid, which hold a fluid and which fluids Vanilla
//! marks for post-processing. The surface step ([`crate::material::MaterialSystem`]) reads the
//! shape of a column from the bits: a run of 64 rows is one word, so it can walk a column by its
//! runs ([`NoiseColumns::runs`]) instead of reading its blocks back.
//!
//! The bits describe the chunk as the noise step left it and never change afterwards: not when
//! the surface rules replace blocks, not when a carver opens them, not when the eroded badlands
//! add their pillars (they do so before the rules of the column run: the surface step accounts
//! for that column itself). If anything else wrote the blocks (a plugin's step, a chunk that was
//! not empty), the bits are read back from the chunk ([`NoiseColumns::read`]), so they always
//! agree with the blocks when the surface step starts.

use soulshale_base::jcast;
use soulshale_data::block::BlockState;

use crate::proto::ProtoChunk;

/// Rows per word.
const WORD: usize = 64;

/// What the surface step tells apart: Vanilla's `isAir`, a block with a fluid, and the rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockKind {
    Air,
    Fluid,
    Solid,
}

impl BlockKind {
    /// The kind of `state`.
    #[inline]
    pub fn of(state: BlockState) -> Self {
        if state.is_air() {
            Self::Air
        } else if state.fluid_state().is_empty() {
            Self::Solid
        } else {
            Self::Fluid
        }
    }
}

/// Blocks of one kind above each other: the block Y of the lowest and the highest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub kind: BlockKind,
    pub bottom: i32,
    pub top: i32,
}

impl Run {
    /// Whether it is of solid blocks and holds the block at `y`.
    #[inline]
    pub fn is_solid_at(&self, y: i32) -> bool {
        self.kind == BlockKind::Solid && (self.bottom..=self.top).contains(&y)
    }
}

/// The columns of a chunk after its noise step. Columns are indexed `x + z * 16` (local), rows
/// from the chunk's lowest block up; row `r` is bit `r % 64` of word `r / 64` of its column. A
/// row that is neither solid nor fluid is air.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NoiseColumns {
    min_y: i32,
    height: usize,
    /// Words per column and kind.
    words: usize,
    solid: Vec<u64>,
    fluid: Vec<u64>,
    marks: Vec<u64>,
    /// The block all solid rows hold, if they hold one.
    pub(crate) solid_block: Option<BlockState>,
}

impl NoiseColumns {
    /// Empty columns (all air) of `height` rows from `min_y` up; keeps the allocations.
    pub fn reset(&mut self, min_y: i32, height: usize) {
        self.min_y = min_y;
        self.height = height;
        self.words = height.div_ceil(WORD);
        self.solid_block = None;
        for bits in [&mut self.solid, &mut self.fluid, &mut self.marks] {
            bits.clear();
            bits.resize(self.words * 256, 0);
        }
    }

    /// Reads the columns back from the blocks of `chunk` and the positions `marks` recorded for
    /// post-processing.
    pub fn read(&mut self, chunk: &ProtoChunk, marks: &[(i32, i32, i32)]) {
        let height = jcast::index(chunk.height());
        self.reset(chunk.min_y(), height);
        let mut states = Vec::with_capacity(height);
        let mut last = (BlockState::AIR, BlockKind::Air);
        for column in 0..256 {
            let (x, z) = (jcast::len(column & 15), jcast::len(column >> 4));
            states.clear();
            chunk.column_states(x, z, chunk.min_y(), chunk.max_y(), &mut states);
            for (row, &state) in states.iter().enumerate() {
                if state != last.0 {
                    last = (state, BlockKind::of(state));
                }
                let (word, bit) = (column * self.words + row / WORD, 1 << (row % WORD));
                match last.1 {
                    BlockKind::Air => {}
                    BlockKind::Fluid => self.fluid[word] |= bit,
                    BlockKind::Solid => self.solid[word] |= bit,
                }
            }
        }
        for &(x, y, z) in marks {
            let column = jcast::index((x & 15) | (z & 15) << 4);
            self.add_marks(column, jcast::index(y - self.min_y), 1);
        }
    }

    /// Makes the rows of `bits`, counted from `row` up, solid.
    #[inline]
    pub(crate) fn add_solid(&mut self, column: usize, row: usize, bits: u64) {
        add(&mut self.solid[column * self.words..], row, bits);
    }

    /// Makes the rows of `bits`, counted from `row` up, fluid.
    #[inline]
    pub(crate) fn add_fluid(&mut self, column: usize, row: usize, bits: u64) {
        add(&mut self.fluid[column * self.words..], row, bits);
    }

    /// Marks the rows of `bits`, counted from `row` up, for post-processing.
    #[inline]
    pub(crate) fn add_marks(&mut self, column: usize, row: usize, bits: u64) {
        add(&mut self.marks[column * self.words..], row, bits);
    }

    /// The Y of row 0.
    pub fn min_y(&self) -> i32 {
        self.min_y
    }

    /// Rows per column.
    pub fn height(&self) -> usize {
        self.height
    }

    /// The solid rows of a column.
    #[inline]
    pub fn solid(&self, column: usize) -> &[u64] {
        &self.solid[column * self.words..][..self.words]
    }

    /// The fluid rows of a column.
    #[inline]
    pub fn fluid(&self, column: usize) -> &[u64] {
        &self.fluid[column * self.words..][..self.words]
    }

    /// The rows of a column whose fluid is marked for post-processing
    /// (`scheduleFluidUpdateForIndex`).
    #[inline]
    pub fn marks(&self, column: usize) -> &[u64] {
        &self.marks[column * self.words..][..self.words]
    }

    /// One above the highest block of a column that is not air (`NoiseChunk`'s column max Y + 1);
    /// the lowest Y of the chunk for a column of air.
    pub fn top(&self, column: usize) -> i32 {
        let words = self
            .solid(column)
            .iter()
            .zip(self.fluid(column))
            .enumerate();
        let rows = words
            .rev()
            .map(|(word, (solid, fluid))| (word, solid | fluid))
            .find(|&(_, filled)| filled != 0)
            .map_or(0, |(word, filled)| word * WORD + bits_of(filled));
        self.min_y + jcast::len(rows)
    }

    /// The kind of the block at `y`; air outside the chunk's height.
    #[inline]
    pub fn kind(&self, column: usize, y: i32) -> BlockKind {
        let row = i64::from(y) - i64::from(self.min_y);
        let Some(row) = usize::try_from(row).ok().filter(|&row| row < self.height) else {
            return BlockKind::Air;
        };
        let (word, bit) = (row / WORD, row % WORD);
        if self.solid(column)[word] >> bit & 1 != 0 {
            BlockKind::Solid
        } else if self.fluid(column)[word] >> bit & 1 != 0 {
            BlockKind::Fluid
        } else {
            BlockKind::Air
        }
    }

    /// The runs of a column from its highest block that is not air down to the chunk's lowest
    /// row, top down: next to each other they never have the same kind.
    pub fn runs(&self, column: usize) -> Runs<'_> {
        Runs {
            solid: self.solid(column),
            fluid: self.fluid(column),
            min_y: self.min_y,
            end: jcast::index(self.top(column) - self.min_y),
        }
    }

    /// Records the marks in `chunk`, in the order Vanilla's fill makes them: by Z, X, then top
    /// down.
    pub(crate) fn record_marks(&self, chunk: &mut ProtoChunk) {
        let (min_x, min_z) = (chunk.pos().min_block_x(), chunk.pos().min_block_z());
        for column in 0..256 {
            let x = min_x + jcast::len(column & 15);
            let z = min_z + jcast::len(column >> 4);
            for (word, &bits) in self.marks(column).iter().enumerate().rev() {
                let mut bits = bits;
                while bits != 0 {
                    let bit = bits_of(bits) - 1;
                    let y = self.min_y + jcast::len(word * WORD + bit);
                    chunk.mark_post_processing(x, y, z);
                    bits ^= 1 << bit;
                }
            }
        }
    }
}

/// How many bits `word` needs: one above its highest set bit.
#[inline]
fn bits_of(word: u64) -> usize {
    WORD - word.leading_zeros() as usize
}

/// Sets `bits`, shifted up by `row`, in a column's `words`.
#[inline]
fn add(words: &mut [u64], row: usize, bits: u64) {
    let (word, shift) = (row / WORD, row % WORD);
    words[word] |= bits << shift;
    if shift != 0 && bits >> (WORD - shift) != 0 {
        words[word + 1] |= bits >> (WORD - shift);
    }
}

/// The runs of a column, top down ([`NoiseColumns::runs`]).
#[derive(Clone, Debug)]
pub struct Runs<'a> {
    solid: &'a [u64],
    fluid: &'a [u64],
    min_y: i32,
    /// One above the highest row not returned yet.
    end: usize,
}

impl Iterator for Runs<'_> {
    type Item = Run;

    fn next(&mut self) -> Option<Run> {
        let top = self.end.checked_sub(1)?;
        let (solid, fluid) = (self.solid, self.fluid);
        let is = |words: &[u64]| words[top / WORD] >> (top % WORD) & 1 != 0;
        let (kind, bottom) = if is(solid) {
            (BlockKind::Solid, run_bottom(top, |word| solid[word]))
        } else if is(fluid) {
            (BlockKind::Fluid, run_bottom(top, |word| fluid[word]))
        } else {
            let air = |word: usize| !(solid[word] | fluid[word]);
            (BlockKind::Air, run_bottom(top, air))
        };
        self.end = bottom;
        Some(Run {
            kind,
            bottom: self.min_y + jcast::len(bottom),
            top: self.min_y + jcast::len(top),
        })
    }
}

/// The lowest row of the set rows of `words` that reach down from `top` without a gap.
#[inline]
fn run_bottom(top: usize, words: impl Fn(usize) -> u64) -> usize {
    let mut word = top / WORD;
    // The rows that end the run, at and below `top`.
    let mut gaps = !words(word) & (u64::MAX >> (WORD - 1 - top % WORD));
    loop {
        if gaps != 0 {
            return word * WORD + bits_of(gaps);
        }
        if word == 0 {
            return 0;
        }
        word -= 1;
        gaps = !words(word);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words answer as a plain array of kinds does: kinds, tops, runs.
    #[test]
    fn bits_answer_as_blocks() {
        let mut columns = NoiseColumns::default();
        columns.reset(-64, 144);
        let mut seed = 7u64;
        for column in 0..256 {
            let mut kinds = [BlockKind::Air; 144];
            let mut row = 0;
            while row < 144 {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                let length = jcast::index(jcast::len((seed >> 33) as usize % 70)).min(144 - row);
                let kind =
                    [BlockKind::Air, BlockKind::Fluid, BlockKind::Solid][(seed >> 50) as usize % 3];
                kinds[row..row + length].fill(kind);
                if length == 64 {
                    match kind {
                        BlockKind::Solid => columns.add_solid(column, row, u64::MAX),
                        BlockKind::Fluid => columns.add_fluid(column, row, u64::MAX),
                        BlockKind::Air => {}
                    }
                } else {
                    for row in row..row + length {
                        match kind {
                            BlockKind::Solid => columns.add_solid(column, row, 1),
                            BlockKind::Fluid => columns.add_fluid(column, row, 1),
                            BlockKind::Air => {}
                        }
                    }
                }
                row += length;
            }
            let mut expected: Vec<Run> = Vec::new();
            let top = kinds.iter().rposition(|&k| k != BlockKind::Air);
            assert_eq!(columns.top(column), top.map_or(-64, |t| jcast::len(t) - 63));
            for y in (0..top.map_or(0, |t| t + 1)).rev() {
                let (kind, y) = (kinds[y], jcast::len(y) - 64);
                assert_eq!(columns.kind(column, y), kind);
                match expected.last_mut() {
                    Some(run) if run.kind == kind => run.bottom = y,
                    _ => expected.push(Run {
                        kind,
                        bottom: y,
                        top: y,
                    }),
                }
            }
            assert_eq!(columns.runs(column).collect::<Vec<_>>(), expected);
        }
        assert_eq!(columns.kind(0, -65), BlockKind::Air);
        assert_eq!(columns.kind(0, 80), BlockKind::Air);
    }
}
