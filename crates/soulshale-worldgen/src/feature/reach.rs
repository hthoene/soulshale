//! Which positions of a decorated chunk can pass a placed feature's biome filter, known before
//! its modifiers look at any block.
//!
//! The biome filter comes last in Vanilla's lists, after scans through the blocks of up to 32
//! positions each. Those draw no random values, so a scan whose results all lie in sections
//! without a biome of the feature is left out, and so is a feature all of whose positions lie
//! in a chunk without one.

use soulshale_base::{BlockPos, Direction, jcast};
use soulshale_chunk::BiomeId;

use super::placement::PlacementModifier;
use super::region::WorldGenRegion;
use super::{ParsedFeatures, PlacedFeatureId};

/// What of a placed feature's modifiers up to its (first) biome filter is known ahead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FilterReach {
    /// Whether every position lies in the decorated chunk.
    in_chunk: bool,
    scan: Option<Scan>,
}

/// An `environment_scan` with nothing but fixed vertical offsets between it and the filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Scan {
    /// Its index in the list of modifiers.
    index: usize,
    /// The lowest and highest Y of its results at the filter, relative to its origin.
    ys: (i32, i32),
}

impl FilterReach {
    /// The reach of `placement`; `None` without a biome filter or where its positions are not
    /// known to stay near the decorated chunk.
    pub(super) fn of(placement: &[PlacementModifier]) -> Option<Self> {
        use PlacementModifier as M;
        let mut in_square = false;
        // The offsets along X and Z so far.
        let (mut low, mut high) = (0, 0);
        let mut scan: Option<Scan> = None;
        for (index, modifier) in placement.iter().enumerate() {
            match modifier {
                M::Biome => {
                    let in_chunk = low >= 0 && high <= if in_square { 0 } else { 15 };
                    return Some(Self { in_chunk, scan });
                }
                M::InSquare if !in_square => {
                    in_square = true;
                    scan = None;
                }
                M::Offset { x, y, z } => {
                    low += x.min_inclusive().min(z.min_inclusive());
                    high += x.max_inclusive().max(z.max_inclusive());
                    scan = match (scan, x.constant(), y.constant(), z.constant()) {
                        (Some(Scan { index, ys }), Some(0), Some(y), Some(0)) => Some(Scan {
                            index,
                            ys: (ys.0 + y, ys.1 + y),
                        }),
                        _ => None,
                    };
                }
                M::EnvironmentScan {
                    direction_of_search,
                    max_steps,
                    ..
                } => {
                    let ys = match direction_of_search {
                        Direction::Down => (-max_steps, 0),
                        _ => (0, *max_steps),
                    };
                    scan = Some(Scan { index, ys });
                }
                M::BlockPredicateFilter(_)
                | M::RarityFilter { .. }
                | M::RandomChance { .. }
                | M::SurfaceRelativeThresholdFilter { .. }
                | M::SurfaceWaterDepthFilter { .. }
                | M::Count(_)
                | M::NoiseBasedCount { .. }
                | M::NoiseThresholdCount { .. }
                | M::Heightmap(_)
                | M::HeightRange(_) => scan = None,
                M::InSquare
                | M::CountOnEveryLayer(_)
                | M::Cuboid(_)
                | M::RandomlySelected(_)
                | M::FixedPlacement(_) => return None,
            }
        }
        None
    }
}

/// The sections of the 3×3 chunks around the decorated one that have a biome (bit 0: the lowest
/// section, bit 63 also those above it), by chunk (`x + z * 3`).
type Sections = [u64; 9];

/// The biomes of the 3×3 chunks around the decorated one.
#[derive(Debug, Default)]
pub(super) struct NearBiomes {
    /// `collectBiomesInPalette`: the biomes in the palettes of the per-block biome sections; a
    /// chunk whose generation state came from storage gives those in its blocks instead.
    possible: Vec<BiomeId>,
    /// Where each biome may be.
    sections: Vec<(BiomeId, Sections)>,
}

impl NearBiomes {
    /// Reads the biomes of the chunks around `level`'s center.
    pub(super) fn of(level: &WorldGenRegion<'_>) -> Self {
        let center = level.center();
        let mut near = Self::default();
        for index in 0..9 {
            let (dx, dz) = (jcast::len(index) % 3 - 1, jcast::len(index) / 3 - 1);
            let (x, z) = (
                center.min_block_x() + dx * 16,
                center.min_block_z() + dz * 16,
            );
            let chunk = level.chunk(BlockPos::new(x, 0, z));
            let palette = chunk.palette_biomes();
            for &biome in palette.unwrap_or_default() {
                near.add_possible(biome);
            }
            for (section, bit) in chunk.biome_sections().iter().zip(0..) {
                let bit = 1 << bit.min(63);
                if palette.is_some() {
                    let add = |biome| near.sections_of(biome)[index] |= bit;
                    section.biomes().for_each_in_palette(add);
                } else {
                    section.biomes().for_each_count(|biome, _| {
                        near.add_possible(biome);
                        near.sections_of(biome)[index] |= bit;
                    });
                }
            }
        }
        near
    }

    fn add_possible(&mut self, biome: BiomeId) {
        if !self.possible.contains(&biome) {
            self.possible.push(biome);
        }
    }

    fn sections_of(&mut self, biome: BiomeId) -> &mut Sections {
        let known = (self.sections.iter()).position(|&(known, _)| known == biome);
        let index = known.unwrap_or_else(|| {
            self.sections.push((biome, [0; 9]));
            self.sections.len() - 1
        });
        &mut self.sections[index].1
    }

    /// The biomes whose features the chunk may get.
    pub(super) fn possible(&self) -> &[BiomeId] {
        &self.possible
    }

    /// Where the biome filter of `feature` passes.
    pub(super) fn with_feature(
        &self,
        parsed: &ParsedFeatures,
        feature: PlacedFeatureId,
        level: &WorldGenRegion<'_>,
    ) -> Passable {
        let mut sections = [0; 9];
        for (biome, of_biome) in &self.sections {
            let features = parsed.biome_feature_sets.get(usize::from(*biome));
            if features.is_some_and(|features| features.contains(&feature)) {
                for (all, more) in sections.iter_mut().zip(of_biome) {
                    *all |= more;
                }
            }
        }
        let center = level.center();
        Passable {
            reach: parsed.registry.placed(feature).reach,
            sections,
            corner: (center.x - 1, center.z - 1),
            heights: (level.min_y(), level.max_y()),
        }
    }
}

/// The sections around a decorated chunk in which a placed feature passes its biome filter.
#[derive(Debug)]
pub(super) struct Passable {
    reach: Option<FilterReach>,
    sections: Sections,
    /// The chunk of `sections[0]`.
    corner: (i32, i32),
    /// The lowest and highest Y of the level.
    heights: (i32, i32),
}

impl Passable {
    /// Whether no position of the feature can pass.
    pub(super) fn nowhere(&self) -> bool {
        self.sections[4] == 0 && self.reach.is_some_and(|reach| reach.in_chunk)
    }

    /// Whether no result of the modifier at `index` for `pos` can pass, which it then need not
    /// work out: it draws no random values.
    #[inline]
    pub(super) fn is_futile(&self, index: usize, pos: BlockPos) -> bool {
        let Some(scan) = self.reach.and_then(|reach| reach.scan) else {
            return false;
        };
        if scan.index != index {
            return false;
        }
        let (x, z) = ((pos.x >> 4) - self.corner.0, (pos.z >> 4) - self.corner.1);
        if !(0..3).contains(&x) || !(0..3).contains(&z) {
            return false;
        }
        // The biome above and below the level is that of its highest and lowest block.
        let bit = |y: i32| {
            let y = pos
                .y
                .saturating_add(y)
                .clamp(self.heights.0, self.heights.1);
            ((y - self.heights.0) >> 4).min(63)
        };
        let between = (u64::MAX << bit(scan.ys.0)) & (u64::MAX >> (63 - bit(scan.ys.1)));
        self.sections[jcast::index(x + z * 3)] & between == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::carver::providers::IntProvider;
    use crate::feature::predicate::BlockPredicate;

    fn offset(x: IntProvider, y: i32) -> PlacementModifier {
        let (y, z) = (IntProvider::Constant(y), IntProvider::Constant(0));
        PlacementModifier::Offset { x, y, z }
    }

    fn scan(direction_of_search: Direction) -> PlacementModifier {
        PlacementModifier::EnvironmentScan {
            direction_of_search,
            target_condition: BlockPredicate::always_true(),
            allowed_search_condition: BlockPredicate::always_true(),
            max_steps: 12,
        }
    }

    #[test]
    fn the_reach_ends_at_the_biome_filter() {
        use PlacementModifier as M;
        let spread = IntProvider::Uniform {
            min_inclusive: -1,
            max_inclusive: 1,
        };
        let up = || scan(Direction::Up);
        let below = || offset(IntProvider::Constant(0), -1);
        let reach = |list: &[M]| FilterReach::of(list).map(|r| (r.in_chunk, r.scan.map(|s| s.ys)));

        let list = [
            M::InSquare,
            up(),
            below(),
            M::Biome,
            offset(spread.clone(), 0),
        ];
        assert_eq!(reach(&list), Some((true, Some((-1, 11)))));
        let list = [M::InSquare, scan(Direction::Down), M::Biome];
        assert_eq!(reach(&list), Some((true, Some((-12, 0)))));
        // Offsets leave the chunk; random ones after the scan need its results.
        let list = [M::InSquare, offset(spread.clone(), 0), up(), M::Biome];
        assert_eq!(reach(&list), Some((false, Some((0, 12)))));
        let list = [M::InSquare, up(), offset(spread, 0), M::Biome];
        assert_eq!(reach(&list), Some((false, None)));
        // A filter between them may draw random values.
        let list = [M::InSquare, up(), M::RarityFilter { chance: 2 }, M::Biome];
        assert_eq!(reach(&list), Some((true, None)));
        assert_eq!(reach(&[M::InSquare, up()]), None);
        assert_eq!(reach(&[M::InSquare, M::InSquare, M::Biome]), None);
    }

    #[test]
    fn a_scan_is_futile_where_no_result_can_pass() {
        let list = [
            PlacementModifier::InSquare,
            scan(Direction::Up),
            PlacementModifier::Biome,
        ];
        let mut sections = [0; 9];
        // The third section of the chunk itself, the lowest of the one to its east.
        (sections[4], sections[5]) = (0b100, 1);
        let passable = Passable {
            reach: FilterReach::of(&list),
            sections,
            corner: (-1, -1),
            heights: (-64, 319),
        };
        let futile = |x, y| passable.is_futile(1, BlockPos::new(x, y, 0));
        assert!(futile(0, -45));
        assert!(!futile(0, -44));
        assert!(!futile(15, -17));
        assert!(futile(15, -16));
        assert!(!futile(16, -100));
        assert!(futile(16, -48));
        assert!(futile(0, 1000));
        // Another modifier, or outside the chunks around.
        assert!(!passable.is_futile(0, BlockPos::new(0, 1000, 0)));
        assert!(!futile(32, 1000));
        assert!(!passable.nowhere());
    }
}
