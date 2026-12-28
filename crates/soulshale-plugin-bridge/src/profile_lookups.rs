//! The profile lookups of all plugins that ask Mojang's services beside the ticks
//! (`players.begin_lookup_profile`).
//!
//! A request can hang for seconds, so it runs on none of the threads others need: the compute
//! pool ticks the worlds, and the blocking threads of the network runtime are as many as logins
//! may wait for the session server. Lookups that wait share up to [`THREADS`] threads, which end
//! when nothing waits any more.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use soulshale_abi::status;
use soulshale_net::profiles::ProfileLookup;
use soulshale_plugin_host::api::{Error, Result};

/// Requests at once.
const THREADS: usize = 4;
/// The most lookups of one plugin that have not ended.
pub(super) const PER_PLUGIN: usize = 32;

type Job = Box<dyn FnOnce() + Send>;

/// Cached, rate-limited profile lookups with the threads of those nobody waits for.
#[derive(Debug, Default)]
pub struct ProfileLookups {
    /// The answers of the services.
    pub lookup: ProfileLookup,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    waiting: VecDeque<Job>,
    threads: usize,
    /// The count of each plugin's lookups that have not ended, by its number: one share each.
    open: HashMap<u32, Arc<()>>,
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("State")
            .field("waiting", &self.waiting.len())
            .field("threads", &self.threads)
            .finish_non_exhaustive()
    }
}

/// A lookup that has not ended; its drop makes room for another one of the plugin.
#[derive(Debug)]
pub(super) struct Place {
    _share: Arc<()>,
}

impl ProfileLookups {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Room for a lookup of the plugin with this number.
    ///
    /// # Errors
    /// `LIMIT` while [`PER_PLUGIN`] have not ended.
    pub(super) fn place(&self, plugin: u32) -> Result<Place> {
        let mut state = self.state();
        let shares = state.open.entry(plugin).or_default();
        if Arc::strong_count(shares) > PER_PLUGIN {
            return Err(Error::new(
                status::LIMIT,
                format!("{PER_PLUGIN} profile lookups of the plugin have not ended yet"),
            ));
        }
        Ok(Place {
            _share: Arc::clone(shares),
        })
    }

    /// The plugin's next build, which can have the same number, begins with room of its own.
    pub(super) fn plugin_disabled(&self, plugin: u32) {
        self.state().open.remove(&plugin);
    }

    /// Runs `job`, which may wait for the services, in its turn on one of the threads.
    ///
    /// # Errors
    /// When the system starts no thread and none runs.
    pub(super) fn run(self: &Arc<Self>, job: Job) -> Result<()> {
        let mut state = self.state();
        if state.threads < THREADS {
            let lookups = Arc::clone(self);
            let thread = soulshale_platform::thread::named("Profile lookup".to_owned())
                .spawn(move || lookups.work());
            match thread {
                Ok(_) => state.threads = state.threads.saturating_add(1),
                Err(e) if state.threads == 0 => {
                    let why = format!("no thread for the lookup: {e}");
                    return Err(Error::new(status::ERROR, why));
                }
                Err(_) => {}
            }
        }
        state.waiting.push_back(job);
        Ok(())
    }

    fn work(&self) {
        loop {
            let job = {
                let mut state = self.state();
                let Some(job) = state.waiting.pop_front() else {
                    state.threads = state.threads.saturating_sub(1);
                    return;
                };
                job
            };
            // A panic, which is in the log then, must not take the thread from the others.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
        }
    }
}
