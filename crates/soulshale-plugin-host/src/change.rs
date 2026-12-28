//! `lifecycle.set_plugin_enabled` and `load_plugin`: what a plugin asks for, and how it hears the
//! end. The server does the work, the same way as for `/soulshale plugins`
//! ([`ServerHost::change_plugin`](crate::ServerHost::change_plugin)).

use std::ffi::c_void;
use std::sync::Arc;

use soulshale_abi::lifecycle::{ChangeFn, ChangeSpec, PluginChange, change_result};
use soulshale_abi::{self as abi, Status, Str};

use crate::api::{Caller, Error, Result};
use crate::told::{self, End};
use crate::user::UserData;
use crate::{Inner, Plugin};

/// A change of the plugins ([`crate::ServerHost::change_plugin`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change<'a> {
    /// Turns the plugin of this id, name or key on.
    On(&'a str),
    /// Turns it off.
    Off(&'a str),
    /// Loads this file of the plugins folder.
    Load(&'a str),
}

/// How a change ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeEnd {
    /// One of [`change_result`].
    pub result: u32,
    /// What the operator would be told beside it.
    pub text: String,
}

/// Gets the end of a [`Change`], on any thread.
pub type ChangeReply = Box<dyn FnOnce(ChangeEnd) + Send>;

/// The longest id, name or file name in bytes.
const MAX_NAME: usize = 256;

impl End for ChangeEnd {
    type Done = ChangeFn;

    unsafe fn give(&self, done: ChangeFn, user: *mut c_void, ctx: abi::Ctx) -> Status {
        let end = PluginChange {
            size: abi::size_of::<PluginChange>(),
            result: self.result,
            text: Str::new(&self.text),
        };
        // SAFETY: the plugin's function with its data (the caller's promise); the record lives for
        // the call.
        unsafe { done(user, ctx, &raw const end) }
    }
}

impl Inner {
    /// Asks the server for `change` in the name of `plugin`; `spec` gets the end unless this
    /// fails.
    pub(crate) fn change_plugin(
        self: &Arc<Self>,
        plugin: &Arc<Plugin>,
        change: Change<'_>,
        spec: &ChangeSpec,
    ) -> Result<()> {
        if (spec.size as usize) < size_of::<ChangeSpec>() {
            return Err(Error::invalid("the change record is too small"));
        }
        let (Change::On(name) | Change::Off(name) | Change::Load(name)) = change;
        if name.trim().is_empty() || name.len() > MAX_NAME {
            return Err(Error::invalid("a plugin's name has 1 to 256 bytes"));
        }
        let server = self.server().ok_or_else(Error::wrong_phase)?;
        let caller = Caller::new(plugin);
        let user = UserData::new(plugin, spec.user, spec.drop, "dropping a change's data");
        told::asked((self, plugin), (spec.done, user), |reply| {
            server.change_plugin(&caller, change, reply)
        })
    }
}

impl ChangeEnd {
    /// It did not work, and why.
    pub fn failed(why: impl Into<String>) -> ChangeEnd {
        ChangeEnd {
            result: change_result::FAILED,
            text: why.into(),
        }
    }
}
