//! Commands that go on in another world than the one their execution has: the line runs there
//! ([`forward_remote`]), with what it reads elsewhere read before ([`Read`]).
//!
//! Vanilla reads every level at once. Here a world that ticks beside the others does not reach
//! them, and the next command of a function may empty the slot a line copies from. So what a line
//! reads is read at once when its world is at hand, else in that world before anything the
//! execution sends there later (each world takes its work in the order it came); then the line
//! runs in its own world with it.

use std::sync::Arc;

use soulshale_command::argument::ArgValue;
use soulshale_command::error::CommandError;
use soulshale_command::selector::{EntitySelector, Order};
use soulshale_command::{Parsed, Stage};
use soulshale_game::item::ItemStack;
use soulshale_nbt::Tag;

use crate::engine::{self, Line, Mods, handle_error};
use crate::source::CommandSource;
use crate::syntax::{
    CommandId, DataKind, DataOp, ExecuteCondition, ExecuteOp, ItemOp, LootSource, LootTool,
    ModifySource,
};
use crate::{
    CommandFrame, Env, WorldId, data, data_cmd, execute, functions, items, loot_cmd, select,
};
use soulshale_world::entity::EntityId;

/// What a command read of an entity or a command storage before it ran in its own world.
#[derive(Debug, Clone)]
pub enum Read {
    /// The stacks of the source slots of `/item`, or the tool of `/loot`.
    Items(Result<Vec<ItemStack>, CommandError>),
    /// The source values of `/data modify`.
    Tags(Result<Vec<Tag>, CommandError>),
}

/// What a line reads that another world than its own may hold.
#[derive(Clone, Copy)]
enum Wanted<'a> {
    /// The source slots of `/item (replace|fill|override) ... from entity`.
    Slots(&'a EntitySelector),
    /// The source entity of `/data modify ... from|string entity`.
    Data(&'a EntitySelector),
    /// The source of `/data modify ... from|string storage`: one for all worlds, but the next
    /// command may change it.
    Storage,
    /// The `mainhand` or `offhand` (true) of the source of `/loot ... (fish|mine)`.
    Hand(bool),
    /// The victim of `/loot ... kill`: its drops, rolled in its world.
    Victim(&'a EntitySelector),
}

impl<'a> Wanted<'a> {
    fn of(parsed: &'a Parsed<CommandId>) -> Option<Self> {
        let args = &parsed.args;
        match parsed.command {
            CommandId::Item(ItemOp::Replace | ItemOp::Fill | ItemOp::Override) => {
                args.selector("source").map(Wanted::Slots)
            }
            CommandId::Data(DataOp::Modify(_, ModifySource::From | ModifySource::String)) => {
                match args.get("source")? {
                    ArgValue::Entity(selector) => Some(Wanted::Data(selector)),
                    ArgValue::Identifier(_) => Some(Wanted::Storage),
                    _ => None,
                }
            }
            CommandId::Loot {
                source: LootSource::Fish(tool) | LootSource::Mine(tool),
                ..
            } => match tool {
                LootTool::MainHand => Some(Wanted::Hand(false)),
                LootTool::OffHand => Some(Wanted::Hand(true)),
                LootTool::Empty | LootTool::Item => None,
            },
            CommandId::Loot {
                source: LootSource::Kill,
                ..
            } => args.selector("target").map(Wanted::Victim),
            _ => None,
        }
    }

    /// Whether the modifiers `left` before the command leave what it reads as it is now.
    fn settled(self, left: &[Stage<CommandId>]) -> bool {
        let (own, near) = match self {
            Wanted::Slots(s) | Wanted::Data(s) | Wanted::Victim(s) => (
                s.current_entity,
                matches!(s.order, Order::Nearest | Order::Furthest),
            ),
            Wanted::Storage => (false, false),
            Wanted::Hand(_) => (true, false),
        };
        left.iter().all(|stage| match stage.modifier {
            Some(CommandId::ExecuteIfFunction | CommandId::ExecuteUnlessFunction) => false,
            Some(CommandId::Execute(ExecuteOp::As | ExecuteOp::On(_) | ExecuteOp::Summon)) => !own,
            Some(CommandId::Execute(
                ExecuteOp::At
                | ExecuteOp::Positioned
                | ExecuteOp::PositionedAs
                | ExecuteOp::PositionedOver
                | ExecuteOp::Align
                | ExecuteOp::In,
            )) => !near,
            _ => true,
        })
    }

    /// The entities it reads, seen from the world of `env`; none when the command fails on its
    /// selector, which it then does in its own world.
    fn parts(self, source: &CommandSource, env: &Env<'_>) -> Vec<Part> {
        let found = match self {
            Wanted::Slots(s) if !s.world_limited => select::many(env, source, s),
            Wanted::Data(s) | Wanted::Victim(s) if !s.world_limited => {
                select::single(env, source, s).map(|t| vec![t])
            }
            Wanted::Hand(_) => {
                let own = source.entity.as_ref().map(|e| (e.uuid, e.world));
                return own.into_iter().map(Part::of).collect();
            }
            Wanted::Slots(_) | Wanted::Data(_) | Wanted::Victim(_) | Wanted::Storage => {
                return Vec::new();
            }
        };
        let found = found.unwrap_or_default();
        found.iter().map(|t| Part::of((t.uuid, t.world))).collect()
    }

    /// Reads the entity `uuid` in the world of `env`.
    fn read(self, uuid: u128, line: &Line, source: &CommandSource, env: &mut Env<'_>) -> Read {
        let args = &line.parsed.args;
        let id = select::find_uuid(&env.level.entities, uuid);
        match (self, id) {
            (Wanted::Slots(_), Some(id)) => {
                Read::Items(items::entity_stacks(args, "sourceSlots", id, source, env))
            }
            (Wanted::Hand(off), Some(id)) => {
                Read::Items(Ok(vec![loot_cmd::held(&env.level.entities, id, off)]))
            }
            (Wanted::Victim(_), Some(id)) => Read::Items(
                select::local(&env.level.entities, env.world, id)
                    .ok_or_else(|| CommandError::new("argument.entity.notfound.entity", vec![]))
                    .and_then(|victim| loot_cmd::kill_drops(&victim, source, env))
                    .map(|(drops, _)| drops),
            ),
            (Wanted::Victim(_), None) => Read::Items(Err(CommandError::new(
                "argument.entity.notfound.entity",
                vec![],
            ))),
            (Wanted::Slots(_) | Wanted::Hand(_), None) => Read::Items(Ok(Vec::new())),
            (Wanted::Data(_) | Wanted::Storage, _) => Read::Tags(
                id.ok_or_else(|| CommandError::new("argument.entity.notfound.entity", vec![]))
                    .and_then(|id| {
                        let world = env.world;
                        let target = data::DataTarget::Entity { uuid, id, world };
                        data_cmd::source_values(&target, args, env)
                    }),
            ),
        }
    }
}

/// One entity a line reads.
#[derive(Clone)]
struct Part {
    uuid: u128,
    world: WorldId,
    read: Option<Read>,
}

impl Part {
    fn of((uuid, world): (u128, WorldId)) -> Part {
        Part {
            uuid,
            world,
            read: None,
        }
    }
}

/// The entity whose place or relation the modifier of `stage` needs, in a world not at hand.
#[derive(Clone, Copy)]
struct Look {
    stage: usize,
    uuid: u128,
    world: WorldId,
}

/// A line on its way through the worlds it reads to its source's world.
struct Trip {
    line: Line,
    /// Where it goes on, after the modifier of `look`.
    stage: usize,
    mods: Mods,
    source: CommandSource,
    parts: Vec<Part>,
    look: Option<Look>,
    /// The worlds it went to so far.
    hops: u8,
}

/// Worlds after which a [`Trip`] stops following its players.
const MAX_HOPS: u8 = 16;

impl Trip {
    /// Reads the parts in the worlds at hand.
    fn read(&mut self, env: &mut Env<'_>) {
        let Some(wanted) = Wanted::of(&self.line.parsed) else {
            return;
        };
        for part in self.parts.iter_mut().filter(|p| p.read.is_none()) {
            if part.world != env.world && env.level_ref(part.world).is_none() {
                continue;
            }
            // A player that changed worlds first is read where it went.
            if part.world == env.world
                && self.hops < MAX_HOPS
                && select::find_uuid(&env.level.entities, part.uuid).is_none()
                && let Some(now) = items::moved_on(env.global, env.world, part.uuid)
            {
                part.world = now;
                continue;
            }
            let read = env.at(part.world, |env| {
                wanted.read(part.uuid, &self.line, &self.source, env)
            });
            part.read = Some(read);
        }
    }

    /// Goes to the next world to read in, then to the one of the entity it looks for, then to the
    /// source's.
    fn go(mut self, frame: &dyn CommandFrame) {
        self.hops = self.hops.saturating_add(1);
        let own = self.look.map_or(self.source.world, |look| look.world);
        let left = || self.parts.iter().filter(|p| p.read.is_none());
        let next = left().map(|p| p.world).find(|&w| w != own).unwrap_or(own);
        in_world(frame, next, move |env| self.arrive(env));
    }

    fn arrive(mut self, env: &mut Env<'_>) {
        self.find_entity(env);
        self.read(env);
        let Some(mut look) = self.look else {
            return self.go_on(env);
        };
        if env.world != look.world {
            return self.go(env.frame);
        }
        if let Some(id) = select::find_uuid(&env.level.entities, look.uuid) {
            return self.look_at(look, id, env);
        }
        // A player that changed worlds first is looked for where it went; without the entity
        // the line has no source.
        if self.hops < MAX_HOPS
            && let Some(now) = items::moved_on(env.global, env.world, look.uuid)
        {
            look.world = now;
            self.look = Some(look);
            self.go(env.frame);
        }
    }

    /// The source's entity as it is in the world of `env`, when it is there now.
    fn find_entity(&mut self, env: &Env<'_>) {
        if let Some(own) = &mut self.source.entity
            && (own.id.is_none() || own.world != env.world)
            && let Some(id) = select::find_uuid(&env.level.entities, own.uuid)
        {
            let own = Arc::make_mut(own);
            own.id = Some(id);
            own.world = env.world;
        }
    }

    /// Runs the modifier that needed the entity `id` of the world of `env` and goes on with each
    /// source it makes.
    fn look_at(mut self, look: Look, id: EntityId, env: &mut Env<'_>) {
        self.look = None;
        let line = self.line.clone();
        let Some(stage) = line.parsed.stages.get(look.stage) else {
            return;
        };
        let Some(CommandId::Execute(op)) = stage.modifier else {
            return;
        };
        match execute::modify_there(op, &stage.args, &self.source, id, env) {
            Ok(sources) => {
                for source in sources {
                    let trip = Trip {
                        line: self.line.clone(),
                        source,
                        parts: self.parts.clone(),
                        ..self
                    };
                    trip.go_on(env);
                }
            }
            Err(e) => handle_error(&self.source, env, &e, self.mods.forked),
        }
    }

    /// Runs the rest of the line in the source's world, with all it reads elsewhere.
    fn go_on(mut self, env: &mut Env<'_>) {
        if env.world != self.source.world || self.parts.iter().any(|p| p.read.is_none()) {
            return self.go(env.frame);
        }
        if !self.parts.is_empty() {
            self.source.read = Some(Arc::new(together(self.parts)));
        }
        engine::go_on(self.line, self.stage, self.mods, self.source, env);
    }
}

/// What the parts read, in their order.
fn together(parts: Vec<Part>) -> Read {
    let mut stacks = Vec::new();
    for read in parts.into_iter().filter_map(|p| p.read) {
        match read {
            Read::Items(Ok(read)) => stacks.extend(read),
            // `/data modify` reads a single entity.
            Read::Items(Err(_)) | Read::Tags(_) => return read,
        }
    }
    Read::Items(Ok(stacks))
}

/// Queues `f` as an execution on `world`, without other worlds at hand; false when the server or
/// the world is gone.
pub fn in_world(
    frame: &dyn CommandFrame,
    world: WorldId,
    f: impl FnOnce(&mut Env<'_>) + Send + 'static,
) -> bool {
    frame.run_in_world(world, move |w| {
        let (level, frame) = w.level_and_frame();
        let global = frame.parts();
        f(&mut Env {
            frame,
            level,
            global: &global,
            world,
            others: crate::OtherLevels::none(),
        });
    })
}

/// Runs `f` on `world`: at once when it is at hand, else there without waiting ([`in_world`]).
pub fn at_or_in(env: &mut Env<'_>, world: WorldId, f: impl FnOnce(&mut Env<'_>) + Send + 'static) {
    if env.level_ref(world).is_some() {
        env.at(world, f);
    } else {
        in_world(env.frame, world, f);
    }
}

/// Sends a command about to run off to a world it reads in that is not at hand; it runs once it
/// is back, and its result reaches `execute store` then. False when it can run now.
pub(crate) fn read_away(
    line: &Line,
    source: &CommandSource,
    mods: Mods,
    env: &mut Env<'_>,
) -> bool {
    let Some(wanted) = Wanted::of(&line.parsed).filter(|_| source.read.is_none()) else {
        return false;
    };
    let own = source.entity.as_ref().filter(|e| e.world == source.world);
    let local = match wanted {
        Wanted::Slots(s) | Wanted::Data(s) | Wanted::Victim(s) => {
            s.world_limited || s.current_entity && own.is_some()
        }
        Wanted::Hand(_) => own.is_some(),
        Wanted::Storage => true,
    };
    let worlds = env.global.world.dimensions.worlds();
    if local || worlds.into_iter().all(|w| env.has(w)) {
        return false;
    }
    let parts = env.at(source.world, |env| wanted.parts(source, env));
    if parts.iter().all(|p| env.has(p.world)) {
        return false;
    }
    let mut trip = Trip {
        line: line.clone(),
        stage: line.parsed.stages.len(),
        mods,
        source: source.clone(),
        parts,
        look: None,
        hops: 0,
    };
    trip.read(env);
    trip.go(env.frame);
    true
}

/// Sources in another world than the execution's (after `execute in`, or a player that moved)
/// stay in this execution when that world is at hand ([`Env::at`], Vanilla's order). The
/// others continue there: the rest of the line from `stage` runs on that world's thread in an
/// execution of its own, without waiting, as cross-world work does. Their results still reach
/// `execute store` through their callbacks; a `return` there ends only that execution.
pub(crate) fn forward_remote(
    sources: Vec<CommandSource>,
    line: &Line,
    stage: usize,
    mods: Mods,
    env: &mut Env<'_>,
) -> Vec<CommandSource> {
    if sources.iter().all(|s| env.has(s.world)) {
        return sources;
    }
    let (local, remote): (Vec<_>, Vec<_>) = sources.into_iter().partition(|s| env.has(s.world));
    let line = match remote.first().map(|s| with_storage_read(line, s, env)) {
        None | Some(Ok(None)) => line.clone(),
        Some(Ok(Some(read))) => read,
        // The command itself comes next: it fails here as it would there.
        Some(Err(e)) if stage >= line.parsed.stages.len() => {
            for source in remote {
                handle_error(&source, env, &e, mods.forked);
                source.callback.fire(env, false, 0);
            }
            return local;
        }
        Some(Err(_)) => line.clone(),
    };
    let remote = remote.into_iter().map(|source| (source, None)).collect();
    send(remote, &line, stage, mods, env);
    local
}

/// Goes on with a line whose modifier at `stage` needs an entity that is not at hand
/// (`execute as @a at @s`): in the entity's world, which runs the modifier and, for `at`, the
/// rest of the line, once for each source with the entity it needs. An entity that is gone by
/// then gives no source.
pub(crate) fn look_there(
    away: Vec<(CommandSource, execute::Entity)>,
    line: &Line,
    stage: usize,
    mods: Mods,
    env: &mut Env<'_>,
) {
    let Some((first, _)) = away.first() else {
        return;
    };
    let line = match with_storage_read(line, first, env) {
        Ok(Some(read)) => read,
        // An error comes again where the command runs.
        Ok(None) | Err(_) => line.clone(),
    };
    let remote = away.into_iter().map(|(mut source, (uuid, world))| {
        if matches!(
            line.parsed.stages.get(stage).and_then(|s| s.modifier),
            Some(CommandId::Execute(ExecuteOp::At))
        ) {
            source.world = world;
        }
        (source, Some(Look { stage, uuid, world }))
    });
    let remote = remote.collect();
    send(remote, &line, stage, mods, env);
}

/// Tests the scores and command storages the line asks for next: they are the same in all worlds,
/// but the next command may change them. The stage after them, or `None` when `source` fails.
fn tests_ahead(
    line: &Line,
    mut stage: usize,
    mods: &mut Mods,
    source: &CommandSource,
    env: &mut Env<'_>,
) -> Option<usize> {
    // `@s` is known here when it is a player.
    if let Some(own) = &source.entity
        && !own.is_player()
        && !env.has(own.world)
    {
        return Some(stage);
    }
    let mut here = source.clone();
    here.world = env.world;
    while let Some(st) = line.parsed.stages.get(stage) {
        let Some(CommandId::Execute(ExecuteOp::Test { condition, unless })) = st.modifier else {
            break;
        };
        let scores = || {
            let prepared = line.prepared.as_deref();
            prepared.is_some_and(|p| p.tests_scores(stage))
        };
        if condition != ExecuteCondition::Data(DataKind::Storage) && !scores() {
            break;
        }
        mods.forked |= st.forks;
        match execute::test(condition, &st.args, &here, env) {
            Ok(count) if (count > 0) != unless => {}
            Ok(_) => return None,
            Err(e) => {
                handle_error(source, env, &e, mods.forked);
                return None;
            }
        }
        stage = stage.saturating_add(1);
    }
    Some(stage)
}

/// Sends the line off to the world of each source, or first to the entity its modifier at `stage`
/// looks for.
fn send(
    remote: Vec<(CommandSource, Option<Look>)>,
    line: &Line,
    stage: usize,
    mods: Mods,
    env: &mut Env<'_>,
) {
    let left = line.parsed.stages.get(stage..).unwrap_or_default();
    let on = left.first().and_then(|s| s.modifier);
    let on = matches!(on, Some(CommandId::Execute(ExecuteOp::On(_))));
    let wanted = Wanted::of(&line.parsed).filter(|w| w.settled(left));
    for (mut source, look) in remote {
        let mut mods = mods;
        let mut stage = stage.saturating_add(usize::from(look.is_some()));
        // `on` changes who `@s` is.
        if look.is_none() || !on {
            match tests_ahead(line, stage, &mut mods, &source, env) {
                Some(next) => stage = next,
                None => continue,
            }
        }
        let mut parts = Vec::new();
        match wanted.filter(|_| source.read.is_none()) {
            Some(Wanted::Storage) => {
                if let Some(ArgValue::Identifier(id)) = line.parsed.args.get("source") {
                    let target = data::DataTarget::Storage(id.as_str().into());
                    let values = data_cmd::source_values(&target, &line.parsed.args, env);
                    source.read = Some(Arc::new(Read::Tags(values)));
                }
            }
            Some(wanted) => {
                let mut here = source.clone();
                here.world = env.world;
                parts = wanted.parts(&here, env);
                // What is all in the source's world is read there, unless that may still change.
                if look.is_none() && parts.iter().all(|p| p.world == source.world) {
                    parts.clear();
                }
            }
            None => {}
        }
        let mut trip = Trip {
            line: line.clone(),
            stage,
            mods,
            source,
            parts,
            look,
            hops: 0,
        };
        trip.read(env);
        trip.go(env.frame);
    }
}

/// The line of a `function … with storage` that goes on in another world with the values the
/// storage has now, as Vanilla reads them when the command runs: that world may get to it a tick
/// later. `None` for any other line.
fn with_storage_read(
    line: &Line,
    source: &CommandSource,
    env: &mut Env<'_>,
) -> Result<Option<Line>, CommandError> {
    let parsed = &line.parsed;
    if !matches!(
        parsed.command,
        CommandId::FunctionWith | CommandId::FunctionWithPath
    ) || !matches!(parsed.args.get("source"), Some(ArgValue::Identifier(_)))
    {
        return Ok(None);
    }
    // An unknown function is an error of the command, before it reads the storage.
    let Ok(found) = functions::resolve(env.global, &parsed.args, "name") else {
        return Ok(None);
    };
    let values = functions::arguments(parsed.command, &parsed.args, source, env, &found)?;
    let mut parsed = Parsed::clone(parsed);
    parsed.command = CommandId::FunctionWithArguments;
    let values = ArgValue::Compound(values.unwrap_or_default());
    parsed.args.replace("source", "arguments", values);
    Ok(Some(Line {
        parsed: Arc::new(parsed),
        ..line.clone()
    }))
}
