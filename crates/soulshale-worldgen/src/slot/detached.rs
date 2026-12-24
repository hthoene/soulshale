//! [`VanillaChunkGenerator`] apart from its world ([`ChunkGenerator::detached`]): the same tables
//! or those of another seed, with structure starts and dense blocks of its own. The pieces of a
//! start remember what they did while they were placed, so the world's starts must not be used,
//! and the world's dense blocks are for the chunks players wait for.

use std::sync::{Arc, Mutex, Weak};

use soulshale_chunk::DensePool;
use soulshale_chunk::slots::{Apart, ChunkGenerator, WorldInfo};

use super::{SharedTerrain, TerrainSlot, VanillaChunkGenerator, lock};
use crate::TerrainGenerator;

/// Most chunks of one area whose blocks are dense at once.
pub const DETACHED_DENSE_CHUNKS: usize = 128;

/// Builds the terrain generator of a world for another seed.
type Reseed = Arc<dyn Fn(i64) -> Result<TerrainGenerator, crate::Error> + Send + Sync>;

/// The tables of other seeds of a world, kept while a generator uses them.
pub(super) struct OtherSeeds {
    build: Reseed,
    in_use: Mutex<Vec<(i64, Weak<TerrainSlot>)>>,
}

impl std::fmt::Debug for OtherSeeds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OtherSeeds").finish_non_exhaustive()
    }
}

impl OtherSeeds {
    /// The tables of `seed`: those another generator uses, else new ones that the first step
    /// builds.
    fn terrain(&self, seed: i64, world: &SharedTerrain) -> SharedTerrain {
        let mut in_use = lock(&self.in_use);
        in_use.retain(|(_, slot)| slot.strong_count() > 0);
        let used = in_use.iter().find(|(s, _)| *s == seed);
        if let Some(slot) = used.and_then(|(_, slot)| slot.upgrade()) {
            return SharedTerrain(slot);
        }
        let build = Arc::clone(&self.build);
        let terrain = SharedTerrain::deferred(move || build(seed));
        if let Some(mobs) = world.0.structure_mobs.get() {
            terrain.set_structure_mobs(Arc::clone(mobs));
        }
        in_use.push((seed, Arc::downgrade(&terrain.0)));
        terrain
    }
}

impl VanillaChunkGenerator {
    /// Lets the generator run apart from its world with another seed: `build` makes the terrain
    /// generator of a seed, otherwise as the world's. It must name nothing that belongs to the
    /// world itself (its memo, its place in `/locate`).
    #[must_use]
    pub fn with_other_seeds(
        mut self,
        build: impl Fn(i64) -> Result<TerrainGenerator, crate::Error> + Send + Sync + 'static,
    ) -> Self {
        self.seeds = Some(OtherSeeds {
            build: Arc::new(build),
            in_use: Mutex::default(),
        });
        self
    }

    /// [`ChunkGenerator::detached`].
    pub(super) fn apart(&self, apart: &Apart<'_>) -> Result<Arc<dyn ChunkGenerator>, &'static str> {
        let seed = apart.seed.filter(|&seed| seed != self.world.seed);
        let (terrain, world) = match seed {
            None => (self.terrain.clone(), self.world.clone()),
            Some(seed) => {
                let seeds = self
                    .seeds
                    .as_ref()
                    .ok_or("this world's generator takes no other seed")?;
                let world = WorldInfo {
                    seed,
                    ..self.world.clone()
                };
                (seeds.terrain(seed, &self.terrain), world)
            }
        };
        let mut generator = Self::new(terrain, world);
        generator.structures = self.structures && apart.structures;
        generator.dense = Some(DensePool::new(DETACHED_DENSE_CHUNKS));
        Ok(Arc::new(generator))
    }
}
