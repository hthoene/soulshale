//! Generated chunks are lit once, from their final blocks: the light step waits for the features
//! two chunks away that write into the chunks around it, where those are generated anyway and no
//! player is in the world. In whatever order the jobs end, the light is that of the blocks, no
//! light is computed again, and no chunk waits for a neighbour nobody generates.

mod common;

use std::sync::{Arc, Mutex};

use soulshale_base::ChunkPos;
use soulshale_chunk::light::LightNibbles;
use soulshale_chunk::slots::{
    ChunkGenerator, ChunkStatus, ChunkStore, FlatGenerator, LightEngine, MemoryStore, Neighbours,
    ProtoChunk, WorldInfo,
};
use soulshale_data::block::ids;
use soulshale_light::BfsLightEngine;
use soulshale_storage::{AnvilCodec, Compression};
use soulshale_world::chunks::{ChunkSettings, ChunkSlots, Chunks, Executor, Jobs, TicketId};

/// Chunks from the middle of the area that become full.
const RADIUS: i32 = 5;

/// A flat world where every chunk grows a canopy of leaves with a lamp into its neighbours, some
/// of them in sections that are empty everywhere else.
struct Canopies(FlatGenerator);

impl ChunkGenerator for Canopies {
    fn new_chunk(&self, pos: ChunkPos) -> ProtoChunk {
        self.0.new_chunk(pos)
    }

    fn generate(&self, status: ChunkStatus, targets: &mut [ProtoChunk], n: &mut Neighbours<'_>) {
        self.0.generate(status, targets, n);
        if status != ChunkStatus::Features {
            return;
        }
        let leaves = ids::OAK_LEAVES.default_state().0;
        let lamp = ids::GLOWSTONE.default_state().0;
        for target in targets {
            let (cx, cz) = (target.pos.x, target.pos.z);
            let y = target.chunk.min_y() + 12 + (cx * 7 + cz * 13).rem_euclid(5) * 11;
            for x in -4..20 {
                for z in 5..23 {
                    let pos = ChunkPos::new(cx + (x >> 4), cz + (z >> 4));
                    let chunk = if pos == target.pos {
                        &mut *target
                    } else {
                        n.get_mut(pos).expect("written neighbour")
                    };
                    let block = if (x, z) == (18, 8) { lamp } else { leaves };
                    let (x, z) = ((x & 15).cast_unsigned(), (z & 15).cast_unsigned());
                    chunk.chunk.set_block(x, y, z, block);
                }
            }
        }
    }

    fn spawns_original_mobs(&self) -> bool {
        false
    }
}

/// Runs the waiting jobs in a random order.
struct Shuffled(Mutex<(Vec<Box<dyn FnOnce() + Send>>, u64)>);

impl Shuffled {
    fn next(&self) -> Option<Box<dyn FnOnce() + Send>> {
        let mut jobs = self.0.lock().unwrap();
        let (jobs, random) = &mut *jobs;
        *random ^= *random << 13;
        *random ^= *random >> 7;
        *random ^= *random << 17;
        let count = u64::try_from(jobs.len()).unwrap();
        let index = random.checked_rem(count)?;
        Some(jobs.swap_remove(usize::try_from(index).unwrap()))
    }
}

impl Executor for Shuffled {
    fn spawn(&self, _: u32, job: Box<dyn FnOnce() + Send>) {
        self.0.lock().unwrap().0.push(job);
    }

    fn help(&self, _: Jobs) -> bool {
        self.next().map(|job| job()).is_some()
    }

    fn parallelism(&self) -> usize {
        4
    }
}

struct World {
    chunks: Chunks,
    pool: Arc<Shuffled>,
    engine: Arc<BfsLightEngine>,
}

impl World {
    fn new(store: Arc<dyn ChunkStore>, seed: u64, (sky, min_y, height): (bool, i32, u32)) -> Self {
        common::install();
        let info = WorldInfo {
            has_sky_light: sky,
            min_y,
            height,
            biomes: Arc::from(["minecraft:plains".to_owned()]),
            ..common::world_info(&std::env::temp_dir())
        };
        let engine = Arc::new(BfsLightEngine::new(&info));
        let pool = Arc::new(Shuffled(Mutex::new((Vec::new(), seed))));
        let slots = ChunkSlots {
            store,
            codec: Arc::new(AnvilCodec::new(&info, Compression::Deflate)),
            generator: Arc::new(Canopies(FlatGenerator::classic(&info))),
            light: Arc::clone(&engine) as Arc<dyn LightEngine>,
            executor: Arc::clone(&pool) as Arc<dyn Executor>,
        };
        World {
            chunks: Chunks::new(info, ChunkSettings::default(), slots),
            pool,
            engine,
        }
    }

    /// A tick and some of the queued jobs.
    fn run(&mut self) {
        self.chunks.tick();
        self.chunks.end_tick();
        self.chunks.take_visibility_changes(&mut Vec::new());
        for _ in 0..25 {
            if !self.pool.help(Jobs::Any) {
                break;
            }
        }
    }

    fn run_until_full(&mut self, what: &str) {
        for _ in 0..3000 {
            if area(RADIUS).all(|pos| self.chunks.is_loaded_full(pos)) {
                return;
            }
            self.run();
        }
        let missing: Vec<_> = area(RADIUS)
            .filter(|&pos| !self.chunks.is_loaded_full(pos))
            .collect();
        panic!("{what}: {missing:?} wait for ever");
    }

    /// Once no light update waits any more, the light of the chunks whose neighbours are all lit
    /// is that of the blocks.
    fn check_light(&mut self, what: &str) {
        let mut rounds = 0;
        while !self.chunks.is_idle() {
            assert!(rounds < 5000, "{what}: the work does not end");
            self.run();
            rounds += 1;
        }
        let mut full: Vec<Arc<ProtoChunk>> = area(RADIUS)
            .map(|pos| Arc::clone(self.chunks.chunk(pos).unwrap()))
            .collect();
        for pos in area(RADIUS - 2) {
            self.engine
                .relight_chunk(pos, &mut Neighbours::new(&mut full));
        }
        let reference = Neighbours::new(&mut full);
        for pos in area(RADIUS - 2) {
            let (ours, theirs) = (self.chunks.chunk(pos).unwrap(), reference.get(pos).unwrap());
            let (ours, theirs) = (ours.chunk.light(), theirs.chunk.light());
            for layer in 0..ours.len() {
                // Layers that follow from the others are not stored.
                let sky = |layers: &[LightNibbles]| match &layers[layer] {
                    LightNibbles::Absent => LightNibbles::sky_below(&layers[layer + 1..]),
                    kept => kept.clone(),
                };
                assert!(
                    sky(ours.sky()).same_levels(&sky(theirs.sky())),
                    "{what}: sky light of {pos:?}, layer {layer}"
                );
                assert!(
                    ours.block()[layer].same_levels(&theirs.block()[layer]),
                    "{what}: block light of {pos:?}, layer {layer}"
                );
            }
        }
    }

    /// Gives the chunks of `order` their tickets as a pregeneration does, until `stop` have one.
    fn pregen(&mut self, order: &[ChunkPos], stop: usize) -> Vec<TicketId> {
        for &pos in order {
            self.chunks.expect_pregen(pos);
        }
        let mut tickets = Vec::new();
        let mut waiting = order.iter().take(stop);
        for _ in 0..3000 {
            let done = order[..tickets.len()]
                .iter()
                .filter(|&&pos| self.chunks.is_loaded_full(pos))
                .count();
            // Three at a time, besides those that wait for the next ones.
            for _ in tickets.len()..done + self.chunks.pregen_waits() + 3 {
                let Some(&pos) = waiting.next() else {
                    break;
                };
                tickets.push(self.chunks.add_pregen_ticket(pos, 33));
            }
            self.run();
            if tickets.len() == stop {
                break;
            }
        }
        assert_eq!(tickets.len(), stop, "the pregeneration waits for ever");
        tickets
    }
}

fn area(radius: i32) -> impl Iterator<Item = ChunkPos> {
    (-radius..=radius).flat_map(move |z| (-radius..=radius).map(move |x| ChunkPos::new(x, z)))
}

/// The overworld, one without sky light and one of another height.
const WORLDS: [(bool, i32, u32); 3] = [(true, -64, 384), (false, 0, 256), (true, -32, 96)];

#[test]
fn chunks_are_lit_once_whatever_the_order() {
    for (seed, kind) in (1..).zip(WORLDS) {
        let mut world = World::new(Arc::new(MemoryStore::default()), seed, kind);
        for pos in area(RADIUS) {
            world.chunks.add_ticket(pos, 33);
        }
        world.run_until_full("tickets at once");
        world.check_light("tickets at once");
        assert_eq!(world.chunks.relights().computed, 0, "{kind:?}");

        let mut world = World::new(Arc::new(MemoryStore::default()), seed, kind);
        let order: Vec<ChunkPos> = area(RADIUS).collect();
        world.pregen(&order, order.len());
        world.run_until_full("pregeneration");
        world.check_light("pregeneration");
        assert_eq!(world.chunks.relights().computed, 0, "{kind:?}");
    }
}

/// A pregeneration that stops, or a player who comes, leaves no chunk waiting; and neither does a
/// stop of the server, whose next start lights the chunks stored before their light step.
#[test]
fn no_chunk_waits_for_a_pregeneration_that_stopped() {
    let order: Vec<ChunkPos> = area(RADIUS).collect();
    for player in [false, true] {
        let store: Arc<dyn ChunkStore> = Arc::new(MemoryStore::default());
        let mut world = World::new(Arc::clone(&store), 7, WORLDS[0]);
        world.pregen(&order, 40);
        for _ in 0..100 {
            world.run();
        }
        assert!(world.chunks.pregen_waits() > 0, "nothing waits");
        world.chunks.save_all(true);
        for _ in 0..100 {
            world.run();
        }

        let mut next = World::new(store, 11, WORLDS[0]);
        for &pos in &order {
            next.chunks.add_ticket(pos, 33);
        }
        next.run_until_full("restart");
        next.check_light("restart");

        if player {
            world.chunks.add_player_ticket(ChunkPos::new(0, 0));
        } else {
            world.chunks.end_pregen_waits();
        }
        // The chunks around the player take their turns too.
        for _ in 0..3000 {
            if order[..40].iter().all(|&p| world.chunks.is_loaded_full(p)) {
                break;
            }
            world.run();
        }
        assert_eq!(world.chunks.pregen_waits(), 0);
        for &pos in &order[..40] {
            assert!(world.chunks.is_loaded_full(pos), "{pos:?} waits for ever");
        }
        for &pos in &order[40..] {
            world.chunks.add_ticket(pos, 33);
        }
        world.run_until_full("after the stop");
        world.check_light("after the stop");
    }
}
