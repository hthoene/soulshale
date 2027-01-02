//! How long a thread waits for chunk jobs of which none ends: a plugin's generator may never
//! return.

use soulshale_platform::time::Duration;

/// How long a synchronous load ([`super::Chunks::run_blocking`]) waits without any progress (no
/// job finished, none dispatched, none run by the waiting thread) before it fails with an error:
/// well below the watchdog's limit, so a lost job shows as a failed load instead of a hang.
const LOAD: Duration = Duration::from_secs(20);

/// How long a save that blocks its caller waits for generation steps of which none ends, what needs a
/// chunk while the server runs ([`super::held`]), and a synchronous load once the server stops ([`super::Executor::stopping`]). A service manager may
/// kill a stopping server ten seconds after it asked.
pub(super) const STEPS: Duration = Duration::from_secs(5);

/// The limits of one world.
#[derive(Debug)]
pub(super) struct Limits {
    pub(super) load: Duration,
    pub(super) steps: Duration,
    /// A load of the stopping server gave up: what it waited for most likely never ends, so the
    /// waits after it, the last save's too, do not take the whole time again.
    pub(super) spent: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            load: LOAD,
            steps: STEPS,
            spent: false,
        }
    }
}

impl Limits {
    /// How long a synchronous load waits now.
    pub(super) fn of_load(&self, stopping: bool) -> Duration {
        match (stopping, self.spent) {
            (false, _) => self.load,
            (true, false) => self.steps.min(self.load),
            (true, true) => self.steps / 5,
        }
    }

    /// How long a save waits for steps.
    pub(super) fn of_save(&self) -> Duration {
        if self.spent {
            Duration::ZERO
        } else {
            self.steps
        }
    }
}
