//! The walk of the entity phase, serial or in lanes (`docs/architecture/entity-lanes.md`).
//!
//! [`WorldMobs::walk`] is the one walk: every unit (a root of the tick order with its
//! passengers) ticks through [`WorldMobs::tick_one`], and after every unit its drops enter the
//! world. The serial walk runs it over the whole tick order. A *round*
//! ([`WorldMobs::walk_in_lanes`]) runs it at the same time in several *runners*: the main lane
//! on the world's thread with everything the planner ([`plan`]) keeps there, and lanes on tick
//! helpers, each with a level, mob state and survival state of its own over its territory.
//! The shared streams go from unit to unit in walk order (`soulshale_base::order`) and every
//! output is merged in walk order at the end, so the result is the serial walk's to the bit.
//! What a lane reaches beyond its territory is an *escape* (the reach data missed a case): it
//! is counted, logged, and stops rounds of the world for a while.

mod boundary;
mod plan;
mod reach;

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use soulshale_base::order::{DONE, Runner, Sequencer};
use soulshale_game::entities::Entities;
use soulshale_game::lanes::streams;
use soulshale_game::level::Level;
use soulshale_game::mob::MobContext;
use soulshale_game::riding::Walk;
use soulshale_plugin_host::{OnEscape, RoundThread};
use soulshale_world::entity::EntityId;

use self::plan::Unit;
use super::WorldMobs;
use super::entity_phase::PhaseRun;
use super::vehicle_input::stop_riding_in_walk;
use crate::compute::Compute;
use crate::survival::WorldSurvival;

/// Units that must be able to tick apart from the main lane for a round to pay off (an
/// estimate: about 0.5 ms of entity ticks).
const MIN_LANE_UNITS: usize = 48;

/// The cells (4 × 4 chunks) of each lane of a forced split.
#[cfg(feature = "test-support")]
type ForcedLanes = Vec<Vec<(i32, i32)>>;

#[cfg(feature = "test-support")]
thread_local! {
    /// The lanes' cells of this thread's rounds instead of the planner's ([`force_lanes`]).
    static FORCED: std::cell::RefCell<Option<ForcedLanes>> =
        const { std::cell::RefCell::new(None) };
}

/// Makes the entity rounds of the worlds this thread ticks give lane `k` the cells (4 × 4
/// chunks) of `lanes[k]` and the main lane everything else, instead of the planner's split;
/// `None` returns to the planner. For tests that put the ends of a link or transfer into
/// different runners on purpose: such an access must escape.
#[cfg(feature = "test-support")]
pub fn force_lanes(lanes: Option<ForcedLanes>) {
    FORCED.with(|f| *f.borrow_mut() = lanes);
}

/// The escape count of a round's plugin events and the handler its runner threads count them
/// with ([`RoundThread`]).
fn plugin_escapes() -> (Arc<AtomicU32>, OnEscape) {
    let count = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&count);
    let on_escape: OnEscape = Arc::new(move |what| {
        soulshale_base::order::escape(what);
        counted.fetch_add(1, Ordering::Relaxed);
    });
    (count, on_escape)
}

/// Ticks without rounds after a round escaped.
const ESCAPE_BACKOFF: u32 = 1200;

/// Ticks without planning after the planner found too little to tick apart.
const PLAN_BACKOFF: u32 = 40;

/// Ticks without a round after which the entities leave their cell partitions again.
const UNPARTITION_AFTER: u32 = 1200;

/// The lane rounds of a world's entity walk (`performance.region-threading.entity-lanes`).
#[derive(Debug)]
pub(super) struct Lanes {
    /// The rule.
    pub(super) enabled: bool,
    /// Units that must be able to tick apart for a round ([`MIN_LANE_UNITS`]).
    pub(super) min_units: usize,
    /// Ticks left without planning (after a plan without enough units or an escape).
    backoff: u32,
    /// Ticks since the last round.
    idle: u32,
    /// Whether the rounds put the entities into cell partitions (and take them out again).
    partitioned: bool,
    /// Rounds and their escapes since the world started.
    rounds: u64,
    escapes: u64,
}

impl Lanes {
    pub(super) fn new(enabled: bool) -> Lanes {
        Lanes {
            enabled,
            min_units: MIN_LANE_UNITS,
            backoff: 0,
            idle: 0,
            partitioned: false,
            rounds: 0,
            escapes: 0,
        }
    }

    /// Rounds and their escapes since the world started.
    pub(super) fn stats(&self) -> (u64, u64) {
        (self.rounds, self.escapes)
    }

    /// A lane's copy: no rounds of its own.
    fn lend() -> Lanes {
        Lanes::new(false)
    }

    /// A tick without a round: the entities leave the cell partitions the rounds made after a
    /// while (the store behaves the same either way, partitioned only costs).
    fn idle(&mut self, level: &mut Level) {
        self.idle = self.idle.saturating_add(1);
        if self.partitioned && self.idle >= UNPARTITION_AFTER {
            level.entities.set_partitioned(false);
            self.partitioned = false;
        }
    }
}

/// What a lane's runner owns during a round.
struct LaneParts {
    level: Level,
    mobs: WorldMobs,
    survival: WorldSurvival,
    profile: Option<crate::profiler::EntityProfile>,
}

impl WorldMobs {
    /// The walk over the units whose roots `roots` gives in walk order: each root's tick and
    /// its passengers' ([`soulshale_game::riding::TickWalk`]); after every unit its drops enter
    /// the world ([`WorldSurvival::settle`]), then `unit_end` runs. `ents` are the level's
    /// entities, taken out of it.
    pub(super) fn walk(
        &mut self,
        level: &mut Level,
        run: &mut PhaseRun<'_>,
        ents: &mut Entities,
        mut roots: impl FnMut(&Entities) -> Option<EntityId>,
        mut unit_end: impl FnMut(&mut WorldMobs, &mut Level, &mut PhaseRun<'_>, &mut Entities),
    ) {
        let mut walk = std::mem::take(&mut self.ride_walk);
        while let Some(step) = walk.next_from(ents, &mut roots) {
            match step {
                Walk::Tick { id, .. } => self.tick_one(level, run, ents, id),
                Walk::StopRiding(id) => stop_riding_in_walk(
                    level,
                    run.survival,
                    run.global,
                    run.dimension,
                    run.rules,
                    run.hooks,
                    ents,
                    id,
                ),
                Walk::UnitEnd => {
                    if run.survival.unsettled(level) {
                        std::mem::swap(&mut level.entities, ents);
                        run.survival.settle(level, run.global);
                        std::mem::swap(&mut level.entities, ents);
                    }
                    unit_end(self, level, run, ents);
                }
            }
        }
        self.ride_walk = walk;
    }

    /// The entity walk as a round of lanes: `false` (and nothing happened) unless rounds are
    /// on, the planner found enough units that may tick apart and tick helpers are free.
    pub(super) fn walk_in_lanes(
        &mut self,
        level: &mut Level,
        run: &mut PhaseRun<'_>,
        compute: &Compute,
    ) -> bool {
        let helpers = compute.phase_threads().saturating_sub(1);
        if !self.lanes.enabled || helpers == 0 {
            return false;
        }
        let ran = self.try_round(level, run, compute, helpers);
        if ran {
            self.lanes.idle = 0;
        } else {
            self.lanes.idle(level);
        }
        ran
    }

    /// [`Self::walk_in_lanes`] once the rule allows rounds.
    fn try_round(
        &mut self,
        level: &mut Level,
        run: &mut PhaseRun<'_>,
        compute: &Compute,
        helpers: usize,
    ) -> bool {
        #[cfg(feature = "test-support")]
        let forced = FORCED.with(|f| {
            f.borrow()
                .as_deref()
                .map(|lanes| plan::forced(level, lanes))
        });
        #[cfg(not(feature = "test-support"))]
        let forced = None;
        // A forced plan replaces the planner and its backoff, not the plugins' rule.
        let plan = match forced {
            Some(plan) if run.hooks.host.region_safe() => plan,
            Some(_) => return false,
            None => {
                if self.lanes.backoff > 0 {
                    self.lanes.backoff -= 1;
                    return false;
                }
                if !run.hooks.host.region_safe() {
                    return false;
                }
                let Some(plan) = plan::plan(level, self.cx.settings, self.lanes.min_units) else {
                    self.lanes.backoff = PLAN_BACKOFF;
                    return false;
                };
                plan
            }
        };
        // A round lends cell partitions of the entities.
        if !level.entities.is_partitioned() {
            level.entities.set_partitioned(true);
            self.lanes.partitioned = true;
        }
        let back: Mutex<Vec<(usize, LaneParts)>> = Mutex::new(Vec::new());
        let (plugin_escapes, on_escape) = plugin_escapes();
        let round = compute.scope(|scope| {
            let gang = scope.gang(plan.wanted(helpers));
            if gang.threads() == 0 {
                return None;
            }
            let split = plan.split(gang.threads());
            let firsts: Vec<u64> = split
                .units
                .iter()
                .map(|units| units.first().map_or(DONE, |u| u.position))
                .collect();
            let sequencer = Sequencer::new(&firsts);
            let levels = level.begin_lanes(&split.lanes, &sequencer)?;
            let lanes = levels.len();
            self.cx.begin_round(lanes, &sequencer);
            self.activation.begin_round(&sequencer);
            run.survival.begin_round();
            if let Some(tnt) = &mut run.tnt_left {
                tnt.hand_in(&sequencer);
            }
            let settings = streams::hand_in(&sequencer);
            let shared = run.shared();
            let mut units = split.units.into_iter();
            let main_units = units.next().unwrap_or_default();
            let mut jobs: Vec<Box<dyn FnOnce() + Send + '_>> = Vec::with_capacity(lanes);
            for (index, (lane_level, units)) in levels.into_iter().zip(units).enumerate() {
                let roots: soulshale_base::hash::FxHashSet<EntityId> =
                    units.iter().map(|u| u.root).collect();
                let mut parts = LaneParts {
                    level: lane_level,
                    mobs: self.lend(index + 1, |id| roots.contains(&id)),
                    survival: run.survival.lend(),
                    profile: run
                        .profile
                        .as_ref()
                        .map(|_| crate::profiler::EntityProfile::default()),
                };
                let tnt = run
                    .tnt_left
                    .as_ref()
                    .map(soulshale_base::order::Ordered::lane_copy);
                let (sequencer, back) = (Arc::clone(&sequencer), &back);
                let on_escape = Arc::clone(&on_escape);
                jobs.push(Box::new(move || {
                    let own = streams::enter(settings);
                    {
                        let runner = Runner::enter(&sequencer, index + 1);
                        let _plugins = RoundThread::enter(on_escape);
                        parts.level.prepare_lane();
                        let mut lane_run =
                            shared.run(&mut parts.survival, tnt, parts.profile.take());
                        parts
                            .mobs
                            .run_units(&mut parts.level, &mut lane_run, &units, &runner);
                        parts.profile = lane_run.profile.take();
                    }
                    streams::leave(own);
                    back.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push((index, parts));
                }));
            }
            gang.spawn(jobs);
            {
                let runner = Runner::enter(&sequencer, 0);
                let _plugins = RoundThread::enter(on_escape);
                self.run_units(level, run, &main_units, &runner);
            }
            Some(sequencer)
        });
        let Some(sequencer) = round else {
            return false;
        };
        let mut lanes = back.into_inner().unwrap_or_else(PoisonError::into_inner);
        lanes.sort_by_key(|(index, _)| *index);
        let plugin_escapes = plugin_escapes.load(Ordering::Relaxed);
        self.end_round(level, run, &sequencer, lanes, plugin_escapes);
        true
    }

    /// One runner's units: the walk over them, each root only while it still holds its slot
    /// in the tick order (as the serial walk skips removed entities). After every unit the
    /// shared streams it took go back to the round and every output notes where it ends.
    fn run_units(
        &mut self,
        level: &mut Level,
        run: &mut PhaseRun<'_>,
        units: &[Unit],
        runner: &Runner,
    ) {
        let mut ents = std::mem::take(&mut level.entities);
        let mut next = units.iter();
        let current = Cell::new(DONE);
        let roots = |ents: &Entities| {
            for unit in next.by_ref() {
                if ents.store.tick_slot(unit.root).map(u64::from) == Some(unit.position) {
                    runner.advance(unit.position);
                    current.set(unit.position);
                    return Some(unit.root);
                }
            }
            None
        };
        self.walk(level, run, &mut ents, roots, |mobs, level, run, ents| {
            let position = current.get();
            std::mem::swap(&mut level.entities, ents);
            level.give_back(runner);
            mobs.cx.give_back(runner);
            mobs.activation.give_back(runner);
            if let Some(tnt) = &mut run.tnt_left {
                tnt.give_back(runner);
            }
            streams::give_back(runner);
            level.mark_unit(position);
            run.survival.mark_unit(position);
            mobs.cx.mark_unit(position);
            std::mem::swap(&mut level.entities, ents);
        });
        level.entities = ents;
    }

    /// Ends a round: the lanes' states come back and their outputs join the main lane's in
    /// walk order; escapes (with the `plugin_escapes` of events for plugins that are not
    /// region-safe) are logged and stop rounds for a while.
    fn end_round(
        &mut self,
        level: &mut Level,
        run: &mut PhaseRun<'_>,
        sequencer: &Sequencer,
        lanes: Vec<(usize, LaneParts)>,
        plugin_escapes: u32,
    ) {
        let mut levels = Vec::with_capacity(lanes.len());
        let mut cxs = Vec::with_capacity(lanes.len());
        let mut survivals = Vec::with_capacity(lanes.len());
        for (_, parts) in lanes {
            let LaneParts {
                level: lane_level,
                mobs,
                survival,
                profile,
            } = parts;
            levels.push(lane_level);
            survivals.push(survival);
            cxs.push(self.take_back(mobs));
            if let (Some(main), Some(lane)) = (&mut run.profile, profile) {
                main.absorb(lane);
            }
        }
        let (mut escapes, walk) = level.end_lanes(levels, sequencer);
        escapes += plugin_escapes;
        escapes += self.cx.end_round(cxs, sequencer);
        self.activation.end_round(sequencer);
        escapes += run.survival.end_round(survivals, walk, level, run.global);
        if let Some(tnt) = &mut run.tnt_left {
            tnt.finish(sequencer);
        }
        streams::take_back(sequencer);
        self.lanes.rounds += 1;
        if escapes > 0 {
            self.lanes.escapes += u64::from(escapes);
            self.lanes.backoff = ESCAPE_BACKOFF;
            log::warn!(
                "An entity round reached beyond its lanes ({escapes} times); entities tick \
                 serially for {ESCAPE_BACKOFF} ticks"
            );
        }
    }

    /// The mob state of lane `index` of a round: the main lane's settings and a context of its
    /// own; `owns` tells the lane's entities.
    #[allow(
        clippy::too_many_lines,
        reason = "one exhaustive list of the fields: what a lane gets of each"
    )]
    fn lend(&mut self, index: usize, owns: impl Fn(EntityId) -> bool) -> WorldMobs {
        // Every field, so that a new one needs a decision here. The spawners, spawn state and
        // custom spawners are the main lane's only: no entity tick uses them.
        let WorldMobs {
            fight: _,
            fight_data,
            cx,
            spawner: _,
            table,
            seed,
            settings,
            rule_settings,
            rule_spawn_intervals,
            relief,
            limits: _,
            plugin: _,
            spawn_intervals,
            speeds: _,
            generated: _,
            scratch: _,
            ticks,
            env_memo: _,
            activation,
            activation_players: _,
            bolt_hits: _,
            phantoms: _,
            patrols: _,
            cats: _,
            siege: _,
            raids_data,
            traders: _,
            trader_data,
            item_scratch: _,
            ride_walk: _,
            deferred_actions: _,
            profiling,
            scarce,
            entity_profile: _,
            lanes: _,
        } = self;
        WorldMobs {
            fight: None,
            fight_data: fight_data.clone(),
            cx: cx.lend(index, owns),
            spawner: soulshale_game::mob::spawn::Spawner::default(),
            table: table.clone(),
            seed: *seed,
            settings: *settings,
            rule_settings: *rule_settings,
            rule_spawn_intervals: *rule_spawn_intervals,
            relief: *relief,
            limits: soulshale_game::mob::spawn::SpawnLimits::default(),
            plugin: super::plugin_spawns::PluginSpawns::default(),
            spawn_intervals: *spawn_intervals,
            speeds: crate::spawn_speed::PlayerSpeeds::default(),
            generated: Vec::new(),
            scratch: Vec::new(),
            ticks: *ticks,
            env_memo: None,
            activation: activation.lend(),
            activation_players: Vec::new(),
            bolt_hits: Vec::new(),
            phantoms: soulshale_game::mob::fam::undead::phantom::PhantomSpawner::default(),
            patrols: soulshale_game::mob::fam::illager::patrol::PatrolSpawner::default(),
            cats: soulshale_game::mob::spawn::CatSpawner::default(),
            siege: soulshale_game::raid::siege::VillageSiege::default(),
            raids_data: raids_data.clone(),
            traders: None,
            trader_data: trader_data.clone(),
            item_scratch: crate::blocks::ItemScratch::default(),
            ride_walk: soulshale_game::riding::TickWalk::default(),
            deferred_actions: 0,
            profiling: *profiling,
            scarce: *scarce,
            entity_profile: None,
            lanes: Lanes::lend(),
        }
    }

    /// Takes a lane's mob state apart: its context for [`MobContext::end_round`], its counts
    /// into this state's.
    fn take_back(&mut self, lane: WorldMobs) -> MobContext {
        self.deferred_actions += lane.deferred_actions;
        lane.cx
    }
}
