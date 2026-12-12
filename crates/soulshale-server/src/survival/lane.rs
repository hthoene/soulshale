//! Lane rounds of a [`WorldSurvival`]: each lane of a world's round collects its effects in
//! a survival state of its own ([`WorldSurvival::lend`]). In the entity walk every runner
//! settles them after each unit ([`WorldSurvival::settle`]) into its walk log, where its
//! deliveries go too (`soulshale_game::entities::walk_log`); in the players' ticks, which
//! deliver only after the phase, they are kept per unit ([`RoundEffects`]). At the end of the
//! round the world merges the kept effects in player order and replays the merged log
//! ([`WorldSurvival::end_round`]): every delivery sends the effects settled before it in walk
//! order to the receivers where they stood at that moment, between the packets the players'
//! own code sent, as in the serial walk.
//!
//! Every field has one rule, spelled out by the exhaustive destructuring in
//! [`WorldSurvival::lend`] and [`WorldSurvival::take_back`]: the weather, climate, heights and
//! settings are copied, the tracker is shared read-only, the effects go through the walk log,
//! game events and waiting effects are recorded per unit and merged, the delivery buffers and
//! the players' lending spares are scratch, and the weather packets are the main lane's only.

use std::sync::Arc;

use soulshale_base::Vec3;
use soulshale_base::hash::FxHashMap;
use soulshale_base::order::{Runs, merge_runs_owned};
use soulshale_game::entities::Entities;
use soulshale_game::entities::walk_log::Logged;
use soulshale_game::level::Level;
use soulshale_game::survival::Effect;
use soulshale_world::entity::EntityId;

use super::{Outgoing, PendingGameEvent, WorldSurvival};
use crate::global::Global;

/// What the runners of a round do with the effects of their units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum RoundEffects {
    /// Settled after every unit into the walk log (the entity walk).
    #[default]
    Settled,
    /// Kept per unit and merged in unit order at the end (the players' ticks, whose effects
    /// are settled and delivered after the phase).
    Kept,
}

/// What one runner's survival state keeps aside in a round.
#[derive(Debug, Default)]
pub(crate) struct SurvivalRound {
    effects: RoundEffects,
    /// Where each unit's kept effects end ([`RoundEffects::Kept`]).
    effect_runs: Runs,
    game_event_runs: Runs,
    later_runs: Runs,
    /// The main lane's lists from before the round.
    before: Option<Box<Lists>>,
    /// How many of the main lane's effects from before the round were settled.
    settled_before: usize,
}

/// Where a delivery stands in the walk: outside rounds the world as it is; in the replay of
/// a round's walk log the moment of the delivery, with the players that move later where
/// they stood then and the entities that leave later still there.
#[derive(Debug, Default)]
pub(super) struct WalkPoint {
    /// Players that move later in the round, where they stand at this point.
    players: FxHashMap<EntityId, Vec3>,
    /// Entities that leave later in the round, where they leave.
    gone_later: FxHashMap<EntityId, Vec3>,
}

impl WalkPoint {
    /// Where entity `id` is at this point; `None` if it is not there.
    pub(super) fn pos_of(&self, entities: &Entities, id: EntityId) -> Option<Vec3> {
        if let Some(&pos) = self.players.get(&id) {
            return Some(pos);
        }
        entities
            .store
            .get(id)
            .map(|e| e.pos())
            .or_else(|| self.gone_later.get(&id).copied())
    }
}

/// The lists a round merges.
#[derive(Debug, Default)]
struct Lists {
    effects: Vec<Effect>,
    game_events: Vec<PendingGameEvent>,
    later: Vec<Effect>,
}

impl WorldSurvival {
    /// Starts a round whose runners handle their effects as `effects` says: the lists so far
    /// wait aside, the round's follow them.
    pub(crate) fn begin_round(&mut self, effects: RoundEffects) {
        self.round = Some(Box::new(SurvivalRound {
            effects,
            before: Some(Box::new(Lists {
                effects: std::mem::take(&mut self.effects),
                game_events: std::mem::take(&mut self.game_events),
                later: std::mem::take(&mut self.later),
            })),
            settled_before: self.settled,
            ..SurvivalRound::default()
        }));
        self.settled = 0;
    }

    /// A lane's survival state.
    pub(crate) fn lend(&self) -> WorldSurvival {
        // Every field, so that a new one needs a decision here.
        let effects = self.round.as_ref().map(|r| r.effects).unwrap_or_default();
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
            round: Some(Box::new(SurvivalRound {
                effects,
                ..SurvivalRound::default()
            })),
        }
    }

    /// The unit at `position` of the round ended (after [`Self::settle`]).
    pub(crate) fn mark_unit(&mut self, position: u64) {
        if let Some(round) = &mut self.round {
            if round.effects == RoundEffects::Kept {
                round.effect_runs.mark(position, self.effects.len());
            }
            round.game_event_runs.mark(position, self.game_events.len());
            round.later_runs.mark(position, self.later.len());
        }
    }

    /// Ends the round: the lanes' lists join this state's in walk order, then the world's
    /// merged walk log `walk` is replayed ([`Self::replay`]); kept effects follow the main
    /// lane's from before the round, unsettled. Returns the escapes: lanes left with state
    /// only the main lane keeps.
    pub(crate) fn end_round(
        &mut self,
        lanes: Vec<WorldSurvival>,
        walk: Vec<Logged>,
        world: &mut Level,
        global: &Global,
    ) -> u32 {
        let Some(round) = self.round.take() else {
            return 0;
        };
        let SurvivalRound {
            effects: mode,
            effect_runs,
            game_event_runs,
            later_runs,
            before,
            settled_before,
        } = *round;
        let mut events = vec![(std::mem::take(&mut self.game_events), game_event_runs)];
        let mut later = vec![(std::mem::take(&mut self.later), later_runs)];
        let mut kept = vec![(std::mem::take(&mut self.effects), effect_runs)];
        let mut escapes = 0;
        for lane in lanes {
            let (lists, round, lane_escapes) = take_back(lane);
            escapes += lane_escapes;
            kept.push((lists.effects, round.effect_runs));
            events.push((lists.game_events, round.game_event_runs));
            later.push((lists.later, round.later_runs));
        }
        let mut unsettled = Vec::new();
        match mode {
            RoundEffects::Kept => merge_runs_owned(&mut unsettled, kept),
            RoundEffects::Settled => {
                // Settled effects are in the walk log; any left here were never settled (an
                // escape): they stay unsettled, so that their drops still enter the world.
                for (mut effects, _) in kept {
                    unsettled.append(&mut effects);
                }
                escapes +=
                    soulshale_base::order::escapes(&[("unsettled effects", !unsettled.is_empty())]);
            }
        }
        let before = before.map(|b| *b).unwrap_or_default();
        self.effects = before.effects;
        self.game_events = before.game_events;
        self.later = before.later;
        merge_runs_owned(&mut self.game_events, events);
        merge_runs_owned(&mut self.later, later);
        escapes += self.replay(walk, world, global);
        self.settled = match mode {
            RoundEffects::Settled => self.effects.len(),
            RoundEffects::Kept => settled_before,
        };
        self.effects.append(&mut unsettled);
        escapes
    }

    /// Replays a round's merged walk log on the world's thread, after the effects from
    /// before the round (`self.effects`): the players' own packets go to their connections,
    /// settled effects wait for the next delivery, and every delivery sends them as the
    /// serial walk does at that moment ([`WalkPoint`]). What waits after the last delivery
    /// stays settled for the next one. Returns the escapes (a send to a player not there).
    fn replay(&mut self, walk: Vec<Logged>, world: &mut Level, global: &Global) -> u32 {
        let mut point = WalkPoint::default();
        // The start: the players that move where they stood, the entities that leave there.
        for entry in &walk {
            match entry {
                Logged::Moved { player, from, .. } => {
                    point.players.entry(*player).or_insert(*from);
                }
                Logged::Removed { entity, pos } => {
                    point.gone_later.insert(*entity, *pos);
                }
                Logged::Sent(..) | Logged::Effects(_) | Logged::Delivery => {}
            }
        }
        let mut escapes = 0;
        let (entities, _, _) = world.entity_parts();
        for entry in walk {
            match entry {
                Logged::Sent(player, call) => {
                    if let Some(p) = entities.player(player) {
                        call.send(p.connection.sink.as_ref());
                    } else {
                        soulshale_base::order::escape("a logged send to a player not there");
                        escapes += 1;
                    }
                }
                Logged::Moved { player, to, .. } => {
                    point.players.insert(player, to);
                }
                Logged::Removed { entity, .. } => {
                    point.gone_later.remove(&entity);
                }
                Logged::Effects(mut effects) => self.effects.append(&mut effects),
                Logged::Delivery => {
                    let effects = std::mem::take(&mut self.effects);
                    self.deliver_at(&effects, entities, global, &point);
                }
            }
        }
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
        settled: _,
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
        lend_spares: _,
        round,
    } = lane;
    // Weather packets are the main lane's: the lane did what only the main lane does. Its
    // effects are kept or were never settled ([`WorldSurvival::end_round`]).
    let escapes = soulshale_base::order::escapes(&[("weather packets", !weather_out.is_empty())]);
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
