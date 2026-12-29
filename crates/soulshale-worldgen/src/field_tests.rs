//! No field Vanilla reads in a world generation file is ignored (#2872).
//!
//! `tests/goldens/worldgen_fields.json` lists every field Vanilla's codecs ask for, by the kind of
//! object, with a place where each kind occurs (`WorldgenFieldsGoldens.java`). Here every one of
//! them gets a nonsense value, which Vanilla refuses: a parser that takes it does not read the
//! field, or replaces a broken value by the default without a word. When a new Minecraft version adds a field, the new golden makes this test fail until
//! the field is read or named here with a reason. At runtime unknown fields are ignored like in
//! Vanilla.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{Value, json};
use soulshale_datapack::LoadedPacks;

use crate::biome::{BiomeRegistry, BiomeSource};
use crate::carver::WorldCarver;
use crate::density::DensityParser;
use crate::feature::{FeatureParser, ParsedFeatures};
use crate::material::rules::MaterialRules;
use crate::noise::NormalNoise;
use crate::settings::NoiseGeneratorSettings;
use crate::structure::StructureParser;
use crate::structure::kinds::jigsaw::pools::PoolsBuilder;
use crate::template::StructureTemplateManager;
use crate::test_support::{golden, packs};
use crate::{Error, FlatSettings};

/// The nonsense of `WorldgenFieldsGoldens.NONSENSE` that no field takes: names that are no
/// identifiers are not checked everywhere.
fn nonsense() -> Value {
    json!([[[]]])
}

const DIMENSION_TYPE: &str = "minecraft:dimension_type";

/// The fields a generator does not read, or not here: in files of this registry, in the part of
/// the file below this field ("" for the whole file), with who reads them. Fields Vanilla adds
/// there are not in the list, so they make the test fail too; "*" is for functions that other
/// files cover.
const ELSEWHERE: &[(&str, &str, &str)] = &[
    // The server: `dimensions.rs`, `world_setup.rs`, `world_setup/spawn_table.rs`. The look and
    // the sounds are the client's, which gets the entry as it is.
    (
        DIMENSION_TYPE,
        "",
        "ambient_light attributes cardinal_light coordinate_scale default_clock has_ceiling \
         has_ender_dragon_fight has_fixed_time has_skylight height infiniburn logical_height min_y \
         monster_spawn_block_light_limit monster_spawn_light_level skybox timelines",
    ),
    (
        DIMENSION_TYPE,
        "monster_spawn_light_level",
        "max_inclusive min_inclusive type",
    ),
    (DIMENSION_TYPE, "attributes", ATTRIBUTES),
    ("minecraft:worldgen/biome", "", "attributes effects"),
    ("minecraft:worldgen/biome", "attributes", ATTRIBUTES),
    (
        "minecraft:worldgen/biome",
        "effects",
        "dry_foliage_color foliage_color grass_color grass_color_modifier water_color",
    ),
    (
        "minecraft:worldgen/structure",
        "spawn_overrides",
        "bounding_box count spawns type weight",
    ),
    ("minecraft:dimension", "", "type"),
    ("minecraft:worldgen/world_preset", "dimensions", "type"),
    // The client's list of presets.
    (
        "minecraft:worldgen/flat_level_generator_preset",
        "",
        "display",
    ),
    // Only shown on the debug screen of a server in development.
    ("minecraft:worldgen/noise_settings", "", "debug_functions"),
    ("minecraft:worldgen/noise_settings", "debug_functions", "*"),
    // `MaterialRules` keeps the functions of an ore vein for the generator, which parses them.
    (
        "minecraft:worldgen/material_rule",
        "",
        "density filler_gap richness",
    ),
    // Vanilla throws in the constructor of the test; here the rule gets no position test.
    (
        "minecraft:worldgen/processor_list",
        "processors",
        "max_dist",
    ),
];

/// The fields inside the environment attributes of the Vanilla files.
const ATTRIBUTES: &str = "additions argument block_search_extent bold can_set_spawn can_sleep \
     charge click_event color count creative default destroy_on_leave destroy_on_use energy_budget \
     error_message extra fallback font hover_event insertion italic loop max_delay max_inclusive \
     min_delay min_inclusive modifier mood obfuscated offset particle probability \
     replace_current_music shadow_color sound spawn_costs spawns_by_category strikethrough text \
     tick_chance tick_delay translate type underlined underwater weight with";

fn elsewhere(registry: &str, place: &[String], field: &str) -> bool {
    let part = place.first().map_or("", String::as_str);
    ELSEWHERE.iter().any(|(of, below, fields)| {
        (*of, *below) == (registry, part)
            && fields.split_whitespace().any(|f| f == field || f == "*")
    })
}

/// Broken values Vanilla goes on with and Soulshale refuses: Vanilla logs them and leaves the
/// rest of the list out (biomes) or fails later (`property`).
const REFUSED: &[(&str, &str)] = &[
    ("minecraft:worldgen/biome", "carvers"),
    ("minecraft:worldgen/biome", "features"),
    ("minecraft:worldgen/block_state_provider", "property"),
    ("minecraft:worldgen/feature", "property"),
];

struct Readers<'a> {
    packs: &'a LoadedPacks,
    biomes: &'a BiomeRegistry,
    features: &'a ParsedFeatures,
    templates: &'a Arc<StructureTemplateManager>,
}

impl Readers<'_> {
    fn material_rule(&self, json: &Value) -> Result<(), Error> {
        MaterialRules::parse(self.packs, json, &|id| self.biomes.id_of(id)).map(drop)
    }

    fn dimension(&self, json: &Value) -> Result<(), Error> {
        let generator = &json["generator"];
        match generator["type"].as_str() {
            Some("minecraft:noise") => {
                BiomeSource::from_json(&generator["biome_source"], self.packs, self.biomes)?;
                NoiseGeneratorSettings::from_holder(self.packs, &generator["settings"]).map(drop)
            }
            Some("minecraft:flat") => FlatSettings::from_json(&generator["settings"]).map(drop),
            Some("minecraft:debug") => Ok(()),
            _ => Err(Error::new("no generator")),
        }
    }

    /// Reads a file of `registry` like a world generator does.
    fn read(&self, registry: &str, json: &Value) -> Result<(), Error> {
        let (packs, biomes) = (self.packs, self.biomes);
        let mut features = FeatureParser::new(packs, biomes).with_templates(self.templates);
        let mut structures =
            StructureParser::new(packs, biomes, self.features).with_templates(self.templates);
        match registry.trim_start_matches("minecraft:worldgen/") {
            "biome" => {
                let biome = crate::biome::BiomeData::from_json("test", 0, json, packs)?;
                drop(biome);
                for step in json["features"].as_array().into_iter().flatten() {
                    features.placed_list(step)?;
                }
                Ok(())
            }
            "block_state_provider" => features.state_provider(json).map(drop),
            "carver" => WorldCarver::from_json(json).map(drop),
            "density_function" => DensityParser::new(packs).parse(json).map(drop),
            "feature" => features.feature(json).map(drop),
            "flat_level_generator_preset" => FlatSettings::from_json(&json["settings"]).map(drop),
            "material_condition" => self.material_rule(&json!({
                "type": "minecraft:condition",
                "if_true": json,
                "then_run": {"type": "minecraft:block", "result_state": "minecraft:stone"},
            })),
            "material_rule" => self.material_rule(json),
            "multi_noise_biome_source_parameter_list" => BiomeSource::from_json(
                &json!({"type": "minecraft:multi_noise", "preset": json}),
                packs,
                biomes,
            )
            .map(drop),
            "noise" => NormalNoise::from_json(json).map(drop),
            "noise_settings" => {
                let settings = NoiseGeneratorSettings::from_holder(packs, json)?;
                self.material_rule(&settings.material_rule)
            }
            "placed_feature" => features.placed(json).map(drop),
            "processor_list" => structures.processor_list(json).map(drop),
            "structure" => {
                crate::structure::Structure::parse("test".to_owned(), json, &mut structures)
                    .map(drop)
            }
            "structure_set" => {
                structures.know_structures();
                structures.structure_set(json).map(drop)
            }
            "template_pool" => PoolsBuilder::new().holder(json, &mut structures).map(drop),
            "world_preset" => json["dimensions"]
                .as_object()
                .ok_or_else(|| Error::new("no dimensions"))?
                .values()
                .try_for_each(|dimension| self.dimension(dimension)),
            "minecraft:dimension" => self.dimension(json),
            other => panic!("no reader for {other}"),
        }
    }
}

#[test]
fn every_field_vanilla_reads_is_read() {
    let golden = golden("worldgen_fields");
    let packs = packs();
    let biomes = BiomeRegistry::load(packs).unwrap();
    let templates = Arc::new(StructureTemplateManager::new(packs));
    let features = ParsedFeatures::load(packs, &biomes, &templates, None).unwrap();
    let readers = Readers {
        packs,
        biomes: &biomes,
        features: &features,
        templates: &templates,
    };
    let probes = golden["probes"].as_array().unwrap();
    let threads = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    let problems: BTreeSet<String> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|worker| {
                let (readers, golden) = (&readers, &golden);
                scope.spawn(move || {
                    probes
                        .iter()
                        .skip(worker)
                        .step_by(threads)
                        .flat_map(|probe| problems(readers, golden, probe))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap())
            .collect()
    });
    assert!(
        problems.is_empty(),
        "Vanilla reads these fields differently:\n{}",
        problems.into_iter().collect::<Vec<_>>().join("\n")
    );
}

/// What a probe finds wrong.
fn problems(readers: &Readers<'_>, golden: &Value, probe: &Value) -> Vec<String> {
    let text = |key: &str| probe[key].as_str().unwrap();
    let (registry, id) = (text("registry"), text("id"));
    let file = if let Some(name) = id.strip_prefix("example:") {
        golden["examples"][registry][name].clone()
    } else {
        let entry = readers.packs.registry(registry).and_then(|r| r.get(id));
        serde_json::from_str(entry.unwrap().json.get()).unwrap()
    };
    let place = probe["at"].as_array().unwrap();
    let place: Vec<String> = place
        .iter()
        .map(|step| {
            step.as_str()
                .map_or_else(|| step.to_string(), str::to_owned)
        })
        .collect();
    let name =
        |what: &str, field: &str| format!("{registry} {id} {}/{field}: {what}", place.join("/"));
    if registry != DIMENSION_TYPE
        && let Err(e) = readers.read(registry, &file)
    {
        return vec![name(&format!("the file is refused: {e}"), "")];
    }
    let read = |field: &str, value: Value| {
        let mut file = file.clone();
        let object = place.iter().fold(&mut file, |at, step| match at {
            Value::Array(list) => &mut list[step.parse::<usize>().unwrap()],
            object => &mut object[step],
        });
        object[field] = value;
        readers.read(registry, &file)
    };
    let fields = |key: &str| {
        let fields = probe[key].as_array().unwrap();
        fields.iter().map(|field| field.as_str().unwrap())
    };
    let mut problems = Vec::new();
    for field in fields("fields") {
        if !elsewhere(registry, &place, field)
            && (registry == DIMENSION_TYPE || read(field, nonsense()).is_ok())
        {
            problems.push(name("ignored", field));
        }
    }
    if registry == DIMENSION_TYPE {
        return problems;
    }
    let object = place.iter().fold(&file, |at, step| match at {
        Value::Array(list) => &list[step.parse::<usize>().unwrap()],
        object => &object[step],
    });
    for field in fields("lenient") {
        if object.get(field).is_some()
            && !REFUSED.contains(&(registry, field))
            && let Err(e) = read(field, nonsense())
        {
            problems.push(name(&format!("lenient in Vanilla, but {e}"), field));
        }
    }
    // `Codec.INT` takes 2.0 for 2.
    for (field, value) in object.as_object().unwrap() {
        if let Some(whole) = value.as_i64()
            && let Err(e) = read(field, serde_json::from_str(&format!("{whole}.0")).unwrap())
        {
            problems.push(name(&format!("{whole}.0 is refused: {e}"), field));
        }
    }
    problems
}
