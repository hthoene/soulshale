//! How long the joins of one tick may take while plugins listen to them: many players who come at
//! once share their handlers' work among the ticks instead of holding one of them.

use soulshale_platform::time::{Instant, now};
use std::time::Duration;

/// Half a tick. Every step of a join (its login, its arrival, its place in the world) has that
/// much of each tick to itself, so none of them starves another.
const PER_TICK: Duration = Duration::from_millis(25);

/// A join that waited this long is let in sooner: a client gives up after 30 seconds, and nobody
/// should wait much longer than without the limit.
const PATIENCE: Duration = Duration::from_secs(5);

/// The time a step whose plugin events run in it has in one tick.
#[derive(Debug)]
pub(crate) struct JoinTime {
    left: Duration,
    /// Whether anyone had a turn: the first one always gets it.
    used: bool,
}

impl Default for JoinTime {
    fn default() -> Self {
        JoinTime {
            left: PER_TICK,
            used: false,
        }
    }
}

impl JoinTime {
    /// Whether one more join has a turn in this tick.
    pub(crate) fn has_turn(&self) -> bool {
        !self.used || !self.left.is_zero()
    }

    /// A turn that began at `began` is over.
    pub(crate) fn took_since(&mut self, began: Instant) {
        self.took(now().saturating_duration_since(began));
    }

    fn took(&mut self, time: Duration) {
        self.used = true;
        self.left = self.left.saturating_sub(time);
    }
}

/// What the joins had of the running tick on the server's thread.
#[derive(Debug, Default)]
pub(crate) struct TickJoins {
    /// Players taken into the game (`security.max-joins-per-tick`).
    pub(crate) taken: u32,
    pub(crate) logins: JoinTime,
    pub(crate) arrivals: JoinTime,
}

/// How many players a world places in one tick. Their join events run after all of them are
/// placed, so the number follows from what the last ones took: one at first, then at most twice as
/// many as before.
#[derive(Debug)]
pub(crate) struct JoinPace {
    next: usize,
}

impl Default for JoinPace {
    fn default() -> Self {
        JoinPace { next: 1 }
    }
}

impl JoinPace {
    /// The players to place in this tick when the first one has waited for `waited`: as many more
    /// with every second beyond [`PATIENCE`].
    pub(crate) fn turns(&self, waited: Duration) -> usize {
        let more = waited.saturating_sub(PATIENCE).as_secs();
        let more = usize::try_from(more).unwrap_or(usize::MAX);
        self.next.saturating_mul(more.saturating_add(1))
    }

    /// The join events of the `count` players of a tick took `time` together.
    pub(crate) fn took(&mut self, count: usize, time: Duration) {
        let fit = u128::try_from(count).unwrap_or(u128::MAX) * PER_TICK.as_nanos()
            / time.as_nanos().max(1);
        let fit = usize::try_from(fit).unwrap_or(usize::MAX);
        // Fewer players than allowed tell nothing about more of them.
        let most = self.next.max(count.saturating_mul(2));
        self.next = fit.clamp(1, most);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn one_join_always_has_a_turn_and_more_while_time_is_left() {
        let mut time = JoinTime::default();
        assert!(time.has_turn());
        time.took(10 * MS);
        assert!(time.has_turn());
        time.took(300 * MS);
        assert!(!time.has_turn());
    }

    #[test]
    fn the_pace_follows_the_time_of_the_last_joins() {
        let mut pace = JoinPace::default();
        assert_eq!(pace.turns(Duration::ZERO), 1);
        pace.took(1, 300 * MS);
        assert_eq!(pace.turns(Duration::ZERO), 1);
        assert_eq!(pace.turns(PATIENCE + 2_500 * MS), 3);
        pace.took(1, 2 * MS);
        pace.took(2, 4 * MS);
        assert_eq!(pace.turns(Duration::ZERO), 4);
        pace.took(4, 8 * MS);
        pace.took(8, 50 * MS);
        assert_eq!(pace.turns(Duration::ZERO), 4);
        // A single fast one keeps it.
        pace.took(1, MS);
        assert_eq!(pace.turns(Duration::ZERO), 4);
    }
}
