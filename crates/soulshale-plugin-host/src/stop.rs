//! The plugins' last `disable`, as the server stops, and what holds it up.
//!
//! A plugin's `disable` may never return, and the worlds are saved after it: plugins still change
//! them there. So a thread watches the calls ([`Watch`]). It names the plugin early, has the
//! server save again and again while they go on, and once one plugin made no progress for long the
//! server ends without it. Until then nothing is cut off: a plugin may write its data for as long
//! as it needs within that limit, and the plugins of a hosting plugin have it each.
//!
//! While the server runs, a `disable` that does not return is only named
//! ([`Plugin::tell_while_disabled`]). It runs on the server's thread with every world open to it,
//! and a thread cannot be taken out of a plugin's code: nothing can tick beside it.

use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use soulshale_abi::Status;
use soulshale_handover::{PollingWait, Wait};
use soulshale_platform::time::{Duration, Instant, now};

use crate::serial_lock::SerialLock;
use crate::{GlobalWorlds, Inner, Plugin, PluginHost, api, crash, hang_report};

/// How long a stop waits for a serialized plugin whose running call keeps its lock.
const LOCK_WAIT: Duration = Duration::from_secs(10);

/// The same once one plugin did not come free: the worlds still wait to be saved.
const LOCK_WAIT_NEXT: Duration = Duration::from_secs(1);

/// How long a `disable` in the running server takes before the console names the plugin.
const TELL: Duration = if cfg!(test) {
    Duration::from_millis(100)
} else {
    Duration::from_secs(10)
};

/// What the server has to do while a plugin's `disable` holds up its stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldUp {
    /// Save everything as it is now. The plugin goes on, and may still change the worlds.
    Save,
    /// Save everything and end the process: the plugin is not waited for any more, and
    /// [`PluginHost::disable_all_watched`] does not return.
    End,
}

/// When a stop does something about a plugin that is still being disabled.
#[derive(Clone, Copy, Debug)]
pub struct StopLimits {
    /// The console names the plugin.
    pub tell: Duration,
    /// Everything is saved ([`HeldUp::Save`]), each time this long into the stop.
    pub save: Duration,
    /// The server ends without the plugin ([`HeldUp::End`]).
    pub end: Duration,
}

impl Default for StopLimits {
    fn default() -> Self {
        StopLimits {
            tell: Duration::from_secs(10),
            save: Duration::from_secs(30),
            end: Duration::from_mins(2),
        }
    }
}

/// A `disable` that runs.
struct Running {
    plugin: Arc<Plugin>,
    since: Instant,
    /// Tells the calls apart.
    call: u64,
    /// The server ends without it: its thread must not go on.
    left: bool,
}

#[derive(Default)]
struct State {
    running: Option<Running>,
    calls: u64,
    finished: bool,
}

/// The `disable` that runs now, shared by the thread that calls the plugins and the one that
/// watches it.
#[derive(Default)]
struct Watch {
    state: Mutex<State>,
    changed: Condvar,
}

impl Watch {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs the `disable` of `plugin`. Does not return once the server ends without the plugin:
    /// the worlds stay open for the thread that saves them.
    fn run(&self, plugin: &Arc<Plugin>, disable: &dyn Fn() -> Status) -> Status {
        {
            let mut state = self.lock();
            state.calls += 1;
            state.running = Some(Running {
                plugin: Arc::clone(plugin),
                since: now(),
                call: state.calls,
                left: false,
            });
        }
        self.changed.notify_all();
        let result = disable();
        let mut state = self.lock();
        while state.running.as_ref().is_some_and(|running| running.left) {
            state = (self.changed.wait(state)).unwrap_or_else(PoisonError::into_inner);
        }
        state.running = None;
        result
    }

    /// Watches the calls until the last one is over.
    fn watch(&self, inner: &Inner, limits: StopLimits, held_up: &mut dyn FnMut(HeldUp)) {
        let mut next_save = now() + limits.save;
        // The call, how many plugins its plugin still hosts, since when, and whether it was told.
        let mut last = (0, 0, now(), false);
        let mut state = self.lock();
        while !state.finished {
            let wait = match state.running.as_ref() {
                None => limits.save,
                Some(running) => {
                    let (name, hosted) =
                        inner.being_disabled(running.plugin.local, running.plugin.id());
                    if (running.call, hosted) != (last.0, last.1) {
                        let same = running.call == last.0;
                        let since = if same { now() } else { running.since };
                        last = (running.call, hosted, since, false);
                    }
                    let lasts = now().saturating_duration_since(last.2);
                    if lasts >= limits.end {
                        if let Some(running) = &mut state.running {
                            running.left = true;
                        }
                        drop(state);
                        inner.leave_behind(&name, lasts);
                        return held_up(HeldUp::End);
                    }
                    if lasts >= limits.tell && !last.3 {
                        last.3 = true;
                        log::warn!(
                            "{name} is still being disabled after {} s. The server waits up to \
                             {} s for it before it stops",
                            lasts.as_secs(),
                            limits.end.as_secs()
                        );
                    }
                    if now() >= next_save {
                        drop(state);
                        log::info!(
                            "Saving players and worlds while {name} is still being disabled"
                        );
                        held_up(HeldUp::Save);
                        next_save = now() + limits.save;
                        state = self.lock();
                        continue;
                    }
                    // The hosted plugins are looked at anew.
                    limits.tell.min(Duration::from_secs(1))
                }
            };
            state = (self.changed.wait_timeout(state, wait))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

impl Plugin {
    /// Names the plugin, or the one it hosts that is being disabled, in the console once that
    /// takes long, on a thread that ends when the value drops.
    pub(crate) fn tell_while_disabled(&self) -> Option<Sender<()>> {
        let (inner, _) = Inner::resolve_stopped(self.abi_id)?;
        let (local, id) = (self.local, self.id().to_owned());
        let (runs, ended) = mpsc::channel::<()>();
        let watch = move || {
            // How many plugins it still hosts, since when, and whether that was told.
            let mut last = (inner.being_disabled(local, &id).1, now(), false);
            let step = TELL.min(Duration::from_secs(1));
            while ended.recv_timeout(step) == Err(RecvTimeoutError::Timeout) {
                let (name, hosted) = inner.being_disabled(local, &id);
                if hosted != last.0 {
                    last = (hosted, now(), false);
                }
                let lasts = now().saturating_duration_since(last.1);
                if lasts >= TELL && !last.2 {
                    last.2 = true;
                    log::warn!(
                        "{name} is still being disabled after {} s. The server stands still \
                         until that ends",
                        lasts.as_secs()
                    );
                }
            }
        };
        match soulshale_platform::thread::named("Disable watch".to_owned()).spawn(watch) {
            Ok(_) => Some(runs),
            Err(e) => {
                log::warn!("Cannot watch the plugin's `disable`: {e}");
                None
            }
        }
    }

    /// Its `disable` as the server stops: left out when another call of a serialized plugin, a
    /// background task that never returns for example, keeps its lock for `wait`. Whether it was
    /// not left out.
    fn call_last_disable(
        self: &Arc<Self>,
        worlds: &mut dyn GlobalWorlds,
        wait: Duration,
        watch: &Watch,
    ) -> bool {
        self.give_up_after(wait);
        self.call_disable_in(worlds, |disable| watch.run(self, disable));
        let given_up = self.serialized.as_ref().is_some_and(SerialLock::given_up);
        if given_up {
            log::warn!(
                "Plugin {} is still in a call that does not return ({}) after {} s: the server \
                 stops without its `disable`",
                self.id(),
                crash::threads_in(self.tag).join(", "),
                wait.as_secs()
            );
        }
        !given_up
    }

    /// From `wait` on, no call waits for the lock of a serialized plugin any more.
    fn give_up_after(&self, wait: Duration) {
        if let Some(serial) = &self.serialized {
            serial.give_up_at(now() + wait);
        }
    }
}

impl Inner {
    /// Who holds up the stop while the plugin `id` is being disabled, and how many of the plugins it
    /// hosts still run. A hosting plugin disables them in reverse order and reports the rest
    /// after each (`set_hosted_plugins`), so the last one that runs is the one it is at.
    pub(crate) fn being_disabled(&self, local: u32, id: &str) -> (String, usize) {
        let hosted = self.hosted.read().unwrap_or_else(PoisonError::into_inner);
        let mut running = hosted
            .iter()
            .filter(|(host, _)| *host == local)
            .flat_map(|(_, plugins)| plugins)
            .filter(|hosted| hosted.enabled);
        match running.next_back() {
            Some(at) => (
                format!("Plugin {} (run by {id})", at.name),
                running.count() + 1,
            ),
            None => (format!("Plugin {id}"), 0),
        }
    }

    /// The server ends without the plugin `name`: no plugin is called any more, so the save that
    /// follows waits for none.
    fn leave_behind(&self, name: &str, lasts: Duration) {
        let mut rest = Vec::new();
        for plugin in &*self.plugins.read().unwrap_or_else(PoisonError::into_inner) {
            if plugin.enabled.swap(false, Ordering::AcqRel) && plugin.parent.is_none() {
                rest.push(plugin.id().to_owned());
                let hosted = self.hosted.read().unwrap_or_else(PoisonError::into_inner);
                let hosted = hosted.iter().filter(|(host, _)| *host == plugin.local);
                let running = hosted
                    .flat_map(|(_, plugins)| plugins)
                    .filter(|h| h.enabled);
                rest.extend(running.map(|h| h.name.clone()));
            }
        }
        log::error!(
            "{name} was not disabled within {} s: the server saves and stops without it. These \
             plugins were not disabled: {}",
            lasts.as_secs(),
            rest.join(", ")
        );
        for line in hang_report::collect(hang_report::TIMEOUT) {
            log::error!("{line}");
        }
    }
}

impl PluginHost {
    /// Disables every plugin in reverse load order (shutdown) and drops their tasks. As in
    /// `enable`, a plugin that asks for an exclusive lifecycle gets every world: Bukkit plugins
    /// read chunks and blocks in their `onDisable` from the main thread. Waits for a `disable`
    /// that never returns, too ([`PluginHost::disable_all_watched`]).
    pub fn disable_all(&self, worlds: &mut dyn GlobalWorlds) {
        self.disable_each(worlds, &Watch::default());
    }

    /// [`PluginHost::disable_all`] that calls `held_up` on a thread of its own while a plugin's
    /// `disable` takes long. That thread reaches the worlds lent here as any other does.
    pub fn disable_all_watched(
        &self,
        worlds: &mut dyn GlobalWorlds,
        limits: StopLimits,
        mut held_up: impl FnMut(HeldUp) + Send + 'static,
    ) {
        let watch = Arc::new(Watch::default());
        let thread = {
            let (watch, inner) = (Arc::clone(&watch), Arc::clone(&self.inner));
            soulshale_platform::thread::named("Stop watch".to_owned())
                .spawn(move || watch.watch(&inner, limits, &mut held_up))
        };
        self.disable_each(worlds, &watch);
        watch.lock().finished = true;
        watch.changed.notify_all();
        let thread = match thread {
            Ok(thread) => thread,
            Err(e) => return log::warn!("Cannot watch the plugins' `disable`: {e}"),
        };
        // A save it still runs needs the worlds this thread has.
        worlds.hold(&mut || {
            let mut wait = PollingWait::new(Wait::Barrier);
            while !thread.is_finished() {
                wait.serve();
                soulshale_platform::thread::sleep(Duration::from_millis(1));
            }
        });
    }

    fn disable_each(&self, worlds: &mut dyn GlobalWorlds, watch: &Watch) {
        self.stopping();
        self.inner.tasks.stopping();
        let plugins = self
            .inner
            .plugins
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let enabled = |p: &Plugin| p.enabled.load(Ordering::Acquire) && p.parent.is_none();
        if plugins
            .iter()
            .any(|p| enabled(p) && p.info.exclusive_lifecycle())
        {
            worlds.lend();
        }
        let mut wait = LOCK_WAIT;
        for plugin in plugins.iter().rev() {
            if !enabled(plugin) {
                continue;
            }
            self.inner.plugin_state(plugin, false, worlds);
            log::info!("Disabling plugin {}", plugin.id());
            self.inner.begin_disable(plugin);
            if !plugin.call_last_disable(worlds, wait, watch) {
                // The worlds are not saved yet: the next one that hangs costs less time.
                wait = LOCK_WAIT_NEXT;
            }
            plugin.enabled.store(false, Ordering::Release);
            hang_report::remove_plugin(plugin.abi_id);
            api::chunks::drop_captures(plugin.abi_id);
            self.inner.areas.drop_plugin(plugin.abi_id);
        }
        // What is dropped now is called without waiting for ever, too.
        for plugin in &plugins {
            plugin.give_up_after(wait);
        }
        self.inner.tasks.report_slow(true);
        self.inner.clear_later_calls();
        self.inner.tasks.clear(&self.inner);
        self.inner.join_gates.clear();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, reason = "a test: a failed step fails it")]

    use std::path::PathBuf;

    use soulshale_abi::{self as abi, status};

    use super::*;
    use crate::NoWorlds;
    use crate::entry::Entry;
    use crate::interop::tests::{running, serialized};

    /// The warnings of this process.
    struct Console(Mutex<Vec<String>>);

    static CONSOLE: Console = Console(Mutex::new(Vec::new()));

    impl Console {
        fn says(&self, text: &str) -> bool {
            let lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            lines.iter().any(|line| line.contains(text))
        }
    }

    impl log::Log for Console {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }

        fn log(&self, record: &log::Record<'_>) {
            let mut lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            lines.push(record.args().to_string());
        }

        fn flush(&self) {}
    }

    const NAMED: &str = "Plugin guard is still being disabled";

    /// A `disable` that ends only once the console named the plugin.
    extern "C" fn hangs(_: abi::Ctx) -> Status {
        let since = now();
        while !CONSOLE.says(NAMED) {
            if since.elapsed() > Duration::from_secs(20) {
                return status::ERROR;
            }
            soulshale_platform::thread::sleep(Duration::from_millis(5));
        }
        status::OK
    }

    extern "C" fn quick(_: abi::Ctx) -> Status {
        status::OK
    }

    /// While the server runs, the console names a plugin whose `disable` it waits for.
    #[test]
    fn the_console_names_a_plugin_that_keeps_the_running_server_waiting() {
        log::set_logger(&CONSOLE).expect("no other logger");
        log::set_max_level(log::LevelFilter::Warn);
        let host = running();
        let listed = serialized(&host, "guard");
        let package = crate::loader::Package {
            path: PathBuf::new(),
            manifest: listed.manifest.clone(),
            library: PathBuf::new(),
            sha256: String::new(),
        };
        let mut slow = Entry::with_lifecycle(quick);
        slow.disable = hangs;
        assert_eq!(host.replace(&listed, &package, slow, &mut NoWorlds), Ok(()));
        assert!(!CONSOLE.says(NAMED), "a quick `disable` is not told");
        assert_eq!(host.restart("guard", &mut NoWorlds), Ok(()));
        assert!(CONSOLE.says(NAMED));
    }
}
