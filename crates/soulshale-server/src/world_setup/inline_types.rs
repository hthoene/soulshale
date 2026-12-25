//! Dimension types written into a dimension instead of the key of a registry entry
//! (`DimensionType.CODEC` takes both). The client knows types only by their registry id, so
//! Vanilla loads such a dimension, but its login and respawn packets fail for it. Here the type
//! becomes an entry of its own behind those of the data packs, and everything else, clients
//! included, finds it by its key.
//!
//! Servers before that took the type with the key of the dimension. Chunks they generated may
//! not fit the build limits of the right type: then the dimension keeps the old type.

use std::path::{Path, PathBuf};

use serde_json::Value;
use serde_json::value::RawValue;
use soulshale_data::names;
use soulshale_datapack::LoadedPacks;
use soulshale_storage::stored_heights::{Bounds, StoredHeights, is_checked, set_checked};

use super::WorldGen;
use crate::server::StartError;

/// The booleans of a dimension type outside its attributes.
const BOOLEANS: [&str; 4] = [
    "has_fixed_time",
    "has_skylight",
    "has_ceiling",
    "has_ender_dragon_fight",
];

/// The booleans of a dimension type that was NBT, where they are numbers. Data pack entries are
/// JSON, and everything that reads them expects that.
pub(super) fn restore_booleans(json: &mut Value) {
    for key in BOOLEANS {
        if let Some(value) = json.get_mut(key)
            && let Some(n) = value.as_f64()
        {
            *value = Value::Bool(n != 0.0);
        }
    }
}

/// The key a dimension's own type gets.
fn own_key(dimension: &str) -> String {
    format!("soulshale:{}", dimension.replacen(':', "/", 1))
}

/// The build limits of a dimension type, read as [`super::world_info`] does.
fn bounds(json: &Value) -> Result<Bounds, String> {
    let int = |key: &str| json.get(key).and_then(Value::as_i64);
    let min_y = int("min_y").and_then(|v| i32::try_from(v).ok());
    let height = int("height").and_then(|v| u32::try_from(v).ok());
    let min_y = min_y.ok_or("`min_y` is missing or no whole number")?;
    let height = height.ok_or("`height` is missing or no whole number")?;
    crate::dimensions::check_bounds(min_y, height)?;
    Ok(Bounds { min_y, height })
}

fn entry(packs: &LoadedPacks, kind: &str) -> Option<Value> {
    let entry = packs.registry(names::registry::DIMENSION_TYPE)?.get(kind)?;
    serde_json::from_str(entry.json.get()).ok()
}

/// The registry entry that is the same type as `inline`.
fn same_entry(packs: &LoadedPacks, inline: &Value) -> Option<String> {
    packs
        .registry(names::registry::DIMENSION_TYPE)?
        .entries()
        .iter()
        .find(|e| serde_json::from_str::<Value>(e.json.get()).is_ok_and(|json| json == *inline))
        .map(|e| e.id.clone())
}

/// Which build limits the stored chunks of a dimension fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fit {
    Right,
    /// Only those of the type older servers took.
    Old,
}

/// Which of the two build limits the chunks in `dir` fit; an error if none does: with either
/// some would lose blocks.
fn fitting(dimension: &str, dir: &Path, right: Bounds, old: Bounds) -> Result<Fit, StartError> {
    if right == old || is_checked(dir, right) {
        return Ok(Fit::Right);
    }
    log::info!("Dimension {dimension}: checking the height of its stored chunks");
    let stored = StoredHeights::read(dir).map_err(|e| StartError::io(dir, &e))?;
    if stored.fit(right) {
        if stored != StoredHeights::default()
            && let Err(e) = set_checked(dir, right)
        {
            log::warn!("{}: {e}", dir.display());
        }
        return Ok(Fit::Right);
    }
    if stored.fit(old) {
        return Ok(Fit::Old);
    }
    Err(StartError::Io(format!(
        "{dimension}: its chunks in {} were stored with different world heights. Its own dimension \
         type is {} blocks high from y {}, the type {dimension} that older versions took is {} \
         from y {}, and with either some chunks would lose blocks. Nothing was changed. Write a \
         type into the dimension that is high enough for all of them",
        dir.display(),
        right.height,
        right.min_y,
        old.height,
        old.min_y,
    )))
}

impl WorldGen {
    /// Gives the types written into the dimensions their keys, the matching entry's or a new
    /// one's in `packs`. `dir` is where a dimension's chunks are.
    pub(crate) fn name_types(
        &mut self,
        packs: Option<&mut LoadedPacks>,
        dir: impl Fn(&str) -> PathBuf,
    ) -> Result<(), StartError> {
        let Some(packs) = packs else {
            return Ok(());
        };
        let mut added = Vec::new();
        for stem in &mut self.stems {
            let Some(inline) = stem.inline_type.take() else {
                continue;
            };
            if let Some(same) = same_entry(packs, &inline) {
                stem.kind = same;
                continue;
            }
            let id = &stem.id;
            let error = |e: String| StartError::Io(format!("dimension {id}: its `type`: {e}"));
            let right = bounds(&inline).map_err(error)?;
            let old = entry(packs, id).and_then(|json| bounds(&json).ok());
            if let Some(old) = old
                && fitting(id, &dir(id), right, old)? == Fit::Old
            {
                log::warn!(
                    "Dimension {id}: older versions generated its chunks with the dimension type \
                     {id} ({} blocks high from y {}) instead of its own ({} from y {}). It keeps \
                     {id}, because its chunks would lose blocks or not load",
                    old.height,
                    old.min_y,
                    right.height,
                    right.min_y
                );
                continue;
            }
            let key = own_key(id);
            let json = RawValue::from_string(inline.to_string());
            added.push((key.clone(), json.map_err(|e| error(e.to_string()))?));
            stem.kind = key;
        }
        if added.is_empty() {
            return Ok(());
        }
        packs
            .add_entries(names::registry::DIMENSION_TYPE, added)
            .map_err(|e| StartError::Io(format!("dimension types: {e}")))
    }

    /// The dimension type of the extra world `key`, whose chunks are in `dir`. Clients that are
    /// online know no new types, so a type of its own needs a matching entry; without one the
    /// world keeps the type older versions took, unless that would cut chunks.
    pub(crate) fn extra_world_type(
        &self,
        key: &str,
        packs: Option<&LoadedPacks>,
        dir: &Path,
    ) -> Result<String, StartError> {
        let stem = self.stems.iter().find(|s| s.id == key);
        let old = stem.map(|s| s.kind.clone()).unwrap_or_default();
        let (Some(packs), Some(inline)) = (packs, stem.and_then(|s| s.inline_type.as_ref())) else {
            return Ok(old);
        };
        if let Some(same) = same_entry(packs, inline) {
            return Ok(same);
        }
        let help = "Put the type into a data pack (data/<namespace>/dimension_type/<name>.json) \
                    and write its name into the world's world_gen_settings.dat";
        let refused = |e: &str| {
            StartError::Io(format!(
                "world {key}: its dimension type is written into the world, which only works for \
                 the dimensions of the main world: {e}. {help}"
            ))
        };
        let right = bounds(inline).map_err(|e| refused(&e))?;
        let old_bounds = entry(packs, &old)
            .and_then(|json| bounds(&json).ok())
            .ok_or_else(|| refused(&format!("there is no type {old} to take instead")))?;
        if right != old_bounds {
            let stored = StoredHeights::read(dir).map_err(|e| StartError::io(dir, &e))?;
            if !stored.fit(old_bounds) {
                return Err(refused(&format!(
                    "with {old} instead its chunks would lose blocks or not load"
                )));
            }
        }
        log::warn!("World {key}: its own dimension type is not used, it runs with {old}. {help}");
        Ok(old)
    }
}

#[cfg(test)]
mod tests;
