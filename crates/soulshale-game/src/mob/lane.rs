//! Lane rounds of a [`MobContext`]: each lane of a world's entity round ticks its mobs with a
//! context of its own ([`MobContext::lend`]); [`MobContext::end_round`] puts the lanes' back.
//!
//! Every field has one rule for a round, spelled out by the exhaustive destructuring in
//! [`MobContext::lend`] and [`MobContext::take_back`]:
//!
//! - *copied*: the tick's environment, settings, team rules and End fight view;
//! - *scratch* (fresh in a lane): the path finder, boxes, colliders, moves and id buffers;
//! - *per unit* (empty again after every unit): queued world actions and discards;
//! - *ordered* (`soulshale_base::order::Ordered`): the sensor range and a limited path budget;
//! - *recorded per unit and merged in walk order*: speed instances, gateways, travel requests
//!   and the queued path searches (each queue issues tickets of its own);
//! - *the main lane's only*: boss bars, dragon events and menus (a lane left with any escaped).

use soulshale_base::order::{Runner, Runs, Sequencer, merge_runs_owned};
use soulshale_world::entity::EntityId;

use super::MobContext;

/// What one runner's context keeps aside in a round.
#[derive(Debug, Default)]
pub struct CxRound {
    speed_runs: Runs,
    gateway_runs: Runs,
    travel_runs: Runs,
    /// The main lane's lists from before the round.
    before: Option<Box<Before>>,
    /// Whether the path budget is limited (and so goes through the round).
    limited: bool,
}

/// The main lane's lists from before a round.
#[derive(Debug, Default)]
struct Before {
    speed_instances: Vec<EntityId>,
    gateways: Vec<soulshale_base::BlockPos>,
    travel: Vec<crate::portal::TravelRequest>,
}

impl MobContext {
    /// Starts a lane round with `lanes` lanes: the ordered states go to `sequencer`.
    pub fn begin_round(&mut self, lanes: usize, sequencer: &Sequencer) {
        self.sensor_range.hand_in(sequencer);
        let limited = self.path_budget.get() != u64::MAX;
        if limited {
            self.path_budget.hand_in(sequencer);
        }
        self.paths.begin_round(lanes);
        self.round = Some(Box::new(CxRound {
            before: Some(Box::new(Before {
                speed_instances: std::mem::take(&mut self.speed_instances),
                gateways: std::mem::take(&mut self.gateways),
                travel: std::mem::take(&mut self.travel),
            })),
            limited,
            ..CxRound::default()
        }));
    }

    /// The context of lane `index` (from 1); `owns` tells the lane's entities.
    #[must_use]
    pub fn lend(&mut self, index: usize, owns: impl Fn(EntityId) -> bool) -> MobContext {
        let limited = self.round.as_ref().is_some_and(|r| r.limited);
        // Every field, so that a new one needs a decision here.
        let MobContext {
            // Spare buffers, made on first use in the lane.
            lend_spares: _,
            team_push,
            finder: _,
            paths,
            boxes: _,
            colliders: _,
            movements: _,
            actions: _,
            speed_instances: _,
            env,
            settings,
            path_budget,
            ids: _,
            has_players,
            discarded: _,
            discard_causes: _,
            boss_bars: _,
            dragon_fight,
            dragon_events: _,
            menus: _,
            gateways: _,
            travel: _,
            ai_throttled: _,
            sensor_range,
            round: _,
        } = self;
        MobContext {
            team_push: team_push.clone(),
            paths: paths.lend(index, owns),
            env: *env,
            settings: *settings,
            path_budget: if limited {
                path_budget.lane_copy()
            } else {
                soulshale_base::order::Ordered::new(u64::MAX)
            },
            has_players: *has_players,
            dragon_fight: *dragon_fight,
            sensor_range: sensor_range.lane_copy(),
            round: Some(Box::new(CxRound {
                limited,
                ..CxRound::default()
            })),
            ..MobContext::default()
        }
    }

    /// After every unit of a round: hands the ordered states the unit took back.
    pub fn give_back(&mut self, runner: &Runner) {
        self.sensor_range.give_back(runner);
        if self.round.as_ref().is_some_and(|r| r.limited) {
            self.path_budget.give_back(runner);
        }
    }

    /// The unit at `position` of the round ended.
    pub fn mark_unit(&mut self, position: u64) {
        self.paths.mark_unit(position);
        if let Some(round) = &mut self.round {
            round.speed_runs.mark(position, self.speed_instances.len());
            round.gateway_runs.mark(position, self.gateways.len());
            round.travel_runs.mark(position, self.travel.len());
        }
    }

    /// Ends the round: the lanes' lists join this context's in walk order and the ordered
    /// states come back. Returns the escapes: lanes left with state only the main lane keeps.
    pub fn end_round(&mut self, lanes: Vec<MobContext>, sequencer: &Sequencer) -> u32 {
        let Some(round) = self.round.take() else {
            return 0;
        };
        let CxRound {
            speed_runs,
            gateway_runs,
            travel_runs,
            before,
            limited,
        } = *round;
        self.sensor_range.finish(sequencer);
        if limited {
            self.path_budget.finish(sequencer);
        }
        let mut speeds = vec![(std::mem::take(&mut self.speed_instances), speed_runs)];
        let mut gateways = vec![(std::mem::take(&mut self.gateways), gateway_runs)];
        let mut travel = vec![(std::mem::take(&mut self.travel), travel_runs)];
        let mut queues = Vec::with_capacity(lanes.len());
        let mut escapes = 0;
        for lane in lanes {
            let back = take_back(lane);
            escapes += back.escapes;
            speeds.push((back.speed_instances, back.round.speed_runs));
            gateways.push((back.gateways, back.round.gateway_runs));
            travel.push((back.travel, back.round.travel_runs));
            queues.push(back.paths);
        }
        self.paths.end_round(queues);
        let before = before.map(|b| *b).unwrap_or_default();
        self.speed_instances = before.speed_instances;
        self.gateways = before.gateways;
        self.travel = before.travel;
        merge_runs_owned(&mut self.speed_instances, speeds);
        merge_runs_owned(&mut self.gateways, gateways);
        merge_runs_owned(&mut self.travel, travel);
        escapes
    }
}

/// What a lane's context gives back.
struct Back {
    paths: super::nav::PathQueue,
    speed_instances: Vec<EntityId>,
    gateways: Vec<soulshale_base::BlockPos>,
    travel: Vec<crate::portal::TravelRequest>,
    round: CxRound,
    escapes: u32,
}

/// Takes a lane's context apart.
fn take_back(lane: MobContext) -> Back {
    // Every field, so that a new one needs a decision here.
    let MobContext {
        // Spare buffers only: a lane's are dropped.
        lend_spares: _,
        team_push: _,
        finder: _,
        paths,
        boxes: _,
        colliders: _,
        movements: _,
        actions,
        speed_instances,
        env: _,
        settings: _,
        path_budget: _,
        ids: _,
        has_players: _,
        discarded,
        discard_causes,
        boss_bars,
        dragon_fight: _,
        dragon_events,
        menus,
        gateways,
        travel,
        ai_throttled: _,
        sensor_range: _,
        round,
    } = lane;
    let escapes = soulshale_base::order::escapes(&[
        ("world actions left in a lane", !actions.is_empty()),
        ("discards left in a lane", !discarded.is_empty()),
        ("discard causes left in a lane", !discard_causes.is_empty()),
        ("boss bars in a lane", !boss_bars.is_empty()),
        ("dragon events in a lane", !dragon_events.is_empty()),
        ("menus in a lane", !menus.is_empty()),
    ]);
    Back {
        paths,
        speed_instances,
        gateways,
        travel,
        round: round.map(|r| *r).unwrap_or_default(),
        escapes,
    }
}
