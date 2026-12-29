//! Material conditions (`net.minecraft.world.level.levelgen.material.condition`): the tests that
//! gate material rules, and their evaluation (`compile` + `ConditionEvaluator.test`).
//!
//! Vanilla wraps most conditions in `LazyXZCondition`/`LazyYCondition`, which memoise the result
//! until the context moves to the next column or block. Every condition is visited at most once
//! per `tryApply`, and `tryApply` runs once per context update, so those caches never return a
//! stored result; their computations are pure (no density sampling), so they are evaluated
//! directly here. The caches that do save work (biome, noise values, surface secondary, minimum
//! surface level) live in [`MaterialRuleContext`].

use soulshale_base::jcast;
use soulshale_base::math;
use soulshale_base::random::{PositionalRandomFactory, RandomSource};
use soulshale_chunk::BiomeId;

use super::context::MaterialRuleContext;
use super::system::cold_enough_to_snow;
use crate::anchor::VerticalAnchor;

/// Index of a condition in [`super::rules::MaterialRules::conditions`].
pub(crate) type CondId = u32;

/// A parsed material condition (`MaterialCondition`); registry references are inlined.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Condition {
    /// `BiomeCondition`: index into `MaterialRules::biome_sets`.
    Biome(u32),
    /// `NoiseThresholdCondition`: `noise` indexes `MaterialRules::noises` (id and 2D/3D).
    NoiseThreshold {
        noise: u32,
        min_threshold: f64,
        max_threshold: f64,
    },
    /// `VerticalGradientCondition`: `random` indexes `MaterialRules::random_names`.
    VerticalGradient {
        random: u32,
        true_at_and_below: VerticalAnchor,
        false_at_and_above: VerticalAnchor,
    },
    /// `YCondition` (`y_above`).
    Y {
        anchor: VerticalAnchor,
        surface_depth_multiplier: i32,
        add_stone_depth: bool,
    },
    /// `WaterCondition`.
    Water {
        offset: i32,
        surface_depth_multiplier: i32,
        add_stone_depth: bool,
    },
    /// `TemperatureCondition`.
    Temperature,
    /// `SteepCondition`.
    Steep,
    /// `NotCondition`.
    Not(CondId),
    /// `HoleCondition`.
    Hole,
    /// `AbovePreliminarySurfaceCondition`.
    AbovePreliminarySurface,
    /// `StoneDepthCondition`; `ceiling` is `surface_type == CaveSurface.CEILING`.
    StoneDepth {
        offset: i32,
        add_surface_depth: bool,
        secondary_depth_range: i32,
        ceiling: bool,
    },
}

/// The biomes of a `BiomeCondition` (`HolderSet<Biome>`), one bit per biome id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BiomeSet {
    bits: Vec<u64>,
}

impl BiomeSet {
    /// Adds a biome.
    pub(crate) fn insert(&mut self, biome: BiomeId) {
        let word = usize::from(biome) / 64;
        if word >= self.bits.len() {
            self.bits.resize(word + 1, 0);
        }
        self.bits[word] |= 1 << (biome % 64);
    }

    /// `HolderSet.contains(biome)`.
    pub(crate) fn contains(&self, biome: BiomeId) -> bool {
        self.bits
            .get(usize::from(biome) / 64)
            .is_some_and(|w| w & (1 << (biome % 64)) != 0)
    }

    /// The constant `BiomeCondition.compile` folds the condition to for a chunk whose biomes are
    /// all in `possible` (`canNeverMatch` → false, `willAlwaysMatch` → true), or `None` when the
    /// biome has to be looked up per block.
    pub(crate) fn fold(&self, possible: &[BiomeId]) -> Option<bool> {
        if !possible.iter().any(|&b| self.contains(b)) {
            Some(false)
        } else if possible.iter().all(|&b| self.contains(b)) {
            Some(true)
        } else {
            None
        }
    }
}

impl MaterialRuleContext<'_> {
    /// `ConditionEvaluator.test()` of condition `id` at the current block; notes down to where
    /// the run of solid blocks below it gets the same result ([`Self::limit`]).
    pub(super) fn test(&mut self, id: CondId) -> bool {
        let system = self.system;
        match system.rules.conditions[id as usize] {
            Condition::Biome(set) => match self.biome_folds[set as usize] {
                Some(constant) => constant,
                None => self.biome_in(set as usize),
            },
            Condition::NoiseThreshold {
                noise,
                min_threshold,
                max_threshold,
            } => self.noise_in_range(noise as usize, min_threshold, max_threshold),
            Condition::VerticalGradient {
                random,
                true_at_and_below,
                false_at_and_above,
            } => {
                let true_at_and_below = self.resolve_anchor_y(true_at_and_below);
                let false_at_and_above = self.resolve_anchor_y(false_at_and_above);
                if self.block_y <= true_at_and_below {
                    return true;
                }
                if self.block_y >= false_at_and_above {
                    self.limit(false_at_and_above.max(true_at_and_below + 1));
                    return false;
                }
                let (block_x, block_z) = (self.block_x, self.block_z);
                let randoms = &system.gradient_randoms[random as usize];
                let test = |block_y: i32| {
                    let probability = math::map(
                        f64::from(block_y),
                        f64::from(true_at_and_below),
                        f64::from(false_at_and_above),
                        1.0,
                        0.0,
                    );
                    let mut random = randoms.at(block_x, block_y, block_z);
                    f64::from(random.next_float()) < probability
                };
                let result = test(self.block_y);
                let mut same = self.block_y;
                while same - 1 > true_at_and_below && test(same - 1) == result {
                    same -= 1;
                }
                self.limit(same);
                result
            }
            Condition::Y {
                anchor,
                surface_depth_multiplier,
                add_stone_depth,
            } => {
                let lowest = self
                    .resolve_anchor_y(anchor)
                    .wrapping_add(self.surface_depth.wrapping_mul(surface_depth_multiplier));
                self.is_at_or_above(lowest, add_stone_depth)
            }
            Condition::Water {
                offset,
                surface_depth_multiplier,
                add_stone_depth,
            } => {
                let lowest = self
                    .water_height
                    .wrapping_add(offset)
                    .wrapping_add(self.surface_depth.wrapping_mul(surface_depth_multiplier));
                self.water_height == i32::MIN || self.is_at_or_above(lowest, add_stone_depth)
            }
            Condition::Temperature => {
                let biome = self.biome();
                self.limit(self.block_y);
                cold_enough_to_snow(
                    self.biomes.get(biome),
                    self.block_x,
                    self.block_y,
                    self.block_z,
                    system.sea_level,
                )
            }
            Condition::Steep => self.surface_gradient_x <= -4 || self.surface_gradient_z >= 4,
            Condition::Not(target) => !self.test(target),
            Condition::Hole => self.surface_depth <= 0,
            Condition::AbovePreliminarySurface => {
                let lowest = self.min_surface_level();
                self.is_at_or_above(lowest, false)
            }
            Condition::StoneDepth {
                offset,
                add_surface_depth,
                secondary_depth_range,
                ceiling,
            } => {
                let surface_depth = if add_surface_depth {
                    self.surface_depth
                } else {
                    0
                };
                let secondary_surface_depth = if secondary_depth_range == 0 {
                    0
                } else {
                    jcast::d2i(math::map(
                        self.surface_secondary(),
                        -1.0,
                        1.0,
                        0.0,
                        f64::from(secondary_depth_range),
                    ))
                };
                let deepest = 1_i32
                    .wrapping_add(offset)
                    .wrapping_add(surface_depth)
                    .wrapping_add(secondary_surface_depth);
                self.is_within(deepest, ceiling)
            }
        }
    }

    /// Whether the block's Y, plus its stone depth above with `add_stone_depth`, is at least
    /// `lowest`. The sum is the same for all blocks of the run.
    #[inline]
    fn is_at_or_above(&mut self, lowest: i32, add_stone_depth: bool) -> bool {
        if add_stone_depth {
            return self.block_y.wrapping_add(self.stone_depth_above) >= lowest;
        }
        let result = self.block_y >= lowest;
        if result {
            self.limit(lowest);
        }
        result
    }

    /// Whether the block's stone depth, above or with `ceiling` below it, is at most `deepest`.
    #[inline]
    fn is_within(&mut self, deepest: i32, ceiling: bool) -> bool {
        if ceiling {
            // The depth shrinks down the run: once within, the rest of the run is.
            let blocks = self.stone_depth_below.saturating_sub(deepest);
            if blocks > 0 {
                self.limit(self.block_y.saturating_sub(blocks - 1));
            }
            blocks <= 0
        } else {
            let blocks = deepest.saturating_sub(self.stone_depth_above);
            if blocks >= 0 {
                self.limit(self.block_y.saturating_sub(blocks));
            }
            blocks >= 0
        }
    }
}
