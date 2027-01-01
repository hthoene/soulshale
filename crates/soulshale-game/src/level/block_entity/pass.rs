//! What the block entity pass knows about the chunk of the ticker it looks at.
//!
//! Most loaded tickers do not run in a tick: their chunk does not block tick (players moved on
//! and it is not unloaded yet). The tickers of a chunk lie next to each other in the list (a
//! chunk's block entities join it together when it loads), so the pass asks once per run of
//! tickers in one chunk whether the chunk ticks (nine chunk lookups) and whether it holds block
//! entities at all, instead of once per ticker; tickers of a chunk that does not tick then cost
//! no lookup at all.
//!
//! A sleeping hopper costs no lookup either while nothing changes around it
//! ([`crate::block::hopper::sleep::rests_on`]).

use soulshale_base::ChunkPos;

use super::{is_valid, runtime};
use crate::block::hopper::sleep;
use crate::level::tiles::Pick;
use crate::level::timings::{BlockCost, Timer};
use crate::state::Level;
use crate::state::level::block_entity::Ticker;

/// The chunk of a ticker, for the pass.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Chunk {
    /// The chunk has no block entities: every slot of its tickers is dead. A slot never comes
    /// back to life (a new block entity gets a new slot), so this holds for the whole pass.
    Gone,
    /// The chunk has block entities but does not block tick: its tickers stay and do not run.
    Idle,
    /// The chunk block ticks: its tickers are checked one by one.
    Ticks,
}

/// [`Chunk`] of the chunk asked last, while
/// [`Chunks::ticking_epoch`](soulshale_world::chunks::Chunks::ticking_epoch) stands still: an
/// earlier ticker of the pass that loads a chunk or changes tickets moves it.
pub(super) struct ChunkMemo {
    chunk: ChunkPos,
    epoch: u64,
    state: Chunk,
}

impl Default for ChunkMemo {
    fn default() -> Self {
        // The epoch only counts up from 0, so the first question always asks the level.
        ChunkMemo {
            chunk: ChunkPos::new(0, 0),
            epoch: u64::MAX,
            state: Chunk::Gone,
        }
    }
}

impl ChunkMemo {
    /// [`Chunk`] of `chunk` now.
    #[inline]
    pub(super) fn of(&mut self, level: &Level, chunk: ChunkPos) -> Chunk {
        let epoch = level.chunks.ticking_epoch();
        if self.chunk != chunk || self.epoch != epoch {
            *self = ChunkMemo {
                chunk,
                epoch,
                state: state(level, chunk),
            };
        }
        // `Gone` holds for the pass; otherwise whether the chunk ticks may only change with the
        // epoch.
        debug_assert!(
            self.state == Chunk::Gone
                || (self.state == Chunk::Ticks) == level.is_block_ticking(chunk),
            "{chunk:?} changed its ticking without the ticking epoch moving"
        );
        self.state
    }
}

/// Starts loading the blocks of the tickers ahead into the cache: each ticker reads its block,
/// which is seldom there with many of them in many chunks. Only reads; what the tickers before
/// change meanwhile costs the cache lines at most.
#[derive(Default)]
pub(super) struct Ahead {
    memo: ChunkMemo,
    /// The tickers [`Self::prefetch`] looked at last, by index, whose chunk ticked and that do
    /// not sleep.
    ticks: [bool; 16],
}

impl Ahead {
    /// Before the ticker `index` of the list runs.
    #[inline]
    pub(super) fn prefetch(&mut self, level: &Level, index: usize) {
        const FIRST: usize = 8;
        let tickers = &level.block_entities.tickers;
        if let Some(next) = tickers.get(index + FIRST) {
            let ticks =
                next.rest.is_none() && self.memo.of(level, next.pos.chunk()) == Chunk::Ticks;
            self.ticks[(index + FIRST) % 16] = ticks;
        }
        for (ahead, stage) in [(FIRST, 0), (5, 1), (3, 2)] {
            if self.ticks[(index + ahead) % 16]
                && let Some(next) = tickers.get(index + ahead)
            {
                level.prefetch_pick(Pick::Block(next.pos), stage);
            }
        }
    }
}

fn state(level: &Level, chunk: ChunkPos) -> Chunk {
    if !level.block_entities.chunks.contains_key(&chunk) {
        Chunk::Gone
    } else if level.is_block_ticking(chunk) {
        Chunk::Ticks
    } else {
        Chunk::Idle
    }
}

impl Level {
    /// The pass, with the chunk of each ticker asked once per run of tickers in it
    /// ([`ChunkMemo`]): tickers of a chunk that does not tick are passed over without
    /// looking up their slot, so a dead one among them leaves the list only once its chunk
    /// ticks, unloads or the dead slots add up
    /// ([`super::BlockEntities::ticker_deaths`]). It never runs, so the tickers that run, their
    /// order and their checks are Vanilla's.
    pub(super) fn tick_block_entities_with<T: Timer>(&mut self, timer: &mut T) {
        let store = &mut self.block_entities;
        let pending = std::mem::take(&mut store.pending);
        store
            .tickers
            .extend(pending.into_iter().map(|(pos, id)| Ticker {
                pos,
                id,
                rest: None,
            }));
        let sweep = store.ticker_deaths > store.tickers.len() / 16 + 64;
        if sweep {
            store.ticker_deaths = 0;
        }
        let mut memo = ChunkMemo::default();
        let mut ahead = Ahead::default();
        let mut index = 0;
        let mut kept = 0;
        while index < self.block_entities.tickers.len() {
            let mut ticker = self.block_entities.tickers[index];
            ahead.prefetch(self, index);
            index += 1;
            let keep = match memo.of(self, ticker.pos.chunk()) {
                Chunk::Gone => false,
                Chunk::Idle if !sweep => true,
                Chunk::Idle => self
                    .block_entities
                    .entry(ticker.pos)
                    .is_some_and(|entry| entry.ticker == Some(ticker.id)),
                Chunk::Ticks => {
                    self.tick_resting(timer, &ticker) || self.tick_ticker(timer, &mut ticker)
                }
            };
            if keep {
                self.block_entities.tickers[kept] = ticker;
                kept += 1;
            } else if let Some(rest) = ticker.rest {
                self.block_entities.rests.release(rest);
            }
        }
        self.block_entities.tickers.truncate(kept);
    }

    /// The tick of a hopper that sleeps on; `false` when the ticker has to run. A rest proves
    /// the checks of [`Self::tick_ticker`]: a change of the slot or of the block ends it.
    #[inline]
    fn tick_resting<T: Timer>(&mut self, timer: &mut T, ticker: &Ticker) -> bool {
        let Some(rest) = ticker.rest else {
            return false;
        };
        if !self.border.is_block_within_bounds(ticker.pos) {
            return false;
        }
        let mark = timer.start();
        let Some(state) = sleep::rests_on(self, rest, ticker.pos) else {
            return false;
        };
        timer.record(ticker.pos, mark, || {
            BlockCost::BlockEntity(state.block().info().block_entity)
        });
        self.plugin_safe_point();
        true
    }

    /// One ticker in a block ticking chunk: it runs if its slot is live, it is inside the world
    /// border and its block fits its block entity. Returns whether it stays in the list (its
    /// slot is live).
    #[inline]
    fn tick_ticker<T: Timer>(&mut self, timer: &mut T, ticker: &mut Ticker) -> bool {
        let pos = ticker.pos;
        let run = match self.block_entities.entry(pos) {
            Some(entry) if entry.ticker == Some(ticker.id) => runtime::ticker_now(&entry.entity),
            _ => return false,
        };
        let Some(run) = run else {
            return true;
        };
        // `LevelChunk.isTicking`: inside the world border (the chunk ticks).
        if !self.border.is_block_within_bounds(pos) {
            return true;
        }
        let state = self.block(pos);
        if self
            .block_entities
            .get(pos)
            .is_some_and(|entity| is_valid(entity, state))
        {
            let mark = timer.start();
            self.block_entities.rests.now = None;
            run(self, pos, state);
            self.keep_rest(ticker);
            timer.record(pos, mark, || {
                BlockCost::BlockEntity(state.block().info().block_entity)
            });
            self.plugin_safe_point();
        }
        true
    }

    /// After `ticker` ran: takes over the rest its hopper has now and frees the one before.
    #[inline]
    fn keep_rest(&mut self, ticker: &mut Ticker) {
        let rests = &mut self.block_entities.rests;
        let now = rests.now.take();
        if now != ticker.rest
            && let Some(before) = std::mem::replace(&mut ticker.rest, now)
        {
            rests.release(before);
        }
    }
}

#[cfg(test)]
mod tests;
