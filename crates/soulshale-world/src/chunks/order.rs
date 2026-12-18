//! The order of chunk jobs on the compute pool: their urgency and priority.

/// The order of a chunk's next step (lower first): the level of the most urgent chunk that
/// may wait for it, its own level less the step's [`soulshale_chunk::ChunkStatus::reach`].
/// The chunk under a player and everything its way to full needs (the structure starts eleven
/// chunks away included) then come before the chunks around it, whose own levels are higher.
/// Steps of the same urgency go by level: where a view moves, the chunks entering it finish
/// before the work for the chunks after them. A chunk ahead of a flying player counts `ahead`
/// levels more urgent ([`super::Chunks::set_fronts`]). Everything outside the urgent areas
/// ([`super::Chunks::set_urgent`]) comes after the work inside them ([`NOT_URGENT`]).
pub(super) fn urgency(level: u8, reach: u8, ahead: u8, urgent: bool) -> u8 {
    let urgency = level.saturating_sub(reach).saturating_sub(ahead);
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

/// The levels a chunk at `pos` is more urgent ahead of the view at `center` flying towards
/// `front` ([`super::Chunks::set_fronts`]): half of how much nearer it is to the front than
/// to the centre, 0 for chunks farther from the front than the view's centre is.
pub(super) fn ahead(pos: ChunkPos, center: ChunkPos, front: ChunkPos) -> u8 {
    let to_front = pos.chessboard_distance(front);
    if to_front > center.chessboard_distance(front) {
        return 0;
    }
    u8::try_from((pos.chessboard_distance(center) - to_front).max(0) / 2).unwrap_or(u8::MAX)
}

use soulshale_base::ChunkPos;

impl super::Chunks {
    /// Sets the points the players' views move towards (a flying player's view centre ahead in
    /// its direction; at most [`super::MAX_FOCUS`]). Within one urgency, chunks nearer to a
    /// focus point are loaded and generated first, so a moving view fills ahead first. Only the
    /// order of the work changes, never its result.
    pub fn set_focus(&mut self, focus: &[ChunkPos]) {
        if let Some(system) = &mut self.system {
            system.set_focus(focus);
        }
    }

    /// Sets the views of the flying players as (centre, front) pairs (at most
    /// [`super::MAX_FOCUS`]): the front is the point straight ahead at the edge of the view.
    /// With [`super::ChunkSettings::front_first`], while the generation is saturated (the job
    /// budget is used up), a chunk nearer to a front than to its view's centre is queued
    /// half the difference of both distances more urgent: the chunks ahead are built before
    /// those at the sides at the same distance, nearest to the line of flight first, and a
    /// row ahead before the rest of its ring. Only chunks some ticket asks for are reordered,
    /// nothing is generated beyond the view; only the order of the work changes, never its
    /// result.
    pub fn set_fronts(&mut self, fronts: &[(ChunkPos, ChunkPos)]) {
        if let Some(system) = &mut self.system {
            system.set_fronts(fronts);
        }
    }

    /// Sets the areas whose work goes before all other chunk work (at most
    /// [`super::MAX_FOCUS`]): the centres and radii of full chunks a joining player waits for
    /// (`PrepareSpawnTask`). The chunks their generation needs (up to the structure starts
    /// `RADIUS_AROUND_FULL` further) are loaded and generated first, in their usual order
    /// among themselves, so a join into new terrain does not wait behind the views of players
    /// already online. Chunks already queued in an area that became urgent move up at once
    /// (else a step queued for another player's view could wait behind new work for ever,
    /// #691); everything else queued before keeps its order until its next step. Only the
    /// order of the work changes, never its result.
    pub fn set_urgent(&mut self, areas: &[(ChunkPos, u8)]) {
        if let Some(system) = &mut self.system {
            system.set_urgent(areas);
        }
    }

    /// Switches Vanilla's order of features steps
    /// ([`super::ChunkSettings::vanilla_feature_order`]) and returns the previous setting, e.g.
    /// for the spawn search of a new world, whose terrain must come out as Vanilla's in every
    /// profile. Switched off, the chunks waiting for an earlier neighbour check again.
    pub fn set_vanilla_feature_order(&mut self, on: bool) -> bool {
        let old = std::mem::replace(&mut self.settings.vanilla_feature_order, on);
        self.with_system(|system, world| system.set_vanilla_feature_order(on, world))
            .unwrap_or(old)
    }
}

#[cfg(test)]
mod tests {
    use super::{ChunkPos, ahead, urgency};

    #[test]
    fn the_front_row_goes_before_the_sides_of_its_ring() {
        // A view of 32 at the origin flying east (+x).
        let (center, front) = (ChunkPos::new(0, 0), ChunkPos::new(32, 0));
        let at = |x, z| {
            let pos = ChunkPos::new(x, z);
            urgency(
                32 + pos.chessboard_distance(center) as u8,
                0,
                ahead(pos, center, front),
                true,
            )
        };
        // The edge ahead before the sides of the same ring, and before nearer side chunks.
        assert!(at(32, 0) < at(32, 20));
        assert!(at(32, 20) < at(32, 31));
        assert!(at(32, 0) < at(20, 30));
        assert!(at(32, 0) < at(0, 32));
        // Near the line of flight, nearer first.
        assert!(at(20, 0) <= at(32, 0));
        // Behind the player and at the sides: as without a front.
        assert_eq!(ahead(ChunkPos::new(-10, 0), center, front), 0);
        assert_eq!(ahead(ChunkPos::new(0, 32), center, front), 0);
        // Nothing beyond the view's distance of the front, however far ahead.
        assert_eq!(ahead(ChunkPos::new(1000, 0), center, front), 0);
    }
}
