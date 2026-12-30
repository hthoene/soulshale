//! The answers to the players' tab completion requests, with plugins' `TAB_COMPLETE` handlers
//! and suggestion providers that may wait.

use std::collections::BTreeSet;
use std::sync::Arc;

use soulshale_game::level::Level;
use soulshale_world::entity::EntityId;

use super::{CommandSource, SourceKind, player_source};
use crate::Parts;
use crate::WorldId;
use crate::syntax::suggest as provider;

/// Answers the latest tab completion request of each player of this world, once per tick
/// (`ServerCommandSuggestionsProvider`). The suggestions are found on the tick, so providers
/// run on the world's owner; a plugin's `TAB_COMPLETE` handlers then see them on a plugin
/// thread, off the tick. While a plugin has suggestion providers that may wait
/// (`ASYNC_SUGGEST`), the whole answer is made off the tick, and so is the list of structure
/// templates, which reads folders.
pub fn answer_suggestions(
    level: &mut Level,
    global: &Parts<'_>,
    frame: &dyn crate::CommandFrame,
    world: WorldId,
) {
    let pending: Vec<(EntityId, i32, String)> = level
        .entities
        .all_players_mut()
        .filter_map(|(id, p)| {
            p.connection
                .chat
                .suggestion
                .take()
                .map(|(rid, cmd)| (id, rid, cmd))
        })
        .collect();
    if pending.is_empty() {
        return;
    }
    let waits = frame.async_suggestions();
    let event = frame.wants_event(soulshale_abi::events::event::TAB_COMPLETE);
    for (id, request, line) in pending {
        let Some(mut source) = player_source(&mut level.entities, global, frame, id, world) else {
            continue;
        };
        let env = crate::Env {
            level: &mut *level,
            global,
            frame,
            world,
            others: crate::OtherLevels::none(),
        };
        source.targets = targets(&env, &source, &line).map(Arc::new);
        let folders = line.contains(" template ")
            && global
                .systems
                .commands()
                .asked_provider(&line, &source)
                .is_some_and(|(asked, _)| asked == provider::TEMPLATES);
        let waits = waits || folders;
        if waits || event {
            let found = (!waits).then(|| global.systems.commands().suggest(&line, &source));
            // Dropped unanswered only while the server stops.
            let job = move || {
                let global = source.global();
                let found =
                    found.unwrap_or_else(|| global.systems.commands().suggest(&line, &source));
                answer_suggestion(&global, &source, request, &line, found);
            };
            frame.run_in_background(Box::new(job));
            continue;
        }
        let found = global.systems.commands().suggest(&line, &source);
        answer_suggestion(global, &source, request, &line, found);
    }
}

/// The tags or the modifier ids of the entities `line` selects, if it asks for one of them
/// (`TagCommand.suggestEntityTags`, `AttributeCommand.suggestEntityAttributeModifiers`): the
/// entities of this world, as `/tag list` and `/attribute` read them.
pub fn targets(env: &crate::Env<'_>, source: &CommandSource, line: &str) -> Option<Vec<String>> {
    // The words before the names; other lines are not parsed twice.
    if !line.contains(" remove ") && !line.contains(" modifier ") {
        return None;
    }
    let commands = env.global.systems.commands();
    let (provider, args) = commands.asked_provider(line, source)?;
    let (selector, attribute) = match provider {
        provider::ENTITY_TAGS => (args.selector("targets")?, None),
        provider::ATTRIBUTE_MODIFIERS => {
            let attribute = crate::player_data::attribute_by_name(args.identifier("attribute")?)?;
            (args.selector("target")?, Some(attribute))
        }
        _ => return None,
    };
    let entities = &env.level.entities;
    let mut names = BTreeSet::new();
    for target in crate::select::optional_unnamed(env, source, selector).ok()? {
        let Some(id) = target.entity else { continue };
        match attribute {
            Some(attribute) => names.extend(soulshale_game::effect::attribute_map::modifier_ids(
                entities, id, attribute,
            )),
            None => {
                for tag in entities.tags_of(id) {
                    if !names.contains(tag) {
                        names.insert(tag.clone());
                    }
                }
            }
        }
    }
    Some(names.into_iter().collect())
}

/// The ids `provider` suggests: boss bars, what belongs to the clock of a `/time` line, structure
/// templates and the modifiers found by [`targets`].
pub(crate) fn ids(
    source: &CommandSource,
    provider: &str,
    args: &soulshale_command::Args,
) -> Vec<String> {
    let global = source.global();
    let clock = || {
        let named = args.identifier("clock").map(String::as_str);
        crate::survival::clock(source, &global, named).ok()
    };
    match provider {
        provider::BOSSBARS => {
            let bars = global.systems.game.bossbars();
            bars.events().map(|b| b.custom_id.clone()).collect()
        }
        provider::TIME_MARKERS => clock().map_or_default(|(clock, _)| {
            let clocks = global.world.values(source.world).clocks();
            let markers = clocks.clocks.get(clock).map(|c| c.markers.as_slice());
            let shown = markers.unwrap_or_default().iter();
            shown
                .filter(|m| m.show_in_commands)
                .map(|m| m.id.clone())
                .collect()
        }),
        provider::TIMELINES => clock().map_or_default(|(clock, _)| {
            let clocks = global.world.values(source.world).clocks();
            let timelines = clocks.timelines.iter().filter(|t| t.clock == clock);
            timelines.map(|t| t.id.clone()).collect()
        }),
        provider::TEMPLATES => global.world.templates.list_templates().unwrap_or_default(),
        provider::ATTRIBUTE_MODIFIERS => source.targets.as_deref().cloned().unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Sends the suggestions `found` for one request of a player, after `TAB_COMPLETE`.
fn answer_suggestion(
    global: &Parts<'_>,
    source: &CommandSource,
    request: i32,
    line: &str,
    mut suggestions: soulshale_command::Suggestions,
) {
    let SourceKind::Player { sink, uuid, .. } = &source.kind else {
        return;
    };
    let max = global.systems.commands().limits().max_suggestions;
    let texts: Vec<&str> = suggestions
        .list
        .iter()
        .take(max)
        .map(|s| s.text.as_str())
        .collect();
    let mut start = u32::try_from(suggestions.start).unwrap_or(0);
    match source.frame.tab_complete(*uuid, line, &mut start, &texts) {
        None | Some(Ok(None)) => {}
        Some(Err(())) => return,
        Some(Ok(Some(json))) => {
            let start = usize::try_from(start)
                .ok()
                .filter(|&s| line.is_char_boundary(s))
                .unwrap_or(line.len());
            suggestions = plugin_suggestions(&json, start, line.len());
        }
    }
    sink.send(&suggestions.to_packet(request, line, max));
}

/// The suggestions a `TAB_COMPLETE` handler set: a JSON array of strings or of
/// `{"text", "tooltip"}`, replacing `start..end`.
fn plugin_suggestions(json: &str, start: usize, end: usize) -> soulshale_command::Suggestions {
    let entries = serde_json::from_str::<serde_json::Value>(json).unwrap_or_default();
    let list = entries
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let (text, tooltip) = match e {
                serde_json::Value::String(t) => (t.clone(), None),
                serde_json::Value::Object(o) => (
                    o.get("text")?.as_str()?.to_owned(),
                    o.get("tooltip")
                        .map(soulshale_protocol::text::Component::from_json),
                ),
                _ => return None,
            };
            Some(soulshale_command::Suggestion {
                start,
                end,
                text,
                tooltip,
                int: None,
            })
        })
        .collect();
    soulshale_command::Suggestions { start, end, list }
}
