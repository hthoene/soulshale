//! Starting a generation step for a chunk.

#[allow(clippy::wildcard_imports, reason = "moved out of the parent module")]
use super::*;

impl Chunks {
    pub(super) fn run_step(&mut self, pos: ChunkPos, next: ChunkStatus, radius: i32, write: i32) {
        match next {
            ChunkStatus::Spawn | ChunkStatus::Full => {
                self.finish_step(pos, next);
                return;
            }
            _ => {}
        }
        let Some(holder) = self.holders.map_mut().get_mut(&pos) else {
            return;
        };
        let level = holder.level;
        let rank = holder.rank;
        let urgent = holder.urgent;
        // The holder keeps the current version for readers; the job works on a copy
        // (sections are shared until written).
        let Some(target) = holder.chunk.as_deref().cloned() else {
            return;
        };
        holder.busy = true;
        // A chunk stored before biomes were kept per block zooms them in the first step that
        // has its neighbours (`MoveNoiseBiomesFix` retrogen).
        let zoom_seed = target
            .biome_retrogen
            .then(|| soulshale_chunk::biome_zoom::obfuscate_seed(self.info.seed));
        let (neighbours, mut written, finished) = self.step_neighbours(pos, radius, write);
        self.in_flight += 1;
        let tx = self.done_tx.clone();
        let priority = job_priority(urgency(level, next.reach(), urgent), level, rank);
        // Set once nobody needs the step any more: it is skipped if it did not start.
        let unneeded = Arc::new(AtomicBool::new(false));
        if let Some(holder) = self.holders.map_mut().get_mut(&pos) {
            holder.unneeded = Some(Arc::clone(&unneeded));
        }
        let skip = move |tx: &DoneSender, written: &mut Vec<ChunkPos>| {
            let skip = unneeded.load(Ordering::Relaxed);
            if skip {
                let written = std::mem::take(written);
                tx.send(Done::Skipped {
                    target: pos,
                    written,
                });
            }
            skip
        };
        match next {
            ChunkStatus::InitializeLight => {
                let light = Arc::clone(&self.slots.light);
                self.slots.executor.spawn(
                    priority,
                    Box::new(move || {
                        if skip(&tx, &mut written) {
                            return;
                        }
                        let mut targets = vec![target];
                        guard::run(pos, next, || light.initialize_light(&mut targets));
                        tx.send(Done::Stepped {
                            status: next,
                            targets,
                            written: Vec::new(),
                            relight: Vec::new(),
                            patches: Vec::new(),
                        });
                    }),
                );
            }
            ChunkStatus::Light => {
                let light = Arc::clone(&self.slots.light);
                self.slots.executor.spawn(
                    priority,
                    Box::new(move || {
                        if skip(&tx, &mut written) {
                            return;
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
                        tx.send(Done::Lit {
                            targets,
                            neighbours,
                        });
                    }),
                );
            }
            _ => {
                let generator = Arc::clone(&self.slots.generator);
                let light = Arc::clone(&self.slots.light);
                self.slots.executor.spawn(
                    priority,
                    Box::new(move || {
                        if skip(&tx, &mut written) {
                            return;
                        }
                        guard::ensure_fp_default();
                        let mut targets = vec![target];
                        let mut neighbours = neighbours;
                        retrogen_biomes(&mut targets, &neighbours, zoom_seed);
                        // Written chunks whose light is initialised: their blocks before.
                        let before: Vec<Arc<ProtoChunk>> = neighbours
                            .iter()
                            .filter(|n| {
                                n.status >= ChunkStatus::InitializeLight && written.contains(&n.pos)
                            })
                            .cloned()
                            .collect();
                        guard::generate(&*generator, pos, next, &mut targets, &mut neighbours);
                        if generator.failed() {
                            tx.send(Done::Skipped {
                                target: pos,
                                written,
                            });
                            return;
                        }
                        let relight = before
                            .iter()
                            .filter_map(|old| {
                                let new = neighbours.iter().find(|n| n.pos == old.pos)?;
                                let blocks = finished::light_changes(&*light, old, new);
                                (!blocks.is_empty()).then_some((old.pos, blocks))
                            })
                            .collect();
                        drop(before);
                        let patches = finished::patches(&finished, &neighbours);
                        drop(finished);
                        let written = neighbours
                            .into_iter()
                            .filter(|n| written.contains(&n.pos))
                            .collect();
                        tx.send(Done::Stepped {
                            status: next,
                            targets,
                            written,
                            relight,
                            patches,
                        });
                    }),
                );
            }
        }
    }

    /// The last steps (spawn, full): they run on the world thread, without a job.
    #[inline]
    fn finish_step(&mut self, pos: ChunkPos, next: ChunkStatus) {
        if let Some(holder) = self.holders.map_mut().get_mut(&pos)
            && let Some(chunk) = holder.chunk.as_mut()
        {
            let chunk = Arc::make_mut(chunk);
            chunk.status = next;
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
                    self.generated_full.push(pos);
                }
                holder.relit_from = None;
                holder.retrogen = false;
            }
            holder.sync_full(pos, &mut self.ready);
            holder.touch(pos, &mut self.changed);
            if next == ChunkStatus::Spawn && !stored && self.slots.generator.spawns_original_mobs()
            {
                self.generated.push(pos);
            }
        }
        if next == ChunkStatus::Full {
            self.drop_retrogen_noise(pos);
        }
        self.promote(pos);
        self.wake(pos);
    }

    /// Drops the noise biomes that `pos` and the full chunks around it kept for their
    /// neighbours' retrogen ([`ProtoChunk::retrogen_noise_biomes`]) once no loaded neighbour
    /// waits for it any more.
    fn drop_retrogen_noise(&mut self, pos: ChunkPos) {
        let map = self.holders.map_mut();
        let around = |at: ChunkPos| {
            (-1..=1).flat_map(move |dz| (-1..=1).map(move |dx| ChunkPos::new(at.x + dx, at.z + dz)))
        };
        for at in around(pos) {
            let keeps = map
                .get(&at)
                .and_then(|h| h.chunk.as_ref())
                .is_some_and(|c| c.retrogen_noise_biomes.is_some());
            let waits = |other: ChunkPos| {
                other != at
                    && map
                        .get(&other)
                        .and_then(|h| h.chunk.as_ref())
                        .is_some_and(|c| c.biome_retrogen)
            };
            if keeps
                && !around(at).any(waits)
                && let Some(chunk) = map.get_mut(&at).and_then(|h| h.chunk.as_mut())
            {
                Arc::make_mut(chunk).retrogen_noise_biomes = None;
            }
        }
    }

    /// The neighbours a step reads (copies), the positions it writes and the finished
    /// neighbours in its write radius.
    #[inline]
    fn step_neighbours(
        &mut self,
        pos: ChunkPos,
        radius: i32,
        write: i32,
    ) -> (Vec<Arc<ProtoChunk>>, Vec<ChunkPos>, Vec<Arc<ProtoChunk>>) {
        let side = usize::try_from(2 * radius + 1).unwrap_or(0);
        let mut neighbours = Vec::with_capacity((side * side).saturating_sub(1));
        let (mut written, mut finished) = (Vec::new(), Vec::new());
        for dz in -radius..=radius {
            for dx in -radius..=radius {
                if dx == 0 && dz == 0 {
                    continue;
                }
                let other = ChunkPos::new(pos.x + dx, pos.z + dz);
                let Some(holder) = self.holders.map_mut().get_mut(&other) else {
                    continue;
                };
                let Some(chunk) = holder.chunk.as_ref() else {
                    continue;
                };
                // A finished chunk (stored or promoted as full) is read-only for generation, as
                // in Vanilla (`ImposterProtoChunk`, #774); one lit again keeps its stored status
                // for the generator. One with biome retrogen is a proto chunk until it is full.
                let relit_full = holder.relit_from == Some(ChunkStatus::Full) && !holder.retrogen;
                let is_finished = chunk.status == ChunkStatus::Full || relit_full;
                if !is_finished && dx.abs() <= write && dz.abs() <= write {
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
                if is_finished && dx.abs() <= write && dz.abs() <= write {
                    finished.push(Arc::clone(&chunk));
                }
                neighbours.push(chunk);
            }
        }
        (neighbours, written, finished)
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
