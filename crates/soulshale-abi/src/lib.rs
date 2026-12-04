//! The stable C ABI for plugins and providers: `repr(C)` tables generated from one declarative
//! API definition.
//!
//! Everything that crosses the boundary between the server and a plugin library is declared
//! here, once: plain C types (integers, floats, `repr(C)` records, `(ptr, len)` strings,
//! function pointers), never Rust types such as `Box`, `Vec`, `String` or trait objects.
//! Plugins therefore depend neither on the server's compiler version nor on its dependencies.
//! Memory is freed by the side that allocated it.
//!
//! - [`v2`]: ABI 2, interfaces per area, each with its own version. New plugins use it.
//! - [`v1`]: ABI 1, frozen at 1.30; the host still loads such plugins.
//!
//! Each declaration is recorded as data ([`layout`]): the snapshot tests compare it with the
//! recorded snapshots, and the C header (`include/soulshale.h`), the reference documentation and
//! the bindings of other languages are generated from it.

#![no_std]

mod macros;

pub mod cheader;
pub mod host_slot;
pub mod layout;
pub mod v1;
pub mod v2;

/// ABI 1 at the crate root, as before ABI 2; new code names [`v1`] or [`v2`].
pub use v1::*;

/// The size of a record as its `size` field holds it.
#[allow(
    clippy::cast_possible_truncation,
    reason = "ABI records are far smaller than 4 GiB"
)]
pub const fn size_of<T>() -> u32 {
    core::mem::size_of::<T>() as u32
}
