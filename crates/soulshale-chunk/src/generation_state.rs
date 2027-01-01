//! What a generator keeps of a chunk between its steps.

use std::any::Any;
use std::sync::Arc;

use crate::heightmap::{Heightmap, HeightmapKind};
use crate::slots::{ChunkStatus, ProtoChunk};

/// Generator-private data of a chunk being generated (e.g. Vanilla's world generation
/// heightmaps, block entity data and scheduled ticks), shared between snapshots.
#[derive(Clone)]
pub struct GenerationState {
    /// The generator's own state of the chunk.
    pub state: Arc<dyn Any + Send + Sync>,
    /// Its heap bytes as the generator counts them (`/soulshale memory`).
    pub heap_bytes: usize,
    /// Reads the world generation heightmaps out of [`Self::state`] for a chunk of that many
    /// blocks in height ([`ProtoChunk::wg_heightmaps`]).
    pub wg_heightmaps: fn(&(dyn Any + Send + Sync), u32) -> Option<[Heightmap; 2]>,
}

impl std::fmt::Debug for GenerationState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GenerationState")
    }
}

impl ProtoChunk {
    /// The heights the terrain step left (`WORLD_SURFACE_WG`, `OCEAN_FLOOR_WG`) of a chunk that
    /// others may still decorate. Features read them, so they are stored like in Vanilla: the
    /// blocks of a stored chunk have what was placed in it since. `None` if they are not known (a
    /// record of an older Soulshale).
    pub fn wg_heightmaps(&self) -> Option<[Heightmap; 2]> {
        if !(ChunkStatus::Terrain..ChunkStatus::Full).contains(&self.status) {
            return None;
        }
        if let Some(generation) = &self.generation {
            let sections = u32::try_from(self.chunk.section_count()).ok()?;
            (generation.wg_heightmaps)(&*generation.state, sections * 16)
        } else {
            let maps = self.chunk.heightmaps();
            let map = |kind| maps.get(kind).cloned();
            Some([
                map(HeightmapKind::WorldSurfaceWg)?,
                map(HeightmapKind::OceanFloorWg)?,
            ])
        }
    }
}
