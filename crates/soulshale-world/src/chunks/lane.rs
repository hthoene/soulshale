//! Lane rounds of the chunk runtime: while a world's entity phase ticks in lanes
//! (`soulshale_base::order`), each lane of the round reads and writes a [`Chunks`] of its own
//! with the chunks of its territory ([`Chunks::lend`]).
//!
//! - **Written chunks** move into the lane: the world misses them until the round ends, and
//!   such a miss counts as an *escape* (a planner bug).
//! - **Chunks a lane only reads** are shared: the lane gets the same chunk (`Arc`), and a write
//!   on either side copies it, which the end of the round finds and counts as an escape.
//! - **Outputs** (changed chunks, block changes, light queues, next scheduled ticks) of the world
//!   and of every lane are recorded per unit of the walk ([`Chunks::mark_unit`]) and put into
//!   walk order at the end ([`Chunks::end_round`]), as the serial walk makes them.
//! - The scheduled-tick counter (`nextSubTickCount`) is a shared counter of the round: every
//!   runtime holds a marker and takes the counter in walk order when it schedules a tick.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use soulshale_base::hash::{FxHashMap, FxHashSet};
use soulshale_base::order::{self, COUNTER_MARKER, Runs, Stream, merge_runs};
use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::ProtoChunk;

use super::holders::RoundView;
use super::{Chunks, Holder};

/// The outputs of a chunk runtime that a round puts into walk order.
#[derive(Debug, Default)]
struct Outputs {
    changed: Vec<ChunkPos>,
    block_changes: Vec<BlockPos>,
    relight: FxHashMap<ChunkPos, Vec<BlockPos>>,
}

/// Per output, where each unit's entries end.
#[derive(Debug, Default)]
struct OutputRuns {
    changed: Runs,
    block_changes: Runs,
    relight_keys: Runs,
}

/// What a chunk runtime keeps during a lane round: the world's or a lane's.
#[derive(Debug, Default)]
pub(super) struct LaneRound {
    /// The world's outputs from before the round (the round's go into fresh ones); `None` for a
    /// lane.
    saved: Option<Outputs>,
    /// Chunks lent to be read only, with the chunk lent: the world's list holds every lane's.
    shared: Vec<(ChunkPos, Arc<ProtoChunk>)>,
    /// A lane's chunks it writes.
    written: Vec<ChunkPos>,
    /// The chunks whose light queue started in the round, in order.
    relight_keys: Vec<ChunkPos>,
    runs: OutputRuns,
}

impl Holder {
    /// A copy for a lane that only reads the chunk: the same chunk (`Arc`), a packed one
    /// unpacked.
    fn lend(&self) -> Holder {
        let Holder {
            chunk,
            level,
            busy,
            dirty,
            entities_dirty,
            entities_stored,
            poi_dirty,
            loading,
            unload_at,
            queued,
            rank,
            urgent,
            queued_inline,
            queued_reach,
            unneeded,
            planned,
            scan_from,
            entities_loaded,
            inhabited,
            accessible,
            full,
            cached_status,
            warm_since,
            packing,
            read,
            relit_from,
            retrogen,
            unpromoted,
        } = self;
        Holder {
            chunk: chunk
                .as_ref()
                .map_or(super::Slot::Empty, |c| super::Slot::Live(Arc::clone(c))),
            level: *level,
            busy: *busy,
            dirty: *dirty,
            entities_dirty: *entities_dirty,
            entities_stored: *entities_stored,
            poi_dirty: *poi_dirty,
            loading: *loading,
            unload_at: *unload_at,
            queued: *queued,
            rank: *rank,
            urgent: *urgent,
            queued_inline: *queued_inline,
            queued_reach: *queued_reach,
            unneeded: unneeded.clone(),
            planned: *planned,
            scan_from: *scan_from,
            entities_loaded: *entities_loaded,
            inhabited: *inhabited,
            accessible: *accessible,
            full: *full,
            cached_status: *cached_status,
            warm_since: *warm_since,
            packing: *packing,
            read: super::holders::ReadStamp::copy_of(read),
            relit_from: *relit_from,
            retrogen: *retrogen,
            unpromoted: *unpromoted,
        }
    }
}

impl Chunks {
    /// Starts a lane round of the entity phase: outputs from now on are recorded per unit, and
    /// the scheduled-tick counter leaves for the round. Returns the counter's value: hand it to
    /// the round's sequencer and back to [`Self::end_round`].
    pub fn begin_round(&mut self) -> i64 {
        debug_assert!(self.lane_round.is_none(), "a lane round is running");
        self.lane_round = Some(Box::new(LaneRound {
            saved: Some(Outputs {
                changed: std::mem::take(&mut self.changed),
                block_changes: std::mem::take(&mut self.block_changes),
                relight: std::mem::take(&mut self.relight),
            }),
            ..LaneRound::default()
        }));
        self.holders.round = Some(Box::new(RoundView::new(false)));
        self.block_ticks.begin_round();
        self.fluid_ticks.begin_round();
        std::mem::replace(&mut self.sub_tick, COUNTER_MARKER)
    }

    /// A lane's runtime for the round: the chunks in `written` move into it, the ones in `read`
    /// are shared with it. It does no runtime work (no loads, generation, light or saves).
    #[must_use]
    pub fn lend(&mut self, written: &[ChunkPos], read: &[ChunkPos]) -> Chunks {
        let mut lane = Chunks::new(self.info.clone(), self.settings, self.slots.clone());
        lane.holders = self.holders.for_lane();
        lane.game_time = self.game_time;
        lane.tick = self.tick;
        lane.sub_tick = COUNTER_MARKER;
        let all = || written.iter().chain(read).copied();
        lane.simulation = self.simulation.subset(all());
        lane.visibility = all()
            .filter_map(|pos| Some((pos, *self.visibility.get(&pos)?)))
            .collect();
        let mut unread = 0;
        lane.unknown = all()
            .filter_map(|pos| {
                let (ticket, read) = self.unknown.get(&pos)?;
                let read = read.load(Ordering::Relaxed);
                unread += usize::from(!read);
                Some((pos, (*ticket, AtomicBool::new(read))))
            })
            .collect();
        lane.unread = AtomicUsize::new(unread);
        lane.block_ticks = self.block_ticks.lend(written.iter().copied());
        lane.fluid_ticks = self.fluid_ticks.lend(written.iter().copied());
        let mut round = LaneRound {
            written: written.to_vec(),
            ..LaneRound::default()
        };
        for &pos in written {
            if let Some(holder) = self.holders.map_mut().remove(&pos) {
                lane.holders.map_mut().insert(pos, holder);
            }
        }
        for &pos in read {
            let Some(holder) = self.holders.get(&pos) else {
                continue;
            };
            if let Some(chunk) = holder.chunk.as_ref() {
                round.shared.push((pos, Arc::clone(chunk)));
            }
            lane.holders.map_mut().insert(pos, holder.lend());
        }
        if let Some(view) = &mut lane.holders.round {
            view.chunks = all().collect();
        }
        if let Some(view) = &mut self.holders.round {
            view.chunks.extend(written);
        }
        if let Some(world) = &mut self.lane_round {
            world.shared.extend(round.shared.iter().cloned());
        }
        lane.lane_round = Some(Box::new(round));
        lane
    }

    /// The unit at `position` of the round ended: records where its outputs end.
    pub fn mark_unit(&mut self, position: u64) {
        if let Some(round) = &mut self.lane_round {
            round.runs.changed.mark(position, self.changed.len());
            round
                .runs
                .block_changes
                .mark(position, self.block_changes.len());
            round
                .runs
                .relight_keys
                .mark(position, round.relight_keys.len());
        }
        self.block_ticks.mark_unit(position);
        self.fluid_ticks.mark_unit(position);
    }

    /// Gives the round's shared counters back if the unit that ended took them.
    pub fn give_back(&mut self, runner: &order::Runner) {
        runner.give_back_counter(Stream::SubTick, &mut self.sub_tick);
    }

    /// The next scheduled-tick sub-order value: in a round, taken in walk order.
    pub(super) fn next_sub_tick(&mut self) -> i64 {
        if self.sub_tick == COUNTER_MARKER {
            self.sub_tick = order::claim_counter(Stream::SubTick);
        }
        let sub_tick = self.sub_tick;
        self.sub_tick += 1;
        sub_tick
    }

    /// Queues `pos` of `chunk` for a light update, noting the chunks whose queue starts during a
    /// round.
    #[inline]
    pub(super) fn queue_relight(
        relight: &mut FxHashMap<ChunkPos, Vec<BlockPos>>,
        lane_round: &mut Option<Box<LaneRound>>,
        chunk: ChunkPos,
        pos: BlockPos,
    ) {
        let list = match relight.entry(chunk) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                if let Some(round) = lane_round {
                    round.relight_keys.push(chunk);
                }
                e.insert(Vec::new())
            }
        };
        list.push(pos);
    }

    /// Ends the round: the lanes' chunks come back, every output of this world and the lanes
    /// goes into walk order, and the scheduled-tick counter returns with `sub_tick`. Returns the
    /// escapes: reads and writes outside a lane's territory.
    pub fn end_round(&mut self, lanes: Vec<Chunks>, sub_tick: i64) -> u32 {
        let Some(world) = self.lane_round.take() else {
            return 0;
        };
        let LaneRound {
            saved,
            shared,
            written: _,
            relight_keys,
            runs,
        } = *world;
        let saved = saved.unwrap_or_default();
        let mut escapes = self
            .holders
            .round
            .take()
            .map_or(0, |v| v.escapes.into_inner());
        let mut outputs = vec![(
            Outputs {
                changed: std::mem::replace(&mut self.changed, saved.changed),
                block_changes: std::mem::replace(&mut self.block_changes, saved.block_changes),
                relight: std::mem::replace(&mut self.relight, saved.relight),
            },
            relight_keys,
            runs,
        )];
        let mut block_ticks = Vec::with_capacity(lanes.len());
        let mut fluid_ticks = Vec::with_capacity(lanes.len());
        for lane in lanes {
            let (lane_outputs, round, lane_escapes, ticks) = self.take_back(lane);
            escapes += lane_escapes;
            outputs.push((lane_outputs, round.relight_keys, round.runs));
            block_ticks.push(ticks.0);
            fluid_ticks.push(ticks.1);
        }
        // A shared chunk the world changed: a lane may have read it before the change.
        for (pos, lent) in &shared {
            let same = self
                .holders
                .get(pos)
                .and_then(|h| h.chunk.as_ref())
                .is_none_or(|c| Arc::ptr_eq(c, lent));
            escapes +=
                soulshale_base::order::escapes(&[("a shared chunk the world changed", !same)]);
        }
        self.merge_outputs(outputs);
        self.block_ticks.end_round(block_ticks);
        self.fluid_ticks.end_round(fluid_ticks);
        self.sub_tick = sub_tick;
        escapes
    }

    /// Takes back what `lane` holds of this world: its written chunks, the read stamps and
    /// `unknown` reads of its chunks, and its scheduled-tick containers; returns its outputs,
    /// its round, its escapes and its scheduled ticks.
    #[allow(
        clippy::too_many_lines,
        reason = "one exhaustive list of the runtime's fields: what a lane gives back of each"
    )]
    fn take_back(
        &mut self,
        lane: Chunks,
    ) -> (
        Outputs,
        LaneRound,
        u32,
        (crate::ticks::LevelTicks, crate::ticks::LevelTicks),
    ) {
        // Every field, so that a new one needs a decision here. A lane does no runtime work:
        // the fields marked `_` stay as `Chunks::new` made them.
        let Chunks {
            info: _,
            settings: _,
            slots: _,
            mut holders,
            levels: _,
            tickets: _,
            generation: _,
            generation_tickets: _,
            next_ticket: _,
            level_changes: _,
            check: _,
            focus: _,
            urgent: _,
            waiters: _,
            in_flight: _,
            idle: _,
            done_tx: _,
            done_rx: _,
            inbox_tx: _,
            inbox: _,
            next_token: _,
            loads: _,
            encoding: _,
            submit_order: _,
            encode_jobs: _,
            unloaded_encoding_bytes: _,
            unsaved_unloaded: _,
            round_jobs: _,
            changed,
            saved: _,
            round: _,
            commits: _,
            commit_waiters: _,
            committing: _,
            uncommitted: _,
            last_commit: _,
            between_ticks: _,
            loaded_between_ticks: _,
            dead: _,
            due_next_tick: _,
            due_new: _,
            promote_now: _,
            unload_candidates: _,
            relight,
            relighting: _,
            light_changes: _,
            light_stamp: _,
            block_changes,
            tick: _,
            simulation: _,
            simulation_tickets: _,
            spawn_counter: _,
            block_ticks,
            fluid_ticks,
            game_time: _,
            sub_tick,
            post_process: _,
            unpack_ticks: _,
            ticking_changed: _,
            generated: _,
            promoted: _,
            ready: _,
            generated_full: _,
            no_save: _,
            visibility: _,
            visibility_check: _,
            visibility_changes: _,
            unknown,
            unread: _,
            sync_loads: _,
            relights: _,
            off_tick: _,
            cold_queue: _,
            thaw_log: _,
            lane_round,
        } = lane;
        debug_assert_eq!(sub_tick, COUNTER_MARKER, "a lane gives the counter back");
        let round = lane_round.map(|r| *r).unwrap_or_default();
        let mut escapes = holders
            .round
            .take()
            .map_or(0, |v| v.escapes.load(Ordering::Relaxed));
        let purge = self.holders.purge();
        for pos in &round.written {
            if let Some(holder) = holders.map_mut().remove(pos)
                && self.holders.map_mut().insert(*pos, holder).is_some()
            {
                soulshale_base::order::escape("a chunk the world and a lane both hold");
                escapes += 1;
            }
        }
        for (pos, lent) in &round.shared {
            let Some(holder) = holders.get(pos) else {
                continue;
            };
            // A lane that wrote a chunk it only reads: the world never sees that write.
            let same = holder.chunk.live().is_some_and(|c| Arc::ptr_eq(c, lent));
            escapes += soulshale_base::order::escapes(&[("a shared chunk a lane changed", !same)]);
            if holder.read.get() == purge
                && let Some(world) = self.holders.get(pos)
            {
                self.holders.stamp(world);
            }
        }
        for (pos, (_, read)) in &unknown {
            if read.load(Ordering::Relaxed) {
                self.mark_read(*pos);
            }
        }
        (
            Outputs {
                changed,
                block_changes,
                relight,
            },
            round,
            escapes,
            (block_ticks, fluid_ticks),
        )
    }

    /// Appends the outputs of the round's runtimes in walk order to this world's.
    fn merge_outputs(&mut self, outputs: Vec<(Outputs, Vec<ChunkPos>, OutputRuns)>) {
        let mut changed = Vec::with_capacity(outputs.len());
        let mut block_changes = Vec::with_capacity(outputs.len());
        let mut keys = Vec::with_capacity(outputs.len());
        let mut relight: FxHashMap<ChunkPos, Vec<BlockPos>> = FxHashMap::default();
        let mut owned: Vec<(Outputs, Vec<ChunkPos>)> = Vec::with_capacity(outputs.len());
        let mut all_runs = Vec::with_capacity(outputs.len());
        for (out, round_keys, runs) in outputs {
            owned.push((out, round_keys));
            all_runs.push(runs);
        }
        for ((out, round_keys), runs) in owned.iter_mut().zip(&all_runs) {
            changed.push((std::mem::take(&mut out.changed), &runs.changed));
            block_changes.push((std::mem::take(&mut out.block_changes), &runs.block_changes));
            keys.push((std::mem::take(round_keys), &runs.relight_keys));
            for (chunk, positions) in out.relight.drain() {
                relight.entry(chunk).or_default().extend(positions);
            }
        }
        merge_runs(&mut self.changed, changed);
        merge_runs(&mut self.block_changes, block_changes);
        let mut order = Vec::new();
        merge_runs(&mut order, keys);
        // Queues that started before the round grow first, then the new ones in walk order.
        let mut seen: FxHashSet<ChunkPos> = FxHashSet::default();
        let existing: Vec<ChunkPos> = relight
            .keys()
            .copied()
            .filter(|k| self.relight.contains_key(k))
            .collect();
        for chunk in existing.into_iter().chain(order) {
            if !seen.insert(chunk) {
                continue;
            }
            if let Some(positions) = relight.remove(&chunk) {
                self.relight.entry(chunk).or_default().extend(positions);
            }
        }
        // Queues of chunks no unit noted (none should be left).
        for (chunk, positions) in relight {
            self.relight.entry(chunk).or_default().extend(positions);
        }
    }
}
