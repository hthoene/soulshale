//! The tick of the entity kinds without a tick loop of their own.

use soulshale_data::entity::{EntityTypeId, ids};
use soulshale_world::entity::EntityId;

/// `tickNonPassenger` of the non-player entity kinds that tick: the one dispatch the world tick
/// and the scenario world share.
pub fn tick_entity(level: &mut crate::state::Level, id: EntityId, kind: EntityTypeId) {
    if kind == ids::FALLING_BLOCK {
        crate::block::falling::tick_entity(level, id);
    } else if kind == ids::TNT {
        crate::block::tnt::tick_entity(level, id);
    } else if kind == ids::EXPERIENCE_ORB {
        crate::experience_orb::tick_entity(level, id);
    }
}
