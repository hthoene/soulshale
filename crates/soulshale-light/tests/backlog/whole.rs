//! Chunks lit from the blocks alone ([`Chunks::relight_chunks`]): wrong light is gone, whatever
//! changes meanwhile, and the chunks around keep theirs.

use soulshale_world::chunks::{MAX_RELIGHT_CHUNKS, RelightRefused};

use super::*;

/// Lamps at the borders of chunks, at the bottom and the top of the world, and a roof.
fn build(world: &mut World) {
    let lamp = ids::SEA_LANTERN.default_state().0;
    for y in [-64, -50, 100, 319] {
        for x in [15, 16, 47, 48] {
            world.chunks.set_block(BlockPos::new(x, y, 8), lamp);
            world.chunks.set_block(BlockPos::new(x, y, 15), lamp);
        }
    }
    let roof = ids::SMOOTH_STONE.default_state().0;
    for (x, z) in (8..60).flat_map(|x| (4..28).map(move |z| (x, z))) {
        world.chunks.set_block(BlockPos::new(x, 130, z), roof);
    }
    // Holes to below the world, one beside a chunk border.
    for y in -64..0 {
        for x in [31, 40] {
            world.chunks.set_block(BlockPos::new(x, y, 20), 0);
        }
    }
    settle(world);
}

fn settle(world: &mut World) {
    for _ in 0..200 {
        world.run();
        if !area(1).any(|pos| world.chunks.relight_reaches(pos)) {
            return;
        }
    }
    panic!("the light does not end");
}

/// Gives a chunk light that is wrong everywhere: dark, bright or without layers.
fn spoil(world: &mut World, pos: ChunkPos, kind: usize) {
    let spoiled = world.chunks.modify_chunk(pos, |chunk| {
        let light = chunk.chunk.light_mut();
        let level = match kind % 3 {
            0 => LightNibbles::Uniform(0),
            1 => LightNibbles::Uniform(15),
            _ => LightNibbles::Absent,
        };
        light.sky_mut().fill(level.clone());
        light.block_mut().fill(level);
    });
    assert!(spoiled.is_some());
}

fn lights(world: &World, chunks: impl Iterator<Item = ChunkPos>) -> Vec<ChunkLight> {
    let light = |pos| world.chunks.chunk(pos).unwrap().chunk.light().clone();
    chunks.map(light).collect()
}

#[test]
fn wrong_light_is_computed_anew() {
    for has_sky_light in [true, false] {
        let mut world = World::open_in(Arc::new(MemoryStore::default()), has_sky_light);
        build(&mut world);
        world.check_light();
        let named = [(0, 0), (1, 0), (2, 1), (3, 0), (8, 1)].map(|(x, z)| ChunkPos::new(x, z));
        let before = lights(&world, area(2));
        for (kind, &pos) in named.iter().enumerate() {
            spoil(&mut world, pos, kind);
        }
        world.chunks.relight_chunks(&named).unwrap();
        settle(&mut world);
        world.check_light();
        for (pos, (before, after)) in area(2).zip(before.iter().zip(lights(&world, area(2)))) {
            assert!(*before == after, "{pos:?} has other light");
        }

        // Right light is computed, but no chunk changes and nothing is sent.
        world.chunks.take_light_changes(&mut Vec::new());
        let computed = world.chunks.relights().computed;
        world.chunks.relight_chunks(&named).unwrap();
        settle(&mut world);
        assert_eq!(world.chunks.relights().computed, computed + 5);
        let mut changes = Vec::new();
        world.chunks.take_light_changes(&mut changes);
        assert_eq!(changes.len(), 0);
    }
}

/// Blocks change before, while the chunks wait and while they are computed.
#[test]
fn blocks_change_while_chunks_are_lit_anew() {
    for has_sky_light in [true, false] {
        for seed in 1..=12 {
            let mut random = Random(seed * 0x9E37_79B9);
            let mut world = World::open_in(Arc::new(MemoryStore::default()), has_sky_light);
            build(&mut world);
            for _ in 0..4 {
                for _ in 0..random.below(3) {
                    change(&mut world, &mut random);
                }
                if random.below(2) == 0 {
                    // An update of changes runs.
                    world.chunks.end_tick();
                }
                // Next to the changed chunks and among them; the wrong light of the others.
                let from = i32::try_from(random.below(3)).unwrap();
                let named: Vec<ChunkPos> = area(0).filter(|pos| pos.x >= from).collect();
                for &pos in &named {
                    spoil(&mut world, pos, random.below(3));
                }
                world.chunks.relight_chunks(&named).unwrap();
                for _ in 0..random.below(4) {
                    change(&mut world, &mut random);
                    if random.below(2) == 0 {
                        world.chunks.end_tick();
                    }
                    if random.below(2) == 0 {
                        world.run();
                    }
                }
            }
            settle(&mut world);
            world.check_light();
        }
    }
}

#[test]
fn refused_chunks_queue_nothing() {
    let mut world = World::open(Arc::new(MemoryStore::default()));
    let far = ChunkPos::new(100, 100);
    let some = [ChunkPos::new(0, 0), far];
    let refused = world.chunks.relight_chunks(&some);
    assert_eq!(refused, Err(RelightRefused::NotLoaded));
    assert!(!world.chunks.relight_reaches(some[0]));

    let side = i32::try_from(MAX_RELIGHT_CHUNKS.isqrt()).unwrap();
    let many: Vec<ChunkPos> = (0..side * side)
        .map(|i| ChunkPos::new(i % side, i / side))
        .collect();
    let more = ChunkPos::new(side, 0);
    for &pos in many.iter().chain([&more]) {
        world.tickets.push(world.chunks.add_ticket(pos, 33));
    }
    for _ in 0..2000 {
        if many
            .iter()
            .chain([&more])
            .all(|&pos| world.chunks.is_loaded_full(pos))
        {
            break;
        }
        world.run();
    }
    for _ in 0..2 {
        // Those that wait already do not count twice.
        world.chunks.relight_chunks(&many).unwrap();
        let refused = world.chunks.relight_chunks(&[more]);
        assert_eq!(refused, Err(RelightRefused::Limit));
    }
    // Few chunks per job and few jobs at once.
    world.chunks.end_tick();
    assert!((1..=4).contains(&world.pool.awaited.lock().unwrap().len()));
    let mut ticks = 0;
    while many.iter().any(|&pos| world.chunks.relight_reaches(pos)) {
        world.run();
        ticks += 1;
        assert!(ticks < 2000, "the light does not end");
    }
    let computed = world.chunks.relights().computed;
    assert_eq!(computed, u64::from((side * side).unsigned_abs()));
}

/// Without a hold the chunks stay until their light is done, and it is saved.
#[test]
fn chunks_unloaded_while_they_wait_are_lit() {
    let mut world = World::open(Arc::new(MemoryStore::default()));
    build(&mut world);
    spoil(&mut world, ChunkPos::new(1, 0), 1);
    world.chunks.relight_chunks(&[ChunkPos::new(1, 0)]).unwrap();
    for ticket in std::mem::take(&mut world.tickets) {
        world.chunks.remove_ticket(ticket);
    }
    for _ in 0..1000 {
        if !area(2).any(|pos| world.chunks.is_loaded_full(pos)) {
            break;
        }
        world.run();
    }
    assert!(!area(2).any(|pos| world.chunks.is_loaded_full(pos)));
    world.load();
    world.check_loaded_light(0);
}

/// A save with light has the new light, also with changed blocks beside; a stop that does not
/// wait for it leaves it to the next load.
#[test]
fn saved_chunks_have_the_new_light() {
    let named: Vec<ChunkPos> = area(0).collect();
    for stop in [false, true] {
        let store = Arc::new(MemoryStore::default());
        let mut world = World::open(Arc::clone(&store) as Arc<dyn ChunkStore>);
        build(&mut world);
        for (kind, &pos) in named.iter().enumerate() {
            spoil(&mut world, pos, kind);
        }
        world.chunks.relight_chunks(&named).unwrap();
        let lamp = ids::SEA_LANTERN.default_state().0;
        world.chunks.set_block(BlockPos::new(15, 40, 0), lamp);
        if stop {
            world.chunks.end_tick();
            world.chunks.save_all(true);
            assert_eq!(world.chunks.relights().discarded, 0);
        } else {
            world.chunks.save_with_light(false);
            let (done, saved) = std::sync::mpsc::channel();
            let then = move |ok| done.send(ok).unwrap();
            world.chunks.when_saved(Box::new(then));
            let ok = (0..200).find_map(|_| {
                world.chunks.autosave_step(Duration::from_secs(1));
                let ok = saved.try_recv().ok();
                world.run();
                ok
            });
            assert_eq!(ok, Some(true));
        }
        let mut again = World::open(store as Arc<dyn ChunkStore>);
        settle(&mut again);
        again.check_loaded_light(1);
    }
}
