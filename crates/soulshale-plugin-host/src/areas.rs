//! Areas: chunks the generator of a world makes for a plugin, apart from the world
//! (`soulshale.worldgen`, `area_*`). The server hands in each world's generator as an
//! [`AreaSource`]; this module keeps the handles, the limits and the order in which things end.
//!
//! An area is out of the table while a call works on it, so nothing waits for a lock while
//! chunks generate: another call on it is refused, and releasing it, disabling its plugin and
//! unloading its world only tell the working call to stop after its step.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use rustc_hash::FxHashMap;
use soulshale_abi::worldgen::{
    AreaProgress, AreaSpec, AreaUpdate, area_flag, area_limits, area_update,
};
use soulshale_abi::{self as abi, BlockPos, PluginId, WorldHandle, status};
use soulshale_handover::{Wait, owner_wait};
use soulshale_platform::time::{Instant, now};

use crate::api::chunks::ChunkRead;
use crate::api::{Error, Result};
use crate::lockcheck::{CheckedMutex, CheckedMutexGuard};
use crate::{Inner, Plugin, PluginHost};

/// The chunks a world's coordinate limits allow: blocks -30,000,000 to 29,999,999.
const WORLD_CHUNKS: std::ops::Range<i32> = -1_875_000..1_875_000;

/// How long an unloading world waits for the steps its areas are in. A step that calls a plugin
/// may itself wait for a lock the unloading thread holds.
const UNLOAD_WAIT: Duration = Duration::from_secs(2);

/// What an area is opened with.
#[derive(Clone, Copy, Debug)]
pub struct AreaRequest<'a> {
    /// The lowest chunk (x, z).
    pub min: [i32; 2],
    /// Chunks along X and Z, 1 to [`area_limits::MAX_SIDE`].
    pub size: [u32; 2],
    /// Another seed than the world's.
    pub seed: Option<i64>,
    /// Whether structures are generated, if the world does.
    pub structures: bool,
    /// The plugin that opens it.
    pub plugin: &'a str,
}

/// The generator of a loaded world, for areas ([`PluginHost::set_area_source`]).
pub trait AreaSource: Send + Sync {
    /// The world's seed.
    fn seed(&self) -> i64;
    /// Whether the generator's steps call plugins.
    fn calls_plugins(&self) -> bool;
    /// Whether its areas with the world's seed have tables of their own: they count as another
    /// seed ([`area_limits::MAX_SERVER_SEEDS`]).
    fn own_tables(&self) -> bool {
        false
    }
    /// A new area, nothing generated yet; must be cheap. `UNSUPPORTED` when the generator cannot
    /// run apart from the world this way.
    fn open(&self, request: &AreaRequest<'_>) -> Result<Box<dyn Area>>;
    /// The world has no open area any more, and one was just freed; a call that still ends one
    /// says it again.
    fn all_closed(&self) {}
}

/// An area being generated or finished. Dropping it frees its chunks.
pub trait Area: Send + Sync {
    /// Runs the next step; an error when it cannot be finished.
    fn advance(&mut self) -> Result<()>;
    /// The steps done and all steps.
    fn progress(&self) -> (u32, u32);
    /// Fills a read of a finished chunk; `INVALID_ARGUMENT` outside the area.
    fn read(&self, read: &mut ChunkRead<'_>) -> Result<()>;
    /// What a finished chunk leaves to the live world, in that order: blocks to update, scheduled
    /// block ticks, scheduled fluid ticks. `INVALID_ARGUMENT` outside the area.
    fn updates(&self, x: i32, z: i32) -> Result<[Vec<BlockPos>; 3]>;
    /// The entities generation put into a finished chunk, as `area_entities` writes them;
    /// `INVALID_ARGUMENT` outside the area.
    fn entities(&self, x: i32, z: i32) -> Result<Vec<u8>>;
}

/// The areas of a host.
pub(crate) struct Areas(CheckedMutex<Table>);

struct Table {
    /// The last handle given out.
    last: u64,
    sources: FxHashMap<u32, Arc<dyn AreaSource>>,
    open: FxHashMap<u64, Entry>,
    places: Places,
}

/// How many calls may work at the same time.
struct Places {
    free: usize,
    /// Calls waiting for a place, the first one first; each is sent its place.
    waiting: VecDeque<(u64, SyncSender<()>)>,
    /// The last number of a waiting call.
    last: u64,
}

struct Entry {
    plugin: PluginId,
    world: u32,
    source: Arc<dyn AreaSource>,
    chunks: u32,
    /// The seed of the tables it uses, when they are not the world's.
    tables: Option<i64>,
    state: State,
}

enum State {
    Idle(Box<dyn Area>),
    /// A call works on it.
    Working(Working),
    /// Shared with the calls that read it.
    Finished(Arc<dyn Area>),
    Failed,
}

/// An area a call works on.
struct Taken {
    area: Box<dyn Area>,
    stop: Arc<AtomicBool>,
    world: u32,
    source: Arc<dyn AreaSource>,
    /// Dropped when the call has let go of the area.
    ending: SyncSender<()>,
}

/// The call that works on an area.
struct Working {
    /// Ends the call after its step.
    stop: Arc<AtomicBool>,
    /// Disconnected when the call has let go of the area.
    ended: Receiver<()>,
}

impl Default for Areas {
    fn default() -> Self {
        Areas(CheckedMutex::new(
            "areas",
            Table {
                last: 0,
                sources: FxHashMap::default(),
                open: FxHashMap::default(),
                places: Places {
                    free: 1,
                    waiting: VecDeque::new(),
                    last: 0,
                },
            },
        ))
    }
}

/// A place among the calls that work, given to the next one when dropped.
struct Place<'a>(&'a Areas);

impl Drop for Place<'_> {
    fn drop(&mut self) {
        let mut table = self.0.lock();
        // One that gave up meanwhile took itself off the list: a send reaches its call.
        while let Some((_, next)) = table.places.waiting.pop_front() {
            if next.try_send(()).is_ok() {
                return;
            }
        }
        table.places.free += 1;
    }
}

impl Areas {
    fn lock(&self) -> CheckedMutexGuard<'_, Table> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `area_open`.
    pub(crate) fn open(
        &self,
        inner: &Inner,
        plugin: &Plugin,
        world: WorldHandle,
        spec: &AreaSpec,
    ) -> Result<u64> {
        if (spec.size as usize) < size_of::<AreaSpec>() {
            return Err(Error::invalid("the area spec is too small"));
        }
        if spec.flags & !(area_flag::SEED | area_flag::NO_STRUCTURES) != 0 {
            return Err(Error::invalid("unknown area flags"));
        }
        if spec.width == 0 || spec.depth == 0 {
            return Err(Error::invalid("an area has at least one chunk"));
        }
        if spec.width.max(spec.depth) > area_limits::MAX_SIDE {
            return Err(limit("an area has at most 32 chunks on a side"));
        }
        let inside = |low: i32, side: u32| {
            let high = low.checked_add_unsigned(side - 1);
            WORLD_CHUNKS.contains(&low) && high.is_some_and(|high| WORLD_CHUNKS.contains(&high))
        };
        if !inside(spec.x, spec.width) || !inside(spec.z, spec.depth) {
            return Err(Error::invalid("the area is outside the world"));
        }
        let server = inner.server().ok_or_else(Error::wrong_phase)?;
        let now = server.api().current_handle(world.index);
        if now.is_none_or(|now| now.generation != world.generation) {
            return Err(Error::not_found("the world handle is stale"));
        }
        let source = self.lock().sources.get(&world.index).map(Arc::clone);
        let source = source.ok_or_else(|| Error::not_found("the world is not loaded"))?;
        let seed = (spec.flags & area_flag::SEED != 0)
            .then_some(spec.seed)
            .filter(|&seed| seed != source.seed());
        let tables = seed.or_else(|| source.own_tables().then(|| source.seed()));
        let area = source.open(&AreaRequest {
            min: [spec.x, spec.z],
            size: [spec.width, spec.depth],
            seed,
            structures: spec.flags & area_flag::NO_STRUCTURES == 0,
            plugin: plugin.id(),
        })?;
        let entry = Entry {
            plugin: plugin.abi_id,
            world: world.index,
            source,
            chunks: spec.width * spec.depth,
            tables,
            state: State::Idle(area),
        };
        let mut table = self.lock();
        // Under the lock: what ends the areas of a plugin or a world runs after either is set, so
        // none gets in behind it, also not from a thread the plugin left running.
        let runs =
            plugin.enabled.load(Ordering::SeqCst) && !plugin.disabling.load(Ordering::SeqCst);
        if crate::api::calling_build_stopped() || !runs {
            return Err(Error::code(status::DISABLED));
        }
        let loaded = table.sources.get(&world.index);
        if !loaded.is_some_and(|now| Arc::ptr_eq(now, &entry.source)) {
            return Err(Error::not_found("the world was unloaded"));
        }
        table.check_limits(&entry)?;
        table.last += 1;
        let handle = table.last;
        table.open.insert(handle, entry);
        Ok(handle)
    }

    /// `area_generate`.
    pub(crate) fn generate(
        &self,
        plugin: PluginId,
        handle: u64,
        max_ms: u32,
    ) -> Result<AreaProgress> {
        if !(1..=area_limits::MAX_MILLIS).contains(&max_ms) {
            return Err(Error::invalid("an area works 1 to 1000 ms per call"));
        }
        let until = now() + Duration::from_millis(max_ms.into());
        let before = {
            let table = self.lock();
            let entry = table.entry(plugin, handle)?;
            let before = match &entry.state {
                State::Finished(area) => return Ok(progress(area.progress())),
                State::Idle(area) => area.progress(),
                State::Working(_) => return Err(busy()),
                State::Failed => return Err(failed()),
            };
            // A step's call into the plugin that runs here would be refused and fail it, and one
            // into another plugin could wait for its lock while that waits for this one's.
            if entry.source.calls_plugins() && crate::crash::in_plugin_call() {
                return Err(Error::new(
                    status::WRONG_OWNER,
                    "this world's generation calls plugins: generate its areas on a thread of \
                     your own, not in a plugin callback",
                ));
            }
            before
        };
        let Some(place) = self.place(until) else {
            return Ok(progress(before));
        };
        let Taken {
            mut area,
            stop,
            world,
            source,
            ending,
        } = self.take(plugin, handle)?;
        let worked = catch_unwind(AssertUnwindSafe(|| {
            loop {
                area.advance()?;
                let (done, total) = area.progress();
                if done == total || stop.load(Ordering::Acquire) || now() >= until {
                    return Ok((done, total));
                }
            }
        }));
        drop(place);
        let (state, result) = match worked {
            Ok(Ok(now)) if now.0 == now.1 => (State::Finished(Arc::from(area)), Ok(progress(now))),
            Ok(Ok(now)) => (State::Idle(area), Ok(progress(now))),
            Ok(Err(e)) => {
                drop(area);
                (State::Failed, Err(e))
            }
            Err(panic) => {
                let why = panic
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| panic.downcast_ref::<&str>().copied())
                    .unwrap_or("no message");
                log::error!("Generating an area panicked: {why}; the area failed");
                // It may be half a step: what its own drop does is not to be trusted either.
                let _ = catch_unwind(AssertUnwindSafe(|| drop(area)));
                (State::Failed, Err(failed()))
            }
        };
        let result = if let Some(area) = self.put(handle, state) {
            drop(area);
            self.closed(world, &*source);
            Err(released())
        } else {
            result
        };
        // The unloading world waits until nothing of its generator is held here.
        drop(source);
        drop(ending);
        result
    }

    /// A finished area to read.
    pub(crate) fn finished(&self, plugin: PluginId, handle: u64) -> Result<Arc<dyn Area>> {
        match &self.lock().entry(plugin, handle)?.state {
            State::Finished(area) => Ok(Arc::clone(area)),
            State::Idle(_) => Err(Error::new(
                status::WRONG_PHASE,
                "the area is not finished: call area_generate until it is",
            )),
            State::Working(_) => Err(busy()),
            State::Failed => Err(failed()),
        }
    }

    /// `area_release`.
    pub(crate) fn release(&self, plugin: PluginId, handle: u64) -> Result<()> {
        let mut table = self.lock();
        table.entry(plugin, handle)?;
        let entry = table.open.remove(&handle);
        drop(table);
        self.end(entry.into_iter().collect());
        Ok(())
    }

    /// Frees the areas of a plugin that is disabled.
    pub(crate) fn drop_plugin(&self, plugin: PluginId) {
        let gone = |entry: &Entry| entry.plugin == plugin;
        let ended = self.lock().remove(gone);
        self.end(ended);
    }

    /// A place among the calls that work, by `until` at the latest.
    fn place(&self, until: Instant) -> Option<Place<'_>> {
        let (number, granted) = {
            let mut table = self.lock();
            let places = &mut table.places;
            if places.free > 0 {
                places.free -= 1;
                return Some(Place(self));
            }
            // Room for the one place it is sent, so the sender never waits.
            let (grant, granted) = sync_channel(1);
            places.last += 1;
            places.waiting.push_back((places.last, grant));
            (places.last, granted)
        };
        // The caller may own a world, which other threads get meanwhile.
        let in_time = owner_wait(Wait::Receive, || match granted.try_recv() {
            Ok(()) => Some(true),
            Err(_) => (now() >= until).then_some(false),
        });
        if in_time {
            return Some(Place(self));
        }
        self.lock().places.waiting.retain(|(n, _)| *n != number);
        // Sent between the end of the wait and the lock.
        granted.try_recv().is_ok().then(|| Place(self))
    }

    /// Takes an area out of the table to work on it.
    fn take(&self, plugin: PluginId, handle: u64) -> Result<Taken> {
        let mut table = self.lock();
        let entry = table.entry_mut(plugin, handle)?;
        let (ending, ended) = sync_channel(0);
        let stop = Arc::<AtomicBool>::default();
        let working = State::Working(Working {
            stop: Arc::clone(&stop),
            ended,
        });
        match std::mem::replace(&mut entry.state, working) {
            State::Idle(area) => Ok(Taken {
                area,
                stop,
                world: entry.world,
                source: Arc::clone(&entry.source),
                ending,
            }),
            other => {
                // Another call was faster while this one waited for its place.
                let e = match &other {
                    State::Failed => failed(),
                    _ => busy(),
                };
                entry.state = other;
                Err(e)
            }
        }
    }

    /// Puts an area back after the work on it; gives it back when it was released meanwhile.
    fn put(&self, handle: u64, state: State) -> Option<State> {
        match self.lock().open.get_mut(&handle) {
            Some(entry) => {
                entry.state = state;
                None
            }
            None => Some(state),
        }
    }

    /// Ends areas already out of the table: frees them and stops the calls working on the others,
    /// which free them after their step. Returns what those calls then disconnect.
    fn end(&self, entries: Vec<Entry>) -> Vec<Receiver<()>> {
        let mut working = Vec::new();
        for entry in entries {
            if let State::Working(work) = entry.state {
                work.stop.store(true, Ordering::Release);
                working.push(work.ended);
            } else {
                drop(entry.state);
                self.closed(entry.world, &*entry.source);
            }
        }
        working
    }

    /// An area of `world` was freed: tells its generator when it was the last one.
    fn closed(&self, world: u32, source: &dyn AreaSource) {
        let last = {
            let table = self.lock();
            table.open.values().all(|entry| entry.world != world)
        };
        if last {
            source.all_closed();
        }
    }
}

impl Table {
    /// The open area `handle` of `plugin`.
    fn entry(&self, plugin: PluginId, handle: u64) -> Result<&Entry> {
        let entry = self.open.get(&handle);
        entry.filter(|e| e.plugin == plugin).ok_or_else(released)
    }

    fn entry_mut(&mut self, plugin: PluginId, handle: u64) -> Result<&mut Entry> {
        let entry = self.open.get_mut(&handle);
        entry.filter(|e| e.plugin == plugin).ok_or_else(released)
    }

    fn remove(&mut self, gone: impl Fn(&Entry) -> bool) -> Vec<Entry> {
        let entries = self.open.extract_if(|_, entry| gone(entry));
        entries.map(|(_, entry)| entry).collect()
    }

    /// Whether `new` may open besides the areas there are ([`area_limits`]).
    fn check_limits(&self, new: &Entry) -> Result<()> {
        let own = || self.open.values().filter(|e| e.plugin == new.plugin);
        if own().count() >= area_limits::MAX_OPEN as usize {
            return Err(limit("a plugin has at most 64 open areas"));
        }
        if own().map(|e| e.chunks).sum::<u32>() + new.chunks > area_limits::MAX_CHUNKS {
            return Err(limit("a plugin's areas have at most 2048 chunks"));
        }
        let all = self.open.values().map(|e| e.chunks).sum::<u32>();
        if all + new.chunks > area_limits::MAX_SERVER_CHUNKS {
            return Err(limit("the server's areas have at most 4096 chunks"));
        }
        let Some(seed) = new.tables else {
            return Ok(());
        };
        let mut seeds: Vec<(u32, i64)> = vec![(new.world, seed)];
        for entry in self.open.values() {
            if let Some(seed) = entry.tables
                && !seeds.contains(&(entry.world, seed))
            {
                seeds.push((entry.world, seed));
            }
        }
        if seeds.len() > area_limits::MAX_SERVER_SEEDS as usize {
            return Err(limit("the server's areas have at most 2 other seeds"));
        }
        Ok(())
    }
}

/// The records of [`Area::updates`].
pub(crate) fn records(updates: [Vec<BlockPos>; 3]) -> Vec<AreaUpdate> {
    let kinds = [
        area_update::MARK,
        area_update::BLOCK_TICK,
        area_update::FLUID_TICK,
    ];
    let record = |kind| {
        move |pos| AreaUpdate {
            size: abi::size_of::<AreaUpdate>(),
            kind,
            pos,
        }
    };
    let of = kinds.into_iter().zip(updates);
    of.flat_map(|(kind, at)| at.into_iter().map(record(kind)))
        .collect()
}

fn progress((done, total): (u32, u32)) -> AreaProgress {
    AreaProgress {
        size: abi::size_of::<AreaProgress>(),
        done,
        total,
    }
}

fn limit(what: &'static str) -> Error {
    Error::new(status::LIMIT, what)
}

fn busy() -> Error {
    Error::new(status::WRONG_PHASE, "another thread works on the area")
}

fn failed() -> Error {
    Error::new(status::ERROR, "the area failed: release it")
}

fn released() -> Error {
    Error::not_found("no such area: it was released, or its world unloaded")
}

impl PluginHost {
    /// Lets plugins open areas of the world with index `world`, from when it is loaded until
    /// [`Self::close_areas`].
    pub fn set_area_source(&self, world: u32, source: Arc<dyn AreaSource>) {
        let old = self.inner.areas.lock().sources.insert(world, source);
        drop(old);
    }

    /// The world with index `world` unloads: frees its areas, before its generator stops. A call
    /// that works on one ends after its step, for which this waits a moment.
    pub fn close_areas(&self, world: u32) {
        let areas = &self.inner.areas;
        let (source, entries) = {
            let mut table = areas.lock();
            let source = table.sources.remove(&world);
            (source, table.remove(|entry| entry.world == world))
        };
        let until = now() + UNLOAD_WAIT;
        for ended in areas.end(entries) {
            let in_time = owner_wait(Wait::Receive, || match ended.try_recv() {
                Ok(()) | Err(TryRecvError::Disconnected) => Some(true),
                Err(TryRecvError::Empty) => (now() >= until).then_some(false),
            });
            if !in_time {
                log::warn!(
                    "A plugin still generates an area of a world that unloads; the world does \
                     not wait for it any longer"
                );
                break;
            }
        }
        drop(source);
    }

    /// Lets at most `places` calls generate areas at the same time (at least one), instead of
    /// one. Before the first call.
    pub fn set_area_places(&self, places: usize) {
        self.inner.areas.lock().places.free = places.max(1);
    }
}

#[cfg(test)]
#[path = "areas_tests.rs"]
mod tests;
