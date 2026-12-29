//! What placing the pieces of a structure start changed (a spawner or chest placed once, the
//! height a temple settled at), in the tags of the chunk that stores the start.
//!
//! The start's chunk is mostly not among those a features step writes, so the step names the
//! starts it changed ([`note_changed_start`](soulshale_chunk::slots::note_changed_start)) and the
//! world stores them. A start made again from the seed takes the state from there.

use std::sync::Arc;

use soulshale_chunk::slots::ProtoChunk;
use soulshale_nbt::{Compound, Tag};

use super::{encoded, extra};
use crate::TerrainGenerator;
use crate::structure::start::{ChunkStarts, StructureStart};

/// The compound `name` in `tags`.
fn compound<'a>(tags: &'a mut Compound, name: &str) -> Option<&'a mut Compound> {
    match tags.get_mut(name)? {
        Tag::Compound(tag) => Some(tag),
        _ => None,
    }
}

/// The `starts` in the stored tags of a chunk.
fn starts(tags: &mut Compound) -> Option<&mut Compound> {
    compound(compound(tags, "structures")?, "starts")
}

/// The stored tags of `chunk` with the pieces of `start` as they are now; `None` if they are
/// stored like that, or the start is not.
pub(crate) fn updated(
    chunk: &ProtoChunk,
    structure: &str,
    start: &StructureStart,
) -> Option<Arc<[u8]>> {
    let mut tags = extra(chunk);
    let saved = compound(starts(&mut tags)?, structure)?;
    if start.update_saved(saved) {
        encoded(&tags)
    } else {
        None
    }
}

/// The starts of a chunk from storage, by its `tags`: `make` makes them again from the seed, and
/// they get back what placing their pieces changed.
pub(super) fn restored(
    mut tags: Compound,
    make: impl FnOnce() -> (ChunkStarts, Arc<TerrainGenerator>),
) -> ChunkStarts {
    let Some(saved) = starts(&mut tags).filter(|saved| !saved.is_empty()) else {
        return ChunkStarts::new();
    };
    let (made, generator) = make();
    for (structure, start) in &made {
        let name = generator.structures().structure(*structure).name.as_str();
        if let Some(saved) = compound(saved, name) {
            start.restore(saved);
        }
    }
    made
}
