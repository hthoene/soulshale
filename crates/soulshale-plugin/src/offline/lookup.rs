//! Profile lookups whose end the plugin hears later.

use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};

use soulshale_abi::players::{ProfileLookupDone, ProfileLookupSpec};
use soulshale_abi::{self as abi, Status, Uuid, status};

use crate::ctx::Ctx;
use crate::entry::{Handover, drop_box, guard, report};
use crate::text::str;
use crate::{Error, ErrorCode, Result, raw};

pub(super) type Done = Box<dyn FnOnce(&Ctx<'_>, Result<String>) -> Result<()> + Send>;
type User = Mutex<Option<Done>>;

pub(super) fn begin(name: &str, id: Uuid, flags: u32, done: Done) -> Result<()> {
    let user = Handover::<User>::new(Mutex::new(Some(done)));
    let spec = ProfileLookupSpec {
        size: abi::size_of::<ProfileLookupSpec>(),
        done: run_done,
        drop: Some(drop_box::<User>),
        user: user.user(),
    };
    // SAFETY: the functions match `user`, which stays valid until the host drops it.
    let asked = unsafe { raw::players::begin_lookup_profile(name, id, flags, &spec) };
    user.settle(asked)
}

unsafe extern "C" fn run_done(
    user: *mut c_void,
    ctx: abi::Ctx,
    end: *const ProfileLookupDone,
) -> Status {
    guard(|| {
        // SAFETY: `user` is the box of `begin`, alive until the host drops it; the record is valid
        // for the call.
        let (Some(done), Some(end)) = (unsafe { (user.cast::<User>().as_ref(), end.as_ref()) })
        else {
            return status::INVALID_ARGUMENT;
        };
        // SAFETY: the strings are valid for the call.
        let (message, profile) = unsafe { (str(end.message), str(end.profile)) };
        let found = if end.status == status::OK {
            Ok(profile.to_owned())
        } else {
            Err(Error::new(ErrorCode::from_status(end.status), message))
        };
        let done = done.lock().unwrap_or_else(PoisonError::into_inner).take();
        let ctx = Ctx::new(ctx);
        report("the end of a profile lookup", done.map(|f| f(&ctx, found)))
    })
}
