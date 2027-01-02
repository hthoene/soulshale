//! Light updates after block changes, and the light neighbours keep because of a chunk that
//! loads or unloads: they read and write the chunks below full here and the full chunks
//! through the world.

use std::sync::Arc;

use soulshale_base::hash::{FxHashMap, FxHashSet};
use soulshale_base::{BlockPos, ChunkPos, jcast};
use soulshale_chunk::light::{ChunkLight, LightNibbles, kept_layers};
use soulshale_chunk::packet::SectionMask;
use soulshale_chunk::slots::{LightEngine, Neighbours};
use soulshale_chunk::{ChunkStatus, ProtoChunk};

use super::{ChunkSystem, LivePort, SystemDone};
use crate::chunks::LightChange;
use crate::chunks::levels::required_status;
use crate::chunks::relight_queue::{Relight, RelightQueue};

/// The fewest changed chunks a light update takes while most of the updates before it were
/// thrown away. Changed chunks lie close together where chunks are generated, so a large update
/// is one group whose light is thrown away when any chunk it writes gets busy or lit meanwhile,
/// which grows likelier the longer it runs: without the smaller updates, a fast generation
/// threw nearly every update away again for seconds while the queue grew, and the chunks around
/// the queued ones could not unload.
const MIN_RELIGHTS: usize = 32;

/// The most changed blocks one light update takes (but one chunk at least): four chunks with 16
/// sections replaced each, some ten milliseconds of work. More would need memory for all of
/// them at once and hold up whoever waits for the update.
const RELIGHT_BLOCKS: usize = 1 << 18;

/// The fewest changed blocks per chunk for which a large edit is updated in parts.
const PART_BLOCKS: usize = 512;

/// The most changed blocks of a light update that a worker below the tick threads' OS priority
/// may run: a few milliseconds of work.
const RELIGHT_BLOCKS_LOWERED: usize = 4096;

/// The most light updates of a backlog that run at once beside the ticks.
const MAX_RELIGHT_JOBS: usize = 4;

/// The most chunks of a tile of a backlog.
const MAX_TILE: usize = 1024;

/// What a light update in flight does for a chunk.
#[derive(Debug)]
pub(in crate::chunks) struct Running {
    /// The [`RelightQueue::since`] of its work.
    pub(super) since: u64,
    /// It is lit from the blocks alone.
    whole: bool,
}

/// The chunks with changes of a light update: the smallest rectangle around them.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Changed {
    min: ChunkPos,
    max: ChunkPos,
}

impl Changed {
    /// `None` without changes.
    fn of(changes: &[(ChunkPos, Relight)]) -> Option<Self> {
        let first = changes.first()?.0;
        let mut area = Changed {
            min: first,
            max: first,
        };
        for (pos, _) in changes {
            area.min = ChunkPos::new(area.min.x.min(pos.x), area.min.z.min(pos.z));
            area.max = ChunkPos::new(area.max.x.max(pos.x), area.max.z.max(pos.z));
        }
        Some(area)
    }

    /// The tile of `1 << side` chunks a side that holds `pos`.
    fn tile(pos: ChunkPos, side: u32) -> Self {
        let min = ChunkPos::new(pos.x >> side << side, pos.z >> side << side);
        let last = (1 << side) - 1;
        Changed {
            min,
            max: ChunkPos::new(min.x + last, min.z + last),
        }
    }

    fn chunks(&self) -> impl Iterator<Item = ChunkPos> + use<> {
        let (min, max) = (self.min, self.max);
        (min.z..=max.z).flat_map(move |z| (min.x..=max.x).map(move |x| ChunkPos::new(x, z)))
    }

    /// Whether a chunk next to one of these may be next to one of the others.
    fn near(&self, other: &Changed) -> bool {
        self.min.x - 2 <= other.max.x
            && other.min.x - 2 <= self.max.x
            && self.min.z - 2 <= other.max.z
            && other.min.z - 2 <= self.max.z
    }
}

/// The 3 × 3 area around `center`, x fastest.
pub(super) fn around(center: ChunkPos) -> impl Iterator<Item = ChunkPos> {
    (0..9).map(move |i: i32| ChunkPos::new(center.x + i % 3 - 1, center.z + i / 3 - 1))
}

/// The chunks with work. Those with changed blocks come first, as somebody may look at them, then
/// the whole chunks such changes wait for ([`waits_for_whole`]).
fn pending(queue: &RelightQueue) -> Vec<ChunkPos> {
    let mut pending: Vec<ChunkPos> = queue.chunks().collect();
    if queue.wholes() > 0 {
        let beside: FxHashSet<ChunkPos> = queue.changed().flat_map(around).collect();
        pending.sort_by_cached_key(|pos| (queue.is_whole(*pos), !beside.contains(pos)));
    }
    pending
}

/// Whether the next work of `center` are changed blocks in reach of light that is still to be
/// computed from the blocks alone: it may be wrong, and the update would carry it on.
fn waits_for_whole(queue: &RelightQueue, center: ChunkPos) -> bool {
    queue.wholes() > 0 && !queue.is_whole(center) && around(center).any(|pos| queue.is_whole(pos))
}

/// The light of `chunks` from the blocks of `area` alone, without those that have it already.
fn light_whole(
    engine: &dyn LightEngine,
    chunks: impl Iterator<Item = ChunkPos>,
    area: &Neighbours<'_>,
) -> Vec<(ChunkPos, ChunkLight)> {
    let Some(engine) = engine.light_from_blocks() else {
        return Vec::new();
    };
    chunks
        .filter_map(|pos| {
            // A chunk without light gets it from its light step.
            let chunk = area.get(pos).filter(|chunk| chunk.light_on)?;
            let light = engine.light_chunk(pos, area)?;
            (light != *chunk.chunk.light()).then_some((pos, light))
        })
        .collect()
}

impl ChunkSystem {
    /// The chunk at `pos` if it is lit (`InitializeLight` or later): below full here, full in
    /// the world.
    fn lit_chunk(&self, pos: ChunkPos, port: &impl LivePort) -> Option<Arc<ProtoChunk>> {
        match self.protos.get(&pos) {
            Some(holder) => holder
                .chunk
                .as_ref()
                .filter(|c| c.status >= ChunkStatus::InitializeLight)
                .cloned(),
            None => port.snapshot(pos),
        }
    }

    /// Whether the chunk at `pos` is lit and no job works on it.
    fn lit_and_free(&self, pos: ChunkPos, port: &impl LivePort) -> bool {
        match self.protos.get(&pos) {
            Some(holder) => {
                !holder.busy
                    && holder
                        .chunk
                        .meta()
                        .is_some_and(|c| c.status >= ChunkStatus::InitializeLight)
            }
            None => port.full(pos).is_some(),
        }
    }

    /// Marks the chunks of the 3 × 3 area around `center` whose blocks a light step or light
    /// update reads ([`super::ProtoHolder::light_read`]).
    pub(super) fn mark_light_read(&mut self, center: ChunkPos) {
        for pos in around(center) {
            if let Some(holder) = self.protos.get_mut(&pos) {
                holder.light_read = true;
            }
        }
    }

    /// Whether the light step of the chunk at `pos` ran: lit below full here, or full.
    fn light_done(&self, pos: ChunkPos, port: &impl LivePort) -> bool {
        match self.protos.get(&pos) {
            Some(holder) => holder.chunk.meta().is_some_and(|c| c.light_on),
            None => port.full(pos).is_some(),
        }
    }

    /// The chunk the light step of `pos` waits for: one two away that is still to be decorated.
    /// Its features write into the chunks next to `pos`, whose blocks the step reads. Lit after
    /// it, `pos` is lit from the final blocks; before it, the light there is computed again.
    ///
    /// Only chunks whose own level asks for their features count, never one at the border of the
    /// loaded area that nobody decorates, and those a pregeneration comes to soon
    /// ([`Self::expect_pregen`]). Features need no light, so no two chunks wait for each other. A
    /// chunk somebody waits for (a tick) is lit at once, and so is every chunk while a player is in
    /// the world: waiting would show the player the chunks later.
    pub(super) fn light_waits_for(
        &mut self,
        pos: ChunkPos,
        port: &impl LivePort,
    ) -> Option<ChunkPos> {
        if self.lights_at_once
            || !port.player_centers().is_empty()
            || self.is_wanted(pos, ChunkStatus::Light.reach())
            || self.protos.get(&pos).is_none_or(|holder| holder.urgent)
        {
            return None;
        }
        let ring = (-2..=2).flat_map(|dz: i32| {
            let step = if dz.abs() == 2 { 1 } else { 4 };
            (-2..=2).step_by(step).map(move |dx| (dx, dz))
        });
        let undecorated = ring
            .map(|(dx, dz)| ChunkPos::new(pos.x + dx, pos.z + dz))
            .find(|other| {
                self.protos.get(other).is_some_and(|holder| {
                    holder.status() < Some(ChunkStatus::Features)
                        && required_status(holder.level) >= Some(ChunkStatus::Features)
                })
            });
        if undecorated.is_some() || self.pregen_next.is_empty() {
            return undecorated;
        }
        // The ticket of a chunk decorates the chunks around it, two away from `pos` among them.
        let coming = around(pos).find(|at| self.pregen_next.contains(at))?;
        self.pregen_waits.insert(pos);
        Some(coming)
    }

    /// A pregeneration gives the chunk at `pos` its ticket soon: the light steps of the chunks
    /// next to it wait for that, until [`Self::pregen_comes`] or [`Self::end_pregen_waits`].
    pub(in crate::chunks) fn expect_pregen(&mut self, pos: ChunkPos) {
        self.pregen_next.insert(pos);
    }

    /// The chunk at `pos` got its ticket, or needs none any more: the chunks waiting for that
    /// check again.
    pub(in crate::chunks) fn pregen_comes(&mut self, pos: ChunkPos, port: &impl LivePort) {
        if self.pregen_next.remove(&pos) {
            self.wake_waiters(pos, port);
        }
    }

    /// The pregeneration gives no tickets for now, or a player is there: no chunk waits for it.
    pub(in crate::chunks) fn end_pregen_waits(&mut self, port: &impl LivePort) {
        self.pregen_next.clear();
        for pos in std::mem::take(&mut self.pregen_waits) {
            self.enqueue(pos, port);
        }
    }

    /// How many chunks wait for the tickets of a pregeneration.
    pub(in crate::chunks) fn pregen_waits(&self) -> usize {
        self.pregen_waits.len()
    }

    /// From now on no light step waits for features ([`Self::light_waits_for`]); those that do
    /// check again.
    #[cold]
    pub(super) fn light_at_once(&mut self, port: &impl LivePort) {
        if !std::mem::replace(&mut self.lights_at_once, true) {
            self.check_waiting_light(port);
        }
    }

    /// The first player came to the world, or the last one left: with a player no light step waits
    /// ([`Self::light_waits_for`]), so those that do check again.
    pub(super) fn note_players(&mut self, port: &impl LivePort) {
        let players = !port.player_centers().is_empty();
        if players {
            self.end_pregen_waits(port);
        }
        if !std::mem::replace(&mut self.had_players, players) && players {
            self.check_waiting_light(port);
        }
    }

    /// The level of `pos` may no longer ask for its features: chunks that wait for them, to decorate
    /// after it or to be lit ([`Self::light_waits_for`]), check again. The others stay parked, as
    /// they need the chunk itself: checked now, they would take a generation ticket and go on
    /// generating at the edge a player leaves behind.
    pub(super) fn features_dropped(&mut self, pos: ChunkPos, port: &impl LivePort) {
        if self.settings.vanilla_feature_order {
            self.wake(pos, port);
            return;
        }
        if self.lights_at_once || !port.player_centers().is_empty() {
            return;
        }
        let Some(mut waiters) = self.waiters.remove(&pos) else {
            return;
        };
        let lit_next: Vec<ChunkPos> = waiters
            .extract_if(.., |waiter| self.is_lit_next(*waiter))
            .collect();
        if !waiters.is_empty() {
            self.waiters.insert(pos, waiters);
        }
        for waiter in lit_next {
            self.enqueue(waiter, port);
        }
    }

    /// Whether the next step of the chunk is its light.
    fn is_lit_next(&self, pos: ChunkPos) -> bool {
        let holder = self.protos.get(&pos);
        holder.is_some_and(|h| h.status() == Some(ChunkStatus::InitializeLight))
    }

    /// The chunks whose light step waits for another chunk check again.
    #[cold]
    fn check_waiting_light(&mut self, port: &impl LivePort) {
        let waiting = self.waiters.values().flatten().copied();
        let lit_next = waiting.filter(|pos| self.is_lit_next(*pos));
        for pos in lit_next.collect::<Vec<_>>() {
            self.enqueue(pos, port);
        }
    }

    /// The light of a generated chunk was initialised: chunks around it that were lit before then
    /// (it is made again beside them, as it was never saved) carried theirs into the chunk it was,
    /// so its light step gathers it. Where all are new, none is lit before.
    pub(super) fn gather_light_of_before(&mut self, pos: ChunkPos, port: &impl LivePort) {
        if around(pos).any(|at| at != pos && self.light_done(at, port))
            && let Some(chunk) = self.protos.get_mut(&pos).and_then(|h| h.chunk.as_mut())
        {
            let light = Arc::make_mut(chunk).chunk.light_mut();
            light.set_gathers_lit_neighbours(true);
        }
    }

    /// Gives back the sky light sources the chunks around `center`, whose light step was just
    /// applied, keep for the light steps around them ([`soulshale_chunk::Chunk::sky_sources`]):
    /// those whose neighbours are all lit need them no more.
    pub(super) fn forget_kept_sources(&mut self, center: ChunkPos, port: &mut impl LivePort) {
        for pos in around(center) {
            let keeps = match self.protos.get(&pos) {
                Some(holder) => holder
                    .chunk
                    .meta()
                    .is_some_and(|c| c.chunk.sky_sources().get().is_some()),
                None => true,
            };
            if !keeps || !around(pos).all(|at| self.light_done(at, port)) {
                continue;
            }
            match self.protos.get_mut(&pos) {
                Some(holder) => {
                    if let Some(chunk) = holder.chunk.as_mut().and_then(Arc::get_mut) {
                        chunk.chunk.forget_sky_sources();
                    }
                }
                None => port.forget_sky_sources(pos),
            }
        }
    }

    /// Starts the light update for the blocks changed since the last one, as one job: at most
    /// `max_relights` chunks (fewer while updates are thrown away, see [`MIN_RELIGHTS`]), the
    /// rest follows when it is applied.
    ///
    /// While more changes wait than one update takes ([`RELIGHT_BLOCKS`], after a very large
    /// edit), they are split into tiles of chunks, and several tiles are updated at once. The
    /// tiles in flight keep two unchanged chunks between them: an update reads and writes the
    /// chunks next to the changed ones, so those of different tiles never share a chunk.
    ///
    /// Chunks to light from the blocks alone ([`RelightQueue::add_whole`]) get updates of their
    /// own, and changed blocks beside them wait for those. From then on until nothing is left all
    /// updates are such parts: the light around a change may be that of the blocks after it already.
    pub(in crate::chunks) fn start_relights(&mut self, port: &mut impl LivePort) {
        let queue = port.relight_queue();
        if queue.is_empty() {
            self.light_parts &= !self.relight_jobs.is_empty();
            return;
        }
        let max = self.settings.max_relights.min(self.relight_cap).max(1);
        // A few changes in each of many chunks cost less in one update than in parts.
        self.light_parts |= queue.wholes() > 0
            || queue.blocks() > RELIGHT_BLOCKS && queue.blocks() / queue.len() >= PART_BLOCKS;
        if !self.light_parts || queue.blocks() <= RELIGHT_BLOCKS {
            if self.relight_jobs.is_empty() {
                let pending = pending(queue);
                self.start_relight(pending, max, port);
            }
            return;
        }
        let workers = self.slots.executor.parallelism();
        let jobs = if self.light_waited {
            workers.max(1)
        } else {
            (workers / 2).clamp(1, MAX_RELIGHT_JOBS)
        };
        if self.relight_jobs.len() >= jobs {
            return;
        }
        // The side of a tile whose changes make about one job, as a power of two.
        let per_chunk = (queue.blocks() / queue.len()).max(1);
        let side = (RELIGHT_BLOCKS / per_chunk)
            .clamp(1, max.min(MAX_TILE))
            .ilog2()
            / 2;
        let pending = pending(queue);
        let mut tried = FxHashSet::default();
        for pos in pending {
            let tile = Changed::tile(pos, side);
            if !tried.insert(tile.min) || self.relight_jobs.iter().any(|job| job.near(&tile)) {
                continue;
            }
            let queue = port.relight_queue();
            let chunks = tile.chunks().filter(|&pos| queue.contains(pos)).collect();
            self.start_relight(chunks, max, port);
            if self.relight_jobs.len() >= jobs {
                break;
            }
        }
    }

    /// Starts one light update for those of the `pending` chunks that can be updated now, at
    /// most `max` and, of a large edit, [`RELIGHT_BLOCKS`] changes (but one chunk at least). A
    /// chunk waits while a job writes one of the chunks its light can reach.
    ///
    /// Which light layers a chunk keeps depends on the chunks around it. A part of a large edit
    /// gets the chunks around those it writes too: else the chunks between two parts would keep
    /// layers that go when one update lights them together.
    fn start_relight(&mut self, pending: Vec<ChunkPos>, max: usize, port: &mut impl LivePort) {
        let mut changes = Vec::new();
        let mut count = 0;
        let mut read: Vec<Arc<ProtoChunk>> = Vec::new();
        let mut in_read = FxHashSet::default();
        // One update has whole chunks or changes, not both.
        let mut whole = None;
        for center in pending {
            if changes.len() >= max {
                break;
            }
            let lit = match self.protos.get(&center) {
                Some(holder) => holder
                    .status()
                    .is_some_and(|status| status >= ChunkStatus::InitializeLight),
                None => port.full(center).is_some(),
            };
            if !lit {
                // Unloaded: its light was saved as it was.
                while port.relight_queue().take(center).is_some() {}
                self.awaited_light.remove(&(center, false));
                self.awaited_light.remove(&(center, true));
                self.wake(center, port);
                continue;
            }
            let queue = port.relight_queue();
            let is_whole = queue.is_whole(center);
            if whole.is_some_and(|whole| whole != is_whole) || waits_for_whole(queue, center) {
                continue;
            }
            // A job writes the chunks around it or reads their blocks for its light: wait.
            // Light steps further away only add light their own blocks give (`Lit`).
            let busy = |pos: ChunkPos| {
                let holder = self.protos.get(&pos);
                holder.is_some_and(|h| !h.chunk.is_empty() && h.busy)
            };
            // The chunks two away tell which layers those beside a whole chunk keep.
            let busy =
                around(center).any(busy) || is_whole && around(center).flat_map(around).any(busy);
            if busy {
                continue;
            }
            if self.light_parts
                && count > 0
                && count + port.relight_queue().next_weight(center) > RELIGHT_BLOCKS
            {
                break;
            }
            for pos in around(center) {
                let chunk = match self.protos.get(&pos) {
                    Some(holder) => holder.chunk.as_ref().cloned(),
                    None => port.snapshot(pos),
                };
                if let Some(chunk) = chunk
                    && in_read.insert(pos)
                {
                    read.push(chunk);
                }
            }
            let queue = port.relight_queue();
            let since = queue.since(center).unwrap_or(queue.round);
            if let Some(relight) = queue.take(center) {
                whole = Some(is_whole);
                self.relighting.insert(
                    center,
                    Running {
                        since,
                        whole: is_whole,
                    },
                );
                count += relight.weight();
                changes.push((center, relight));
                self.mark_light_read(center);
            }
        }
        let Some(job) = Changed::of(&changes) else {
            return;
        };
        let part = self.light_parts;
        if part {
            let inner: Vec<ChunkPos> = in_read.iter().copied().collect();
            for pos in inner.into_iter().flat_map(around) {
                if in_read.insert(pos) && self.lit_and_free(pos, port) {
                    read.extend(self.lit_chunk(pos, port));
                }
            }
        }
        self.relight_jobs.push(job);
        let light = Arc::clone(&self.slots.light);
        let tx = self.done_tx.clone();
        let job = Box::new(move || {
            let start = soulshale_platform::time::now();
            let mut read = read;
            let area = Neighbours::new(&mut read);
            let light = if whole == Some(true) {
                light_whole(&*light, changes.iter().map(|(pos, _)| *pos), &area)
            } else {
                let mut blocks: Vec<BlockPos> = Vec::with_capacity(count);
                for (_, relight) in &changes {
                    if let Relight::Changes(changed) = relight {
                        changed.copy_to(&mut blocks);
                    }
                }
                if part {
                    light.relight_part(&blocks, &area)
                } else {
                    light.relight(&blocks, &area)
                }
            };
            tx.send(SystemDone::Relit {
                changes,
                read,
                light,
                took: start.elapsed(),
            });
        });
        // On a busy host a worker at the lowered priority may hold a long job for minutes.
        let executor = &self.slots.executor;
        if count > RELIGHT_BLOCKS_LOWERED || !self.awaited_light.is_empty() {
            executor.spawn_awaited(crate::chunks::order::SOON, job);
        } else {
            executor.spawn(crate::chunks::order::SOON, job);
        }
    }

    /// The light update of `changes` is done.
    pub(super) fn relight_ended(&mut self, changes: &[(ChunkPos, Relight)]) {
        for (center, _) in changes {
            if let Some(run) = self.relighting.remove(center) {
                self.just_relit.insert(*center, run.since);
            }
        }
        let ended = Changed::of(changes);
        self.relight_jobs.retain(|job| Some(job) != ended.as_ref());
    }

    /// The owner starts (`true`) or stops (`false`) waiting for the light: meanwhile as many
    /// updates run at once as there are workers.
    pub(in crate::chunks) fn wait_for_light(&mut self, waits: bool) {
        self.light_waited = waits;
    }

    /// Notes the changes whose light is still to be applied: those queued in `queue` and those
    /// of the running updates. [`ChunkSystem::awaited_light_applied`] tells when they are, however
    /// many new ones come meanwhile.
    pub(in crate::chunks) fn await_light(&mut self, queue: &RelightQueue) {
        self.awaited_light.clear();
        let running = self.relighting.iter().map(|(&pos, run)| (pos, run.whole));
        let whole = queue.chunks().filter(|&pos| queue.is_whole(pos));
        let queued = queue.changed().map(|pos| (pos, false));
        for work in running.chain(queued).chain(whole.map(|pos| (pos, true))) {
            *self.awaited_light.entry(work).or_default() += 1;
        }
    }

    /// Nobody waits any more for the light noted by [`ChunkSystem::await_light`].
    pub(in crate::chunks) fn forget_awaited_light(&mut self) {
        self.awaited_light.clear();
    }

    /// Whether the light of all changes noted by [`ChunkSystem::await_light`] is applied.
    pub(in crate::chunks) fn awaited_light_applied(&self) -> bool {
        self.awaited_light.is_empty()
    }

    /// Whether light noted by [`ChunkSystem::await_light`] may still change the light of `pos`.
    pub(in crate::chunks) fn awaited_light_reaches(&self, pos: ChunkPos) -> bool {
        !self.awaited_light.is_empty()
            && around(pos).any(|center| {
                [false, true].map(|whole| self.awaited_light.contains_key(&(center, whole)))
                    != [false; 2]
            })
    }

    /// The update of `center`, as a `whole` chunk or of its changes, is applied, or queued `again`
    /// together with what is queued of the same kind.
    fn light_applied(&mut self, center: ChunkPos, whole: bool, again: bool) {
        let work = (center, whole);
        if let Some(left) = self.awaited_light.get_mut(&work)
            && (*left > 1 || !again)
        {
            *left -= 1;
            if *left == 0 {
                self.awaited_light.remove(&work);
            }
        }
    }

    /// Applies a light update, except where the light of a chunk it writes changed since the
    /// update read it (initial light of a neighbour arrived) or a job writes it now: the changes
    /// whose light reaches such a chunk are queued again. `read` is sorted by position (the
    /// job's [`Neighbours`]).
    ///
    /// The light of a changed block reaches at most the chunks next to its own, so changed
    /// chunks whose 3 × 3 areas share no chunk are independent: each group of overlapping areas
    /// computes the same light in a job of its own as together with the others, and is applied
    /// or queued again on its own.
    pub(super) fn apply_relit(
        &mut self,
        changes: Vec<(ChunkPos, Relight)>,
        read: Vec<Arc<ProtoChunk>>,
        mut light: Vec<(ChunkPos, ChunkLight)>,
        port: &mut impl LivePort,
    ) {
        let mut groups = RelightGroups::new(changes.iter().map(|(center, _)| *center));
        let mut conflict = vec![false; changes.len()];
        // A written chunk outside every area (not expected): nothing can be applied alone.
        let mut stray = false;
        for (pos, _) in &light {
            let before = read
                .binary_search_by_key(pos, |chunk| chunk.pos)
                .ok()
                .map(|index| &read[index]);
            let (exists, now) = if let Some(holder) = self.protos.get(pos) {
                (
                    true,
                    holder.chunk.as_ref().filter(|_| !holder.busy).cloned(),
                )
            } else {
                let now = port.snapshot(*pos);
                (now.is_some(), now)
            };
            let unchanged = match (now, before) {
                (Some(now), Some(before)) => {
                    Arc::ptr_eq(&now, before) || now.chunk.light() == before.chunk.light()
                }
                // Unloaded meanwhile: nothing to write.
                (None, _) => !exists,
                (Some(_), None) => false,
            };
            if !unchanged {
                match groups.of(*pos) {
                    Some(group) => conflict[group] = true,
                    None => stray = true,
                }
            }
        }
        for (index, (center, _)) in changes.iter().enumerate().filter(|(_, c)| c.1.is_whole()) {
            // A light step beside it merged its light into the one replaced now, where that may
            // have hidden it, or a chunk beside it came or went.
            let lit = |chunk: &ProtoChunk| {
                (chunk.status >= ChunkStatus::InitializeLight).then_some(chunk.light_on)
            };
            let changed = around(*center).any(|pos| {
                let before = read.binary_search_by_key(&pos, |chunk| chunk.pos);
                let before = before.ok().and_then(|index| lit(&read[index]));
                before != self.lit_chunk(pos, port).and_then(|chunk| lit(&chunk))
            });
            if changed {
                conflict[groups.root(index)] = true;
            }
        }
        // The snapshots share the chunks with the holders: gone before the light is written,
        // `Arc::make_mut` below copies no chunk that only the holder holds.
        drop(read);
        let discarded = |groups: &mut RelightGroups, center: ChunkPos| {
            stray || groups.of(center).is_some_and(|group| conflict[group])
        };
        let computed = changes.len();
        self.relights.computed += computed as u64;
        let mut thrown = 0;
        for (center, relight) in changes {
            let again = discarded(&mut groups, center);
            self.light_applied(center, relight.is_whole(), again);
            if again {
                thrown += 1;
                let since = self.just_relit.get(&center).copied().unwrap_or(0);
                port.relight_queue().give_back(center, relight, since);
            }
        }
        self.relights.discarded += thrown as u64;
        self.relight_cap = if thrown * 2 > computed {
            (computed / 2).max(MIN_RELIGHTS)
        } else if thrown == 0 {
            self.relight_cap.saturating_mul(2)
        } else {
            self.relight_cap
        };
        light.retain(|(pos, _)| !discarded(&mut groups, *pos));
        // The sections next to changed borders in the chunks around (`aroundAndAtBlockPos`).
        let mut around: FxHashMap<ChunkPos, LightChange> = FxHashMap::default();
        for (pos, mut light) in light {
            let current = match self.protos.get(&pos) {
                Some(holder) => holder.chunk.as_ref().cloned(),
                None => port.snapshot(pos),
            };
            let Some(current) = current else {
                continue;
            };
            if !current.light_on {
                // Sky layers an unlit chunk does not have yet start as copies of the light
                // above, whatever its blocks there: its light step computes them, with the
                // sources of the lit chunks around.
                for (layer, now) in light.sky_mut().iter_mut().zip(current.chunk.light().sky()) {
                    if *now == LightNibbles::Absent {
                        *layer = LightNibbles::Absent;
                    }
                }
            }
            let mut change = LightChange::between(current.chunk.light(), &light);
            let mut own = LightChange::default();
            change.affected(current.chunk.light(), &light, |dx, dz, sky, index| {
                let target = if dx == 0 && dz == 0 {
                    &mut own
                } else {
                    around
                        .entry(ChunkPos::new(pos.x + dx, pos.z + dz))
                        .or_default()
                };
                if sky {
                    target.sky.set(index);
                } else {
                    target.block.set(index);
                }
            });
            change.add(&own);
            drop(current);
            let Some(holder) = self.protos.get_mut(&pos) else {
                port.set_light(pos, light, Some(&change));
                continue;
            };
            let Some(current) = holder.chunk.as_mut() else {
                continue;
            };
            if change.is_empty() {
                // Only the sky light sources' state or the kept layers changed: no light
                // update to send; new layers go out with the chunk's next save.
                let layers = !current.chunk.light().same_layers(&light);
                if *current.chunk.light() != light {
                    *Arc::make_mut(current).chunk.light_mut() = light;
                }
                if layers {
                    holder.touch(pos, port);
                }
                continue;
            }
            *Arc::make_mut(current).chunk.light_mut() = light;
            holder.touch(pos, port);
        }
        for (pos, change) in around {
            if !self.protos.contains_key(&pos) && port.full(pos).is_some() {
                port.note_light(pos, &change);
            }
        }
    }

    /// Light the neighbours of an unloaded chunk only kept because of it is gone, as in
    /// Vanilla's light engine ([`soulshale_chunk::light::forget_unkept_light`]). Like Vanilla,
    /// clients are not told; they see it when the chunk is sent again.
    pub(in crate::chunks) fn forget_unkept_light(
        &mut self,
        unloaded: &Arc<ProtoChunk>,
        port: &mut impl LivePort,
    ) {
        if unloaded.status < ChunkStatus::InitializeLight {
            return;
        }
        let pos = unloaded.pos;
        let kept = self.kept_around(pos, Some(&unloaded.chunk), port);
        for center in around(pos) {
            if center == pos || !self.lit_and_free(center, port) {
                continue;
            }
            let lost = kept_only_by_middle(&kept, pos, center);
            if lost.is_empty() {
                continue;
            }
            let Some(mut light) = self.light_of(center, port) else {
                continue;
            };
            if !soulshale_chunk::light::forget_unkept_light(&mut light, &lost) {
                continue;
            }
            if self.protos.contains_key(&center) {
                self.put_light(center, light, port);
            } else {
                port.set_light(center, light, None);
            }
        }
    }

    /// The light the neighbours of a loaded chunk keep again because of it, as in Vanilla's
    /// light engine ([`soulshale_chunk::light::restore_kept_light`]): like Vanilla, clients get
    /// the created sections.
    pub(super) fn restore_kept_light(&mut self, pos: ChunkPos, port: &mut impl LivePort) {
        let kept = self.kept_around(pos, None, port);
        for center in around(pos) {
            if center == pos || !self.lit_and_free(center, port) {
                continue;
            }
            let restored = kept_only_by_middle(&kept, pos, center);
            if restored.is_empty() {
                continue;
            }
            let Some(mut light) = self.light_of(center, port) else {
                continue;
            };
            soulshale_chunk::light::restore_kept_light(&mut light, &restored);
            if self.protos.contains_key(&center) {
                self.put_light(center, light, port);
            } else {
                let change = LightChange {
                    sky: restored,
                    block: restored,
                    stamp: 0,
                };
                port.set_light(center, light, Some(&change));
            }
        }
    }

    /// The light layers the blocks of each lit chunk of the 5 × 5 area around `pos` keep (x
    /// fastest); `middle` is the chunk at `pos` where it is no longer here.
    fn kept_around(
        &self,
        pos: ChunkPos,
        middle: Option<&soulshale_chunk::Chunk>,
        port: &impl LivePort,
    ) -> [SectionMask; 25] {
        std::array::from_fn(|i| {
            let i = jcast::len(i);
            let at = ChunkPos::new(pos.x + i % 5 - 2, pos.z + i / 5 - 2);
            match middle.filter(|_| at == pos) {
                Some(chunk) => kept_layers([chunk]),
                None => kept_layers(self.lit_chunk(at, port).as_deref().map(|c| &c.chunk)),
            }
        })
    }

    /// A copy of the light of a lit chunk.
    fn light_of(&self, pos: ChunkPos, port: &impl LivePort) -> Option<ChunkLight> {
        Some(self.lit_chunk(pos, port)?.chunk.light().clone())
    }
}

/// The layers of the chunk at `center`, a neighbour of `pos`, that only the blocks of the chunk
/// at `pos` keep: `kept` is [`ChunkSystem::kept_around`] of `pos`.
fn kept_only_by_middle(kept: &[SectionMask; 25], pos: ChunkPos, center: ChunkPos) -> SectionMask {
    let index = |at: ChunkPos| jcast::index((at.z - pos.z + 2) * 5 + at.x - pos.x + 2);
    around(center)
        .filter(|&at| at != pos)
        .fold(kept[index(pos)], |only, at| only.without(&kept[index(at)]))
}

/// The changed chunks of a light update grouped by overlapping 3 × 3 areas: two changed chunks
/// at most 2 apart share a chunk their light can reach, and are in one group.
struct RelightGroups {
    /// Union-find over the changed chunks, by index.
    parent: Vec<usize>,
    /// A changed chunk whose area holds a chunk, by chunk.
    owner: FxHashMap<ChunkPos, usize>,
}

impl RelightGroups {
    fn new(centers: impl Iterator<Item = ChunkPos>) -> Self {
        let mut groups = RelightGroups {
            parent: Vec::new(),
            owner: FxHashMap::default(),
        };
        for (index, center) in centers.enumerate() {
            groups.parent.push(index);
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let pos = ChunkPos::new(center.x + dx, center.z + dz);
                    match groups.owner.get(&pos) {
                        Some(&other) => groups.join(index, other),
                        None => {
                            groups.owner.insert(pos, index);
                        }
                    }
                }
            }
        }
        groups
    }

    fn root(&mut self, mut index: usize) -> usize {
        while self.parent[index] != index {
            let next = self.parent[self.parent[index]];
            self.parent[index] = next;
            index = next;
        }
        index
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        self.parent[a] = b;
    }

    /// The group (its root index) of the area holding `pos`.
    fn of(&mut self, pos: ChunkPos) -> Option<usize> {
        let owner = *self.owner.get(&pos)?;
        Some(self.root(owner))
    }
}
