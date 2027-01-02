//! What command execution reaches of the server: the parts of its state that commands use
//! ([`Parts`]) and the server-side services behind [`CommandFrame`], grouped by purpose. A
//! world of another thread is reached through [`WorldPorts`]. Commands are no hot path, so
//! the frame is a trait object.

use std::borrow::Cow;
use std::sync::Arc;

use crate::syntax::CommandId;
use soulshale_base::Vec3;
use soulshale_command::error::CommandError;
use soulshale_command::{Parsed, SuggestionsBuilder};
use soulshale_game::entities::Entities;
use soulshale_game::level::Level;
use soulshale_nbt::Compound;
use soulshale_protocol::SharedPacket;
use soulshale_protocol::text::Component;
use soulshale_server_state::WorldId;
use soulshale_server_state::parts::{Roster, Ticking, WorldState};
use soulshale_world::entity::EntityId;

use crate::{CommandSource, Env, SourceKind, Systems};

/// The parts of the server-wide state that command execution uses, each with its own owner:
/// who is online, the shared game state, the game systems and the tick rate.
#[derive(Clone, Copy, Debug)]
pub struct Parts<'a> {
    /// Online players, operators, chat settings. Owner: login and the player handling.
    pub roster: &'a Roster,
    /// Game time, game rules, dimensions, game data. Owner: the level and world handling.
    pub world: &'a WorldState,
    /// Scoreboard, functions, tags, data packs, the command tree. Owner: command execution.
    pub systems: &'a Systems,
    /// The server clock and `/tick`'s state. Owner: the tick loop.
    pub ticking: &'a Ticking,
}

/// Work for a world's owner, with the world's ports.
pub type WorldTask = Box<dyn FnOnce(&mut dyn WorldPorts) + Send + 'static>;

/// What replaces Vanilla's error lines for a command no node of the tree matched (Bukkit's
/// `UnknownCommandEvent`).
#[derive(Debug)]
pub enum UnknownCommand {
    /// Vanilla's error lines.
    Vanilla,
    /// Nothing: a plugin hid the message.
    Hidden,
    /// A plugin's message.
    Plugin(Box<Component>),
}

/// A message a command is about to send, for the plugins (`COMMAND_MESSAGE`).
#[derive(Clone, Copy, Debug)]
pub struct SentMessage<'a> {
    /// The player the command runs as.
    pub player: Option<u128>,
    /// The message with its selectors resolved.
    pub message: &'a Component,
    /// Which command it is, one of `message_command`.
    pub command: u32,
    /// The players who get it, in the order of the delivery; `None` for everyone.
    pub recipients: Option<&'a [u128]>,
}

/// What becomes of the message a command sends (`COMMAND_MESSAGE`).
#[derive(Debug)]
pub enum CommandMessage {
    /// It is sent as it is.
    Kept,
    /// A plugin's message is sent in its place.
    Replaced(Box<Component>),
    /// A plugin cancelled it: nobody gets anything.
    Cancelled,
}

/// What a survival action of a command runs with: the level's entities and the game's survival
/// environment of the world (its plugin hooks included) and a mob context, outside the tick.
pub type SurvivalAction<'f> = &'f mut dyn FnMut(
    &Level,
    &mut Entities,
    &mut soulshale_game::survival::Env<'_>,
    &mut soulshale_game::mob::MobContext,
);

/// Why a save of all worlds did not succeed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotSaved {
    /// Something could not be written; the log has the error.
    Failed,
    /// A player or entity was on its way between two worlds all the time.
    Travelling,
    /// A chunk with entities was still loading its stored ones all the time.
    LoadingEntities,
}

impl std::fmt::Display for NotSaved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            NotSaved::Failed => "World save failed",
            NotSaved::Travelling => "a player or entity is still on its way between two worlds",
            NotSaved::LoadingEntities => "the entities of some chunks are still loading",
        })
    }
}

/// Receives the result of a save.
pub type AfterSave = Box<dyn FnOnce(Result<(), NotSaved>) + Send>;

/// The server as command execution sees it, implemented by the server. Its methods are
/// grouped by purpose and hand out no server internals as a whole.
pub trait CommandFrame: Send + Sync + 'static {
    // --- State and lifecycle ---

    /// The parts of the server state commands use.
    fn parts(&self) -> Parts<'_>;

    /// This frame, shared: for work that runs later or on another thread.
    fn arc(&self) -> Arc<dyn CommandFrame>;

    /// Queues `task` on the owner of `world`; false when the server or the world is gone.
    fn queue_in_world(&self, world: WorldId, task: WorldTask) -> bool;

    /// Whose turn it is while an execution waits for other worlds.
    fn turns(&self) -> &crate::turns::Turns;

    /// Saves every world (`/save-all`) over the next ticks, with `flush` also the light of the
    /// blocks changed so far, then passes the result to `then`. Returns false when the request
    /// could not be queued.
    fn save_all(&self, flush: bool, then: AfterSave) -> bool;

    /// Stops the server (`/stop`).
    fn stop(&self);

    /// Takes entity `id` out of `level` to enter another level at `pos` with the rotation
    /// (`Entity.teleportTo` to another level), with its motion along the relative delta axes of
    /// `relatives`: its saved form, `None` when it cannot move.
    fn take_entity(
        &self,
        level: &mut Level,
        id: EntityId,
        pos: Vec3,
        y_rot: f32,
        x_rot: f32,
        relatives: i32,
    ) -> Option<Compound>;

    /// Adds an entity [`CommandFrame::take_entity`] took to `level`.
    fn load_moved(&self, level: &mut Level, nbt: Compound);

    /// Runs `f` while `level`, the level of `world` an execution left for another world
    /// ([`Env::at`]), is lent to the plugin calls of the events `f` fires, whenever no command
    /// uses it: they reach it at once, as the commands inside `f` do.
    fn lend_left_level(
        &self,
        world: WorldId,
        level: &std::cell::RefCell<&mut Level>,
        f: &mut dyn FnMut(),
    ) {
        let _ = (world, level);
        f();
    }

    // --- The network edge: texts, settings, broadcasts to clients ---

    /// `Component.getString` in English, as the console and RCON show texts.
    fn english(&self, text: &Component) -> String;

    /// [`CommandFrame::english`] with colours as `§` codes, for the server console.
    fn console_text(&self, text: &Component) -> String;

    /// Whether the operators see what commands of `kind` (console, RCON) report
    /// (`broadcast-console-to-ops`, `broadcast-rcon-to-ops`).
    fn broadcasts_to_ops(&self, kind: &SourceKind) -> bool;

    /// A chat message to every player and the log (`PlayerList.broadcastChatMessage`), with
    /// `log_key` as the log line's translation.
    fn broadcast_chat(
        &self,
        message: &soulshale_game::player::ChatMessage,
        chat_type: &soulshale_protocol::chat::ChatTypeBound,
        log_key: &str,
    );

    /// Runs `send`, which sends a chat message of the player `sender` (0: of no player). Behind
    /// the messages of that player which still wait for plugins, as the clients refuse those of
    /// one player out of order; at once when none waits.
    fn send_in_turn(
        &self,
        sender: u128,
        send: Box<dyn FnOnce(&soulshale_server_state::parts::Roster) + Send>,
    );

    /// A world border packet to the players of `entities` who see the world's own border
    /// (not those a plugin gave a border of their own).
    fn broadcast_border(&self, entities: &Entities, packet: &Arc<SharedPacket>);

    // --- Plugin events ---

    /// Whether a plugin listens to the event `kind` (`soulshale_abi::events::event`).
    fn wants_event(&self, kind: u32) -> bool;

    /// Fires a game event of a command on `world` to the plugins; `level` is that world's
    /// level when the command has it at hand: the handlers read it.
    fn fire_event(
        &self,
        world: WorldId,
        level: Option<&mut Level>,
        event: &mut soulshale_game::hooks::Event,
    );

    /// Bukkit's `PlayerGameModeChangeEvent`: whether the change may happen. `at`: the
    /// player's level and world when the command has it at hand (the handlers read it).
    fn game_mode_change(
        &self,
        at: Option<(&mut Level, WorldId)>,
        player: u128,
        from: soulshale_config::GameMode,
        to: soulshale_config::GameMode,
    ) -> bool;

    /// Bukkit's `PlayerSpawnChangeEvent`: whether the respawn point of `player`, who is in the
    /// world `at`, may be set; handlers change it and read that world.
    fn spawn_change(
        &self,
        at: (WorldId, &mut Level),
        player: u128,
        change: &mut soulshale_game::hooks::SpawnChange,
    ) -> bool;

    /// Bukkit's `PlayerKickEvent`: the reason to kick with, `None` when a plugin kept the
    /// player. `cause`: a `soulshale_abi::events::kick_cause`; `level`: the player's level when
    /// the command has it at hand, which the handlers read and change as a plugin's command does.
    fn player_kick(
        &self,
        at: (WorldId, Option<&mut Level>),
        player: u128,
        reason: Component,
        cause: u32,
    ) -> Option<Component>;

    /// Bukkit's `UnknownCommandEvent`; `at`: the level and world the command runs in, which
    /// the handlers read; `from`: the player and the id of the RCON answer (0: none).
    fn unknown_command(
        &self,
        at: Option<(&mut Level, WorldId)>,
        from: (Option<u128>, u64),
        command: &str,
        message: &Component,
    ) -> UnknownCommand;

    /// Bukkit's `ServerCommandEvent`/`RemoteServerCommandEvent` (`sender`:
    /// `soulshale_abi::events::command_sender`; `from`: the RCON client's address and the id
    /// of its answer; `typed`: whether the line was typed at the server console): the line that
    /// runs, borrowed unless a handler set one, and whether a sandboxed plugin put it there,
    /// `None` when cancelled.
    fn server_command<'a>(
        &self,
        sender: u32,
        from: (&str, u64),
        typed: bool,
        command: &'a str,
    ) -> Option<(Cow<'a, str>, bool)>;

    /// Paper's `ServerCommandEvent` of a command block or command block minecart in `world`,
    /// whose level the handlers read: `pos` the block's corner or the minecart's position,
    /// `minecart` its UUID (0 for a block). Answers like [`Self::server_command`].
    fn block_command<'a>(
        &self,
        _at: (&mut Level, WorldId),
        _sender: (soulshale_base::Vec3, u128),
        command: &'a str,
    ) -> Option<(Cow<'a, str>, bool)> {
        Some((Cow::Borrowed(command), false))
    }

    /// Paper's `AsyncChatCommandDecorateEvent` of a `message` a command sends, in the world the
    /// command runs in, which the handlers read: what the plugins made of it.
    fn command_message(
        &self,
        _at: (&mut Level, WorldId),
        _message: &SentMessage<'_>,
    ) -> CommandMessage {
        CommandMessage::Kept
    }

    /// Bukkit's `PlayerCommandPreprocessEvent` with the player's world readable.
    fn player_command(
        &self,
        level: &mut Level,
        world: WorldId,
        player: u128,
        name: &str,
        command: &str,
    ) -> soulshale_plugin_host::TextDecision;

    /// Whether the plugin command `command` manages sandboxed plugins: none of them may run it.
    fn manages_sandbox(&self, _command: u64) -> bool {
        false
    }

    /// Runs the plugin command `command` of `source` with the command's world lent whole.
    fn plugin_command(
        &self,
        env: &mut crate::Env<'_>,
        source: &crate::source::CommandSource,
        command: u64,
        input: &str,
        args: &[soulshale_plugin_host::Arg],
    ) -> soulshale_plugin_host::CommandEnd;

    /// Whether a player has a plugin permission node (`standing`: its rights when nobody set it).
    fn has_permission(
        &self,
        player: u128,
        node: &str,
        standing: soulshale_plugin_host::Standing,
        at: Option<soulshale_plugin_host::Location>,
    ) -> bool;

    /// The permission level a plugin registered a node with, which every sender needs.
    fn permission_level(&self, node: &str) -> Option<u8>;

    /// What the plugins answer for a player's permission node, `None` when none decides.
    fn permission_answer(
        &self,
        player: u128,
        node: &str,
        standing: soulshale_plugin_host::Standing,
        at: Option<soulshale_plugin_host::Location>,
    ) -> Option<bool>;

    /// Whether plugins compute tab completions off the tick (Paper's async tab complete).
    fn async_suggestions(&self) -> bool;

    /// Runs `job` on the plugins' background thread.
    fn run_in_background(&self, job: Box<dyn FnOnce() + Send>);

    /// Bukkit's `TabCompleteEvent`: `Err` when cancelled, `Ok(Some(json))` when a plugin set
    /// the suggestions (`start` may move).
    fn tab_complete(
        &self,
        player: u128,
        line: &str,
        start: &mut u32,
        texts: &[&str],
    ) -> Option<Result<Option<String>, ()>>;

    // --- Diagnostics ---

    /// Whether anyone reads the players of other worlds as those published them.
    fn players_read_elsewhere(&self) -> bool;

    /// Publishes what a command made of the player `player` of `level` (all its players when
    /// `None`) for the readers in the other worlds, before the tick of `world` does.
    fn player_changed(&self, level: &Level, world: WorldId, player: Option<u128>);

    /// Records a command of the server itself (`origin`: console, server, RCON) in the session
    /// recording.
    fn record_command(&self, origin: &str, line: &str);

    /// Counts an own command that may change what a session replay compares.
    fn count_intervention(&self);

    // --- Commands of the server itself ---

    /// Runs a command that drives the server itself: `/soulshale` and the plugin listing
    /// (`/plugins`, `/version <plugin>`).
    fn run_server_command(
        &self,
        parsed: &Parsed<CommandId>,
        source: &CommandSource,
        env: &mut Env<'_>,
    ) -> Result<i32, CommandError>;

    /// Suggests what a provider of the plugins or of the server's own commands offers
    /// (plugin providers, `soulshale.config.*`, plugins, backups, forks, schedules); false when
    /// `provider` is not one of them.
    fn suggest_server(
        &self,
        provider: &str,
        source: &CommandSource,
        args: &soulshale_command::Args,
        builder: &mut SuggestionsBuilder<'_>,
    ) -> bool;

    /// `/reload` and `/datapack`: reloads the data packs `ids` (see `packs::reload` of the
    /// server); `cause` is the plugins' `soulshale_abi::events::reload_cause`. Its result comes
    /// as an event.
    fn reload_packs(&self, ids: &[String], source: &CommandSource, cause: u32);

    // --- Game services of the server ---

    /// Runs `action` once on the entities of `level` with the world's survival environment
    /// outside the tick (commands acting on any entity); delivers the effects.
    fn with_survival(&self, level: &mut Level, dimension: &str, action: SurvivalAction<'_>);

    /// Runs the explosion that waits in `level` to its end: damage, pushes and blocks.
    fn settle_explosion(&self, level: &mut Level, dimension: &str);

    /// `ServerPlayer.hurtServer` of player `id` of `level` by a command: whether it took damage.
    fn hurt_player(
        &self,
        level: &mut Level,
        dimension: &str,
        id: EntityId,
        source: soulshale_game::survival::DamageSource,
        amount: f32,
    ) -> bool;

    /// `ServerPlayer.kill` of player `id` of `level` by a command.
    fn kill_player(&self, level: &mut Level, dimension: &str, id: EntityId);

    /// Lets the players' advancement progress follow what a command changed.
    fn settle_advancements(&self, env: &mut Env<'_>, dimension: &str);

    /// The rewards of the advancements player `id` completed and the triggers they fire.
    fn grant_rewards(&self, env: &mut Env<'_>, id: EntityId);

    /// The level as data pack loot conditions read it.
    fn loot(&self) -> &dyn soulshale_game::loot::LootAccess;

    /// The loot access a level of this server installs.
    fn loot_access(&self) -> Arc<dyn soulshale_game::loot::LootAccess>;
}

impl std::fmt::Debug for dyn CommandFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CommandFrame")
    }
}

impl dyn CommandFrame {
    /// Queues `task` on the owner of `world`; false when the server or the world is gone.
    pub fn run_in_world(
        &self,
        world: WorldId,
        task: impl FnOnce(&mut dyn WorldPorts) + Send + 'static,
    ) -> bool {
        self.queue_in_world(world, Box::new(task))
    }

    /// [`Self::run_in_world`] for a command's part that changes the player (or other entity)
    /// `uuid` there ([`CommandFrame::player_changed`]), or where the player went when it changed
    /// worlds first.
    pub fn change_in_world(
        &self,
        world: WorldId,
        uuid: u128,
        task: impl FnOnce(&mut dyn WorldPorts) + Send + 'static,
    ) -> bool {
        self.queue_change(world, uuid, Box::new(task))
    }

    fn queue_change(&self, world: WorldId, uuid: u128, task: WorldTask) -> bool {
        self.run_in_world(world, move |w| {
            let id = w.id();
            let (level, frame) = w.level_and_frame();
            if crate::select::find_uuid(&level.entities, uuid).is_none()
                && let Some(now) = crate::items::moved_on(&frame.parts(), id, uuid)
            {
                frame.queue_change(now, uuid, task);
                return;
            }
            task(w);
            let (level, frame) = w.level_and_frame();
            if frame.players_read_elsewhere() {
                frame.player_changed(level, id, Some(uuid));
            }
        })
    }

    /// [`CommandFrame::with_survival`] with a result.
    pub fn with_entities<R>(
        &self,
        level: &mut Level,
        dimension: &str,
        f: impl FnOnce(
            &Level,
            &mut Entities,
            &mut soulshale_game::survival::Env<'_>,
            &mut soulshale_game::mob::MobContext,
        ) -> R,
    ) -> R {
        let mut f = Some(f);
        let mut result = None;
        self.with_survival(level, dimension, &mut |level, entities, env, cx| {
            if let Some(f) = f.take() {
                result = Some(f(level, entities, env, cx));
            }
        });
        match result {
            Some(result) => result,
            None => unreachable!("`with_survival` runs its action once"),
        }
    }
}

/// [`LootAccess::with_world`](soulshale_game::loot::LootAccess::with_world) with a result:
/// runs `f` once with the level as data pack loot conditions read it.
pub fn loot_world<R>(
    loot: &dyn soulshale_game::loot::LootAccess,
    level: &Level,
    entities: &Entities,
    this: Option<EntityId>,
    f: impl FnOnce(&dyn soulshale_game::loot::LootWorld) -> R,
) -> R {
    let mut f = Some(f);
    let mut result = None;
    loot.with_world(level, entities, this, &mut |world| {
        if let Some(f) = f.take() {
            result = Some(f(world));
        }
    });
    match result {
        Some(result) => result,
        None => unreachable!("`LootAccess::with_world` runs its action once"),
    }
}

/// A world's game state with the server's frame: all a command that runs in the world has.
pub trait LevelPorts {
    /// The world.
    fn id(&self) -> WorldId;

    /// The world's dimension name.
    fn dimension(&self) -> &str;

    /// The world's game state.
    fn level(&self) -> &Level;

    /// The world's game state, to change.
    fn level_mut(&mut self) -> &mut Level;

    /// The server's command frame.
    fn frame(&self) -> &dyn CommandFrame;

    /// The world's game state to change, with the frame next to it.
    fn level_and_frame(&mut self) -> (&mut Level, &dyn CommandFrame);

    /// Runs `f` with [`Self::level_and_frame`] and the levels of the other worlds this thread has
    /// at hand.
    fn with_others(
        &mut self,
        f: &mut dyn FnMut(&mut Level, &dyn CommandFrame, crate::OtherLevels<'_>),
    ) {
        let (level, frame) = self.level_and_frame();
        f(level, frame, crate::OtherLevels::none());
    }

    /// The world's entities.
    fn entities(&self) -> &Entities {
        &self.level().entities
    }

    /// The world's entities, to change.
    fn entities_mut(&mut self) -> &mut Entities {
        &mut self.level_mut().entities
    }
}

/// A world as commands reach it on its owner: from another world's command, or as the world
/// a console or RCON command runs on.
pub trait WorldPorts: LevelPorts {
    /// Runs `f` with the frame while the command does not use this world (an event before
    /// it runs): the plugin calls of this thread that `f` causes reach the world at once.
    fn idle(&mut self, f: &mut dyn FnMut(&dyn CommandFrame)) {
        f(self.frame());
    }

    /// Sets the world spawn the world's players respawn at (`setRespawnData`).
    fn set_spawn(&mut self, at: Vec3, yaw: f32);

    /// Pairs the entities added since the last tracking update with their viewers (after a
    /// command that summoned some).
    fn pair_added(&mut self);

    /// `Entity.teleportTo` of the entity or player `uuid` of this world to `world`;
    /// `relatives`: the delta axes along which it keeps its motion; `cause`: the plugins'
    /// teleport cause for a player (`None`: it fired already). With `hold` a command waits for
    /// it: it goes at the next halt, to chunks not loaded yet too.
    #[allow(clippy::too_many_arguments, reason = "the parts of one teleport")]
    fn teleport_to_world(
        &mut self,
        uuid: u128,
        world: WorldId,
        pos: Vec3,
        rotation: Option<(f32, f32)>,
        relatives: i32,
        cause: Option<u32>,
        hold: Option<crate::asked::Reply>,
    );

    /// `entities.move_to`: the entity `uuid` of this world (not a player) goes to `world` with
    /// what rides it once the chunks there are loaded; `relatives`: the motion it keeps. Whether
    /// it is here and can leave.
    fn send_stack(
        &mut self,
        uuid: u128,
        world: WorldId,
        pos: Vec3,
        rotation: (f32, f32),
        relatives: i32,
    ) -> bool;
}
