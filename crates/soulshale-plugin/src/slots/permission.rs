//! The permission provider and its answers.

use std::ffi::c_void;

use soulshale_abi::{self as abi, Location, Status, Uuid, status};

use crate::entry::guard;
use crate::error::Result;
use crate::raw;
use crate::text::str;

/// A permission provider's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Permission {
    /// Granted.
    Allow,
    /// Refused.
    Deny,
    /// Nobody set it: the node's default decides.
    Undefined,
    /// The provider cannot tell whether somebody set it, for example because the data of an offline
    /// player is not loaded. The default decides as for `Undefined`; only
    /// [`Player::permission_states`](crate::Player::permission_states) with
    /// [`KNOWN`](abi::commands::permission_flag::KNOWN) shows the difference.
    Unknown,
}

impl Permission {
    /// The answer for the server.
    pub(crate) fn raw(self) -> u32 {
        match self {
            Permission::Allow => abi::commands::permission::ALLOW,
            Permission::Deny => abi::commands::permission::DENY,
            Permission::Undefined => abi::commands::permission::UNDEFINED,
            Permission::Unknown => abi::commands::permission::UNKNOWN,
        }
    }

    /// What `permission_state` and `permission_states` answer.
    pub(crate) fn from_state(state: u32) -> Self {
        match state {
            abi::commands::permission::ALLOW => Permission::Allow,
            abi::commands::permission::DENY => Permission::Deny,
            abi::commands::permission::UNKNOWN => Permission::Unknown,
            _ => Permission::Undefined,
        }
    }
}

type Provider = dyn Fn(Uuid, &str) -> Permission + Send + Sync;

/// Becomes the server's permission provider.
pub fn permission_provider(
    f: impl Fn(Uuid, &str) -> Permission + Send + Sync + 'static,
) -> Result<()> {
    unsafe extern "C" fn provide(
        user: *mut c_void,
        player: Uuid,
        node: abi::Str,
        out: *mut u32,
    ) -> Status {
        guard(|| {
            // SAFETY: `user` is the provider; the node and `out` are valid for the call.
            let (f, node, out) =
                unsafe { (&*user.cast::<Box<Provider>>(), str(node), out.as_mut()) };
            let Some(out) = out else {
                return status::INVALID_ARGUMENT;
            };
            *out = f(player, node).raw();
            status::OK
        })
    }
    let user: *mut Box<Provider> = Box::into_raw(Box::new(Box::new(f)));
    // SAFETY: the provider box is never freed: providers live as long as the process.
    let user = unsafe { raw::RawPtr::new(user.cast_const().cast()) };
    // SAFETY: the functions match `user`, which is never freed.
    unsafe { raw::slots::permissions(provide, user) }
}

type LocatedProvider = dyn Fn(Uuid, &str, Option<&Location>) -> Permission + Send + Sync;

/// [`permission_provider`] that also gets where the player runs the checked command, for
/// permissions that depend on the world or place; `None` for other checks.
pub fn permission_provider_at(
    f: impl Fn(Uuid, &str, Option<&Location>) -> Permission + Send + Sync + 'static,
) -> Result<()> {
    unsafe extern "C" fn provide(
        user: *mut c_void,
        player: Uuid,
        node: abi::Str,
        location: *const Location,
        out: *mut u32,
    ) -> Status {
        guard(|| {
            // SAFETY: `user` is the provider; the node, the location (or null) and `out` are
            // valid for the call.
            let (f, node, location, out) = unsafe {
                (
                    &*user.cast::<Box<LocatedProvider>>(),
                    str(node),
                    location.as_ref(),
                    out.as_mut(),
                )
            };
            let Some(out) = out else {
                return status::INVALID_ARGUMENT;
            };
            *out = f(player, node, location).raw();
            status::OK
        })
    }
    let user: *mut Box<LocatedProvider> = Box::into_raw(Box::new(Box::new(f)));
    // SAFETY: the provider box is never freed: providers live as long as the process.
    let user = unsafe { raw::RawPtr::new(user.cast_const().cast()) };
    // SAFETY: the functions match `user`, which is never freed.
    unsafe { raw::slots::permissions_with_location(provide, user) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_answer_keeps_its_meaning() {
        use abi::commands::permission::{ALLOW, DENY, UNDEFINED, UNKNOWN};
        for (answer, raw) in [
            (Permission::Allow, ALLOW),
            (Permission::Deny, DENY),
            (Permission::Undefined, UNDEFINED),
            (Permission::Unknown, UNKNOWN),
        ] {
            assert_eq!(answer.raw(), raw);
            assert_eq!(Permission::from_state(raw), answer);
        }
    }
}
