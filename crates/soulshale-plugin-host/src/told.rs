//! Telling a plugin once how the work it asked for ended: its `done` runs as a task on the global
//! owner, and its data is freed after that, or without it when the plugin is gone by then.

use std::ffi::c_void;
use std::sync::{Arc, PoisonError};

use soulshale_abi::{self as abi, Status, status};

use crate::api::{Caller, Error, Result};
use crate::interop::{contained, global_owner, schedule};
use crate::lockcheck::CheckedMutex;
use crate::user::UserData;
use crate::{Inner, Plugin};

/// How some work ended, for the plugin that asked for it.
pub(crate) trait End: Send + 'static {
    /// The plugin's function that takes it.
    type Done: Copy + Send + 'static;

    /// Calls `done` with this end.
    ///
    /// # Safety
    /// `done` is the plugin's function for `user`, which is still valid, and `ctx` a context of a
    /// running callback.
    unsafe fn give(&self, done: Self::Done, user: *mut c_void, ctx: abi::Ctx) -> Status;
}

/// The plugin that waits for an end.
struct Asker<E: End> {
    inner: Arc<Inner>,
    plugin: Arc<Plugin>,
    done: E::Done,
    user: UserData,
}

struct EndTask<E: End> {
    asker: Asker<E>,
    end: E,
}

impl<E: End> Asker<E> {
    /// Runs the plugin's `done` as its task on the global owner.
    fn tell(self, end: E) {
        let (inner, plugin) = (Arc::clone(&self.inner), Arc::clone(&self.plugin));
        if plugin.takes_calls() {
            let task = Box::new(EndTask { asker: self, end });
            let code = (
                run_end::<E> as abi::scheduler::TaskFn,
                drop_end::<E> as abi::DropFn,
            );
            let _ = schedule(&inner, &plugin, global_owner(), code, task);
        }
    }
}

unsafe extern "C" fn run_end<E: End>(user: *mut c_void, ctx: abi::Ctx) -> Status {
    // SAFETY: the scheduler passes the box of `Asker::tell`, which it keeps until the drop.
    let task = unsafe { &*user.cast::<EndTask<E>>() };
    // SAFETY: the plugin's function with its data; the context lives for the call.
    unsafe { task.end.give(task.asker.done, task.asker.user.ptr(), ctx) }
}

unsafe extern "C" fn drop_end<E: End>(user: *mut c_void) {
    // SAFETY: the scheduler hands the box of `Asker::tell` back once.
    let task = unsafe { Box::from_raw(user.cast::<EndTask<E>>()) };
    contained(|| {
        drop(task);
        status::OK
    });
}

/// Asks for work with `ask`, whose reply tells `plugin` the end from any thread. When `ask` fails,
/// the data stays the plugin's and `done` never runs.
pub(crate) fn asked<E: End>(
    (inner, plugin): (&Arc<Inner>, &Arc<Plugin>),
    (done, user): (E::Done, UserData),
    ask: impl FnOnce(Box<dyn FnOnce(E) + Send>) -> Result<()>,
) -> Result<()> {
    let asker = Asker {
        inner: Arc::clone(inner),
        plugin: Arc::clone(plugin),
        done,
        user,
    };
    // Here until the end takes it: refused work gives the data back.
    let asker = Arc::new(CheckedMutex::new("host.told", Some(asker)));
    let of_end = Arc::clone(&asker);
    let take = |from: &CheckedMutex<Option<Asker<E>>>| {
        from.lock().unwrap_or_else(PoisonError::into_inner).take()
    };
    let reply = Box::new(move |end| {
        if let Some(asker) = take(&of_end) {
            asker.tell(end);
        }
    });
    let asked = ask(reply);
    if asked.is_err()
        && let Some(asker) = take(&asker)
    {
        asker.user.refuse();
    }
    asked
}

/// [`asked`] for the calling plugin, with the data of its record: `user`, its `drop` and what a
/// failure of that is called.
pub(crate) fn begun<E: End>(
    caller: Caller<'_>,
    done: E::Done,
    (user, drop, what): (*mut c_void, Option<abi::DropFn>, &'static str),
    begin: impl FnOnce(Box<dyn FnOnce(E) + Send>) -> Result<()>,
) -> Result<()> {
    let caller = caller.plugin().ok_or_else(Error::wrong_phase)?;
    let (inner, plugin) = Inner::resolve_stopped(caller.abi_id).ok_or_else(Error::wrong_phase)?;
    let user = UserData::new(&plugin, user, drop, what);
    asked((&inner, &plugin), (done, user), begin)
}
