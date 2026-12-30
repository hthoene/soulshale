//! Which placed features are equal: `BiomeGenerationSettings.hasFeature` (the biome filter)
//! compares placed features by value, so one written directly into several biomes counts as the
//! feature of each of them, although every biome places its own.

use rustc_hash::{FxHashMap, FxHashSet};

use super::placement::PlacementModifier;
use super::{FeatureRegistry, PlacedFeatureId};
use crate::carver::providers::IntProvider;

/// Placed features per biome (`BiomeGenerationSettings.featureSet`): the ones its steps list
/// and those equal to them.
pub(super) fn biome_feature_sets(
    registry: &FeatureRegistry,
    biome_steps: &[Vec<Vec<PlacedFeatureId>>],
) -> Vec<FxHashSet<PlacedFeatureId>> {
    let mut sets: Vec<FxHashSet<PlacedFeatureId>> = biome_steps
        .iter()
        .map(|steps| steps.iter().flatten().copied().collect())
        .collect();
    let listed: FxHashSet<PlacedFeatureId> = sets.iter().flatten().copied().collect();
    if listed.iter().all(|&id| registry.placed(id).name.is_some()) {
        return sets;
    }
    let mut groups: FxHashMap<String, Vec<PlacedFeatureId>> = FxHashMap::default();
    for id in listed {
        if let Some(value) = value(registry, id) {
            groups.entry(value).or_default().push(id);
        }
    }
    for equal in groups.into_values().filter(|equal| equal.len() > 1) {
        for set in &mut sets {
            if equal.iter().any(|id| set.contains(id)) {
                set.extend(&equal);
            }
        }
    }
    sets
}

/// The value of a placed feature Vanilla compares by value: one that names its feature and
/// whose modifiers all define `equals` in Vanilla. `None` equals only itself; a feature written
/// in place is taken as such, as many of Vanilla's feature classes have no `equals`.
fn value(registry: &FeatureRegistry, id: PlacedFeatureId) -> Option<String> {
    let placed = registry.placed(id);
    registry.feature_name(placed.feature)?;
    placed
        .placement
        .iter()
        .all(has_equals)
        .then(|| format!("{:?} {:?}", placed.feature, placed.placement))
}

/// Whether Vanilla compares the modifier by value. `HeightProvider`s and `BlockPredicate`s have
/// no `equals`.
fn has_equals(modifier: &PlacementModifier) -> bool {
    use PlacementModifier as M;
    match modifier {
        M::BlockPredicateFilter(_) | M::EnvironmentScan { .. } | M::HeightRange(_) => false,
        M::Count(count) | M::CountOnEveryLayer(count) => int_has_equals(count),
        M::Cuboid(cuboid) => int_has_equals(&cuboid.xz_size) && int_has_equals(&cuboid.y_size),
        M::Offset { x, y, z } => [x, y, z].into_iter().all(int_has_equals),
        M::RandomlySelected(modifiers) => modifiers.iter().all(has_equals),
        M::RarityFilter { .. }
        | M::RandomChance { .. }
        | M::SurfaceRelativeThresholdFilter { .. }
        | M::SurfaceWaterDepthFilter { .. }
        | M::Biome
        | M::NoiseBasedCount { .. }
        | M::NoiseThresholdCount { .. }
        | M::Heightmap(_)
        | M::InSquare
        | M::FixedPlacement(_) => true,
    }
}

/// Whether Vanilla compares the provider by value (`WeightedListInt` has no `equals`).
fn int_has_equals(provider: &IntProvider) -> bool {
    match provider {
        IntProvider::WeightedList(_) => false,
        IntProvider::Clamped { source, .. } => int_has_equals(source),
        _ => true,
    }
}
