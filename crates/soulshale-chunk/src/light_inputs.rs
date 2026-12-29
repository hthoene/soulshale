//! What the light engine reads from the blocks of a chunk, kept with the chunk while it and the
//! chunks around it are lit: every light step of those chunks needs it, and finding it visits
//! every block.
//!
//! - The lowest sky light source of each column (`ChunkSkyLightSources`), a count of cells above
//!   the bottom of the world: the cells at and above it are sky light sources. It follows from
//!   the column's blocks alone, and only from those at and above the cell below it: a block
//!   changed lower down keeps it (`ChunkSkyLightSources.update`), a change at or above that cell
//!   makes the column unknown until it is found again.
//! - Per section, the cells light can enter, those that emit it and those with an occlusion
//!   shape ([`SectionInputs`]); a block changed in the section forgets them.
//!
//! Every block write of the chunk goes through [`LightInputs::changed`] (or forgets them all), so
//! what is known always matches the blocks.

use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, OnceLock};

/// Columns of a chunk.
const COLUMNS: usize = 256;

/// A column whose lowest source is not known.
pub const UNKNOWN: u16 = u16::MAX;

/// What light needs to know of the blocks of a section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SectionInputs {
    /// Light can enter every cell; none emits light or has an occlusion shape.
    Open,
    /// Light can enter no cell; none emits light or has an occlusion shape.
    Closed,
    /// Cell by cell.
    Cells(Arc<CellInputs>),
}

/// The cells of a section with blocks that differ for light. A cell is `y << 8 | z << 4 | x`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CellInputs {
    /// Per row (`y << 4 | z`) the cells light can enter, bit `x`.
    pub passes: [u16; 256],
    /// The cells that emit light, with their level.
    pub emitters: Box<[(u16, u8)]>,
    /// The cells whose blocks have an occlusion shape, with the light engine's number of it.
    pub shaped: Box<[(u16, u16)]>,
}

/// The inputs of a chunk ([`LightInputs`]), each known or not yet.
#[derive(Debug)]
pub struct KeptInputs {
    /// The lowest sky light sources of the columns (`x + z * 16`), or [`UNKNOWN`].
    pub sources: [AtomicU16; COLUMNS],
    /// The sections from the bottom.
    pub sections: Box<[OnceLock<SectionInputs>]>,
}

impl KeptInputs {
    fn new(sections: usize) -> Self {
        KeptInputs {
            sources: std::array::from_fn(|_| AtomicU16::new(UNKNOWN)),
            sections: std::iter::repeat_with(OnceLock::new)
                .take(sections)
                .collect(),
        }
    }
}

impl Clone for KeptInputs {
    fn clone(&self) -> Self {
        KeptInputs {
            sources: self
                .sources
                .each_ref()
                .map(|value| AtomicU16::new(value.load(Ordering::Relaxed))),
            sections: self.sections.clone(),
        }
    }
}

/// The light inputs of a chunk: none until the light engine first asks for them. Copies of the
/// chunk share them until one of them writes a block: what a light step finds on its copy, or
/// on the chunk it shares with other threads, the next one need not find again.
#[derive(Clone, Default)]
pub struct LightInputs(OnceLock<Arc<KeptInputs>>);

impl LightInputs {
    /// The inputs, if the chunk keeps them.
    #[inline]
    pub fn get(&self) -> Option<&KeptInputs> {
        self.0.get().map(|kept| &**kept)
    }

    /// The inputs, nothing known when first asked for; `sections` is the chunk's number of them.
    pub fn get_or_init(&self, sections: usize) -> &KeptInputs {
        self.0.get_or_init(|| Arc::new(KeptInputs::new(sections)))
    }

    /// A block of column `column` changed at `cell` cells above the bottom of the world.
    #[inline]
    pub fn changed(&mut self, column: usize, cell: usize) {
        if let Some(kept) = self.0.get_mut() {
            block_changed(kept, column, cell);
        }
    }

    /// Forgets all inputs (blocks written without telling which, or memory given back).
    #[inline]
    pub fn forget(&mut self) {
        self.0 = OnceLock::new();
    }

    /// Heap bytes of the inputs.
    pub fn heap_bytes(&self) -> usize {
        let cells = |section: &OnceLock<SectionInputs>| match section.get() {
            Some(SectionInputs::Cells(cells)) => {
                size_of::<CellInputs>()
                    + size_of_val(&*cells.emitters)
                    + size_of_val(&*cells.shaped)
            }
            _ => 0,
        };
        self.get().map_or(0, |kept| {
            size_of::<KeptInputs>()
                + size_of_val(&*kept.sections)
                + kept.sections.iter().map(cells).sum::<usize>()
        })
    }
}

/// [`LightInputs::changed`] of a chunk that keeps them.
fn block_changed(kept: &mut Arc<KeptInputs>, column: usize, cell: usize) {
    let kept = Arc::make_mut(kept);
    if let Some(value) = kept.sources.get_mut(column) {
        let value = value.get_mut();
        if cell + 1 >= usize::from(*value) {
            *value = UNKNOWN;
        }
    }
    if let Some(section) = kept.sections.get_mut(cell / 16) {
        section.take();
    }
}

impl std::fmt::Debug for LightInputs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("LightInputs")
            .field(&self.get().is_some())
            .finish()
    }
}
