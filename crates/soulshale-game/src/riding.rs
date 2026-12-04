//! Riding (`Entity.startRiding`, `stopRiding`, `positionRider`, `getDismountLocationForPassenger`)
//! and the moves of player-steered vehicles (`handleMoveVehicle`, `handlePaddleBoat`).

#![allow(
    clippy::cast_possible_truncation,
    reason = "Vanilla's numeric casts: `as` truncates, saturates and rounds like Java's primitive conversions"
)]

use soulshale_base::math::floor;
use soulshale_base::random::RandomSource;
use soulshale_base::{Aabb, BlockPos, Vec3};
use soulshale_protocol::SharedPacket;
use soulshale_protocol::packets::play::clientbound::SetPassengers;
use soulshale_protocol::types::VarIntList;
use soulshale_world::entity::{EntityFlags, EntityId, Pose, Rotation, TickCursor};

use crate::advancements::trigger::{Event, TriggerKind};
use crate::entities::Entities;
use crate::mob::{Kind, physics};
use crate::survival::Effect;
use crate::survival::player::Env;

mod steer;
mod teleport;

pub use steer::{move_vehicle, paddle_boat};
pub use teleport::{send_teleport_transition, teleport_reaches_trackers, wire_vec};

/// `getVehicleAttachmentPoint` height of a passenger (`Avatar.DEFAULT_VEHICLE_ATTACHMENT`,
/// `ridingOffset`).
fn vehicle_attachment(ents: &Entities, passenger: EntityId, vehicle_width: f32) -> f64 {
    // The attachments scale with the dimensions (`EntityDimensions.scale`).
    if let Some(p) = ents.player(passenger) {
        let scale = crate::effect::attribute_map::scale_of(&p.survival.effects.modifiers);
        let y = soulshale_data::entity::ids::PLAYER
            .info()
            .vehicle_attachment[1];
        return y * f64::from(scale as f32);
    }
    let Some(m) = ents.mob(passenger) else {
        return 0.0;
    };
    // `Spider`/`CaveSpider.getVehicleAttachmentPoint`: on a vehicle no wider than itself it
    // sits higher (times its scale).
    let own_width = ents.store.get(passenger).map_or(0.0, |e| e.dims().width);
    let spider = match m.kind {
        Kind::Spider => Some(0.3125),
        Kind::CaveSpider => Some(0.21875),
        _ => None,
    };
    if let Some(y) = spider
        && vehicle_width <= own_width
    {
        let scale = crate::effect::attribute_map::scale_of(&m.effects.modifiers);
        return y * scale;
    }
    let attachment = unscaled_vehicle_attachment(m);
    let scale = crate::effect::attribute_map::scale_of(&m.effects.modifiers);
    attachment * f64::from(scale as f32)
}

/// The y of the vehicle point of a mob's dimensions (`EntityAttachment.VEHICLE`, extracted):
/// a baby's own `BABY_DIMENSIONS`, else the type's at the age scale.
fn unscaled_vehicle_attachment(m: &crate::mob::MobData) -> f64 {
    let info = m.kind.type_id().info();
    match (&info.baby, m.baby) {
        (Some(b), true) => b.vehicle_attachment[1],
        (None, true) => info.vehicle_attachment[1] * f64::from(age_scale(m)),
        _ => info.vehicle_attachment[1],
    }
}

/// `getAgeScale` (of the kinds without own `BABY_DIMENSIONS` and of camels).
fn age_scale(m: &crate::mob::MobData) -> f32 {
    match m.kind {
        _ if !m.baby => 1.0,
        Kind::Camel | Kind::CamelHusk => 0.6,
        _ => 0.5,
    }
}

/// The passenger point `index` of a mob's dimensions (`dimensions.attachments()`, clamped like
/// `getClamped`), unrotated: the extracted points of a baby's own `BABY_DIMENSIONS`, else the
/// type's at the age scale, then at the `minecraft:scale` attribute. `height` is the box height
/// now: a fallback point (the top of the box) follows a box that changes with the mob's state.
pub(crate) fn mob_passenger_point(m: &crate::mob::MobData, index: usize, height: f32) -> Vec3 {
    let info = m.kind.type_id().info();
    let attr = crate::effect::attribute_map::scale_of(&m.effects.modifiers);
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Vanilla computes this value as a float"
    )]
    let attr = f64::from(attr as f32);
    // `AbstractChestedHorse.babyDimensions`: one point at the adult's height plus 1/32, 5/16
    // behind, at half size.
    if m.baby && matches!(m.kind, Kind::Donkey | Kind::Mule) {
        let p = Vec3::new(0.0, f64::from(info.height + 0.031_25), -0.3125) * 0.5;
        return p * attr;
    }
    let (list, factor, box_height) = match (&info.baby, m.baby) {
        (Some(b), true) => (b.passenger_attachments, 1.0, b.height),
        (None, true) => (
            info.passenger_attachments,
            f64::from(age_scale(m)),
            info.height,
        ),
        _ => (info.passenger_attachments, 1.0, info.height),
    };
    let Some(p) = list.get(index.min(list.len().saturating_sub(1))) else {
        return Vec3::new(0.0, f64::from(height), 0.0);
    };
    if list.len() == 1 && p[0] == 0.0 && p[2] == 0.0 && p[1] == f64::from(box_height) {
        return Vec3::new(0.0, f64::from(height), 0.0);
    }
    let p = Vec3::new(p[0], p[1], p[2]);
    let p = if factor == 1.0 { p } else { p * factor };
    if attr == 1.0 { p } else { p * attr }
}

/// `Vec3.yRot(-yRot * PI / 180)` of an attachment point (`EntityAttachments.transformPoint`).
fn turn_point(p: Vec3, y_rot: f32) -> Vec3 {
    if p.x == 0.0 && p.z == 0.0 {
        return p;
    }
    let angle = f64::from(-y_rot * (std::f32::consts::PI / 180.0));
    let cos = f64::from(soulshale_base::math::cos(angle));
    let sin = f64::from(soulshale_base::math::sin(angle));
    Vec3::new(p.x * cos + p.z * sin, p.y, p.z * cos - p.x * sin)
}

/// `Camel.getPassengerAttachmentPoint`: the front seat (the driver) half a block ahead, a
/// second rider 0.7 behind (animals 0.2 further ahead), at the body anchor's height.
fn camel_passenger_point(
    m: &crate::mob::MobData,
    index: usize,
    count: usize,
    animal: bool,
    height: f32,
    scale: f32,
    now: i64,
) -> Vec3 {
    use crate::mob::fam::mount::camel;
    let driver = index == 0;
    let mut offset = 0.5_f32;
    // `getBodyAnchorAnimationYOffset(driver, 0, dimensions, scale)`.
    let mut base = f64::from(height) - if m.baby { 0.093_75 } else { 0.375 };
    let sitting_difference = scale * 1.43;
    let vertical_drop = sitting_difference - scale * 0.2;
    let bottom = sitting_difference - vertical_drop;
    let transition = camel::in_pose_transition(m, now);
    let sitting = camel::is_sitting(m);
    if transition {
        let (duration, half, flex_offset) = match (sitting, driver) {
            (true, true) => (40.0_f32, 28.0_f32, 0.5_f32),
            (true, false) => (40.0, 28.0, 0.1),
            (false, true) => (52.0, 24.0, 0.6),
            (false, false) => (52.0, 32.0, 0.35),
        };
        #[allow(
            clippy::cast_precision_loss,
            reason = "Vanilla casts the pose time to float as well"
        )]
        let time = (camel::pose_time(m, now) as f32).clamp(0.0, duration);
        let first = time < half;
        let part = if first {
            time / half
        } else {
            (time - half) / (duration - half)
        };
        let flex = sitting_difference - flex_offset * vertical_drop;
        let lerp = |a: f32, b: f32| a + part * (b - a);
        base += f64::from(if sitting {
            if first {
                lerp(sitting_difference, flex)
            } else {
                lerp(flex, bottom)
            }
        } else if first {
            lerp(bottom - sitting_difference, bottom - flex)
        } else {
            lerp(bottom - flex, 0.0)
        });
    }
    if sitting && !transition {
        base += f64::from(bottom);
    }
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Vanilla computes this value as a float"
    )]
    let y = f64::from(base as f32);
    if count > 1 {
        if !driver {
            offset = -0.7;
        }
        if animal {
            offset += 0.2;
        }
    }
    Vec3::new(0.0, y, f64::from(offset * scale))
}

/// Sends `set_passengers` of `vehicle` to the players that see it.
fn send_passengers(ents: &Entities, env: &mut Env<'_>, vehicle: EntityId) {
    let Some(v) = ents.store.get(vehicle) else {
        return;
    };
    let passengers = ents
        .riding
        .passengers_of(vehicle)
        .iter()
        .filter_map(|&p| ents.store.get(p).map(|e| e.network_id().0))
        .collect();
    env.out.push(Effect::Tracking {
        entity: vehicle,
        with_self: ents.player(vehicle).is_some(),
        packet: SharedPacket::of(&SetPassengers {
            vehicle: v.network_id().0,
            passengers: VarIntList(passengers),
        }),
    });
}

/// The pairing packet of a vehicle with passengers.
pub fn passengers_packet(ents: &Entities, vehicle: EntityId) -> Option<SetPassengers> {
    let list = ents.riding.passengers_of(vehicle);
    if list.is_empty() {
        return None;
    }
    Some(SetPassengers {
        vehicle: ents.store.get(vehicle)?.network_id().0,
        passengers: VarIntList(
            list.iter()
                .filter_map(|&p| ents.store.get(p).map(|e| e.network_id().0))
                .collect(),
        ),
    })
}

/// `canAddPassenger` of a vehicle.
fn can_add_passenger(ents: &Entities, vehicle: EntityId) -> bool {
    let count = ents.riding.passengers_of(vehicle).len();
    // `Marker.canAddPassenger`.
    if ents
        .store
        .get(vehicle)
        .is_some_and(|e| e.kind() == soulshale_data::entity::ids::MARKER)
    {
        return false;
    }
    if let Some(b) = ents.boat(vehicle) {
        return count < b.kind.max_passengers();
    }
    if let Some(m) = ents.mob(vehicle) {
        // `Strider.canAddPassenger`: not with its eyes in lava.
        if m.kind == Kind::Strider && m.fluids.eye_in_lava {
            return false;
        }
        return count < crate::mob::fam::max_passengers(m);
    }
    count == 0
}

/// `startRiding(vehicle, force)`: `passenger` gets on `vehicle`. Returns whether it did.
pub fn start_riding(
    ents: &mut Entities,
    env: &mut Env<'_>,
    passenger: EntityId,
    vehicle: EntityId,
    force: bool,
) -> bool {
    // `Piglin.startRiding`: a baby piglin gets on top of what rides a hoglin (at most two
    // above it).
    let mut vehicle = vehicle;
    if ents
        .mob(passenger)
        .is_some_and(|m| m.kind == Kind::Piglin && m.baby)
        && ents.mob(vehicle).is_some_and(|m| m.kind == Kind::Hoglin)
    {
        for _ in 0..2 {
            match ents.riding.passengers_of(vehicle).first() {
                Some(&p) => vehicle = p,
                None => break,
            }
        }
    }
    if passenger == vehicle || ents.vehicle_of(passenger) == Some(vehicle) {
        return false;
    }
    // No loops: the vehicle must not already ride the passenger.
    let mut up = Some(vehicle);
    while let Some(v) = up {
        if v == passenger {
            return false;
        }
        up = ents.vehicle_of(v);
    }
    // `canRide`: not during the boarding cooldown; the wither, the warden and the dragon never
    // get on by themselves.
    let cannot_ride = ents.mob(passenger).is_some_and(|m| {
        m.boarding_cooldown > 0 || matches!(m.kind, Kind::Wither | Kind::Warden | Kind::EnderDragon)
    });
    if !force && (cannot_ride || !can_add_passenger(ents, vehicle)) {
        return false;
    }
    if !riding_event(
        ents,
        soulshale_abi::event::VEHICLE_ENTER,
        passenger,
        vehicle,
    ) {
        return false;
    }
    if ents.vehicle_of(passenger).is_some() && stop_riding(ents, env, passenger).is_none() {
        return false;
    }
    let is_player = ents.player(passenger).is_some();
    if let Some(mut e) = ents.store.get_mut(passenger) {
        e.set_pose(Pose::Standing);
        e.set_flags(EntityFlags::PASSENGER, true);
    }
    let ghast = ents
        .mob(vehicle)
        .is_some_and(|m| m.kind == Kind::HappyGhast);
    if ghast {
        let first = ents.riding.passengers_of(vehicle).is_empty();
        crate::mob::fam::mount::ghast::add_passenger(ents, env, vehicle, first);
    }
    ents.riding.add(passenger, vehicle, is_player);
    // `AbstractHorse.addPassenger`: the passenger looks where the horse looked at the start
    // of its last tick (`absSnapRotationTo(getViewYRot(0), getViewXRot(0))`).
    let horse_view = ents
        .mob(vehicle)
        .filter(|m| crate::mob::fam::companion::is_horse(m.kind))
        .map(|m| crate::mob::fam::companion::st(m).view_rot_o);
    if let Some([y, x]) = horse_view
        && let Some(mut p) = ents.store.get_mut(passenger)
    {
        // `absSnapRotationTo` leaves a mob's head yaw (a player's head follows its yaw).
        let y_head_rot = if is_player {
            y % 360.0
        } else {
            p.as_ref().rot().y_head_rot
        };
        p.set_rot(Rotation {
            y_rot: y % 360.0,
            x_rot: x.clamp(-90.0, 90.0) % 360.0,
            y_head_rot,
        });
    }
    if ghast {
        crate::mob::fam::mount::ghast::passenger_added(ents, vehicle);
    }
    if let Some(at) = ents.store.get(vehicle).map(|e| e.pos()) {
        let event = crate::level::game_event::events().entity_mount;
        crate::survival::game_event(env.out, event, at, Some(passenger));
    }
    // `STARTED_RIDING` of every player riding the vehicle, directly or not
    // (`getIndirectPassengersStream`).
    let mut riders = vec![vehicle];
    let mut i = 0;
    while let Some(&v) = riders.get(i) {
        i += 1;
        riders.extend_from_slice(ents.riding.passengers_of(v));
    }
    for &rider in riders.iter().skip(1) {
        if let Some(p) = ents.player_mut(rider) {
            p.advancements
                .trigger_player(crate::advancements::trigger::TriggerKind::STARTED_RIDING);
        }
    }
    if let Some(p) = ents.player_mut(passenger) {
        p.connection.movement.passenger = true;
    }
    crate::effect::living::send_vehicle_effects(ents, passenger, vehicle, true);
    if let Some(m) = ents.mob_mut(passenger) {
        m.nav.stop();
    }
    // `Mob.startRiding`: a leashed mob drops its lead (where it stood).
    if ents.mob(passenger).is_some() {
        crate::mob::tame::drop_leash(ents, env, passenger, true);
    }
    // `ServerPlayer.startRiding` places the player at once (`positionRider`); other
    // passengers wait for their `rideTick`.
    if ents.player(passenger).is_some() {
        position_rider(ents, vehicle, passenger);
    }
    send_passengers(ents, env, vehicle);
    // `Mob.startRiding`: a leashed mob drops its lead.
    if ents.mob(passenger).is_some() && ents.leashes.contains_key(&passenger) {
        crate::mob::tame::drop_leash(ents, env, passenger, true);
    }
    true
}

/// The plugins' `VEHICLE_ENTER` or `VEHICLE_EXIT` event (`soulshale_abi::event`) of
/// `passenger` and `vehicle`: whether it may. Without listeners one branch.
fn riding_event(ents: &Entities, kind: u32, passenger: EntityId, vehicle: EntityId) -> bool {
    let Some(hooks) = ents.hooks_for(kind) else {
        return true;
    };
    let (Some(p), Some(v)) = (ents.store.get(passenger), ents.store.get(vehicle)) else {
        return true;
    };
    let mut ev = crate::hooks::Event {
        entity: p.uuid(),
        entity_type: p.kind().name().to_owned(),
        other: v.uuid(),
        other_type: v.kind().name().to_owned(),
        ..crate::hooks::Event::new(kind)
    };
    hooks.event(crate::hooks::HookWorld::entities(ents), &mut ev);
    !ev.cancelled
}

/// `stopRiding` from block code without the survival environment (a player lying down in a
/// bed): `passenger` gets off where it is and the players near the vehicle see it. The exit
/// event cannot be cancelled here.
pub fn stop_riding_in_level(level: &mut crate::level::Level, passenger: EntityId) {
    if let Some(vehicle) = level.entities.vehicle_of(passenger) {
        riding_event(
            &level.entities,
            soulshale_abi::event::VEHICLE_EXIT,
            passenger,
            vehicle,
        );
    }
    let Some(vehicle) = level.entities.riding.remove(passenger) else {
        return;
    };
    passenger_removed(&mut level.entities, passenger);
    if let Some(mut e) = level.entities.store.get_mut(passenger) {
        e.set_flags(EntityFlags::PASSENGER, false);
    }
    if let Some(p) = level.entities.player_mut(passenger) {
        p.connection.movement.passenger = false;
    }
    crate::effect::living::send_vehicle_effects(&mut level.entities, passenger, vehicle, false);
    let Some(v) = level.entities.store.get(vehicle) else {
        return;
    };
    let at = v.pos();
    let packet = SetPassengers {
        vehicle: v.network_id().0,
        passengers: VarIntList(
            level
                .entities
                .riding
                .passengers_of(vehicle)
                .iter()
                .filter_map(|&p| level.entities.store.get(p).map(|e| e.network_id().0))
                .collect(),
        ),
    };
    let event = crate::level::game_event::events().entity_dismount;
    level.game_event(
        event,
        at,
        crate::level::game_event::GameEventContext::of(Some(passenger)),
    );
    level
        .output()
        .nearby_packets
        .push((at, 64.0, soulshale_protocol::SharedPacket::of(&packet)));
}

/// `removePassenger`: the passenger may not get on a vehicle by itself for 60 ticks (players
/// reset it in `removeVehicle`; only mobs board by themselves).
pub fn passenger_removed(ents: &mut Entities, passenger: EntityId) {
    if let Some(m) = ents.mob_mut(passenger) {
        m.boarding_cooldown = 60;
    }
}

/// `stopRiding`: `passenger` gets off and is placed at the dismount location. Returns the
/// old vehicle; `None` also when a plugin cancelled it (`VEHICLE_EXIT`: it stays, its
/// client is corrected).
/// `LivingEntity.baseTick` with the eyes under water (no bubble column): a passenger of a
/// vehicle in `#dismounts_underwater` gets off.
pub fn dismount_underwater(ents: &mut Entities, env: &mut Env<'_>, passenger: EntityId) {
    if let Some(v) = ents.vehicle_of(passenger)
        && ents.store.get(v).is_some_and(|e| {
            crate::effect::entity_in_tag(e.kind(), "minecraft:dismounts_underwater")
        })
    {
        stop_riding(ents, env, passenger);
    }
}

pub fn stop_riding(
    ents: &mut Entities,
    env: &mut Env<'_>,
    passenger: EntityId,
) -> Option<EntityId> {
    let vehicle = ents.vehicle_of(passenger)?;
    if !riding_event(ents, soulshale_abi::event::VEHICLE_EXIT, passenger, vehicle) {
        send_passengers(ents, env, vehicle);
        return None;
    }
    dismount(ents, env, passenger)
}

/// [`stop_riding`] where Vanilla does not let the passenger stay (its vehicle breaks): the
/// exit event cannot be cancelled.
fn dismount(ents: &mut Entities, env: &mut Env<'_>, passenger: EntityId) -> Option<EntityId> {
    let vehicle = ents.riding.remove(passenger)?;
    passenger_removed(ents, passenger);
    if ents
        .mob(vehicle)
        .is_some_and(|m| m.kind == Kind::HappyGhast)
    {
        crate::mob::fam::mount::ghast::passenger_removed(ents, env, vehicle);
    }
    if let Some(at) = ents.store.get(vehicle).map(|e| e.pos()) {
        let event = crate::level::game_event::events().entity_dismount;
        crate::survival::game_event(env.out, event, at, Some(passenger));
    }
    if let Some(mut e) = ents.store.get_mut(passenger) {
        e.set_flags(EntityFlags::PASSENGER, false);
    }
    if let Some(p) = ents.player_mut(passenger) {
        p.connection.movement.passenger = false;
    }
    crate::effect::living::send_vehicle_effects(ents, passenger, vehicle, false);
    send_passengers(ents, env, vehicle);
    crate::decoration::cushion::passenger_left(ents, env, vehicle);
    let alive = ents.store.contains(passenger);
    if alive && let Some(target) = dismount_location(ents, env, vehicle, passenger) {
        dismount_to(ents, env.hooks, passenger, target);
    }
    Some(vehicle)
}

/// `ejectPassengers` (a vehicle breaks or a rail ejects): the exit events cannot be
/// cancelled.
pub fn eject_passengers(ents: &mut Entities, env: &mut Env<'_>, vehicle: EntityId) {
    let list: Vec<EntityId> = ents.riding.passengers_of(vehicle).to_vec();
    for p in list.into_iter().rev() {
        riding_event(ents, soulshale_abi::event::VEHICLE_EXIT, p, vehicle);
        dismount(ents, env, p);
    }
}

/// `dismountTo`: players are teleported (a plugin may cancel or move it: Bukkit's
/// `PlayerTeleportEvent` with `DISMOUNT`), others placed.
fn dismount_to(
    ents: &mut Entities,
    hooks: &dyn crate::hooks::GameHooks,
    passenger: EntityId,
    target: Vec3,
) {
    let Some(e) = ents.store.get(passenger) else {
        return;
    };
    let mut rot = e.rot();
    let mut target = target;
    if ents.player(passenger).is_some() && hooks.wants(soulshale_abi::event::PLAYER_TELEPORT) {
        let to = crate::hooks::Place::looking(target, rot.y_rot, rot.x_rot);
        let Some(place) = crate::player::movement::teleport_event(
            Some(hooks),
            ents,
            passenger,
            soulshale_abi::teleport_cause::DISMOUNT,
            to,
        ) else {
            return;
        };
        if place.world.is_none() {
            target = place.vec();
            (rot.y_rot, rot.x_rot) = (place.yaw, place.pitch);
        }
    }
    let Some(e) = ents.store.get(passenger) else {
        return;
    };
    let velocity = e.velocity();
    let on_ground = e.flags().contains(EntityFlags::ON_GROUND);
    let mut body = crate::player::Body {
        pos: e.pos(),
        velocity,
        y_rot: rot.y_rot,
        x_rot: rot.x_rot,
        on_ground,
        horizontal_collision: false,
        fall_flying: false,
    };
    if let Some(p) = ents.player_mut(passenger) {
        let sink = std::sync::Arc::clone(&p.connection.sink);
        p.connection
            .movement
            .teleport(&mut body, target, rot.y_rot, rot.x_rot, sink.as_ref());
    }
    if let Some(mut e) = ents.store.get_mut(passenger) {
        e.set_pos(target);
        // `snapTo` / the player's teleport: `setOldPosAndRot`.
        e.set_old_pos();
        let old = e.as_ref().rot();
        if old.y_rot != rot.y_rot || old.x_rot != rot.x_rot {
            e.set_rot(rot);
        }
    }
}

/// The blocks of the survival environment as collision blocks (unloaded = air).
struct EnvBlocks<'a>(
    &'a dyn crate::survival::blocks::BlockAccess,
    Option<&'a crate::level::border::WorldBorder>,
);

impl physics::Blocks for EnvBlocks<'_> {
    fn state(&self, pos: BlockPos) -> soulshale_data::block::BlockState {
        self.0
            .block_state(pos)
            .unwrap_or(soulshale_data::block::BlockState::AIR)
    }

    fn border(&self) -> Option<&crate::level::border::WorldBorder> {
        self.1
    }
}

/// `BlockGetter.getBlockFloorHeight(pos)`.
fn block_floor_height(level: &dyn physics::Blocks, pos: BlockPos) -> f64 {
    let top = |p: BlockPos| {
        level
            .state(p)
            .collision_shape()
            .iter()
            .map(|b| b[4])
            .reduce(f64::max)
    };
    match top(pos) {
        Some(h) => h,
        None => match top(BlockPos::new(pos.x, pos.y - 1, pos.z)) {
            Some(h) if h >= 1.0 => h - 1.0,
            _ => f64::NEG_INFINITY,
        },
    }
}

fn floor_valid(h: f64) -> bool {
    h.is_finite() && h < 1.0
}

/// `DismountHelper.canDismountTo`: the passenger's box at `target` is free of blocks.
fn can_dismount_to(
    level: &dyn physics::Blocks,
    width: f64,
    height: f64,
    target: Vec3,
    scratch: &mut Vec<Aabb>,
) -> bool {
    let half = width / 2.0;
    let b = Aabb::new(
        target.x - half,
        target.y,
        target.z - half,
        target.x + half,
        target.y + height,
        target.z + half,
    );
    physics::no_collision(level, &b, scratch)
}

/// `getDismountLocationForPassenger`.
fn dismount_location(
    ents: &Entities,
    env: &Env<'_>,
    vehicle: EntityId,
    passenger: EntityId,
) -> Option<Vec3> {
    let v = ents.store.get(vehicle)?;
    let p = ents.store.get(passenger)?;
    let level = &EnvBlocks(env.blocks, env.border);
    let vpos = v.pos();
    let fallback = Vec3::new(vpos.x, v.aabb().max_y, vpos.z);
    let (pw, ph) = (f64::from(p.dims().width), f64::from(p.dims().height));
    let mut scratch = Vec::new();
    // `HappyGhast.getDismountLocationForPassenger`: always the top centre.
    if ents
        .mob(vehicle)
        .is_some_and(|m| m.kind == Kind::HappyGhast)
    {
        return Some(fallback);
    }
    if let Some(m) = ents.minecart(vehicle) {
        let flipped = m.flipped;
        if let Some(t) = minecart_dismount(ents, level, vehicle, passenger, flipped) {
            return Some(t);
        }
        return Some(fallback);
    }
    if ents.boat(vehicle).is_some() {
        // `getCollisionHorizontalEscapeVector(getBbWidth() * Mth.SQRT_OF_TWO, passengerWidth,
        // passengerYRot)`: the width product and the direction are floats (`Mth.sin`).
        let width = f64::from(v.dims().width * (std::f64::consts::SQRT_2 as f32));
        let d = (width + pw + f64::from(1.0e-5f32)) / 2.0;
        let a = f64::from(p.rot().y_rot * (std::f64::consts::PI / 180.0) as f32);
        let (xd, zd) = (
            f64::from(-soulshale_base::math::sin(a)),
            f64::from(soulshale_base::math::cos(a)),
        );
        let d2 = xd.abs().max(zd.abs());
        let (tx, tz) = (vpos.x + xd * d / d2, vpos.z + zd * d / d2);
        let target = BlockPos::containing(tx, v.aabb().max_y, tz);
        let below = BlockPos::new(target.x, target.y - 1, target.z);
        if !crate::mob::is_water(physics::Blocks::state(level, below)) {
            for pos in [target, below] {
                let h = block_floor_height(level, pos);
                if floor_valid(h) {
                    let t = Vec3::new(tx, f64::from(pos.y) + h, tz);
                    if can_dismount_to(level, pw, ph, t, &mut scratch) {
                        return Some(t);
                    }
                }
            }
        }
        return Some(fallback);
    }
    if ents.mob(vehicle).is_some_and(|m| {
        matches!(
            m.kind,
            Kind::Horse
                | Kind::Donkey
                | Kind::Mule
                | Kind::ZombieHorse
                | Kind::SkeletonHorse
                | Kind::Llama
                | Kind::TraderLlama
                | Kind::Camel
                | Kind::CamelHusk
        )
    }) {
        return Some(horse_dismount(ents, level, vehicle, passenger).unwrap_or(vpos));
    }
    if ents.mob(vehicle).is_some_and(|m| m.kind == Kind::Strider) {
        return Some(strider_dismount(ents, level, vehicle, passenger).unwrap_or(fallback));
    }
    // `LivingEntity.getDismountLocationForPassenger`: the blocks around the vehicle in
    // `DismountHelper.offsetsForDirection(getMotionDirection())` order.
    let yaw = f64::from(v.rot().y_rot);
    let dir = floor(yaw / 90.0 + 0.5) & 3;
    // `Direction.from2DDataValue`: south, west, north, east.
    let (dx, dz) = [(0, 1), (-1, 0), (0, -1), (1, 0)][usize::try_from(dir).unwrap_or(0)];
    // Clockwise of the direction.
    let (cx, cz) = (-dz, dx);
    let offsets = [
        (cx, cz),
        (-cx, -cz),
        (-dx + cx, -dz + cz),
        (-dx - cx, -dz - cz),
        (dx + cx, dz + cz),
        (dx - cx, dz - cz),
        (-dx, -dz),
        (dx, dz),
    ];
    let base = BlockPos::containing(vpos.x, vpos.y, vpos.z);
    for (ox, oz) in offsets {
        let pos = BlockPos::new(base.x + ox, base.y, base.z + oz);
        let h = block_floor_height(level, pos);
        if floor_valid(h) {
            let t = Vec3::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + h,
                f64::from(pos.z) + 0.5,
            );
            if can_dismount_to(level, pw, ph, t, &mut scratch) {
                return Some(t);
            }
        }
    }
    Some(fallback)
}

/// `AbstractHorse.getDismountLocationForPassenger`: beside the rider's main hand, then its
/// other hand (`getDismountLocationInDirection`); `None` falls back to the horse's position.
fn horse_dismount(
    ents: &Entities,
    level: &dyn physics::Blocks,
    vehicle: EntityId,
    passenger: EntityId,
) -> Option<Vec3> {
    let v = ents.store.get(vehicle)?;
    let p = ents.store.get(passenger)?;
    let right = match ents.player(passenger) {
        Some(pd) => pd.client.main_hand == crate::player::MainHand::Right,
        None => !ents.mob(passenger).is_some_and(|m| m.left_handed),
    };
    let (vw, pw) = (f64::from(v.dims().width), f64::from(p.dims().width));
    let (vpos, aabb, y_rot) = (v.pos(), v.aabb(), v.rot().y_rot);
    // `getDismountPoses` with their box sizes.
    let poses: Vec<(f64, f64)> = if ents.player(passenger).is_some() {
        vec![(0.6, 1.8), (0.6, 1.5), (0.6, 0.6)]
    } else {
        vec![(pw, f64::from(p.dims().height))]
    };
    let mut scratch = Vec::new();
    for main in [true, false] {
        let side = if right == main { 90.0 } else { -90.0 };
        // `getCollisionHorizontalEscapeVector(width, passengerWidth, yRot +- 90)`.
        let distance = (vw + pw + f64::from(1.0e-5_f32)) / 2.0;
        let a = f64::from((y_rot + side) * (std::f32::consts::PI / 180.0));
        let (xd, zd) = (-soulshale_base::math::sin(a), soulshale_base::math::cos(a));
        let scale = xd.abs().max(zd.abs());
        let (tx, tz) = (
            vpos.x + f64::from(xd) * distance / f64::from(scale),
            vpos.z + f64::from(zd) * distance / f64::from(scale),
        );
        let limit = aabb.max_y + 0.75;
        for &(width, height) in &poses {
            let mut pos = BlockPos::containing(tx, aabb.min_y, tz);
            loop {
                let h = block_floor_height(level, pos);
                if f64::from(pos.y) + h > limit {
                    break;
                }
                if floor_valid(h) {
                    let t = Vec3::new(tx, f64::from(pos.y) + h, tz);
                    if can_dismount_to(level, width, height, t, &mut scratch) {
                        return Some(t);
                    }
                }
                pos = BlockPos::new(pos.x, pos.y + 1, pos.z);
                // `do { ... } while (!(y < limit))` as Vanilla has it.
                if f64::from(pos.y) < limit {
                    break;
                }
            }
        }
    }
    None
}

/// `Strider.getDismountLocationForPassenger`: the blocks from the strider's top down to half a
/// block below it, towards the rider's yaw and 22.5 and 45 degrees to each side, that hold
/// no lava, for each pose the passenger can take; `None` falls back to the strider's top.
fn strider_dismount(
    ents: &Entities,
    level: &dyn physics::Blocks,
    vehicle: EntityId,
    passenger: EntityId,
) -> Option<Vec3> {
    let v = ents.store.get(vehicle)?;
    let p = ents.store.get(passenger)?;
    let (vw, pw) = (v.dims().width, p.dims().width);
    let (vpos, aabb, y_rot) = (v.pos(), v.aabb(), p.rot().y_rot);
    let (top, bottom) = (aabb.max_y, aabb.min_y - 0.5);
    let mut targets: Vec<BlockPos> = Vec::new();
    for offset in [0.0_f32, -22.5, 22.5, -45.0, 45.0] {
        // `getCollisionHorizontalEscapeVector(width, passengerWidth, yRot)`.
        let distance = (f64::from(vw) + f64::from(pw) + f64::from(1.0e-5_f32)) / 2.0;
        let a = f64::from((y_rot + offset) * (std::f32::consts::PI / 180.0));
        let (xd, zd) = (-soulshale_base::math::sin(a), soulshale_base::math::cos(a));
        let scale = xd.abs().max(zd.abs());
        let mut pos = BlockPos::containing(
            vpos.x + f64::from(xd) * distance / f64::from(scale),
            top,
            vpos.z + f64::from(zd) * distance / f64::from(scale),
        );
        let mut y = top;
        while y > bottom {
            if !targets.contains(&pos) {
                targets.push(pos);
            }
            pos = BlockPos::new(pos.x, pos.y - 1, pos.z);
            y -= 1.0;
        }
    }
    // `getDismountPoses` with their box sizes.
    let poses: Vec<(f64, f64)> = if ents.player(passenger).is_some() {
        vec![(0.6, 1.8), (0.6, 1.5), (0.6, 0.6)]
    } else {
        vec![(f64::from(pw), f64::from(p.dims().height))]
    };
    let mut scratch = Vec::new();
    for pos in targets {
        if crate::mob::is_lava(physics::Blocks::state(level, pos)) {
            continue;
        }
        let h = block_floor_height(level, pos);
        if !floor_valid(h) {
            continue;
        }
        let t = Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + h,
            f64::from(pos.z) + 0.5,
        );
        for &(width, height) in &poses {
            if can_dismount_to(level, width, height, t, &mut scratch) {
                return Some(t);
            }
        }
    }
    None
}

/// `AbstractMinecart.getDismountLocationForPassenger`: the blocks beside the minecart's
/// direction of travel, at its height, one up and one down, for each pose the passenger can
/// take.
fn minecart_dismount(
    ents: &Entities,
    level: &dyn physics::Blocks,
    vehicle: EntityId,
    passenger: EntityId,
    flipped: bool,
) -> Option<Vec3> {
    let v = ents.store.get(vehicle)?;
    let p = ents.store.get(passenger)?;
    // `getMotionDirection`: the clockwise of the facing (of its opposite when flipped).
    let yaw = f64::from(v.rot().y_rot);
    let mut dir = (floor(yaw / 90.0 + 0.5) & 3) as usize;
    if flipped {
        dir = (dir + 2) & 3;
    }
    // `Direction.from2DDataValue`: south, west, north, east; clockwise is the next one.
    const STEPS: [(i32, i32); 4] = [(0, 1), (-1, 0), (0, -1), (1, 0)];
    let (dx, dz) = STEPS[(dir + 1) & 3];
    // `DismountHelper.offsetsForDirection(forward)`.
    let (rx, rz) = (-dz, dx);
    let (lx, lz) = (-rx, -rz);
    let (bx, bz) = (-dx, -dz);
    let offsets = [
        (rx, rz),
        (lx, lz),
        (bx + rx, bz + rz),
        (bx + lx, bz + lz),
        (dx + rx, dz + rz),
        (dx + lx, dz + lz),
        (bx, bz),
        (dx, dz),
    ];
    let base = BlockPos::containing(v.pos().x, v.pos().y, v.pos().z);
    // `getDismountPoses` with their heights (`POSE_DISMOUNT_HEIGHTS`).
    const ALL: &[i32] = &[0, 1, -1];
    let poses: Vec<(f64, f64, &[i32])> = if ents.player(passenger).is_some() {
        vec![(0.6, 1.8, ALL), (0.6, 1.5, ALL), (0.6, 0.6, &[0, 1])]
    } else {
        let d = p.dims();
        vec![(f64::from(d.width), f64::from(d.height), ALL)]
    };
    let mut scratch = Vec::new();
    for (width, height, heights) in poses {
        let reach = width.min(1.0);
        for &oy in heights {
            for &(ox, oz) in &offsets {
                let pos = BlockPos::new(base.x + ox, base.y + oy, base.z + oz);
                let h = block_floor_height(level, pos);
                if !floor_valid(h) {
                    continue;
                }
                let t = Vec3::new(
                    f64::from(pos.x) + 0.5,
                    f64::from(pos.y) + h,
                    f64::from(pos.z) + 0.5,
                );
                if can_dismount_to(level, reach, height, t, &mut scratch) {
                    return Some(t);
                }
            }
        }
    }
    None
}

/// `instanceof Animal`: the entity types whose class extends `Animal` (not villagers, golems,
/// fish, bats, allays or armor stands).
fn is_animal(kind: soulshale_data::entity::EntityTypeId) -> bool {
    matches!(
        kind.name().strip_prefix("minecraft:").unwrap_or(""),
        "armadillo"
            | "axolotl"
            | "bee"
            | "camel"
            | "camel_husk"
            | "cat"
            | "chicken"
            | "cow"
            | "donkey"
            | "fox"
            | "frog"
            | "goat"
            | "happy_ghast"
            | "hoglin"
            | "horse"
            | "llama"
            | "mooshroom"
            | "mule"
            | "nautilus"
            | "ocelot"
            | "panda"
            | "parrot"
            | "pig"
            | "polar_bear"
            | "rabbit"
            | "sheep"
            | "skeleton_horse"
            | "sniffer"
            | "strider"
            | "trader_llama"
            | "turtle"
            | "wolf"
            | "zombie_horse"
            | "zombie_nautilus"
    )
}

/// `positionRider` of every passenger of `vehicle`.
pub fn position_riders_of(ents: &mut Entities, vehicle: EntityId) {
    position_riders(ents, vehicle, None);
}

/// `vehicle.positionRider(passenger)` of one passenger (`Entity.rideTick`).
pub fn position_rider(ents: &mut Entities, vehicle: EntityId, passenger: EntityId) {
    position_riders(ents, vehicle, Some(passenger));
}

/// `positionRider` of the passengers of `vehicle` (only `only` when given).
fn position_riders(ents: &mut Entities, vehicle: EntityId, only: Option<EntityId>) {
    let list: Vec<EntityId> = ents.riding.passengers_of(vehicle).to_vec();
    let Some(v) = ents.store.get(vehicle) else {
        return;
    };
    let vpos = v.pos();
    let y_rot = v.rot().y_rot;
    let height = v.dims().height;
    let v_width = v.dims().width;
    let count = list.len();
    let now = ents.game_time;
    // `AbstractHorse.positionRider`: living passengers turn their body with the horse.
    let horse_body_rot = ents
        .mob(vehicle)
        .and_then(|m| m.kind.is_abstract_horse().then_some(m.y_body_rot));
    let boat = ents
        .boat(vehicle)
        .map(|b| (b.delta_rotation, b.kind.max_passengers()));
    for (i, &p) in list.iter().enumerate() {
        if only.is_some_and(|o| o != p) {
            continue;
        }
        let attach = if let Some(b) = ents.boat(vehicle) {
            let animal = ents.store.get(p).is_some_and(|e| is_animal(e.kind()));
            crate::vehicle::passenger_offset(b, y_rot, count, i, animal)
        } else if ents.minecart(vehicle).is_some() {
            Vec3::new(0.0, crate::minecart::passenger_height(ents, p), 0.0)
        } else if let Some(m) = ents.mob(vehicle) {
            // `getScale() * getAgeScale()`.
            let attr = crate::effect::attribute_map::scale_of(&m.effects.modifiers);
            let scale = attr as f32 * age_scale(m);
            if matches!(m.kind, Kind::Camel | Kind::CamelHusk) {
                let animal = ents.store.get(p).is_some_and(|e| is_animal(e.kind()));
                let point = camel_passenger_point(m, i, count, animal, height, scale, now);
                turn_point(point, y_rot)
            } else if let Some(size) = crate::mob::fam::undead::cubes::cube_size(m) {
                // `AbstractCubeMob.getPassengerAttachmentPoint`.
                Vec3::new(
                    0.0,
                    f64::from(height) - 0.015_625 * f64::from(size) * f64::from(scale),
                    0.0,
                )
            } else {
                let base = turn_point(mob_passenger_point(m, i, height), y_rot);
                if crate::mob::fam::companion::is_horse(m.kind) {
                    base + crate::mob::fam::companion::horse::rearing_offset(m, y_rot, scale)
                } else {
                    base
                }
            }
        } else {
            Vec3::new(0.0, f64::from(height), 0.0)
        };
        let target = vpos + attach - Vec3::new(0.0, vehicle_attachment(ents, p, v_width), 0.0);
        if let Some(mut e) = ents.store.get_mut(p) {
            e.set_pos(target);
        }
        if let Some((delta, max)) = boat {
            boat_turn_mob(ents, p, y_rot, delta, count == max);
        }
        if let Some(rot) = horse_body_rot {
            if let Some(m) = ents.mob_mut(p) {
                m.y_body_rot = rot;
            } else if let Some(pl) = ents.player_mut(p) {
                pl.survival.y_body_rot = rot;
            }
        }
    }
}

/// `AbstractBoat.positionRider` for a mob passenger (players turn on their client): unless it
/// is in `#can_turn_in_boats` it turns with the boat (`deltaRotation`), then `clampRotation`
/// faces its body and yaw where the boat looks (an animal in a full boat sideways, by the
/// parity of its id) and `clampHeadRotationToBody`.
fn boat_turn_mob(ents: &mut Entities, p: EntityId, boat_y_rot: f32, delta: f32, full: bool) {
    let Some(e) = ents.store.get(p) else {
        return;
    };
    let kind = e.kind();
    if ents.mob(p).is_none() || crate::effect::entity_in_tag(kind, "minecraft:can_turn_in_boats") {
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

/// Places the passengers of every vehicle after the vehicles moved (`rideTick`): from the
/// lowest vehicle up (`tickPassenger` places a passenger before its own passengers), so a
/// stack of riders sits on where its vehicles are now.
pub fn position_all_riders(ents: &mut Entities) {
    if ents.riding.is_empty() {
        return;
    }
    let vehicles = ents.riding.vehicles();
    let mut stack: Vec<EntityId> = vehicles
        .iter()
        .rev()
        .copied()
        .filter(|&v| ents.riding.vehicle_of(v).is_none())
        .collect();
    while let Some(v) = stack.pop() {
        position_riders_of(ents, v);
        stack.extend(ents.riding.passengers_of(v).iter().rev().copied());
    }
}

/// What the entity tick walk asks the world loop to do next ([`TickWalk::next`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Walk {
    /// Tick this entity: on its own (`tickNonPassenger`) or as a passenger (`rideTick`, its
    /// vehicle places it right after).
    Tick { id: EntityId, passenger: bool },
    /// `stopRiding` of this entity, then go on.
    StopRiding(EntityId),
}

#[derive(Clone, Copy, Debug)]
enum Step {
    /// An entity of the tick order.
    Root(EntityId),
    /// A root whose vehicle is gone: it ticks on its own after `stopRiding`.
    Alone(EntityId),
    /// `tickPassenger(vehicle, id)`.
    Passenger { id: EntityId, vehicle: EntityId },
    /// After the passenger's tick: `getVehicle().positionRider(this)`, from `before` for the
    /// riding statistics of a player.
    Position { id: EntityId, before: Vec3 },
    /// `for (Entity passenger : entity.getPassengers())`: the list after the entity ticked.
    Passengers(EntityId),
}

/// `ServerLevel`'s entity walk: `entityTickList.forEach` over the tick order skips the
/// passengers of a vehicle that is there (one whose vehicle is gone gets off and ticks on its
/// own); after each entity its passengers tick (`tickPassenger`, recursively: the leave
/// check, only players and entities of the tick list, `rideTick`, then `positionRider`).
/// So an entity that boards a vehicle later in the list ticks twice in that tick.
/// Passengers belong to the tile of their root vehicle. The steps live in one reused stack.
#[derive(Debug, Default)]
pub struct TickWalk {
    stack: Vec<Step>,
}

impl TickWalk {
    /// The next thing to do, `None` when the walk is through.
    pub fn next(&mut self, ents: &mut Entities, cursor: &mut TickCursor) -> Option<Walk> {
        loop {
            let step = match self.stack.pop() {
                Some(s) => s,
                None => Step::Root(ents.store.next_to_tick(cursor)?),
            };
            match step {
                Step::Root(id) => {
                    // While nobody rides there is no lookup (the entity may still take a
                    // passenger in its tick).
                    if !ents.riding.is_empty()
                        && let Some(v) = ents.riding.vehicle_of(id)
                    {
                        if ents.store.contains(v) {
                            continue;
                        }
                        self.stack.push(Step::Alone(id));
                        return Some(Walk::StopRiding(id));
                    }
                    self.stack.push(Step::Passengers(id));
                    return Some(Walk::Tick {
                        id,
                        passenger: false,
                    });
                }
                Step::Alone(id) => {
                    self.stack.push(Step::Passengers(id));
                    return Some(Walk::Tick {
                        id,
                        passenger: false,
                    });
                }
                Step::Passenger { id, vehicle } => {
                    if !ents.store.contains(id) {
                        continue;
                    }
                    if ents.riding.vehicle_of(id) != Some(vehicle) {
                        if ents.riding.vehicle_of(id).is_some() {
                            return Some(Walk::StopRiding(id));
                        }
                        continue;
                    }
                    let player = ents.player(id);
                    if player.is_none() && !ents.store.is_ticking(id) {
                        continue;
                    }
                    // `Player.rideTick`: `wantsToStopRiding` (sneak held) gets off instead.
                    if player.is_some_and(|p| p.connection.vehicle.input.shift) {
                        self.stack.push(Step::Passengers(id));
                        return Some(Walk::StopRiding(id));
                    }
                    let before = ents.store.get(id).map_or(Vec3::ZERO, |e| e.pos());
                    self.stack.push(Step::Passengers(id));
                    self.stack.push(Step::Position { id, before });
                    return Some(Walk::Tick {
                        id,
                        passenger: true,
                    });
                }
                Step::Position { id, before } => {
                    if let Some(v) = ents.riding.vehicle_of(id) {
                        position_rider(ents, v, id);
                        if ents.player(id).is_some() {
                            riding_statistics(ents, id, v, before);
                        }
                    }
                }
                Step::Passengers(v) => {
                    if ents.riding.is_empty() {
                        continue;
                    }
                    self.stack.extend(
                        ents.riding
                            .passengers_of(v)
                            .iter()
                            .rev()
                            .map(|&id| Step::Passenger { id, vehicle: v }),
                    );
                }
            }
        }
    }
}

/// `ServerPlayer.checkRidingStatistics` of a player that rode `vehicle` from `before`.
fn riding_statistics(ents: &mut Entities, id: EntityId, vehicle: EntityId, before: Vec3) {
    let Some(after) = ents.store.get(id).map(|e| e.pos()) else {
        return;
    };
    let (dx, dy, dz) = (after.x - before.x, after.y - before.y, after.z - before.z);
    // `didNotMove`.
    if dx == 0.0 && dy == 0.0 && dz == 0.0 {
        return;
    }
    if let Some(stat) = riding_stat(ents, vehicle)
        && let Some(p) = ents.player_mut(id)
    {
        // `Math.round((float)Math.sqrt(...) * 100.0F)`.
        #[allow(clippy::as_conversions, reason = "Java's primitive cast")]
        let cm = (((dx * dx + dy * dy + dz * dz).sqrt() as f32) * 100.0).round() as i32;
        p.stats.award(stat, cm);
    }
}

/// The distance statistic of riding `vehicle`.
fn riding_stat(ents: &Entities, vehicle: EntityId) -> Option<crate::stats::Stat> {
    use crate::stats::custom;
    if ents.minecart(vehicle).is_some() {
        return Some(custom::MINECART_ONE_CM);
    }
    if ents.boat(vehicle).is_some() {
        return Some(custom::BOAT_ONE_CM);
    }
    Some(match ents.mob(vehicle)?.kind {
        Kind::Pig => custom::PIG_ONE_CM,
        Kind::Horse
        | Kind::Donkey
        | Kind::Mule
        | Kind::SkeletonHorse
        | Kind::ZombieHorse
        | Kind::Llama
        | Kind::TraderLlama
        | Kind::Camel
        | Kind::CamelHusk => custom::HORSE_ONE_CM,
        Kind::Strider => custom::STRIDER_ONE_CM,
        Kind::HappyGhast => custom::HAPPY_GHAST_ONE_CM,
        Kind::Nautilus | Kind::ZombieNautilus => custom::NAUTILUS_ONE_CM,
        _ => return None,
    })
}

/// Whether `player` controls `vehicle` (the first passenger of a boat or a saddled pig).
pub fn controls(ents: &Entities, player: EntityId, vehicle: EntityId) -> bool {
    if ents.riding.passengers_of(vehicle).first() != Some(&player) {
        return false;
    }
    if ents.boat(vehicle).is_some() {
        return true;
    }
    if crate::mob::fam::rider_controls(ents, player, vehicle) {
        return true;
    }
    ents.mob(vehicle).is_some_and(|m| {
        (m.saddled && m.kind == Kind::Pig && holds_carrot_on_a_stick(ents, player))
            || (m.kind == Kind::Strider
                && !m
                    .equipment
                    .get(crate::item::EquipmentSlot::Saddle)
                    .is_empty()
                && holds_item(
                    ents,
                    player,
                    soulshale_data::item::ids::WARPED_FUNGUS_ON_A_STICK.0,
                ))
            || (m.kind.family() != crate::mob::Family::Classic
                && crate::mob::fam::rider_controls_mob(m))
    })
}

/// Whether a player holds `item` in either hand.
fn holds_item(ents: &Entities, player: EntityId, item: u16) -> bool {
    let Some(p) = ents.player(player) else {
        return false;
    };
    [
        crate::item::EquipmentSlot::MainHand,
        crate::item::EquipmentSlot::OffHand,
    ]
    .iter()
    .any(|&s| p.inventory.equipment(s).item == item)
}

/// `Pig.getControllingPassenger`: the player holds a carrot on a stick in either hand.
fn holds_carrot_on_a_stick(ents: &Entities, player: EntityId) -> bool {
    let Some(p) = ents.player(player) else {
        return false;
    };
    let id = soulshale_data::item::ids::CARROT_ON_A_STICK.0;
    [
        crate::item::EquipmentSlot::MainHand,
        crate::item::EquipmentSlot::OffHand,
    ]
    .iter()
    .any(|&s| p.inventory.equipment(s).item == id)
}

/// `FoodOnAStickItem.use`: the pig (carrot on a stick) or strider (warped fungus on a stick)
/// the player steers gets a boost; the stick loses 7 (carrot) or 1 (fungus) durability and
/// turns into a fishing rod when it breaks.
pub fn boost(
    ents: &mut Entities,
    env: &mut Env<'_>,
    player: EntityId,
    stack: &mut crate::item::ItemStack,
    creative: bool,
    hand: soulshale_protocol::packets::play::serverbound::Hand,
) -> bool {
    let Some(vehicle) = ents.vehicle_of(player) else {
        return false;
    };
    if !controls(ents, player, vehicle) {
        return false;
    }
    let Some(m) = ents.mob_mut(vehicle) else {
        return false;
    };
    // `vehicle.is(canInteractWith)` and `consumeItemDamage`.
    let fungus = stack.item == soulshale_data::item::ids::WARPED_FUNGUS_ON_A_STICK.0;
    let wanted = if fungus { Kind::Strider } else { Kind::Pig };
    if m.kind != wanted || m.boosting {
        return false;
    }
    let cost = if fungus { 1 } else { 7 };
    m.boosting = true;
    m.boost_time = 0;
    m.boost_total = m.random.next_int_bounded(841) + 140;
    if let Some(mut e) = ents.store.get_mut(vehicle) {
        e.mark_data_dirty();
    }
    if creative {
        return true;
    }
    let owner = crate::gameplay_events::ItemOwner::of(ents, env.hooks, env.hook_world, player);
    let n = crate::durability::change_by(stack, cost, false, env.random, owner);
    if n == 0 {
        return true;
    }
    let d = crate::item::damage(stack) + n;
    if n > 0
        && let Some(p) = ents.player_mut(player)
    {
        // `applyDamage`: `ITEM_DURABILITY_CHANGED`, and `ITEM_BROKEN` when it breaks.
        p.advancements
            .trigger_with(TriggerKind::ITEM_DURABILITY_CHANGED, || {
                Event::ItemDurabilityChanged(stack.clone(), d)
            });
        if d >= crate::item::max_damage(stack) {
            p.stats.award(
                crate::stats::Stat::of(crate::stats::StatType::Broken, stack.item),
                1,
            );
        }
    }
    if crate::gameplay_events::apply_damage(owner, stack, |s| d >= crate::item::max_damage(s)) {
        // `onEquippedItemBroken`.
        let slot = match hand {
            soulshale_protocol::packets::play::serverbound::Hand::MainHand => {
                crate::item::EquipmentSlot::MainHand
            }
            soulshale_protocol::packets::play::serverbound::Hand::OffHand => {
                crate::item::EquipmentSlot::OffHand
            }
        };
        crate::durability::broken_in_env(ents, env, player, slot);
        // `hurtAndConvertOnBreak(cost, FISHING_ROD)`: the components stay, the damage resets.
        let mut rod = stack.clone();
        rod.item = soulshale_data::item::ids::FISHING_ROD.0;
        rod.count = 1;
        crate::item::set_damage(&mut rod, 0);
        *stack = rod;
    } else {
        crate::item::set_damage(stack, d);
    }
    true
}

/// `player_command` `START_RIDING_JUMP`: the jump of a mount the player rides
/// (`PlayerRideableJumping.handleStartJump`).
pub fn riding_jump(ents: &mut Entities, env: &mut Env<'_>, player: EntityId, strength: i32) {
    let Some(vehicle) = ents.vehicle_of(player) else {
        return;
    };
    if strength > 0 {
        crate::mob::fam::rider_jump(ents, env, vehicle, strength);
    }
}
