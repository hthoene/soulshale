//! When the animals of freshly generated chunks spawn: in the spawning phase of the tick once
//! their chunk is live, or before the chunk's load event when plugins see the chunk first.

use std::sync::Arc;

use soulshale_base::ChunkPos;
use soulshale_base::hash::FxHashSet;

use super::{SpawnTable, region_random_factory, spawn_for_chunk_generation};
use crate::rules::Rule;
use crate::state::Level;
use crate::state::level::generation::GenerationSpawns;

impl GenerationSpawns {
    /// The spawns of a world of `seed`. `legacy_random`: its noise settings'
    /// `legacy_random_source`.
    pub fn new(table: Arc<SpawnTable>, seed: i64, legacy_random: bool) -> Self {
        GenerationSpawns {
            table,
            seed,
            region_random: region_random_factory(seed, legacy_random),
            waiting: Vec::new(),
            due: FxHashSet::default(),
        }
    }
}

/// Takes over the chunks generated since the last call.
fn collect(level: &mut Level) {
    let Some(spawns) = &mut level.generation_spawns else {
        return;
    };
    let mut generated = Vec::new();
    level.chunks.take_generated(&mut generated);
    spawns.due.extend(&generated);
    spawns.waiting.extend(generated.into_iter().map(|c| (c, 0)));
}

/// The animals of the chunks generated since the last tick, once they are live.
pub fn spawn_generation_animals(level: &mut Level) {
    collect(level);
    let Some(spawns) = &mut level.generation_spawns else {
        return;
    };
    for (chunk, waited) in std::mem::take(&mut spawns.waiting) {
        if level.chunks.is_loaded_full(chunk) {
            spawn_due(level, chunk);
            continue;
        }
        let Some(spawns) = &mut level.generation_spawns else {
            return;
        };
        // Generated chunks become live within a few ticks unless they unload.
        if waited < 200 {
            spawns.waiting.push((chunk, waited + 1));
        } else {
            spawns.due.remove(&chunk);
        }
    }
}

/// The animals of the live `chunk` now, if they are still due.
pub fn spawn_generation_animals_of(level: &mut Level, chunk: ChunkPos) {
    collect(level);
    spawn_due(level, chunk);
}

fn spawn_due(level: &mut Level, chunk: ChunkPos) {
    let Some(spawns) = &mut level.generation_spawns else {
        return;
    };
    if !spawns.due.remove(&chunk) || !level.values.rules.bool(Rule::SPAWN_MOBS) {
        return;
    }
    let (table, seed, region) = (Arc::clone(&spawns.table), spawns.seed, spawns.region_random);
    let env = level.spawner_env.env;
    let difficulty = level.values.difficulty();
    spawn_for_chunk_generation(level, &table, &env, chunk, (seed, &region), difficulty);
}
