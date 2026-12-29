#![allow(clippy::unwrap_used, reason = "a test: a failed step fails it")]

use std::ffi::c_void;
use std::sync::atomic::AtomicU32;

use soulshale_abi::Status;
use soulshale_abi::lifecycle::Lifecycle;
use soulshale_platform::time::Instant;

use super::*;
use crate::api::route::tests::plugin_named;
use crate::lockcheck::CheckedMutex;

/// What a call does and what became of it.
struct Work {
    does: fn(&LastSave) -> Status,
    seen: CheckedMutex<Vec<(bool, String)>>,
    drops: AtomicU32,
}

unsafe extern "C" fn done(user: *mut c_void, save: *const LastSave) -> Status {
    // SAFETY: the leaked work of `ask`, and a record valid for the call.
    let (work, save) = unsafe { (&*user.cast::<Work>(), &*save) };
    // SAFETY: valid for the call.
    let missing = unsafe { save.missing.to_str() }.unwrap().to_owned();
    work.seen.lock().unwrap().push((save.saved != 0, missing));
    (work.does)(save)
}

unsafe extern "C" fn dropped(user: *mut c_void) {
    // SAFETY: the leaked work of `ask`.
    let work = unsafe { &*user.cast::<Work>() };
    work.drops.fetch_add(1, Ordering::SeqCst);
}

fn ask(host: &PluginHost, plugin: &Arc<Plugin>, does: fn(&LastSave) -> Status) -> &'static Work {
    let work: &'static Work = Box::leak(Box::new(Work {
        does,
        seen: CheckedMutex::new("test.seen", Vec::new()),
        drops: AtomicU32::new(0),
    }));
    let spec = LastSaveSpec {
        size: abi::size_of::<LastSaveSpec>(),
        done,
        drop: Some(dropped),
        user: std::ptr::from_ref(work).cast_mut().cast(),
    };
    host.inner.after_last_save(plugin, &spec).unwrap();
    work
}

/// A plugin whose `disable` ran.
fn ended(host: &PluginHost, id: &'static str) -> Arc<Plugin> {
    let plugin = plugin_named(host, id, None);
    plugin.ended.store(true, Ordering::Release);
    plugin
}

fn seen(work: &Work) -> Vec<(bool, String)> {
    work.seen.lock().unwrap().clone()
}

fn fine(_: &LastSave) -> Status {
    status::OK
}

fn hangs(_: &LastSave) -> Status {
    loop {
        std::thread::park();
    }
}

fn panics(_: &LastSave) -> Status {
    status::PANICKED
}

/// The host answers nothing any more.
fn calls_the_host(_: &LastSave) -> Status {
    let table: &Lifecycle = &crate::api::lifecycle::TABLE;
    // SAFETY: a call of the host's own table.
    unsafe { (table.keep_awake)(0, true.into()) }
}

/// Every plugin hears how the save ended, whatever the others do: one hangs, one panics. The server
/// goes on after the limit.
#[test]
fn plugins_hear_of_the_last_save_and_none_holds_up_the_others_or_the_server() {
    let host = PluginHost::empty();
    let [slow, bad, good] = ["slow", "bad", "good"].map(|id| ended(&host, id));
    let slow = ask(&host, &slow, hangs);
    let bad = ask(&host, &bad, panics);
    let first = ask(&host, &good, fine);
    let second = ask(&host, &good, fine);
    let since = now();
    host.after_last_save(false, "a world", Duration::from_millis(500));
    let took = since.elapsed();
    assert!(took >= Duration::from_millis(500) && took < Duration::from_secs(20));
    let missing = vec![(false, "a world".to_owned())];
    for work in [slow, bad, first, second] {
        assert_eq!(seen(work), missing);
    }
    let drops = [slow, bad, first, second].map(|w| w.drops.load(Ordering::SeqCst));
    assert_eq!(drops, [0, 1, 1, 1], "what still runs keeps its data");
}

#[test]
fn the_server_does_not_wait_when_all_are_done() {
    let host = PluginHost::empty();
    let plugin = ended(&host, "good");
    let work = ask(&host, &plugin, fine);
    let since: Instant = now();
    host.after_last_save(true, "", Duration::from_mins(5));
    assert!(since.elapsed() < Duration::from_mins(1));
    assert_eq!(seen(work), [(true, String::new())]);
    // Once.
    host.after_last_save(true, "", Duration::from_mins(5));
    assert_eq!(seen(work).len(), 1);
}

/// A plugin that crashed, or whose `disable` did not run, is not called; one that was turned off
/// before is forgotten with its data.
#[test]
fn only_plugins_that_ended_in_order_are_called() {
    let host = PluginHost::empty();
    let crashed = plugin_named(&host, "crashed", None);
    let crashed = ask(&host, &crashed, fine);
    let off = ended(&host, "off");
    let work = ask(&host, &off, fine);
    host.inner.drop_last_save(off.local);
    assert_eq!(work.drops.load(Ordering::SeqCst), 1);
    host.after_last_save(true, "", Duration::from_secs(20));
    assert!(seen(crashed).is_empty() && seen(work).is_empty());
}

static ANSWER: CheckedMutex<Option<Status>> = CheckedMutex::new("test.answer", None);

#[test]
fn the_host_answers_no_call_after_the_last_save() {
    let host = PluginHost::empty();
    let plugin = ended(&host, "calls");
    ask(&host, &plugin, |save| {
        *ANSWER.lock().unwrap() = Some(calls_the_host(save));
        status::OK
    });
    host.after_last_save(true, "", Duration::from_secs(20));
    assert_eq!(*ANSWER.lock().unwrap(), Some(status::DISABLED));
}
