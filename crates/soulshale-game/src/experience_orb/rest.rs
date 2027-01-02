//! Orbs at rest ([`crate::resting`]). An orb lying on plain ground falls onto it again in every
//! tick and only its sideways motion, too small to move it, keeps shrinking. Its age, that
//! motion and the players near it are what is left to do. Every 20th tick, which looks for orbs
//! to merge with, stays whole.

use soulshale_base::{BlockPos, Vec3};
use soulshale_data::block::BlockId;
use soulshale_data::entity::ids;
use soulshale_world::entity::{Dimensions, EntityFlags, EntityId};

use super::{GRAVITY, LIFETIME, nearest_player};
use crate::actions::{Game, ItemEntityActions};
use crate::resting::{self, same};
pub use crate::state::motion::Rest;
use crate::state::motion::SupportingBlock;
use crate::state::{Entities, Level};

/// The friction of the blocks an orb rests on (`Block.getFriction`): that of most blocks.
const FRICTION: f32 = 0.6;

/// Whether the sideways motion moves no orb and hits nothing (`Entity.move`: hits count from
/// 1e-5 on, moves from a squared length of 1e-7).
fn hardly_moves(v: Vec3) -> bool {
    v.x.abs() < 1.0e-5 && v.z.abs() < 1.0e-5
}

/// Whether standing on `block` does nothing to an orb (`stepOn`).
pub(super) fn is_plain(block: BlockId) -> bool {
    block != soulshale_data::block::ids::SLIME_BLOCK && !crate::block::contact::has_step_on(block)
}

/// The tick of an orb at rest if nothing changed since it came to rest; false when it must run
/// whole ([`super::tick_entity`], then the portals on its way). `entities` are the level's, which
/// may be lent out of it.
#[inline]
pub fn tick_resting(level: &Level, entities: &mut Entities, id: EntityId) -> bool {
    let Some(data) = entities.experience_orb(id) else {
        return false;
    };
    if data.rest.mark == 0 {
        return false;
    }
    let tick_count = data.tick_count.wrapping_add(1);
    let whole = tick_count % 20 == 1
        || data.following.is_some()
        || data.age.saturating_add(1) >= LIFETIME
        || data.fire_ticks != 0
        || data.fluid_touch.tracked()
        || data.stuck != Vec3::ZERO
        || data.fall_distance != 0.0;
    let rest = data.rest;
    let Some(e) = entities.store.get(id) else {
        return false;
    };
    let (pos, v, flags) = (e.pos(), e.velocity(), e.flags());
    let body = e.aabb();
    if whole
        || v.y.to_bits() != 0
        || !hardly_moves(v)
        || !flags.contains(EntityFlags::ON_GROUND)
        || flags.contains(EntityFlags::NO_GRAVITY)
        || flags.contains(EntityFlags::ON_FIRE)
        || e.dims() != Dimensions::of(ids::EXPERIENCE_ORB)
        || level.settings.void_damage.reaches(pos.y, level.min_y())
        || !rest.holds(level, pos, body)
        || nearest_player(entities, pos).is_some()
    {
        return false;
    }
    let mut solid = Vec::new();
    let area = body.expand_towards(v.x, -GRAVITY, v.z);
    crate::block::piston::solid_entity_boxes(entities, id, area, &mut solid);
    if !solid.is_empty() {
        return false;
    }
    resting::note_reads(level, pos);
    if let Some(d) = entities.experience_orb_mut(id) {
        d.tick_count = tick_count;
        d.age += 1;
    }
    // `applyGravity` adds a vector (a -0.0 becomes 0.0), then the drag times the friction.
    let drag = f64::from(0.98_f32 * FRICTION);
    let slowed = Vec3::new((v.x + 0.0) * drag, 0.0, (v.z + 0.0) * drag);
    if !same(v, slowed)
        && let Some(mut e) = entities.store.get_mut(id)
    {
        e.set_velocity(slowed);
    }
    true
}

/// After a whole tick of the orb from `from` (`fell`: its fall speed and the height it moved, `still` when neither blocks
/// nor players did anything to it): when it left everything as it was but the sideways motion,
/// the next ticks are [`tick_resting`]. `under` is the block whose friction slowed it.
pub(super) fn note_rest(
    level: &mut Level,
    id: EntityId,
    still: bool,
    (from, fell): (Vec3, (f64, f64)),
    support: SupportingBlock,
    under: BlockPos,
) {
    let rest = if still && comes_to_rest(level, id, from, fell, support, under) {
        let body = Dimensions::of(ids::EXPERIENCE_ORB).bounding_box(from);
        Rest::begin(level, from, body)
    } else {
        Rest::default()
    };
    if let Some(d) = level.entities.experience_orb_mut(id) {
        d.rest = rest;
    }
}

fn comes_to_rest(
    level: &Level,
    id: EntityId,
    from: Vec3,
    (fell, moved_y): (f64, f64),
    support: SupportingBlock,
    under: BlockPos,
) -> bool {
    let Some(e) = level.entities.store.get(id) else {
        return false;
    };
    let (pos, v, body) = (e.pos(), e.velocity(), e.aabb());
    // The box ends clear of the blocks' edges: no motion this small reaches a further block.
    let clear = |edge: f64| (1.0e-3..=1.0 - 1.0e-3).contains(&(edge - edge.floor()));
    if !same(pos, from)
        || fell.to_bits() != (-GRAVITY).to_bits()
        || moved_y.abs() >= 1.0e-5
        || v.y.to_bits() != 0
        || !hardly_moves(v)
        || !e.flags().contains(EntityFlags::ON_GROUND)
        || ![body.min_x, body.max_x, body.min_z, body.max_z]
            .into_iter()
            .all(clear)
        || support.pos.is_none()
        || level.block(under).block().info().friction.to_bits() != FRICTION.to_bits()
    {
        return false;
    }
    let view = level.view();
    // The block below is found without the motion, and it does not slow the orb.
    let mut found = support;
    let snow = crate::physics::SnowCollision::None;
    found.check(&view, true, &body, pos, None, snow);
    found == support && Game::block_speed_factor(&view, pos, support.pos, 0.999_999) == 1.0
}
