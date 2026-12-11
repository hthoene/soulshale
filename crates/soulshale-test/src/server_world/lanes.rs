//! Scenario worlds in parallel execution: their entity walks run in lane rounds.

use soulshale_server::WorldId;

use super::ServerWorld;
use crate::scenario::WorldSpec;
use crate::world::{Execution, ScenarioWorld};

/// Lane runners besides the world thread of [`ServerWorld::with_lanes`].
const LANE_HELPERS: usize = 3;

impl ServerWorld {
    /// [`crate::world::WorldFactory`] of scenarios across dimensions: in parallel execution
    /// the entity walk of every world runs in lane rounds whenever anything can tick apart (on
    /// 4 threads), and an escape fails.
    pub fn factory(spec: &WorldSpec, execution: Execution) -> Box<dyn ScenarioWorld> {
        let world = match execution {
            Execution::Serial => Self::new(spec),
            Execution::Parallel => Self::with_lanes(spec),
        };
        Box::new(world.unwrap_or_else(|e| panic!("{e}")))
    }

    /// The lane rounds of the selected world's entity walk and their escapes.
    pub fn lane_rounds(&mut self) -> (u64, u64) {
        self.server.world(self.selected).entity_lanes()
    }

    /// [`ServerWorld::new`] with lane rounds of the entity walk whenever anything can tick
    /// apart; [`crate::world::ScenarioWorld::step`] then fails on an escape.
    pub fn with_lanes(spec: &WorldSpec) -> Result<Self, String> {
        let scheduler = crate::lane_identity::GangThreads {
            helpers: LANE_HELPERS,
            shake: false,
        };
        let mut world = Self::with_scheduler(spec, Box::new(scheduler))?;
        for id in world.worlds() {
            world.server.world(id).set_entity_lane_min_units(1);
        }
        world.lanes = true;
        Ok(world)
    }

    /// Fails if a lane round of any world reached beyond its lanes.
    pub(super) fn assert_no_escapes(&mut self) {
        for id in self.worlds() {
            let (_, escapes) = self.server.world(id).entity_lanes();
            assert!(escapes == 0, "{escapes} lane escapes in {id:?}");
        }
    }

    fn worlds(&self) -> Vec<WorldId> {
        self.server.global().dimensions.worlds().collect()
    }
}
