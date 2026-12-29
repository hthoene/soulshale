//! Synchronous loads of many chunks in one wait (`/forceload add` of an area): all steps they
//! need run on every worker at once, and the chunks go live one after another, as if each had
//! been waited for alone.

use soulshale_base::ChunkPos;
use soulshale_base::hash::FxHashSet;

use super::Chunks;
use super::reads::{LoadWait, Wanted, run_blocking};

/// The chunks one synchronous load waits for together ([`load_area`]).
#[derive(Debug, Default)]
pub(super) struct Area {
    /// In the order they go live, ascending.
    order: Vec<ChunkPos>,
    /// Those that get their level with this load.
    asked: Vec<ChunkPos>,
    /// How many of them are live.
    live: usize,
    /// Full chunks whose turn to go live has not come.
    held: FxHashSet<ChunkPos>,
}

impl Area {
    /// The chunks, each with whether it gets its level with this load.
    pub(super) fn wanted(&self) -> Vec<(ChunkPos, bool)> {
        let asked = |pos| self.asked.binary_search(&pos).is_ok();
        self.order.iter().map(|&pos| (pos, asked(pos))).collect()
    }

    /// Whether a chunk before `pos` still has to go live.
    fn holds_back(&self, pos: ChunkPos) -> bool {
        self.order
            .binary_search(&pos)
            .is_ok_and(|at| at > self.live)
    }
}

/// [`super::load_now`] for all of `chunks` in one wait. They go live in ascending order (x, then
/// z), and come out as if they had been loaded one by one in that order. Returns whether it
/// waited. A chunk that cannot load leaves the wait without it; fewer than two chunks to load,
/// or a load inside a load, do not wait here at all.
pub fn load_area(waiter: &mut impl LoadWait, chunks: &[ChunkPos]) -> bool {
    let world = waiter.chunks();
    if world.loading {
        return false;
    }
    let mut order: Vec<ChunkPos> = chunks
        .iter()
        .copied()
        .filter(|&pos| !world.is_full_at(pos))
        .collect();
    order.sort_unstable();
    order.dedup();
    let count = order.len();
    if count < 2 {
        return false;
    }
    let started = soulshale_platform::time::now();
    for &pos in &order {
        world.read_or_ticket(pos);
    }
    // The levels of the tickets reach the chunks when the wait starts.
    let level = |pos: &ChunkPos| match world.holders.get(pos) {
        Some(holder) => Some(holder.level),
        None => world.system.as_ref().and_then(|s| s.level(*pos)),
    };
    let asked = order
        .iter()
        .copied()
        .filter(|pos| level(pos).is_none_or(|old| old > world.levels.level(*pos)))
        .collect();
    world.area = Area {
        order,
        asked,
        ..Area::default()
    };
    run_blocking(waiter, true, Wanted::Area, |world, _| {
        world.area.live == world.area.order.len()
    });
    let waited = started.elapsed();
    let world = waiter.chunks();
    world.sync_loads.count += 1;
    world.sync_loads.waited += waited;
    log::debug!(
        "Synchronous load of {count} chunks in {} blocked the tick for {:.1} ms",
        world.info.dimension,
        waited.as_secs_f64() * 1000.0
    );
    true
}

impl Chunks {
    /// Lets a full chunk go live ([`Chunks::go_live`]), or holds it back while chunks before it
    /// in the [`Area`] a load waits for are not live; `false` if it is held back.
    pub(super) fn promote(&mut self, pos: ChunkPos) -> bool {
        if self.area.holds_back(pos) {
            if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
                holder.unpromoted = true;
            }
            self.area.held.insert(pos);
            return false;
        }
        self.go_live(pos);
        // The chunks held back for this one follow.
        while self
            .area
            .order
            .get(self.area.live)
            .is_some_and(|&next| self.is_full_at(next))
        {
            self.area.live += 1;
            if let Some(&next) = self.area.order.get(self.area.live)
                && self.area.held.remove(&next)
            {
                self.go_live_late(next);
            }
        }
        true
    }

    /// The wait for the [`Area`] ended: what is still held back goes live, in its order.
    pub(super) fn end_area(&mut self) {
        let area = std::mem::take(&mut self.area);
        for pos in area.order {
            if area.held.contains(&pos) {
                self.go_live_late(pos);
            }
        }
    }

    /// [`Chunks::go_live`] of a chunk that was held back: joining its stored ticks is no change
    /// of a generated chunk, as when it goes live at once.
    fn go_live_late(&mut self, pos: ChunkPos) {
        let as_generated = self.holders.get(&pos).is_some_and(|h| h.as_generated);
        self.go_live(pos);
        if as_generated && let Some(holder) = self.holders.map_mut().get_mut(&pos) {
            holder.as_generated = true;
        }
    }
}
