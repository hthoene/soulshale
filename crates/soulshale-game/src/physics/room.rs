//! Whether blocks leave room for a box (`noCollision`).

use soulshale_base::Aabb;

use super::{Blocks, EPSILON, SnowCollision, block_boxes, block_boxes_each, block_boxes_for};

/// `noCollision(entity, box)` against blocks only, in the empty collision context.
pub fn no_collision(blocks: &dyn Blocks, aabb: &Aabb, scratch: &mut Vec<Aabb>) -> bool {
    scratch.clear();
    block_boxes(blocks, aabb, scratch);
    no_box_overlaps(aabb, scratch)
}

/// [`no_collision`] in the collision context of an entity with its feet at `bottom`
/// (`CollisionContext.of(entity)`, [`super::context_shape`]): scaffolding the entity is not above
/// does not collide.
pub fn no_collision_in_context(
    blocks: &dyn Blocks,
    aabb: &Aabb,
    bottom: f64,
    snow: SnowCollision,
    scratch: &mut Vec<Aabb>,
) -> bool {
    scratch.clear();
    block_boxes_for(blocks, aabb, scratch, None, snow, Some(bottom));
    no_box_overlaps(aabb, scratch)
}

/// [`no_collision_in_context`] for an entity with the sneak key down (`isDescending`).
pub fn no_collision_descending(
    blocks: &dyn Blocks,
    aabb: &Aabb,
    bottom: f64,
    snow: SnowCollision,
    scratch: &mut Vec<Aabb>,
) -> bool {
    scratch.clear();
    block_boxes_each(blocks, aabb, None, snow, Some(bottom), true, |_, b, _| {
        scratch.push(b);
    });
    no_box_overlaps(aabb, scratch)
}

fn no_box_overlaps(aabb: &Aabb, scratch: &[Aabb]) -> bool {
    // `BlockCollisions` tests a full block (`Shapes.block()`) with the exact `AABB.intersects`
    // and any other shape with `joinIsNotEmpty`, which ignores less than its epsilon.
    let full = |min: f64, max: f64| max - min == 1.0 && min.floor() == min;
    !scratch.iter().any(|b| {
        let inside = b.max_x - EPSILON > aabb.min_x
            && b.min_x + EPSILON < aabb.max_x
            && b.max_y - EPSILON > aabb.min_y
            && b.min_y + EPSILON < aabb.max_y
            && b.max_z - EPSILON > aabb.min_z
            && b.min_z + EPSILON < aabb.max_z;
        inside
            || (b.intersects(aabb)
                && full(b.min_x, b.max_x)
                && full(b.min_y, b.max_y)
                && full(b.min_z, b.max_z))
    })
}
