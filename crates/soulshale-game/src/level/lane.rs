//! Lane rounds of a [`Level`]: while a world's entity phase ticks in lanes
//! (`soulshale_base::order`), every lane is a [`Level`] of its own with the chunks, entities and
//! block entities of its territory, ticked by the same code as the world; the world's level is
//! the main lane with everything else ([`Level::begin_lanes`], [`Level::end_lanes`]).
//!
//! Every field of [`Level`] has one rule for a round, spelled out by the exhaustive
//! destructuring in [`Level::lend_lane`] and [`Level::take_back`]:
//!
//! - *split by territory*: the chunks, the entities and the block entities (each with its own
//!   round, see their `lane` modules);
//! - *shared* (`Arc`s and settings, read-only): behaviours, network ids, climate, trees,
//!   settings, border, generation, sequences, maps, structures, templates, packs, hooks, the
//!   command runner and loot access, the weather, the time and the sky the world set;
//! - *ordered*: the level random and the sound seeds go from unit to unit in walk order through
//!   the round (`Stream::Level`, `Stream::SoundSeeds`); the random sequences take the turn;
//! - *recorded per unit and merged in walk order*: the level output, the queued block events,
//!   tracking effects, what blocks ask of players (menus, sign editors, bed and anchor uses,
//!   stacks given, effects, awards) and the queued POI changes of block changes (a runner
//!   applies its queue when a block change finds its entities in the level; the serial walk
//!   would also apply the other runners' entries then, so a round with both applied and queued
//!   POI changes escapes);
//! - *scratch* (fresh in a lane): neighbour updater, piston and explosion buffers, redstone
//!   memo, scratch lists;
//! - *the main lane's only*: chunk loading, entity storage, the explosion in progress, the
//!   players a block pushed up while their data was out (a lane holds the data of its
//!   players) and test instances. A lane starts them empty or as copies; finding them changed
//!   at the end is an escape (a planner bug).

use std::sync::Arc;

use soulshale_base::ChunkPos;
use soulshale_base::hash::FxHashSet;
use soulshale_base::order::{Runner, Runs, Sequencer, Stream, merge_runs};
use soulshale_base::random::LegacyRandom;

use super::{BlockEvent, Level, LevelOutput, NeighborUpdater};
use crate::entities::Entities;

/// One lane of a round as the planner made it.
#[derive(Clone, Debug, Default)]
pub struct LanePlan {
    /// The entity cells of the lane (`soulshale_world::entity::EntityStore::begin_lanes`).
    pub cells: Vec<(i32, i32)>,
    /// The chunks the lane holds: it reads and writes them, nobody else touches them.
    pub written: Vec<ChunkPos>,
    /// The chunks the lane only reads (shared with the main lane, which must not change them).
    pub read: Vec<ChunkPos>,
}

/// Generates [`OutputRuns`] and the walk-order merge over the list fields of [`LevelOutput`].
macro_rules! output_lists {
    ($($field:ident),* $(,)?) => {
        /// Per list of [`LevelOutput`], where each unit's entries end.
        #[derive(Debug, Default)]
        struct OutputRuns {
            $($field: Runs,)*
        }

        impl OutputRuns {
            fn mark(&mut self, position: u64, output: &LevelOutput) {
                $(self.$field.mark(position, output.$field.len());)*
            }
        }

        /// Appends the lists of every runner's output to `out` in walk order.
        fn merge_lists(out: &mut LevelOutput, mut runners: Vec<(LevelOutput, OutputRuns)>) {
            $(
                let lists = runners
                    .iter_mut()
                    .map(|(o, r)| (std::mem::take(&mut o.$field), &r.$field))
                    .collect();
                merge_runs(&mut out.$field, lists);
            )*
        }
    };
}

output_lists!(
    block_events,
    level_events,
    sounds,
    particles,
    explosions,
    explosion_hurts,
    falling_hurts,
    magic_hurts,
    experience,
    block_entity_updates,
    global_level_events,
    summon_checks,
    piglin_anger,
    dragon_events,
    nearby_packets,
    order,
);

/// Generates [`PlayerLists`] over the lists of [`Level`] that a round records per unit and
/// merges in walk order after the main lane's entries from before the round.
macro_rules! level_lists {
    ($($field:ident: $ty:ty),* $(,)?) => {
        /// The recorded lists of [`Level`]: one runner's, or the main lane's from before the
        /// round.
        #[derive(Debug, Default)]
        struct PlayerLists {
            $($field: Vec<$ty>,)*
        }

        /// Per list of [`PlayerLists`], where each unit's entries end.
        #[derive(Debug, Default)]
        struct ListRuns {
            $($field: Runs,)*
        }

        impl PlayerLists {
            /// The lists of `level`, taken out.
            fn take(level: &mut Level) -> PlayerLists {
                PlayerLists {
                    $($field: std::mem::take(&mut level.$field),)*
                }
            }

            /// Puts the lists into `level`.
            fn put(self, level: &mut Level) {
                $(level.$field = self.$field;)*
            }

            /// Appends every runner's lists in walk order.
            fn merge(&mut self, mut runners: Vec<(PlayerLists, ListRuns)>) {
                $(
                    let lists = runners
                        .iter_mut()
                        .map(|(l, r)| (std::mem::take(&mut l.$field), &r.$field))
                        .collect();
                    merge_runs(&mut self.$field, lists);
                )*
            }
        }

        impl ListRuns {
            fn mark(&mut self, position: u64, level: &Level) {
                $(self.$field.mark(position, level.$field.len());)*
            }
        }
    };
}

level_lists!(
    tracking_effects: crate::survival::Effect,
    menu_requests: crate::menu::container::MenuRequest,
    sign_editors: (soulshale_world::entity::EntityId, soulshale_base::BlockPos, bool),
    player_block_uses: (
        soulshale_world::entity::EntityId,
        soulshale_base::BlockPos,
        crate::block::bed::PlayerBlockUse,
    ),
    player_gives: (soulshale_world::entity::EntityId, crate::item::ItemStack),
    player_effects: (soulshale_world::entity::EntityId, crate::block::PlayerEffect),
    player_awards: (
        soulshale_world::entity::EntityId,
        crate::advancements::award::Award,
    ),
);

/// What one runner of a round keeps aside until the end of the round.
#[derive(Debug, Default)]
pub(crate) struct LevelRound {
    /// The main lane's output lists from before the round (the round's follow them).
    before: LevelOutput,
    output_runs: OutputRuns,
    /// The main lane's queued block events from before the round.
    block_events_before: Vec<BlockEvent>,
    block_event_runs: Runs,
    /// The main lane's recorded lists from before the round.
    lists_before: PlayerLists,
    list_runs: ListRuns,
    /// The main lane's queued POI changes from before the round.
    poi_changes_before: Vec<PoiChange>,
    poi_change_runs: Runs,
    /// Whether this runner applied POI changes, and whether it queued some (or held some
    /// from before the round).
    poi_applied: bool,
    poi_queued: bool,
    /// A lane's copies of what only the main lane may change.
    copies: Option<Copies>,
}

/// A queued POI change of a block change: the position, the old and the new type.
type PoiChange = (
    soulshale_base::BlockPos,
    Option<crate::poi::PoiType>,
    Option<crate::poi::PoiType>,
);

impl LevelRound {
    /// A runner applied (`true`) or queued POI changes.
    pub(super) fn note_poi(&mut self, applied: bool) {
        if applied {
            self.poi_applied = true;
        } else {
            self.poi_queued = true;
        }
    }
}

/// A lane's copies of state only the main lane may change: a lane that changed them escaped.
#[derive(Debug)]
struct Copies {
    torch_toggles: Vec<(soulshale_base::BlockPos, i64)>,
    rand_value: i32,
}

impl Level {
    /// Starts a lane round of the entity phase with `plans` (one per lane): returns a level
    /// for each lane, this one becomes the main lane. The shared streams go to `sequencer`.
    /// `None` (nothing changes) if the entities cannot be split. Each lane needs
    /// [`Self::prepare_lane`] on its own thread first; after every unit, call
    /// [`Self::give_back`] and [`Self::mark_unit`] on the level that ran it.
    pub fn begin_lanes(&mut self, plans: &[LanePlan], sequencer: &Sequencer) -> Option<Vec<Level>> {
        // Events go out at once only while packets are handled, never in the entity phase.
        if !self.output.live.is_empty() {
            return None;
        }
        // The listeners of entities that entered go to their sections before they are lent.
        self.register_entered_listeners();
        let cells: Vec<Vec<(i32, i32)>> = plans.iter().map(|p| p.cells.clone()).collect();
        let entities = self.entities.begin_lanes(&cells)?;
        sequencer.put(
            Stream::Level,
            std::mem::replace(&mut self.random, LegacyRandom::marked(Stream::Level)),
        );
        sequencer.put(
            Stream::SoundSeeds,
            std::mem::replace(
                &mut self.sound_seeds,
                LegacyRandom::marked(Stream::SoundSeeds),
            ),
        );
        sequencer.put(Stream::SubTick, self.chunks.begin_round());
        self.block_entities.begin_round(sequencer);
        let mut before = std::mem::take(&mut self.output);
        // The changed sections stay: the lanes' changes join them per section.
        self.output.changed = std::mem::take(&mut before.changed);
        let poi_changes_before = std::mem::take(&mut self.poi_changes);
        self.round = Some(Box::new(LevelRound {
            before,
            lists_before: PlayerLists::take(self),
            block_events_before: std::mem::take(&mut self.block_events),
            poi_queued: !poi_changes_before.is_empty(),
            poi_changes_before,
            ..LevelRound::default()
        }));
        Some(
            plans
                .iter()
                .zip(entities)
                .map(|(plan, entities)| self.lend_lane(plan, entities))
                .collect(),
        )
    }

    /// One lane's level: its territory's chunks, entities and block entities.
    #[allow(
        clippy::too_many_lines,
        reason = "one exhaustive list of the level's fields: what a lane gets of each"
    )]
    fn lend_lane(&mut self, plan: &LanePlan, entities: Entities) -> Level {
        let written: FxHashSet<ChunkPos> = plan.written.iter().copied().collect();
        let chunks = self.chunks.lend(&plan.written, &plan.read);
        let block_entities = self.block_entities.lend(&written);
        // Every field, so that a new one needs a decision here.
        let Level {
            chunks: _,
            entities: _,
            settings,
            behaviours,
            network_ids,
            climate,
            tree_features,
            updater,
            block_entities: _,
            pushed_up_players: _,
            tracking_effects: _,
            border,
            forced: _,
            generation,
            pistons: _,
            handling_tick,
            timings: _,
            wire_signals,
            redstone_memo: _,
            torch_toggles,
            chunk_scratch: _,
            visibility_scratch: _,
            pending_entity_loads: _,
            entity_nbt: _,
            parked_entities: _,
            entity_chunks: _,
            block_events: _,
            block_event_set: _,
            random: _,
            sound_seeds: _,
            next_entity_seed: _,
            rand_value,
            random_sequences,
            weather,
            game_time,
            output: _,
            pending_blast: _,
            explosion_scratch: _,
            custom_explosion: _,
            menu_requests: _,
            sign_editors: _,
            player_block_uses: _,
            sleep_status,
            player_gives: _,
            player_effects: _,
            player_awards: _,
            test_instance_actions: _,
            maps,
            structure_refs,
            templates,
            packs,
            min_y,
            max_y,
            seed,
            spawner_env,
            attribute_inputs,
            hooks,
            command_runner,
            loot_access,
            poi_changes: _,
            round: _,
        } = self;
        Level {
            chunks,
            entities,
            settings: settings.clone(),
            behaviours: Arc::clone(behaviours),
            network_ids: Arc::clone(network_ids),
            climate: climate.clone(),
            tree_features: tree_features.clone(),
            updater: NeighborUpdater::new(updater.max_chained()),
            block_entities,
            pushed_up_players: Vec::new(),
            tracking_effects: Vec::new(),
            border: border.clone(),
            forced: super::forced::ForcedChunks::default(),
            generation: generation.clone(),
            pistons: crate::block::piston::Scratch::default(),
            handling_tick: *handling_tick,
            timings: None,
            wire_signals: *wire_signals,
            redstone_memo: super::redstone_memo::RedstoneMemo::default(),
            torch_toggles: torch_toggles.clone(),
            chunk_scratch: Vec::new(),
            visibility_scratch: Vec::new(),
            pending_entity_loads: Vec::new(),
            entity_nbt: soulshale_base::hash::FxHashMap::default(),
            parked_entities: soulshale_base::hash::FxHashMap::default(),
            entity_chunks: FxHashSet::default(),
            block_events: Vec::new(),
            block_event_set: FxHashSet::default(),
            random: LegacyRandom::marked(Stream::Level),
            sound_seeds: LegacyRandom::marked(Stream::SoundSeeds),
            next_entity_seed: None,
            rand_value: *rand_value,
            random_sequences: Arc::clone(random_sequences),
            weather: *weather,
            game_time: *game_time,
            output: LevelOutput::default(),
            pending_blast: None,
            explosion_scratch: super::explosion::Scratch::default(),
            custom_explosion: None,
            menu_requests: Vec::new(),
            sign_editors: Vec::new(),
            player_block_uses: Vec::new(),
            sleep_status: *sleep_status,
            player_gives: Vec::new(),
            player_effects: Vec::new(),
            player_awards: Vec::new(),
            test_instance_actions: Vec::new(),
            maps: maps.clone(),
            structure_refs: Arc::clone(structure_refs),
            templates: templates.clone(),
            packs: packs.clone(),
            min_y: *min_y,
            max_y: *max_y,
            seed: *seed,
            spawner_env: *spawner_env,
            attribute_inputs: attribute_inputs.clone(),
            hooks: hooks.clone(),
            command_runner: command_runner.clone(),
            loot_access: loot_access.clone(),
            poi_changes: Vec::new(),
            round: Some(Box::new(LevelRound {
                copies: Some(Copies {
                    torch_toggles: torch_toggles.clone(),
                    rand_value: *rand_value,
                }),
                ..LevelRound::default()
            })),
        }
    }

    /// Makes a lane ready on its own thread, before its first unit.
    pub fn prepare_lane(&mut self) {
        self.entities.fill_lane_rows();
    }

    /// After every unit of a round, on the level that ran it: hands the shared streams the
    /// unit took back to the round.
    pub fn give_back(&mut self, runner: &Runner) {
        runner.give_back(Stream::Level, &mut self.random);
        runner.give_back(Stream::SoundSeeds, &mut self.sound_seeds);
        self.chunks.give_back(runner);
        self.block_entities.give_back(runner);
    }

    /// After every unit of a round, on the level that ran it: the unit at `position` ended,
    /// the outputs note where its entries end.
    pub fn mark_unit(&mut self, position: u64) {
        self.chunks.mark_unit(position);
        self.entities.mark_unit(position);
        self.block_entities.mark_unit(position);
        if let Some(mut round) = self.round.take() {
            round.output_runs.mark(position, &self.output);
            round
                .block_event_runs
                .mark(position, self.block_events.len());
            round.list_runs.mark(position, self);
            round.poi_change_runs.mark(position, self.poi_changes.len());
            self.round = Some(round);
        }
    }

    /// Ends the round: the lanes' territories come back and every output of the main lane and
    /// the lanes goes into walk order, as the serial walk makes them. Returns the escapes of
    /// all runners (zero unless the planner let a lane reach what it does not hold) and the
    /// merged walk log for the world to replay ([`crate::entities::walk_log`]).
    pub fn end_lanes(
        &mut self,
        lanes: Vec<Level>,
        sequencer: &Sequencer,
    ) -> (u32, Vec<crate::entities::walk_log::Logged>) {
        let Some(round) = self.round.take() else {
            return (0, Vec::new());
        };
        let LevelRound {
            before,
            output_runs,
            block_events_before,
            block_event_runs,
            mut lists_before,
            list_runs,
            poi_changes_before,
            poi_change_runs,
            mut poi_applied,
            mut poi_queued,
            copies: _,
        } = *round;
        let mut chunks = Vec::with_capacity(lanes.len());
        let mut entities = Vec::with_capacity(lanes.len());
        let mut block_entities = Vec::with_capacity(lanes.len());
        let mut outputs = vec![(std::mem::take(&mut self.output), output_runs)];
        let mut block_events = vec![(std::mem::take(&mut self.block_events), block_event_runs)];
        let mut lists = vec![(PlayerLists::take(self), list_runs)];
        let mut pois = vec![(std::mem::take(&mut self.poi_changes), poi_change_runs)];
        let mut escapes = 0;
        for lane in lanes {
            let back = self.take_back(lane);
            escapes += back.escapes;
            chunks.push(back.chunks);
            entities.push(back.entities);
            block_entities.push(back.block_entities);
            let round = back.round;
            outputs.push((back.output, round.output_runs));
            block_events.push((back.block_events, round.block_event_runs));
            lists.push((back.lists, round.list_runs));
            poi_applied |= round.poi_applied;
            poi_queued |= round.poi_queued;
            pois.push((back.poi_changes, round.poi_change_runs));
        }
        escapes += self
            .chunks
            .end_round(chunks, sequencer.finish(Stream::SubTick));
        let (entity_escapes, walk) = self.entities.end_lanes(entities);
        escapes += entity_escapes;
        escapes += self.block_entities.end_round(block_entities, sequencer);
        self.random = sequencer.finish(Stream::Level);
        self.sound_seeds = sequencer.finish(Stream::SoundSeeds);
        self.merge_outputs(before, outputs);
        self.merge_block_events(block_events_before, block_events);
        lists_before.merge(lists);
        lists_before.put(self);
        self.poi_changes = poi_changes_before;
        merge_runs(
            &mut self.poi_changes,
            pois.iter_mut()
                .map(|(l, r)| (std::mem::take(l), &*r))
                .collect(),
        );
        escapes += soulshale_base::order::escapes(&[(
            "POI changes queued and applied in one round",
            poi_applied && poi_queued,
        )]);
        (escapes, walk)
    }

    /// Puts the lane's outputs after the main lane's from before the round, in walk order.
    fn merge_outputs(&mut self, before: LevelOutput, mut runners: Vec<(LevelOutput, OutputRuns)>) {
        let changed = std::mem::take(&mut self.output.changed);
        self.output = before;
        self.output.changed = changed;
        for (output, _) in &mut runners {
            // Every field, so that a new one needs a decision here; the lists merge below.
            let LevelOutput {
                changed,
                block_events: _,
                level_events: _,
                sounds: _,
                particles: _,
                explosions: _,
                explosion_hurts: _,
                falling_hurts: _,
                magic_hurts: _,
                experience: _,
                block_entity_updates: _,
                global_level_events: _,
                summon_checks: _,
                piglin_anger: _,
                dragon_events: _,
                nearby_packets: _,
                order: _,
                before_chunks: _,
                try_dragon_respawn,
                // Empty in a round: rounds start only while events wait in the output.
                live: _,
            } = output;
            // A lane changes only its own sections, after what the tick changed before.
            for (section, changes) in std::mem::take(changed) {
                let into = self.output.changed.entry(section).or_default();
                for &pos in changes.positions() {
                    into.insert(pos);
                }
            }
            self.output.try_dragon_respawn |= *try_dragon_respawn;
        }
        merge_lists(&mut self.output, runners);
        // `sendBlockUpdated` of a block entity queues a position once.
        let mut seen = FxHashSet::default();
        self.output
            .block_entity_updates
            .retain(|&pos| seen.insert(pos));
    }

    /// Queues the block events of the round after those from before it, in walk order: an
    /// event already queued is not queued again (`blockEvents` is a linked set).
    fn merge_block_events(
        &mut self,
        before: Vec<BlockEvent>,
        mut runners: Vec<(Vec<BlockEvent>, Runs)>,
    ) {
        let mut round = Vec::new();
        merge_runs(
            &mut round,
            runners
                .iter_mut()
                .map(|(l, r)| (std::mem::take(l), &*r))
                .collect(),
        );
        self.block_event_set.clear();
        self.block_event_set.extend(before.iter().copied());
        self.block_events = before;
        for event in round {
            if self.block_event_set.insert(event) {
                self.block_events.push(event);
            }
        }
    }

    /// Takes back what one lane holds: its territory and its outputs, and counts what it
    /// changed of the main lane's only state.
    #[allow(
        clippy::too_many_lines,
        reason = "one exhaustive list of the level's fields: what a lane gives back of each"
    )]
    fn take_back(&mut self, lane: Level) -> LaneBack {
        // Every field, so that a new one needs a decision here.
        let Level {
            chunks,
            entities,
            settings: _,
            behaviours: _,
            network_ids: _,
            climate: _,
            tree_features: _,
            updater: _,
            block_entities,
            pushed_up_players,
            tracking_effects,
            border: _,
            forced,
            generation: _,
            pistons: _,
            handling_tick: _,
            timings: _,
            wire_signals: _,
            redstone_memo: _,
            torch_toggles,
            chunk_scratch: _,
            visibility_scratch: _,
            pending_entity_loads,
            entity_nbt,
            parked_entities,
            entity_chunks,
            block_events,
            block_event_set: _,
            random: _,
            sound_seeds: _,
            next_entity_seed,
            rand_value,
            random_sequences: _,
            weather: _,
            game_time: _,
            output,
            pending_blast,
            explosion_scratch: _,
            custom_explosion,
            menu_requests,
            sign_editors,
            player_block_uses,
            sleep_status: _,
            player_gives,
            player_effects,
            player_awards,
            test_instance_actions,
            maps: _,
            structure_refs: _,
            templates: _,
            packs: _,
            min_y: _,
            max_y: _,
            seed: _,
            spawner_env: _,
            attribute_inputs: _,
            hooks: _,
            command_runner: _,
            loot_access: _,
            poi_changes,
            round,
        } = lane;
        let round = round.map(|r| *r).unwrap_or_default();
        let copies = round.copies.as_ref();
        // The main lane's only: players, chunk loading, entity storage, POI, explosions.
        let escapes = soulshale_base::order::escapes(&[
            (
                "torch burnout",
                copies.is_some_and(|c| c.torch_toggles != torch_toggles),
            ),
            (
                "random tick positions",
                copies.is_some_and(|c| c.rand_value != rand_value),
            ),
            ("players pushed up", !pushed_up_players.is_empty()),
            ("forced chunks", !forced.is_empty()),
            ("entity loads", !pending_entity_loads.is_empty()),
            ("parked entities", !parked_entities.is_empty()),
            ("entity chunks", !entity_chunks.is_empty()),
            ("the next entity seed", next_entity_seed.is_some()),
            ("an explosion", pending_blast.is_some()),
            ("a custom explosion", custom_explosion.is_some()),
            ("test instances", !test_instance_actions.is_empty()),
        ]);
        // Entities a lane loaded keep their stored data with them.
        self.entity_nbt.extend(entity_nbt);
        LaneBack {
            chunks,
            entities,
            block_entities,
            output,
            block_events,
            lists: PlayerLists {
                tracking_effects,
                menu_requests,
                sign_editors,
                player_block_uses,
                player_gives,
                player_effects,
                player_awards,
            },
            poi_changes,
            round,
            escapes,
        }
    }
}

/// What a lane gives back at the end of a round.
struct LaneBack {
    chunks: soulshale_world::chunks::Chunks,
    entities: Entities,
    block_entities: super::BlockEntities,
    output: LevelOutput,
    block_events: Vec<BlockEvent>,
    lists: PlayerLists,
    poi_changes: Vec<PoiChange>,
    round: LevelRound,
    escapes: u32,
}
