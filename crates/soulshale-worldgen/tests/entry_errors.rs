//! An error in a registry entry names that entry, not only what uses it.

#[allow(dead_code, reason = "shared by several test crates; each uses a part")]
mod common;

use soulshale_worldgen::{DimensionSpec, TerrainGenerator};

#[test]
fn an_error_names_the_entry_it_is_in() {
    let folder =
        std::env::temp_dir().join(format!("soulshale-entry-errors-{}", std::process::id()));
    let cases = [
        ("biome", "plains", r#"{"temperature": "warm"}"#),
        ("carver", "cave", "{}"),
        ("density_function", "overworld/continents", "{}"),
        ("feature", "ore_dirt", "{}"),
        ("material_rule", "overworld", "{}"),
        ("noise", "temperature", "{}"),
        ("noise_settings", "overworld", "{}"),
        ("placed_feature", "ore_dirt", "{}"),
        ("structure", "mineshaft", "{}"),
        ("structure_set", "mineshafts", "{}"),
        ("template_pool", "village/plains/houses", "{}"),
    ];
    let source =
        serde_json::json!({"type": "minecraft:multi_noise", "preset": "minecraft:overworld"});
    for (registry, id, json) in cases {
        let file = folder.join(format!("data/minecraft/worldgen/{registry}/{id}.json"));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, json).unwrap();
        let packs = common::packs_with(&folder);
        std::fs::remove_dir_all(&folder).unwrap();
        let spec = DimensionSpec {
            noise_settings: "minecraft:overworld",
            biome_source: &source,
            min_y: -64,
            height: 384,
            has_sky_light: true,
        };
        let error = TerrainGenerator::new(&packs, spec, 0).expect_err(registry);
        let entry = error
            .entry()
            .unwrap_or_else(|| panic!("{registry}: {error}"));
        assert_eq!(
            entry.registry,
            format!("minecraft:worldgen/{registry}"),
            "{error}"
        );
        assert_eq!(entry.id, format!("minecraft:{id}"), "{error}");
    }
}
