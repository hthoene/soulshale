//! Every feature and placed feature of the Vanilla data pack parses, for all three dimensions,
//! and one area of each dimension decorates without panicking.

mod common;

use serde_json::json;
use soulshale_base::ChunkPos;
use soulshale_base::jcast;
use soulshale_worldgen::parts::SharedParts;
use soulshale_worldgen::template::StructureTemplateManager;
use soulshale_worldgen::{
    DimensionSpec, FlatSettings, NeighbourBiomes, ProtoChunk, ReferencedStarts, TerrainGenerator,
    TerrainJob,
};

fn generator(
    noise_settings: &str,
    biome_source: &serde_json::Value,
    min_y: i32,
    height: i32,
) -> TerrainGenerator {
    let spec = DimensionSpec {
        noise_settings,
        biome_source,
        min_y,
        height,
        has_sky_light: noise_settings == "minecraft:overworld",
    };
    TerrainGenerator::new(common::packs(), spec, 12345).expect("generator with features")
}

/// Generates the 5×5 chunks around `center` up to terrain and decorates the middle chunk, which it
/// returns.
fn decorate_one(generator: &TerrainGenerator, center: ChunkPos) -> ProtoChunk {
    let mut biomes: Vec<ProtoChunk> = (0..49)
        .map(|i| generator.new_chunk(ChunkPos::new(center.x + i % 7 - 3, center.z + i / 7 - 3)))
        .collect();
    generator.generate_biomes(&mut biomes);
    let at = |dx: i32, dz: i32| jcast::index((dz + 3) * 7 + dx + 3);
    let mut terrain = Vec::new();
    for dz in -1..=1 {
        for dx in -1..=1 {
            let neighbours = NeighbourBiomes::collect(|ox, oz| &biomes[at(dx + ox, dz + oz)]);
            terrain.push(TerrainJob {
                chunk: biomes[at(dx, dz)].clone(),
                neighbours,
                structures: ReferencedStarts::empty(),
                blender: None,
            });
        }
    }
    generator.generate_terrain(&mut terrain);
    let mut chunks: Vec<ProtoChunk> = terrain.into_iter().map(|j| j.chunk).collect();
    let area: [&mut ProtoChunk; 9] = chunks
        .iter_mut()
        .collect::<Vec<_>>()
        .try_into()
        .expect("nine chunks");
    generator.generate_features(area, &ReferencedStarts::empty());
    chunks.swap_remove(4)
}

/// Worlds with the same data packs read the same parsed features, structures and biomes, whatever
/// their seeds and dimensions, and generate as alone. Nothing of them outlives the worlds.
#[test]
fn worlds_share_what_no_seed_changes() {
    let packs = common::packs();
    let parts = SharedParts::new(std::sync::Arc::new(StructureTemplateManager::new(packs)));
    let build = |seed, dimension: &str, min_y, height, parts: &SharedParts| {
        let biome_source = json!({"type": "minecraft:multi_noise", "preset": dimension});
        let spec = DimensionSpec {
            noise_settings: dimension,
            biome_source: &biome_source,
            min_y,
            height,
            has_sky_light: true,
        };
        TerrainGenerator::with_parts(packs, spec, seed, parts).expect("generator")
    };
    let overworld = |seed, parts: &SharedParts| build(seed, "minecraft:overworld", -64, 384, parts);
    let first = overworld(1, &parts);
    let second = overworld(12345, &parts);
    let nether = build(1, "minecraft:nether", 0, 256, &parts);
    let features = |g: &TerrainGenerator| std::sync::Arc::as_ptr(&g.features().env.parsed);
    assert_eq!(features(&first), features(&second));
    assert_eq!(features(&first), features(&nether));
    assert!(std::ptr::eq(
        first.structures().structures(),
        nether.structures().structures()
    ));
    assert!(std::ptr::eq(first.biome_source(), second.biome_source()));
    assert!(std::ptr::eq(first.biomes(), second.biomes()));

    let alone = generator(
        "minecraft:overworld",
        &json!({"type": "minecraft:multi_noise", "preset": "minecraft:overworld"}),
        -64,
        384,
    );
    assert_ne!(features(&alone), features(&first));
    let center = ChunkPos::new(3, -7);
    let blocks = |g: &TerrainGenerator| {
        let chunk = decorate_one(g, center);
        let (x, z) = (center.min_block_x(), center.min_block_z());
        (0..384 * 256)
            .map(|i| chunk.block(x + i % 16, i / 256 - 64, z + i / 16 % 16))
            .collect::<Vec<_>>()
    };
    let (with_others, by_itself) = (blocks(&second), blocks(&alone));
    assert_eq!(with_others, by_itself);
    assert_ne!(blocks(&first), by_itself);

    let kept = std::sync::Arc::downgrade(&first.features().env.parsed);
    drop((first, second, nether));
    assert_eq!(kept.strong_count(), 0);
}

#[test]
fn all_dimensions_parse_and_decorate() {
    let overworld = generator(
        "minecraft:overworld",
        &json!({"type": "minecraft:multi_noise", "preset": "minecraft:overworld"}),
        -64,
        384,
    );
    decorate_one(&overworld, ChunkPos::new(0, 0));
    let nether = generator(
        "minecraft:nether",
        &json!({"type": "minecraft:multi_noise", "preset": "minecraft:nether"}),
        0,
        256,
    );
    decorate_one(&nether, ChunkPos::new(0, 0));
    let end = generator(
        "minecraft:end",
        &json!({"type": "minecraft:the_end"}),
        0,
        256,
    );
    decorate_one(&end, ChunkPos::new(0, 0));
}

/// A flat world whose layers start with air (an old flat world upgraded by Vanilla adds 64 air
/// layers below it) builds: the air layers become `fill_layer` features.
#[test]
fn flat_with_air_layers_builds() {
    let packs = common::packs();
    let settings = FlatSettings::from_json(&json!({
        "biome": "minecraft:plains",
        "layers": [
            {"block": "minecraft:air", "height": 64},
            {"block": "minecraft:bedrock", "height": 1},
            {"block": "minecraft:grass_block", "height": 1},
        ],
    }))
    .expect("flat settings");
    TerrainGenerator::flat_with_parts(
        packs,
        &settings,
        -64,
        384,
        true,
        12345,
        &SharedParts::new(std::sync::Arc::new(StructureTemplateManager::new(packs))),
    )
    .expect("flat generator with air layers");
}
