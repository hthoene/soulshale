//! The calls of handlers that run beside the ticks (chat, [`subscribe_flag::BESIDE_TICKS`]).
//!
//! No world and no lock of the server is held around them, so a handler may take as long as it
//! wants. The one that waits for them is a plugin's `disable`: it runs once its handlers returned,
//! or after [`WAIT`]. Meanwhile the worlds the server's thread has are lent to the handlers. A
//! handler that waits for that thread itself (for a task of its plugin) ends the wait only by that
//! limit; then `disable` runs beside it, as it does beside any other thread of the plugin.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use soulshale_abi::events::subscribe_flag;
use soulshale_handover::{PollingWait, Wait};
use soulshale_platform::time::{Duration, now};

use crate::{GlobalWorlds, Inner, Plugin};

/// How long a `disable` waits for the plugin's handlers.
pub const WAIT: Duration = Duration::from_secs(5);

/// A handler of the plugin runs beside the ticks, until this drops.
pub(crate) struct Call<'p>(&'p Plugin);

impl Call<'_> {
    /// `None` once the plugin is being disabled. The count goes first: a `disable` that does not
    /// see the call began before it, so the call sees that.
    pub(crate) fn begin(plugin: &Plugin) -> Option<Call<'_>> {
        plugin.beside.fetch_add(1, Ordering::SeqCst);
        let call = Call(plugin);
        (!plugin.disabling.load(Ordering::SeqCst)).then_some(call)
    }
}

impl Drop for Call<'_> {
    fn drop(&mut self) {
        self.0.beside.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A plugin whose `disable` waits until this drops, taken in one of its handlers beside the ticks.
pub(crate) struct Keeps(Arc<Plugin>);

impl Keeps {
    pub(crate) fn of(plugin: &Plugin) -> Option<Keeps> {
        let (_, plugin) = Inner::resolve_stopped(plugin.abi_id)?;
        // Its handler runs, so a `disable` that began already still waits.
        plugin.beside.fetch_add(1, Ordering::SeqCst);
        Some(Keeps(plugin))
    }
}

impl Clone for Keeps {
    fn clone(&self) -> Keeps {
        self.0.beside.fetch_add(1, Ordering::SeqCst);
        Keeps(Arc::clone(&self.0))
    }
}

impl Drop for Keeps {
    fn drop(&mut self) {
        self.0.beside.fetch_sub(1, Ordering::SeqCst);
    }
}

impl std::fmt::Debug for Keeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Keeps").field(&self.0.id()).finish()
    }
}

/// Waits until `over`, at most for `limit`, and lends the worlds this thread holds meanwhile
/// ([`GlobalWorlds::hold`] around it). Whether it was over in time.
pub fn wait_until(limit: Duration, over: impl Fn() -> bool) -> bool {
    let end = now() + limit;
    let mut wait = PollingWait::new(Wait::Barrier);
    loop {
        if over() {
            return true;
        }
        if now() >= end {
            return false;
        }
        wait.serve();
        soulshale_platform::thread::sleep(Duration::from_millis(1));
    }
}

impl Plugin {
    /// Whether a handler subscribed with `flags` may run beside the ticks: only without the lock of
    /// a serialized plugin, which a world's thread would wait for.
    pub(crate) fn runs_beside(&self, flags: u32) -> bool {
        self.serialized.is_none() || flags & subscribe_flag::CONCURRENT != 0
    }

    /// Before the plugin's `disable`, once no new handler begins: waits for those that run.
    pub(crate) fn end_beside(&self, worlds: &mut dyn GlobalWorlds) {
        let over = || self.beside.load(Ordering::SeqCst) == 0;
        if over() {
            return;
        }
        let mut ended = false;
        worlds.hold(&mut || ended = wait_until(WAIT, over));
        if !ended {
            log::warn!(
                "A chat handler of plugin {} still runs after {} s; the plugin is disabled \
                 without waiting for it",
                self.id(),
                WAIT.as_secs()
            );
        }
    }
}
