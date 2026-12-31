//! `/tp` and `/teleport` (`net.minecraft.server.commands.TeleportCommand`), also into other worlds.
//!
//! In Vanilla whoever is teleported is in the new world when the command returns. A player's way
//! there needs both worlds whole, which no command has. So a command that may send somebody away
//! asks ([`crate::asked`]): everyone on the way holds its execution, which reports and goes on
//! with its next line once all arrived.

#![allow(
    clippy::cast_possible_truncation,
    reason = "Vanilla's numeric casts: `as` truncates, saturates and rounds like Java's primitive conversions"
)]

use soulshale_abi::events::teleport_cause;
use soulshale_base::{Vec3, math::wrap_degrees_f};
use soulshale_command::Parsed;
use soulshale_command::coords::Coordinates;
use soulshale_command::error::CommandError;
use soulshale_command::selector::EntitySelector;
use soulshale_protocol::text::{Arg, Component};

use crate::asked::{self, Reply};
use crate::exec::{
    Destination, format_double, in_spawnable_bounds, resolve_position, teleport_local,
};
use crate::source::CommandSource;
use crate::syntax::CommandId;
use crate::{Env, Parts, WorldId, handover, select, select::Target};

/// Whether `command` teleports.
pub(crate) fn teleports(command: CommandId) -> bool {
    matches!(
        command,
        CommandId::TeleportToLocation
            | CommandId::TeleportToEntity
            | CommandId::TeleportTargetsToLocation
            | CommandId::TeleportTargetsToEntity
            | CommandId::SpreadPlayers
    )
}

/// Whether the command may send somebody into another world who is not there at once. Most
/// teleports stay in the world of their source, which is seen without selecting anybody.
pub(crate) fn may_send_away(
    parsed: &Parsed<CommandId>,
    source: &CommandSource,
    env: &Env<'_>,
) -> bool {
    if !teleports(parsed.command) {
        return false;
    }
    let targets = parsed.args.selector("targets");
    // A handler may send a player anywhere.
    let itself = targets.is_none_or(|s| s.current_entity);
    let players = !itself || source.entity.as_ref().is_some_and(|own| own.is_player());
    if players && (env.frame).wants_event(soulshale_abi::events::event::PLAYER_TELEPORT) {
        return true;
    }
    let own = source.entity.as_ref().is_some_and(|own| {
        env.level_ref(source.world)
            .is_some_and(|level| select::find_uuid(&level.entities, own.uuid).is_some())
    });
    let here = |s: &EntitySelector| s.world_limited || s.current_entity && own;
    let destination = parsed.args.selector("destination");
    if targets.map_or(own, here) && destination.is_none_or(here) {
        return false;
    }
    // Entities besides players are found in the worlds at hand only.
    let entities = |s: Option<&EntitySelector>| s.is_some_and(|s| s.includes_entities);
    let mut others = env.global.world.dimensions.worlds();
    let players = &env.global.roster.players;
    (entities(targets) || entities(destination)) && others.any(|w| w != source.world && env.has(w))
        || players.last_world(|p| p.world != source.world).is_some()
}

/// `TeleportCommand.getRelatives`.
fn relatives(coordinates: &Coordinates, rotation: Option<&Coordinates>) -> i32 {
    use soulshale_protocol::packets::play::clientbound::relative;
    let mut bits = 0;
    if let Coordinates::World([x, y, z]) = coordinates {
        for (c, pos, delta) in [
            (x, relative::X, relative::DELTA_X),
            (y, relative::Y, relative::DELTA_Y),
            (z, relative::Z, relative::DELTA_Z),
        ] {
            if c.relative {
                bits |= pos | delta;
            }
        }
    }
    match rotation {
        None => bits |= relative::Y_ROT | relative::X_ROT,
        Some(Coordinates::World([x_rot, y_rot, _])) => {
            if y_rot.relative {
                bits |= relative::Y_ROT;
            }
            if x_rot.relative {
                bits |= relative::X_ROT;
            }
        }
        Some(Coordinates::Local(_)) => {}
    }
    bits
}

/// `TeleportCommand.teleportToEntity` / `teleportToPos`. The destination is in the source's
/// world, or the destination entity's.
pub fn teleport(
    source: &CommandSource,
    env: &mut Env<'_>,
    targets: &[Target],
    destination: &Destination,
) -> Result<i32, CommandError> {
    let count = i32::try_from(targets.len()).unwrap_or(i32::MAX);
    let (coordinates, rotation) = match destination {
        Destination::Entity(to) => {
            teleport_to_entity(env, source, targets, to)?;
            return Ok(count);
        }
        Destination::Position {
            coordinates,
            rotation,
        } => (coordinates, rotation),
    };
    let global = env.global;
    let hold = asked::reply(source);
    let pos = resolve_position(source, coordinates);
    let rot = rotation.as_ref().map(|r| match r {
        Coordinates::World([x, y, _]) => (
            y.get(f64::from(source.rot.0)) as f32,
            x.get(f64::from(source.rot.1)) as f32,
        ),
        Coordinates::Local(_) => source.rot,
    });
    let bits = relatives(coordinates, rotation.as_ref());
    for target in targets {
        go(env, target, source.world, pos, rot, bits, hold.as_ref())?;
    }
    if !source.silent {
        let coords = [pos.x, pos.y, pos.z].map(|v| Arg::String(format_double(v)));
        let (key, first) = match targets {
            [one] => (
                "commands.teleport.success.location.single",
                Arg::from(one.display(global)),
            ),
            _ => (
                "commands.teleport.success.location.multiple",
                Arg::Int(count),
            ),
        };
        let args = std::iter::once(first).chain(coords).collect();
        asked::moved(source, global, Component::translatable_args(key, args));
    }
    Ok(count)
}

/// `tp` to the entity `to`. Where its world is not at hand, its place is read there, and the
/// targets go from there.
fn teleport_to_entity(
    env: &mut Env<'_>,
    source: &CommandSource,
    targets: &[Target],
    to: &Target,
) -> Result<(), CommandError> {
    let global = env.global;
    // Like Vanilla's feedback supplier: a silent source never builds the message.
    let message = (!source.silent).then(|| match targets {
        [one] => Component::translatable(
            "commands.teleport.success.entity.single",
            vec![one.display(global), to.display(global)],
        ),
        _ => Component::translatable_args(
            "commands.teleport.success.entity.multiple",
            vec![
                Arg::Int(i32::try_from(targets.len()).unwrap_or(i32::MAX)),
                Arg::from(to.display(global)),
            ],
        ),
    });
    let hold = asked::reply(source);
    if let Some((pos, y_rot, x_rot)) = to.place {
        let (world, rot) = (env.world, Some((y_rot, x_rot)));
        for target in targets {
            go(env, target, world, pos, rot, 0, hold.as_ref())?;
        }
        if let Some(message) = message {
            asked::moved(source, global, message);
        }
        return Ok(());
    }
    let (uuid, world) = (to.uuid, to.world);
    let (source, targets) = (source.clone(), targets.to_vec());
    handover::at_or_in(env, world, move |env| {
        let entities = &env.level.entities;
        let place = select::find_uuid(entities, uuid)
            .and_then(|id| entities.store.get(id))
            .map(|e| (e.pos(), e.rot()));
        let gone = || CommandError::new("commands.teleport.invalidPosition", vec![]);
        let went = place.ok_or_else(gone).and_then(|(pos, rot)| {
            let rot = Some((rot.y_rot, rot.x_rot));
            targets.iter().try_for_each(|target| {
                let mut target = target.clone();
                target.entity = select::find_uuid(&env.level.entities, target.uuid);
                go(env, &target, world, pos, rot, 0, hold.as_ref())
            })
        });
        match (went, message) {
            (Ok(()), Some(message)) => asked::moved(&source, env.global, message),
            (Ok(()), None) => {}
            (Err(e), _) => match &hold {
                Some(hold) => hold.fail(e),
                None => source.send_failure(env.global, crate::error_message(&e)),
            },
        }
    });
    Ok(())
}

/// `TeleportCommand.performTeleport`: `target` goes to `pos` in `world`, with its own rotation
/// for `None`; `hold` waits for one that is on its way when this returns.
pub(crate) fn go(
    env: &mut Env<'_>,
    target: &Target,
    world: WorldId,
    pos: Vec3,
    rotation: Option<(f32, f32)>,
    relatives: i32,
    hold: Option<&Reply>,
) -> Result<(), CommandError> {
    let cause = teleport_cause::COMMAND;
    if target.entity.is_some() {
        let (y_rot, x_rot) = rotation
            .or_else(|| target.place.map(|(_, y, x)| (y, x)))
            .unwrap_or_default();
        return teleport_local(
            env.level, env.global, env.frame, target, pos, relatives, y_rot, x_rot, cause, hold,
        );
    }
    if !in_spawnable_bounds(pos) {
        return Err(CommandError::new(
            "commands.teleport.invalidPosition",
            vec![],
        ));
    }
    if !move_now(env, target, world, pos, rotation, relatives) {
        move_to_world(
            env.global,
            env.frame,
            target,
            world,
            pos,
            rotation,
            relatives,
            Some(cause),
            hold,
        );
    }
    Ok(())
}

/// Moves a target of another world than the command's to `world` at once
/// (`Entity.teleportTo(level, ...)`), when it is not a player, nothing rides it and both levels
/// are at hand: whether it did.
fn move_now(
    env: &mut super::Env<'_>,
    target: &Target,
    world: WorldId,
    pos: Vec3,
    rotation: Option<(f32, f32)>,
    relatives: i32,
) -> bool {
    // The destination must take the entity once it left its world: a level in use now (the
    // command runs inside a plugin call on it) moves it on the destination's thread instead.
    // What rides it needs both worlds whole (`move_to_world`).
    let free = !target.is_player() && target.world != world && !super::select::ridden(env, target);
    if !free || env.in_level(world, |_| ()).is_none() {
        return false;
    }
    let frame = env.frame;
    let taken = env.in_level(target.world, |level| {
        let id = super::select::find_uuid(&level.entities, target.uuid)?;
        let rot = level.entities.store.get(id).map(|e| e.rot())?;
        let (y_rot, x_rot) = rotation.unwrap_or((rot.y_rot, rot.x_rot));
        frame.take_entity(
            level,
            id,
            pos,
            wrap_degrees_f(y_rot),
            wrap_degrees_f(x_rot),
            relatives,
        )
    });
    let Some(taken) = taken else {
        return false;
    };
    let mut nbt = taken;
    if nbt.is_some() {
        env.in_level(world, |level| {
            if let Some(nbt) = nbt.take() {
                frame.load_moved(level, nbt);
            }
        });
    }
    // Never lost: should the destination be in use after all, it takes the entity on its thread.
    if let Some(nbt) = nbt {
        frame.run_in_world(world, move |w| {
            let frame = w.frame().arc();
            frame.load_moved(w.level_mut(), nbt);
        });
    }
    true
}

/// Moves a target of another world than the command's to `world` on the target's world
/// thread (`Entity.teleportTo(level, ...)`). A player fires the plugins' teleport event with
/// `cause` there (`None`: it already did). `relatives`: the axes along which it keeps its motion.
/// `hold` waits until it arrived, or stays.
#[allow(clippy::too_many_arguments, reason = "the parts of one teleport")]
pub fn move_to_world(
    global: &Parts<'_>,
    frame: &dyn crate::CommandFrame,
    target: &Target,
    world: WorldId,
    pos: Vec3,
    rotation: Option<(f32, f32)>,
    relatives: i32,
    cause: Option<u32>,
    hold: Option<&Reply>,
) {
    let dims = global.world.dimensions.clone();
    let generation = dims.generation(world);
    let (uuid, hold) = (target.uuid, hold.cloned());
    // One that changed worlds first is followed.
    frame.change_in_world(target.world, uuid, move |w| {
        if !dims.is_loaded(world) || dims.generation(world) != generation {
            return;
        }
        if w.id() != world {
            w.teleport_to_world(uuid, world, pos, rotation, relatives, cause, hold);
            return;
        }
        let entities = w.entities();
        let there = select::find_uuid(entities, uuid)
            .and_then(|id| crate::local_target(entities, world, id));
        let Some(there) = there else {
            return;
        };
        let (y_rot, x_rot) = rotation
            .or_else(|| there.place.map(|(_, y, x)| (y, x)))
            .unwrap_or_default();
        let cause = cause.unwrap_or(teleport_cause::COMMAND);
        let frame = w.frame().arc();
        let (level, parts) = (w.level_mut(), frame.parts());
        let _ = teleport_local(
            level,
            &parts,
            &*frame,
            &there,
            pos,
            relatives,
            y_rot,
            x_rot,
            cause,
            hold.as_ref(),
        );
    });
}
