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

impl super::Chunks {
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
