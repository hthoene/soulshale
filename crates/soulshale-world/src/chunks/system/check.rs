//! Checking queued chunks: the next step of a chunk runs once its neighbours are ready.

use std::sync::Arc;

use soulshale_base::{ChunkPos, jcast};
use soulshale_chunk::ChunkStatus;
use soulshale_chunk::slots::{Priority, RecordKey, StoreOp};

use super::reached;
use super::{ChunkSystem, LivePort, PendingLoad, ProtoHolder};
use crate::chunks::MAX_LEVEL;
use crate::chunks::cold::Slot;
use crate::chunks::guard;
use crate::chunks::levels::required_status;
use crate::chunks::order::WANTED;

/// What a scheduling check of one chunk found.
enum Check {
    /// Nothing more to do.
    Done,
    /// Waits for this chunk to make progress.
    Blocked(ChunkPos),
    /// A job started or a step ran inline.
    Progress,
    /// The job budget is used up.
    Full,
}

/// What the system knows of a neighbour in a check: below full (`Some` status) or full.
enum Neighbour<'a> {
    Proto(&'a ProtoHolder),
    Full,
    Missing,
}

impl ChunkSystem {
    #[inline]
    pub(in crate::chunks) fn blocked_by_refusal(&self, mut pos: ChunkPos) -> bool {
        if self.refused.is_empty() {
            return false;
        }
        // Follow only the dependency where check_chunk stopped. Each step needs a
        // strictly lower status, so the chain is bounded by the generation pyramid.
        let mut required = ChunkStatus::Full;
        while let Some(holder) = self.protos.get(&pos) {
            if holder.refused {
                return true;
            }
            let Some(next) = holder.status().and_then(ChunkStatus::next) else {
                break;
            };
            if next > required || holder.planned != Some(next) || holder.busy {
                break;
            }
            let radius = next.requirement_radius().cast_signed();
            let side = 2 * radius + 1;
            let index = i32::from(holder.scan_from);
            let dx = index % side - radius;
            let dz = index / side - radius;
            let Some(needed) = next.direct_requirement_at(dx.unsigned_abs().max(dz.unsigned_abs()))
            else {
                break;
            };
            required = needed;
            pos = ChunkPos::new(pos.x + dx, pos.z + dz);
        }
        false
    }

    /// Checks the queued chunks until the queue is empty or the job budget is used up.
    pub(in crate::chunks) fn dispatch(&mut self, port: &mut impl LivePort) -> bool {
        if port.pregen().is_some()
            && self.settings.pregen_group_side > 1
            && self.wanted.is_empty()
            && self.slots.generator.generates_groups()
        {
            self.dispatch_steps::<true>(port)
        } else {
            if !self.groups.is_empty() {
                self.release_groups(port);
            }
            self.note_players(port);
            self.dispatch_steps::<false>(port)
        }
    }

    fn dispatch_steps<const GROUP: bool>(&mut self, port: &mut impl LivePort) -> bool {
        let mut progress = false;
        while let Some(&(job, urgency, level, rank, pos)) = self.check.first() {
            // Spawn and full steps (first in the queue) need no job slot: they must not wait
            // until the generation of the whole area is through, or every chunk of a new area
            // would become full in the same tick.
            let forming = if GROUP { self.forming_weight() } else { 0 };
            if job && self.in_flight + forming >= self.job_budget(urgency == WANTED) {
                break;
            }
            self.check.remove(&(job, urgency, level, rank, pos));
            self.queued.remove(&pos);
            match self.check_chunk::<GROUP>(pos, port) {
                Check::Done => {}
                Check::Progress => progress = true,
                Check::Blocked(on) => {
                    self.waiters.entry(on).or_default().push(pos);
                    if urgency == WANTED {
                        self.want_blocker(on, port);
                    }
                }
                Check::Full => {
                    self.enqueue(pos, port);
                    break;
                }
            }
        }
        (GROUP && self.start_groups(port)) || progress
    }

    fn neighbour<'a>(&'a self, pos: ChunkPos, port: &impl LivePort) -> Neighbour<'a> {
        match self.protos.get(&pos) {
            Some(holder) => Neighbour::Proto(holder),
            None if port.full(pos).is_some() => Neighbour::Full,
            None => Neighbour::Missing,
        }
    }

    /// A full chunk of the world in the queue: its generation ticket goes, and it goes live
    /// once its level asks for a full chunk.
    fn check_full(&mut self, pos: ChunkPos, port: &mut impl LivePort) -> Check {
        let Some((level, unpromoted)) = port.full(pos) else {
            return Check::Done;
        };
        let Some(required) = required_status(level) else {
            return Check::Done;
        };
        port.set_generation_ticket(pos, None);
        if !unpromoted || required != ChunkStatus::Full {
            return Check::Done;
        }
        if self.between_ticks && !self.promote_now.contains(&pos) {
            if self.due_next_tick.insert(pos) {
                self.due_new.push(pos);
            }
            return Check::Done;
        }
        if !port.promote(pos) {
            return Check::Done;
        }
        self.wake(pos, port);
        Check::Progress
    }

    /// Advances a chunk by one step if it can.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "distances and scan positions are bounded by the view distance and the status list"
    )]
    fn check_chunk<const GROUP: bool>(&mut self, pos: ChunkPos, port: &mut impl LivePort) -> Check {
        let Some(holder) = self.protos.get(&pos) else {
            return self.check_full(pos, port);
        };
        let Some(required) = required_status(holder.level) else {
            return Check::Done;
        };
        // A chunk a forming group only writes may still join it ([`super::group`]).
        let reserved = holder.busy;
        if reserved
            && (!GROUP
                || holder
                    .group
                    .is_none_or(|group| !self.may_join_reserved(pos, group)))
        {
            return Check::Blocked(pos);
        }
        let Some(status) = holder.status() else {
            return self.start_load(pos, port);
        };
        if holder.refused {
            return Check::Done;
        }
        if !self.pregen_waits.is_empty() {
            self.pregen_waits.remove(&pos);
        }
        let Some(next) = status.next().filter(|_| status < required) else {
            if !reserved {
                port.set_generation_ticket(pos, None);
            }
            self.note_cold(pos, port.tick());
            return Check::Done;
        };
        if reserved && next != ChunkStatus::Features {
            return Check::Blocked(pos);
        }
        // The first check of a step adds every missing neighbour it needs, so they load
        // together; later checks stop at the first one not ready.
        let plan = holder.planned != Some(next);
        if self.between_ticks
            && matches!(next, ChunkStatus::Spawn | ChunkStatus::Full)
            && !self.promote_now.contains(&pos)
        {
            if self.due_next_tick.insert(pos) {
                self.due_new.push(pos);
            }
            return Check::Done;
        }
        let radius = next.requirement_radius().cast_signed();
        let resume = if plan {
            0
        } else {
            usize::from(holder.scan_from)
        };
        let missing = self.missing_neighbour(pos, next, (plan, resume), port);
        if let Some(holder) = self.protos.get_mut(&pos) {
            holder.planned = Some(next);
            holder.scan_from = missing.map_or(0, |(i, _)| i as u16);
        }
        if let Some((_, other)) = missing {
            return Check::Blocked(other);
        }
        // The group of its area this step may join ([`super::group`]).
        let grouped = GROUP && self.may_group(pos, next, port);
        let own = if grouped {
            self.own_group(pos, next)
        } else {
            None
        };
        if reserved && own.is_none() {
            return Check::Blocked(pos);
        }
        if next == ChunkStatus::Features
            && self.settings.vanilla_feature_order
            && let Some(other) = self.decorates_before(pos, port, |other| {
                own.is_some_and(|group| self.is_member(group, other))
            })
        {
            // It may wait on this chunk after a level change swapped their order: it checks
            // again with the current order.
            self.enqueue(other, port);
            return Check::Blocked(other);
        }
        if next == ChunkStatus::Light
            && let Some(other) = self.light_waits_for(pos, port)
        {
            return Check::Blocked(other);
        }
        let write = next.write_radius().cast_signed();
        for dz in -write..=write {
            for dx in -write..=write {
                let other = ChunkPos::new(pos.x + dx, pos.z + dz);
                // Reserved by the group it joins: written in the same job.
                if self
                    .protos
                    .get(&other)
                    .is_some_and(|h| h.busy && (own.is_none() || h.group != own))
                {
                    return Check::Blocked(other);
                }
            }
        }
        if guard::stopped(&*self.slots.generator, next) {
            self.light_at_once(port);
            return Check::Done;
        }
        if grouped {
            self.join_group(pos, next, port);
        } else {
            self.run_step(pos, next, radius, write, port);
        }
        Check::Progress
    }

    /// The first chunk around `pos` that is not as far as the step to `next` needs it, with its
    /// index into the square around `pos` (z, then x).
    ///
    /// The map of statuses ([`super::reached`]) answers for most chunks at once; only those it does
    /// not show ready are looked up. A later check resumes at the neighbour the last one was
    /// blocked on (`resume`) and wraps around, so every neighbour is still checked once before the
    /// step runs. With `plan` every neighbour that is not ready gets what it needs to come.
    fn missing_neighbour(
        &mut self,
        pos: ChunkPos,
        next: ChunkStatus,
        (plan, resume): (bool, usize),
        port: &mut impl LivePort,
    ) -> Option<(usize, ChunkPos)> {
        let radius = next.requirement_radius().cast_signed();
        let side = 2 * radius + 1;
        let width = jcast::index(side);
        let cells = width * width;
        let mut known = reached::NOTHING;
        let min = ChunkPos::new(pos.x - radius, pos.z - radius);
        self.reached.copy(min, width, width, &mut known);
        let needs = *self.needs.of(next);
        let at = |i: usize| {
            let (dz, dx) = (jcast::len(i) / side - radius, jcast::len(i) % side - radius);
            ChunkPos::new(pos.x + dx, pos.z + dz)
        };
        debug_assert!(
            (0..cells).all(|i| {
                known[i] == 0
                    || match self.neighbour(at(i), port) {
                        Neighbour::Full => true,
                        Neighbour::Proto(h) => {
                            !h.refused && h.status().is_some_and(|s| reached::shows(known[i]) <= s)
                        }
                        Neighbour::Missing => false,
                    }
            }),
            "the map of statuses is ahead of a chunk around {pos:?}"
        );
        if reached::all_ready(&known[..cells], &needs[..cells]) {
            return None;
        }
        let resume = resume.min(cells);
        let mut missing = None;
        for i in (resume..cells).chain(0..resume) {
            if reached::is_ready(known[i], needs[i]) {
                continue;
            }
            let other = at(i);
            let Some(needed) =
                next.direct_requirement_at(pos.chessboard_distance(other).unsigned_abs())
            else {
                continue;
            };
            match self.neighbour(other, port) {
                // A full chunk has every status.
                Neighbour::Full => continue,
                Neighbour::Proto(holder)
                    if !holder.refused && holder.status().is_some_and(|s| s >= needed) =>
                {
                    continue;
                }
                Neighbour::Missing => self.add_dependency(pos, other, port),
                // Kept only by a generation ticket that is gone: this chunk's own
                // ticket keeps it.
                Neighbour::Proto(holder) if required_status(holder.level) < Some(needed) => {
                    port.add_generation_ticket(pos);
                }
                Neighbour::Proto(_) => {}
            }
            missing.get_or_insert((i, other));
            if !plan {
                break;
            }
        }
        missing
    }

    /// Adds the holder of a chunk that a step of `of` needs but no ticket reaches.
    fn add_dependency(&mut self, of: ChunkPos, pos: ChunkPos, port: &mut impl LivePort) {
        port.add_generation_ticket(of);
        let level = port.level(pos);
        if level > MAX_LEVEL {
            return;
        }
        self.protos.insert(
            pos,
            ProtoHolder {
                level,
                stands_alone: self.chunks_stand_alone,
                ..ProtoHolder::default()
            },
        );
        self.enqueue(pos, port);
    }

    fn start_load(&mut self, pos: ChunkPos, port: &mut impl LivePort) -> Check {
        let wanted = self.is_wanted(pos, ChunkStatus::Empty.reach());
        if self.in_flight >= self.job_budget(wanted) {
            return Check::Full;
        }
        if self.recent_unloads.take(port.tick(), pos) {
            self.waste.reloaded += 1;
        }
        if let Some(mut encoding) = port.encoding(pos) {
            // A save being encoded answers the load; a full chunk goes to the world, unless it
            // still has to be lit, like one from the store.
            let mut full = encoding.status == ChunkStatus::Full;
            if let Some(holder) = self.protos.get_mut(&pos) {
                holder.light_read = encoding.status >= ChunkStatus::InitializeLight;
                holder.retrogen = encoding.biome_retrogen;
                holder.saved.full_stored = encoding.highest_generated() == ChunkStatus::Full;
                if ProtoHolder::lights_again(&encoding) {
                    holder.light_again(Arc::make_mut(&mut encoding));
                    full = false;
                }
                self.reached.note(&encoding);
                holder.chunk = Slot::Live(encoding);
                holder.saved.entities_stored = true;
                holder.touch(pos, port);
                holder.touch_entities(pos, port);
                // Its save may have failed for the POI alone, and is not tried again now.
                holder.touch_poi(pos, port);
            }
            if full {
                self.hand_over(pos, port);
            }
            self.wake(pos, port);
            return Check::Progress;
        }
        let token = self.next_token();
        let Some(holder) = self.protos.get_mut(&pos) else {
            return Check::Done;
        };
        holder.busy = true;
        self.in_flight += 1;
        holder.loading = Some(token);
        let priority = if wanted {
            Priority::Urgent
        } else {
            Priority::View(holder.level)
        };
        self.loads.insert(
            token,
            PendingLoad {
                pos,
                ..PendingLoad::default()
            },
        );
        let dimension = self.settings.save.dimension;
        self.slots.store.submit(
            token,
            vec![
                StoreOp::Get(RecordKey::chunk(dimension, pos)),
                StoreOp::Get(RecordKey::entities(dimension, pos)),
                StoreOp::Get(RecordKey::poi(dimension, pos)),
            ],
            priority,
            self.inbox_tx.clone(),
        );
        Check::Progress
    }
}
