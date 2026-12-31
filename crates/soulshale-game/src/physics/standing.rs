//! The usual answer of `findSupportingBlock` from two block reads.

use soulshale_base::math::{floor, frac};
use soulshale_base::{Aabb, BlockPos, Vec3};
use soulshale_data::block::{BlockState, flags, ids};

use super::Blocks;

/// How far `at` must be from the sides of its column: closer, the centre of the next column is
/// as near within rounding.
const SIDE: f64 = 1.0e-3;

/// The block below the middle of an entity at `at` when it alone decides what
/// [`super::supporting_block_in_context`] finds in the thin `area` below the feet: a full cube
/// whose top is at the feet. Its centre is nearer than that of any other column, and blocks
/// further down are further away. Only a shape that reaches out of the block at the feet could
/// tie with it. `None` = search.
pub(super) fn block_below(blocks: &dyn Blocks, area: &Aabb, at: Vec3) -> Option<BlockPos> {
    let inside = |v: f64| (SIDE..=1.0 - SIDE).contains(&frac(v));
    let on_top = frac(at.y) == 0.0
        && area.max_y == at.y
        && area.min_y < at.y
        && area.min_y > at.y - 0.25
        && inside(at.x)
        && inside(at.z)
        && area.min_x < at.x
        && at.x < area.max_x
        && area.min_z < at.z
        && at.z < area.max_z;
    if !on_top {
        return None;
    }
    let feet = BlockPos::new(floor(at.x), floor(at.y), floor(at.z));
    let below = BlockPos::new(feet.x, feet.y - 1, feet.z);
    let state = blocks.state(below);
    (is_cube(state) && !blocks.state(feet).has(flags::LARGE_COLLISION_SHAPE)).then_some(below)
}

/// Whether every entity collides with the block as one full cube.
pub(crate) fn is_cube(state: BlockState) -> bool {
    state.has(flags::COLLISION_FULL_BLOCK)
        && !state.has(flags::LARGE_COLLISION_SHAPE)
        && state.block() != ids::SCAFFOLDING
        && !state.block().info().dynamic_shape
}

/// Whether no entity collides with the block, but for those that stand on lava.
pub(crate) fn never_collides(state: BlockState) -> bool {
    state.collision_shape().is_empty()
        && !state.has(flags::LARGE_COLLISION_SHAPE)
        && !matches!(state.block(), ids::SCAFFOLDING | ids::POWDER_SNOW)
}

/// [`super::collide_with_entities`] of an entity over `ground`, the top of a layer of full
/// cubes ([`is_cube`]) with nothing to collide with above it. `None` for the moves that depend
/// on how many cubes there are (within [`super::EPSILON`]) or start in the ground.
pub(crate) fn move_on_ground(b: &Aabb, delta: Vec3, ground: f64) -> Option<Vec3> {
    let tiny = |v: f64| v != 0.0 && v.abs() < super::EPSILON;
    if b.min_y < ground
        || b.max_x - b.min_x < SIDE
        || b.max_z - b.min_z < SIDE
        || tiny(delta.x)
        || tiny(delta.y)
        || tiny(delta.z)
        || !delta.length_sqr().is_finite()
        || super::far::is_far(delta)
    {
        return None;
    }
    // Above the ground all the way: nothing to collide with.
    if delta.y >= 0.0 || b.min_y + delta.y >= ground {
        return Some(delta);
    }
    let left = delta.y.max(ground - b.min_y);
    // The other axes go free over the ground; a zero loses its sign (`Shapes.collide`).
    let free = |v: f64| if v == 0.0 { 0.0 } else { v };
    (!tiny(left)).then(|| Vec3::new(free(delta.x), left, free(delta.z)))
}
