//! The natural spawn counter of the live chunks (`DistanceManager`'s
//! `naturalSpawnChunkCounter`): which chunks are close enough to a player for spawning.

use soulshale_base::ChunkPos;

use super::{Chunks, SPAWN_COUNTER_SOURCE};

/// The highest level in the counter: 8 chunks from a player's chunk.
const SPAWN_COUNTER_LAST: u8 = SPAWN_COUNTER_SOURCE + 8;

impl Chunks {
    /// `DistanceManager.addPlayer` for the natural spawn counter: a player's chunk (its
    /// `lastSectionPos`) counts. The levels update when the counter is read.
    pub fn add_spawn_player(&mut self, pos: ChunkPos) {
        self.spawn_counter.add_ticket(pos, SPAWN_COUNTER_SOURCE);
    }

    /// `DistanceManager.removePlayer` for the natural spawn counter.
    pub fn remove_spawn_player(&mut self, pos: ChunkPos) {
        self.spawn_counter.remove_ticket(pos, SPAWN_COUNTER_SOURCE);
    }

    /// `DistanceManager.hasPlayersNearby`: `Some(true)` within 5 chunks of a counted player's
    /// chunk (`NaturalSpawner.INSCRIBED_SQUARE_SPAWN_DISTANCE_CHUNK`), `Some(false)` beyond 8,
    /// `None` (`TriState.DEFAULT`) between.
    pub fn has_players_nearby(&mut self, pos: ChunkPos) -> Option<bool> {
        self.spawn_counter.run_updates();
        let distance = self
            .spawn_counter
            .level(pos)
            .saturating_sub(SPAWN_COUNTER_SOURCE);
        if distance <= 5 {
            Some(true)
        } else if distance > 8 {
            Some(false)
        } else {
            None
        }
    }

    /// `DistanceManager.getNaturalSpawnChunkCount`: the chunks within 8 of a counted player's
    /// chunk.
    pub fn spawn_chunk_count(&mut self) -> usize {
        self.spawn_counter.run_updates();
        self.spawn_counter.iter().count()
    }

    /// `DistanceManager.getSpawnCandidateChunks`: the chunks within 8 of a player's chunk, in
    /// the order of Vanilla's map (`Util.shuffle` of the spawning chunks starts from it).
    pub fn spawn_candidates(&mut self, out: &mut Vec<ChunkPos>) {
        self.spawn_counter.run_updates();
        out.extend(self.spawn_counter.iter().map(|(pos, _)| pos));
    }

    /// Whether there are [`Self::spawn_candidates`]; brings the counter up to date for
    /// [`Self::is_spawn_candidate`] and [`Self::spawn_candidate_reach`].
    pub fn has_spawn_candidates(&mut self) -> bool {
        self.spawn_counter.run_updates();
        self.spawn_counter.iter().next().is_some()
    }

    /// Whether `pos` is one of [`Self::spawn_candidates`].
    pub fn is_spawn_candidate(&self, pos: ChunkPos) -> bool {
        self.spawn_counter.level(pos) <= SPAWN_COUNTER_LAST
    }

    /// Chunks around `pos` that are candidates for certain, from its level alone (levels rise by
    /// at most one per chunk); negative for none.
    pub fn spawn_candidate_reach(&self, pos: ChunkPos) -> i32 {
        i32::from(SPAWN_COUNTER_LAST) - i32::from(self.spawn_counter.level(pos))
    }
}
