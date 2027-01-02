//! A command line a plugin runs now in its context (`soulshale.commands.run`, Paper's
//! `dispatchCommand`): the source of its sender, the result through the source's callback.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

use soulshale_protocol::text::Component;

use soulshale_command::Parsed;
use soulshale_command_exec::engine::{self, Accumulator, Callback};
use soulshale_command_exec::source::SourceEntity;
use soulshale_command_exec::syntax::CommandId;
use soulshale_command_exec::{
    CommandSource, Env, FreeLevels, OtherLevels, SourceKind, apart, handover, lead, select,
    send_error,
};
use soulshale_game::entities::Entities;
use soulshale_game::level::Level;

use soulshale_plugin_host::{Led, ProgramLine, Touches};
use soulshale_server_state::WorldId;
use soulshale_world::entity::EntityId;

use crate::{PluginFrame, PluginLevel};

/// How deep commands a plugin runs from inside a running command nest.
const MAX_DEPTH: u32 = 16;

thread_local! {
    /// The plugin command runs this thread is inside of.
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// Who runs the line.
#[derive(Clone, Debug)]
pub enum Sender {
    /// The console: level 4 at the world spawn.
    Console,
    /// The remote console with this answer ([`soulshale_command_exec::answers`]): as the
    /// console, its feedback joins the answer (lost when no command runs there any more).
    Remote(u64),
    /// A player of the world, with its own level.
    Player(u128),
    /// Another entity of the world: level 0, no feedback.
    Entity(u128),
    /// A command block at a position: level 2.
    Block(soulshale_base::Vec3),
    /// A program this line runs for: at the world spawn, with its own rights.
    Program(ProgramLine),
}

/// How a line ended.
#[derive(Clone, Copy, Debug, Default)]
pub struct Outcome {
    /// The first word names a command the sender may use.
    pub known: bool,
    /// The line parsed (and ran).
    pub parsed: bool,
    /// The successful results.
    pub successes: i32,
    /// The sum of the result values.
    pub result: i32,
}

/// Why a line did not run.
#[derive(Debug)]
pub enum Refused {
    /// The sender is not in the world.
    NoSender,
    /// The program's sender is closed.
    Closed,
    /// Nested deeper than [`MAX_DEPTH`].
    TooDeep,
    /// Commands wait for the world, which is not whole here.
    NotWhole,
}

/// Runs `line` now on `world` as `sender`, with the other worlds this thread has at hand: what
/// `execute in` sends to any other continues there later.
pub fn run(
    world: &mut dyn PluginLevel,
    global: &dyn PluginFrame,
    sender: &Sender,
    line: &str,
) -> Result<Outcome, Refused> {
    let _depth = Depth::enter()?;
    // Paper's commands exist as soon as a plugin registers them: trees added since the tick
    // began join the tree now.
    add_late_plugin_commands(global);
    let mut source =
        source(world.entities(), world.id(), global, sender).ok_or(Refused::NoSender)?;
    source.sandboxed = soulshale_plugin_host::api::calling_sandboxed();
    if let Sender::Program(program) = sender
        && !program.start()
    {
        return Err(Refused::Closed);
    }
    Ok(run_as(world, global, &source, None, line))
}

/// One more command run inside those of this thread.
struct Depth(u32);

impl Depth {
    fn enter() -> Result<Self, Refused> {
        let depth = DEPTH.get();
        if depth >= MAX_DEPTH {
            return Err(Refused::TooDeep);
        }
        DEPTH.set(depth + 1);
        Ok(Self(depth))
    }
}

impl Drop for Depth {
    fn drop(&mut self) {
        DEPTH.set(self.0);
    }
}

/// The players `line` of `sender` goes to first ([`lead::players`]).
pub fn led(
    global: &dyn PluginFrame,
    world: WorldId,
    sender: &Sender,
    line: &str,
) -> Option<Vec<u128>> {
    add_late_plugin_commands(global);
    let source = absent_source(global, world, sender)?;
    let parts = global.parts();
    let parsed = (parts.systems.commands()).parse_command(command_of(line), &source);
    lead::players(&parsed.ok()?, &source, &parts)
}

/// Runs `line` for the players of `led` that are in `world`. The sender may be anywhere.
pub fn run_led(
    world: &mut dyn PluginLevel,
    global: &dyn PluginFrame,
    sender: &Sender,
    led: &Led,
    line: &str,
) -> Result<Outcome, Refused> {
    let _depth = Depth::enter()?;
    let id = world.id();
    // What the plugin ran before may still wait for this world.
    if global.commands_wait(id) {
        let ports = world.ports_mut().map_err(|_| Refused::NotWhole)?;
        ports.run_waiting_commands();
    }
    let sandboxed = soulshale_plugin_host::api::calling_sandboxed();
    let source = led_source(world.entities(), id, global, sender, sandboxed);
    let source = source.ok_or(Refused::NoSender)?;
    Ok(run_as(world, global, &source, Some(led), line))
}

/// [`run_led`] in `world` in its turn, behind the commands that wait there.
pub fn led_in_turn(
    frame: &Arc<dyn PluginFrame>,
    world: WorldId,
    sender: Sender,
    led: &Arc<Led>,
    line: &str,
) {
    let sandboxed = soulshale_plugin_host::api::calling_sandboxed();
    let (global, led, line) = (Arc::clone(frame), Arc::clone(led), line.to_owned());
    handover::in_world(frame.commands(), world, move |env| {
        let source = led_source(&env.level.entities, world, &*global, &sender, sandboxed);
        if let Some(source) = source {
            run_parsed(env, &*global, &source, Some(&led), &line);
            soulshale_command_exec::scoreboard::flush(env.global);
        }
    });
}

/// The source of a line of `sender`, who may be anywhere, that starts in `world`.
fn led_source(
    entities: &Entities,
    world: WorldId,
    global: &dyn PluginFrame,
    sender: &Sender,
    sandboxed: bool,
) -> Option<CommandSource> {
    let mut source = absent_source(global, world, sender)?;
    if let &Sender::Player(uuid) = sender {
        source.entity = sender_entity(entities, world, global, uuid).map(Arc::new);
    }
    source.sandboxed = sandboxed;
    Some(source)
}

/// The player `uuid` as the entity of a source, wherever it is.
fn sender_entity(
    entities: &Entities,
    world: WorldId,
    global: &dyn PluginFrame,
    uuid: u128,
) -> Option<SourceEntity> {
    if let Some(id) = entities.player_by_uuid(uuid) {
        return Some(select::local(entities, world, id)?.source_entity());
    }
    let kind = soulshale_data::entity::ids::PLAYER;
    let players = &global.parts().roster.players;
    players.with(crate::player_list::Uuid(uuid), |p| SourceEntity {
        uuid,
        world: p.world,
        id: None,
        kind,
        name: p.name.clone(),
        custom: None,
        type_name: None,
        eye_height: f64::from(kind.info().eye_height),
    })
}

/// Whether `line` of `sender` on `world` names a known command and parses, for a line that runs
/// later; else the sender gets the error now. `None` for a sender no longer there.
pub fn parses(
    global: &dyn PluginFrame,
    world: WorldId,
    sender: &Sender,
    line: &str,
) -> Option<Outcome> {
    add_late_plugin_commands(global);
    let source = absent_source(global, world, sender)?;
    let command = command_of(line);
    let mut outcome = Outcome::default();
    if !command.is_empty() {
        parsed(global, &source, command, &mut outcome);
    }
    Some(outcome)
}

/// What a waiting `line` may do to players ([`lead::touches`]); nothing, when it does not parse.
pub fn touches(global: &dyn PluginFrame, world: WorldId, sender: &Sender, line: &str) -> Touches {
    let Some(source) = absent_source(global, world, sender) else {
        return Touches::NOTHING;
    };
    let commands = global.parts().systems.commands();
    let parsed = commands.parse_command(command_of(line), &source);
    parsed.map_or(Touches::NOTHING, |parsed| lead::touches(&parsed))
}

/// A line that changes the items or effects of one player it names ([`apart`]).
#[derive(Debug)]
pub struct ApartLine {
    parsed: Parsed<CommandId>,
    pub player: u128,
    pub touches: Touches,
}

impl ApartLine {
    /// `None` for any other line.
    pub fn of(
        global: &dyn PluginFrame,
        world: WorldId,
        sender: &Sender,
        line: &str,
    ) -> Option<Self> {
        // A program counts what its lines do as they run.
        if matches!(sender, Sender::Program(_)) {
            return None;
        }
        add_late_plugin_commands(global);
        let source = absent_source(global, world, sender)?;
        let parts = global.parts();
        let parsed = parts.systems.commands();
        let parsed = parsed.parse_command(command_of(line), &source).ok()?;
        let (player, touches) = apart::player(&parsed, &source, &parts)?;
        Some(Self {
            parsed,
            player,
            touches,
        })
    }

    /// Runs it on its player `id` of `entities`, which are lent apart from `level` of `world`; what it
    /// leaves for the level.
    pub fn run(
        &self,
        global: &dyn PluginFrame,
        sender: &Sender,
        (level, entities, world): (&Level, &mut Entities, WorldId),
        id: EntityId,
    ) -> Result<(Outcome, Option<apart::Later>), Refused> {
        let _depth = Depth::enter()?;
        let sandboxed = soulshale_plugin_host::api::calling_sandboxed();
        let source = led_source(entities, world, global, sender, sandboxed);
        let source = source.ok_or(Refused::NoSender)?;
        let parts = global.parts();
        let ran = apart::run(&self.parsed, &source, &parts, (level, entities, world), id);
        let mut outcome = Outcome {
            known: true,
            parsed: true,
            ..Outcome::default()
        };
        Ok(match ran.ok_or(Refused::NotWhole)? {
            Ok((result, later)) => {
                (outcome.successes, outcome.result) = (1, result);
                (outcome, later)
            }
            Err(e) => {
                if !source.silent {
                    source.send_failure(&parts, soulshale_command_exec::error_message(&e));
                }
                (outcome, None)
            }
        })
    }
}

/// The source of `sender` without its world at hand: enough to parse for it and to tell it an
/// error.
fn absent_source(
    global: &dyn PluginFrame,
    world: WorldId,
    sender: &Sender,
) -> Option<CommandSource> {
    let parts = global.parts();
    let (kind, level) = match sender {
        Sender::Console => (SourceKind::Console, 4),
        Sender::Program(program) => (SourceKind::Program(program.clone()), program.level()),
        &Sender::Remote(answer) => {
            let out = parts.systems.answers.running(answer).unwrap_or_default();
            let level = out.level();
            (SourceKind::Rcon(out), level)
        }
        &Sender::Player(uuid) => {
            let players = &parts.roster.players;
            let (name, sink) = players.with(crate::player_list::Uuid(uuid), |entry| {
                (entry.name.clone(), entry.sink.clone())
            })?;
            let level = soulshale_command_exec::permission_level(&parts, uuid);
            (SourceKind::Player { uuid, name, sink }, level)
        }
        Sender::Entity(_) => (SourceKind::Server, 0),
        Sender::Block(_) => (
            SourceKind::Server,
            soulshale_command_exec::syntax::level::GAMEMASTERS,
        ),
    };
    let spawn = parts.systems.game.command_position();
    let plugin = global.plugin_arc();
    Some(CommandSource::new(
        plugin,
        kind,
        level,
        world,
        spawn,
        (0.0, 0.0),
        None,
    ))
}

/// The command of a line, without a slash.
fn command_of(line: &str) -> &str {
    let command = line.trim();
    command.strip_prefix('/').unwrap_or(command)
}

/// Parses `command`; `outcome` tells whether it is known and parsed. Else `source` gets the
/// error.
fn parsed(
    global: &dyn PluginFrame,
    source: &CommandSource,
    command: &str,
    outcome: &mut Outcome,
) -> Option<Parsed<CommandId>> {
    let commands = global.parts().systems.commands();
    match commands.parse_command(command, source) {
        Ok(parsed) => {
            outcome.known = true;
            outcome.parsed = true;
            Some(parsed)
        }
        Err(e) => {
            outcome.known = commands.parse(command, source).nodes().next().is_some();
            send_error(source, &global.parts(), &e, command);
            None
        }
    }
}

/// Adds the command trees plugins registered since the last call and sends every player its
/// tree again; under the tree's lock, so concurrent callers add each tree once.
pub fn add_late_plugin_commands(global: &dyn PluginFrame) {
    if !global.plugin().plugins.late_commands_pending() {
        return;
    }
    {
        let mut tree = global
            .parts()
            .systems
            .commands
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(late) = global.plugin().plugins.late_command_trees() else {
            return;
        };
        let mut next = (**tree).clone();
        crate::command_tree::register(
            &mut next,
            &late,
            soulshale_command_exec::syntax::CommandId::Plugin,
        );
        soulshale_command_exec::block(&mut next, &global.parts().systems.blocked);
        *tree = Arc::new(next);
    }
    for player in global.parts().roster.players.snapshot() {
        soulshale_command_exec::listed_permissions_changed(&global.parts(), global, &player);
    }
}

fn source(
    entities: &Entities,
    id: WorldId,
    global: &dyn PluginFrame,
    sender: &Sender,
) -> Option<CommandSource> {
    let at_entity = |uuid: u128| {
        let entity = entities.store.by_uuid(uuid)?;
        let e = entities.store.get(entity)?;
        let target = select::local(entities, id, entity)?;
        Some((
            e.pos(),
            (e.rot().y_rot, e.rot().x_rot),
            target.source_entity(),
        ))
    };
    match sender {
        Sender::Console | Sender::Remote(_) | Sender::Program(_) => {
            let (kind, level) = match sender {
                Sender::Program(program) => (SourceKind::Program(program.clone()), program.level()),
                Sender::Remote(answer) => {
                    let out = global.parts().systems.answers.running(*answer);
                    let out = out.unwrap_or_default();
                    let level = out.level();
                    (SourceKind::Rcon(out), level)
                }
                _ => (SourceKind::Console, 4),
            };
            Some(CommandSource::new(
                global.plugin_arc(),
                kind,
                level,
                id,
                global.parts().systems.game.command_position(),
                (0.0, 0.0),
                None,
            ))
        }
        &Sender::Player(uuid) => soulshale_command_exec::player_source(
            entities,
            &global.parts(),
            global,
            entities.store.by_uuid(uuid)?,
            id,
        ),
        &Sender::Entity(uuid) => {
            let (pos, rot, entity) = at_entity(uuid)?;
            Some(CommandSource::new(
                global.plugin_arc(),
                SourceKind::Server,
                0,
                id,
                pos,
                rot,
                Some(entity),
            ))
        }
        &Sender::Block(pos) => Some(CommandSource::new(
            global.plugin_arc(),
            SourceKind::CommandBlock(Arc::new(soulshale_command_exec::source::BlockOutput::new(
                false,
                Component::text("@"),
            ))),
            soulshale_command_exec::syntax::level::GAMEMASTERS,
            id,
            pos,
            (0.0, 0.0),
            None,
        )),
    }
}

/// Runs `line` as `source`, only for the players `led` has in `world` where there is one.
fn run_as(
    world: &mut dyn PluginLevel,
    global: &dyn PluginFrame,
    source: &CommandSource,
    led: Option<&Led>,
    line: &str,
) -> Outcome {
    let id = world.id();
    let mut outcome = Outcome::default();
    world.with_others(&mut |level, frame, others| {
        // A command around this one may use some of them.
        let free = FreeLevels::of(others);
        let mut env = Env {
            frame,
            level,
            global: &global.parts(),
            world: id,
            others: OtherLevels::new(&free),
        };
        outcome = run_parsed(&mut env, global, source, led, line);
    });
    outcome
}

/// [`run_as`] in the world of `env`.
fn run_parsed(
    env: &mut Env<'_>,
    global: &dyn PluginFrame,
    source: &CommandSource,
    led: Option<&Led>,
    line: &str,
) -> Outcome {
    let command = command_of(line);
    let mut outcome = Outcome::default();
    if command.is_empty() {
        return outcome;
    }
    let Some(parsed) = parsed(global, source, command, &mut outcome) else {
        return outcome;
    };
    let successes = Arc::new(AtomicI32::new(0));
    let sum = Arc::new(Accumulator::default());
    let callback = Callback::chain(
        &Callback::Count(Arc::clone(&successes)),
        &Callback::Accumulate(Arc::clone(&sum)),
    );
    if let SourceKind::Program(program) = &source.kind {
        // What goes on in another world counts there, and `DONE` waits for it.
        let (successes, sum) = (Arc::clone(&successes), Arc::clone(&sum));
        program.count_with(move || (successes.load(Ordering::Relaxed), sum.sum()));
    }
    let source = source.with_callback(Callback::chain(&source.callback, &callback));
    let mut engine = soulshale_command_exec::functions::new_engine(&global.parts(), source.world);
    let line = engine::Line {
        parsed: Arc::new(parsed),
        signed: None,
        prepared: None,
    };
    let changing = soulshale_command_exec::Changing::of(&line, &source, env);
    match led.map(|led| lead::sources(&line.parsed, &source, env, |uuid| led.reach(uuid))) {
        None => engine.queue_command(line, source, Callback::Empty),
        Some(Ok((stage, sources))) => engine.queue_sources(line, stage, source, sources),
        Some(Err(e)) => {
            send_error(&source, &global.parts(), &e, command);
            return outcome;
        }
    }
    engine.run_then(env, false, move |env, _| {
        if let Some(changing) = changing {
            changing.publish(env);
        }
    });
    outcome.successes = successes.load(Ordering::Relaxed);
    outcome.result = sum.sum();
    outcome
}
