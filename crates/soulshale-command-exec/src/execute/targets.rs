//! The `execute` modifiers that use another entity's place or relation (`at`, `positioned as`,
//! `rotated as`, `facing entity`, `on`), here or in the entity's world.

use soulshale_base::Vec3;
use soulshale_command::Args;
use soulshale_command::error::CommandError;
use soulshale_command::values::Anchor;
use soulshale_world::entity::EntityId;

use super::{facing, selector, with_entity};
use crate::select::{self, Target};
use crate::source::CommandSource;
use crate::syntax::{ExecuteOp, Relation};
use crate::{Env, WorldId};

/// An entity by its UUID and the world it was in.
pub(crate) type Entity = (u128, WorldId);

/// The targets of an `execute` modifier that uses their place: an entity of another world at
/// hand (a player found by name from the console) is placed there, like Vanilla sees every
/// level; one of a world not at hand goes to `away`.
pub(super) fn located(
    env: &Env<'_>,
    source: &CommandSource,
    args: &Args,
    away: &mut Vec<Entity>,
) -> Result<Vec<Target>, CommandError> {
    let selector = selector(args, "targets")?;
    // The filters of `@s` read the entity: they are tested there too.
    if selector.current_entity
        && let Some(own) = source.entity.as_ref().filter(|e| !env.has(e.world))
    {
        select::check_permission(source, selector)?;
        if !selector.world_limited && (selector.includes_entities || own.is_player()) {
            away.push((own.uuid, own.world));
        }
        return Ok(Vec::new());
    }
    let mut targets = select::optional(env, source, selector)?;
    for t in targets.iter_mut().filter(|t| t.place.is_none()) {
        if !env.has(t.world) {
            away.push((t.uuid, t.world));
            continue;
        }
        t.place = env.level_ref(t.world).and_then(|level| {
            let id = select::find_uuid(&level.entities, t.uuid)?;
            let e = level.entities.store.get(id)?;
            Some((e.pos(), e.rot().y_rot, e.rot().x_rot))
        });
    }
    Ok(targets)
}

/// The source an `execute` modifier that uses a target's place makes of `source`; `None` when
/// the target has none.
#[inline]
pub(super) fn placed(
    op: ExecuteOp,
    args: &Args,
    source: &CommandSource,
    target: &Target,
) -> Option<CommandSource> {
    let (pos, y_rot, x_rot) = target.place?;
    match op {
        ExecuteOp::At => at_entity(source, target),
        ExecuteOp::PositionedAs => {
            let mut out = source.clone();
            out.pos = pos;
            Some(out)
        }
        ExecuteOp::RotatedAs => {
            let mut out = source.clone();
            out.rot = (y_rot, x_rot);
            Some(out)
        }
        ExecuteOp::FacingEntity => {
            let anchor = args.anchor("anchor").copied().unwrap_or(Anchor::Feet);
            Some(facing(source, anchor_of(target, anchor)?))
        }
        _ => None,
    }
}

/// The sources the modifier `op` makes of `source` with the entity `id` of the world of `env`,
/// which [`modify`] named in its `away`.
pub(crate) fn modify_there(
    op: ExecuteOp,
    args: &Args,
    source: &CommandSource,
    id: EntityId,
    env: &mut Env<'_>,
) -> Result<Vec<CommandSource>, CommandError> {
    if let ExecuteOp::On(relation) = op {
        return Ok(on_relation(relation, source, env, &mut Vec::new()));
    }
    let selector = selector(args, "targets")?;
    let targets = if selector.current_entity {
        let mut here = source.clone();
        here.world = env.world;
        select::optional(env, &here, selector)?
    } else {
        let found = select::local(&env.level.entities, env.world, id);
        found.into_iter().collect()
    };
    let placed = targets.iter().filter_map(|t| placed(op, args, source, t));
    Ok(placed.collect())
}

/// `withLevel(e.level).withPosition(e.position).withRotation(e.getRotationVector())`.
fn at_entity(source: &CommandSource, target: &Target) -> Option<CommandSource> {
    let (pos, y_rot, x_rot) = target.place?;
    let mut out = source.clone();
    out.world = target.world;
    out.pos = pos;
    out.rot = (y_rot, x_rot);
    Some(out)
}

/// `EntityAnchorArgument.Anchor.apply(entity)`.
fn anchor_of(target: &Target, anchor: Anchor) -> Option<Vec3> {
    let (pos, _, _) = target.place?;
    Some(match anchor {
        Anchor::Feet => pos,
        Anchor::Eyes => pos + Vec3::new(0.0, f64::from(target.kind.info().eye_height), 0.0),
    })
}

/// `execute on`: the related entity of the source's entity, which goes to `away` when its world is
/// not at hand.
pub(super) fn on_relation(
    relation: Relation,
    source: &CommandSource,
    env: &Env<'_>,
    away: &mut Vec<Entity>,
) -> Vec<CommandSource> {
    // `Entity.getPassengers` and the others reach into the entity's own level: an entity of
    // another world at hand (`execute as` keeps the execution's level) is read there.
    let Some(entity) = source.entity.as_ref() else {
        return Vec::new();
    };
    let world = entity.world;
    if !env.has(world) {
        away.push((entity.uuid, world));
        return Vec::new();
    }
    let Some(level) = env.level_ref(world) else {
        return Vec::new();
    };
    let own = if world == env.world {
        entity.id
    } else {
        select::find_uuid(&level.entities, entity.uuid)
    };
    let Some(own) = own else {
        return Vec::new();
    };
    let related = match relation {
        // `TraceableEntity.getOwner` of item entities: the thrower.
        Relation::Origin => level
            .entities
            .item(own)
            .and_then(|i| i.thrower)
            .and_then(|u| select::find_uuid(&level.entities, u))
            .into_iter()
            .collect(),
        // `OwnableEntity.getOwner`: tamed animals.
        Relation::Owner => {
            let ents = &level.entities;
            ents.mob(own)
                .and_then(|m| m.owner)
                .and_then(|u| select::find_uuid(ents, u))
                .into_iter()
                .collect()
        }
        Relation::Leasher => level.entities.leash_holder(own).into_iter().collect(),
        // `Targeting.getTarget`.
        Relation::Target => level
            .entities
            .mob(own)
            .and_then(|m| m.target)
            .or_else(|| soulshale_game::decoration::display_target(&level.entities, own))
            .into_iter()
            .collect(),
        // `LivingEntity.getLastAttacker`.
        Relation::Attacker => {
            let ents = &level.entities;
            ents.mob(own)
                .and_then(|m| m.last_hurt_by_mob)
                .or_else(|| {
                    ents.player(own)
                        .and_then(|p| p.survival.last_hurt_by_mob)
                        .and_then(|(id, _)| id)
                })
                .or_else(|| soulshale_game::decoration::last_attacker(ents, own))
                .into_iter()
                .collect()
        }
        Relation::Vehicle => level.entities.vehicle_of(own).into_iter().collect(),
        // `getControllingPassenger`.
        Relation::Controller => {
            let ents = &level.entities;
            ents.passengers_of(own)
                .first()
                .copied()
                .filter(|&p| soulshale_game::riding::controls(ents, p, own))
                .into_iter()
                .collect()
        }
        Relation::Passengers => level.entities.passengers_of(own).to_vec(),
    };
    related
        .into_iter()
        .filter_map(|id| select::local(&level.entities, world, id))
        // An entity of another world is known by its UUID there (`SourceEntity::id`).
        .map(|mut t| {
            if world != env.world {
                t.entity = None;
            }
            with_entity(source, &t)
        })
        .collect()
}
