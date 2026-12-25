//! Whether a line needs a world its execution does not have at hand, and what becomes of an
//! execution that waited for it.
//!
//! Vanilla reads every level at once. A world that ticks beside the others reaches only itself, so
//! the execution stops before such a line ([`Engine`](crate::engine::Engine)) and goes on after the
//! worlds ticked, with all of them at hand. The answer is known before the line does anything: it
//! never stops inside a command.

use std::sync::Arc;

use soulshale_command::selector::{EntitySelector, Filter, Order};
use soulshale_command::{ArgValue, Args, GameValue, Parsed};

use crate::engine::Engine;
use crate::player_list::Uuid;
use crate::source::CommandSource;
use crate::syntax::{CommandId, DataKind, ExecuteCondition, ExecuteOp, LootSource, StoreTarget};
use crate::{Env, OtherLevels, Parts, WorldId, execute, select, text};

/// What a stage or command reads of the entities it names.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reads {
    /// Who they are: names and connections, which every world knows.
    Names,
    /// The entities it names, in their worlds.
    Named,
    /// Those and the source's own.
    Own,
}

impl Reads {
    fn of_modifier(modifier: CommandId) -> Reads {
        use ExecuteCondition as If;
        let CommandId::Execute(op) = modifier else {
            // `return run` and `execute if|unless function`.
            return Reads::Names;
        };
        match op {
            ExecuteOp::On(_)
            | ExecuteOp::Test {
                condition: If::Predicate,
                ..
            } => Reads::Own,
            ExecuteOp::At
            | ExecuteOp::PositionedAs
            | ExecuteOp::RotatedAs
            | ExecuteOp::FacingEntity
            | ExecuteOp::Store {
                target: StoreTarget::Data(DataKind::Entity, _),
                ..
            }
            | ExecuteOp::Test {
                condition: If::Data(DataKind::Entity) | If::Items(DataKind::Entity),
                ..
            } => Reads::Named,
            _ => Reads::Names,
        }
    }

    fn of_command(parsed: &Parsed<CommandId>) -> Reads {
        match parsed.command {
            CommandId::Scoreboard(_)
            | CommandId::Team(_)
            | CommandId::Bossbar(_)
            | CommandId::Function
            | CommandId::FunctionWithArguments
            | CommandId::ReturnValue
            | CommandId::ReturnFail
            | CommandId::ScheduleFunction(_)
            | CommandId::ScheduleClear
            | CommandId::Say
            | CommandId::Me
            | CommandId::Msg
            | CommandId::TeamMsg
            | CommandId::Kick
            | CommandId::List => Reads::Names,
            // Contents may read entities.
            CommandId::TellRaw | CommandId::Title(_) => {
                let resolves = parsed.args.iter().any(|arg| {
                    matches!(&arg.value, ArgValue::Game(GameValue::Component(c)) if !text::is_static(c))
                });
                if resolves { Reads::Own } else { Reads::Names }
            }
            CommandId::Data(_)
            | CommandId::FunctionWith
            | CommandId::FunctionWithPath
            | CommandId::SetBlock(_)
            | CommandId::Fill(_)
            | CommandId::FillBiome
            | CommandId::Clone { .. }
            | CommandId::Summon
            | CommandId::ForceLoad(_)
            | CommandId::GameRuleSet(_)
            | CommandId::GameRuleQuery(_)
            | CommandId::Random(_) => Reads::Named,
            _ => Reads::Own,
        }
    }
}

/// Whether `source` must wait before the modifier of `line` at `stage`, or before the command when
/// `stage` is behind the last one.
pub(crate) fn before(
    parsed: &Parsed<CommandId>,
    stage: usize,
    source: &CommandSource,
    env: &Env<'_>,
) -> bool {
    if !env.has(source.world) {
        return true;
    }
    if let Some(st) = parsed.stages.get(stage) {
        return st
            .modifier
            .is_some_and(|m| entities_away(Reads::of_modifier(m), &st.args, source, env));
    }
    let args = &parsed.args;
    entities_away(Reads::of_command(parsed), args, source, env)
        || match parsed.command {
            CommandId::Clone { .. } => ["sourceDimension", "targetDimension"].iter().any(|name| {
                args.has(name)
                    && execute::dimension(env.global, args, name).is_ok_and(|w| !env.has(w))
            }),
            CommandId::Damage => ["entity", "cause"]
                .iter()
                .any(|name| not_here(args.selector(name), source, env)),
            CommandId::Loot {
                source: LootSource::Kill,
                ..
            } => not_here(args.selector("target"), source, env),
            _ => false,
        }
}

/// [`before`] for any stage of the line or its command.
pub(crate) fn anywhere(parsed: &Parsed<CommandId>, source: &CommandSource, env: &Env<'_>) -> bool {
    (0..=parsed.stages.len()).any(|stage| before(parsed, stage, source, env))
}

fn own_away(source: &CommandSource, env: &Env<'_>) -> bool {
    source.entity.as_ref().is_some_and(|e| !env.has(e.world))
}

fn entities_away(reads: Reads, args: &Args, source: &CommandSource, env: &Env<'_>) -> bool {
    if reads == Reads::Own && own_away(source, env) {
        return true;
    }
    args.iter().any(|arg| match &arg.value {
        ArgValue::Entity(selector) => away(reads, selector, source, env),
        _ => false,
    })
}

/// Whether `selector` names an entity of a world not at hand whose level `reads` it.
fn away(reads: Reads, s: &EntitySelector, source: &CommandSource, env: &Env<'_>) -> bool {
    if s.current_entity {
        let filtered = !s.filters.is_empty()
            || s.world_limited
            || s.level.is_some()
            || s.x_rotation.is_some()
            || s.y_rotation.is_some();
        return (reads != Reads::Names || filtered) && own_away(source, env);
    }
    if let Some(uuid) = s.uuid {
        if select::find_uuid(&env.level.entities, uuid).is_some() {
            return false;
        }
        return match env.global.roster.players.world_of(Uuid(uuid)) {
            Some(world) => reads != Reads::Names && !env.has(world),
            None => any_away(env),
        };
    }
    if reads == Reads::Names || s.world_limited {
        return false;
    }
    if s.player_name.is_none() && s.includes_entities {
        return false;
    }
    // Every player is here, or all worlds are: the usual case.
    if env.others.world_count() > 0
        || env.global.roster.players.count() <= env.level.entities.player_count()
    {
        return false;
    }
    if let Some(name) = &s.player_name {
        let players = &env.global.roster.players;
        return players.named(name).is_some_and(|p| !env.has(p.world));
    }
    select::may_match_away(s, source, env)
}

/// Whether any loaded world is not at hand.
fn any_away(env: &Env<'_>) -> bool {
    let worlds = env.global.world.dimensions.worlds();
    worlds.into_iter().any(|w| !env.has(w))
}

/// Whether the one entity of `selector` is not in the source's world but may be in one not at hand.
fn not_here(selector: Option<&EntitySelector>, source: &CommandSource, env: &Env<'_>) -> bool {
    let Some(s) = selector.filter(|s| !s.world_limited && !s.current_entity) else {
        return false;
    };
    if s.player_name.is_some() || s.uuid.is_some() || !s.includes_entities || !any_away(env) {
        return false;
    }
    // Selecting twice would draw twice.
    let draws = s.order == Order::Random
        || s.filters
            .iter()
            .any(|f| matches!(f, Filter::Predicate { .. }));
    draws || source.world != env.world || select::select_unnamed(s, source, env).is_empty()
}

/// Finds the entity `source` runs as again: it may have changed worlds while the execution waited,
/// or be gone.
pub(crate) fn find_again(source: &mut CommandSource, env: &Env<'_>) {
    let Some(own) = &source.entity else {
        return;
    };
    let id_in = |world| {
        let level = env.level_ref(world)?;
        select::find_uuid(&level.entities, own.uuid)
    };
    let mut now = id_in(own.world).map(|id| (own.world, id));
    if now.is_none() {
        now = id_in(env.world).map(|id| (env.world, id)).or_else(|| {
            env.other_levels().find_map(|(world, level)| {
                Some((world, select::find_uuid(&level.entities, own.uuid)?))
            })
        });
    }
    let (world, id) = now.map_or((own.world, None), |(world, id)| (world, Some(id)));
    if (world, id) != (own.world, own.id) {
        let mut own = crate::source::SourceEntity::clone(own);
        (own.world, own.id) = (world, id);
        source.entity = Some(Arc::new(own));
    }
}

/// The executions the server goes on with now, in their order: `next` gives them, `world` is the
/// overworld and `others` has all other worlds.
pub fn go_on(
    world: &mut dyn crate::WorldPorts,
    others: OtherLevels<'_>,
    global: &Parts<'_>,
    execution: Engine,
) {
    let id: WorldId = world.id();
    {
        let (level, frame) = world.level_and_frame();
        let mut env = Env {
            level,
            global,
            frame,
            world: id,
            others,
        };
        execution.go_on(&mut env);
        // The worlds told their players' values as their ticks ended.
        if frame.players_read_elsewhere() {
            crate::changed::publish(&env, None);
        }
        crate::scoreboard::flush(global);
    }
    world.pair_added();
}
