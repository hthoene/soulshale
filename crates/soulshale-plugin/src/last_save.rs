//! What a plugin does once the server saved for the last time.

use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};

use soulshale_abi::lifecycle::{LastSave as Record, LastSaveSpec};
use soulshale_abi::{self as abi, Status, status};

use crate::entry::{Handover, drop_box, guard, report};
use crate::error::Result;
use crate::raw;
use crate::text::str;

/// How the last save of a stop ended ([`after_last_save`]).
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LastSave {
    /// Whether everything is saved: all players with their statistics and advancements, and all
    /// worlds, as they were at the end. If not, take every player as not saved: the next start may
    /// have an older state of it.
    pub saved: bool,
    /// What is not saved, as the console says it; empty when everything is.
    pub missing: String,
}

type Done = Box<dyn FnOnce(LastSave) -> Result<()> + Send>;
type User = Mutex<Option<Done>>;

/// Runs `done` when the server stops, after the last save of the players and worlds: for work that
/// needs the final state on disk, such as releasing the players for another server. With
/// `restart.keep-players` it runs before the new program takes over.
///
/// ```no_run
/// use soulshale_plugin::server;
///
/// # fn release_all_players() -> soulshale_plugin::Result<()> { Ok(()) }
/// # fn load() -> soulshale_plugin::Result<()> {
/// server::after_last_save(|save| {
///     if save.saved {
///         release_all_players()?;
///     } else {
///         soulshale_plugin::warn!("The players stay on this server: {}", save.missing);
///     }
///     Ok(())
/// })?;
/// # Ok(())
/// # }
/// ```
///
/// Ask in `load`, `enable` or later, also in `disable`. The plugin is disabled when `done` runs, so
/// `done` brings what it needs with it. It runs on a thread of its own and may block, for a database
/// for example. All plugins together have 10 seconds; then the server ends, also in the middle of
/// the work.
///
/// Of the server's functions only the log works, and since `soulshale.lifecycle` 1.5 these three
/// reads: [`OfflinePlayer::saved_data`](crate::OfflinePlayer::saved_data),
/// [`saved_statistics`](crate::OfflinePlayer::saved_statistics) and
/// [`saved_advancements`](crate::OfflinePlayer::saved_advancements). They give what the last save
/// left on disk, also of the players who were online until the stop. All others answer
/// [`ErrorCode::Disabled`](crate::ErrorCode::Disabled), as these do on an older server. When
/// [`LastSave::saved`] is `false`, they are an error for every player, never an older state. When a
/// plugin stores the players, they answer
/// [`ErrorCode::Unsupported`](crate::ErrorCode::Unsupported): ask that plugin's store.
///
/// `done` does not run when the process crashes or is killed, when this plugin's `disable` did not
/// run to its end, or when it is turned off before. So the next start has to do what is left. Since
/// `soulshale.lifecycle` 1.4.
///
/// # Errors
/// [`ErrorCode::Limit`](crate::ErrorCode::Limit) beyond 16 calls of a plugin.
pub fn after_last_save(done: impl FnOnce(LastSave) -> Result<()> + Send + 'static) -> Result<()> {
    let user = Handover::<User>::new(Mutex::new(Some(Box::new(done))));
    let spec = LastSaveSpec {
        size: abi::size_of::<LastSaveSpec>(),
        done: run_done,
        drop: Some(drop_box::<User>),
        user: user.user(),
    };
    // SAFETY: the functions match `user`, which stays valid until the host drops it.
    let asked = unsafe { raw::lifecycle::after_last_save(&spec) };
    user.settle(asked)
}

unsafe extern "C" fn run_done(user: *mut c_void, save: *const Record) -> Status {
    guard(|| {
        // SAFETY: `user` is the box of `after_last_save`, alive until the host drops it; the record
        // is valid for the call.
        let (Some(done), Some(save)) = (unsafe { (user.cast::<User>().as_ref(), save.as_ref()) })
        else {
            return status::INVALID_ARGUMENT;
        };
        let save = LastSave {
            saved: save.saved != 0,
            // SAFETY: the string is valid for the call.
            missing: unsafe { str(save.missing) }.to_owned(),
        };
        let done = done.lock().unwrap_or_else(PoisonError::into_inner).take();
        report("the work after the last save", done.map(|f| f(save)))
    })
}
