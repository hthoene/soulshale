//! Lane rounds of the scheduled ticks: a lane ticks with the containers of its own chunks
//! ([`LevelTicks::lend`]), and every change of the next-tick map waits for the end of the round
//! ([`LevelTicks::end_round`]). That map is a Java hash map whose iteration order decides the
//! order of tying containers, so its changes are applied in walk order, as the serial walk
//! makes them.

use soulshale_base::ChunkPos;
use soulshale_base::order::{Runs, merge_runs};

use super::LevelTicks;

/// The changes of the next-tick map during a lane round, in their order: a put of a trigger
/// time or a removal, by packed chunk position.
#[derive(Debug, Default)]
pub struct NextTickOps {
    ops: Vec<(i64, Option<i64>)>,
    runs: Runs,
}

impl LevelTicks {
    /// `nextTickForContainer.put`, or noted while a lane round runs.
    pub(super) fn put_next(&mut self, chunk: i64, trigger: i64) {
        match &mut self.round {
            Some(round) => round.ops.push((chunk, Some(trigger))),
            None => self.next_tick.put(chunk, trigger),
        }
    }

    /// `nextTickForContainer.remove`, or noted while a lane round runs.
    pub(super) fn remove_next(&mut self, chunk: i64) {
        match &mut self.round {
            Some(round) => round.ops.push((chunk, None)),
            None => self.next_tick.remove(chunk),
        }
    }

    /// Starts a lane round: changes of the next-tick map wait for [`Self::end_round`].
    pub fn begin_round(&mut self) {
        debug_assert!(self.round.is_none(), "a round is running");
        debug_assert!(
            self.to_run.is_empty(),
            "lane rounds run after the scheduled ticks"
        );
        self.round = Some(NextTickOps::default());
    }

    /// The containers of `chunks` for a lane of the round; they are the lane's until
    /// [`Self::end_round`].
    #[must_use]
    pub fn lend(&mut self, chunks: impl IntoIterator<Item = ChunkPos>) -> LevelTicks {
        let mut lane = LevelTicks {
            round: Some(NextTickOps::default()),
            ..LevelTicks::default()
        };
        for chunk in chunks {
            if let Some(container) = self.containers.remove(&chunk) {
                lane.containers.insert(chunk, container);
            }
        }
        lane
    }

    /// The unit at `position` of the round ended.
    pub fn mark_unit(&mut self, position: u64) {
        if let Some(round) = &mut self.round {
            round.runs.mark(position, round.ops.len());
        }
    }

    /// Ends the round: the lanes' containers come back, then every change of the next-tick
    /// map, this world's and the lanes', is applied in walk order.
    pub fn end_round(&mut self, lanes: Vec<LevelTicks>) {
        let own = self.round.take().unwrap_or_default();
        let mut rounds = vec![own];
        for lane in lanes {
            let LevelTicks {
                containers,
                next_tick,
                to_run,
                to_run_set,
                round,
            } = lane;
            debug_assert!(
                next_tick.is_empty() && to_run.is_empty() && to_run_set.is_empty(),
                "a lane changes next ticks through its round only"
            );
            self.containers.extend(containers);
            rounds.extend(round);
        }
        let mut ops = Vec::new();
        merge_runs(
            &mut ops,
            rounds
                .iter_mut()
                .map(|r| (std::mem::take(&mut r.ops), &r.runs))
                .collect(),
        );
        for (chunk, trigger) in ops {
            match trigger {
                Some(trigger) => self.next_tick.put(chunk, trigger),
                None => self.next_tick.remove(chunk),
            }
        }
    }
}
