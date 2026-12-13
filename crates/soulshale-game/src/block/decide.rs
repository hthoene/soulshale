//! Random ticks decided ahead (tile region mode, `balanced`/`performance` profiles only): a tile
//! job decides a random tick against the world as it is when the phase starts and returns its
//! block writes as data; the serial commit applies them, each guarded by a re-check
//! (`Level::tick_chunks_tiled`).
//!
//! The decision uses the same predicates as the serial behaviour (`spread`, `weather`) and draws
//! from the tile's own random stream. Only behaviours that write blocks are decided ahead;
//! everything that drops items, spawns entities, emits game events or draws again when it
//! applies stays serial ([`Decision::Serial`]): the commit runs the behaviour as before. A
//! block whose behaviour a plugin replaced is always serial.

use soulshale_base::BlockPos;
use soulshale_base::random::RandomSource;
use soulshale_data::block::BlockState;
use soulshale_data::block::ids;

use super::{spread, weather};
use crate::hooks::EventKind;
use crate::level::Level;

/// What a random tick decided ahead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    /// It does nothing on the world as it is at the start of the phase.
    Nothing,
    /// It may do more than block writes: the commit runs the behaviour.
    Serial,
    /// It writes the blocks it appended to the write list, in that order.
    Writes,
}

/// One block write of a random tick decided ahead: `target` becomes `to` (through the plugin
/// event `kind`) if it is still `seen` and the block above it still `above`, the two blocks
/// the decision read about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DecidedWrite {
    /// The block written.
    pub target: BlockPos,
    /// What the decision saw there.
    pub seen: BlockState,
    /// What the decision saw above it.
    pub above: BlockState,
    /// The new block.
    pub to: BlockState,
    /// The plugin event of the change.
    pub kind: EventKind,
}

/// Decides the random tick of the block `state` at `pos` against `level` (read only), drawing
/// from `random`; its writes go to `writes`.
pub(crate) fn random_tick(
    level: &Level,
    state: BlockState,
    pos: BlockPos,
    random: &mut impl RandomSource,
    writes: &mut Vec<DecidedWrite>,
) -> Decision {
    let block = state.block();
    // A randomly ticking fluid (lava) runs its own tick after the block's.
    if !state.random_ticks()
        || state.fluid_state().info().random_ticks
        || !level.behaviours().is_vanilla(block)
    {
        return Decision::Serial;
    }
    if block == ids::GRASS_BLOCK || block == ids::MYCELIUM {
        spread::spreading_snowy_dirt_decide(level, state, pos, random, writes)
    } else if block == ids::CRIMSON_NYLIUM || block == ids::WARPED_NYLIUM {
        spread::nylium_decide(level, state, pos, writes)
    } else if block == ids::ICE || block == ids::FROSTED_ICE || block == ids::BRITTLE_ICE {
        weather::ice_decide(level, state, pos)
    } else if block == ids::SNOW {
        weather::snow_decide(level, pos)
    } else {
        Decision::Serial
    }
}

/// `tickPrecipitation` at the column of `pos` decided ahead: whether it may do anything. It
/// draws only when it fills a cauldron, so the commit runs it as before when it may.
pub(crate) fn precipitation(level: &Level, pos: BlockPos) -> Decision {
    if weather::precipitation_may_act(level, pos) {
        Decision::Serial
    } else {
        Decision::Nothing
    }
}
