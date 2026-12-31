//! Lines that go beside players first (`execute as <players> at @s …`, `execute at <players> …`),
//! which plugins run from the middle of a world's tick.
//!
//! Where such a line starts does not matter: `at` replaces its world, position and rotation before
//! anything reads them. So it needs no other world at hand when it starts in the world of the
//! players, and in each of theirs when they are in several ([`soulshale_plugin_host::Led`]).
//!
//! A line without modifiers that changes one player it names (`clear Ann`, `give Ann …`) reads
//! nothing of the place it starts at either: it starts in the world of that player.

use soulshale_command::error::CommandError;
use soulshale_command::selector::{EntitySelector, Order};
use soulshale_command::{Parsed, Source as _};
use soulshale_plugin_host::Touches;

use crate::source::CommandSource;
use crate::syntax::{CommandId, ExecuteOp, ItemOp};
use crate::{Env, Parts, access, execute, select};

/// The first modifiers of a line: whom they name, and the stage after them.
struct Lead<'a> {
    selector: &'a EntitySelector,
    kind: Kind,
    next: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `as`: the players run the rest, which begins with `at @s`.
    As,
    At,
    /// No modifiers: the command changes the player it names, whoever runs it.
    Names,
}

impl<'a> Lead<'a> {
    fn of(parsed: &'a Parsed<CommandId>) -> Option<Self> {
        let Some(first) = parsed.stages.iter().position(|s| s.modifier.is_some()) else {
            return Self::named(parsed);
        };
        let next = first.saturating_add(1);
        let stage = parsed.stages.get(first)?;
        let selector = stage.args.selector("targets")?;
        let kind = match stage.modifier? {
            CommandId::Execute(ExecuteOp::At) => Kind::At,
            CommandId::Execute(ExecuteOp::As) => {
                let at = parsed.stages.get(next)?;
                let itself = at
                    .args
                    .selector("targets")
                    .is_some_and(|s| s.current_entity);
                if at.modifier != Some(CommandId::Execute(ExecuteOp::At)) || !itself {
                    return None;
                }
                Kind::As
            }
            _ => return None,
        };
        Some(Self {
            selector,
            kind,
            next,
        })
    }

    /// Of a command that changes only the player it names and reads nothing else of a world.
    fn named(parsed: &'a Parsed<CommandId>) -> Option<Self> {
        let args = &parsed.args;
        let target = match parsed.command {
            CommandId::Clear
            | CommandId::Give
            | CommandId::EffectClear
            | CommandId::EffectGive { .. }
            | CommandId::Enchant
            | CommandId::RecipeGive
            | CommandId::RecipeTake
            | CommandId::KillTargets => "targets",
            CommandId::Item(ItemOp::Replace | ItemOp::Fill | ItemOp::Override)
                if args.has("item") && !args.has("source") =>
            {
                "target"
            }
            CommandId::GameModeTargets | CommandId::Experience { .. } | CommandId::Attribute(_) => {
                "target"
            }
            _ => return None,
        };
        let selector = args.selector(target)?;
        selector.player_name.as_ref()?;
        Some(Self {
            selector,
            kind: Kind::Names,
            next: 0,
        })
    }
}

/// The player a line without modifiers names and only changes.
pub(crate) fn named(parsed: &Parsed<CommandId>) -> Option<&EntitySelector> {
    let plain = parsed.stages.is_empty();
    Some(Lead::named(parsed).filter(|_| plain)?.selector)
}

/// What the line may do to players: what comes after it for one of them has to wait for it.
pub fn touches(parsed: &Parsed<CommandId>) -> Touches {
    let speaks = matches!(
        parsed.command,
        CommandId::Say
            | CommandId::Msg
            | CommandId::Me
            | CommandId::TeamMsg
            | CommandId::TellRaw
            | CommandId::Title(_)
            | CommandId::PlaySound(_)
            | CommandId::StopSound(_)
            | CommandId::Particle { .. }
            | CommandId::SetBlock(_)
            | CommandId::Summon
    );
    if parsed.stages.is_empty() && speaks {
        return Touches::NOTHING;
    }
    if named(parsed).is_none() {
        return Touches::ALL;
    }
    match parsed.command {
        CommandId::EffectClear | CommandId::EffectGive { .. } => Touches::EFFECTS,
        CommandId::GameModeTargets
        | CommandId::Experience { .. }
        | CommandId::Attribute(_)
        | CommandId::RecipeGive
        | CommandId::RecipeTake => Touches::NOTHING,
        CommandId::KillTargets => Touches {
            elsewhere: false,
            ..Touches::ALL
        },
        _ => Touches::ITEMS,
    }
}

/// The players such a line may go to: all online for a selector each world applies to its own.
/// `None` for any other line, also one whose selector chooses among the players of all worlds
/// (`limit`, `sort`) or finds mobs.
pub fn players(
    parsed: &Parsed<CommandId>,
    source: &CommandSource,
    global: &Parts<'_>,
) -> Option<Vec<u128>> {
    let selector = Lead::of(parsed)?.selector;
    let denied = selector.uses_selector && !source.allows_selectors();
    if denied || selector.world_limited || selector.current_entity {
        return None;
    }
    let online = global.roster.players.snapshot();
    if let Some(name) = &selector.player_name {
        let named = access::unique_name(|| online.iter(), name, |p| &p.name, |p| p.uuid.0);
        return Some(vec![named?.uuid.0]);
    }
    if let Some(uuid) = selector.uuid {
        return online.iter().any(|p| p.uuid.0 == uuid).then(|| vec![uuid]);
    }
    let players = !selector.includes_entities
        || selector.limit_to_type.as_deref() == Some(soulshale_data::names::entity_type::PLAYER);
    let each = selector.order == Order::Arbitrary && selector.max_results == i32::MAX;
    (players && each).then(|| online.iter().map(|p| p.uuid.0).collect())
}

/// The sources of such a line in the world of `env`, one for each of its players `reach` takes (the
/// line's own for a player it only names), and the stage it goes on with.
pub fn sources(
    parsed: &Parsed<CommandId>,
    source: &CommandSource,
    env: &Env<'_>,
    reach: impl Fn(u128) -> bool,
) -> Result<(usize, Vec<CommandSource>), CommandError> {
    let Some(lead) = Lead::of(parsed) else {
        return Ok((0, Vec::new()));
    };
    if lead.kind == Kind::Names {
        // The command finds the player itself, also when it is not in this world any more.
        let named = players(parsed, source, env.global).unwrap_or_default();
        let runs = named.into_iter().any(reach);
        return Ok((
            lead.next,
            runs.then(|| source.clone()).into_iter().collect(),
        ));
    }
    let mut found = select::optional(env, source, lead.selector)?;
    found.retain(|t| t.entity.is_some() && t.world == env.world);
    // Also those the selector leaves out had their turn here.
    let mut taken: Vec<u128> = Vec::new();
    for (id, _) in env.level.entities.all_players() {
        let uuid = env.level.entities.store.get(id).map(|e| e.uuid());
        taken.extend(uuid.filter(|&uuid| reach(uuid)));
    }
    let sources = found
        .iter()
        .filter(|t| taken.contains(&t.uuid))
        .filter_map(|t| {
            if lead.kind == Kind::As {
                Some(execute::with_entity(source, t))
            } else {
                execute::at_entity(source, t)
            }
        });
    Ok((lead.next, sources.collect()))
}
