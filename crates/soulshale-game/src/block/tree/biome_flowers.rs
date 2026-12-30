//! The flowers bone meal grows in a biome (`BiomeGenerationSettings.getBoneMealFeatures`).
//!
//! Read from the data packs' JSON: only the flowers are parsed, not every feature of every biome.

use serde_json::Value;
use soulshale_base::hash::FxHashMap;
use soulshale_data::names::registry::{WORLDGEN_FEATURE, WORLDGEN_PLACED_FEATURE};
use soulshale_data::names::worldgen::feature_type;
use soulshale_data::registry::{HolderSetRef, qualify};
use soulshale_datapack::LoadedPacks;
use soulshale_worldgen::biome::BiomeRegistry;
use soulshale_worldgen::feature::{FeatureId, FeatureParser};

/// Per biome, in step order: the feature of each placed feature and the features inside it that
/// are in `#can_spawn_from_bone_meal`, repeated as often as they come up, as Vanilla picks one of
/// the list.
pub(super) fn features(
    packs: &LoadedPacks,
    biomes: &BiomeRegistry,
    parser: &mut FeatureParser<'_>,
) -> Vec<Vec<FeatureId>> {
    let mut flowers = Flowers {
        packs,
        tag: tag(
            packs,
            WORLDGEN_FEATURE,
            soulshale_data::tags::feature::CAN_SPAWN_FROM_BONE_MEAL.name(),
        ),
        placed: FxHashMap::default(),
    };
    biomes
        .all()
        .iter()
        .map(|biome| {
            let mut names = Vec::new();
            for step in &biome.features(packs).unwrap_or_default() {
                // No list: left out like in `FeatureParser::biome_steps`.
                if step.is_array() || step.as_str().is_some_and(|s| s.starts_with('#')) {
                    for placed in &placed_set(packs, step) {
                        let found = flowers.of_placed(placed);
                        // A broken one is left out there, too.
                        if placed.is_string() || found.is_empty() || parser.placed(placed).is_ok() {
                            names.extend(found);
                        }
                    }
                }
            }
            names
                .into_iter()
                .filter_map(|name| parser.feature(&Value::String(name)).ok())
                .collect()
        })
        .collect()
}

/// The entries of the tag `name` of `registry`.
fn tag<'a>(packs: &'a LoadedPacks, registry: &str, name: &str) -> &'a [String] {
    packs
        .tags(registry)
        .and_then(|tags| tags.get(name))
        .map_or(&[], Vec::as_slice)
}

/// The entries of a `HolderSet<PlacedFeature>`: a list, one or a `#tag`.
fn placed_set(packs: &LoadedPacks, json: &Value) -> Vec<Value> {
    if let Value::Array(list) = json {
        return list.clone();
    }
    match json.as_str().map(HolderSetRef::parse) {
        Some(HolderSetRef::Tag(name)) => tag(packs, WORLDGEN_PLACED_FEATURE, &name)
            .iter()
            .cloned()
            .map(Value::String)
            .collect(),
        _ => vec![json.clone()],
    }
}

/// Collects the names of the flowers inside placed features.
struct Flowers<'a> {
    packs: &'a LoadedPacks,
    /// `#can_spawn_from_bone_meal`.
    tag: &'a [String],
    /// The flowers of the named placed features read so far.
    placed: FxHashMap<String, Vec<String>>,
}

impl Flowers<'_> {
    fn entry(&self, registry: &str, name: &str) -> Option<Value> {
        let entry = self.packs.registry(registry)?.get(name)?;
        serde_json::from_str(entry.json.get()).ok()
    }

    /// `PlacedFeature.getFeatures()` of a `Holder<PlacedFeature>`: its feature, then the ones
    /// inside it.
    fn of_placed(&mut self, holder: &Value) -> Vec<String> {
        let Some(name) = holder.as_str() else {
            return self.of_feature(&holder["feature"]);
        };
        let name = qualify(name).into_owned();
        if let Some(known) = self.placed.get(&name) {
            return known.clone();
        }
        // Known as empty meanwhile: a feature that contains itself ends here.
        self.placed.insert(name.clone(), Vec::new());
        let found = self
            .entry(WORLDGEN_PLACED_FEATURE, &name)
            .map(|placed| self.of_feature(&placed["feature"]))
            .unwrap_or_default();
        self.placed.insert(name, found.clone());
        found
    }

    /// The flowers of a `Holder<Feature>`: itself, if it is one by its name, then those of
    /// `Feature.getSubFeatures()`.
    fn of_feature(&mut self, holder: &Value) -> Vec<String> {
        let mut found = Vec::new();
        let named;
        let feature = match holder.as_str() {
            None => holder,
            Some(name) => {
                let name = qualify(name).into_owned();
                named = self.entry(WORLDGEN_FEATURE, &name).unwrap_or_default();
                if self.tag.contains(&name) {
                    found.push(name);
                }
                &named
            }
        };
        for placed in self.inside(feature) {
            found.extend(self.of_placed(&placed));
        }
        found
    }

    /// The placed features `getSubFeatures()` goes through, in its order. Only these types
    /// have any in Vanilla: the ones that place a feature of their own beside their blocks
    /// (`root_system`, `vegetation_patch`, …) do not name it.
    fn inside(&self, feature: &Value) -> Vec<Value> {
        let kind = feature["type"].as_str().map(qualify);
        let list = &feature["features"];
        let entries = |field: &str| -> Vec<Value> {
            let entries = list.as_array().into_iter().flatten();
            entries.map(|entry| entry[field].clone()).collect()
        };
        match kind.as_deref() {
            Some(
                feature_type::OVERLAY
                | feature_type::SEQUENCE
                | feature_type::SIMPLE_RANDOM_SELECTOR,
            ) => placed_set(self.packs, list),
            Some(feature_type::RANDOM_BOOLEAN_SELECTOR) => {
                vec![
                    feature["feature_true"].clone(),
                    feature["feature_false"].clone(),
                ]
            }
            Some(feature_type::RANDOM_SELECTOR) => {
                let mut placed = entries("feature");
                placed.push(feature["default"].clone());
                placed
            }
            Some(feature_type::WEIGHTED_RANDOM_SELECTOR) => entries("data"),
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mob::variants::tests::vanilla_pack;
    use serde_json::json;
    use soulshale_platform::fs;
    use std::path::{Path, PathBuf};

    fn read(file: &str) -> Value {
        let file = vanilla_pack().join("data/minecraft/worldgen").join(file);
        serde_json::from_slice(&fs::read(file).unwrap()).unwrap()
    }

    /// The flowers of every biome, with a data pack that has `plains` on top of Vanilla's.
    fn flowers(name: &str, plains: Option<&Value>) -> Vec<(String, Vec<String>)> {
        let vanilla = vanilla_pack();
        let custom: PathBuf =
            std::env::temp_dir().join(format!("ss-flowers-{name}-{}", std::process::id()));
        let mut folders: Vec<&Path> = vec![&vanilla];
        if let Some(plains) = plains {
            let dir = custom.join("data/minecraft/worldgen/biome");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("plains.json"), plains.to_string()).unwrap();
            folders.push(&custom);
        }
        let packs = soulshale_datapack::load(&folders).unwrap();
        fs::remove_dir_all(&custom).ok();
        let biomes = BiomeRegistry::load(&packs).unwrap();
        let mut parser = FeatureParser::new(&packs, &biomes);
        let lists = features(&packs, &biomes, &mut parser);
        let features = parser.finish();
        let name = |&id: &FeatureId| features.feature_name(id).unwrap().to_owned();
        let lists = lists.iter().map(|list| list.iter().map(name).collect());
        let ids = biomes.all().iter().map(|biome| biome.name.clone());
        ids.zip(lists).collect()
    }

    fn plains_flowers(name: &str, plains: &Value) -> Vec<String> {
        let mut all = flowers(name, Some(plains));
        let plains = all.iter().position(|(b, _)| b == "minecraft:plains");
        all.swap_remove(plains.unwrap()).1
    }

    /// Vanilla's own biomes hold no flower inside another feature: each has the flowers its
    /// placed features name themselves.
    #[test]
    fn vanilla_biomes_have_the_flowers_they_name() {
        let tag = vanilla_pack()
            .join("data/minecraft/tags/worldgen/feature/can_spawn_from_bone_meal.json");
        let tag: Value = serde_json::from_slice(&fs::read(tag).unwrap()).unwrap();
        let tag = tag["values"].as_array().unwrap();
        let mut some = 0;
        for (biome, found) in flowers("vanilla", None) {
            let biome = read(&format!("biome/{}.json", &biome["minecraft:".len()..]));
            let steps = biome["features"].as_array().unwrap().iter();
            let named: Vec<String> = steps
                .flat_map(|step| step.as_array().unwrap())
                .map(|id| &id.as_str().unwrap()["minecraft:".len()..])
                .map(|id| read(&format!("placed_feature/{id}.json"))["feature"].clone())
                .filter(|feature| tag.contains(feature))
                .map(|feature| feature.as_str().unwrap().to_owned())
                .collect();
            some += usize::from(!named.is_empty());
            assert_eq!(found, named);
        }
        assert!(some > 20, "{some} biomes with flowers");
    }

    /// A placed feature written directly into a biome gives bone meal the flowers its id does.
    #[test]
    fn placed_features_in_place_count() {
        let mut plains = read("biome/plains.json");
        let by_id = plains_flowers("id", &plains);
        for step in plains["features"].as_array_mut().unwrap() {
            for placed in step.as_array_mut().unwrap() {
                let id = &placed.as_str().unwrap()["minecraft:".len()..];
                *placed = read(&format!("placed_feature/{id}.json"));
            }
        }
        assert_ne!(by_id, Vec::<String>::new());
        assert_eq!(plains_flowers("in-place", &plains), by_id);
    }

    /// Flowers inside selectors and the like count in the order of `getSubFeatures()`, repeated
    /// ones each time; those of a broken placed feature do not.
    #[test]
    fn flowers_inside_other_features_count() {
        let flower = |name: &str| json!({"feature": format!("minecraft:{name}"), "placement": []});
        let placed = |feature: Value| json!({"feature": feature, "placement": []});
        let mut plains = read("biome/plains.json");
        plains["features"] = json!([[
            placed(json!({
                "type": "minecraft:random_selector",
                "features": [
                    {"feature": flower("flower_swamp"), "chance": 0.5},
                    {"feature": placed(json!({
                        "type": "minecraft:random_boolean_selector",
                        "feature_true": flower("flower_cherry"),
                        "feature_false": "minecraft:flower_default",
                    })), "chance": 0.5},
                ],
                "default": flower("flower_meadow"),
            })),
            placed(json!({
                "type": "minecraft:sequence",
                "features": [flower("flower_swamp"), flower("ore_dirt")],
            })),
            {"feature": "minecraft:flower_plain"},
        ], [
            placed(json!({
                "type": "minecraft:weighted_random_selector",
                "features": [{"data": flower("wildflower"), "weight": 3}],
            })),
            placed(json!({
                "type": "minecraft:simple_random_selector",
                "features": placed(json!({
                    "type": "minecraft:overlay",
                    "features": [flower("flower_pale_garden")],
                })),
            })),
        ]]);
        let expected = [
            "flower_swamp",
            "flower_cherry",
            "flower_default",
            "flower_meadow",
            "flower_swamp",
            "wildflower",
            "flower_pale_garden",
        ];
        assert_eq!(
            plains_flowers("inside", &plains),
            expected.map(|name| format!("minecraft:{name}"))
        );
    }
}
