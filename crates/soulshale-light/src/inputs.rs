//! Reads what light needs to know of the blocks of a chunk ([`SectionInputs`]).

use std::sync::{Arc, OnceLock};

use soulshale_chunk::Chunk;
use soulshale_chunk::light_inputs::{CellInputs, SectionInputs};

use crate::facts::{EMITS, ENTERS, HAS_SHAPE, LightFacts};

/// Cells of a section.
const CELLS: usize = 4096;

/// The section inputs of a chunk, read when first asked for: kept with the chunk, or only here.
pub(crate) enum Sections<'a> {
    Kept(&'a [OnceLock<SectionInputs>]),
    Own(Box<[OnceLock<SectionInputs>]>),
}

impl<'a> Sections<'a> {
    /// The inputs of `chunk`: the ones it keeps, which it does from now on with `keep`.
    pub(crate) fn of(chunk: &'a Chunk, keep: bool) -> Self {
        let kept = if keep {
            Some(chunk.light_inputs().get_or_init(chunk.section_count()))
        } else {
            chunk.light_inputs().get()
        };
        match kept {
            Some(kept) => Sections::Kept(&kept.sections),
            None => Sections::Own(vec![OnceLock::new(); chunk.section_count()].into()),
        }
    }

    /// The inputs of section `index` of `chunk`, the one [`Self::of`] took.
    #[inline]
    pub(crate) fn get(&self, chunk: &Chunk, index: usize) -> &SectionInputs {
        let sections = match self {
            Sections::Kept(sections) => sections,
            Sections::Own(sections) => &**sections,
        };
        sections[index].get_or_init(|| read(LightFacts::get(), chunk, index))
    }
}

/// The inputs of section `index` of a chunk.
fn read(facts: &LightFacts, chunk: &Chunk, index: usize) -> SectionInputs {
    let kinds = facts.kinds();
    let section = chunk.section_blocks(index);
    if section.is_empty() {
        return SectionInputs::Open;
    }
    if let Some(state) = section.single() {
        match kinds[usize::from(state)] {
            0 => return SectionInputs::Closed,
            ENTERS => return SectionInputs::Open,
            _ => {}
        }
    }
    let mut passes = [0; 256];
    let mut blocks = [0; CELLS];
    // Dense: the states column by column, bottom up, a column of `z` after the other. Else in the
    // order of the cells.
    let dense = chunk.dense_blocks().map(|d| d.section_states(index));
    let states = dense.unwrap_or_else(|| {
        section.copy_to(&mut blocks);
        &blocks
    });
    let (runs, _) = states.as_chunks::<16>();
    let mut any = 0;
    if dense.is_some() {
        for (z, columns) in runs.as_chunks::<16>().0.iter().enumerate() {
            let mut rows = [0; 16];
            for (row, column) in rows.iter_mut().zip(columns) {
                let (bits, kind) = enters(kinds, column);
                any |= kind;
                *row = bits;
            }
            transpose(&mut rows);
            for (y, row) in rows.into_iter().enumerate() {
                passes[(y << 4) | z] = row;
            }
        }
    } else {
        for (row, cells) in passes.iter_mut().zip(runs) {
            let (bits, kind) = enters(kinds, cells);
            any |= kind;
            *row = bits;
        }
    }
    let (mut emitters, mut shaped) = (Vec::new(), Vec::new());
    if any & (EMITS | HAS_SHAPE) != 0 {
        for (i, &state) in states.iter().enumerate() {
            let kind = kinds[usize::from(state)];
            if kind & (EMITS | HAS_SHAPE) == 0 {
                continue;
            }
            let cell = if dense.is_some() {
                ((i & 15) << 8) | (i >> 4)
            } else {
                i
            } as u16;
            if kind & EMITS != 0 {
                emitters.push((cell, LightFacts::light(state).0));
            }
            if kind & HAS_SHAPE != 0 {
                shaped.push((cell, facts.shape_of(state) as u16));
            }
        }
    } else if passes == [u16::MAX; 256] {
        return SectionInputs::Open;
    } else if passes == [0; 256] {
        return SectionInputs::Closed;
    }
    SectionInputs::Cells(Arc::new(CellInputs {
        passes,
        emitters: emitters.into(),
        shaped: shaped.into(),
    }))
}

/// Which of 16 cells light can enter, one bit each, and the kinds of all of them together.
#[inline]
fn enters(kinds: &[u8; 1 << 16], cells: &[u16; 16]) -> (u16, u8) {
    // Most runs of cells hold one state.
    let first = cells[0];
    if cells.iter().fold(0, |diff, &state| diff | (state ^ first)) == 0 {
        let kind = kinds[usize::from(first)];
        return (0u16.wrapping_sub(u16::from(kind & ENTERS)), kind);
    }
    let (mut bits, mut any) = (0, 0);
    for (i, &state) in cells.iter().enumerate() {
        let kind = kinds[usize::from(state)];
        bits |= u16::from(kind & ENTERS) << i;
        any |= kind;
    }
    (bits, any)
}

/// Swaps rows and bits: bit `a` of row `b` becomes bit `b` of row `a`.
#[inline]
fn transpose(rows: &mut [u16; 16]) {
    for (width, mask) in [(8, 0x00FF), (4, 0x0F0F), (2, 0x3333), (1, 0x5555)] {
        for low in (0..16).filter(|row| row & width == 0) {
            // The upper bits of the lower row and the lower bits of the upper one change places.
            let swap = ((rows[low] >> width) ^ rows[low + width]) & mask;
            rows[low] ^= swap << width;
            rows[low + width] ^= swap;
        }
    }
}
