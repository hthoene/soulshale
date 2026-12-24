//! The terrain generator of a world.

use std::sync::Arc;

use soulshale_base::ChunkPos;
use soulshale_base::hash::FxHashSet;
use soulshale_worldgen::random::AnyPositional;

use crate::spawn_data::SpawnTable;

/// What spawns the animals of freshly generated chunks
/// (`NaturalSpawner.spawnMobsForChunkGeneration`), and the chunks whose animals are still due.
#[derive(Clone, Debug)]
pub struct GenerationSpawns {
    pub(crate) table: Arc<SpawnTable>,
    pub(crate) seed: i64,
    /// The factory of `WorldGenRegion.getRandom()`.
    pub(crate) region_random: AnyPositional,
    /// The generated chunks in order, with the ticks they waited to become live.
    pub(crate) waiting: Vec<(ChunkPos, u32)>,
    /// Those of [`Self::waiting`] whose animals did not spawn yet.
    pub(crate) due: FxHashSet<ChunkPos>,
}

/// The terrain generator of a world (`getChunkSource().getGenerator()`).
#[derive(Clone)]
pub struct Generation {
    /// Released while the server is empty; [`Generation::terrain`] builds it again.
    pub shared: soulshale_worldgen::SharedTerrain,
    /// The dimension it generates.
    pub dimension: String,
    /// `WorldOptions.generateStructures`.
    pub structures: bool,
}

impl Generation {
    /// The generator.
    pub fn terrain(&self) -> Arc<soulshale_worldgen::generator::TerrainGenerator> {
        self.shared.get()
    }
}

impl std::fmt::Debug for Generation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Generation")
            .field("structures", &self.structures)
            .finish_non_exhaustive()
    }
}
