//! Commands that count what they change (`/clear`, `/effect`, `/recipe` …) on players of worlds
//! not at hand: what they report is what came of it there.
//!
//! The commands that teleport ([`crate::teleport`]) ask too: whoever is on the way into another
//! world is an answer that is not there yet.
//!
//! The command runs twice. First it asks ([`Asked::Asks`]): it changes the targets at hand at once
//! and sends the change of each other one to its world, in the order of everything else sent there.
//! The execution then waits, and goes on in its own world once the last of them answered: the
//! command runs again with the answers ([`Asked::Told`]), changes nothing, and reports, stores and
//! returns them. The lines after it follow. No thread waits. A player gone for good counts 0.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use soulshale_command::error::CommandError;
use soulshale_command::selector::Order;
use soulshale_command::{GameValue, Parsed, SlotSourceArg};
use soulshale_game::level::Level;
use soulshale_world::entity::EntityId;

use soulshale_protocol::text::Component;

use crate::engine::{self, Callback, Line};
use crate::select::{self, Target};
use crate::source::CommandSource;
use crate::syntax::{AttributeOp, CommandId, ExperienceOp, ItemOp};
use crate::{CommandFrame, Env, Parts, WorldId, handover, items, teleport};

/// What a command did to one target: how much it counts, or why it fails.
type Answer = Result<i32, CommandError>;

/// The part of a command on targets of several worlds a source runs.
#[derive(Debug)]
pub enum Asked {
    /// It changes the targets, there or here.
    Asks(Reply),
    /// It reports what came of that.
    Told(Arc<Answers>),
}

/// The targets of a command and what it did to each.
#[derive(Debug, Default)]
pub struct Answers {
    targets: OnceLock<Vec<Target>>,
    told: Mutex<HashMap<u128, Answer>>,
    /// What a command that teleports returns and says once everyone arrived.
    result: OnceLock<Answer>,
    message: OnceLock<Component>,
}

impl Answers {
    /// Whom a teleport into another world turns once they are there (`facing`).
    pub(crate) fn looking(&self) -> &[Target] {
        self.targets.get().map_or(&[], Vec::as_slice)
    }

    /// The end of a command that teleports.
    pub(crate) fn report(&self, source: &CommandSource, global: &Parts<'_>) -> Answer {
        let result = self.result.get().cloned().unwrap_or(Ok(0))?;
        if let Some(message) = self.message.get() {
            source.send_success(global, message.clone(), true);
        }
        Ok(result)
    }
}

/// Where the answers of the targets go. The execution goes on when the last of these is dropped,
/// told or with its world.
#[derive(Clone, Debug)]
pub struct Reply {
    answers: Arc<Answers>,
    _waiting: Arc<Waiting>,
}

impl Reply {
    /// What the command did to the target `uuid`.
    pub fn tell(&self, uuid: u128, answer: Answer) {
        let told = &self.answers.told;
        let mut told = told.lock().unwrap_or_else(PoisonError::into_inner);
        told.insert(uuid, answer);
    }

    /// The command that teleports fails after all.
    pub(crate) fn fail(&self, e: CommandError) {
        let _ = self.answers.result.set(Err(e));
    }

    /// `targets` turn once they arrived.
    pub(crate) fn look_later(&self, targets: impl Iterator<Item = Target>) {
        let _ = self.answers.targets.set(targets.collect());
    }
}

type Rest = Box<dyn FnOnce(&mut Env<'_>) + Send>;

/// The rest of an execution, which goes on in its world once this is dropped.
pub(crate) struct Waiting {
    frame: Arc<dyn CommandFrame>,
    world: WorldId,
    rest: Mutex<Option<Rest>>,
}

impl Waiting {
    /// The execution of `env` waits.
    pub(crate) fn of(env: &Env<'_>) -> Arc<Self> {
        Arc::new(Self {
            frame: env.frame.arc(),
            world: env.world,
            rest: Mutex::default(),
        })
    }

    /// `rest` goes on once every target answered.
    pub(crate) fn then(&self, rest: impl FnOnce(&mut Env<'_>) + Send + 'static) {
        *self.rest.lock().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(rest));
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let rest = self.rest.get_mut().unwrap_or_else(PoisonError::into_inner);
        // A world that crashes in the middle of its answer takes the server with it.
        if let Some(rest) = rest.take()
            && !std::thread::panicking()
        {
            handover::in_world(&*self.frame, self.world, rest);
        }
    }
}

impl std::fmt::Debug for Waiting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Waiting").finish_non_exhaustive()
    }
}

/// The argument with the targets of a command that has to ask: what it reports depends on what it
/// finds there. The others report the same whatever they find (`/give`), change nothing there
/// (`/enchant`), or know it from what the player's world publishes (`/tag`).
fn asks(parsed: &Parsed<CommandId>) -> Option<&'static str> {
    let source_slots = || {
        let slots = parsed.args.game("slots");
        matches!(slots, Some(GameValue::SlotSource(SlotSourceArg::Source(_))))
    };
    match parsed.command {
        CommandId::Clear
        | CommandId::EffectGive { .. }
        | CommandId::EffectClear
        | CommandId::RecipeGive
        | CommandId::RecipeTake
        | CommandId::Advancement { .. } => Some("targets"),
        CommandId::Damage
        | CommandId::Experience {
            op: ExperienceOp::Set,
            ..
        }
        | CommandId::Attribute(
            AttributeOp::BaseSet | AttributeOp::BaseReset | AttributeOp::ModifierAdd(_),
        ) => Some("target"),
        CommandId::Item(op) if op == ItemOp::Modify || source_slots() => Some("target"),
        _ => None,
    }
}

/// Whether a target of the command that has to ask is in a world not at hand.
fn asks_away(line: &Line, source: &CommandSource, env: &mut Env<'_>) -> Option<()> {
    let selector = line.parsed.args.selector(asks(&line.parsed)?)?;
    let own = source.entity.as_ref().filter(|e| e.world == source.world);
    if selector.world_limited || selector.current_entity && own.is_some() || env.has_all() {
        return None;
    }
    // Only players are found in a world not at hand.
    let players = &env.global.roster.players;
    players.last_world(|p| !env.has(p.world))?;
    // A random choice is made once, by the command: here all it may choose from count.
    let mut all = std::borrow::Cow::Borrowed(selector);
    if selector.order == Order::Random || selector.includes_entities {
        let all = all.to_mut();
        (all.order, all.max_results) = (Order::Arbitrary, i32::MAX);
        all.includes_entities = false;
    }
    let found = env.at(source.world, |env| {
        select::optional_unnamed(env, source, &all)
    });
    (!found.ok()?.iter().all(|t| env.has(t.world))).then_some(())
}

/// Runs the asking part of `line` when it has to ask a world that is not at hand or may send
/// somebody into another one: the source that reports, and what the execution waits for (`None`:
/// all answered already).
pub(crate) fn ask(
    line: &Line,
    source: &CommandSource,
    env: &mut Env<'_>,
) -> Option<(CommandSource, Option<Arc<Waiting>>)> {
    if source.asked.is_some() {
        return None;
    }
    let sends = teleport::may_send_away(&line.parsed, source, env);
    if !sends {
        asks_away(line, source, env)?;
    }
    let answers = Arc::new(Answers::default());
    let waiting = Waiting::of(env);
    let mut asking = source.with_callback(Callback::Empty);
    asking.silent |= !sends;
    asking.asked = Some(Arc::new(Asked::Asks(Reply {
        answers: Arc::clone(&answers),
        _waiting: Arc::clone(&waiting),
    })));
    // The reporting part fails the same way.
    let result = engine::execute(line, &asking, env);
    if sends {
        // One that failed on the way says so already.
        let _ = answers.result.set(result);
    }
    drop(asking);
    let mut told = source.clone();
    told.asked = Some(Arc::new(Asked::Told(answers)));
    let waits = Arc::strong_count(&waiting) > 1;
    Some((told, waits.then_some(waiting)))
}

/// What a command that teleports has to report, once everyone arrived.
pub(crate) fn arrived(source: &CommandSource) -> Option<&Answers> {
    match source.asked.as_deref()? {
        Asked::Told(answers) => Some(answers),
        Asked::Asks(_) => None,
    }
}

/// The feedback of a command that teleports: once everyone arrived.
pub(crate) fn moved(source: &CommandSource, global: &Parts<'_>, message: Component) {
    match source.asked.as_deref() {
        Some(Asked::Asks(reply)) => {
            let _ = reply.answers.message.set(message);
        }
        _ => source.send_success(global, message, true),
    }
}

/// The targets of a command: those it asked, once it reports.
pub fn targets(
    source: &CommandSource,
    select: impl FnOnce() -> Result<Vec<Target>, CommandError>,
) -> Result<Vec<Target>, CommandError> {
    match source.asked.as_deref() {
        None => select(),
        Some(Asked::Asks(reply)) => {
            let found = select()?;
            let _ = reply.answers.targets.set(found.clone());
            Ok(found)
        }
        Some(Asked::Told(answers)) => match answers.targets.get() {
            Some(targets) => Ok(targets.clone()),
            None => select(),
        },
    }
}

/// [`targets`] of a command with a single one.
pub fn target(
    source: &CommandSource,
    select: impl FnOnce() -> Result<Target, CommandError>,
) -> Result<Target, CommandError> {
    let mut found = targets(source, || select().map(|t| vec![t]))?;
    let none = || CommandError::new("argument.entity.notfound.entity", vec![]);
    found.pop().ok_or_else(none)
}

/// What came of the target `uuid`, when the command only reports: it must not change it again.
pub fn told(source: &CommandSource, uuid: u128) -> Option<Answer> {
    let Some(Asked::Told(answers)) = source.asked.as_deref() else {
        return None;
    };
    let told = answers.told.lock().unwrap_or_else(PoisonError::into_inner);
    Some(told.get(&uuid).cloned().unwrap_or(Ok(0)))
}

/// Whether the command only reports what came of its targets.
pub fn reports(source: &CommandSource) -> bool {
    matches!(source.asked.as_deref(), Some(Asked::Told(_)))
}

/// Where the answer goes when the command asks.
pub fn reply(source: &CommandSource) -> Option<Reply> {
    match source.asked.as_deref()? {
        Asked::Asks(reply) => Some(reply.clone()),
        Asked::Told(_) => None,
    }
}

/// Changes a target with `f`: at once when its world is at hand, else there, for the reporting
/// part ([`ask`]).
pub fn on_target(
    env: &mut Env<'_>,
    source: &CommandSource,
    target: &Target,
    f: impl FnOnce(&mut Level, EntityId) -> Answer + Send + 'static,
) -> Answer {
    let uuid = target.uuid;
    if let Some(told) = told(source, uuid) {
        return told;
    }
    let reply = reply(source);
    let mut f = Some(f);
    let now = env.in_target(target, |level, id| f.take().map(|f| f(level, id)));
    if let Some(answer) = now.flatten() {
        if let Some(reply) = reply {
            reply.tell(uuid, answer.clone());
        }
        return answer;
    }
    // Without anybody to tell, nothing is changed.
    if let (Some(f), Some(reply)) = (f, reply) {
        items::change_player(env.frame, target.world, uuid, move |level, id| {
            reply.tell(uuid, f(level, id));
        });
    }
    Ok(0)
}
