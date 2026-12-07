//! The order of chunk jobs on the compute pool: their urgency and priority.

/// The order of a chunk's next step (lower first): the level of the most urgent chunk that
/// may wait for it, its own level less the step's [`soulshale_chunk::ChunkStatus::reach`].
/// The chunk under a player and everything its way to full needs (the structure starts eleven
/// chunks away included) then come before the chunks around it, whose own levels are higher.
/// Steps of the same urgency go by level: where a view moves, the chunks entering it finish
/// before the work for the chunks after them. Everything outside the urgent areas
/// ([`super::Chunks::set_urgent`]) comes after the work inside them ([`NOT_URGENT`]).
pub(super) fn urgency(level: u8, reach: u8, urgent: bool) -> u8 {
    let urgency = level.saturating_sub(reach);
    if urgent {
        urgency
    } else {
        urgency.saturating_add(NOT_URGENT)
    }
}

/// Added to the [`urgency`] of work outside the urgent areas: above every level.
pub(super) const NOT_URGENT: u8 = 64;

/// The compute-pool priority of a chunk job: by urgency ([`urgency`]), then by level, then by
/// rank ([`super::Chunks::set_focus`]). Below `1 << 20`, where the plugins' background jobs
/// start.
pub(super) fn job_priority(urgency: u8, level: u8, rank: u8) -> u32 {
    u32::from(urgency.min(127)) << 13 | u32::from(level.min(63)) << 7 | u32::from(rank.min(127))
}

use soulshale_base::ChunkPos;
use soulshale_chunk::ChunkStatus;
use soulshale_chunk::slots::RADIUS_AROUND_FULL;

use super::MAX_FOCUS;
use super::levels::{FULL_LEVEL, required_status};

impl super::Chunks {
    /// The order of a chunk within its level: its chessboard distance to the nearest focus
    /// point, 0 without any.
    pub(super) fn rank(&self, pos: ChunkPos) -> u8 {
        self.focus
            .iter()
            .map(|focus| pos.chessboard_distance(*focus))
            .min()
            .map_or(0, |distance| u8::try_from(distance).unwrap_or(u8::MAX))
    }

    /// Whether a chunk lies in an urgent area ([`Self::set_urgent`]).
    pub(super) fn is_urgent(&self, pos: ChunkPos) -> bool {
        self.urgent
            .iter()
            .any(|&(center, reach)| pos.chessboard_distance(center) <= i32::from(reach))
    }

    /// Sets the points the players' views move towards (a flying player's view centre ahead in
    /// its direction; at most [`MAX_FOCUS`]). Within one urgency, chunks nearer to a focus point
    /// are loaded and generated first, so a moving view fills ahead first. Only the order of
    /// the work changes, never its result.
    pub fn set_focus(&mut self, focus: &[ChunkPos]) {
        self.focus.clear();
        self.focus.extend(focus.iter().take(MAX_FOCUS).copied());
    }

    /// Sets the areas whose work goes before all other chunk work (at most [`MAX_FOCUS`]): the
    /// centres and radii of full chunks a joining player waits for (`PrepareSpawnTask`). The
    /// chunks their generation needs (up to the structure starts [`RADIUS_AROUND_FULL`]
    /// further) are loaded and generated first, in their usual order among themselves, so a
    /// join into new terrain does not wait behind the views of players already online. Chunks
    /// already queued in an area that became urgent move up at once (else a step queued for
    /// another player's view could wait behind new work for ever, #691); everything else
    /// queued before keeps its order until its next step. Only the order of the work changes,
    /// never its result.
    pub fn set_urgent(&mut self, areas: &[(ChunkPos, u8)]) {
        let old = std::mem::take(&mut self.urgent);
        self.urgent
            .extend(areas.iter().take(MAX_FOCUS).map(|&(center, radius)| {
                (
                    center,
                    radius.saturating_add(u8::try_from(RADIUS_AROUND_FULL).unwrap_or(u8::MAX)),
                )
            }));
        for i in 0..self.urgent.len() {
            let area = self.urgent[i];
            if !old.contains(&area) {
                self.promote_queued(area);
            }
        }
    }

    /// Gives the chunks queued without urgency in `area` (centre, reach) their urgent place
    /// in the queue ([`Chunks::set_urgent`]).
    fn promote_queued(&mut self, (center, reach): (ChunkPos, u8)) {
        let r = i32::from(reach);
        for dz in -r..=r {
            for dx in -r..=r {
                let pos = ChunkPos::new(center.x.wrapping_add(dx), center.z.wrapping_add(dz));
                let Some(holder) = self.holders.map_mut().get_mut(&pos) else {
                    continue;
                };
                if !holder.queued || holder.urgent {
                    continue;
                }
                let job = !holder.queued_inline;
                let (level, reach, rank) = (holder.level, holder.queued_reach, holder.rank);
                holder.urgent = true;
                self.check
                    .remove(&(job, urgency(level, reach, false), level, rank, pos));
                self.check
                    .insert((job, urgency(level, reach, true), level, rank, pos));
            }
        }
    }

    /// The place of a chunk in Vanilla's order of features steps (#388): Vanilla decorates
    /// through the generation task of every chunk that must become full (`ChunkGenerationTask`,
    /// tasks by ticket level, then position), which runs the features of its 3×3 area x first,
    /// then z (`scheduleLayer`) once its terrain is done; a chunk is decorated by the first task
    /// that reaches it. Features write into the neighbours, so the order changes the result
    /// (trees, leaf litter). A chunk no full chunk needs decorates on its own.
    pub(super) fn decoration_order(&self, pos: ChunkPos) -> (u8, ChunkPos, u8) {
        let mut order = (self.holders.get(&pos).map_or(u8::MAX, |h| h.level), pos, 4);
        for (x, dx) in (-1..=1).enumerate() {
            for (z, dz) in (-1..=1).enumerate() {
                let task = ChunkPos::new(pos.x - dx, pos.z - dz);
                if let Some(holder) = self.holders.get(&task)
                    && holder.level <= FULL_LEVEL
                {
                    // The index in the 3×3 area, x first: at most 8.
                    let index = u8::try_from(x * 3 + z).unwrap_or(u8::MAX);
                    order = order.min((holder.level, task, index));
                }
            }
        }
        order
    }

    /// A chunk within 2 (the features of both write into the same chunks) that must still be
    /// decorated before `pos` in Vanilla's order ([`Self::decoration_order`]).
    pub(super) fn decorates_before(&self, pos: ChunkPos) -> Option<ChunkPos> {
        let mut order = None;
        for dx in -2..=2 {
            for dz in -2..=2 {
                let other = ChunkPos::new(pos.x + dx, pos.z + dz);
                if other == pos {
                    continue;
                }
                let Some(holder) = self.holders.get(&other) else {
                    continue;
                };
                if holder.status().is_some_and(|s| s >= ChunkStatus::Features)
                    || required_status(holder.level).is_none_or(|s| s < ChunkStatus::Features)
                {
                    continue;
                }
                let own = *order.get_or_insert_with(|| self.decoration_order(pos));
                if self.decoration_order(other) < own {
                    return Some(other);
                }
            }
        }
        None
    }

    /// Switches Vanilla's order of features steps ([`super::ChunkSettings::vanilla_feature_order`])
    /// and returns the previous setting, e.g. for the spawn search of a new world, whose terrain
    /// must come out as Vanilla's in every profile. Switched off, the chunks waiting for an
    /// earlier neighbour check again.
    pub fn set_vanilla_feature_order(&mut self, on: bool) -> bool {
        let old = std::mem::replace(&mut self.settings.vanilla_feature_order, on);
        if old && !on {
            let waiting: Vec<_> = self.waiters.drain().flat_map(|(_, w)| w).collect();
            for pos in waiting {
                self.enqueue(pos);
            }
        }
        old
    }
}
