//! The reach of entity ticks (`reach.json`): how far one entity's tick may read or write the
//! world, per entity type, and the types whose tick touches state only the main lane holds.
//!
//! - `default`: the reach in blocks of a type without its own entry;
//! - `mob_margin`: added to a mob's follow range (its targets, paths and goal searches);
//! - `kinds`: types that reach further than their follow range or the default (teleports,
//!   explosions, clouds, the neutral mobs a dying player forgives within 32 blocks);
//! - `poi`: types whose tick reads the POI (village distance, job sites, beds, hives), with how
//!   far from them in blocks: the chunks with POI within it join their component;
//! - `main`: types that tick in the main lane only (bosses, raids, the End fight).
//!   Owners and other ends of a tick are links ([`super::plan`]).
//!
//! An entity's reach also grows by its speed: the most it moves in one tick.

use std::sync::LazyLock;

use serde_json::Value;
use soulshale_data::entity::{ENTITY_TYPES, EntityTypeId};

/// The reach of every entity type.
#[derive(Debug)]
pub(super) struct Reach {
    /// Per type: its own reach in blocks (`None`: the default or its follow range).
    kinds: Vec<Option<f64>>,
    /// Per type: how far its tick reads the POI (`None`: not at all).
    poi: Vec<Option<f64>>,
    /// Per type: whether it ticks in the main lane only.
    main: Vec<bool>,
    default: f64,
    mob_margin: f64,
    /// Names in the file that are no entity type (a test fails on them).
    unknown: Vec<String>,
}

/// The reach data of this version.
pub(super) static REACH: LazyLock<Reach> =
    LazyLock::new(|| Reach::parse(include_str!("reach.json")));

impl Reach {
    #[allow(
        clippy::expect_used,
        reason = "a file compiled into the binary and checked by a test, never input"
    )]
    fn parse(json: &str) -> Reach {
        let file: Value = serde_json::from_str(json).expect("reach.json is valid");
        let number = |key: &str| file[key].as_f64().expect("reach.json has the number");
        let mut reach = Reach {
            kinds: vec![None; ENTITY_TYPES.len()],
            poi: vec![None; ENTITY_TYPES.len()],
            main: vec![false; ENTITY_TYPES.len()],
            default: number("default"),
            mob_margin: number("mob_margin"),
            unknown: Vec::new(),
        };
        let kinds = file["kinds"].as_object().expect("reach.json has kinds");
        for (name, blocks) in kinds {
            match (EntityTypeId::by_name(name), blocks.as_f64()) {
                (Some(kind), Some(blocks)) => reach.kinds[usize::from(kind.0)] = Some(blocks),
                _ => reach.unknown.push(name.clone()),
            }
        }
        let poi = file["poi"].as_object().expect("reach.json has poi");
        for (name, blocks) in poi {
            match (EntityTypeId::by_name(name), blocks.as_f64()) {
                (Some(kind), Some(blocks)) => reach.poi[usize::from(kind.0)] = Some(blocks),
                _ => reach.unknown.push(name.clone()),
            }
        }
        let main = file["main"].as_array().expect("reach.json has main");
        for name in main {
            match name.as_str().and_then(EntityTypeId::by_name) {
                Some(kind) => reach.main[usize::from(kind.0)] = true,
                None => reach.unknown.push(name.to_string()),
            }
        }
        reach
    }

    /// Whether entities of `kind` tick in the main lane only.
    #[inline]
    pub(super) fn is_main(&self, kind: EntityTypeId) -> bool {
        self.main.get(usize::from(kind.0)).copied().unwrap_or(true)
    }

    /// How far in blocks the tick of an entity of `kind` reads the POI; `None`: not at all.
    #[inline]
    pub(super) fn poi(&self, kind: EntityTypeId) -> Option<f64> {
        self.poi.get(usize::from(kind.0)).copied().flatten()
    }

    /// The reach in blocks of an entity of `kind`; `follow_range` for mobs.
    #[inline]
    pub(super) fn blocks(&self, kind: EntityTypeId, follow_range: Option<f64>) -> f64 {
        let own = self.kinds.get(usize::from(kind.0)).copied().flatten();
        let mob = follow_range.map(|range| range + self.mob_margin);
        match (own, mob) {
            (Some(own), Some(mob)) => own.max(mob),
            (Some(own), None) => own,
            (None, Some(mob)) => mob.max(self.default),
            (None, None) => self.default,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_is_an_entity_type() {
        assert!(
            REACH.unknown.is_empty(),
            "unknown types: {:?}",
            REACH.unknown
        );
    }

    #[test]
    fn mobs_reach_past_their_follow_range() {
        let zombie = soulshale_data::entity::ids::ZOMBIE;
        assert!(REACH.blocks(zombie, Some(35.0)) >= 51.0);
        assert!(REACH.is_main(soulshale_data::entity::ids::WITHER));
        assert!(!REACH.is_main(soulshale_data::entity::ids::PLAYER));
        assert!(!REACH.is_main(soulshale_data::entity::ids::SHEEP));
    }
}
