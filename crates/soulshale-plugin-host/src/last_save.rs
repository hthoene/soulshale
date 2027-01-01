//! `lifecycle.after_last_save`: what plugins do once the last save of a stop is over, such as
//! releasing the players for another server.
//!
//! The plugins are disabled then and the server is about to end, so nothing they do here may hold
//! it up or reach it: each plugin has a thread of its own, all of them share one time limit, and
//! the host answers their calls with `DISABLED` ([`refused_here`]), but for the log and the
//! reads of [`ANSWERED`].

use std::cell::Cell;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, PoisonError};

use soulshale_abi::lifecycle::{LastSave, LastSaveFn, LastSaveSpec};
use soulshale_abi::{self as abi, Str, status};
use soulshale_platform::time::{Duration, now};

use crate::api::{Error, Result};
use crate::user::UserData;
use crate::{Inner, Plugin, PluginHost};

/// How many calls one plugin may ask for.
const MAX_CALLS: usize = 16;

/// The functions by interface table that answer a plugin after the last save: reads of what it
/// left on disk, which need no world, tick or queue. `log` answers, too (`api::log_call`).
const ANSWERED: &[(&str, &[&str])] = &[("Players", &["saved_data", "saved_record"])];

/// Whether `function` of the interface table `table` answers after the last save.
pub(crate) const fn answers(table: &str, function: &str) -> bool {
    crate::api::effects::listed(ANSWERED, table, function)
}

thread_local! {
    static AFTER_LAST_SAVE: Cell<bool> = const { Cell::new(false) };
}

/// Whether this thread runs a plugin's call after the last save, which gets no answer from the
/// host but the log and [`ANSWERED`].
pub(crate) fn refused_here() -> bool {
    AFTER_LAST_SAVE.get()
}

struct Call {
    plugin: Arc<Plugin>,
    done: LastSaveFn,
    user: UserData,
}

/// The calls plugins asked for, in that order.
#[derive(Default)]
pub(crate) struct Calls {
    asked: Vec<Call>,
    /// The last save is over: nothing would run any more.
    over: bool,
}

impl Inner {
    /// Keeps the call of `spec` for the end of the last save.
    pub(crate) fn after_last_save(&self, plugin: &Arc<Plugin>, spec: &LastSaveSpec) -> Result<()> {
        if (spec.size as usize) < size_of::<LastSaveSpec>() {
            return Err(Error::invalid("the record of the call is too small"));
        }
        let mut calls = self
            .last_save
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if calls.over {
            return Err(Error::new(status::WRONG_PHASE, "the last save is over"));
        }
        let own = calls
            .asked
            .iter()
            .filter(|c| c.plugin.local == plugin.local);
        if own.count() >= MAX_CALLS {
            return Err(Error::new(
                status::LIMIT,
                format!("a plugin has at most {MAX_CALLS} calls after the last save"),
            ));
        }
        calls.asked.push(Call {
            plugin: Arc::clone(plugin),
            done: spec.done,
            user: UserData::new(plugin, spec.user, spec.drop, "dropping a last save's data"),
        });
        Ok(())
    }

    /// Forgets the calls of a plugin that stops while the server runs.
    pub(crate) fn drop_last_save(&self, local: u32) {
        let mut calls = self
            .last_save
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (own, others) = std::mem::take(&mut calls.asked)
            .into_iter()
            .partition(|c| c.plugin.local == local);
        calls.asked = others;
        drop(calls);
        // Calls the plugin's `drop`: without the lock.
        let own: Vec<Call> = own;
        drop(own);
    }
}

impl Plugin {
    /// Whether its `disable` ran to its end as the server stopped; a child's is its host's.
    fn ended_in_order(&self) -> bool {
        let of = self.parent.as_deref().unwrap_or(self);
        of.ended.load(Ordering::Acquire)
    }
}

impl Call {
    fn run(self, saved: bool, missing: &str) {
        let save = LastSave {
            size: abi::size_of::<LastSave>(),
            saved: saved.into(),
            missing: Str::new(missing),
        };
        let result = self
            .plugin
            .call_after_end("its call after the last save", || {
                // SAFETY: the plugin's function with its data, which this call owns; the record lives
                // for the call.
                unsafe { (self.done)(self.user.ptr(), &raw const save) }
            });
        let id = self.plugin.id();
        match result {
            status::OK => {}
            status::PANICKED => {
                log::error!("Plugin {id} panicked in its call after the last save");
            }
            code => log::error!("Plugin {id} failed in its call after the last save ({code})"),
        }
    }
}

impl PluginHost {
    /// Runs what plugins asked for after the last save of a stop: after
    /// [`PluginHost::disable_all`], once players and worlds are where they survive the end of the
    /// process. `saved`: whether all of them are; `missing`: what is not, for people. Returns when
    /// all calls are done, at the latest after `limit`: the plugins that are not are named and
    /// left behind.
    pub fn after_last_save(&self, saved: bool, missing: &str, limit: Duration) {
        let calls = {
            let mut calls = (self.inner.last_save.lock()).unwrap_or_else(PoisonError::into_inner);
            calls.over = true;
            std::mem::take(&mut calls.asked)
        };
        // Those of a plugin run one after another, in the order it asked.
        let mut plugins: Vec<(Arc<Plugin>, Vec<Call>)> = Vec::new();
        for call in calls {
            if !call.plugin.ended_in_order() {
                // Its `drop` may wait for the call that hangs, and the process ends.
                std::mem::forget(call);
                continue;
            }
            match (plugins.iter_mut()).find(|(p, _)| p.local == call.plugin.local) {
                Some((_, calls)) => calls.push(call),
                None => plugins.push((Arc::clone(&call.plugin), vec![call])),
            }
        }
        let until = now() + limit;
        let (tell, told) = mpsc::channel();
        let mut running = Vec::new();
        for (plugin, calls) in plugins {
            let (tell, local, missing) = (tell.clone(), plugin.local, missing.to_owned());
            let run = move || {
                AFTER_LAST_SAVE.set(true);
                for call in calls {
                    call.run(saved, &missing);
                }
                let _ = tell.send(local);
            };
            let name = format!("Last save {}", plugin.id());
            match soulshale_platform::thread::named(name).spawn(run) {
                Ok(_) => running.push(plugin),
                Err(e) => log::error!(
                    "Cannot run what plugin {} does after the last save: {e}",
                    plugin.id()
                ),
            }
        }
        drop(tell);
        while !running.is_empty() {
            match told.recv_timeout(until.saturating_duration_since(now())) {
                Ok(local) => running.retain(|p| p.local != local),
                // A thread that ended without a word.
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {
                    let ids: Vec<&str> = running.iter().map(|p| p.id()).collect();
                    log::error!(
                        "Not done after the last save within {} s, the server ends without waiting \
                         for them: plugin {}",
                        limit.as_secs(),
                        ids.join(", ")
                    );
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "last_save_tests.rs"]
mod tests;
