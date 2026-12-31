//! Removing chunks an operator chose, putting them back and the places to keep, without a wait
//! ([`remove_chosen`], [`restore`], [`places`]): from any thread and callback, also in a WebAssembly
//! plugin.
//!
//! ```no_run
//! use soulshale_plugin::trims::{self, TrimTo};
//! # use soulshale_plugin::prelude::*;
//!
//! # fn run(world: soulshale_plugin::abi::WorldHandle) -> soulshale_plugin::Result<()> {
//! trims::remove_chosen(world, TrimTo::New("{}"), &[(40, 40), (41, 40)], |_ctx, end| {
//!     soulshale_plugin::info!("{} chunks went into trim {}", end.changed, end.run);
//!     Ok(())
//! })?;
//! # Ok(())
//! # }
//! ```
//!
//! They need `soulshale.trim` 1.3, [`places`] 1.4; on an older server they answer
//! [`ErrorCode::Unsupported`](crate::ErrorCode::Unsupported). The other functions of a trim are in
//! [`raw::trim`](crate::raw::trim).

use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};

use soulshale_abi::trim::{TrimArea, TrimDone, TrimJobSpec, TrimPlacesDone, TrimPlacesSpec};
use soulshale_abi::{self as abi, Status, WorldHandle, status};

use crate::ctx::Ctx;
use crate::entry::{Handover, drop_box, guard, report};
use crate::error::{Error, ErrorCode, Result};
use crate::raw;
use crate::text::str;

/// The trim removed chunks go to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrimTo<'a> {
    /// A new one with this `run.json`, a JSON object. It is on the disk before the first chunk goes,
    /// so the plugin finds the trim with [`raw::trim::runs`] after a crash too.
    New(&'a str),
    /// This one of the plugin.
    Run(&'a str),
}

/// How a removal or undo ended.
#[derive(Clone, Debug)]
pub struct TrimEnd {
    /// Why it ended early; what was done before that is counted all the same.
    pub error: Option<Error>,
    /// The trim; empty when it came to none.
    pub run: String,
    /// Of a removal, a [`trim_keep`](soulshale_abi::trim::trim_keep) for each chunk in the order
    /// given.
    pub results: Vec<u32>,
    /// Chunks removed or put back.
    pub changed: u64,
    /// Chunks an undo left as they are.
    pub present: u64,
    /// Damaged undo files, which were skipped.
    pub damaged: u32,
    /// The world or the server went away: `results` has no meaning.
    pub gone: bool,
}

/// Removes the chunks `(x, z)` of `world`, of any regions and at most 16384, whatever they hold;
/// they can be put back from the trim. `done` gets the end on the global owner, once, unless this
/// plugin or the server stops before; the chunks go all the same when only the plugin stops.
///
/// The server asks nobody: the command needs a permission of its own and a confirmation.
///
/// # Errors
/// As `trim.begin_remove_chosen`; `Limit` when 4 jobs of the plugin wait. `done` does not run then.
pub fn remove_chosen(
    world: WorldHandle,
    to: TrimTo<'_>,
    chunks: &[(i32, i32)],
    done: impl FnOnce(&Ctx<'_>, TrimEnd) -> Result<()> + Send + 'static,
) -> Result<()> {
    let chunks: Vec<i64> = chunks
        .iter()
        .map(|&(x, z)| i64::from(z) << 32 | i64::from(x.cast_unsigned()))
        .collect();
    let (run, json) = match to {
        TrimTo::New(json) => ("", json),
        TrimTo::Run(run) => (run, ""),
    };
    begin(Box::new(done), |spec| {
        // SAFETY: the functions match `user`, which stays valid until the host drops it.
        unsafe { raw::trim::begin_remove_chosen(world, run, json.as_bytes(), &chunks, spec) }
    })
}

/// Puts back every chunk of trim `run` where `world` has none now. `done` as in [`remove_chosen`].
///
/// # Errors
/// As `trim.begin_restore`. `done` does not run then.
pub fn restore(
    world: WorldHandle,
    run: &str,
    done: impl FnOnce(&Ctx<'_>, TrimEnd) -> Result<()> + Send + 'static,
) -> Result<()> {
    begin(Box::new(done), |spec| {
        // SAFETY: as in `remove_chosen`.
        unsafe { raw::trim::begin_restore(world, run, spec) }
    })
}

/// The chunks whose places [`places`] lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlacesIn {
    /// Every chunk of the world. Large worlds have more places than one answer holds.
    World,
    /// The rectangle with these corners, as `(x, z)` of chunks; both belong to it.
    Chunks {
        /// The corner with the smallest coordinates.
        min: (i32, i32),
        /// The corner with the largest coordinates.
        max: (i32, i32),
    },
}

/// The places of a world to keep ([`places`]).
#[derive(Clone, Debug)]
pub struct TrimPlaces {
    /// Every area with a chunk in the rectangle asked for.
    pub areas: Vec<TrimArea>,
    /// Player files that cannot be read, whatever the rectangle. The homes of these players are not
    /// in `areas`: tell the number to who decides before chunks are removed. The log names each
    /// file once, and again after it changed or the server restarted.
    pub unread_players: u32,
}

/// Lists the chunks of `world` that should stay: around the last positions, respawn points and death
/// locations of all players, also those offline (`protect_radius`), around the spawns of the world
/// (`spawn_radius`) and around the players there now. `done` gets every area with a chunk in `chunks`,
/// also when its centre is outside, on the global owner, once. Or it gets why there are none: then
/// nothing is known to be free, so remove nothing. The list is never cut short: when more than 65,536
/// areas belong to it, the answer is `Limit`, and smaller rectangles still work: one of up to 32x32
/// chunks never gets it, whatever the radii. `done` does not run when this plugin or the server stops
/// before.
///
/// # Errors
/// As `trim.begin_places`; `InvalidArgument` when `min` is above `max`, `Limit` when 4 jobs of the
/// plugin wait. `done` does not run then.
pub fn places(
    world: WorldHandle,
    chunks: PlacesIn,
    protect_radius: i32,
    spawn_radius: i32,
    done: impl FnOnce(&Ctx<'_>, Result<TrimPlaces>) -> Result<()> + Send + 'static,
) -> Result<()> {
    let (min, max) = match chunks {
        PlacesIn::World => ((i32::MIN, i32::MIN), (i32::MAX, i32::MAX)),
        PlacesIn::Chunks { min, max } => (min, max),
    };
    let user = Handover::<PlacesUser>::new(Mutex::new(Some(Box::new(done))));
    let spec = TrimPlacesSpec {
        size: abi::size_of::<TrimPlacesSpec>(),
        done: run_places,
        drop: Some(drop_box::<PlacesUser>),
        user: user.user(),
        min_x: min.0,
        min_z: min.1,
        max_x: max.0,
        max_z: max.1,
    };
    // SAFETY: as in `remove_chosen`.
    let asked = unsafe { raw::trim::begin_places(world, protect_radius, spawn_radius, &spec) };
    user.settle(asked)
}

type PlacesDone = Box<dyn FnOnce(&Ctx<'_>, Result<TrimPlaces>) -> Result<()> + Send>;
type PlacesUser = Mutex<Option<PlacesDone>>;

unsafe extern "C" fn run_places(
    user: *mut c_void,
    ctx: abi::Ctx,
    end: *const TrimPlacesDone,
) -> Status {
    guard(|| {
        // SAFETY: as in `run_done`.
        let (Some(done), Some(end)) =
            (unsafe { (user.cast::<PlacesUser>().as_ref(), end.as_ref()) })
        else {
            return status::INVALID_ARGUMENT;
        };
        // SAFETY: the list and the message are valid for the call.
        let (message, areas) = unsafe { (str(end.message), raw::records(end.areas)) };
        let places = if end.status == status::OK {
            Ok(TrimPlaces {
                areas: areas.copied().collect(),
                unread_players: end.unread_players,
            })
        } else {
            Err(Error::new(ErrorCode::from_status(end.status), message))
        };
        let done = done.lock().unwrap_or_else(PoisonError::into_inner).take();
        let ctx = Ctx::new(ctx);
        report("the places of a world", done.map(|f| f(&ctx, places)))
    })
}

type Done = Box<dyn FnOnce(&Ctx<'_>, TrimEnd) -> Result<()> + Send>;
type User = Mutex<Option<Done>>;

fn begin(done: Done, ask: impl FnOnce(&TrimJobSpec) -> Result<()>) -> Result<()> {
    let user = Handover::<User>::new(Mutex::new(Some(done)));
    let spec = TrimJobSpec {
        size: abi::size_of::<TrimJobSpec>(),
        done: run_done,
        drop: Some(drop_box::<User>),
        user: user.user(),
    };
    let asked = ask(&spec);
    user.settle(asked)
}

unsafe extern "C" fn run_done(user: *mut c_void, ctx: abi::Ctx, end: *const TrimDone) -> Status {
    guard(|| {
        // SAFETY: `user` is the box of `begin`, alive until the host drops it; the record is valid
        // for the call.
        let (Some(done), Some(end)) = (unsafe { (user.cast::<User>().as_ref(), end.as_ref()) })
        else {
            return status::INVALID_ARGUMENT;
        };
        // SAFETY: the strings and the list are valid for the call.
        let (message, run, results) =
            unsafe { (str(end.message), str(end.run), end.results.as_slice()) };
        let end = TrimEnd {
            error: (end.status != status::OK)
                .then(|| Error::new(ErrorCode::from_status(end.status), message)),
            run: run.to_owned(),
            results: results.to_vec(),
            changed: end.changed,
            present: end.present,
            damaged: end.damaged,
            gone: end.gone != 0,
        };
        let done = done.lock().unwrap_or_else(PoisonError::into_inner).take();
        let ctx = Ctx::new(ctx);
        report("the end of a trim job", done.map(|f| f(&ctx, end)))
    })
}
