//! What a check of `data.begin_check_packs` found, for the plugin that began it.

use std::ffi::c_void;

use soulshale_abi::data::{PackCheckDone, PackCheckDoneFn, PackCheckSpec, PackProblem};
use soulshale_abi::{self as abi, Items, Status, Str, status};

use crate::api::{Caller, Error, Result};
use crate::told::{self, End};

/// A problem of the data packs as the server keeps it.
pub trait Problem: Send + 'static {
    /// The record for a plugin; valid as long as `self`.
    fn record(&self) -> PackProblem;
}

/// The end of a check: the problems, or why there is no answer.
#[derive(Debug)]
pub struct PackCheckEnd<P>(pub Result<Vec<P>>);

/// Gets the end of a check, on any thread.
pub type PackCheckReply<P> = Box<dyn FnOnce(PackCheckEnd<P>) + Send>;

impl<P: Problem> End for PackCheckEnd<P> {
    type Done = PackCheckDoneFn;

    unsafe fn give(&self, done: PackCheckDoneFn, user: *mut c_void, ctx: abi::Ctx) -> Status {
        let (status, message, problems) = match &self.0 {
            Ok(problems) => (status::OK, "", problems.iter().map(P::record).collect()),
            Err(e) => (e.code, e.message(), Vec::new()),
        };
        let end = PackCheckDone {
            size: abi::size_of::<PackCheckDone>(),
            status,
            message: Str::new(message),
            problems: Items::new(&problems),
        };
        // SAFETY: the plugin's function with its data (the caller's promise); the record lives for
        // the call.
        unsafe { done(user, ctx, &raw const end) }
    }
}

impl Caller<'_> {
    /// Begins a check of the calling plugin with `begin`, whose reply tells it the end; `spec` keeps
    /// its data when that fails.
    ///
    /// # Errors
    /// What `begin` answers, and `INVALID_ARGUMENT` for a record that is too small.
    pub fn pack_check<P: Problem>(
        &self,
        spec: &PackCheckSpec,
        begin: impl FnOnce(PackCheckReply<P>) -> Result<()>,
    ) -> Result<()> {
        if (spec.size as usize) < size_of::<PackCheckSpec>() {
            return Err(Error::invalid("the check record is too small"));
        }
        let data = (spec.user, spec.drop, "dropping a data pack check's data");
        told::begun(*self, spec.done, data, begin)
    }
}
