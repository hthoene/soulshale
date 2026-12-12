//! Lane rounds of a [`WorldSurvival`]: each lane of a world's entity round collects its
//! effects in a survival state of its own ([`WorldSurvival::lend`]); every runner settles
//! them after each unit ([`WorldSurvival::settle`]) and the packets wait for the end of the
//! round, which puts every runner's effects in walk order ([`WorldSurvival::end_round`]).
//!
//! Every field has one rule, spelled out by the exhaustive destructuring in
//! [`WorldSurvival::lend`] and [`WorldSurvival::take_back`]: the weather, climate, heights and
//! settings are copied, the tracker is shared read-only, the effects, game events and waiting
//! effects are recorded per unit and merged, the delivery buffers are scratch, and the
//! weather packets and the players' lending spares are the main lane's only.

use std::sync::Arc;

use soulshale_base::hash::FxHashMap;
use soulshale_base::order::{Runs, merge_runs_owned};
use soulshale_game::survival::Effect;

use super::{Outgoing, PendingGameEvent, WorldSurvival};

/// What one runner's survival state keeps aside in a round.
#[derive(Debug, Default)]
pub(crate) struct SurvivalRound {
    effect_runs: Runs,
    game_event_runs: Runs,
    later_runs: Runs,
    /// The main lane's lists from before the round.
    before: Option<Box<Lists>>,
}

/// The lists a round merges.
#[derive(Debug, Default)]
struct Lists {
    effects: Vec<Effect>,
    game_events: Vec<PendingGameEvent>,
    later: Vec<Effect>,
}

impl WorldSurvival {
    /// Starts an entity round: the lists so far (settled) wait aside, the round's follow
    /// them.
    pub(crate) fn begin_round(&mut self) {
        self.round = Some(Box::new(SurvivalRound {
            before: Some(Box::new(Lists {
                effects: std::mem::take(&mut self.effects),
                game_events: std::mem::take(&mut self.game_events),
                later: std::mem::take(&mut self.later),
            })),
            ..SurvivalRound::default()
        }));
        self.settled = 0;
    }

    /// A lane's survival state.
    pub(crate) fn lend(&self) -> WorldSurvival {
        // Every field, so that a new one needs a decision here.
        let WorldSurvival {
            weather,
            can_have_weather,
            ticks_time,
            effects: _,
            settled: _,
            game_events: _,
            weather_out: _,
            climate,
            min_y,
            void_damage,
            logical_height,
            tracker,
            player_range,
            grid: _,
            receivers: _,
            scratch: _,
            ticking: _,
            inside_ahead: _,
            outgoing: _,
            later: _,
            compute: _,
            lend_spares: _,
            round: _,
        } = self;
        WorldSurvival {
            weather: *weather,
            can_have_weather: *can_have_weather,
            ticks_time: *ticks_time,
            effects: Vec::new(),
            settled: 0,
            game_events: Vec::new(),
            weather_out: Vec::new(),
            climate: climate.clone(),
            min_y: *min_y,
            void_damage: *void_damage,
            logical_height: *logical_height,
            tracker: Arc::clone(tracker),
            player_range: *player_range,
            grid: FxHashMap::default(),
            receivers: Vec::new(),
            scratch: Vec::new(),
            ticking: Vec::new(),
            inside_ahead: Vec::new(),
            outgoing: Outgoing::default(),
            later: Vec::new(),
            compute: None,
            lend_spares: None,
            round: Some(Box::default()),
        }
    }

    /// The unit at `position` of the round ended (after [`Self::settle`]).
    pub(crate) fn mark_unit(&mut self, position: u64) {
        if let Some(round) = &mut self.round {
            round.effect_runs.mark(position, self.effects.len());
            round.game_event_runs.mark(position, self.game_events.len());
            round.later_runs.mark(position, self.later.len());
        }
    }

    /// Ends the round: the lanes' lists join this state's in walk order. Returns the
    /// escapes: lanes left with state only the main lane keeps.
    pub(crate) fn end_round(&mut self, lanes: Vec<WorldSurvival>) -> u32 {
        let Some(round) = self.round.take() else {
            return 0;
        };
        let SurvivalRound {
            effect_runs,
            game_event_runs,
            later_runs,
            before,
        } = *round;
        let mut effects = vec![(std::mem::take(&mut self.effects), effect_runs)];
        let mut events = vec![(std::mem::take(&mut self.game_events), game_event_runs)];
        let mut later = vec![(std::mem::take(&mut self.later), later_runs)];
        let mut escapes = 0;
        for lane in lanes {
            let (lists, round, lane_escapes) = take_back(lane);
            escapes += lane_escapes;
            effects.push((lists.effects, round.effect_runs));
            events.push((lists.game_events, round.game_event_runs));
            later.push((lists.later, round.later_runs));
        }
        let before = before.map(|b| *b).unwrap_or_default();
        self.effects = before.effects;
        self.game_events = before.game_events;
        self.later = before.later;
        merge_runs_owned(&mut self.effects, effects);
        merge_runs_owned(&mut self.game_events, events);
        merge_runs_owned(&mut self.later, later);
        self.settled = self.effects.len();
        escapes
    }
}

/// Takes a lane's survival state apart.
fn take_back(lane: WorldSurvival) -> (Lists, SurvivalRound, u32) {
    // Every field, so that a new one needs a decision here.
    let WorldSurvival {
        weather: _,
        can_have_weather: _,
        ticks_time: _,
        effects,
        settled,
        game_events,
        weather_out,
        climate: _,
        min_y: _,
        void_damage: _,
        logical_height: _,
        tracker: _,
        player_range: _,
        grid: _,
        receivers: _,
        scratch: _,
        ticking: _,
        inside_ahead: _,
        outgoing: _,
        later,
        compute: _,
        lend_spares,
        round,
    } = lane;
    // Unsettled effects or weather packets: the lane did what only the main lane does.
    let escapes = soulshale_base::order::escapes(&[
        ("unsettled effects", settled != effects.len()),
        ("weather packets", !weather_out.is_empty()),
        ("player lending spares", lend_spares.is_some()),
    ]);
    (
        Lists {
            effects,
            game_events,
            later,
        },
        round.map(|r| *r).unwrap_or_default(),
        escapes,
    )
}
