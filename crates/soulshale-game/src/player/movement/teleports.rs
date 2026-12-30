//! Teleports: the event of one, what a plugin makes of its destination, and the teleport of a player
//! within its world.

use soulshale_base::Vec3;
use soulshale_data::names;

use super::{Body, clamp_horizontal, clamp_vertical, wrap_degrees};

/// A destination a plugin set: position and rotation when they are finite, the position
/// clamped like a client's move (`clampHorizontal`, `clampVertical`).
pub fn checked_place(place: &crate::hooks::Place) -> Option<(Vec3, f32, f32)> {
    let [x, y, z] = place.pos;
    if !(x.is_finite()
        && y.is_finite()
        && z.is_finite()
        && place.yaw.is_finite()
        && place.pitch.is_finite())
    {
        return None;
    }
    Some((
        Vec3::new(clamp_horizontal(x), clamp_vertical(y), clamp_horizontal(z)),
        wrap_degrees(place.yaw),
        place.pitch.clamp(-90.0, 90.0),
    ))
}

/// Bukkit's `PlayerTeleportEvent` (`crate::hooks::EventKind::PlayerTeleport`) of the player
/// `id` going to `to`, `cause` from `crate::hooks::codes::teleport_cause`: `None` when a plugin
/// cancelled it, else the destination: a handler's checked and clamped ([`checked_place`];
/// `world` set for another world, which only callers that can move players between worlds
/// honour). Without hooks or a listener `to` comes back at once. Handlers read `world` (the
/// player's world: its blocks too where the site lends its level, as Paper's handlers may) and
/// hurt or kill its players at once: the caller goes on with a player that may be dead.
pub fn teleport_event(
    hooks: Option<&dyn crate::hooks::GameHooks>,
    world: crate::hooks::DamageWorld<'_>,
    id: soulshale_world::entity::EntityId,
    cause: u32,
    to: crate::hooks::Place,
) -> Option<crate::hooks::Place> {
    let kind = crate::hooks::EventKind::PlayerTeleport;
    let Some(hooks) = hooks.filter(|h| h.wants(kind)) else {
        return Some(to);
    };
    let Some(mut ev) = teleport_of(&world.read(), id, cause, to) else {
        return Some(to);
    };
    world.fire(hooks, &mut ev, None);
    teleport_answer(&ev, to)
}

/// [`teleport_event`] of the acting player `id`, which a plugin moves in an event of its action.
pub(crate) fn acting_teleport_event(
    hooks: Option<&dyn crate::hooks::GameHooks>,
    play: &mut dyn crate::hooks::LentPlay,
    id: soulshale_world::entity::EntityId,
    to: crate::hooks::Place,
) -> Option<crate::hooks::Place> {
    let cause = crate::hooks::codes::teleport_cause::PLUGIN;
    let Some(hooks) = hooks.filter(|h| h.wants(crate::hooks::EventKind::PlayerTeleport)) else {
        return Some(to);
    };
    let Some(mut ev) = teleport_of(&play.world(), id, cause, to) else {
        return Some(to);
    };
    hooks.event_play(play, &mut ev);
    teleport_answer(&ev, to)
}

/// The teleport event of the player `id` of `world`; `None` when it is not there.
fn teleport_of(
    world: &crate::hooks::HookWorld<'_>,
    id: soulshale_world::entity::EntityId,
    cause: u32,
    to: crate::hooks::Place,
) -> Option<crate::hooks::Event> {
    let entity = world
        .entities
        .or(world.level.map(|l| &*l.entities))
        .and_then(|ents| ents.store.get(id))?;
    let rot = entity.rot();
    Some(crate::hooks::Event {
        entity: entity.uuid(),
        entity_type: names::entity_type::PLAYER.to_owned(),
        cause,
        from: crate::hooks::Place::looking(entity.pos(), rot.y_rot, rot.x_rot),
        to,
        ..crate::hooks::Event::new(crate::hooks::EventKind::PlayerTeleport)
    })
}

/// Where the handlers of `ev` send a player that goes to `to` ([`teleport_event`]).
fn teleport_answer(
    ev: &crate::hooks::Event,
    to: crate::hooks::Place,
) -> Option<crate::hooks::Place> {
    if ev.cancelled {
        return None;
    }
    if ev.to == to {
        return Some(to);
    }
    Some(match checked_place(&ev.to) {
        Some((pos, yaw, pitch)) => crate::hooks::Place {
            world: ev.to.world,
            pos: [pos.x, pos.y, pos.z],
            yaw,
            pitch,
        },
        None => to,
    })
}

/// `ServerPlayer.teleport` within its world (`teleportSameDimension`, `connection.teleport`):
/// the player goes to `pos` with the rotation and the [`relative`] bits of the transition, and
/// its client follows. Returns the new position.
///
/// [`relative`]: soulshale_protocol::packets::play::clientbound::relative
pub fn teleport_within_world(
    ents: &mut crate::state::Entities,
    id: soulshale_world::entity::EntityId,
    pos: Vec3,
    y_rot: f32,
    x_rot: f32,
    relatives: i32,
) -> Option<Vec3> {
    use soulshale_world::entity::EntityFlags;
    let entity = ents.store.get(id)?;
    let rot = entity.rot();
    let flags = entity.flags();
    let mut body = Body {
        pos: entity.pos(),
        velocity: entity.velocity(),
        y_rot: rot.y_rot,
        x_rot: rot.x_rot,
        on_ground: flags.contains(EntityFlags::ON_GROUND),
        horizontal_collision: false,
        fall_flying: flags.contains(EntityFlags::FALL_FLYING),
    };
    let player = ents.player_mut(id)?;
    let sink = std::sync::Arc::clone(&player.connection.sink);
    player.connection.movement.teleport_relative(
        &mut body,
        pos,
        y_rot,
        x_rot,
        relatives,
        sink.as_ref(),
    );
    player.connection.movement.reset_position(body.pos);
    player.survival.teleported();
    if let Some(mut entity) = ents.store.get_mut(id) {
        entity.set_pos(body.pos);
        entity.set_velocity(body.velocity);
        entity.set_old_pos();
        // `teleportSetPosition`: `setYRot`, `setYHeadRot` and `setXRot` of the absolute
        // rotation (a relative 0 turns -0.0 into 0.0, a plugin's turn applies).
        entity.set_rot(soulshale_world::entity::Rotation {
            y_rot: body.y_rot,
            x_rot: body.x_rot,
            y_head_rot: body.y_rot,
        });
    }
    Some(body.pos)
}
