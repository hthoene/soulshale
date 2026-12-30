//! Biomes for generation: the biome registry data world generation reads, the multi-noise biome
//! source (`Climate`, `MultiNoiseBiomeSource`) and the zoomed biome lookup (`BiomeManager`).
//!
//! Ports `net.minecraft.world.level.biome`: [`climate`] (`Climate`), `rtree` (`Climate.RTree`),
//! [`preset`] (`MultiNoiseBiomeSourceParameterList`), [`source`] (`BiomeSource` with its
//! multi-noise, fixed and end variants, `BiomeResolver`, `ChunkGenerator.doCreateBiomes` and
//! `fillBiomesFromNoise`), [`manager`] (`BiomeManager`) and the temperature part of `Biome`.

pub mod climate;
pub mod manager;
pub mod preset;
mod rtree;
pub mod source;
mod temperature;

pub use climate::{
    ClimateSampler, Parameter, ParameterList, ParameterPoint, SearchCache, TargetPoint,
    quantize_coord, target, unquantize_coord,
};
pub use manager::{BiomeManager, obfuscate_seed};
pub use preset::Preset;
use soulshale_data::names;
pub use source::{BiomeResolver, BiomeSource, fill_biomes_from_noise};
pub use temperature::biome_info_noise;

use std::cell::LazyCell;

use serde_json::Value;
use soulshale_chunk::BiomeId;
use soulshale_data::ident::split_identifier;
use soulshale_data::registry::HolderSetRef;
use soulshale_datapack::LoadedPacks;
use soulshale_datapack::resource::{valid_namespace, valid_path};

use crate::Error;
use crate::carver::{CarverRef, WorldCarver};

/// The biome registry.
const BIOME_REGISTRY: &str = names::registry::WORLDGEN_BIOME;
/// The carver registry (for `#tag` carver lists).
const CARVER_REGISTRY: &str = names::registry::WORLDGEN_CARVER;

/// What world generation needs of one `worldgen/biome` entry.
#[derive(Clone, Debug)]
pub struct BiomeData {
    /// Registry id, e.g. `minecraft:plains`.
    pub name: String,
    /// Protocol id (index in the registry) = the id stored in chunks.
    pub id: BiomeId,
    /// `climate_settings.temperature`.
    pub temperature: f32,
    /// `climate_settings.downfall`.
    pub downfall: f32,
    /// `climate_settings.has_precipitation`.
    pub has_precipitation: bool,
    /// `climate_settings.temperature_modifier` is `frozen`.
    pub frozen_temperature_modifier: bool,
    /// The carvers in order: ids (`worldgen/carver`) or carvers written in place.
    pub carvers: Vec<CarverRef>,
}

impl BiomeData {
    /// Parses a biome entry (`Biome.DIRECT_CODEC`: the climate settings are inlined at the top
    /// level, `carvers` is a carver holder set).
    pub(crate) fn from_json(
        name: &str,
        id: BiomeId,
        json: &Value,
        packs: &LoadedPacks,
    ) -> Result<Self, Error> {
        let err = |what: &str| Error::new(what);
        let float = |field: &str| {
            let value = json
                .get(field)
                .ok_or_else(|| err(&format!("{field} missing")))?;
            climate::json_f32(value)
                .ok_or_else(|| err(&format!("{field} is not a number: {value}")))
        };
        let temperature = float("temperature")?;
        let downfall = float("downfall")?;
        let has_precipitation = json
            .get("has_precipitation")
            .and_then(Value::as_bool)
            .ok_or_else(|| err("has_precipitation missing"))?;
        let frozen_temperature_modifier = match json.get("temperature_modifier") {
            None => false,
            Some(v) => match v.as_str() {
                Some("none") => false,
                Some("frozen") => true,
                _ => return Err(err(&format!("unknown temperature_modifier {v}"))),
            },
        };
        let carvers = carver_list(
            name,
            json.get("carvers").ok_or_else(|| err("carvers missing"))?,
            packs,
        )?;
        Ok(Self {
            name: name.to_owned(),
            id,
            temperature,
            downfall,
            has_precipitation,
            frozen_temperature_modifier,
            carvers,
        })
    }

    /// `error` as one of this biome's entry.
    pub(crate) fn error(&self, error: Error) -> Error {
        entry_error(&self.name, error)
    }

    /// `features`: the placed features of each decoration step (lists of ids, a tag or inline
    /// features), read from the biome's entry in `packs`. Only the feature set is built from
    /// them, once per generator: kept with the biomes they would hold about 0.4 MiB per
    /// registry.
    pub fn features(&self, packs: &LoadedPacks) -> Result<Vec<Value>, Error> {
        let entry = packs
            .registry(BIOME_REGISTRY)
            .and_then(|registry| registry.get(&self.name))
            .ok_or_else(|| Error::new(format!("biome {}: no registry entry", self.name)))?;
        let mut json: Value =
            serde_json::from_str(entry.json.get()).map_err(|e| self.error(e.into()))?;
        Ok(match json.get_mut("features").map(Value::take) {
            Some(Value::Array(steps)) => steps,
            _ => Vec::new(),
        })
    }
}

/// `error` as one of the entry of the biome `name`.
fn entry_error(name: &str, error: Error) -> Error {
    error
        .of_entry(BIOME_REGISTRY, name)
        .within(format_args!("biome {name}"))
}

/// Whether `name` is an identifier: what names no entry then is an error, anything else is a
/// broken value.
pub(crate) fn is_id(name: &str) -> bool {
    let (namespace, path) = split_identifier(name);
    valid_namespace(namespace) && valid_path(path)
}

/// The carvers of the biome `name` (`WorldCarver.LIST_CODEC`): a `#tag`, one carver or a list
/// of carvers, each an id or written in place. Vanilla reports the broken entries of a list and
/// goes on without them (`promotePartial`).
fn carver_list(name: &str, json: &Value, packs: &LoadedPacks) -> Result<Vec<CarverRef>, Error> {
    let first = LazyCell::new(|| packs.first_to_report(format!("biome {name}: carvers")));
    let report = |e: &Error, v: &Value| {
        if *first {
            log::error!("biome {name}: carvers: {e}, left out: {v}");
        }
    };
    let inline = |json: &Value| {
        WorldCarver::from_json(json).map(|carver| CarverRef::Inline(Box::new(carver)))
    };
    match json {
        Value::String(s) => match HolderSetRef::parse(s) {
            HolderSetRef::Tag(tag) => packs
                .tags(CARVER_REGISTRY)
                .and_then(|tags| tags.get(&*tag))
                .map(|ids| ids.iter().cloned().map(CarverRef::Id).collect())
                .ok_or_else(|| Error::new(format!("unknown carver tag #{tag}"))),
            HolderSetRef::Id(id) => Ok(vec![CarverRef::Id(id.into_owned())]),
        },
        Value::Object(_) => Ok(vec![
            inline(json).map_err(|e| Error::new(format!("carvers: {e}")))?,
        ]),
        Value::Array(list) => Ok(list
            .iter()
            .filter_map(|v| match v.as_str() {
                Some(id) if is_id(id) => Some(CarverRef::Id(id.to_owned())),
                _ => inline(v).map_err(|e| report(&e, v)).ok(),
            })
            .collect()),
        _ => Err(Error::new(format!("carvers: invalid {json}"))),
    }
}

/// All biomes of the loaded data packs, indexed by protocol id.
#[derive(Clone, Debug)]
pub struct BiomeRegistry {
    biomes: Vec<BiomeData>,
}

impl BiomeRegistry {
    /// Reads `minecraft:worldgen/biome` of `packs`.
    pub fn load(packs: &LoadedPacks) -> Result<Self, Error> {
        let registry = packs
            .registry(BIOME_REGISTRY)
            .ok_or_else(|| Error::new("no biome registry"))?;
        let biomes = registry
            .entries()
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let id = BiomeId::try_from(index)
                    .map_err(|_| Error::new("too many biomes for a biome id"))?;
                serde_json::from_str::<Value>(entry.json.get())
                    .map_err(Error::from)
                    .and_then(|json| BiomeData::from_json(&entry.id, id, &json, packs))
                    .map_err(|e| entry_error(&entry.id, e))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { biomes })
    }

    /// Biome by protocol id.
    pub fn get(&self, id: BiomeId) -> &BiomeData {
        &self.biomes[usize::from(id)]
    }

    /// Protocol id of a registry id.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "registry, table and node indices stay far below the id type's range"
    )]
    pub fn id_of(&self, name: &str) -> Option<BiomeId> {
        self.biomes
            .iter()
            .position(|b| b.name == name)
            .map(|i| i as BiomeId)
    }

    /// Protocol id of a registry id, or an error naming it (Vanilla's `getOrThrow`).
    pub fn require(&self, name: &str) -> Result<BiomeId, Error> {
        self.id_of(name)
            .ok_or_else(|| Error::new(format!("unknown biome {name}")))
    }

    /// All biomes in protocol id order.
    pub fn all(&self) -> &[BiomeData] {
        &self.biomes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use soulshale_platform::fs;

    /// A carver `#tag` without a namespace is a `minecraft` tag (`TagKey` codec).
    #[test]
    fn carver_tag_without_namespace_is_a_minecraft_tag() {
        let dir = std::env::temp_dir().join(format!("ss-carver-tag-{}", std::process::id()));
        let data = dir.join("data/minecraft");
        fs::create_dir_all(data.join("worldgen/carver")).unwrap();
        fs::create_dir_all(data.join("tags/worldgen/carver")).unwrap();
        fs::write(data.join("worldgen/carver/cave.json"), "{}").unwrap();
        fs::write(
            data.join("tags/worldgen/carver/underground.json"),
            r#"{"values": ["minecraft:cave"]}"#,
        )
        .unwrap();
        let packs = soulshale_datapack::load(&[dir.as_path()]).unwrap();
        fs::remove_dir_all(&dir).ok();
        for tag in ["#underground", "#minecraft:underground", "#:underground"] {
            let carvers = carver_list("test", &Value::String(tag.into()), &packs).unwrap();
            assert_eq!(carvers, [CarverRef::Id("minecraft:cave".into())], "{tag}");
        }
    }

    /// Broken entries of `carvers` and `features` are left out, a broken step altogether, as
    /// `BiomeGenerationSettings.CODEC` does in 26.4.1; what names no entry stays an error.
    #[test]
    fn broken_carvers_and_features_are_left_out() {
        use crate::feature::FeatureParser;
        use serde_json::json;
        let packs = crate::test_support::packs();
        let carvers = |json: Value| carver_list("test", &json, packs);
        assert_eq!(
            carvers(json!(["minecraft:cave", 5, {"type": "minecraft:cave"}, "Bad Id", "canyon"])),
            Ok(vec![
                CarverRef::Id("minecraft:cave".into()),
                CarverRef::Id("canyon".into())
            ])
        );
        assert!(carvers(json!(5)).is_err());
        assert!(carvers(json!({"type": "minecraft:cave"})).is_err());
        let biomes = BiomeRegistry::load(packs).unwrap();
        let mut parser = FeatureParser::new(packs, &biomes);
        let mut steps = |json: Value| parser.biome_steps("test", json.as_array().unwrap());
        let read = steps(json!([
            ["minecraft:ore_coal_upper", 5, {"feature": 5, "placement": []}, "minecraft:ore_dirt"],
            5,
            "minecraft:ore_dirt",
            [5, {"feature": "minecraft:ore_dirt"},
                {"feature": "minecraft:ore_dirt", "placement": {"type": "minecraft:biome"}}],
            ["minecraft:ore_dirt"]
        ]))
        .unwrap();
        assert_eq!(read.iter().map(Vec::len).collect::<Vec<_>>(), [2, 0, 1]);
        assert_eq!(read[0][1], read[2][0]);
        assert!(steps(json!([["minecraft:nope"]])).is_err());
    }
}
