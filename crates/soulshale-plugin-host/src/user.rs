//! Data a plugin hands over with a callback: the `user` and `drop` of its spec. Once the host
//! accepted the spec it owns the data; [`UserData`] frees it exactly once, when the last owner
//! lets go of it. A host function that refuses a spec never frees its data: the caller keeps
//! it (freeing it on both sides would free it twice).

use std::ffi::c_void;
use std::sync::{Arc, Weak};

use soulshale_abi::{self as abi, status};

use crate::{Plugin, SendPtr, Shared, crash};

/// How the plugin's `drop` is called.
#[derive(Debug)]
enum Release {
    /// As a call of the plugin ([`Plugin::call_always`]); nothing when the plugin is gone.
    Call {
        plugin: Weak<Plugin>,
        what: &'static str,
    },
    /// Attributed to the plugin for crash reports, without its lock (providers and listeners
    /// that run concurrently by contract).
    Contained(&'static crash::Tag),
}

/// A plugin's data, freed through its `drop` when this is dropped. Not `Clone`: share it with
/// an `Arc` where several holders (a running dispatch and its registry) need it.
#[derive(Debug)]
pub(crate) struct UserData {
    ptr: SendPtr,
    drop: Option<abi::DropFn>,
    release: Release,
}

impl UserData {
    /// Takes over the data of a spec of `plugin`; freed as a call of the plugin.
    pub(crate) fn new(
        plugin: &Arc<Plugin>,
        user: *mut c_void,
        drop: Option<abi::DropFn>,
        what: &'static str,
    ) -> Self {
        let plugin = Arc::downgrade(plugin);
        Self::with(user, drop, Release::Call { plugin, what })
    }

    /// Takes over the data of a spec of `plugin` whose functions run concurrently; freed
    /// attributed to the plugin, without its lock.
    pub(crate) fn contained(plugin: &Plugin, user: *mut c_void, drop: Option<abi::DropFn>) -> Self {
        Self::with(user, drop, Release::Contained(plugin.tag))
    }

    fn with(user: *mut c_void, drop: Option<abi::DropFn>, release: Release) -> Self {
        UserData {
            ptr: Shared(user),
            drop,
            release,
        }
    }

    /// The pointer to pass to the plugin's functions.
    pub(crate) fn ptr(&self) -> *mut c_void {
        self.ptr.0
    }
}

impl Drop for UserData {
    fn drop(&mut self) {
        let Some(drop) = self.drop else {
            return;
        };
        let ptr = self.ptr.0;
        // SAFETY: the plugin's drop function with the data of the same spec; this owner is the
        // only one and drops once, so the data is freed once and no call uses it any more.
        let release = || unsafe { drop(ptr) };
        match &self.release {
            Release::Call { plugin, what } => {
                if let Some(plugin) = plugin.upgrade() {
                    plugin.call_always(what, || {
                        release();
                        status::OK
                    });
                }
            }
            Release::Contained(tag) => {
                let _entered = crash::enter(tag, true);
                release();
            }
        }
    }
}
