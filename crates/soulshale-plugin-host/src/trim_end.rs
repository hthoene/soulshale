//! How a job of `trim.begin_remove_chosen`, `begin_restore` or `begin_places` ended, for the plugin
//! that began it.

use std::ffi::c_void;

use soulshale_abi::trim::{
    TrimArea, TrimDone, TrimDoneFn, TrimJobSpec, TrimPlacesDone, TrimPlacesDoneFn, TrimPlacesSpec,
};
use soulshale_abi::{self as abi, Items, Status, Str, status};

use crate::api::{Caller, Error, Result};
use crate::told::{self, End};

/// The end of a job ([`TrimDone`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrimEnd {
    /// Why it ended early.
    pub failed: Option<(Status, String)>,
    /// The trim; empty when it came to none.
    pub run: String,
    /// Of a removal, a `trim_keep` for each chunk.
    pub results: Vec<u32>,
    /// Chunks removed or put back.
    pub changed: u64,
    /// Chunks an undo left as they are.
    pub present: u64,
    /// Damaged undo files.
    pub damaged: u32,
    /// The world or the server went away.
    pub gone: bool,
}

/// Gets the end of a job, on any thread.
pub type TrimReply = Box<dyn FnOnce(TrimEnd) + Send>;

impl End for TrimEnd {
    type Done = TrimDoneFn;

    unsafe fn give(&self, done: TrimDoneFn, user: *mut c_void, ctx: abi::Ctx) -> Status {
        let (status, message) = match &self.failed {
            Some((status, message)) => (*status, message.as_str()),
            None => (status::OK, ""),
        };
        let end = TrimDone {
            size: abi::size_of::<TrimDone>(),
            status,
            message: Str::new(message),
            run: Str::new(&self.run),
            results: Items::new(&self.results),
            changed: self.changed,
            present: self.present,
            damaged: self.damaged,
            gone: u32::from(self.gone),
        };
        // SAFETY: the plugin's function with its data (the caller's promise); the record lives for
        // the call.
        unsafe { done(user, ctx, &raw const end) }
    }
}

/// The answer to `trim.begin_places` ([`TrimPlacesDone`]).
#[derive(Clone, Debug, Default)]
pub struct TrimPlaces {
    /// All areas in its rectangle.
    pub areas: Vec<TrimArea>,
    /// Player files that cannot be read; their places are missing.
    pub unread_players: u32,
}

/// Gets the answer to `trim.begin_places`, or why there is none, on any thread.
pub type TrimPlacesReply = Box<dyn FnOnce(Result<TrimPlaces>) + Send>;

impl End for Result<TrimPlaces> {
    type Done = TrimPlacesDoneFn;

    unsafe fn give(&self, done: TrimPlacesDoneFn, user: *mut c_void, ctx: abi::Ctx) -> Status {
        let (status, message, areas, unread_players) = match self {
            Ok(p) => (status::OK, "", p.areas.as_slice(), p.unread_players),
            Err(e) => (e.code, e.message(), &[][..], 0),
        };
        let end = TrimPlacesDone {
            size: abi::size_of::<TrimPlacesDone>(),
            status,
            message: Str::new(message),
            areas: Items::new(areas),
            unread_players,
        };
        // SAFETY: the plugin's function with its data (the caller's promise); the record lives for
        // the call.
        unsafe { done(user, ctx, &raw const end) }
    }
}

impl Caller<'_> {
    /// [`Self::trim_job`] for `trim.begin_places`.
    ///
    /// # Errors
    /// As there.
    pub fn trim_places(
        &self,
        spec: &TrimPlacesSpec,
        begin: impl FnOnce(TrimPlacesReply) -> Result<()>,
    ) -> Result<()> {
        if (spec.size as usize) < size_of::<TrimPlacesSpec>() {
            return Err(Error::invalid("the job record is too small"));
        }
        let data = (spec.user, spec.drop, "dropping the data of trim places");
        told::begun(*self, spec.done, data, begin)
    }

    /// Begins a job of the calling plugin with `begin`, whose reply tells it the end; `spec` keeps
    /// its data when that fails.
    ///
    /// # Errors
    /// What `begin` answers, and `INVALID_ARGUMENT` for a record that is too small.
    pub fn trim_job(
        &self,
        spec: &TrimJobSpec,
        begin: impl FnOnce(TrimReply) -> Result<()>,
    ) -> Result<()> {
        if (spec.size as usize) < size_of::<TrimJobSpec>() {
            return Err(Error::invalid("the job record is too small"));
        }
        let data = (spec.user, spec.drop, "dropping a trim job's data");
        told::begun(*self, spec.done, data, begin)
    }
}
