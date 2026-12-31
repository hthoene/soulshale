//! Removals, undos and lists of places a plugin does not wait for (`trim.begin_remove_chosen`,
//! `begin_restore`, `begin_places`): one after another on a thread of the server's own, which holds no
//! plugin's lock while it waits for a world. The thread is there only while there are jobs.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Mutex;

use soulshale_abi::status;
use soulshale_abi::trim::trim_keep;
use soulshale_base::ChunkPos;
use soulshale_plugin_bridge::{PlacesRect, TrimPorts, TrimTo};
use soulshale_plugin_host::api::{Error, Result};
use soulshale_plugin_host::{TrimEnd, TrimPlaces, TrimPlacesReply, TrimReply};

use super::{io_error, lock};
use crate::frame::Frame;
use crate::world::WorldId;

/// The most jobs of a plugin that wait.
const MAX_WAITING: usize = 4;

/// The most areas [`Task::Places`] answers with: the plugin gets them in one call.
pub(super) const MAX_AREAS: usize = 1 << 16;

/// What a job that changes the world does.
pub(super) enum Work {
    /// Removes chunks, each named once.
    Remove {
        /// The trim they go to.
        to: TrimTo,
        /// The chunks, of any regions.
        chunks: Vec<ChunkPos>,
    },
    /// Puts back a trim.
    Restore {
        /// The trim.
        run: String,
    },
}

impl Work {
    /// The trim it names; none for a new one.
    fn run(&self) -> Option<&str> {
        match self {
            Work::Remove {
                to: TrimTo::Run(run),
                ..
            }
            | Work::Restore { run } => Some(run),
            Work::Remove { .. } => None,
        }
    }
}

/// A job with who hears its end.
pub(super) enum Task {
    /// Changes the world.
    Change(Work, TrimReply),
    /// Lists the places of [`TrimPorts::places`] that touch a rectangle.
    Places {
        /// The rectangle.
        rect: PlacesRect,
        /// Around the places of players.
        protect_radius: i32,
        /// Around the spawns.
        spawn_radius: i32,
        /// Gets them.
        reply: TrimPlacesReply,
    },
}

struct Job {
    plugin: String,
    /// The UUID of its world, which may be unloaded or loaded again before the job begins.
    uuid: String,
    task: Task,
}

impl Job {
    /// Ends it before it changed anything: the server stops.
    fn drop_unbegun(self) {
        match self.task {
            Task::Change(_, reply) => reply(TrimEnd {
                gone: true,
                ..TrimEnd::default()
            }),
            Task::Places { reply, .. } => reply(Err(Error::wrong_phase())),
        }
    }

    /// The trim it names.
    fn run(&self) -> Option<&str> {
        match &self.task {
            Task::Change(work, _) => work.run(),
            Task::Places { .. } => None,
        }
    }
}

#[derive(Default)]
struct State {
    waiting: VecDeque<Job>,
    /// The world the job that runs changes.
    running: Option<WorldId>,
    /// The thread is there and takes what waits.
    thread: bool,
}

/// The jobs of the server.
#[derive(Default)]
pub(super) struct Jobs(Mutex<State>);

impl Jobs {
    /// Whether a job runs in `world`, or one that names its trim `run` waits.
    pub(super) fn uses(&self, world: WorldId, run: &str) -> bool {
        let state = lock(&self.0);
        state.running == Some(world) || state.waiting.iter().any(|job| job.run() == Some(run))
    }

    /// Ends the jobs that wait. The one that runs ends by itself: its world is closed.
    pub(super) fn drop_waiting(&self) {
        let waiting = std::mem::take(&mut lock(&self.0).waiting);
        waiting.into_iter().for_each(Job::drop_unbegun);
    }

    /// The next job; `None` ends the thread.
    fn next(&self) -> Option<Job> {
        let mut state = lock(&self.0);
        state.running = None;
        let next = state.waiting.pop_front();
        state.thread = next.is_some();
        next
    }
}

impl Frame {
    /// Lets `plugin`'s job wait for its turn; its reply gets the end unless this fails.
    pub(super) fn begin_trim_job(&self, plugin: &str, uuid: String, task: Task) -> Result<()> {
        let trims = &self.operator.trim;
        let job = Job {
            plugin: plugin.to_owned(),
            uuid,
            task,
        };
        let mut state = lock(&trims.jobs.0);
        // Under the lock: what waits when the server stops is dropped under it afterwards.
        if trims.stopping() {
            return Err(Error::wrong_phase());
        }
        let waiting = state.waiting.iter().filter(|j| j.plugin == plugin).count();
        if waiting >= MAX_WAITING {
            return Err(Error::new(
                status::LIMIT,
                "4 trim jobs of the plugin wait already",
            ));
        }
        if !state.thread {
            let frame = self.shared();
            soulshale_platform::thread::named("trim-jobs".to_owned())
                .spawn(move || frame.run_trim_jobs())
                .map_err(|e| io_error(&e))?;
            state.thread = true;
        }
        state.waiting.push_back(job);
        Ok(())
    }

    fn run_trim_jobs(&self) {
        let trims = &self.operator.trim;
        while let Some(job) = trims.jobs.next() {
            if trims.stopping() {
                job.drop_unbegun();
                continue;
            }
            let Job { plugin, uuid, task } = job;
            let (work, reply) = match task {
                Task::Change(work, reply) => (work, reply),
                Task::Places {
                    rect,
                    protect_radius,
                    spawn_radius,
                    reply,
                } => {
                    let list = || self.trim_places(&uuid, rect, protect_radius, spawn_radius);
                    let places = catch_unwind(AssertUnwindSafe(list));
                    reply(places.unwrap_or_else(|_| Err(failed_job())));
                    continue;
                }
            };
            let mut end = TrimEnd::default();
            let done = catch_unwind(AssertUnwindSafe(|| {
                self.run_trim_job(&plugin, &uuid, work, &mut end)
            }));
            let failed = match done {
                Ok(done) => done.err(),
                Err(_) => Some(failed_job()),
            };
            if let Some(e) = failed {
                let why = e.message().to_owned();
                log::warn!("A removal or undo of chunks begun by {plugin} ended early: {why}");
                end.failed = Some((e.code, why));
            }
            // Not in use any more when the plugin hears of it.
            lock(&trims.jobs.0).running = None;
            reply(end);
        }
    }

    /// The places of the world with this UUID that touch `rect`, all or none.
    fn trim_places(
        &self,
        uuid: &str,
        rect: PlacesRect,
        protect_radius: i32,
        spawn_radius: i32,
    ) -> Result<TrimPlaces> {
        let world = self.operator.trim.world_of(uuid);
        let world = world.ok_or_else(|| Error::not_found("the world is not loaded any more"))?;
        let told = &self.operator.trim.told;
        self.places_in(world, rect, protect_radius, spawn_radius, MAX_AREAS, told)
    }

    /// Runs a job that changes the world; `end` has what is done so far at any time.
    fn run_trim_job(&self, plugin: &str, uuid: &str, work: Work, end: &mut TrimEnd) -> Result<()> {
        if let Work::Remove { chunks, .. } = &work {
            end.results = vec![trim_keep::LOADED; chunks.len()];
        }
        if let Some(run) = work.run() {
            run.clone_into(&mut end.run);
        }
        let trims = &self.operator.trim;
        let world = {
            let mut state = lock(&trims.jobs.0);
            state.running = trims.world_of(uuid);
            state.running
        };
        let world = world.ok_or_else(|| Error::not_found("the world is not loaded any more"))?;
        match work {
            Work::Remove { to, chunks } => {
                if let TrimTo::New(meta) = to {
                    end.run = self.new_run(plugin, world, meta)?;
                }
                self.remove_regions(plugin, world, &chunks, end)
            }
            Work::Restore { run } => {
                let files = self.run_dir(plugin, world, &run)?.batches();
                self.restore_batches(plugin, world, files.map_err(|e| io_error(&e))?, end)
            }
        }
    }

    /// Removes `chunks` region by region, in the order each region is first named.
    fn remove_regions(
        &self,
        plugin: &str,
        world: WorldId,
        chunks: &[ChunkPos],
        end: &mut TrimEnd,
    ) -> Result<()> {
        for (region, places) in by_region(chunks) {
            let of_region: Vec<ChunkPos> = places.iter().map(|&at| chunks[at]).collect();
            let mut results = vec![trim_keep::LOADED; of_region.len()];
            let run = end.run.as_str();
            let done = self.remove_chosen(plugin, world, run, region, &of_region, &mut results)?;
            if done.gone != 0 {
                end.gone = true;
                return Ok(());
            }
            end.changed = end.changed.saturating_add(done.removed);
            for (at, result) in places.into_iter().zip(results) {
                end.results[at] = result;
            }
        }
        Ok(())
    }

    fn restore_batches(
        &self,
        plugin: &str,
        world: WorldId,
        files: Vec<PathBuf>,
        end: &mut TrimEnd,
    ) -> Result<()> {
        for file in files {
            let done = self.restore_batch(plugin, world, &end.run, &file)?;
            if done.gone != 0 {
                end.gone = true;
                return Ok(());
            }
            end.changed = end.changed.saturating_add(done.restored);
            end.present = end.present.saturating_add(done.present);
            end.damaged = end.damaged.saturating_add(done.damaged);
        }
        Ok(())
    }
}

/// The end of a job that panicked.
fn failed_job() -> Error {
    Error::new(status::ERROR, "the job failed in the server")
}

/// The places of `chunks` by region, in the order each region is first named.
fn by_region(chunks: &[ChunkPos]) -> Vec<((i32, i32), Vec<usize>)> {
    let mut index = soulshale_base::hash::FxHashMap::default();
    let mut out: Vec<((i32, i32), Vec<usize>)> = Vec::new();
    for (at, pos) in chunks.iter().enumerate() {
        let region = (pos.x >> 5, pos.z >> 5);
        let place = *index.entry(region).or_insert(out.len());
        if place == out.len() {
            out.push((region, Vec::new()));
        }
        out[place].1.push(at);
    }
    out
}
