//! `Entity.refreshDimensions`: a mob whose size changes keeps its feet where they are and, when
//! it grew, is moved to the nearest place with room for it.

use soulshale_base::{Aabb, Vec3};
use soulshale_world::entity::{Dimensions, EntityId};

use crate::actions::{ExperienceOrbActions, Game};
use crate::state::{Entities, Level};

/// `refreshDimensions` of a mob after its pose, state or age changed.
pub(crate) fn refresh_dimensions(level: &Level, ents: &mut Entities, id: EntityId) {
    let Some(new) = ents.mob(id).map(super::mob_dimensions) else {
        return;
    };
    let no_physics = ents.no_physics(id);
    let Some(mut e) = ents.store.get_mut(id) else {
        return;
    };
    let (old, pos) = (e.as_ref().dims(), e.as_ref().pos());
    if new == old {
        return;
    }
    e.set_dims(new);
    let small = new.width <= 4.0 && new.height <= 4.0;
    let grew = new.width > old.width || new.height > old.height;
    if small
        && grew
        && !no_physics
        && let Some(pos) = fudge_position(level, pos, old, new)
    {
        e.set_pos(pos);
    }
}

/// `fudgePositionAfterSizeChange(old)` of an entity at `pos` that is now `new` large: the
/// nearest position with room for it, `None` without one.
pub(crate) fn fudge_position(
    level: &Level,
    pos: Vec3,
    old: Dimensions,
    new: Dimensions,
) -> Option<Vec3> {
    let old_height = f64::from(old.height);
    let (width, height) = (f64::from(new.width), f64::from(new.height));
    let center = Vec3::new(pos.x, pos.y + f64::from(old.height / 2.0), pos.z);
    let dw = f64::from((new.width - old.width).max(0.0)) + 1.0e-6;
    let dh = f64::from((new.height - old.height).max(0.0)) + 1.0e-6;
    let free = |dy: f64, h: f64| {
        let (w, y) = (dw / 2.0, dy / 2.0);
        let allowed = Aabb::new(
            center.x - w,
            center.y - y,
            center.z - w,
            center.x + w,
            center.y + y,
            center.z + w,
        );
        Game::find_free_position(level, &allowed, center, [width, h, width])
    };
    if let Some(p) = free(dh, height) {
        return Some(Vec3::new(p.x, p.y - height / 2.0, p.z));
    }
    if new.width <= old.width || new.height <= old.height {
        return None;
    }
    let p = free(1.0e-6, old_height)?;
    Some(Vec3::new(p.x, p.y - old_height / 2.0 + 1.0e-6, p.z))
}
