//! Starting a generation step for a chunk.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use soulshale_base::ChunkPos;
use soulshale_chunk::slots::{
    ChunkGenerator, LightEngine, Neighbours, StepClaim, StepEnd, commit_step,
};
use soulshale_chunk::{ChunkStatus, ProtoChunk};

use super::job::{self, Holds, StepJob};
use super::reached::without_starts;
use super::{ChunkSystem, LivePort, SystemDone, required_status};
use crate::chunks::order::{WANTED, job_priority, urgency};
use crate::chunks::{finished, guard};

impl ChunkSystem {
    pub(super) fn run_step(
        &mut self,
        pos: ChunkPos,
        next: ChunkStatus,
        radius: i32,
        write: i32,
        port: &mut impl LivePort,
    ) {
        match next {
            ChunkStatus::Spawn | ChunkStatus::Full => {
                self.finish_step(pos, next, port);
                return;
            }
            ChunkStatus::Light => self.mark_light_read(pos),
            _ => {}
        }
        let Some(holder) = self.protos.get_mut(&pos) else {
            return;
        };
        let (level, rank, urgent) = (holder.level, holder.rank, holder.urgent);
        let then = self.joined_step(pos, next);
        let Some(holder) = self.protos.get_mut(&pos) else {
            return;
        };
        // The holder keeps the current version for readers; the job works on a copy
        // (sections are shared until written).
        let Some(target) = holder.chunk.as_mut().map(|c| ProtoChunk::clone(c)) else {
            return;
        };
        holder.busy = true;
        // A chunk stored before biomes were kept per block zooms them in the first step that
        // has its neighbours (`MoveNoiseBiomesFix` retrogen).
        let zoom_seed = target
            .biome_retrogen
            .then(|| soulshale_chunk::biome_zoom::obfuscate_seed(self.info.seed));
        let (neighbours, written, finished) =
            self.step_neighbours::<false>(&[pos], next, radius, write, port);
        let tx = self.done_tx.clone();
        let urgency = if self.is_wanted(pos, next.reach()) {
            WANTED
        } else {
            urgency(level, next.reach(), urgent)
        };
        let priority = job_priority(urgency, level, rank);
        let holds = Holds::Step {
            targets: vec![pos],
            written: written.clone(),
            weight: 1,
        };
        // Set once nobody needs the step any more: it is skipped if it did not start.
        let unneeded_flag = Arc::new(AtomicBool::new(false));
        if let Some(holder) = self.protos.get_mut(&pos) {
            holder.unneeded = Some(Arc::clone(&unneeded_flag));
        }
        let unneeded = Arc::clone(&unneeded_flag);
        let skip = move |written: &mut Vec<ChunkPos>| {
            unneeded
                .load(Ordering::Relaxed)
                .then(|| SystemDone::Skipped {
                    targets: vec![pos],
                    written: std::mem::take(written),
                    weight: 1,
                    given_up: false,
                    starts: Vec::new(),
                })
        };
        if matches!(next, ChunkStatus::InitializeLight | ChunkStatus::Light) {
            self.in_flight += 1;
            self.step_jobs += 1;
        }
        let mut written = written;
        let queued = match next {
            ChunkStatus::InitializeLight => {
                let light = Arc::clone(&self.slots.light);
                job::spawn(
                    &self.slots,
                    tx,
                    urgent,
                    priority,
                    holds,
                    Box::new(move |_| {
                        if let Some(skipped) = skip(&mut written) {
                            return Some(skipped);
                        }
                        let mut targets = vec![target];
                        guard::run(pos, next, || light.initialize_light(&mut targets));
                        Some(SystemDone::Stepped {
                            status: next,
                            targets,
                            written: Vec::new(),
                            unread: Vec::new(),
                            relight: Vec::new(),
                            patches: Vec::new(),
                            starts: Vec::new(),
                            weight: 1,
                        })
                    }),
                )
            }
            ChunkStatus::Light => {
                let light = Arc::clone(&self.slots.light);
                job::spawn(
                    &self.slots,
                    tx,
                    urgent,
                    priority,
                    holds,
                    Box::new(move |_| {
                        if let Some(skipped) = skip(&mut written) {
                            return Some(skipped);
                        }
                        guard::ensure_fp_default();
                        let mut targets = vec![target];
                        let mut neighbours = neighbours;
                        retrogen_biomes(&mut targets, &neighbours, zoom_seed);
                        // Only the light the step computes goes back: the stored light starts
                        // dark (its layers keep whether they exist).
                        for chunk in targets
                            .iter_mut()
                            .chain(neighbours.iter_mut().map(Arc::make_mut))
                        {
                            chunk.chunk.light_mut().darken();
                        }
                        let mut area = Neighbours::new(&mut neighbours);
                        guard::run(pos, next, || light.light_chunks(&mut targets, &mut area));
                        // The blocks are packed here, off the world thread, which takes the
                        // packed sections when it applies the light (nothing writes the blocks
                        // of a busy chunk meanwhile), instead of packing them itself at full.
                        for target in &mut targets {
                            target.chunk.pack_blocks();
                        }
                        Some(SystemDone::Lit {
                            targets,
                            neighbours,
                        })
                    }),
                )
            }
            _ => self.spawn_generation(
                GenerationJob {
                    next,
                    then,
                    targets: vec![target],
                    neighbours,
                    unread: self.unread_by_light(&written),
                    written,
                    finished,
                    zoom_seed,
                    unneeded: Some(unneeded_flag),
                    weight: 1,
                },
                urgent,
                priority,
            ),
        };
        self.set_job(&queued);
    }

    /// The step the job of the step of `pos` to `next` takes right after it, as nothing else
    /// has to happen between them: the biomes need no more than the structure references, and
    /// the light layers start from the chunk's own blocks. Not beyond what the chunk's level
    /// asks for, nor for a chunk of an older version; a plugin's generator is called for one
    /// step per job.
    pub(super) fn joined_step(&self, pos: ChunkPos, next: ChunkStatus) -> Option<ChunkStatus> {
        let then = match next {
            ChunkStatus::StructureReferences if !self.slots.generator.runs_plugin_code() => {
                ChunkStatus::Biomes
            }
            ChunkStatus::Features => ChunkStatus::InitializeLight,
            _ => return None,
        };
        let holder = self.protos.get(&pos)?;
        let chunk = holder.chunk.meta()?;
        (required_status(holder.level) >= Some(then)
            && !chunk.biome_retrogen
            && chunk.retrogen.is_none())
        .then_some(then)
    }

    /// Those of `chunks` whose blocks no light was computed from yet
    /// ([`super::ProtoHolder::light_read`]).
    pub(super) fn unread_by_light(&self, chunks: &[ChunkPos]) -> Vec<ChunkPos> {
        let unread = |pos: &ChunkPos| self.protos.get(pos).is_some_and(|h| !h.light_read);
        chunks.iter().copied().filter(unread).collect()
    }

    /// Queues the job of a generation step (single chunk or group, [`super::group`]).
    pub(super) fn spawn_generation(
        &mut self,
        job: GenerationJob,
        urgent: bool,
        priority: u32,
    ) -> Arc<StepJob> {
        self.in_flight += job.weight;
        self.step_jobs += 1;
        if job.next == ChunkStatus::Features {
            self.decorating.extend(job.targets.iter().map(|t| t.pos));
        }
        let holds = Holds::Step {
            targets: job.targets.iter().map(|t| t.pos).collect(),
            written: job.written.clone(),
            weight: job.weight,
        };
        let generator = Arc::clone(&self.slots.generator);
        let light = Arc::clone(&self.slots.light);
        job::spawn(
            &self.slots,
            self.done_tx.clone(),
            urgent,
            priority,
            holds,
            Box::new(move |claim| job.run(&*generator, &*light, claim)),
        )
    }

    /// The last steps (spawn, full): they run on the world thread, without a job. A chunk that
    /// became full goes to the world.
    #[inline]
    fn finish_step(&mut self, pos: ChunkPos, next: ChunkStatus, port: &mut impl LivePort) {
        let mut full = false;
        // One that stands alone may have marks and still be in no queue until it is full.
        let queued = self
            .protos
            .get(&pos)
            .is_some_and(super::ProtoHolder::unsaved);
        if let Some(holder) = self.protos.get_mut(&pos)
            && let Some(chunk) = holder.chunk.as_mut()
        {
            let chunk = Arc::make_mut(chunk);
            // The animals around old terrain are there already (`ChunkStatusTasks.generateSpawn`).
            let upgrading = chunk.retrogen.is_some();
            chunk.reach(next);
            // A loaded chunk lit again had this step before.
            let stored = holder.relit_from.is_some_and(|status| status >= next);
            if next == ChunkStatus::Full {
                let noise = chunk.noise_biomes.take();
                if holder.retrogen {
                    chunk.retrogen_noise_biomes = noise;
                }
                if let Some(generation) = chunk.generation.take()
                    && Arc::strong_count(&generation.state) == 1
                {
                    self.dead.other.push(Box::new(generation));
                }
                chunk.chunk.pack_blocks();
                if !stored {
                    port.generated_full(pos);
                }
                holder.relit_from = None;
                holder.retrogen = false;
                full = true;
            }
            holder.saved.dirty = true;
            if !queued && holder.unsaved() {
                port.note_changed(pos);
            }
            if next == ChunkStatus::Spawn
                && !stored
                && !upgrading
                && self.slots.generator.spawns_original_mobs()
            {
                port.generated(pos);
            }
        }
        if full {
            self.hand_over(pos, port);
        }
        if next == ChunkStatus::Full {
            self.drop_retrogen_noise(pos, port);
        }
        self.wake(pos, port);
    }

    /// Drops the noise biomes that `pos` and the full chunks around it kept for their
    /// neighbours' retrogen ([`ProtoChunk::retrogen_noise_biomes`]) once no loaded neighbour
    /// waits for it any more. Only chunks below full wait (a full chunk has its biomes).
    fn drop_retrogen_noise(&mut self, pos: ChunkPos, port: &mut impl LivePort) {
        let around = |at: ChunkPos| {
            (-1..=1).flat_map(move |dz| (-1..=1).map(move |dx| ChunkPos::new(at.x + dx, at.z + dz)))
        };
        for at in around(pos) {
            let keeps = match self.protos.get(&at) {
                Some(holder) => holder
                    .chunk
                    .meta()
                    .is_some_and(|c| c.retrogen_noise_biomes.is_some()),
                None => port
                    .snapshot(at)
                    .is_some_and(|c| c.retrogen_noise_biomes.is_some()),
            };
            let waits = |other: ChunkPos| {
                other != at
                    && self
                        .protos
                        .get(&other)
                        .and_then(|h| h.chunk.meta())
                        .is_some_and(|c| c.biome_retrogen)
            };
            if !keeps || around(at).any(waits) {
                continue;
            }
            match self.protos.get_mut(&at).and_then(|h| h.chunk.as_mut()) {
                Some(chunk) => Arc::make_mut(chunk).retrogen_noise_biomes = None,
                None => port.drop_retrogen_noise(at),
            }
        }
    }

    /// The neighbours the step of `targets` to `next` reads (copies), the positions it writes and the
    /// finished neighbours in its write radius: every chunk within `radius` of a target, those
    /// within `write` of one written. A group writing only its targets reads their original
    /// versions too. Other steps omit the targets.
    pub(super) fn step_neighbours<const GROUP: bool>(
        &mut self,
        targets: &[ChunkPos],
        next: ChunkStatus,
        radius: i32,
        write: i32,
        port: &impl LivePort,
    ) -> (Vec<Arc<ProtoChunk>>, Vec<ChunkPos>, Vec<Arc<ProtoChunk>>) {
        let Some(area) = Area::around(targets, radius) else {
            return (Vec::new(), Vec::new(), Vec::new());
        };
        // Beyond the chunks next to the targets these steps read structure starts (and old
        // terrain to blend into) alone; the features step reads blocks too.
        let starts_alone = matches!(
            next,
            ChunkStatus::StructureReferences | ChunkStatus::Biomes | ChunkStatus::Terrain
        );
        let (width, depth) = (area.side_x(), area.side_z());
        let mut known = Vec::new();
        if starts_alone {
            known.resize(width * depth, 0);
            self.reached.copy(area.min, width, depth, &mut known);
        }
        let mut neighbours = Vec::with_capacity(if starts_alone {
            4 * targets.len() + 16
        } else {
            area.len().saturating_sub(targets.len())
        });
        let (mut written, mut finished) = (Vec::new(), Vec::new());
        for (i, other) in area.positions().enumerate() {
            // The positions go along z first, the bytes along x.
            if starts_alone
                && known
                    .get(i % depth * width + i / depth)
                    .is_some_and(|&cell| without_starts(cell))
                && !within(targets, other, 1)
            {
                debug_assert!(
                    match self.protos.get(&other) {
                        Some(holder) => holder.chunk.as_ref().cloned(),
                        None => port.snapshot(other),
                    }
                    .is_some_and(|chunk| chunk.without_starts),
                    "{other:?} may have structure starts"
                );
                continue;
            }
            let (is_target, in_write) = if GROUP {
                // Beyond the reach of every target (a corner of a group's area).
                if !within(targets, other, radius) {
                    continue;
                }
                let is_target = targets.contains(&other);
                (is_target, write > 0 && within(targets, other, write))
            } else {
                (
                    other == targets[0],
                    write > 0 && other.chessboard_distance(targets[0]) <= write,
                )
            };
            if is_target && (!GROUP || write > 0) {
                continue;
            }
            let in_write = in_write && !is_target;
            let Some(holder) = self.protos.get_mut(&other) else {
                // A full chunk of the world: read-only for generation, as in Vanilla
                // (`ImposterProtoChunk`, #774).
                if let Some(chunk) = port.snapshot(other) {
                    if in_write {
                        finished.push(Arc::clone(&chunk));
                    }
                    neighbours.push(chunk);
                }
                continue;
            };
            let Some(chunk) = holder.chunk.as_ref() else {
                continue;
            };
            // One lit again keeps its stored status for the generator and is finished like
            // a full chunk. One with biome retrogen is a proto chunk until it is full.
            let relit_full = holder.relit_from == Some(ChunkStatus::Full) && !holder.retrogen;
            if !relit_full && in_write {
                holder.busy = true;
                written.push(other);
            }
            let chunk = if relit_full && write > 0 {
                let mut stored = ProtoChunk::clone(chunk);
                stored.status = ChunkStatus::Full;
                Arc::new(stored)
            } else {
                Arc::clone(chunk)
            };
            if relit_full && in_write {
                finished.push(Arc::clone(&chunk));
            }
            neighbours.push(chunk);
        }
        (neighbours, written, finished)
    }
}

/// Whether `pos` lies within `radius` (chessboard distance) of one of `targets`.
#[inline]
fn within(targets: &[ChunkPos], pos: ChunkPos, radius: i32) -> bool {
    targets
        .iter()
        .any(|t| pos.chessboard_distance(*t) <= radius)
}

/// The square of chunks around a set of targets: their bounding box grown by a radius.
pub(super) struct Area {
    min: ChunkPos,
    max: ChunkPos,
}

impl Area {
    /// The area within `radius` of `targets`' bounding box; `None` without targets.
    pub(super) fn around(targets: &[ChunkPos], radius: i32) -> Option<Self> {
        let first = *targets.first()?;
        let (mut min, mut max) = (first, first);
        for t in targets {
            min = ChunkPos::new(min.x.min(t.x), min.z.min(t.z));
            max = ChunkPos::new(max.x.max(t.x), max.z.max(t.z));
        }
        Some(Area {
            min: ChunkPos::new(min.x - radius, min.z - radius),
            max: ChunkPos::new(max.x + radius, max.z + radius),
        })
    }

    fn side_x(&self) -> usize {
        usize::try_from(self.max.x - self.min.x + 1).unwrap_or(0)
    }

    fn side_z(&self) -> usize {
        usize::try_from(self.max.z - self.min.z + 1).unwrap_or(0)
    }

    fn len(&self) -> usize {
        self.side_x() * self.side_z()
    }

    /// The positions in their order (x, then z).
    fn positions(&self) -> impl Iterator<Item = ChunkPos> + use<> {
        let (min, max) = (self.min, self.max);
        (min.x..=max.x).flat_map(move |x| (min.z..=max.z).map(move |z| ChunkPos::new(x, z)))
    }
}

/// A queued generation step of one chunk or of a group ([`super::group`]).
pub(super) struct GenerationJob {
    pub(super) next: ChunkStatus,
    /// The step the targets take right after it ([`ChunkSystem::joined_step`]).
    pub(super) then: Option<ChunkStatus>,
    /// The chunks the step runs for, in order.
    pub(super) targets: Vec<ProtoChunk>,
    /// The chunks around them, by position.
    pub(super) neighbours: Vec<Arc<ProtoChunk>>,
    /// The neighbours the step writes (busy until it is applied).
    pub(super) written: Vec<ChunkPos>,
    /// Those of [`Self::written`] whose blocks no light was computed from yet: the light steps to
    /// come take the blocks as they are, so nobody looks for changes of light in them.
    pub(super) unread: Vec<ChunkPos>,
    /// The finished neighbours in the write radius.
    pub(super) finished: Vec<Arc<ProtoChunk>>,
    /// Set when a target needs its biomes zoomed ([`retrogen_biomes`]).
    pub(super) zoom_seed: Option<i64>,
    /// Set once nobody needs the step any more: it is skipped if it did not start.
    pub(super) unneeded: Option<Arc<AtomicBool>>,
    /// What the job counts against the job budget ([`ChunkSystem::in_flight`]).
    pub(super) weight: usize,
}

impl GenerationJob {
    fn run(
        self,
        generator: &dyn ChunkGenerator,
        light: &dyn LightEngine,
        claim: &Arc<StepClaim>,
    ) -> Option<SystemDone> {
        let GenerationJob {
            next,
            then,
            mut targets,
            mut neighbours,
            mut written,
            unread,
            finished,
            zoom_seed,
            unneeded,
            weight,
        } = self;
        let positions = |targets: &[ProtoChunk]| targets.iter().map(|t| t.pos).collect::<Vec<_>>();
        if unneeded.is_some_and(|u| u.load(Ordering::Relaxed)) {
            let targets = positions(&targets);
            let written = std::mem::take(&mut written);
            return Some(SystemDone::Skipped {
                targets,
                written,
                weight,
                given_up: false,
                starts: Vec::new(),
            });
        }
        let first = targets.first()?.pos;
        guard::ensure_fp_default();
        retrogen_biomes(&mut targets, &neighbours, zoom_seed);
        // The places of the written chunks: a step reads up to 288 neighbours and writes few.
        let at = |pos: &ChunkPos| neighbours.binary_search_by_key(pos, |n| n.pos).ok();
        let written_at: Vec<usize> = written.iter().filter_map(at).collect();
        // Those whose light is initialised: their blocks before.
        let before: Vec<(usize, Arc<ProtoChunk>)> = written_at
            .iter()
            .map(|&i| (i, &neighbours[i]))
            .filter(|(_, n)| n.status >= ChunkStatus::InitializeLight && !unread.contains(&n.pos))
            .map(|(i, n)| (i, Arc::clone(n)))
            .collect();
        // `generate` catches a panic of the step.
        let StepEnd { given_up, starts } = soulshale_chunk::slots::run_step(claim, || {
            // A plugin's generator is called once per step.
            if !generator.runs_plugin_code() || commit_step() {
                guard::generate(generator, first, next, &mut targets, &mut neighbours);
                if then == Some(ChunkStatus::Biomes) {
                    for target in &mut targets {
                        target.reach(next);
                    }
                    let biomes = ChunkStatus::Biomes;
                    guard::generate(generator, first, biomes, &mut targets, &mut neighbours);
                }
            }
        });
        if given_up || generator.failed() {
            let targets = positions(&targets);
            return Some(SystemDone::Skipped {
                targets,
                written,
                weight,
                given_up,
                starts,
            });
        }
        if then == Some(ChunkStatus::InitializeLight) {
            for target in &mut targets {
                target.reach(next);
            }
            guard::run(first, ChunkStatus::InitializeLight, || {
                light.initialize_light(&mut targets);
            });
        }
        let relight = before
            .iter()
            .filter_map(|(i, old)| {
                let blocks = finished::light_changes(light, old, &neighbours[*i]);
                (!blocks.is_empty()).then_some((old.pos, blocks))
            })
            .collect();
        drop(before);
        let patches = finished::patches(&finished, &neighbours);
        drop(finished);
        let written = written_at
            .into_iter()
            .map(|i| Arc::clone(&neighbours[i]))
            .collect();
        drop(neighbours);
        Some(SystemDone::Stepped {
            status: then.unwrap_or(next),
            targets,
            written,
            unread,
            relight,
            patches,
            starts,
            weight,
        })
    }
}

/// The biomes per block of targets stored before biomes were kept per block
/// ([`ProtoChunk::biome_retrogen`]), zoomed with the noise biomes of the chunks around
/// (`neighbours`, the step's area); `zoom_seed` is set when a target needs it.
fn retrogen_biomes(
    targets: &mut [ProtoChunk],
    neighbours: &[Arc<ProtoChunk>],
    zoom_seed: Option<i64>,
) {
    let Some(seed) = zoom_seed else {
        return;
    };
    for target in targets.iter_mut().filter(|t| t.biome_retrogen) {
        soulshale_chunk::biome_zoom::retrogen(target, seed, |pos| {
            neighbours.iter().find(|n| n.pos == pos).map(|n| &**n)
        });
    }
}
