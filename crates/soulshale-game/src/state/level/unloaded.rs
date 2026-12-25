//! The entities plugins hold that left the level with their chunk ([`crate::level`] keeps them).

use soulshale_base::ChunkPos;
use soulshale_base::hash::FxHashMap;
use soulshale_world::entity::EntityId;

/// A watched entity that left the level with its chunk.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Noted {
    pub chunk: ChunkPos,
    /// Whether a plugin made it: its chunk is held.
    pub held: bool,
    /// The entity, once it is in the level again.
    pub back: Option<EntityId>,
}

/// The watched entities that left the level with their chunk, by UUID, until the chunk leaves
/// memory or, in the level again, they are gone.
#[derive(Debug, Default)]
pub(crate) struct UnloadedWatched {
    pub entities: FxHashMap<u128, Noted>,
}
