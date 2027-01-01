//! What the ticks of entities at rest share ([`crate::item_entity::tick_resting`],
//! [`crate::experience_orb::tick_resting`], [`crate::mob::tick_resting_arrow`]): once a whole tick
//! came to nothing, the next ones are known until a block near the entity changes
//! ([`soulshale_world::chunks::Chunks::unchanged_since`]) or something changes the entity.

use soulshale_base::math::floor;
use soulshale_base::{Aabb, BlockPos, Vec3};

use crate::state::Level;
use crate::state::motion::Rest;

/// Whether two vectors are the same bit by bit (Java tells `-0.0` and `0.0` apart when sent).
pub(crate) fn same(a: Vec3, b: Vec3) -> bool {
    a.x.to_bits() == b.x.to_bits()
        && a.y.to_bits() == b.y.to_bits()
        && a.z.to_bits() == b.z.to_bits()
}

/// The blocks a tick of an entity resting with the box `body` reads, with a ring around them.
fn reach(body: Aabb) -> (BlockPos, BlockPos) {
    (
        BlockPos::new(
            floor(body.min_x) - 1,
            floor(body.min_y) - 2,
            floor(body.min_z) - 1,
        ),
        BlockPos::new(
            floor(body.max_x) + 1,
            floor(body.max_y) + 1,
            floor(body.max_z) + 1,
        ),
    )
}

/// Whether the world border is near enough to `pos` to be in the way.
pub(crate) fn near_border(level: &Level, pos: Vec3) -> bool {
    let near = 0.5;
    level
        .border
        .is_inside_close_to_border(pos.x, pos.z, near, near)
}

/// Whether a portal block touches `body`.
fn in_portal(level: &Level, body: Aabb) -> bool {
    use crate::survival::blocks::{InsidePortals, inside_portals, portal_may_be_in};
    portal_may_be_in(&level.chunks.view(), body)
        && inside_portals(&level.view(), body) != InsidePortals::default()
}

/// Whether nothing changed the blocks and the border around `body` at `pos` since `mark`
/// ([`mark`]).
#[inline]
pub(crate) fn holds(level: &Level, mark: u64, pos: Vec3, body: Aabb) -> bool {
    let (min, max) = reach(body);
    !near_border(level, pos) && level.chunks.unchanged_since(mark, min, max)
}

/// What the block reads of a skipped tick do to the tickets of the entity's chunk (the only one:
/// [`mark`]).
#[inline]
pub(crate) fn note_reads(level: &Level, pos: Vec3) {
    let at = BlockPos::containing(pos.x, pos.y, pos.z);
    level.chunks.note_box_reads(at, at, false);
}

/// The mark of an entity that rests at `pos` with the box `body` from now on; 0 where more than
/// block changes decide its ticks.
pub(crate) fn mark(level: &Level, pos: Vec3, body: Aabb) -> u64 {
    // Every block read that keeps a chunk's ticket stays in the entity's own chunk.
    let body = body.inflate(0.01, 0.01, 0.01);
    let one_chunk = floor(body.min_x) >> 4 == floor(body.max_x) >> 4
        && floor(body.min_z) >> 4 == floor(body.max_z) >> 4;
    // A moving piston's shape changes without a block change.
    if one_chunk
        && !level.block_entities.has_moving_pistons()
        && !near_border(level, pos)
        && !in_portal(level, body)
    {
        level.chunks.change_mark()
    } else {
        0
    }
}

impl Rest {
    /// Whether an entity with the box `body` still rests at `pos`.
    #[inline]
    pub(crate) fn holds(&self, level: &Level, pos: Vec3, body: Aabb) -> bool {
        self.mark != 0 && same(self.at, pos) && holds(level, self.mark, pos, body)
    }

    /// The rest of an entity at `pos` from now on ([`mark`]).
    pub(crate) fn begin(level: &Level, pos: Vec3, body: Aabb) -> Rest {
        Rest {
            at: pos,
            mark: mark(level, pos, body),
        }
    }
}
