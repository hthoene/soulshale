use super::*;
use crate::level::tests::flat_level;
use crate::level::tiles::Phases;
use crate::level::tiles::TileRun;
use crate::level::tiles::{Fork, inline_fork};
use soulshale_data::entity::ids as e;

/// A table whose first biome (the flat test world's plains) spawns zombies and spiders.
fn table() -> SpawnTable {
    let mut plains = BiomeSpawns {
        name: "minecraft:plains".into(),
        ..BiomeSpawns::default()
    };
    let entry = |type_id, weight, min, max| SpawnEntry {
        type_id,
        weight,
        min,
        max,
        constant: min == max,
        provider: None,
    };
    plains.by_category[Category::Monster.index()] =
        vec![entry(e::ZOMBIE, 100, 4, 4), entry(e::SPIDER, 100, 4, 4)];
    plains.by_category[Category::Creature.index()] =
        vec![entry(e::COW, 8, 4, 4), entry(e::SHEEP, 12, 4, 4)];
    SpawnTable::new(vec![plains], FxHashMap::default())
}

/// Runs `ticks` spawn rounds with one player at the origin and returns every mob's type
/// and position in spawn order, and the next value of the level's random.
fn spawned(ticks: usize, run: Option<&TileRun<'_>>) -> (Vec<(EntityTypeId, [i64; 3])>, i32) {
    let mut level = flat_level();
    let mut ids: soulshale_base::SlotMap<EntityId, ()> = soulshale_base::SlotMap::default();
    let players = [(ids.insert(()), Vec3::new(8.5, -60.0, 8.5))];
    let table = table();
    let mut spawner = Spawner::default();
    let input = SpawnInput {
        players: &players,
        spawn_point: None,
        spawn_enemies: true,
        difficulty: Difficulty::Normal,
        // Night: dark enough for monsters under the open sky.
        env: Environment {
            sky_darken: 11,
            ..Environment::default()
        },
        limits: SpawnLimits::default(),
        thunder: crate::lightning::StrikeInput {
            spawn_mobs: true,
            clock_time: 0,
        },
        due: [true; 7],
    };
    level.set_entity_seed(7);
    for _ in 0..ticks {
        level.tick_time();
        match run {
            Some(run) => tick_tiled(
                &mut level,
                &table,
                &mut spawner,
                &input,
                run,
                &Phases::INLINE,
            ),
            None => tick(&mut level, &table, &mut spawner, &input, &Phases::INLINE),
        }
    }
    let mobs = level
        .entities
        .all_mobs()
        .filter_map(|(id, _)| level.entities.store.get(id))
        .map(|entity| {
            let p = entity.pos();
            let fixed = |v: f64| (v * 16.0).round() as i64;
            (entity.kind(), [fixed(p.x), fixed(p.y), fixed(p.z)])
        })
        .collect();
    (mobs, level.random().next_int())
}

fn tiles<'a>(fork: &'a Fork<'a>) -> TileRun<'a> {
    // The test world ticks the chunks around the origin: tiles of 2 × 2 chunks.
    TileRun::new(2, 0, fork)
}

/// The round on the world itself draws from the level's random in Vanilla's order: the
/// spawns of a seeded world are those of the code without parallel chunk ticks (the values
/// were taken from it; they change only when the spawn logic itself does).
#[test]
fn the_world_round_keeps_its_spawns() {
    let (mobs, next) = spawned(60, None);
    let digest = mobs.iter().fold(0u64, |h, (kind, p)| {
        let mut h = h.wrapping_mul(0x100_0000_01B3) ^ u64::from(kind.0);
        for v in p {
            let v = *v as u64;
            h = h.wrapping_mul(0x100_0000_01B3) ^ v;
        }
        h
    });
    assert_eq!((mobs.len(), digest, next), EXPECTED_WORLD_ROUND);
}

/// The number of mobs, the digest of their types and positions and the level random's
/// next value after 60 rounds.
/// (#217: `checkSpawnObstruction` tests entities that block building, pack members no
/// longer spawn inside each other; #257: the player ticket makes one more chunk ring block
/// ticking and a spawn candidate; #316: without data packs the variant registries are
/// empty, so farm animals draw no variant; #355: spawning only in entity ticking chunks,
/// starts up to the first free y, constant counts and spawn rules on the level random.)
const EXPECTED_WORLD_ROUND: (usize, u64, i32) = (82, 3_054_607_125_613_649_423, 412_310_588);

/// Rounds with `spawn_mobs` on, off, on with nothing due, off in a thunderstorm and on again:
/// the inhabited time of all chunks, the number of mobs and of lightning bolts with a digest of
/// their types and positions, and the next value of the level's random.
fn mixed_rounds(run: Option<&TileRun<'_>>) -> (i64, [usize; 2], u64, i32) {
    let mut level = flat_level();
    let mut ids: soulshale_base::SlotMap<EntityId, ()> = soulshale_base::SlotMap::default();
    let players = [
        (ids.insert(()), Vec3::new(8.5, -60.0, 8.5)),
        (ids.insert(()), Vec3::new(-70.5, -60.0, 40.5)),
    ];
    let table = table();
    let mut spawner = Spawner::default();
    level.set_entity_seed(7);
    for (ticks, spawn_mobs, due, storm) in [
        (3, true, true, false),
        (20, false, true, false),
        (20, true, false, false),
        (4000, false, true, true),
        (5, true, true, false),
    ] {
        level.set_weather(crate::state::survival::weather::LevelWeather {
            rain_level: f32::from(u8::from(storm)),
            thunder_level: f32::from(u8::from(storm)),
            ..level.weather()
        });
        let input = SpawnInput {
            players: &players,
            spawn_point: None,
            spawn_enemies: true,
            difficulty: Difficulty::Normal,
            env: Environment {
                sky_darken: 11,
                ..Environment::default()
            },
            limits: SpawnLimits {
                skip_out_of_reach: true,
                ..SpawnLimits::default()
            },
            thunder: crate::lightning::StrikeInput {
                spawn_mobs,
                clock_time: 0,
            },
            due: [due; 7],
        };
        for _ in 0..ticks {
            level.tick_time();
            let phases = &Phases::INLINE;
            match run {
                Some(run) => tick_tiled(&mut level, &table, &mut spawner, &input, run, phases),
                None => tick(&mut level, &table, &mut spawner, &input, phases),
            }
        }
    }
    let inhabited = (-20..20)
        .flat_map(|x| (-20..20).map(move |z| ChunkPos::new(x, z)))
        .filter_map(|c| level.chunks.inhabited_time(c))
        .sum();
    let (mut n, mut digest) = ([0; 2], 0u64);
    let store = &level.entities.store;
    for entity in store.ids().filter_map(|id| store.get(id)) {
        let p = entity.pos();
        n[usize::from(entity.kind() == e::LIGHTNING_BOLT)] += 1;
        for v in [f64::from(entity.kind().0), p.x, p.y, p.z] {
            digest = digest.wrapping_mul(0x100_0000_01B3) ^ v.to_bits();
        }
    }
    (inhabited, n, digest, level.random().next_int())
}

/// A round without spawn attempts leaves out only work nobody asks for: the values are those
/// of the code that prepared every round alike.
#[test]
fn rounds_without_spawn_attempts_keep_age_thunder_and_random() {
    let fork: &Fork<'_> = &inline_fork;
    assert_eq!(
        mixed_rounds(None),
        (327_888, [91, 2], 9_608_711_279_971_663_872, 2_016_859_359)
    );
    assert_eq!(
        mixed_rounds(Some(&tiles(fork))),
        (327_888, [89, 1], 5_943_449_686_361_767_936, -1_401_299_947)
    );
}

/// Packs wander up to 20 blocks from their start, across the 32-block tiles of this test:
/// the mobs land in several tiles, only in ticking chunks, and the tiles together respect
/// the mob cap up to one pack per tile.
#[test]
fn tiled_spawns_cross_tile_borders_and_stay_in_ticking_chunks() {
    let fork: &Fork<'_> = &inline_fork;
    let (mobs, _) = spawned(60, Some(&tiles(fork)));
    assert!(mobs.len() > 8, "{} mobs", mobs.len());
    let level = flat_level();
    let mut seen = std::collections::BTreeSet::new();
    for (_, p) in &mobs {
        let chunk = ChunkPos::new((p[0] >> 8) as i32, (p[2] >> 8) as i32);
        assert!(level.is_block_ticking(chunk), "mob in {chunk:?}");
        seen.insert(TilePos::of(chunk, 2));
    }
    assert!(seen.len() >= 3, "tiles {seen:?}");
    // The monster cap is 70; the tiles that spawn in the same tick can overshoot it by
    // their packs (a few of the tiles over the 9 × 9 block-ticking chunks of view 3).
    assert!(mobs.len() <= 70 + 6 * 12, "{} mobs", mobs.len());
}

/// One thread or many: the same mobs at the same places.
#[test]
fn tiled_spawns_do_not_depend_on_threads() {
    let threaded = |n: usize, job: &(dyn Fn(usize) + Sync)| {
        std::thread::scope(|scope| {
            for i in 0..n {
                scope.spawn(move || job(i));
            }
        });
    };
    let inline: &Fork<'_> = &inline_fork;
    let (a, _) = spawned(60, Some(&tiles(inline)));
    let (b, _) = spawned(60, Some(&tiles(&threaded)));
    assert_eq!(a, b);
    assert!(!a.is_empty(), "empty");
}

/// With everything in one tile or too few chunks the tiled round is the world round.
#[test]
fn a_tiled_round_that_does_not_apply_is_the_world_round() {
    let fork: &Fork<'_> = &inline_fork;
    let small = TileRun::new(2, 1_000_000, fork);
    assert_eq!(spawned(60, Some(&small)), spawned(60, None));
}

/// A player's headroom split between tiles by their share of the player's spawning chunks:
/// the parts add up to the headroom, are whole lots of 4 but for one, and over the ticks each
/// tile gets its proportional part.
#[test]
fn tiles_split_a_players_headroom_by_their_chunks() {
    let tiles = [100u32, 70, 60, 59];
    let all: u32 = tiles.iter().sum();
    for headroom in [0, 1, 3, 7, 10, 70, 289, 1000] {
        let mut got = [0i64; 4];
        for time in 0..i64::from(all) {
            let mut prior = 0;
            let parts: Vec<i32> = tiles
                .iter()
                .map(|&n| {
                    let p = natural::share(headroom, prior, n, all, time);
                    prior += n;
                    p
                })
                .collect();
            assert_eq!(parts.iter().sum::<i32>(), headroom, "{headroom} at {time}");
            assert!(
                parts.iter().filter(|&&p| p % 4 != 0).count() <= 1,
                "{parts:?}"
            );
            for (&p, g) in parts.iter().zip(&mut got) {
                *g += i64::from(p);
            }
        }
        // Over a full turn every tile got its proportional part, up to the short last lot.
        for (&g, &n) in got.iter().zip(&tiles) {
            let exact = i64::from(headroom) * i64::from(n);
            assert!(
                (g - exact).abs() <= 3 * i64::from(all),
                "{headroom}: {g} vs {exact}"
            );
        }
    }
    assert_eq!(natural::share(5, 0, 0, 0, 3), 0);
    assert_eq!(natural::share(-3, 0, 5, 10, 3), 0);
}

/// A flat generator whose chunk (0, 0) holds the start of an ocean monument over its blocks
/// below y 0, referenced from the chunks (0, 0) and (1, 0).
struct MonumentGenerator(soulshale_chunk::slots::FlatGenerator);

impl soulshale_chunk::slots::ChunkGenerator for MonumentGenerator {
    fn new_chunk(&self, pos: ChunkPos) -> soulshale_chunk::ProtoChunk {
        use soulshale_nbt::{Compound, List, Tag};
        let mut chunk = self.0.new_chunk(pos);
        if pos.z == 0 && (pos.x == 0 || pos.x == 1) {
            let mut structures = Compound::new();
            if pos.x == 0 {
                let piece = Compound::new().with("BB", vec![0, -64, 0, 15, -1, 15]);
                let start = Compound::new()
                    .with("id", "minecraft:monument")
                    .with("Children", List(vec![Tag::Compound(piece)]));
                structures.insert("starts", Compound::new().with("minecraft:monument", start));
            }
            structures.insert(
                "References",
                Compound::new().with("minecraft:monument", Tag::LongArray(vec![0])),
            );
            let tags = Compound::new().with("structures", structures);
            let mut bytes = Vec::new();
            soulshale_nbt::write::write_network_compound(&tags, &mut bytes)
                .expect("structure tags");
            chunk.extra = Some(bytes.into());
        }
        chunk
    }

    fn generate(
        &self,
        status: soulshale_chunk::slots::ChunkStatus,
        targets: &mut [soulshale_chunk::ProtoChunk],
        n: &mut soulshale_chunk::slots::Neighbours<'_>,
    ) {
        self.0.generate(status, targets, n);
    }
}

/// `mobsAt` as it was before structures were only looked up for biome lists with mobs.
fn mobs_at_reference<'t>(
    level: &Level,
    table: &'t SpawnTable,
    index: &mut super::super::structures::StructureIndex,
    category: Category,
    pos: BlockPos,
) -> &'t [SpawnEntry] {
    let mut overridden: Option<&'t [SpawnEntry]> = None;
    index.structures_at(level, pos, |name, in_piece, in_box| {
        if overridden.is_none()
            && let Some(o) = table
                .structures
                .get(name)
                .and_then(|o| o[category.index()].as_ref())
            && (if o.piece { in_piece } else { in_box })
        {
            overridden = Some(&o.spawns);
        }
    });
    overridden.unwrap_or_else(|| {
        table
            .biome(level.biome(pos))
            .map_or(&[], |b| &b.by_category[category.index()])
    })
}

#[test]
fn spawn_lists_skip_structures_only_where_no_override_can_matter() {
    let level = crate::level::tests::level_with(crate::block::Behaviours::vanilla(), |info| {
        std::sync::Arc::new(MonumentGenerator(
            soulshale_chunk::slots::FlatGenerator::classic(info),
        ))
    });
    let entry = |type_id| SpawnEntry {
        type_id,
        weight: 1,
        min: 1,
        max: 1,
        constant: true,
        provider: None,
    };
    let empty = |piece| StructureOverride {
        piece,
        spawns: Vec::new(),
    };
    // The monument empties axolotls and ambient spawns and spawns guardians.
    let mut overrides: [Option<StructureOverride>; 7] = Default::default();
    overrides[Category::Axolotls.index()] = Some(empty(false));
    overrides[Category::Ambient.index()] = Some(empty(true));
    overrides[Category::Monster.index()] = Some(StructureOverride {
        piece: false,
        spawns: vec![entry(e::GUARDIAN)],
    });
    let mut structures = FxHashMap::default();
    structures.insert(Box::from("minecraft:monument"), overrides);
    for axolotls in [false, true] {
        let mut plains = BiomeSpawns {
            name: "minecraft:plains".into(),
            ..BiomeSpawns::default()
        };
        if axolotls {
            plains.by_category[Category::Axolotls.index()] = vec![entry(e::AXOLOTL)];
        }
        plains.by_category[Category::Monster.index()] = vec![entry(e::ZOMBIE)];
        plains.by_category[Category::Creature.index()] = vec![entry(e::COW)];
        let table = SpawnTable::new(vec![plains], structures.clone());
        let (mut fast, mut full) = Default::default();
        let mut emptied = 0;
        for c in [
            Category::Axolotls,
            Category::Ambient,
            Category::Monster,
            Category::Creature,
            Category::WaterAmbient,
        ] {
            for x in (-8..40).step_by(3) {
                for y in [-64, -40, -2, -1, 0, 20] {
                    for z in (-8..24).step_by(5) {
                        let pos = BlockPos::new(x, y, z);
                        let got = natural::mobs_at(&level, &table, &mut fast, c, pos, None);
                        let want = mobs_at_reference(&level, &table, &mut full, c, pos);
                        assert_eq!(got, want, "{c:?} at {pos:?} (axolotls {axolotls})");
                        // With the chunk at hand the index answers the same.
                        let near = level.chunks.chunk(pos.chunk()).map(|c| &**c);
                        let got = natural::mobs_at(&level, &table, &mut fast, c, pos, near);
                        assert_eq!(got, want, "{c:?} at {pos:?} with its chunk");
                        emptied +=
                            usize::from(c == Category::Axolotls && axolotls && got.is_empty());
                    }
                }
            }
        }
        // With axolotls in the biome, the monument's box still empties their list.
        assert_eq!(emptied > 0, axolotls);
    }
}

#[test]
fn spawn_costs_read_the_biome_only_for_types_some_biome_charges() {
    let level = flat_level();
    let mut biomes = table().biomes;
    biomes[0].spawn_costs = vec![(e::ZOMBIE, 0.7, 0.15)];
    let table = SpawnTable::new(biomes, FxHashMap::default());
    for t in [e::ZOMBIE, e::SPIDER, e::COW, e::GHAST] {
        for pos in [
            BlockPos::new(0, -61, 0),
            BlockPos::new(37, 0, -20),
            BlockPos::new(-300, 80, 500),
        ] {
            let full = table
                .biome(rough_biome(&level, pos))
                .and_then(|b| b.spawn_cost(t));
            assert_eq!(spawn_cost(&level, &table, t, pos), full, "{t:?} at {pos:?}");
        }
    }
    assert!(spawn_cost(&level, &table, e::ZOMBIE, BlockPos::new(0, -61, 0)).is_some());
}

/// The first pack of a fresh chunk's animals (`spawnMobsForChunkGeneration`) when the chunk
/// has exactly one: its start column, from the chunk's decoration random.
fn only_pack_start(seed: i64, chunk: ChunkPos, probability: f32, total: i32) -> Option<(i32, i32)> {
    let mut random = LegacyRandom::new(seed);
    let a = random.next_long() | 1;
    let c = random.next_long() | 1;
    random.set_seed(
        i64::from(chunk.x * 16)
            .wrapping_mul(a)
            .wrapping_add(i64::from(chunk.z * 16).wrapping_mul(c))
            ^ seed,
    );
    if random.next_float() >= probability {
        return None;
    }
    let _ = random.next_int_bounded(total);
    let x = chunk.x * 16 + random.next_int_bounded(16);
    let z = chunk.z * 16 + random.next_int_bounded(16);
    // A pack stuck on its start draws nothing more: the next roll ends the chunk.
    (random.next_float() >= probability).then_some((x, z))
}

/// The classic flat world with, if given, dirt instead of grass in one column, and its
/// ground heightmaps filled (the test block facts know no motion blocking blocks).
struct GroundGenerator(soulshale_chunk::slots::FlatGenerator, Option<(i32, i32)>);

impl soulshale_chunk::slots::ChunkGenerator for GroundGenerator {
    fn new_chunk(&self, pos: ChunkPos) -> soulshale_chunk::ProtoChunk {
        use soulshale_chunk::HeightmapKind;
        let mut chunk = self.0.new_chunk(pos);
        if let Some((x, z)) = self.1
            && ChunkPos::new(x >> 4, z >> 4) == pos
        {
            let dirt = soulshale_data::block::ids::DIRT.default_state().0;
            chunk.chunk.set_block(
                (x & 15).cast_unsigned(),
                -61,
                (z & 15).cast_unsigned(),
                dirt,
            );
        }
        for kind in [
            HeightmapKind::MotionBlocking,
            HeightmapKind::MotionBlockingNoLeaves,
        ] {
            if let Some(map) = chunk.chunk.heightmaps_mut().get_mut(kind) {
                for z in 0..16 {
                    for x in 0..16 {
                        map.set(x, z, 4);
                    }
                }
            }
        }
        chunk
    }

    fn generate(
        &self,
        status: soulshale_chunk::slots::ChunkStatus,
        targets: &mut [soulshale_chunk::ProtoChunk],
        n: &mut soulshale_chunk::slots::Neighbours<'_>,
    ) {
        self.0.generate(status, targets, n);
    }
}

/// Chunk generation tries a blocked spot or one that fails the spawn rules again instead of
/// moving on (Vanilla's `continue` skips the step): a pack that starts off grass spawns no
/// animal at all, although grass surrounds its start.
#[test]
fn chunk_generation_packs_stay_on_a_failed_start() {
    let mut table = table();
    let probability = 0.1;
    if let Some(b) = table.biomes.first_mut() {
        b.creature_probability = probability;
    }
    let seed = 20_261_218;
    let (chunk, start) = (-2..=2)
        .flat_map(|cx| (-2..=2).map(move |cz| ChunkPos::new(cx, cz)))
        .find_map(|c| only_pack_start(seed, c, probability, 20).map(|s| (c, s)))
        .expect("a chunk with one pack");
    let run = |dirt: Option<(i32, i32)>| {
        let mut level =
            crate::level::tests::level_with(crate::block::Behaviours::vanilla(), |info| {
                std::sync::Arc::new(GroundGenerator(
                    soulshale_chunk::slots::FlatGenerator::classic(info),
                    dirt,
                ))
            });
        spawn_for_chunk_generation(
            &mut level,
            &table,
            &Environment::default(),
            chunk,
            (seed, &super::region_random_factory(seed, false)),
            Difficulty::Normal,
        );
        level.entities.all_mobs().count()
    };
    assert!(run(None) > 0, "the pack spawns on grass");
    assert_eq!(run(Some(start)), 0, "the pack stays on its start");
}

/// A level whose generated chunks start with animals, half of them or so.
fn generating_level() -> Level {
    use std::sync::Arc;

    let mut table = table();
    if let Some(b) = table.biomes.first_mut() {
        b.creature_probability = 0.5;
    }
    let mut level = crate::level::tests::level_with(crate::block::Behaviours::vanilla(), |info| {
        let flat = soulshale_chunk::slots::FlatGenerator::classic(info);
        Arc::new(GroundGenerator(flat, None))
    });
    level.chunks.take_generated(&mut Vec::new());
    level.generation_spawns = Some(crate::level::GenerationSpawns::new(
        Arc::new(table),
        20_261_224,
        false,
    ));
    level
}

/// A plugin finds the animals of a freshly generated chunk in its load event, as on Paper; they
/// are the ones, each once, that spawn later without a listener.
#[test]
fn generation_animals_are_there_in_the_load_event() {
    use crate::hooks::{Event, EventKind, GameHooks, HookWorld};
    use std::sync::{Arc, Mutex};

    type Animals = Vec<(EntityTypeId, [i64; 3])>;
    struct Seen(Mutex<Animals>);
    fn animals(level: &Level, chunk: Option<ChunkPos>) -> Animals {
        let store = &level.entities.store;
        let mut found: Animals = level
            .entities
            .all_mobs()
            .filter_map(|(id, _)| store.get(id))
            .map(|e| (e.kind(), e.pos()))
            .filter(|(_, p)| chunk.is_none_or(|c| BlockPos::containing(p.x, p.y, p.z).chunk() == c))
            .map(|(kind, p)| (kind, [p.x, p.y, p.z].map(|v| (v * 1000.0) as i64)))
            .collect();
        found.sort_unstable();
        found
    }
    impl GameHooks for Seen {
        fn wants(&self, kind: EventKind) -> bool {
            kind == EventKind::ChunkLoad
        }

        fn event(&self, world: HookWorld<'_>, event: &mut Event) {
            let chunk = ChunkPos::new(event.pos.x, event.pos.z);
            let found = animals(world.level.expect("the level"), Some(chunk));
            self.0.lock().expect("seen").extend(found);
        }
    }

    let run = |hooks: Option<Arc<Seen>>| {
        let mut level = generating_level();
        if let Some(hooks) = hooks {
            level.set_hooks(hooks);
        }
        level.chunks.add_ticket(ChunkPos::new(20, 0), 31);
        for _ in 0..4 {
            level.tick_chunk_runtime();
            spawn_generation_animals(&mut level);
            level.tick_entity_manager();
        }
        animals(&level, None)
    };
    let later = run(None);
    assert_ne!(later, []);
    let seen = Arc::new(Seen(Mutex::default()));
    assert_eq!(run(Some(Arc::clone(&seen))), later);
    let mut seen = std::mem::take(&mut *seen.0.lock().expect("seen"));
    seen.sort_unstable();
    assert_eq!(seen, later);
}

/// The animals of a freshly generated chunk look along their yaw with head and body, as Vanilla
/// loads them with the chunk.
#[test]
fn generation_animals_look_along_their_yaw() {
    let mut level = generating_level();
    level.chunks.add_ticket(ChunkPos::new(20, 0), 31);
    for _ in 0..4 {
        level.tick_chunk_runtime();
        spawn_generation_animals(&mut level);
    }
    let mut turned = 0;
    for (id, m) in level.entities.all_mobs() {
        let rot = level.entities.store.get(id).expect("the animal").rot();
        assert_eq!((rot.y_head_rot, m.y_body_rot), (rot.y_rot, rot.y_rot));
        turned += usize::from(rot.y_rot != 0.0);
    }
    assert!(turned > 0);
}

/// A chunk whose animals left it before a save would be made again with new ones: they are its
/// first change, whether they join before a plugin asks or after.
#[test]
fn animals_of_generation_are_a_first_change() {
    for joined in [true, false] {
        let mut level = generating_level();
        level.chunks.add_ticket(ChunkPos::new(20, 0), 31);
        let (mut animals, mut none) = (0, 0);
        for _ in 0..4 {
            level.tick_chunk_runtime();
            let mut new = Vec::new();
            level.chunks.for_each_full(&mut |pos| new.push(pos));
            new.retain(|&pos| level.chunks.generated_now(pos));
            if !joined {
                for &pos in &new {
                    assert_eq!(level.chunks.save_from_first_change(pos), Some(true));
                }
            }
            spawn_generation_animals(&mut level);
            for pos in new {
                let mut here = level.entities.store.sections().in_chunk(pos.x, pos.z);
                let empty = here.next().is_none();
                *(if empty { &mut none } else { &mut animals }) += 1;
                let waits = level.chunks.save_from_first_change(pos);
                assert_eq!(waits, Some(empty), "{pos:?}, joined before: {joined}");
            }
        }
        assert!(animals > 0 && none > 0, "{animals} {none}");
    }
}

/// `checkSpawnObstruction`: zombified piglins and iron golems need a place where no other mob
/// stands, ravagers only one without liquid. The entities may be taken out of the level.
#[test]
fn piglins_and_golems_do_not_spawn_into_other_mobs() {
    let mut level = flat_level();
    let at = Vec3::new(8.5, -60.0, 8.5);
    let env = Environment::default();
    let free = |level: &Level, ents: &crate::state::Entities, kind| {
        check_spawn_obstruction_among(level, ents, &env, &MobData::new(kind, 1), at)
    };
    let kinds = [Kind::ZombifiedPiglin, Kind::IronGolem, Kind::Ravager];
    assert_eq!(kinds.map(|k| free(&level, &level.entities, k)), [true; 3]);
    let cow = MobData::new(Kind::Cow, 2);
    add_mob(&mut level, cow, at, 0.0, SpawnReason::Natural);
    let expected = [false, false, true];
    assert_eq!(kinds.map(|k| free(&level, &level.entities, k)), expected);
    let ents = std::mem::take(&mut level.entities);
    assert_eq!(kinds.map(|k| free(&level, &ents, k)), expected);
}

/// `SpawnPlacementTypes`: no place outside the world border on the ground, in water or in lava;
/// types without restrictions do not ask for it.
#[test]
fn no_spawn_place_outside_the_world_border() {
    let mut level = flat_level();
    level.border.set_center(0.0, 0.0);
    level.border.set_size(20.0);
    let water = soulshale_data::block::ids::WATER.default_state();
    let lava = soulshale_data::block::ids::LAVA.default_state();
    for x in [9, 10] {
        level.set_block_and_update(BlockPos::new(x, -60, 4), water);
        level.set_block_and_update(BlockPos::new(x, -60, 8), lava);
    }
    for (kind, z, outside) in [
        (e::ZOMBIE, 0, false),
        (e::DROWNED, 4, false),
        (e::STRIDER, 8, false),
        (e::FOX, 0, true),
    ] {
        let ok = |x| spawn_position_ok(&level, kind, BlockPos::new(x, -60, z));
        assert_eq!((ok(9), ok(10)), (true, outside), "{}", kind.name());
    }
}
