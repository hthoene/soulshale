//! Items at rest. An item lying still repeats the same four ticks: gravity adds up for three of
//! them, then the move of the fourth ends on the block below and starts over. What such a tick
//! gives depends only on the blocks around the item, so once a whole move came to nothing, the
//! next ticks are known until a block near it changes
//! ([`soulshale_world::chunks::Chunks::unchanged_since`]) or something changes the item itself.
//! Everything the skipped work would do is kept: the velocity, the ground and collision flags,
//! the impulse of the fourth tick and the chunk read that keeps its ticket.

use soulshale_base::{Aabb, Vec3};

use super::{Burn, ItemData, NEVER_PICK_UP, TickInput, Ticked, body_at};
use crate::resting::{self, same};
use crate::state::Level;

/// The vertical speed an item at rest starts its ticks with, by the ticks since its last move.
const SPEEDS: [f64; 4] = {
    let one = 0.0 - 0.04;
    let two = one - 0.04;
    [0.0, one, two, two - 0.04]
};

/// Ticks since the item's last move ([`SPEEDS`]) at the start of the tick that makes
/// `tickCount` equal `tick_count`: it moves when `(tickCount + id) % 4 == 0`.
fn since_move(tick_count: u32, network_id: i32) -> usize {
    (tick_count.wrapping_add(network_id.cast_unsigned()) as usize).wrapping_sub(1) & 3
}

/// Whether item and input are those of an item in the middle of its rest, at the start of a tick
/// (`since` ticks after its last move).
fn lies_still(data: &ItemData, input: &TickInput, solid: &[Aabb], since: usize) -> bool {
    let still = |m: &crate::state::motion::Movement| {
        m.original.is_none() && same(m.from, input.pos) && same(m.to, input.pos)
    };
    input.on_ground
        && !input.no_gravity
        && input.friction.is_none()
        && solid.is_empty()
        && same(input.velocity, Vec3::new(0.0, SPEEDS[since], 0.0))
        && !data.stack.is_empty()
        && data.tick_count > 0
        && data.fire_ticks == 0
        && !data.in_water
        && !data.fluid_touch.tracked()
        && !data.no_physics
        && data.stuck == Vec3::ZERO
        && data.fall_distance == 0.0
        && data.last_movement.as_ref().is_some_and(still)
        && !input.void.reaches(input.pos.y, input.min_y)
}

/// The tick of an item at rest ([`super::tick`]) if nothing changed since it came to rest;
/// `None` when it must run whole. `solid` as there. The caller has checked that no plugin listens
/// to it.
#[inline]
pub fn tick_resting(
    data: &mut ItemData,
    input: &TickInput,
    solid: &[Aabb],
    level: &Level,
) -> Option<Ticked> {
    if data.rest == 0 {
        return None;
    }
    let next = data.tick_count.wrapping_add(1);
    let since = since_move(next, input.network_id);
    if !lies_still(data, input, solid, since)
        || !resting::holds(level, data.rest, input.pos, body_at(input.pos))
    {
        data.rest = 0;
        return None;
    }
    resting::note_reads(level, input.pos);
    data.tick_count = next;
    if data.pickup_delay > 0 && data.pickup_delay != NEVER_PICK_UP {
        data.pickup_delay -= 1;
    }
    let moves = since == 3;
    Some(Ticked {
        pos: input.pos,
        velocity: Vec3::new(0.0, SPEEDS[(since + 1) & 3], 0.0),
        on_ground: true,
        needs_sync: moves,
        collision: moves.then_some((false, true)),
        moved_block: false,
        discard: false,
    })
}

/// After the whole tick `ticked` of an item (`burn` what the blocks did to it): when it was the
/// move of an item at rest and nothing but blocks decided it, the next ticks are
/// [`tick_resting`].
pub fn note_rest(
    data: &mut ItemData,
    input: &TickInput,
    solid: &[Aabb],
    level: &Level,
    ticked: &Ticked,
    burn: &Burn,
) {
    let came_to_rest = since_move(data.tick_count, input.network_id) == 3
        && !burn.touched
        && burn.is_none()
        && ticked.on_ground
        && ticked.needs_sync
        && !ticked.discard
        && ticked.collision == Some((false, true))
        && same(ticked.pos, input.pos)
        && same(ticked.velocity, Vec3::ZERO)
        && lies_still(data, input, solid, 3);
    if came_to_rest {
        data.rest = resting::mark(level, input.pos, body_at(input.pos));
    }
}
