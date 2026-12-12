//! Lane rounds of the [`PoiManager`]: the POI of a lane's chunks go with them into the lane
//! (`docs/architecture/entity-lanes.md`), so that the lane's villagers, bees and other POI users
//! take, release and search them with the same code as the world's.
//!
//! Every field has one rule, spelled out by the exhaustive destructuring in
//! [`PoiManager::begin_lanes`] and [`PoiManager::end_lanes`]:
//!
//! - *split by territory*: the sections, the loaded chunks and the village centers of the
//!   lane's cells move into the lane and back;
//! - *collected and united*: the dirty chunks (a set, written back sorted);
//! - *copied*: `live`, and the removed lodestones, of which the lane's cells' come back;
//! - *the main lane's only*: loading, saving and unloading chunks.
//!
//! A runner that reads a chunk with POI it does not hold (a lane beyond its cells, the main
//! lane in a lane's) escaped: the planner's POI reach missed it. A chunk without POI reads the
//! same everywhere, since no POI appears during the walk.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use soulshale_base::ChunkPos;
use soulshale_base::hash::{FxHashMap, FxHashSet};
use soulshale_world::entity::CELL_SHIFT;

use super::PoiManager;

/// What a runner's POI keep aside in a round.
#[derive(Debug)]
pub(crate) struct PoiRound {
    /// A lane's own cells; the main lane's: the cells lent to lanes.
    cells: FxHashSet<(i32, i32)>,
    lane: bool,
    /// The chunks with POI at the start of the round.
    with_poi: Arc<FxHashSet<ChunkPos>>,
    escapes: AtomicU32,
}

impl Clone for PoiRound {
    fn clone(&self) -> Self {
        PoiRound {
            cells: self.cells.clone(),
            lane: self.lane,
            with_poi: Arc::clone(&self.with_poi),
            escapes: AtomicU32::new(self.escapes.load(Ordering::Relaxed)),
        }
    }
}

/// The entity cell of a chunk.
fn cell(chunk: ChunkPos) -> (i32, i32) {
    (chunk.x >> CELL_SHIFT, chunk.z >> CELL_SHIFT)
}

impl PoiRound {
    /// Counts an escape if the runner may not read `chunk`.
    #[inline]
    fn touch(&self, chunk: ChunkPos) {
        if self.with_poi.contains(&chunk) && self.cells.contains(&cell(chunk)) != self.lane {
            self.escape("a POI lookup beyond the runner's chunks");
        }
    }

    #[cold]
    fn escape(&self, what: &str) {
        soulshale_base::order::escape(what);
        self.escapes.fetch_add(1, Ordering::Relaxed);
    }
}

impl PoiManager {
    /// Counts an escape if this runner of a round may not read the POI of `chunk`.
    #[inline]
    pub(super) fn touch(&self, chunk: ChunkPos) {
        if let Some(round) = &self.round {
            round.touch(chunk);
        }
    }

    /// Counts an escape if this is a lane's: `what` only the main lane does.
    #[inline]
    pub(super) fn main_only(&self, what: &str) {
        if let Some(round) = &self.round
            && round.lane
        {
            round.escape(what);
        }
    }

    /// Starts a lane round: one manager per lane with the POI of its `cells`; this one keeps
    /// the rest as the main lane's.
    pub(crate) fn begin_lanes(&mut self, lanes: &[Vec<(i32, i32)>]) -> Vec<PoiManager> {
        let mut lane_of: FxHashMap<(i32, i32), usize> = FxHashMap::default();
        for (index, cells) in lanes.iter().enumerate() {
            lane_of.extend(cells.iter().map(|&c| (c, index)));
        }
        let with_poi: Arc<FxHashSet<ChunkPos>> = Arc::new(self.chunks_with_poi().collect());
        // Every field, so that a new one needs a decision here.
        let PoiManager {
            live,
            sections,
            chunks,
            dirty: _,
            centers,
            removed_lodestones,
            round,
        } = self;
        let mut out: Vec<PoiManager> = lanes
            .iter()
            .map(|cells| PoiManager {
                live: *live,
                removed_lodestones: removed_lodestones.clone(),
                round: Some(Box::new(PoiRound {
                    cells: cells.iter().copied().collect(),
                    lane: true,
                    with_poi: Arc::clone(&with_poi),
                    escapes: AtomicU32::new(0),
                })),
                ..PoiManager::default()
            })
            .collect();
        let lane = |chunk: ChunkPos| lane_of.get(&cell(chunk)).copied();
        if !sections.is_empty() {
            let moving: Vec<_> = sections
                .keys()
                .filter_map(|&s| lane(s.chunk()).map(|l| (s, l)))
                .collect();
            for (pos, l) in moving {
                if let Some(s) = sections.remove(&pos) {
                    out[l].sections.insert(pos, s);
                }
            }
        }
        let moving: Vec<_> = centers
            .keys()
            .filter_map(|&c| lane(c).map(|l| (c, l)))
            .collect();
        for (chunk, l) in moving {
            if let Some(ys) = centers.remove(&chunk) {
                out[l].centers.insert(chunk, ys);
            }
        }
        let side = 1 << CELL_SHIFT;
        for (l, cells) in lanes.iter().enumerate() {
            for &(cx, cz) in cells {
                for dx in 0..side {
                    for dz in 0..side {
                        let chunk = ChunkPos::new((cx << CELL_SHIFT) + dx, (cz << CELL_SHIFT) + dz);
                        if let Some(extra) = chunks.remove(&chunk) {
                            out[l].chunks.insert(chunk, extra);
                        }
                    }
                }
            }
        }
        *round = Some(Box::new(PoiRound {
            cells: lane_of.into_keys().collect(),
            lane: false,
            with_poi,
            escapes: AtomicU32::new(0),
        }));
        out
    }

    /// Ends the round: the lanes' POI come back. Returns the escapes of all runners.
    pub(crate) fn end_lanes(&mut self, lanes: Vec<PoiManager>) -> u32 {
        let Some(own) = self.round.take() else {
            return 0;
        };
        let mut escapes = own.escapes.into_inner();
        for lane in lanes {
            // Every field, so that a new one needs a decision here.
            let PoiManager {
                live: _,
                sections,
                chunks,
                dirty,
                centers,
                removed_lodestones,
                round,
            } = lane;
            self.sections.extend(sections);
            self.chunks.extend(chunks);
            self.dirty.extend(dirty);
            self.centers.extend(centers);
            let Some(round) = round else {
                continue;
            };
            let PoiRound {
                cells,
                lane: _,
                with_poi: _,
                escapes: lane_escapes,
            } = *round;
            escapes += lane_escapes.into_inner();
            let own = |pos: &soulshale_base::BlockPos| cells.contains(&cell(pos.chunk()));
            self.removed_lodestones.retain(|pos| !own(pos));
            self.removed_lodestones
                .extend(removed_lodestones.into_iter().filter(own));
        }
        escapes
    }
}

#[cfg(test)]
mod tests {
    use soulshale_base::BlockPos;

    use super::*;
    use crate::poi::PoiType;

    /// A manager with a bed at `pos` in a loaded chunk.
    fn with_bed(pos: BlockPos) -> PoiManager {
        let mut poi = PoiManager::new_live();
        poi.load_chunk(pos.chunk(), None, &mut std::iter::empty());
        assert!(poi.add(pos, PoiType::Home));
        poi
    }

    #[test]
    fn a_lane_holds_the_poi_of_its_cells() {
        let bed = BlockPos::new(8, 64, 8);
        let far = BlockPos::new(1000, 64, 8);
        let mut poi = with_bed(bed);
        poi.load_chunk(far.chunk(), None, &mut std::iter::empty());
        assert!(poi.add(far, PoiType::Home));
        let mut lanes = poi.begin_lanes(&[vec![cell(bed.chunk())]]);
        let lane = &mut lanes[0];
        assert!(lane.acquire(bed));
        assert!(
            poi.get_type(bed).is_none(),
            "the main lane still sees the bed"
        );
        assert!(poi.get_type(far).is_some());
        assert_eq!(poi.end_lanes(lanes), 1, "the main lane read the lent bed");
        assert!(
            !poi.record(bed)
                .is_some_and(crate::poi::PoiRecord::has_space)
        );
        assert!(poi.dirty_chunks().contains(&bed.chunk()));
    }

    #[test]
    fn reads_beyond_a_lane_escape() {
        let bed = BlockPos::new(8, 64, 8);
        let mut poi = with_bed(bed);
        let lanes = poi.begin_lanes(&[vec![(20, 20)]]);
        assert!(lanes[0].get_type(bed).is_none());
        // A chunk without POI reads empty anywhere.
        assert!(lanes[0].get_type(BlockPos::new(-500, 64, 8)).is_none());
        assert_eq!(poi.end_lanes(lanes), 1);
        assert!(poi.get_type(bed).is_some());
    }
}
