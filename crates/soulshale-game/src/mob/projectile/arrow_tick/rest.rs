//! Arrows stuck in a block ([`crate::resting`]): while the blocks around stay as they are, a tick
//! only counts and looks its owner up.

use soulshale_base::Vec3;
use soulshale_data::entity::{EntityTypeId, ids};
use soulshale_world::entity::{Dimensions, EntityFlags, EntityId};

use super::ArrowData;
use crate::gameplay_actions::{action, kind_of};
use crate::resting::{self, same};
use crate::state::motion::Rest;
use crate::state::{Entities, Level};

/// `Arrow.tick`: whether a tipped arrow has been in the ground long enough to lose its potion.
pub(super) fn potion_fades(kind: EntityTypeId, a: &ArrowData) -> bool {
    tipped_since(kind, a, 600)
}

/// Whether the arrow is a tipped one that has been in the ground for `ticks`.
fn tipped_since(kind: EntityTypeId, a: &ArrowData, ticks: i32) -> bool {
    kind == ids::ARROW
        && a.in_ground
        && a.in_ground_time >= ticks
        && a.potion() != crate::effect::potion::PotionContents::default()
}

/// Whether the arrow hangs in its block and nothing but the blocks around decides its tick.
fn hangs(entities: &Entities, id: EntityId, a: &ArrowData) -> bool {
    a.in_ground
        && a.shake <= 0
        && a.fire == 0
        && entities.store.get(id).is_some_and(|e| {
            same(e.velocity(), Vec3::ZERO)
                && !e.flags().contains(EntityFlags::ON_FIRE)
                && e.dims() == Dimensions::of(e.kind())
        })
        && entities.hooks_for(kind_of(action::INSIDE_BLOCK)).is_none()
}

/// The tick of an arrow at rest if nothing changed since; false when it must run whole
/// ([`super::tick_arrow`], then the portals on its way). `despawn` is the lifetime of arrows in
/// the ground. `entities` are the level's, lent out of it.
#[inline]
pub fn tick_resting_arrow(
    level: &Level,
    entities: &mut Entities,
    despawn: i32,
    id: EntityId,
) -> bool {
    let Some(a) = entities.arrow(id) else {
        return false;
    };
    if a.rest.mark == 0 || a.life + 1 >= despawn {
        return false;
    }
    let Some(e) = entities.store.get(id) else {
        return false;
    };
    let pos = e.pos();
    if tipped_since(e.kind(), a, 599)
        || !hangs(entities, id, a)
        || !a.rest.holds(level, pos, e.aabb())
    {
        return false;
    }
    let mut owner_uuid = a.owner_uuid;
    if owner_uuid.is_none() {
        let owner = a.owner.and_then(|o| entities.store.get(o));
        owner_uuid = owner.map(|e| e.uuid());
    }
    let owner = crate::mob::missile::resolve_owner(entities, a.owner, owner_uuid);
    resting::note_reads(level, pos);
    if let Some(a) = entities.arrow_mut(id) {
        a.tick_count += 1;
        a.life += 1;
        a.in_ground_time += 1;
        (a.owner, a.owner_uuid) = (owner, owner_uuid);
    }
    true
}

/// After a whole tick of an arrow that made no block react: when it hangs in its block (one that
/// just hit still shakes), the next ticks are [`tick_resting_arrow`].
pub(super) fn note_rest(level: &Level, entities: &Entities, a: &mut ArrowData, id: EntityId) {
    if hangs(entities, id, a)
        && let Some(e) = entities.store.get(id)
    {
        a.rest = Rest::begin(level, e.pos(), e.aabb());
    }
}
