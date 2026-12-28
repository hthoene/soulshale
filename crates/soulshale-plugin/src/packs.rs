//! The server's data packs: checking them, reloading and switching them.

use std::ffi::c_void;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use soulshale_abi::data::{self, pack_action, pack_effect, pack_flag};
use soulshale_abi::{self as abi, Status, Str, status};

use crate::ctx::Ctx;
use crate::entry::{Handover, drop_box, guard, report};
use crate::{Error, ErrorCode, Result, raw};

/// A change of the selected data packs ([`reload_packs`], [`check_packs`]). Each also takes the
/// packs that are new in the world's `datapacks` folder, as `/reload` does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackChange<'a> {
    /// The selected packs, read again.
    Reload,
    /// With the pack of this id (`file/my-pack`) too.
    Enable(&'a str),
    /// As `Enable`, at a place in the load order. A pack that is enabled already moves there.
    EnableAt(&'a str, PackPlace<'a>),
    /// Without the pack of this id.
    Disable(&'a str),
    /// [`check_packs`] and [`begin_check_packs`] only: with the folder or zip file at this path, as if it were in the
    /// world's `datapacks` folder. One there with the same file name is not used.
    EnableFile(&'a Path),
    /// As `EnableFile`, at a place in the load order.
    EnableFileAt(&'a Path, PackPlace<'a>),
}

/// A place in the load order of the data packs, beside the enabled pack of this id. Of two packs
/// with the same file, the later one counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackPlace<'a> {
    /// Right before it, as `/datapack enable <name> before <existing>`.
    Before(&'a str),
    /// Right after it.
    After(&'a str),
}

impl PackChange<'_> {
    /// Hands the record of the change to `call`.
    fn with<R>(self, call: impl FnOnce(&data::PackChange) -> Result<R>) -> Result<R> {
        let place = match self {
            PackChange::EnableAt(_, place) | PackChange::EnableFileAt(_, place) => Some(place),
            _ => None,
        };
        let (place, beside) = match place {
            None => (0, ""),
            Some(PackPlace::Before(id)) => (pack_flag::BEFORE, id),
            Some(PackPlace::After(id)) => (pack_flag::AFTER, id),
        };
        let (action, flags, pack) = match self {
            PackChange::Reload => (pack_action::RELOAD, 0, ""),
            PackChange::Enable(id) | PackChange::EnableAt(id, _) => (pack_action::ENABLE, 0, id),
            PackChange::Disable(id) => (pack_action::DISABLE, 0, id),
            PackChange::EnableFile(path) | PackChange::EnableFileAt(path, _) => {
                let path = path.to_str().ok_or_else(|| {
                    Error::new(ErrorCode::InvalidArgument, "the path is not valid UTF-8")
                })?;
                (pack_action::ENABLE, pack_flag::PATH, path)
            }
        };
        call(&data::PackChange {
            size: abi::size_of::<data::PackChange>(),
            action,
            flags: flags | place,
            pack: Str::new(pack),
            beside: Str::new(beside),
        })
    }
}

/// Something wrong in the data packs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackProblem {
    effect: u32,
    /// The pack with the file (`file/my-pack`); empty when no single file is to blame.
    pub pack: String,
    /// The file, relative to the pack (`data/shop/recipe/coin.json`); empty when not known.
    pub file: String,
    /// The registry (`minecraft:recipe`, `minecraft:function`); empty when not known.
    pub registry: String,
    /// The entry (`shop:coin`), `#shop:coins` for a tag; empty when not known.
    pub id: String,
    /// Why, in English.
    pub message: String,
}

impl PackProblem {
    /// Whether a reload fails for it.
    pub fn fails_reload(&self) -> bool {
        self.effect & pack_effect::FAILS_RELOAD != 0
    }

    /// Whether the next start of the server fails for it. Only [`check_packs`] tells.
    pub fn fails_start(&self) -> bool {
        self.effect & pack_effect::FAILS_START != 0
    }

    /// Whether only the file, tag or pack is left out and the rest is used.
    pub fn is_left_out(&self) -> bool {
        self.effect & pack_effect::LEFT_OUT != 0
    }

    /// # Safety
    /// The strings of the record are valid.
    pub(crate) unsafe fn read(raw: &data::PackProblem) -> Self {
        // SAFETY: guaranteed by the caller.
        let text = |s| unsafe { crate::text::str(s) }.to_owned();
        Self {
            effect: raw.effect,
            pack: text(raw.pack),
            file: text(raw.file),
            registry: text(raw.registry),
            id: text(raw.id),
            message: text(raw.message),
        }
    }
}

/// What a reload and the next start of the server would make of `change`; empty for data packs
/// without a mistake. Changes nothing.
///
/// Takes about as long as a `/reload`, much longer with packs that have biomes, dimensions or other
/// data only a start reads, and memory for a second set of game data. Call it in
/// [`scheduler::run_concurrent`](crate::scheduler::run_concurrent) or on a thread of the plugin; it
/// refuses to run in an event or a command ([`ErrorCode::WrongOwner`]): [`begin_check_packs`] does not
/// wait. WebAssembly plugins have only that one. For each dimension only the first mistake of its
/// generator is found, and named once with the file it is in: fix it, then check again.
///
/// # Errors
/// [`ErrorCode::NotFound`] for an unknown pack, [`ErrorCode::InvalidArgument`] for a pack that needs
/// features the world lacks, a feature pack to disable or a [`PackPlace`] beside a pack that is not
/// enabled, [`ErrorCode::Limit`] while another check runs.
pub fn check_packs(change: PackChange<'_>) -> Result<Vec<PackProblem>> {
    let mut out = Vec::new();
    change.with(|change| {
        // SAFETY: every pointer in the record is borrowed for the call; the strings of a problem
        // are valid during its push.
        unsafe { raw::data::check_packs(change, &mut |p| out.push(PackProblem::read(p))) }
    })?;
    Ok(out)
}

/// [`check_packs`] that does not wait, from any place: `done` gets the problems on the global owner,
/// once, unless this plugin or the server stops before.
///
/// # Errors
/// As [`check_packs`], without [`ErrorCode::WrongOwner`]. `done` does not run then.
pub fn begin_check_packs(
    change: PackChange<'_>,
    done: impl FnOnce(&Ctx<'_>, Result<Vec<PackProblem>>) -> Result<()> + Send + 'static,
) -> Result<()> {
    let done: Done = Box::new(done);
    let user = Handover::<User>::new(Mutex::new(Some(done)));
    let spec = data::PackCheckSpec {
        size: abi::size_of::<data::PackCheckSpec>(),
        done: run_done,
        drop: Some(drop_box::<User>),
        user: user.user(),
    };
    let asked = change.with(|change| {
        // SAFETY: every pointer in the records is borrowed for the call; the functions match `user`,
        // which stays valid until the host drops it.
        unsafe { raw::data::begin_check_packs(change, &spec) }
    });
    user.settle(asked)
}

type Done = Box<dyn FnOnce(&Ctx<'_>, Result<Vec<PackProblem>>) -> Result<()> + Send>;
type User = Mutex<Option<Done>>;

unsafe extern "C" fn run_done(
    user: *mut c_void,
    ctx: abi::Ctx,
    end: *const data::PackCheckDone,
) -> Status {
    guard(|| {
        // SAFETY: `user` is the box of `begin_check_packs`, alive until the host drops it; the record
        // is valid for the call.
        let (Some(done), Some(end)) = (unsafe { (user.cast::<User>().as_ref(), end.as_ref()) })
        else {
            return status::INVALID_ARGUMENT;
        };
        // SAFETY: the list and its strings are valid for the call.
        let (message, problems) = unsafe {
            let problems = raw::records(end.problems).map(|p| PackProblem::read(p));
            (crate::text::str(end.message), problems.collect())
        };
        let found = if end.status == status::OK {
            Ok(problems)
        } else {
            Err(Error::new(ErrorCode::from_status(end.status), message))
        };
        let done = done.lock().unwrap_or_else(PoisonError::into_inner).take();
        let ctx = Ctx::new(ctx);
        report("the end of a data pack check", done.map(|f| f(&ctx, found)))
    })
}

/// Starts a reload of the data packs with `change`, as `/reload` and `/datapack` do, and returns its
/// number. [`event::ResourcesReloadFinish`](crate::event::ResourcesReloadFinish) with that number tells
/// whether the new data is in use and what was left out, or why not: the old data and selection stay
/// then.
///
/// From any thread. From one outside the global owner the event can come before the number is
/// returned: hold a lock over the call that the handler takes too.
///
/// # Errors
/// [`ErrorCode::NotFound`] for an unknown or unusable pack, [`ErrorCode::InvalidArgument`] for a pack
/// that needs features the world lacks, a feature pack to disable, a [`PackPlace`] beside a pack that
/// is not enabled, [`PackChange::EnableFile`] or [`PackChange::EnableFileAt`],
/// [`ErrorCode::Denied`] while `commands.blocked` has the command that does the same,
/// [`ErrorCode::Limit`] while 4 reloads have not ended: try again after the next event.
pub fn reload_packs(change: PackChange<'_>) -> Result<u64> {
    change.with(|change| {
        // SAFETY: every pointer in the record is borrowed for the call.
        unsafe { raw::data::reload_packs(change) }
    })
}
