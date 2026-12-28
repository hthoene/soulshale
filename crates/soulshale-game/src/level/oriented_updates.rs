//! The neighbour updates of levels with the `redstone_experiments` experiment: Vanilla gives
//! them an [`Orientation`], partly drawn from the level random, that redstone wire orders its own
//! updates by. Other levels draw and carry none: their updates stay those of
//! [`super::neighbors`].

use std::sync::Arc;

use soulshale_base::random::RandomSource;
use soulshale_base::{BlockPos, Direction};
use soulshale_data::block::{BlockId, BlockState};

use super::Level;
use super::neighbors::{UPDATE_ORDER, Update, after};
use crate::block::hook_events;
use crate::state::level::orientation::Orientation;

impl Level {
    /// Turns the `redstone_experiments` experiment on (before the level's first tick). Redstone
    /// wire another implementation or a plugin replaced keeps that behaviour.
    pub fn set_redstone_experiments(&mut self) {
        self.updater.oriented = true;
        if self.behaviours.vanilla_wire() {
            let mut behaviours = crate::block::Behaviours {
                blocks: self.behaviours.blocks.clone(),
                vanilla_wire: true,
            };
            crate::block::redstone::experimental::install(&mut behaviours);
            self.behaviours = Arc::new(behaviours);
        }
    }

    /// `ExperimentalRedstoneUtils.initialOrientation(level, front, up)`: `None` without the
    /// experiment.
    #[inline]
    pub(crate) fn initial_orientation(
        &mut self,
        front: Option<Direction>,
        up: Option<Direction>,
    ) -> Option<Orientation> {
        if !self.updater.oriented {
            return None;
        }
        Some(self.draw_orientation(front, up))
    }

    #[cold]
    #[inline(never)]
    fn draw_orientation(&mut self, front: Option<Direction>, up: Option<Direction>) -> Orientation {
        let mut orientation = self.random_orientation().with_left_bias();
        if let Some(up) = up {
            orientation = orientation.with_up(up);
        }
        if let Some(front) = front {
            orientation = orientation.with_front(front);
        }
        orientation
    }

    /// `Orientation.random(level.getRandom())`.
    pub(crate) fn random_orientation(&mut self) -> Orientation {
        Orientation::from_index(self.random.next_int_bounded(Orientation::COUNT))
    }

    /// The orientation of the neighbour update whose `neighborChanged` runs.
    pub(crate) fn update_orientation(&self) -> Option<Orientation> {
        self.updater.orientation
    }

    /// `updateNeighborsAtExceptFromFacing(pos, block, skip, orientation)`; `None` is a level
    /// without the experiment.
    #[inline]
    pub(crate) fn update_neighbors_oriented(
        &mut self,
        pos: BlockPos,
        source: BlockId,
        skip: Option<Direction>,
        orientation: Option<Orientation>,
    ) {
        match orientation {
            None => self.add_and_run(Update::multi(pos, source, skip)),
            Some(orientation) => self.queue_and_run(Update::OrientedMulti {
                source_pos: pos,
                source,
                skip,
                index: usize::from(Some(UPDATE_ORDER[0]) == skip),
                orientation,
            }),
        }
    }

    /// `neighborChanged(pos, block, orientation)`.
    #[inline]
    pub(crate) fn neighbor_changed_oriented(
        &mut self,
        pos: BlockPos,
        source: BlockId,
        orientation: Option<Orientation>,
    ) {
        match orientation {
            None => self.neighbor_changed(pos, source),
            Some(orientation) => self.queue_and_run(Update::Oriented {
                state: None,
                pos,
                source,
                orientation,
            }),
        }
    }

    /// `neighborChanged(state, pos, block, orientation, false)`.
    pub(crate) fn neighbor_changed_state_oriented(
        &mut self,
        state: BlockState,
        pos: BlockPos,
        source: BlockId,
        orientation: Orientation,
    ) {
        self.queue_and_run(Update::Oriented {
            state: Some(state),
            pos,
            source,
            orientation,
        });
    }

    /// `runNext` of the update with an orientation on top of the stack; whether it has more
    /// steps.
    #[cold]
    #[inline(never)]
    pub(super) fn run_oriented_step(&mut self) -> bool {
        let (state, pos, source, from, orientation, more) = match self.updater.stack.last_mut() {
            Some(&mut Update::Oriented {
                state,
                pos,
                source,
                orientation,
            }) => (state, pos, source, pos, orientation, false),
            Some(&mut Update::OrientedMulti {
                source_pos,
                source,
                skip,
                ref mut index,
                orientation,
            }) => {
                let direction = UPDATE_ORDER[*index];
                *index = after(*index, skip);
                let pos = source_pos.relative(direction);
                let ahead = orientation.with_front(direction);
                let more = *index < UPDATE_ORDER.len();
                (None, pos, source, source_pos, ahead, more)
            }
            _ => return false,
        };
        if !more {
            self.updater.stack.pop();
        }
        // `NeighborUpdater.executeUpdate`.
        let state = state.unwrap_or_else(|| self.block_loading(pos));
        if hook_events::physics(self, pos, state, source, from) {
            self.updater.orientation = Some(orientation);
            self.handle_neighbor_changed(state, pos, source, false);
            self.updater.orientation = None;
        }
        more
    }
}
