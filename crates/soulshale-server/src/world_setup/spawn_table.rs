//! The mob spawn settings of every biome and structure, read from the data packs.

#![allow(
    clippy::cast_possible_truncation,
    reason = "Vanilla's numeric casts: `as` truncates like Java's primitive conversions"
)]

use std::sync::Arc;

use serde_json::Value;
use soulshale_data::entity::EntityTypeId;
use soulshale_data::names;
use soulshale_data::registry::qualify;
use soulshale_datapack::LoadedPacks;
use soulshale_game::mob::{Category, SpawnEntry, SpawnTable};
use soulshale_gamedata::environment::{EnvironmentAttributes, SpawnTrack, attr, constant_float};
use soulshale_worldgen::carver::providers::IntProvider;

/// A `SpawnerData` (`type`, `weight`, `count`) of biome or structure spawns. Vanilla reports
/// broken ones and goes on without them (`promotePartial`).
fn spawn_entry(e: &Value) -> Option<SpawnEntry> {
    let read = || {
        let name = e.get("type").and_then(Value::as_str).ok_or("no type")?;
        let type_id = EntityTypeId::by_name(name).ok_or("unknown type")?;
        // `SpawnerData`: types of the category `misc` become pigs.
        let type_id = match Category::of(type_id) {
            Some(_) => type_id,
            None => soulshale_data::entity::ids::PIG,
        };
        let weight = e
            .get("weight")
            .and_then(Value::as_i64)
            .and_then(|w| i32::try_from(w).ok())
            .filter(|w| *w >= 0)
            .ok_or("no weight")?;
        let count =
            IntProvider::from_json(e.get("count").ok_or("no count")?).map_err(|e| e.to_string())?;
        Ok::<_, String>(SpawnEntry::new(type_id, weight, count))
    };
    read()
        .inspect_err(|problem| log::error!("Spawn data: {problem}, left out: {e}"))
        .ok()
}

/// `MobSpawnSettings`.
#[derive(Clone, Debug, Default)]
struct MobSpawns {
    /// `None`: the category is not defined, so an overlay keeps what is below it.
    by_category: [Option<Vec<SpawnEntry>>; 7],
    costs: Vec<(EntityTypeId, f64, f64)>,
}

impl MobSpawns {
    fn parse(json: &Value) -> MobSpawns {
        let mut spawns = MobSpawns::default();
        let map = |key: &str| {
            json.get(key)
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
        };
        for (category, list) in map("spawns_by_category") {
            if let (Some(c), Some(list)) = (Category::by_name(category), list.as_array()) {
                spawns.by_category[c.index()] = Some(list.iter().filter_map(spawn_entry).collect());
            }
        }
        for (name, cost) in map("spawn_costs") {
            let num = |k: &str| cost.get(k).and_then(Value::as_f64);
            if let (Some(type_id), Some(charge), Some(budget)) = (
                EntityTypeId::by_name(name),
                num("charge"),
                num("energy_budget"),
            ) {
                spawns.costs.push((type_id, charge, budget));
            }
        }
        spawns
    }

    /// `gameplay/natural_mob_spawns` after the attribute maps `layers` (the dimension type's,
    /// the biome's).
    fn of(layers: &[Option<&Value>]) -> MobSpawns {
        let mut spawns = MobSpawns::default();
        for map in layers
            .iter()
            .filter_map(|layer| layer.as_ref()?.as_object())
        {
            let Some((_, entry)) = map.iter().find(|(name, _)| {
                qualify(name) == names::environment_attribute::GAMEPLAY_NATURAL_MOB_SPAWNS
            }) else {
                continue;
            };
            let above = MobSpawns::parse(entry.get("argument").unwrap_or(entry));
            let overlay = entry.get("modifier").and_then(Value::as_str) == Some("overlay");
            spawns.apply(overlay, above);
        }
        spawns
    }

    /// The modifier `overlay` or `override` with the argument `above`.
    fn apply(&mut self, overlay: bool, above: MobSpawns) {
        if overlay {
            self.overlay(above);
        } else {
            *self = above;
        }
    }

    /// `MobSpawnSettingsModifier.Overlay`: the categories and costs `above` defines replace
    /// those here.
    fn overlay(&mut self, above: MobSpawns) {
        for (own, above) in self.by_category.iter_mut().zip(above.by_category) {
            if above.is_some() {
                *own = above;
            }
        }
        self.costs
            .retain(|(t, ..)| above.costs.iter().all(|(other, ..)| other != t));
        self.costs.extend(above.costs);
    }
}

/// The spawn settings of a dimension whose timelines change `gameplay/natural_mob_spawns`.
#[derive(Debug)]
pub(crate) struct TimedSpawns {
    /// Without the timelines.
    base: Arc<SpawnTable>,
    /// Those of each biome in [`Self::base`].
    biomes: Vec<MobSpawns>,
    /// The timelines' tracks in order, with their values.
    tracks: Vec<(SpawnTrack, Vec<MobSpawns>)>,
    /// The values that apply now, and the table with them.
    now: Vec<usize>,
    table: Arc<SpawnTable>,
}

impl TimedSpawns {
    /// `None` where no timeline of the dimension type `kind` changes the spawns of `base`.
    pub(crate) fn new(
        packs: Option<&LoadedPacks>,
        kind: &str,
        attributes: &EnvironmentAttributes,
        base: &Arc<SpawnTable>,
    ) -> Option<TimedSpawns> {
        let tracks: Vec<_> = attributes
            .spawn_tracks(kind)
            .map(|track| {
                let values = track.values.iter().map(MobSpawns::parse).collect();
                (track.clone(), values)
            })
            .collect();
        if tracks.is_empty() {
            return None;
        }
        let packs = packs?;
        let attributes_of = |entry: &soulshale_datapack::Entry| {
            let json: Value = serde_json::from_str(entry.json.get()).ok()?;
            json.get("attributes").cloned()
        };
        let dimension = packs
            .registry(names::registry::DIMENSION_TYPE)
            .and_then(|r| attributes_of(r.get(kind)?));
        let biomes = packs.registry(names::registry::WORLDGEN_BIOME)?.entries();
        Some(TimedSpawns {
            biomes: biomes
                .iter()
                .map(|b| MobSpawns::of(&[dimension.as_ref(), attributes_of(b).as_ref()]))
                .collect(),
            tracks,
            now: Vec::new(),
            table: Arc::clone(base),
            base: Arc::clone(base),
        })
    }

    /// The table at the clocks' total ticks; built when another keyframe is reached.
    pub(crate) fn at(&mut self, clock_ticks: &dyn Fn(usize) -> i64) -> &Arc<SpawnTable> {
        let same = self.now.len() == self.tracks.len()
            && self
                .tracks
                .iter()
                .zip(&self.now)
                .all(|((track, _), now)| track.at(clock_ticks) == *now);
        if !same {
            self.now.clear();
            self.now
                .extend(self.tracks.iter().map(|(track, _)| track.at(clock_ticks)));
            self.table = Arc::new(self.build());
        }
        &self.table
    }

    fn build(&self) -> SpawnTable {
        let mut biomes = self.base.biomes.clone();
        for (biome, below) in biomes.iter_mut().zip(&self.biomes) {
            let mut spawns = below.clone();
            for ((track, values), &now) in self.tracks.iter().zip(&self.now) {
                if let Some(value) = values.get(now) {
                    spawns.apply(track.overlay, value.clone());
                }
            }
            biome.by_category = spawns.by_category.map(Option::unwrap_or_default);
            biome.spawn_costs = spawns.costs;
        }
        SpawnTable::new(biomes, self.base.structures.clone())
    }
}

/// The spawn settings of the biomes in dimensions of the type `kind` where that changes them
/// (`None`: [`spawn_table`] holds).
pub(crate) fn dimension_spawn_table(packs: Option<&LoadedPacks>, kind: &str) -> Option<SpawnTable> {
    let entry = packs?
        .registry(names::registry::DIMENSION_TYPE)?
        .get(kind)?;
    let json: Value = serde_json::from_str(entry.json.get()).ok()?;
    let attributes = json.get("attributes")?;
    let changes = attributes.as_object()?.keys().any(|name| {
        matches!(
            &*qualify(name),
            names::environment_attribute::GAMEPLAY_NATURAL_MOB_SPAWNS
                | names::environment_attribute::GAMEPLAY_CREATURE_WORLD_GEN_SPAWN_PROBABILITY
        )
    });
    changes.then(|| table(packs, Some(attributes))).flatten()
}

/// The spawn settings of every biome from the data packs: `gameplay/natural_mob_spawns`,
/// `gameplay/creature_world_gen_spawn_probability` and the farm animal climate tags. `None`
/// without data packs.
pub fn spawn_table(packs: Option<&LoadedPacks>) -> Option<SpawnTable> {
    table(packs, None)
}

/// [`spawn_table`] above the attributes of a dimension type.
fn table(packs: Option<&LoadedPacks>, dimension: Option<&Value>) -> Option<SpawnTable> {
    use soulshale_game::mob::{BiomeSpawns, FarmClimate};
    let packs = packs?;
    let registry = packs.registry(names::registry::WORLDGEN_BIOME)?;
    let tag = |name: &str| {
        packs
            .tag_ids(names::registry::WORLDGEN_BIOME, name)
            .unwrap_or_default()
    };
    // The tags of every biome, by protocol id.
    let mut biome_tags: Vec<Vec<Box<str>>> = vec![Vec::new(); registry.entries().len()];
    if let Some(all) = packs.tags(names::registry::WORLDGEN_BIOME) {
        for name in all.keys() {
            for id in tag(name) {
                if let Some(list) = usize::try_from(id).ok().and_then(|i| biome_tags.get_mut(i)) {
                    list.push(name.as_str().into());
                }
            }
        }
    }
    for list in &mut biome_tags {
        list.sort();
        list.dedup();
    }
    let warm = tag(soulshale_data::tags::biome::SPAWNS_WARM_VARIANT_FARM_ANIMALS.name());
    let cold = tag(soulshale_data::tags::biome::SPAWNS_COLD_VARIANT_FARM_ANIMALS.name());
    let mut biomes = Vec::with_capacity(registry.entries().len());
    for (index, entry) in registry.entries().iter().enumerate() {
        let id = u32::try_from(index).unwrap_or(u32::MAX);
        let json: serde_json::Value = serde_json::from_str(entry.json.get()).unwrap_or_default();
        let layers = [dimension, json.get("attributes")];
        let spawns = MobSpawns::of(&layers);
        biomes.push(BiomeSpawns {
            name: entry.id.as_str().into(),
            tags: biome_tags.get(index).cloned().unwrap_or_default(),
            by_category: spawns.by_category.map(Option::unwrap_or_default),
            spawn_costs: spawns.costs,
            temperature: json
                .get("temperature")
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(0.5) as f32,
            creature_probability: constant_float(
                attr::CREATURE_WORLD_GEN_SPAWN_PROBABILITY,
                &layers,
            ),
            climate: if warm.contains(&id) {
                FarmClimate::Warm
            } else if cold.contains(&id) {
                FarmClimate::Cold
            } else {
                FarmClimate::Temperate
            },
        });
    }
    let mut structures = soulshale_base::hash::FxHashMap::default();
    if let Some(registry) = packs.registry(names::registry::WORLDGEN_STRUCTURE) {
        for entry in registry.entries() {
            let json: serde_json::Value =
                serde_json::from_str(entry.json.get()).unwrap_or_default();
            let Some(overrides) = json
                .get("spawn_overrides")
                .and_then(serde_json::Value::as_object)
            else {
                continue;
            };
            let mut by_category: [Option<soulshale_game::mob::StructureOverride>; 7] =
                Default::default();
            for (category, o) in overrides {
                let Some(c) = Category::by_name(category) else {
                    continue;
                };
                let piece =
                    o.get("bounding_box").and_then(serde_json::Value::as_str) == Some("piece");
                let spawns = o
                    .get("spawns")
                    .and_then(serde_json::Value::as_array)
                    .map(|l| l.iter().filter_map(spawn_entry).collect())
                    .unwrap_or_default();
                by_category[c as usize] =
                    Some(soulshale_game::mob::StructureOverride { piece, spawns });
            }
            structures.insert(entry.id.as_str().into(), by_category);
        }
    }
    Some(SpawnTable::new(biomes, structures))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use soulshale_base::random::{LegacyRandom, RandomSource};
    use soulshale_data::entity::ids as e;

    fn attributes(spawns: &Value) -> Value {
        json!({ "gameplay/natural_mob_spawns": spawns })
    }

    /// A biome's overlay keeps the categories and costs of the dimension type it does not
    /// define (an empty list is defined), a plain value or `override` keeps nothing.
    #[test]
    fn biome_spawns_lie_above_those_of_the_dimension_type() {
        let one = |name: &str| json!([{"type": name, "weight": 1, "count": 1}]);
        let dimension = attributes(&json!({
            "spawns_by_category": {"monster": one("zombie"), "creature": one("cow"), "ambient": one("bat")},
            "spawn_costs": {
                "zombie": {"charge": 1.0, "energy_budget": 2.0},
                "cow": {"charge": 3.0, "energy_budget": 4.0}
            }
        }));
        let own = json!({
            "spawns_by_category": {"monster": one("spider"), "ambient": []},
            "spawn_costs": {"cow": {"charge": 5.0, "energy_budget": 6.0}}
        });
        let types = |biome: &Value| {
            let spawns = MobSpawns::of(&[Some(&dimension), Some(biome)]);
            let lists = spawns.by_category.map(Option::unwrap_or_default);
            let types: Vec<_> = lists.iter().flatten().map(|s| s.type_id).collect();
            (types, spawns.costs)
        };
        let overlay = attributes(&json!({"modifier": "overlay", "argument": own}));
        assert_eq!(
            types(&overlay),
            (
                vec![e::SPIDER, e::COW],
                vec![(e::ZOMBIE, 1.0, 2.0), (e::COW, 5.0, 6.0)]
            )
        );
        let replaced = (vec![e::SPIDER], vec![(e::COW, 5.0, 6.0)]);
        assert_eq!(types(&attributes(&own)), replaced);
        let explicit = attributes(&json!({"modifier": "override", "argument": own}));
        assert_eq!(types(&explicit), replaced);
    }

    /// Group sizes draw like `IntProvider.sample` of their kind; broken entries are left out.
    #[test]
    fn group_sizes_follow_their_number_provider() {
        let entry = |count: Value| {
            spawn_entry(&json!({"type": "minecraft:zombie", "weight": 3, "count": count}))
        };
        let biased =
            json!({"type": "minecraft:biased_to_bottom", "min_inclusive": 2, "max_inclusive": 9});
        let spawn = entry(biased).unwrap();
        assert_eq!((spawn.min, spawn.max), (2, 9));
        let (mut random, mut vanilla) = (LegacyRandom::new(5), LegacyRandom::new(5));
        for _ in 0..50 {
            let inner = vanilla.next_int_bounded(8) + 1;
            let expected = 2 + vanilla.next_int_bounded(inner);
            assert_eq!(spawn.sample_count(&mut random), expected);
        }
        // `UniformInt` draws even for a single value, `ConstantInt` never.
        let single = entry(json!({"type": "uniform", "min_inclusive": 4, "max_inclusive": 4}));
        assert_eq!(single.unwrap().sample_count(&mut random), 4);
        let _ = vanilla.next_int_bounded(1);
        assert_eq!(entry(json!(4)).unwrap().sample_count(&mut random), 4);
        assert_eq!(random.next_int(), vanilla.next_int());
        assert!(entry(json!({"type": "uniform", "min_inclusive": 4})).is_none());
    }
    /// A timeline's keyframes lie above the biome's spawns, from their tick on.
    #[test]
    fn timelines_change_the_spawns_of_a_biome() {
        let one = |name: &str| json!([{"type": name, "weight": 1, "count": 1}]);
        let kind = json!({"timelines": "test:night"});
        let night = json!({"period_ticks": 100, "tracks": {"gameplay/natural_mob_spawns": {
            "modifier": "overlay",
            "keyframes": [
                {"ticks": 10, "value": {}},
                {"ticks": 60, "value": {"spawns_by_category": {"monster": one("husk")}}}
            ]
        }}});
        let attributes = EnvironmentAttributes::load(
            [("test:kind", &kind), ("test:plain", &json!({}))],
            [],
            [("test:night", &night, 0)],
            &|_| Vec::new(),
        );
        assert_eq!(attributes.spawn_tracks("test:plain").count(), 0);
        let below = MobSpawns::parse(&json!({
            "spawns_by_category": {"monster": one("zombie"), "creature": one("cow")}
        }));
        let base = Arc::new(SpawnTable::new(
            vec![soulshale_game::mob::BiomeSpawns::default()],
            soulshale_base::hash::FxHashMap::default(),
        ));
        let mut spawns = TimedSpawns {
            biomes: vec![below],
            tracks: attributes
                .spawn_tracks("test:kind")
                .map(|t| (t.clone(), t.values.iter().map(MobSpawns::parse).collect()))
                .collect(),
            now: Vec::new(),
            table: Arc::clone(&base),
            base,
        };
        let mut types = |ticks: i64| -> Vec<_> {
            let table = spawns.at(&|_| ticks);
            let lists = table.biomes[0].by_category.iter().flatten();
            lists.map(|s| s.type_id).collect()
        };
        assert_eq!(types(10), [e::ZOMBIE, e::COW]);
        assert_eq!(types(59), [e::ZOMBIE, e::COW]);
        assert_eq!(types(60), [e::HUSK, e::COW]);
        assert_eq!(types(105), [e::HUSK, e::COW]);
        assert_eq!(types(110), [e::ZOMBIE, e::COW]);
    }
}
