//! Features planned on copies of chunks ([`FeaturePlanner`]): every feature of the Vanilla pack
//! places what `/place feature` and the generation pipeline place, and what is particular to a
//! plan: what it gives, what it leaves, and how far it reads.

mod common;

use std::collections::BTreeSet;
use std::sync::{Arc, LazyLock};

use serde_json::{Value, json};
use soulshale_base::random::{DecorationRandom, LegacyRandom};
use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::slots::{
    Apart, BlockEntityData, ChunkGenerator, ChunkStatus, ProtoChunk as Stored, WorldInfo,
};
use soulshale_chunk::{HeightmapKind, Section};
use soulshale_data::block::{BlockId, BlockState, ids};
use soulshale_data::registry::BLOCK_ENTITY_TYPE;
use soulshale_datapack::LoadedPacks;
use soulshale_nbt::Tag;
use soulshale_world::area::ChunkArea;
use soulshale_worldgen::feature::region::FarBlocks;
use soulshale_worldgen::feature::{FeatureContext, place_placed};
use soulshale_worldgen::place::CommandFeature;
use soulshale_worldgen::slot::{
    FeaturePlan, FeaturePlanner, FeatureRequest, PlanError, PlannerWorld, prepare_plans,
};
use soulshale_worldgen::{DimensionSpec, ProtoChunk, TerrainGenerator, VanillaChunkGenerator};

const SEED: i64 = 372;
/// Chunks along each side of an area; the features start in its middle chunk.
const SIDE: i32 = 5;

/// The Vanilla pack and one with features that test a plan's borders.
static PACKS: LazyLock<Arc<LoadedPacks>> = LazyLock::new(|| {
    let folder = std::env::temp_dir().join(format!("soulshale-plans-{}", std::process::id()));
    let write = |path: &str, json: &Value| {
        let path = folder.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, json.to_string()).unwrap();
    };
    let block = |name: &str| json!({"type": "minecraft:simple_block", "to_place": name});
    write(
        "pack.mcmeta",
        &json!({"pack": {"description": "", "min_format": 1, "max_format": 9999}}),
    );
    write(
        "data/test/worldgen/feature/gold.json",
        &block("minecraft:gold_block"),
    );
    write(
        "data/test/worldgen/feature/chest.json",
        &block("minecraft:chest"),
    );
    // Gold where the block `chunks` chunks on along X and Z is a diamond block.
    for chunks in [1, 2, 3] {
        let step = |by: i32| json!({"type": "minecraft:offset", "x": by, "y": 0, "z": by});
        let mut placement = vec![step(16); chunks];
        placement.push(json!({
            "type": "minecraft:block_predicate_filter",
            "predicate": {"type": "minecraft:matching_blocks", "blocks": "minecraft:diamond_block"},
        }));
        placement.extend(vec![step(-16); chunks]);
        write(
            &format!("data/test/worldgen/placed_feature/look_{chunks}.json"),
            &json!({"feature": "test:gold", "placement": placement}),
        );
    }
    let packs = common::packs_with(&folder);
    std::fs::remove_dir_all(&folder).unwrap();
    Arc::new(packs)
});

/// The generator of a dimension with an area of its chunks around chunk 0, 0.
struct Dimension {
    generator: VanillaChunkGenerator,
    area: ChunkArea,
    planner: FeaturePlanner,
}

impl Dimension {
    fn new(name: &str) -> Self {
        let preset = |p: &str| json!({"type": "minecraft:multi_noise", "preset": p});
        let (noise_settings, source, min_y, height) = match name {
            "overworld" => (
                "minecraft:overworld",
                preset("minecraft:overworld"),
                -64,
                384,
            ),
            "the_nether" => ("minecraft:nether", preset("minecraft:nether"), 0, 256),
            _ => (
                "minecraft:end",
                json!({"type": "minecraft:the_end"}),
                0,
                256,
            ),
        };
        let spec = DimensionSpec {
            noise_settings,
            biome_source: &source,
            min_y,
            height,
            has_sky_light: name == "overworld",
        };
        let terrain = TerrainGenerator::new(&PACKS, spec, SEED).expect("generator");
        let biomes = terrain.biomes();
        let info = WorldInfo {
            dimension: format!("minecraft:{name}"),
            dir: std::env::temp_dir(),
            min_y,
            height: height.cast_unsigned(),
            seed: SEED,
            has_sky_light: name == "overworld",
            default_biome: biomes.id_of("minecraft:plains").expect("plains"),
            biomes: biomes.all().iter().map(|b| b.name.clone()).collect(),
            air: 0,
        };
        let generator = VanillaChunkGenerator::new(terrain, info);
        let apart = Apart {
            seed: None,
            structures: true,
            plugin: "test",
            own: None,
        };
        let corner = ChunkPos::new(-SIDE / 2, -SIDE / 2);
        let size = SIDE.cast_unsigned();
        let mut area = ChunkArea::new(generator.detached(&apart).unwrap(), corner, (size, size));
        while !area.finished() {
            area.advance().expect("does not fail");
        }
        let planner = FeaturePlanner::for_generator(Arc::clone(&PACKS), generator.shared());
        Dimension {
            generator,
            area,
            planner,
        }
    }

    fn chunk(&self, pos: ChunkPos) -> &Stored {
        self.area.chunk(pos).expect("a chunk of the area")
    }

    fn plan(&self, request: &FeatureRequest<'_>) -> Result<Option<FeaturePlan>, PlanError> {
        self.planner.plan(request, &|pos| self.area.chunk(pos))
    }

    /// The chunks of a square around chunk 0, 0 (`dz` outer), as `/place` copies them.
    fn protos(&self, radius: i32) -> Vec<ProtoChunk> {
        let square = square(radius);
        let copy = |pos: ChunkPos| {
            let chunk = &self.chunk(pos).chunk;
            ProtoChunk::from_sections(pos, chunk.min_y(), chunk.sections().to_vec(), true)
        };
        square.map(copy).collect()
    }

    fn set(&mut self, pos: BlockPos, block: BlockId) {
        let chunk = self.area.chunk_mut(pos.chunk()).expect("in the area");
        let [x, z] = [pos.x, pos.z].map(|c| (c & 15).cast_unsigned());
        chunk.chunk.set_block(x, pos.y, z, block.default_state().0);
    }

    fn take_over(&mut self, plan: FeaturePlan) {
        for chunk in plan.chunks {
            let pos = chunk.pos;
            *self.area.chunk_mut(pos).expect("in the area") = chunk;
        }
    }
}

impl FarBlocks for Dimension {
    fn far_block(&self, pos: BlockPos) -> Option<BlockState> {
        let [x, z] = [pos.x, pos.z].map(|c| (c & 15).cast_unsigned());
        let chunk = self.area.chunk(pos.chunk())?;
        Some(
            chunk
                .chunk
                .block(x, pos.y, z)
                .map_or(BlockState::AIR, BlockState),
        )
    }
}

fn square(radius: i32) -> impl Iterator<Item = ChunkPos> {
    (-radius..=radius).flat_map(move |z| (-radius..=radius).map(move |x| ChunkPos::new(x, z)))
}

fn random(seed: i64) -> DecorationRandom {
    DecorationRandom::legacy(LegacyRandom::new(seed))
}

fn configured(feature: &str, origin: BlockPos, seed: i64) -> FeatureRequest<'_> {
    FeatureRequest {
        feature,
        placed: false,
        any_biome: false,
        origin,
        seed,
    }
}

fn placed(feature: &str, min_y: i32, seed: i64) -> FeatureRequest<'_> {
    FeatureRequest {
        placed: true,
        ..configured(feature, BlockPos::new(0, min_y, 0), seed)
    }
}

type Blocks = BTreeSet<(i32, i32, i32, u16)>;

/// The blocks of `chunk` that are others than in `before`.
fn changes(before: &Stored, sections: &[Arc<Section>], out: &mut Blocks) {
    let min_y = before.chunk.min_y();
    let (mut old, mut new) = ([0; 4096], [0; 4096]);
    for ((was, is), section) in before.chunk.sections().iter().zip(sections).zip(0..) {
        if Arc::ptr_eq(was, is) {
            continue;
        }
        was.blocks().copy_to(&mut old);
        is.blocks().copy_to(&mut new);
        for ((was, is), at) in old.iter().zip(&new).zip(0..) {
            if was != is {
                let (x, z) = (
                    before.pos.x * 16 + (at & 15),
                    before.pos.z * 16 + (at >> 4 & 15),
                );
                out.insert((x, min_y + section * 16 + (at >> 8), z, *is));
            }
        }
    }
}

/// What the plan gives, checked against its own chunks.
fn given(dimension: &Dimension, plan: &FeaturePlan) -> Blocks {
    let list: Blocks = (plan.blocks.iter().map(|(p, s)| (p.x, p.y, p.z, s.0))).collect();
    assert_eq!(list.len(), plan.blocks.len(), "a block is given once");
    let mut made = Blocks::new();
    for chunk in &plan.chunks {
        changes(
            dimension.chunk(chunk.pos),
            chunk.chunk.sections(),
            &mut made,
        );
    }
    assert_eq!(list, made, "the plan's chunks have its blocks");
    list
}

/// What generation left in chunks of its own: the blocks, where block entities are new, and how
/// many entities the chunks hold.
fn made(
    dimension: &Dimension,
    protos: &[ProtoChunk],
) -> (Blocks, BTreeSet<(i32, i32, i32)>, usize) {
    let (mut blocks, mut tiles, mut entities) = (Blocks::new(), BTreeSet::new(), 0);
    for proto in protos {
        let pos = proto.pos();
        if pos.x.abs().max(pos.z.abs()) > 1 {
            continue;
        }
        let before = dimension.chunk(pos);
        changes(before, proto.sections(), &mut blocks);
        entities += proto.entities().len();
        for (at, data) in proto.block_entities() {
            let [x, z] = [at.x, at.z].map(|c| (c & 15).cast_unsigned());
            let was = BlockState(before.chunk.block(x, at.y, z).unwrap_or(0)).block();
            let dummy = data.get("id").and_then(Tag::as_str) == Some("DUMMY");
            if !dummy || was != proto.block(at.x, at.y, at.z).block() {
                tiles.insert((at.x, at.y, at.z));
            }
        }
    }
    (blocks, tiles, entities)
}

fn tiles(plan: &FeaturePlan) -> BTreeSet<(i32, i32, i32)> {
    for data in &plan.block_entities {
        assert!(data.kind.is_some(), "a type and no placeholder");
    }
    (plan
        .block_entities
        .iter()
        .map(|b| (b.pos.x, b.pos.y, b.pos.z)))
    .collect()
}

fn names(registry: &str) -> Vec<String> {
    let entries = PACKS.registry(registry).expect("registry").entries();
    entries
        .iter()
        .map(|entry| entry.id.clone())
        .filter(|id| !id.starts_with("test:"))
        .collect()
}

/// Every configured feature as `/place feature` places it on the same chunks.
fn check_configured(dimension: &Dimension) {
    let generator = dimension.generator.generator();
    let middle = dimension.chunk(ChunkPos::new(0, 0));
    let column = ProtoChunk::from_sections(
        middle.pos,
        middle.chunk.min_y(),
        middle.chunk.sections().to_vec(),
        true,
    );
    let surface = column.heightmap(HeightmapKind::WorldSurface, 7, 9) + 1;
    let mut worked = 0;
    for name in names("minecraft:worldgen/feature") {
        let id = Value::String(name.clone());
        let feature = CommandFeature::load(&generator, &PACKS, &id).expect("parses");
        for (y, seed) in [(surface, 1), (surface, 2), (20, 3), (50, 4)] {
            let origin = BlockPos::new(7, y, 9);
            let plan = dimension
                .plan(&configured(&name, origin, seed))
                .expect("runs");
            let mut protos = dimension.protos(2);
            let mut region = generator.region(protos.iter_mut().collect(), 2);
            region.set_far_blocks(Some(dimension));
            region.record_writes();
            let did = feature.place(&mut region, &mut random(seed), origin);
            let entities = region.take_entities().len();
            drop(region);
            assert_eq!(did, plan.is_some(), "{name} at {origin:?}");
            let Some(plan) = plan else {
                continue;
            };
            let (blocks, new_tiles, _) = made(dimension, &protos);
            assert_eq!(given(dimension, &plan), blocks, "{name} at {origin:?}");
            assert_eq!(tiles(&plan), new_tiles, "{name} at {origin:?}");
            assert_eq!(plan.entities.len(), entities, "{name} at {origin:?}");
            worked += usize::from(!blocks.is_empty());
        }
    }
    println!("{worked} runs of configured features changed blocks");
    assert!(worked > 50);
}

/// Every placed feature, ores too, as the features step places it on the same chunks.
fn check_placed(dimension: &Dimension) {
    let generator = dimension.generator.generator();
    let env = &generator.features().env;
    let min_y = dimension.chunk(ChunkPos::new(0, 0)).chunk.min_y();
    let (mut worked, mut ores) = (0, 0);
    for name in names("minecraft:worldgen/placed_feature") {
        let id = env
            .parsed
            .registry
            .placed_id(&name)
            .expect("parsed with the generator");
        for seed in [1, 2] {
            let request = placed(&name, min_y, seed);
            let plan = dimension.plan(&request).expect("runs");
            let mut protos = dimension.protos(1);
            let mut region = generator.feature_region(protos.iter_mut().collect());
            region.set_far_blocks(Some(dimension));
            let mut ctx = FeatureContext {
                level: &mut region,
                env,
                random: &mut random(seed),
            };
            let did = place_placed(&mut ctx, id, request.origin, Some(id));
            drop(region);
            assert_eq!(did, plan.is_some(), "{name}");
            if let Some(plan) = plan {
                let (blocks, new_tiles, entities) = made(dimension, &protos);
                assert_eq!(given(dimension, &plan), blocks, "{name}");
                assert_eq!(tiles(&plan), new_tiles, "{name}");
                assert_eq!(plan.entities.len(), entities, "{name}");
                worked += usize::from(!blocks.is_empty());
                ores += usize::from(name.contains(":ore_") && !blocks.is_empty());
            }
            let anywhere = FeatureRequest {
                any_biome: true,
                ..request
            };
            dimension.plan(&anywhere).expect("runs");
        }
    }
    println!("{worked} runs of placed features changed blocks, {ores} of ores");
    assert!(worked > 5 && ores > 0 || min_y == 0, "{worked} {ores}");
}

#[test]
fn overworld_features_equal_place_and_the_pipeline() {
    let dimension = Dimension::new("overworld");
    check_configured(&dimension);
    check_placed(&dimension);
}

#[test]
fn nether_features_equal_place_and_the_pipeline() {
    let dimension = Dimension::new("the_nether");
    check_configured(&dimension);
    check_placed(&dimension);
}

#[test]
fn end_features_equal_place_and_the_pipeline() {
    let dimension = Dimension::new("the_end");
    check_configured(&dimension);
    check_placed(&dimension);
}

#[test]
fn a_dungeon_has_its_spawner_and_chests_and_no_other_ones() {
    let mut dimension = Dimension::new("overworld");
    // Block entities that are there already, around where the rooms are.
    let kind = BLOCK_ENTITY_TYPE.id("minecraft:chest").expect("chest");
    for x in 0..16 {
        let pos = BlockPos::new(x, 100, 3);
        dimension.set(pos, ids::CHEST);
        let chunk = dimension.area.chunk_mut(pos.chunk()).unwrap();
        chunk.block_entities.push(BlockEntityData {
            pos,
            kind: Some(kind),
            nbt: Arc::from([10, 0]),
        });
    }
    let of = |plan: &FeaturePlan, name: &str| {
        let id = BLOCK_ENTITY_TYPE.id(name);
        plan.block_entities.iter().filter(|b| b.kind == id).count()
    };
    let room = (0..400).find_map(|seed| {
        let request = placed("minecraft:monster_room", -64, seed);
        let plan = dimension.plan(&request).expect("runs")?;
        let whole = of(&plan, "minecraft:mob_spawner") > 0 && of(&plan, "minecraft:chest") > 0;
        whole.then_some(plan)
    });
    let room = room.expect("a room with a chest");
    assert!(room.block_entities.iter().all(|b| b.pos.y != 100));
    for data in &room.block_entities {
        let mut nbt = &data.nbt[..];
        let tag = soulshale_nbt::read::read_network(&mut nbt, &mut soulshale_nbt::Budget::file());
        let Ok(Some(Tag::Compound(tag))) = tag else {
            panic!("the data of {:?}", data.pos);
        };
        let has = |key| tag.get(key).is_some();
        assert!(has("LootTable") || has("SpawnData"), "{tag:?}");
    }
    let before = room.blocks.len();
    dimension.take_over(room);
    let chunk = dimension.chunk(ChunkPos::new(0, 0));
    let kept = chunk
        .block_entities
        .iter()
        .filter(|b| b.pos.y == 100)
        .count();
    assert_eq!(kept, 16, "the area's own block entities stay");
    println!("a room of {before} blocks");
}

/// The next feature starts from what the last one left; the chunks given stay as they are.
#[test]
fn features_see_each_other_and_only_a_plan_changes() {
    let mut dimension = Dimension::new("overworld");
    let at = BlockPos::new(8, 200, 8);
    let gold = configured("test:gold", at, 0);
    let first = dimension.plan(&gold).unwrap().expect("placed");
    assert_eq!(first.blocks, [(at, ids::GOLD_BLOCK.default_state())]);
    let again = dimension.plan(&gold).unwrap().expect("placed");
    assert_eq!(again.blocks.len(), 1, "the first plan changed nothing");
    dimension.take_over(first);
    let seen = dimension.plan(&gold).unwrap().expect("placed");
    assert!(seen.blocks.is_empty(), "the block is there");

    // A chest over gold is new, one over a chest is the one that is there.
    let chest = configured("test:chest", at, 0);
    let new = dimension.plan(&chest).unwrap().expect("placed");
    assert_eq!((new.blocks.len(), new.block_entities.len()), (1, 1));
    dimension.take_over(new);
    let same = dimension.plan(&chest).unwrap().expect("placed");
    assert_eq!((same.blocks.len(), same.block_entities.len()), (0, 0));
    assert_eq!(same.chunks[4].block_entities.len(), 1);
    // As on a copy without the block entities: the chest is not told to be new.
    let kept = std::mem::take(&mut dimension.area.chunk_mut(at.chunk()).unwrap().block_entities);
    let without = dimension.plan(&chest).unwrap().expect("placed");
    assert_eq!((without.blocks.len(), without.block_entities.len()), (0, 0));
    dimension.area.chunk_mut(at.chunk()).unwrap().block_entities = kept;

    // Prepared chunks give the same.
    let ore = placed("minecraft:ore_coal_lower", -64, 5);
    let plain = dimension.plan(&ore).unwrap().expect("placed");
    for pos in square(2) {
        let chunk = dimension.area.chunk_mut(pos).unwrap();
        let before = chunk.clone();
        prepare_plans(chunk);
        assert_eq!(chunk.block_entities, before.block_entities);
        assert_eq!(chunk.extra, before.extra);
    }
    let prepared = dimension.plan(&ore).unwrap().expect("placed");
    assert_ne!(plain.blocks.len(), 0);
    assert_eq!(plain.blocks, prepared.blocks);
}

#[test]
fn a_placed_feature_asks_its_own_biome_rule() {
    let dimension = Dimension::new("overworld");
    // Only in mountains, of which there is none.
    let emeralds = |any_biome| {
        let plans = (0..16).filter_map(|seed| {
            let request = FeatureRequest {
                any_biome,
                ..placed("minecraft:ore_emerald", -64, seed)
            };
            dimension.plan(&request).expect("runs")
        });
        plans.map(|plan| plan.blocks.len()).sum::<usize>()
    };
    assert_eq!(emeralds(false), 0);
    assert!(emeralds(true) > 0, "the other rules let some through");
}

#[test]
fn a_plan_reads_the_area_and_not_beyond() {
    let mut dimension = Dimension::new("overworld");
    let y = 200;
    let look = |dimension: &Dimension, name: &str| dimension.plan(&placed(name, y, 0));
    // Inside the 3×3 chunks and in the area's ring around them.
    for (name, chunks) in [("test:look_1", 1), ("test:look_2", 2)] {
        assert!(look(&dimension, name).unwrap().is_none(), "{name} sees air");
        dimension.set(
            BlockPos::new(16 * chunks, y, 16 * chunks),
            ids::DIAMOND_BLOCK,
        );
        let plan = look(&dimension, name).unwrap().expect("sees the diamonds");
        assert_eq!(plan.blocks.len(), 1);
    }
    let beyond = look(&dimension, "test:look_3");
    assert!(matches!(beyond, Err(PlanError::OutOfReach)), "{beyond:?}");
    // And without the chunks a feature writes into there is no plan.
    let gold = configured("test:gold", BlockPos::new(16 * (SIDE / 2), y, 0), 0);
    assert!(matches!(dimension.plan(&gold), Err(PlanError::OutOfReach)));
    // What it would write beyond them is dropped.
    let mut request = placed("test:look_1", y, 0);
    request.origin = BlockPos::new(8, y, 8);
    dimension.set(BlockPos::new(24, y, 24), ids::DIAMOND_BLOCK);
    assert_eq!(
        dimension
            .plan(&request)
            .unwrap()
            .expect("placed")
            .blocks
            .len(),
        1
    );
    for (name, placed) in [
        ("test:none", false),
        ("test:gold", true),
        ("test:look_1", false),
    ] {
        let request = FeatureRequest {
            placed,
            ..configured(name, BlockPos::new(0, y, 0), 0)
        };
        assert!(
            matches!(dimension.plan(&request), Err(PlanError::Unknown)),
            "{name}"
        );
    }
}

/// A world without a built-in generator plans with tables of its own, and the same.
#[test]
fn a_world_without_a_generator_plans_the_same() {
    let dimension = Dimension::new("overworld");
    let generator = dimension.generator.generator();
    let world = PlannerWorld {
        biomes: Arc::new(generator.biomes().clone()),
        templates: Arc::clone(generator.templates()),
        seed: SEED,
        legacy_random: false,
        min_y: -64,
        height: 384,
        sea_level: 63,
        has_sky_light: true,
    };
    let own = FeaturePlanner::without_generator(Arc::clone(&PACKS), world);
    assert!(
        !own.built_tables(),
        "nothing is built before the first plan"
    );
    let mut worked = 0;
    let all = names("minecraft:worldgen/placed_feature");
    for (round, name) in all.iter().enumerate() {
        let request = placed(name, -64, 9);
        let here = dimension.plan(&request).expect("runs");
        let there = own
            .plan(&request, &|pos| dimension.area.chunk(pos))
            .expect("runs");
        let blocks = |plan: Option<FeaturePlan>| plan.map(|plan| plan.blocks);
        let (here, there) = (blocks(here), blocks(there));
        assert_eq!(here, there, "{name}");
        worked += usize::from(here.is_some_and(|blocks| !blocks.is_empty()));
        if round == all.len() / 2 {
            assert!(own.built_tables() && !own.built_tables());
            own.release();
        }
    }
    assert!(own.built_tables(), "released ones are built again");
    assert!(worked > 5);
    assert_eq!(
        dimension.chunk(ChunkPos::new(0, 0)).status,
        ChunkStatus::Features
    );
}
