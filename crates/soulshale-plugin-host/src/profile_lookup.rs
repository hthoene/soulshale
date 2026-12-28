//! How a lookup of `players.begin_lookup_profile` ended, for the plugin that began it.

use std::ffi::c_void;

use soulshale_abi::players::{ProfileLookupDone, ProfileLookupDoneFn, ProfileLookupSpec};
use soulshale_abi::{self as abi, Status, Str, status};

use crate::api::{Caller, Error, Result};
use crate::told::{self, End};

/// The end of a lookup.
#[derive(Debug)]
pub struct ProfileLookupEnd<P> {
    /// The profile's JSON, or why there is none.
    pub found: Result<String>,
    /// Dropped once the plugin was told, or will not be.
    pub place: P,
}

/// Gets the end of a lookup, on any thread.
pub type ProfileLookupReply<P> = Box<dyn FnOnce(ProfileLookupEnd<P>) + Send>;

impl<P: Send + 'static> End for ProfileLookupEnd<P> {
    type Done = ProfileLookupDoneFn;

    unsafe fn give(&self, done: ProfileLookupDoneFn, user: *mut c_void, ctx: abi::Ctx) -> Status {
        let (status, message, profile) = match &self.found {
            Ok(profile) => (status::OK, "", profile.as_str()),
            Err(e) => (e.code, e.message(), ""),
        };
        let end = ProfileLookupDone {
            size: abi::size_of::<ProfileLookupDone>(),
            status,
            message: Str::new(message),
            profile: Str::new(profile),
        };
        // SAFETY: the plugin's function with its data (the caller's promise); the record lives for
        // the call.
        unsafe { done(user, ctx, &raw const end) }
    }
}

impl Caller<'_> {
    /// Begins a lookup of the calling plugin with `begin`, whose reply tells it the end; `spec`
    /// keeps its data when that fails.
    ///
    /// # Errors
    /// What `begin` answers, and `INVALID_ARGUMENT` for a record that is too small.
    pub fn profile_lookup<P: Send + 'static>(
        &self,
        spec: &ProfileLookupSpec,
        begin: impl FnOnce(ProfileLookupReply<P>) -> Result<()>,
    ) -> Result<()> {
        if (spec.size as usize) < size_of::<ProfileLookupSpec>() {
            return Err(Error::invalid("the lookup record is too small"));
        }
        let data = (spec.user, spec.drop, "dropping a profile lookup's data");
        told::begun(*self, spec.done, data, begin)
    }
}
