//! The answers to the players' tab completion requests, with plugins' `TAB_COMPLETE` handlers
//! and suggestion providers that may wait.

use soulshale_game::entities::Entities;
use soulshale_world::entity::EntityId;

use super::{CommandSource, SourceKind, player_source};
use crate::Parts;
use crate::WorldId;

/// Answers the latest tab completion request of each player of this world, once per tick
/// (`ServerCommandSuggestionsProvider`). The suggestions are found on the tick, so providers
/// run on the world's owner; a plugin's `TAB_COMPLETE` handlers then see them on a plugin
/// thread, off the tick. While a plugin has suggestion providers that may wait
/// (`ASYNC_SUGGEST`), the whole answer is made off the tick.
pub fn answer_suggestions(
    entities: &mut Entities,
    global: &Parts<'_>,
    frame: &dyn crate::CommandFrame,
    world: WorldId,
) {
    let pending: Vec<(EntityId, i32, String)> = entities
        .all_players_mut()
        .filter_map(|(id, p)| {
            let chat = &mut p.connection.chat;
            let asked = chat.suggestion.take();
            chat.suggested = asked.is_some();
            asked.map(|(rid, cmd)| (id, rid, cmd))
        })
        .collect();
    answer(entities, global, frame, world, pending);
}

/// [`answer_suggestions`] for the player `id` between the ticks: nothing when it got an answer
/// since the last tick, so there is still one per tick; the tick answers then.
pub fn answer_suggestion_between_ticks(
    entities: &mut Entities,
    global: &Parts<'_>,
    frame: &dyn crate::CommandFrame,
    world: WorldId,
    id: EntityId,
) {
    let Some(player) = entities.player_mut(id) else {
        return;
    };
    let chat = &mut player.connection.chat;
    if !chat.suggested
        && let Some((request, line)) = chat.suggestion.take()
    {
        chat.suggested = true;
        answer(entities, global, frame, world, vec![(id, request, line)]);
    }
}

/// Answers these requests of the players of `world`.
fn answer(
    entities: &mut Entities,
    global: &Parts<'_>,
    frame: &dyn crate::CommandFrame,
    world: WorldId,
    pending: Vec<(EntityId, i32, String)>,
) {
    if pending.is_empty() {
        return;
    }
    let waits = frame.async_suggestions();
    let event = frame.wants_event(soulshale_abi::events::event::TAB_COMPLETE);
    for (id, request, line) in pending {
        let Some(source) = player_source(entities, global, frame, id, world) else {
            continue;
        };
        if waits || event {
            let found = (!waits).then(|| global.systems.commands().suggest(&line, &source));
            // Dropped unanswered only while the server stops.
            let job = move || {
                let global = source.global();
                let found =
                    found.unwrap_or_else(|| global.systems.commands().suggest(&line, &source));
                answer_suggestion(&global, &source, request, &line, found);
                if let SourceKind::Player { sink, .. } = &source.kind {
                    sink.flush_answers();
                }
            };
            frame.run_in_background(Box::new(job));
            continue;
        }
        let found = global.systems.commands().suggest(&line, &source);
        answer_suggestion(global, &source, request, &line, found);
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
