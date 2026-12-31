//! How a boat turns its passengers (`AbstractBoat.positionRider`).

use soulshale_world::entity::EntityId;

use super::is_animal;
use crate::state::Entities;

/// `AbstractBoat.positionRider` for a passenger: unless it is in `#can_turn_in_boats` it turns
/// with the boat (`deltaRotation`, players do that on their client), then `clampRotation`
/// faces a mob's body and yaw where the boat looks (an animal in a full boat sideways, by the
/// parity of its id) and `clampHeadRotationToBody`; others keep their yaw within
/// [`MAX_YAW`] of the boat's.
pub(super) fn turn_rider(
    data: Option<&soulshale_gamedata::GameData>,
    ents: &mut Entities,
    p: EntityId,
    boat_y_rot: f32,
    delta: f32,
    full: bool,
) {
    let Some(e) = ents.store.get(p) else {
        return;
    };
    let kind = e.kind();
    if crate::status::entity_in_tag(
        data,
        kind,
        soulshale_data::tags::entity_type::CAN_TURN_IN_BOATS,
    ) {
        return;
    }
    if ents.mob(p).is_none() {
        clamp_yaw(ents, p, boat_y_rot, delta);
        return;
    }
    let body = if full && is_animal(kind) {
        boat_y_rot
            + if e.network_id().0 % 2 == 0 {
                90.0
            } else {
                270.0
            }
    } else {
        boat_y_rot
    };
    let mut rot = e.rot();
    let Some(m) = ents.mob_mut(p) else {
        return;
    };
    // `setYRot(yRot + deltaRotation)`, `setYHeadRot(yHeadRot + deltaRotation)`.
    rot.y_head_rot += delta;
    m.y_body_rot = body;
    rot.y_rot = body;
    let limit = crate::mob::kinds::max_head_y_rot(m);
    let d = soulshale_base::math::wrap_degrees_f(body - rot.y_head_rot);
    rot.y_head_rot = rot.y_head_rot + d - d.clamp(-limit, limit);
    if let Some(mut e) = ents.store.get_mut(p) {
        e.set_rot(rot);
    }
}

/// How far (in degrees) a boat's passenger that is no mob may look away from the bow.
const MAX_YAW: f32 = 105.0;

/// `AbstractBoat.clampRotation` of a passenger that is no mob: its body faces the bow. Vanilla
/// adds and takes off the angle to the boat also when it is within the limit: that rounds the
/// yaw.
fn clamp_yaw(ents: &mut Entities, p: EntityId, boat_y_rot: f32, delta: f32) {
    let player = if let Some(pl) = ents.player_mut(p) {
        pl.survival.y_body_rot = boat_y_rot;
        true
    } else {
        false
    };
    let Some(mut e) = ents.store.get_mut(p) else {
        return;
    };
    let mut rot = e.as_ref().rot();
    if !player {
        rot.y_rot += delta;
    }
    let angle = soulshale_base::math::wrap_degrees_f(rot.y_rot - boat_y_rot);
    let clamped = angle.clamp(-MAX_YAW, MAX_YAW);
    rot.y_rot = rot.y_rot + clamped - angle;
    if rot.y_rot.to_bits() != e.as_ref().rot().y_rot.to_bits() {
        e.set_rot(rot);
    }
}
