//! `soulshale.commands` for plugins: console commands and command trees of players.

use std::sync::Arc;

use soulshale_abi::commands::{CommandResult, Sender, ServerCommand, sender};
use soulshale_abi::{Str, Uuid, WorldHandle};
use soulshale_game::level::Level;
use soulshale_plugin_host::api::{
    Caller, CommandsGlobal, CommandsWrite, Error, Owned as _, Result, Subject,
};
use soulshale_plugin_host::{Led, PluginHost, Touches, is_program};

use soulshale_command_exec::source::AnswerError;
use soulshale_server_state::WorldId;

use super::{LevelView, PluginWorld, Services};
use crate::plugin_run::{self, Outcome, Refused};

impl CommandsGlobal for Services {
    fn run_console(&self, caller: &Caller<'_>, line: &str) -> Result<()> {
        let frame = self.live()?;
        log::debug!("[{}] runs the console command: {line}", caller.id());
        let sandboxed = caller.limited() || soulshale_plugin_host::api::calling_sandboxed();
        if frame.console(line.to_owned(), sandboxed, caller.id()) {
            Ok(())
        } else {
            Err(Error::wrong_phase())
        }
    }

    fn update(&self, _caller: &Caller<'_>, player: Uuid) -> Result<()> {
        let global = self.frame.upgrade().ok_or_else(Error::wrong_phase)?;
        let player = player.to_u128();
        if global
            .parts()
            .roster
            .players
            .connection(crate::player_list::Uuid(player))
            .is_none()
        {
            return Err(Error::not_found("the player is offline"));
        }
        soulshale_command_exec::permissions_changed(&global.parts(), &*self.live()?, player);
        Ok(())
    }

    fn grant(
        &self,
        caller: &Caller<'_>,
        player: Uuid,
        node: &str,
        value: bool,
        ticks: u32,
    ) -> Result<u64> {
        let global = self.frame.upgrade().ok_or_else(Error::wrong_phase)?;
        super::permission_grants::grant(&*global, *caller, player, &[node], value, ticks)
    }

    fn grant_many(
        &self,
        caller: &Caller<'_>,
        player: Uuid,
        nodes: &[Str],
        value: bool,
        ticks: u32,
    ) -> Result<u64> {
        let global = self.frame.upgrade().ok_or_else(Error::wrong_phase)?;
        let nodes = nodes
            .iter()
            .map(|node| super::field_str(nodes, *node))
            .collect::<Result<Vec<_>>>()?;
        super::permission_grants::grant(&*global, *caller, player, &nodes, value, ticks)
    }

    fn revoke(&self, caller: &Caller<'_>, grant: u64) -> Result<()> {
        let global = self.frame.upgrade().ok_or_else(Error::wrong_phase)?;
        super::permission_grants::revoke(&*global, caller.id(), grant)
    }

    fn server_commands(
        &self,
        _caller: &Caller<'_>,
        out: &mut dyn FnMut(&ServerCommand),
    ) -> Result<()> {
        let global = self.frame.upgrade().ok_or_else(Error::wrong_phase)?;
        let owners = global.plugin().plugins.command_owners();
        let commands = global.parts().systems.commands();
        let root = commands
            .node(soulshale_command_exec::CommandDispatcher::ROOT)
            .ok_or_else(Error::wrong_phase)?;
        for node in root.children.iter().filter_map(|id| commands.node(*id)) {
            out(&ServerCommand {
                size: soulshale_abi::size_of::<ServerCommand>(),
                name: Str::new(node.name()),
                permission: Str::new(node.requirement.permission.unwrap_or("")),
                level: u32::from(node.requirement.level),
                alias: u32::from(node.redirect.is_some()),
                owner: Str::new(owners.get(node.name()).map_or("", String::as_str)),
            });
        }
        Ok(())
    }

    fn storage(&self, _caller: &Caller<'_>, id: &str) -> Result<Vec<u8>> {
        let id = storage_id(id)?;
        let global = self.frame.upgrade().ok_or_else(Error::wrong_phase)?;
        let data = global.parts().systems.game.storage().get(&id).cloned();
        let mut out = Vec::new();
        soulshale_nbt::write::write_named("", &data.unwrap_or_default(), &mut out)
            .map_err(|_| Error::code(soulshale_abi::status::ERROR))?;
        Ok(out)
    }

    fn set_storage(&self, caller: &Caller<'_>, id: &str, mut nbt: &[u8]) -> Result<()> {
        let id = storage_id(id)?;
        let mut data =
            soulshale_nbt::read::read_named(&mut nbt, &mut soulshale_nbt::read::Budget::file())
                .map_err(|_| Error::invalid("the data is no NBT compound"))?;
        // A command storage never holds a `-0.0` (see `soulshale_command_exec::data::change`).
        data.positive_zeros();
        let global = self.frame.upgrade().ok_or_else(Error::wrong_phase)?;
        log::debug!("[{}] sets the command storage {id}", caller.id());
        global.parts().systems.game.storage().set(&id, data);
        Ok(())
    }

    fn storage_keys(&self, _caller: &Caller<'_>, out: &mut dyn FnMut(&Str)) -> Result<()> {
        let global = self.frame.upgrade().ok_or_else(Error::wrong_phase)?;
        // Copied before the plugin's sink runs: it may call back into the storage.
        let ids: Vec<String> = global
            .parts()
            .systems
            .game
            .storage()
            .keys()
            .cloned()
            .collect();
        for id in &ids {
            out(&Str::new(id));
        }
        Ok(())
    }

    fn answer(&self, _caller: &Caller<'_>, answer: u64, text: &str) -> Result<()> {
        let global = self.frame.upgrade().ok_or_else(Error::wrong_phase)?;
        if is_program(answer) {
            return global.plugin().plugins.answer_program(answer, text);
        }
        let answers = &global.parts().systems.answers;
        answers.append(answer, text).map_err(answer_error)
    }

    fn hold_answer(&self, caller: &Caller<'_>, answer: u64) -> Result<u64> {
        let global = self.frame.upgrade().ok_or_else(Error::wrong_phase)?;
        if is_program(answer) {
            let plugins = &global.plugin().plugins;
            return plugins.hold_program(answer, caller.id());
        }
        let answers = &global.parts().systems.answers;
        answers.hold(answer, caller.id()).map_err(answer_error)
    }

    fn release_answer(&self, caller: &Caller<'_>, hold: u64) -> Result<()> {
        let global = self.frame.upgrade().ok_or_else(Error::wrong_phase)?;
        let released = if is_program(hold) {
            let plugins = &global.plugin().plugins;
            plugins.release_program(hold, caller.id())
        } else {
            global.parts().systems.answers.release(hold, caller.id())
        };
        if released {
            Ok(())
        } else {
            Err(Error::not_found("no such hold of the plugin"))
        }
    }
}

fn answer_error(e: AnswerError) -> Error {
    match e {
        AnswerError::Gone => Error::not_found("no remote command runs there"),
        AnswerError::Limit => Error::code(soulshale_abi::status::LIMIT),
    }
}

/// The part of a [`Sender`] every plugin sends: before 1.9 the record ends before `answer`.
const SENDER_SIZE: usize = std::mem::offset_of!(Sender, answer);

/// The remote console `from` names.
fn sender_answer(from: &Sender) -> Option<u64> {
    if (from.size as usize) < SENDER_SIZE.saturating_add(size_of::<u64>()) {
        return None;
    }
    Some(from.answer).filter(|answer| *answer != 0)
}

/// A command storage id in its full form (`minecraft:` when it has no namespace).
fn storage_id(id: &str) -> Result<String> {
    soulshale_command::values::normalize_identifier(id)
        .ok_or_else(|| Error::invalid("the id is no resource location"))
}

impl CommandsWrite for PluginWorld<'_> {
    fn run(&mut self, _world: WorldHandle, from: &Sender, line: &str) -> Result<CommandResult> {
        let who = sender_of(&self.1.plugin().plugins, from)?;
        let ran = plugin_run::run(self.0, self.1, &who, line);
        ran.map(result_of).map_err(|why| refused(&why))
    }
}

fn refused(why: &Refused) -> Error {
    match why {
        Refused::NoSender => Error::not_found("the sender is not in the world"),
        Refused::Closed => Error::not_found("no such open sender"),
        Refused::NotWhole => Error::wrong_owner(),
        Refused::TooDeep => Error::new(
            soulshale_abi::status::ERROR,
            "commands run from commands nest too deep",
        ),
    }
}

impl PluginWorld<'_> {
    /// The part of the line `led` has in this world.
    pub(super) fn led_line(
        &mut self,
        led: &Led,
        from: &Sender,
        line: &str,
    ) -> Result<CommandResult> {
        let who = sender_of(&self.1.plugin().plugins, from)?;
        let ran = plugin_run::run_led(self.0, self.1, &who, led, line);
        ran.map(result_of).map_err(|why| refused(&why))
    }
}

impl PluginWorld<'_> {
    /// [`Self::led_line`] in the world `at`, behind the commands that wait there.
    pub(super) fn led_line_in(
        &mut self,
        at: WorldHandle,
        led: &Arc<Led>,
        from: &Sender,
        line: &str,
    ) -> Result<()> {
        let who = sender_of(&self.1.plugin().plugins, from)?;
        let at = WorldId(u16::try_from(at.index).map_err(|_| Error::invalid("no such world"))?);
        plugin_run::led_in_turn(&self.0.plugin_frame(), at, who, led, line);
        Ok(())
    }
}

/// Lines that go to players first ([`Led`]).
impl Services {
    pub(super) fn led_players(&self, from: &Sender, world: WorldHandle, line: &str) -> Option<Led> {
        let frame = self.frame.upgrade()?;
        let parts = frame.parts();
        let players = &parts.roster.players;
        players.last_world(|p| u32::from(p.world.0) != world.index)?;
        let who = sender_of(&frame.plugin().plugins, from).ok()?;
        let id = WorldId(u16::try_from(world.index).ok()?);
        let led = plugin_run::led(&*frame, id, &who, line)?;
        led.iter()
            .any(|&p| {
                players
                    .world_of(crate::player_list::Uuid(p))
                    .is_some_and(|w| w != id)
            })
            .then(|| Led::new(led))
    }
}

impl CommandsWrite for LevelView<'_> {
    fn run(&mut self, world: WorldHandle, from: &Sender, line: &str) -> Result<CommandResult> {
        let mut result = None;
        self.on_standing(&mut |level| result = Some(level.run(world, from, line)));
        result.unwrap_or_else(|| self.line_apart(None, from, line))
    }
}

/// The sender `from` names.
fn sender_of(plugins: &PluginHost, from: &Sender) -> Result<plugin_run::Sender> {
    if (from.size as usize) < SENDER_SIZE {
        return Err(Error::invalid("the sender record is too short"));
    }
    Ok(match from.kind {
        sender::CONSOLE => match sender_answer(from) {
            Some(answer) if is_program(answer) => {
                return Err(Error::invalid("a program is no console"));
            }
            Some(answer) => plugin_run::Sender::Remote(answer),
            None => plugin_run::Sender::Console,
        },
        sender::PLAYER => plugin_run::Sender::Player(from.entity.to_u128()),
        sender::ENTITY => plugin_run::Sender::Entity(from.entity.to_u128()),
        sender::COMMAND_BLOCK => plugin_run::Sender::Block(soulshale_base::Vec3::new(
            from.pos.x, from.pos.y, from.pos.z,
        )),
        // The host put the number of the line there.
        sender::PROGRAM => sender_answer(from)
            .and_then(|id| plugins.program_line(id, from.entity.to_u128()))
            .map(plugin_run::Sender::Program)
            .ok_or_else(|| Error::not_found("no such open sender"))?,
        _ => return Err(Error::invalid("unknown sender kind")),
    })
}

fn result_of(outcome: Outcome) -> CommandResult {
    CommandResult {
        known: u32::from(outcome.known),
        parsed: u32::from(outcome.parsed),
        successes: outcome.successes,
        result: outcome.result,
    }
}

impl LevelView<'_> {
    /// What a line that waits for the world's next apply point answers
    /// ([`soulshale_plugin_host::api::Owned::command_ahead`]).
    pub(super) fn parses(&self, from: &Sender, line: &str) -> Option<CommandResult> {
        let frame = self.stacks.frame.get().and_then(std::sync::Weak::upgrade)?;
        let world = WorldId(u16::try_from(self.id).ok()?);
        let who = sender_of(&frame.plugin().plugins, from).ok()?;
        plugin_run::parses(&*frame, world, &who, line).map(result_of)
    }

    /// Runs a line that changes the items or effects of one player it names on that player, where the
    /// event does not let go of its whole level but the plugin's own writes to the player are made at
    /// once ([`plugin_run::ApartLine`]): both then come in the plugin's order. Like those writes it
    /// changes the player's only copy, which the event's place reads again. `WRONG_OWNER`, with
    /// nothing done, for any other line, where the event does not lend the player, and behind what
    /// waits and may do the same: then it waits too. `led`: only for a player with a turn left.
    pub(super) fn line_apart(
        &mut self,
        led: Option<&Led>,
        from: &Sender,
        line: &str,
    ) -> Result<CommandResult> {
        let wrong_owner = Error::wrong_owner;
        let behind = self.behind.filter(|_| self.command.is_none());
        let behind = behind.ok_or_else(wrong_owner)?;
        let frame = self.stacks.frame.get().and_then(std::sync::Weak::upgrade);
        let frame = frame.ok_or_else(wrong_owner)?;
        let world = WorldId(u16::try_from(self.id).map_err(|_| wrong_owner())?);
        let who = sender_of(&frame.plugin().plugins, from)?;
        let line = plugin_run::ApartLine::of(&*frame, world, &who, line);
        let line = line.ok_or_else(wrong_owner)?;
        let player = Uuid::from_u128(line.player);
        if behind.lines_wait().meets(line.touches) || led.is_some() && frame.commands_wait(world) {
            return Err(wrong_owner());
        }
        if line.touches.items {
            // The slot of an item that takes damage changes with its event. A write to the cursor
            // that waits has its turn before the line.
            let settled = !behind.wears() && self.settle_items(behind, line.player);
            if !settled || behind.moves_items(&Subject::Entity(player)) {
                return Err(wrong_owner());
            }
        } else if self.event_entities().is_err() || behind.waits_for(line.player) {
            // The plugin's own effects wait there too.
            return Err(wrong_owner());
        }
        let (outcome, later) = self
            .on_player_apart(line.player, |level, entities, id| {
                if led.is_some_and(|led| !led.reach(line.player)) {
                    return Err(Refused::NotWhole);
                }
                line.run(&*frame, &who, (level, entities, world), id)
            })?
            .map_err(|why| refused(&why))?;
        if line.touches.items {
            self.stacks.link_inventory(self.id);
        }
        soulshale_plugin_host::api::Owned::wrote(self, player);
        if let Some(later) = later {
            let mut later = Some(later);
            let write = move |world: &mut dyn soulshale_plugin_host::api::World| {
                let level = world.level_mut().and_then(|l| l.downcast_mut::<Level>());
                let level = level.ok_or_else(Error::wrong_owner)?;
                if let Some(later) = later.take() {
                    later(level);
                }
                Ok(())
            };
            behind.push_own(self.handle(), None, Box::new(write));
        }
        Ok(result_of(outcome))
    }

    /// What such a line may do to players
    /// ([`soulshale_plugin_host::api::Owned::command_touches`]).
    pub(super) fn touches(&self, from: &Sender, line: &str) -> Touches {
        let frame = self.stacks.frame.get().and_then(std::sync::Weak::upgrade);
        let world = u16::try_from(self.id).map(WorldId);
        let (Some(frame), Ok(world)) = (frame, world) else {
            return Touches::ALL;
        };
        let who = sender_of(&frame.plugin().plugins, from);
        who.map_or(Touches::ALL, |who| {
            plugin_run::touches(&*frame, world, &who, line)
        })
    }
}
