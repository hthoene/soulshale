//! Lines of plugins that change the items or effects of one player they name (`clear Ann`,
//! `give Ann …`, `effect give Ann …`), run on that player in an event that lends the entities apart
//! from their level. They need nothing else of the world, so they take effect where the plugin's own
//! writes to the player do. What `/give` leaves for the world (a rest that drops, the pickup) comes
//! once the level is whole again.

use soulshale_command::Parsed;
use soulshale_command::error::CommandError;
use soulshale_game::entities::Entities;
use soulshale_game::level::Level;
use soulshale_plugin_host::Touches;
use soulshale_world::entity::EntityId;

use crate::entities_cmd::{EffectClear, EffectGive};
use crate::items::{Clear, Give};
use crate::source::CommandSource;
use crate::syntax::CommandId;
use crate::tracker::Tracker;
use crate::{Parts, WorldId, lead, select};

/// What a line leaves for its level once that is whole again.
pub type Later = Box<dyn FnOnce(&mut Level) + Send>;

/// The player such a line changes, and what of it.
pub fn player(
    parsed: &Parsed<CommandId>,
    source: &CommandSource,
    global: &Parts<'_>,
) -> Option<(u128, Touches)> {
    if !parsed.stages.is_empty() {
        return None;
    }
    let touches = match parsed.command {
        CommandId::Clear | CommandId::Give => Touches::ITEMS,
        CommandId::EffectClear | CommandId::EffectGive { .. } => Touches::EFFECTS,
        _ => return None,
    };
    let players = lead::named(parsed).and_then(|_| lead::players(parsed, source, global));
    Some((players?.pop()?, touches))
}

/// Runs such a line on its player `id` of `entities`, which are lent apart from `level` of `world`.
/// `None` when it is another line.
pub fn run(
    parsed: &Parsed<CommandId>,
    source: &CommandSource,
    global: &Parts<'_>,
    (level, entities, world): (&Level, &mut Entities, WorldId),
    id: EntityId,
) -> Option<Result<(i32, Option<Later>), CommandError>> {
    let args = &parsed.args;
    let data = level.game_data();
    let name = select::local(entities, world, id)?.display(global);
    let mut later = None;
    let mut tracker = Tracker::default();
    // What plugins and data of the command do counts for whoever runs it.
    let run = || {
        Some(match parsed.command {
            CommandId::Clear => Clear::of(args, data, global).and_then(|clear| {
                tracker.track(&name, clear.apply(level, entities, id));
                clear.report(&tracker, source, global)
            }),
            CommandId::Give => Give::of(args, global).and_then(|give| {
                later = give.apply_apart(level, entities, id);
                tracker.track(&name, 1);
                give.report(&tracker, source, global)
            }),
            CommandId::EffectClear => EffectClear::of(args, data).and_then(|clear| {
                tracker.track(&name, clear.apply(level, entities, id));
                clear.report(&tracker, source, global)
            }),
            CommandId::EffectGive { infinite } => {
                EffectGive::of(infinite, args, source, world, data).and_then(|give| {
                    tracker.track(&name, give.apply(level, entities, id));
                    give.report(&tracker, source, global)
                })
            }
            _ => return None,
        })
    };
    let result = soulshale_plugin_host::api::run_sandboxed(source.sandboxed, run)?;
    Some(result.map(|result| (result, later)))
}
