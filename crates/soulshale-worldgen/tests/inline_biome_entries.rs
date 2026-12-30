//! Carvers and placed features written directly into a biome generate the chunks their ids do.

mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use common::dimension::Dimension;
use serde_json::{Value, json};
use soulshale_base::ChunkPos;
use soulshale_datapack::LoadedPacks;
use soulshale_worldgen::carver::CarverRef;

const PLAINS: &str = "minecraft:plains";

fn entry(packs: &LoadedPacks, registry: &str, id: &Value) -> Value {
    let id = id.as_str().expect("an id");
    let entry = packs.registry(registry).unwrap().get(id).unwrap();
    serde_json::from_str(entry.json.get()).unwrap()
}

/// The Vanilla pack with `biomes` on top.
fn packs_with_biomes(name: &str, biomes: &[(&str, Value)]) -> Arc<LoadedPacks> {
    let folder: PathBuf =
        std::env::temp_dir().join(format!("ss-inline-{name}-{}", std::process::id()));
    let files = folder.join("data/minecraft/worldgen/biome");
    fs::create_dir_all(&files).unwrap();
    let meta = json!({"pack": {"description": "", "min_format": 1, "max_format": 9999}});
    fs::write(folder.join("pack.mcmeta"), meta.to_string()).unwrap();
    for (biome, json) in biomes {
        fs::write(files.join(format!("{biome}.json")), json.to_string()).unwrap();
    }
    let packs = common::packs_with(&folder);
    fs::remove_dir_all(&folder).unwrap();
    Arc::new(packs)
}

/// Plains with its carvers and features in place: a list that mixes ids and carvers in place,
/// placed features in place, every second one with its feature in place too.
fn inline_plains(packs: &LoadedPacks) -> Value {
    let mut plains = entry(packs, "minecraft:worldgen/biome", &json!(PLAINS));
    let carvers = plains["carvers"].as_array_mut().unwrap();
    for carver in carvers.iter_mut().skip(1) {
        *carver = entry(packs, "minecraft:worldgen/carver", carver);
    }
    let steps = plains["features"].as_array_mut().unwrap();
    let placed = steps.iter_mut().flat_map(|s| s.as_array_mut().unwrap());
    for (index, placed) in placed.enumerate() {
        *placed = entry(packs, "minecraft:worldgen/placed_feature", placed);
        if index % 2 == 0 && placed["feature"].is_string() {
            placed["feature"] = entry(packs, "minecraft:worldgen/feature", &placed["feature"]);
        }
    }
    plains
}

#[test]
fn entries_in_place_generate_like_their_ids() {
    let ids = Arc::new(common::own_packs());
    let inline = packs_with_biomes("plains", &[("plains", inline_plains(&ids))]);
    let [ids, inline] = [&ids, &inline].map(|packs| Dimension::new("plains", packs, 5));
    let biomes = inline.generator.generator();
    let plains = biomes.biomes().id_of(PLAINS).unwrap();
    let carvers = &biomes.biomes().get(plains).carvers;
    assert!(matches!(
        carvers[..],
        [CarverRef::Id(_), CarverRef::Inline(_), CarverRef::Inline(_)]
    ));
    for (x, z) in (-2..=2).flat_map(|x| (-2..=2).map(move |z| (x, z))) {
        let pos = ChunkPos::new(x, z);
        let [a, b] = [&ids, &inline].map(|d| d.chunk(pos).chunk.sections());
        assert!(a == b, "chunk {pos:?} differs");
    }
}

/// `hasFeature` compares by value: the same placed feature in place in two biomes is a feature of
/// both, unless a part of it has no `equals` in Vanilla (`HeightProvider`s, for example).
#[test]
fn equal_features_in_place_belong_to_every_biome_with_one() {
    let ids = common::own_packs();
    let biome = |name: &str| {
        let id = json!(format!("minecraft:{name}"));
        let mut biome = entry(&ids, "minecraft:worldgen/biome", &id);
        let height = json!({"type": "minecraft:uniform",
            "min_inclusive": {"absolute": 0}, "max_inclusive": {"absolute": 9}});
        biome["features"] = json!([[
            {"feature": "minecraft:ore_dirt", "placement": [
                {"type": "minecraft:count", "count": 2}, {"type": "minecraft:biome"}]},
            {"feature": "minecraft:ore_dirt", "placement": [
                {"type": "minecraft:height_range", "height": height}]},
        ]]);
        biome
    };
    let packs = packs_with_biomes(
        "equal",
        &[("plains", biome("plains")), ("desert", biome("desert"))],
    );
    let dimension = Dimension::new("plains", &packs, 1);
    let generator = dimension.generator.generator();
    let parsed = &generator.features().env.parsed;
    let id = |name: &str| usize::from(generator.biomes().id_of(name).unwrap());
    let (plains, desert) = (id(PLAINS), id("minecraft:desert"));
    let [by_value, by_identity] = parsed.biome_steps[plains][0][..] else {
        panic!("two features")
    };
    let desert = &parsed.biome_feature_sets[desert];
    assert!(desert.contains(&by_value));
    assert!(!desert.contains(&by_identity));
}
