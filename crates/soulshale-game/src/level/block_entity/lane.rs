//! Lane rounds of [`BlockEntities`]: a lane holds the block entities and game event listeners
//! of its chunks ([`BlockEntities::lend`]); the main lane keeps the rest and the tick order.
//!
//! Field by field (the destructuring in [`BlockEntities::lend`] and
//! [`BlockEntities::take_back`] spells it out):
//!
//! - *split by chunk*: the block entities, their touched chunks and the listeners;
//! - *ordered*: the counters (ids, ticker slots, the change sequence) go from unit to unit in
//!   walk order through the round (`Stream::BlockEntityCounters`), and new tickers join the
//!   pending list in walk order;
//! - *the main lane's only*: the tick order of the tickers (lanes tick no block entities);
//! - *counted*: the gateways, moving pistons and the shulker lid epoch (a cache key) start as
//!   the world's in every lane, and the world adds up what each lane changed.

use std::sync::atomic::{AtomicU32, Ordering};

use soulshale_base::hash::FxHashSet;
use soulshale_base::order::{Runner, Runs, Sequencer, merge_runs};
use soulshale_base::{BlockPos, ChunkPos};

use super::BlockEntities;

/// What one runner of a round keeps aside.
#[derive(Debug, Default)]
pub(crate) struct BlockRound {
    /// The pending tickers the main lane had at the start.
    pending_before: Vec<(BlockPos, u32)>,
    pending_runs: Runs,
    /// The counts at the start (a lane's changes are added to the world's).
    start_gateways: usize,
    start_moving: usize,
    start_lid: u64,
    /// A lane's chunks; `None` for the main lane.
    owned: Option<FxHashSet<ChunkPos>>,
    /// The main lane's chunks that lanes hold.
    lent: FxHashSet<ChunkPos>,
    /// Lookups in chunks another lane holds.
    escapes: AtomicU32,
}

impl BlockRound {
    /// A lookup in `chunk` found no block entities: an escape if another lane holds it.
    #[cold]
    pub(super) fn check(&self, chunk: ChunkPos) {
        let foreign = match &self.owned {
            Some(owned) => !owned.contains(&chunk),
            None => self.lent.contains(&chunk),
        };
        if foreign {
            soulshale_base::order::escape("a block entity another runner holds");
            self.escapes.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl BlockEntities {
    /// Starts a lane round on the world's block entities: the counters go to the round, the
    /// pending tickers wait aside.
    pub(crate) fn begin_round(&mut self, sequencer: &Sequencer) {
        self.counters.hand_in(sequencer);
        self.round = Some(Box::new(BlockRound {
            pending_before: std::mem::take(&mut self.pending),
            ..BlockRound::default()
        }));
    }

    /// The block entities of `chunks` for a lane; they are the lane's until
    /// [`Self::end_round`].
    pub(crate) fn lend(&mut self, chunks: &FxHashSet<ChunkPos>) -> BlockEntities {
        let BlockEntities {
            chunks: entries,
            touched,
            tickers: _,
            pending: _,
            counters,
            listeners,
            gateways,
            moving_pistons,
            lid_epoch,
            round: world_round,
        } = self;
        let mut lane = BlockEntities {
            listeners: listeners.lend(chunks),
            counters: counters.lane_copy(),
            gateways: *gateways,
            moving_pistons: *moving_pistons,
            lid_epoch: *lid_epoch,
            round: Some(Box::new(BlockRound {
                start_gateways: *gateways,
                start_moving: *moving_pistons,
                start_lid: *lid_epoch,
                owned: Some(chunks.clone()),
                ..BlockRound::default()
            })),
            ..BlockEntities::default()
        };
        if let Some(round) = world_round {
            round.lent.extend(chunks.iter().copied());
        }
        for &chunk in chunks {
            if let Some(map) = entries.remove(&chunk) {
                lane.chunks.insert(chunk, map);
            }
            if touched.remove(&chunk) {
                lane.touched.insert(chunk);
            }
        }
        lane
    }

    /// The unit at `position` of the round ended.
    pub(crate) fn mark_unit(&mut self, position: u64) {
        if let Some(round) = &mut self.round {
            round.pending_runs.mark(position, self.pending.len());
        }
    }

    /// After every unit: hands the counters back to the round if the unit took them.
    pub(crate) fn give_back(&mut self, runner: &Runner) {
        self.counters.give_back(runner);
    }

    /// Ends the round: the lanes' block entities and listeners come back, the new tickers
    /// join the pending list in walk order and the counters return from the round. Returns
    /// the escapes: lookups in chunks of another lane.
    pub(crate) fn end_round(&mut self, lanes: Vec<BlockEntities>, sequencer: &Sequencer) -> u32 {
        let Some(round) = self.round.take() else {
            return 0;
        };
        let mut escapes = round.escapes.into_inner();
        let mut lists = vec![(std::mem::take(&mut self.pending), round.pending_runs)];
        for lane in lanes {
            let (pending, runs, lane_escapes) = self.take_back(lane);
            escapes += lane_escapes;
            lists.push((pending, runs));
        }
        self.pending = round.pending_before;
        let (lists, runs): (Vec<_>, Vec<_>) = lists.into_iter().unzip();
        merge_runs(&mut self.pending, lists.into_iter().zip(&runs).collect());
        self.counters.finish(sequencer);
        escapes
    }

    /// Puts one lane's block entities back; returns its pending tickers and its escapes.
    fn take_back(&mut self, lane: BlockEntities) -> (Vec<(BlockPos, u32)>, Runs, u32) {
        let BlockEntities {
            chunks,
            touched,
            tickers: _,
            pending,
            counters: _,
            listeners,
            gateways,
            moving_pistons,
            lid_epoch,
            round,
        } = lane;
        let round = round.map(|r| *r).unwrap_or_default();
        self.chunks.extend(chunks);
        self.touched.extend(touched);
        self.listeners.take_back(listeners);
        self.gateways = (self.gateways + gateways).saturating_sub(round.start_gateways);
        self.moving_pistons =
            (self.moving_pistons + moving_pistons).saturating_sub(round.start_moving);
        self.lid_epoch = self
            .lid_epoch
            .wrapping_add(lid_epoch.wrapping_sub(round.start_lid));
        (pending, round.pending_runs, round.escapes.into_inner())
    }
}
