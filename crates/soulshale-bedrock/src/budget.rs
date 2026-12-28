//! A fixed amount of work or bytes one peer can cause.

use soulshale_platform::time::{Duration, Instant};

/// An amount at once and per second.
#[derive(Debug)]
pub(crate) struct Budget {
    left: usize,
    burst: usize,
    per_second: usize,
    refilled: Instant,
}

impl Budget {
    /// A full budget of `burst` that gets `per_second` back.
    pub(crate) fn new((burst, per_second): (usize, usize), now: Instant) -> Self {
        Self {
            left: burst,
            burst,
            per_second,
            refilled: now,
        }
    }

    /// Changes the limits and fills the budget.
    pub(crate) fn set(&mut self, (burst, per_second): (usize, usize)) {
        (self.burst, self.per_second) = (burst, per_second);
        self.left = burst;
    }

    /// Gives `n` back.
    pub(crate) fn add(&mut self, n: usize) {
        self.left = self.left.saturating_add(n).min(self.burst);
    }

    /// Adds what the time since the last call allows.
    pub(crate) fn refill(&mut self, now: Instant) {
        let waited = now
            .saturating_duration_since(self.refilled)
            .min(Duration::from_secs(60));
        let millis = usize::try_from(waited.as_millis()).unwrap_or(0);
        if millis > 0 {
            // The rest below a millisecond counts the next time.
            self.refilled = now
                .checked_sub(Duration::from_nanos(u64::from(
                    waited.subsec_nanos() % 1_000_000,
                )))
                .unwrap_or(now);
            self.add(self.per_second.saturating_mul(millis) / 1000);
        }
    }

    /// Takes `n` if the budget has them.
    pub(crate) fn take(&mut self, n: usize) -> bool {
        match self.left.checked_sub(n) {
            Some(left) => {
                self.left = left;
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_steps_give_back_as_much_as_long_ones() {
        let start = soulshale_platform::time::now();
        let mut budget = Budget::new((10_000, 1000), start);
        assert!(budget.take(10_000));
        for step in 1..=1000 {
            budget.refill(start + Duration::from_micros(1500) * step);
        }
        assert!(budget.take(1500));
        assert!(!budget.take(1));
    }
}
