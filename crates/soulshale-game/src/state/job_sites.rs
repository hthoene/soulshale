//! Which mobs may hold which job site: `PoiCompetitorScan` of every villager asks each tick
//! whether another one nearby has the same.

use soulshale_base::BlockPos;
use soulshale_base::hash::FxHashMap;
use soulshale_world::entity::EntityId;

/// The mobs that were given a job site memory, by its position. Losing the memory or leaving
/// the world is not told here: a listed mob may hold the site, one that is not listed does not.
#[derive(Debug, Default)]
pub struct JobSites {
    by_pos: FxHashMap<BlockPos, Vec<EntityId>>,
    /// Drop the outdated ones when this many positions are listed.
    clean_at: usize,
}

impl JobSites {
    /// `id` holds the job site at `pos` from now on. `holds` tells whether a listed mob still
    /// does.
    pub fn add(&mut self, pos: BlockPos, id: EntityId, holds: impl Fn(EntityId, BlockPos) -> bool) {
        if self.by_pos.len() >= self.clean_at.max(64) {
            self.by_pos.retain(|&pos, ids| {
                ids.retain(|&id| holds(id, pos));
                !ids.is_empty()
            });
            self.clean_at = self.by_pos.len() * 2;
        }
        let ids = self.by_pos.entry(pos).or_default();
        ids.retain(|&other| other != id && holds(other, pos));
        ids.push(id);
    }

    /// The mobs that may hold the job site at `pos`.
    #[must_use]
    pub fn at(&self, pos: BlockPos) -> &[EntityId] {
        self.by_pos.get(&pos).map_or(&[], Vec::as_slice)
    }
}
