//! Whether a line needs a world its execution does not have at hand, and what becomes of an
//! execution that waited for it.
//!
//! Vanilla reads every level at once. A world that ticks beside the others reaches only itself, so
//! the execution stops before such a line ([`Engine`](crate::engine::Engine)) and goes on after the
//! worlds ticked, with all of them at hand. The answer is known before the line does anything: it
//! never stops inside a command.

use std::sync::Arc;

use soulshale_command::selector::{EntitySelector, Filter, Order};
use soulshale_command::{ArgValue, Args, GameValue, Parsed, ScoreHolderArg};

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

/// Whether a line names no entity but its source's and no world: it then only waits when its source
/// or that entity is away ([`Reach::ends_before`] is false otherwise).
pub(crate) fn own_worlds(parsed: &Parsed<CommandId>) -> bool {
    let own = |args: &Args| {
        args.iter().all(|arg| match &arg.value {
            ArgValue::Entity(s)
            | ArgValue::Game(GameValue::ScoreHolder(ScoreHolderArg::Selector(s))) => {
                s.current_entity
            }
            _ => true,
        })
    };
    !matches!(parsed.command, CommandId::Clone { .. })
        && own(&parsed.args)
        && parsed.stages.iter().all(|st| own(&st.args))
}

/// The worlds an execution reaches: those at hand, or only `home` to know whether it needs others.
#[derive(Clone, Copy)]
pub(crate) struct Reach<'e, 'l> {
    pub(crate) env: &'e Env<'l>,
    pub(crate) home: Option<WorldId>,
}

impl Reach<'_, '_> {
    fn has(&self, world: WorldId) -> bool {
        match self.home {
            Some(home) => world == home,
            None => self.env.has(world),
        }
    }

    /// Whether `source` must wait before the modifier of `line` at `stage`, or before the command
    /// when `stage` is behind the last one.
    pub(crate) fn ends_before(
        &self,
        parsed: &Parsed<CommandId>,
        stage: usize,
        source: &CommandSource,
    ) -> bool {
        if !self.has(source.world) {
            return true;
        }
        if let Some(st) = parsed.stages.get(stage) {
            return st
                .modifier
                .is_some_and(|m| self.entities_away(Reads::of_modifier(m), &st.args, source));
        }
        let args = &parsed.args;
        self.entities_away(Reads::of_command(parsed), args, source)
            || match parsed.command {
                CommandId::Clone { .. } => {
                    ["sourceDimension", "targetDimension"].iter().any(|name| {
                        args.has(name)
                            && execute::dimension(self.env.global, args, name)
                                .is_ok_and(|w| !self.has(w))
                    })
                }
                CommandId::Damage => ["entity", "cause"]
                    .iter()
                    .any(|name| self.not_here(args.selector(name), source)),
                CommandId::Loot {
                    source: LootSource::Kill,
                    ..
                } => self.not_here(args.selector("target"), source),
                _ => false,
            }
    }

    /// [`Self::ends_before`] for any stage of the line or its command.
    pub(crate) fn ends_in(&self, parsed: &Parsed<CommandId>, source: &CommandSource) -> bool {
        (0..=parsed.stages.len()).any(|stage| self.ends_before(parsed, stage, source))
    }

    fn own_away(&self, source: &CommandSource) -> bool {
        source.entity.as_ref().is_some_and(|e| !self.has(e.world))
    }

    fn entities_away(&self, reads: Reads, args: &Args, source: &CommandSource) -> bool {
        if reads == Reads::Own && self.own_away(source) {
            return true;
        }
        args.iter().any(|arg| match &arg.value {
            ArgValue::Entity(selector) => self.away(reads, selector, source),
            ArgValue::Game(GameValue::ScoreHolder(ScoreHolderArg::Selector(selector))) => {
                self.away(reads, selector, source)
            }
            _ => false,
        })
    }

    /// Whether `selector` names an entity of a world out of reach whose level `reads` it.
    fn away(&self, reads: Reads, s: &EntitySelector, source: &CommandSource) -> bool {
        if s.current_entity {
            let read = reads != Reads::Names || s.world_limited || select::reads_entities(s);
            return read && self.own_away(source);
        }
        let env = self.env;
        let players = &env.global.roster.players;
        if let Some(uuid) = s.uuid {
            let world = players.world_of(Uuid(uuid));
            if let Some(world) = world {
                return reads != Reads::Names && !self.has(world);
            }
            let level = env.level_ref(self.home.unwrap_or(env.world));
            let here = level.is_some_and(|l| select::find_uuid(&l.entities, uuid).is_some());
            return !here && self.any_away();
        }
        if s.world_limited || s.player_name.is_none() && s.includes_entities {
            return false;
        }
        if reads == Reads::Names && !select::reads_entities(s) {
            return false;
        }
        // Every player is here, or all worlds are: the usual case.
        if self.home.is_none()
            && (env.others.world_count() > 0
                || players.count() <= env.level.entities.player_count())
        {
            return false;
        }
        if let Some(name) = &s.player_name {
            return players.named(name).is_some_and(|p| !self.has(p.world));
        }
        select::may_match_away(s, source, env, |world| !self.has(world))
    }

    /// Whether any loaded world is out of reach.
    fn any_away(&self) -> bool {
        let worlds = self.env.global.world.dimensions.worlds();
        worlds.into_iter().any(|w| !self.has(w))
    }

    /// Whether the one entity of `selector` is not in the source's world but may be in one out of
    /// reach.
    fn not_here(&self, selector: Option<&EntitySelector>, source: &CommandSource) -> bool {
        let Some(s) = selector.filter(|s| !s.world_limited && !s.current_entity) else {
            return false;
        };
        if s.player_name.is_some() || s.uuid.is_some() || !s.includes_entities || !self.any_away() {
            return false;
        }
        // Selecting twice would draw twice.
        let draws = s.order == Order::Random
            || s.filters
                .iter()
                .any(|f| matches!(f, Filter::Predicate { .. }));
        let env = self.env;
        draws || source.world != env.world || select::select_unnamed(s, source, env).is_empty()
    }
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
