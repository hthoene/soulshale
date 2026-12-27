//! A world's side of the input rounds (`server/input_rounds.rs`): the chat messages, commands and
//! tab completion requests of its players between two ticks. It is the start of the next tick's
//! input, run earlier: the same handlers in the same order for each player.

use std::sync::Arc;

use soulshale_abi::events::event;
use soulshale_game::player::input_class::InputClass;
use soulshale_platform::time;

use super::ServerWorld;
use crate::global::Global;
use crate::profiler::Phase;

/// Where the players were when a round began, and the mark in the level's `carried`.
#[derive(Debug)]
struct Before {
    positions: Vec<(u128, [f64; 3])>,
    carried: usize,
}

/// What a round notes when it begins in a world.
#[derive(Debug)]
pub(super) struct Round {
    started: time::Instant,
    /// For `PLAYERS_MOVED`, while a plugin listens to it.
    players: Option<Before>,
}

impl ServerWorld {
    /// A round of this world alone, on its owner: what `players` sent, as long as the next tick
    /// is far enough. Packets of `held` need the joint input phase and wait for the tick.
    pub(crate) fn input_round(&mut self, global: &Global, players: &[u128], held: InputClass) {
        if self.between_until.is_none_or(|until| time::now() >= until) {
            return;
        }
        self.begin_round(global);
        for &uuid in players {
            if self.between_until.is_none_or(|until| time::now() >= until) {
                break;
            }
            self.player_round(global, uuid, held, false);
        }
        self.end_round(global);
        // Chat and commands answer players of any world.
        global.roster.players.flush_answers();
    }

    /// A round begins in this world.
    pub(crate) fn begin_round(&mut self, global: &Global) {
        let moved = global.plugin.plugins.wants(event::PLAYERS_MOVED);
        self.noted.round = Some(Round {
            started: time::now(),
            players: moved.then(|| Before {
                positions: self.player_positions(),
                carried: self.level.carried.mark(),
            }),
        });
        // As the start of the next tick, before the time advances.
        self.level.set_game_time(global.world.level.game_time());
    }

    /// The chat messages, commands and tab completion of the player `uuid`; nothing when it is
    /// not in this world. `joint`: with every world lent; what plugins listen to waits for the
    /// server ([`ServerWorld::take_joint`]).
    pub(crate) fn player_round(
        &mut self,
        global: &Global,
        uuid: u128,
        held: InputClass,
        joint: bool,
    ) {
        let Some(id) = self.level.entities.player_by_uuid(uuid) else {
            return;
        };
        let frame = Arc::clone(&self.frame);
        self.players.set_joint(joint);
        self.players
            .player_round(&mut self.level, global, &frame, (id, self.id), held);
        self.players.set_joint(false);
    }

    /// A round ends in this world: what plugins wrote applies, what the commands added is shown.
    pub(crate) fn end_round(&mut self, global: &Global) {
        self.show_changes(global);
        let Some(round) = self.noted.round.take() else {
            return;
        };
        if let Some(before) = round.players {
            let store = &self.level.entities.store;
            let carried: Vec<u128> = (self.level.carried.since(before.carried))
                .filter_map(|id| Some(store.get(id)?.uuid()))
                .collect();
            for (uuid, from, _) in
                super::tick_phases::moves(&before.positions, self.player_positions())
            {
                let noted = &mut self.noted.before_ticks;
                if !carried.contains(&uuid) && !noted.iter().any(|(player, _)| *player == uuid) {
                    noted.push((uuid, from));
                }
            }
        }
        if self.profiling
            && let Some(profile) = self.profile.as_deref_mut()
        {
            profile.add(Phase::InputBetweenTicks, round.started.elapsed());
        }
    }

    /// What changed here between the ticks: the writes that wait for the whole world apply, and
    /// the players see the entities that came or left, with what was sent about them.
    pub(crate) fn show_changes(&mut self, global: &Global) {
        let frame = Arc::clone(&self.frame);
        self.apply_waiting_writes(global);
        self.settle_explosion(global, &frame);
        self.pair_added(global, &frame);
    }

    /// The answers to the players' input go out now, not with what the rest of the tick sends.
    pub(crate) fn flush_answers(&self) {
        for (_, player) in self.level.entities.all_players() {
            player.connection.sink.flush_answers();
        }
    }
}
