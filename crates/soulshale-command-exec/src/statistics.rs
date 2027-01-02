//! The scores of the statistic criteria. Vanilla's `ServerPlayer.awardStat` changes them at once
//! (`Scoreboard.forAllObjectives`). Here a player's counter collects the changes, as awards run
//! in parallel, and [`settle`] brings them to the scoreboard before anything reads it: after the
//! players' packets and actions, before and after a command ([`Env::settle_statistics`]) and
//! after the players' ticks. Bukkit's `PlayerStatisticIncrementEvent`s fire with them.

use soulshale_game::hooks::{EventKind, StatEventsExt as _, listened};
use soulshale_game::level::Level;
use soulshale_game::player::display_name;
use soulshale_game::scoreboard::{CriteriaKind, Scoreboard};
use soulshale_game::stats::{ScoreChange, Stat};
use soulshale_world::entity::EntityId;

use crate::{Env, Parts, WorldId};

/// A player's name, UUID and statistic changes.
type PlayerScores = (String, u128, Vec<(Stat, ScoreChange)>);

/// Whether something follows the changes: an objective or a plugin.
fn followed(level: &Level, global: &Parts<'_>) -> bool {
    global.systems.game.scoreboard().counts_statistics()
        || level.hooks_for(EventKind::PlayerStatistic).is_some()
}

/// The players of `level` with changes the scoreboard does not have yet.
fn waiting(level: &Level) -> impl Iterator<Item = EntityId> + '_ {
    (level.entities.all_players())
        .filter(|(_, p)| p.stats.has_score_changes())
        .map(|(id, _)| id)
}

/// Brings the statistic changes of the players of `level` to their scores. Without an objective
/// or a plugin that follows them they are dropped: an objective added later starts without them.
pub fn settle(level: &mut Level, global: &Parts<'_>) {
    let ids: Vec<EntityId> = waiting(level).collect();
    if ids.is_empty() {
        return;
    }
    if !followed(level, global) {
        for id in ids {
            if let Some(player) = level.entities.player_mut(id) {
                player.stats.discard_score_changes();
            }
        }
        return;
    }
    let mut scores = Vec::with_capacity(ids.len());
    for id in ids {
        scores.extend(take(level, id));
    }
    apply(global, &scores);
}

/// [`settle`] of one player.
pub fn settle_player(level: &mut Level, global: &Parts<'_>, id: EntityId) {
    if let Some(scores) = take(level, id) {
        apply(global, &[scores]);
    }
}

/// Takes the changes of the player `id`, after the plugins' events of its increases.
fn take(level: &mut Level, id: EntityId) -> Option<PlayerScores> {
    let uuid = level.entities.store.get(id)?.uuid();
    let hooks = level.hooks_for(EventKind::PlayerStatistic);
    let player = level.entities.player_mut(id)?;
    let name = player.profile.name.clone();
    let mut changes = player.stats.take_score_changes();
    if let Some(hooks) = hooks
        && let Some(mut events) = player
            .stats
            .prepare_increases(&mut changes, listened(&*hooks))
    {
        // The player is in the world while they fire.
        events.fire(&*hooks, (&mut *level).into(), uuid);
        if let Some(player) = level.entities.player_mut(id) {
            changes.append(&mut player.stats.apply(events));
        }
    }
    (!changes.is_empty()).then_some((name, uuid, changes))
}

/// `forAllObjectives(stat, player, ...)` for the changes of each player.
fn apply(global: &Parts<'_>, scores: &[PlayerScores]) {
    let mut board = global.systems.game.scoreboard();
    if !board.counts_statistics() {
        return;
    }
    let objectives: Vec<(String, String)> = board
        .objectives()
        .filter_map(|o| match &o.criteria {
            CriteriaKind::Stat(name) => Some((name.clone(), o.name.clone())),
            _ => None,
        })
        .collect();
    for (holder, uuid, changes) in scores {
        let display = display_name(holder, *uuid);
        for &(stat, change) in changes {
            let criteria = stat.name();
            for (_, objective) in objectives.iter().filter(|(c, _)| *c == criteria) {
                let value = changed(&board, holder, objective, change);
                board.set_score(holder, objective, value, Some(&display));
            }
        }
    }
}

/// The score of `holder` after `change`.
fn changed(board: &Scoreboard, holder: &str, objective: &str, change: ScoreChange) -> i32 {
    match change {
        ScoreChange::Add(count) => board
            .score(holder, objective)
            .map_or(0, |s| s.value)
            .wrapping_add(count),
        // `ScoreAccess.reset` sets the score to 0; it does not remove it.
        ScoreChange::Reset => 0,
        ScoreChange::Set(value) => value,
    }
}

impl Env<'_> {
    /// [`settle`] of every world at hand before a command reads scores and after one that may
    /// have awarded statistics.
    pub(crate) fn settle_statistics(&mut self) {
        if followed(self.level, self.global) {
            self.settle_worlds();
        }
    }

    /// [`settle`] of every world at hand, also when nothing follows the changes yet.
    pub(crate) fn settle_worlds(&mut self) {
        settle(self.level, self.global);
        let others: Vec<WorldId> = self
            .other_levels()
            .filter(|(_, level)| waiting(level).next().is_some())
            .map(|(world, _)| world)
            .collect();
        for world in others {
            self.at(world, |env| settle(env.level, env.global));
        }
    }
}
