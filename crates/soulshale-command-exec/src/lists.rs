//! Who changes the access lists, for the plugins that hear of it, and the changes of the list of
//! operators (Vanilla's `OpCommand` and `DeOpCommand` and the plugins' calls).

use soulshale_abi::events::{changed_by, event};
use soulshale_game::hooks::{Event, EventKind};
use soulshale_game::level::Level;
use soulshale_plugin_host::api::{Caller, calling_plugin_id};

use crate::access::{OpChange, OpEntry};
use crate::source::{CommandSource, SourceKind};
use crate::{CommandFrame, Parts, WorldId};

/// Who changes an access list.
#[derive(Clone, Debug)]
pub struct ChangedBy {
    /// One of [`changed_by`].
    kind: u32,
    /// The player, 0 for none.
    player: u128,
    /// The id of the plugin whose call it is, empty for none.
    plugin: String,
}

impl ChangedBy {
    /// The sender of a command. What a plugin runs is its doing, except as a player.
    pub fn command(source: &CommandSource) -> ChangedBy {
        let plugin = match &source.kind {
            SourceKind::Program(program) => program.plugin().to_owned(),
            _ => match &source.plugin {
                Some(plugin) => plugin.to_string(),
                None => calling_plugin_id().unwrap_or_default(),
            },
        };
        let (kind, player) = match &source.kind {
            SourceKind::Player { uuid, .. } => (changed_by::PLAYER, *uuid),
            _ if !plugin.is_empty() => (changed_by::PLUGIN, 0),
            SourceKind::Console => (changed_by::CONSOLE, 0),
            SourceKind::Rcon(_) => (changed_by::RCON, 0),
            SourceKind::Server | SourceKind::CommandBlock(_) | SourceKind::Program(_) => {
                (changed_by::UNKNOWN, 0)
            }
        };
        ChangedBy {
            kind,
            player,
            plugin,
        }
    }

    /// The plugin that calls a function; the server itself is unknown.
    pub fn caller(caller: Caller<'_>) -> ChangedBy {
        let plugin = caller.plugin_number().map(|_| caller.id().to_owned());
        ChangedBy {
            kind: if plugin.is_some() {
                changed_by::PLUGIN
            } else {
                changed_by::UNKNOWN
            },
            player: 0,
            plugin: plugin.unwrap_or_default(),
        }
    }

    /// An event of `kind` that names it.
    pub(crate) fn event(&self, kind: EventKind) -> Event {
        Event {
            flags: self.kind,
            player: self.player,
            entity_type: self.plugin.clone(),
            ..Event::new(kind)
        }
    }
}

/// A change of the list of operators.
#[derive(Clone, Copy, Debug)]
pub enum Operator {
    /// Makes the player one with this level and whether it may join a full server; `None`: with
    /// `op-permission-level`, unless it is one.
    Set(Option<(u8, bool)>),
    /// It is none any more.
    Remove,
}

/// Changes the entry of a player in the list of operators, tells its client and then the plugins
/// (`OPERATOR_CHANGE`); whether the list changed. `level`: that of `world` when the caller has it at
/// hand.
pub fn change_operator(
    global: &Parts<'_>,
    frame: &dyn CommandFrame,
    (world, level): (WorldId, Option<&mut Level>),
    by: &ChangedBy,
    (player, name): (u128, &str),
    change: Operator,
) -> bool {
    let access = &global.roster.access;
    let change = match change {
        Operator::Set(rank) => access.set_operator(player, name, rank),
        Operator::Remove => access.deop(player).map(|was| OpChange {
            before: Some(was),
            after: None,
        }),
    };
    let Some(OpChange { before, after }) = change else {
        return false;
    };
    crate::permissions_changed(global, frame, player);
    if frame.wants_event(event::OPERATOR_CHANGE) {
        let level_of = |entry: &Option<OpEntry>| entry.as_ref().map_or(-1, |o| o.level.into());
        let mut event = Event {
            entity: player,
            value: level_of(&after),
            extra: level_of(&before),
            cause: after
                .as_ref()
                .is_some_and(|o| o.bypasses_player_limit)
                .into(),
            text: after.or(before).map(|o| o.name).unwrap_or_default(),
            ..by.event(EventKind::OperatorChange)
        };
        frame.fire_event(world, level, &mut event);
    }
    true
}
