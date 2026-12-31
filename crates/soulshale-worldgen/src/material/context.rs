//! `MaterialRuleContext`: the state material rules read while the surface is built, computed
//! lazily per column and per block, and the per-chunk "compiled" state of the rule tree.
//!
//! The rules are evaluated for vertical runs of blocks, not block by block: everything the
//! evaluation of a block reads also notes how far down the answer stays the same
//! ([`MaterialRuleContext::limit`]). What the rules place at the block they then place on every
//! block down to [`MaterialRuleContext::same_down_to`], as far as the solid blocks reach.

use std::sync::Arc;

use soulshale_base::jcast;
use soulshale_chunk::{BiomeId, Section};

use super::condition::BiomeSet;
use super::rule::{FoldedRules, GradientColumns};
use super::system::{MaterialSystem, OreVeinFns};
use crate::anchor::{VerticalAnchor, WorldGenerationContext};
use crate::biome::BiomeRegistry;
use crate::density::{Program, SamplerContext};
use crate::mth::floor_f;
use crate::noise::{Noise, POINT_LANES, PointLanes};
use crate::proto::ProtoChunk;
use crate::volume::DensityVolume;
use soulshale_base::math;
use soulshale_data::block::BlockState;

/// `HOW_FAR_BELOW_PRELIMINARY_SURFACE_LEVEL_TO_BUILD_SURFACE`.
const BELOW_PRELIMINARY_SURFACE: i32 = 8;

/// The biomes per block of a chunk (`ChunkAccess.getBiome`), which do not change while its
/// surface is built.
pub(super) struct ChunkBiomes {
    sections: Vec<Arc<Section>>,
    min_y: i32,
    /// Per section and biome set of the rules: whether all of its blocks or none of them have a
    /// biome of the set, if one of both is known.
    folds: Vec<Option<bool>>,
    sets: usize,
}

impl ChunkBiomes {
    pub(super) fn new(chunk: &ProtoChunk, sets: &[BiomeSet]) -> Self {
        let sections = chunk.sections_for_biomes().to_vec();
        let mut folds = Vec::with_capacity(sections.len() * sets.len());
        let (mut last, mut possible) = (Vec::new(), Vec::new());
        for section in &sections {
            possible.clear();
            let biomes = section.biomes();
            biomes.for_each_in_palette(|biome| possible.push(biome));
            if !folds.is_empty() && possible == last {
                folds.extend_from_within(folds.len() - sets.len()..);
            } else {
                folds.extend(sets.iter().map(|set| set.fold(&possible)));
                std::mem::swap(&mut last, &mut possible);
            }
        }
        Self {
            sections,
            min_y: chunk.min_y(),
            folds,
            sets: sets.len(),
        }
    }

    /// Whether the block at `y` has a biome of set `set` if its section decides that, and the
    /// lowest Y from `bottom` up down to which the sections decide the same.
    fn fold(&self, set: usize, y: i32, bottom: i32) -> Option<(bool, i32)> {
        let (section, last) = (self.row(y) / 16, self.row(bottom) / 16);
        let fold = |section: usize| self.folds[section * self.sets + set];
        let known = fold(section)?;
        let below = (last..section).rev();
        let same = below.take_while(|&section| fold(section) == Some(known));
        let lowest = section - same.count();
        Some((known, self.min_y + jcast::len(lowest * 16)))
    }

    /// The biome of the block at `(x, y, z)` (`x` and `z` modulo the chunk, `y` clamped to it).
    pub(super) fn get(&self, x: i32, y: i32, z: i32) -> BiomeId {
        self.at(x, self.row(y), z)
    }

    /// [`Self::get`] and the lowest Y from `bottom` up down to which the blocks below have the
    /// same biome.
    fn run(&self, x: i32, y: i32, z: i32, bottom: i32) -> (BiomeId, i32) {
        let (row, bottom) = (self.row(y), self.row(bottom));
        let biome = self.at(x, row, z);
        let mut lowest = row;
        while lowest > bottom {
            let below = lowest - 1;
            match self.sections[below / 16].biomes().single() {
                Some(single) if single == biome => lowest = below / 16 * 16,
                None if self.at(x, below, z) == biome => lowest = below,
                _ => break,
            }
        }
        (biome, self.min_y + jcast::len(lowest))
    }

    #[inline]
    fn row(&self, y: i32) -> usize {
        let highest = jcast::len(self.sections.len() * 16) - 1;
        jcast::index((y - self.min_y).clamp(0, highest))
    }

    #[inline]
    fn at(&self, x: i32, row: usize, z: i32) -> BiomeId {
        let y = jcast::len(row % 16).cast_unsigned();
        self.sections[row / 16].biome((x & 15).cast_unsigned(), y, (z & 15).cast_unsigned())
    }
}

/// Rows `to..=from` of the current column with one known answer; none when `from < to`.
#[derive(Clone, Copy, Debug)]
struct Rows {
    from: i32,
    to: i32,
}

impl Rows {
    const NONE: Self = Self {
        from: i32::MIN,
        to: i32::MAX,
    };

    #[inline]
    fn contains(self, y: i32) -> bool {
        self.to <= y && y <= self.from
    }
}

/// A 2D noise at the columns of the chunk (index `x + z * 16`), sampled in one batch when it is
/// first read.
#[derive(Default)]
struct ColumnNoise(Option<Box<[f32; 256]>>);

impl ColumnNoise {
    /// The value at the column `(block_x, block_z)`: what sampling it alone gives.
    #[inline]
    fn get(&mut self, noise: &Noise, block_x: i32, block_z: i32) -> f32 {
        let values = self.0.get_or_insert_with(|| {
            let mut values = Box::new([0.0; 256]);
            let volume = DensityVolume::new(16, 1, 16, block_x & !15, 0, block_z & !15);
            noise.add_to_volume(&mut values[..], &volume, 1.0, 1.0, 1.0);
            values
        });
        values[jcast::index((block_x & 15) + (block_z & 15) * 16)]
    }
}

/// The values of a noise slot (`getNoiseSampler(noise, is3d)`).
enum SlotNoise {
    /// Read at `y = 0` of the column.
    Column(ColumnNoise),
    /// Read at the block: the values from row `from` down.
    Block {
        from: i32,
        values: [f32; POINT_LANES],
        /// The column they belong to (`update_xz` count).
        update_xz: u64,
    },
}

/// The evaluation context of the rule tree for one chunk (Vanilla creates one per
/// `buildSurface`). The update counter counts from 1 with the first column, so cache stamps of 0
/// mean "never computed".
pub(super) struct MaterialRuleContext<'a> {
    pub(super) system: &'a MaterialSystem,
    program: &'a Program,
    samplers: &'a mut SamplerContext,
    pub(super) biomes: &'a BiomeRegistry,
    chunk_biomes: &'a ChunkBiomes,
    generation: WorldGenerationContext,
    /// The volume ore vein densities are prefilled on.
    expected_volume: DensityVolume,
    /// The `y = 0` layer of `expected_volume` the preliminary surface level is sampled on.
    preliminary_surface_volume: DensityVolume,
    /// The sampled layer; empty until the first `min_surface_level` call.
    preliminary_surface: Vec<f32>,
    /// Per `BiomeCondition`: the constant it compiled to for this chunk, if any.
    pub(super) biome_folds: Vec<Option<bool>>,
    /// The rule tree folded with `biome_folds`.
    pub(super) rules: &'a FoldedRules,
    /// Per ore vein: the prefilled density and richness buffers.
    ore_densities: Vec<OreBuffers>,
    /// Per noise slot: its values around the current position.
    noise_values: Vec<SlotNoise>,
    pub(super) last_update_xz: u64,
    pub(super) gradient_columns: GradientColumns,
    pub(super) block_x: i32,
    pub(super) block_z: i32,
    pub(super) surface_gradient_x: i32,
    pub(super) surface_gradient_z: i32,
    pub(super) surface_depth: i32,
    surface_noise: ColumnNoise,
    surface_secondary_noise: ColumnNoise,
    clay_bands_offset_noise: ColumnNoise,
    min_surface_level_update: u64,
    min_surface_level: i32,
    /// The biome read last and the rows of the current column that have it.
    biome: (BiomeId, Rows),
    pub(super) block_y: i32,
    /// See [`Self::same_down_to`].
    same_down_to: i32,
    /// Index of the current block in `expected_volume`, if it is inside.
    block_index: Option<usize>,
    /// Column of the current block in `expected_volume` (`x + z * size_x`), if it is inside.
    column: Option<i32>,
    pub(super) water_height: i32,
    pub(super) stone_depth_below: i32,
    pub(super) stone_depth_above: i32,
}

/// The prefilled densities of one ore vein: the density (`values[0]`) and richness
/// (`values[1]`) over `volume`, the part of the expected volume where the density can be other
/// than its constant outside the vein's Y range (none when that part is empty).
struct OreBuffers {
    volume: Option<DensityVolume>,
    values: Option<[Vec<f32>; 2]>,
    /// The density is proven not to be positive anywhere in `volume` (then it is not
    /// sampled, and reads as its constant outside the vein's Y range, which is not either).
    absent: bool,
    /// The first index of the current column in the values, if `volume` holds the column
    /// (set by `update_xz`).
    column: Option<usize>,
    /// Rows of the current column where the density is known not to be positive.
    empty: Rows,
}

impl OreBuffers {
    /// Samples a vein over `expected_volume`.
    fn prefill(
        system: &MaterialSystem,
        program: &Program,
        samplers: &mut SamplerContext,
        fns: &OreVeinFns,
        expected_volume: &DensityVolume,
    ) -> Self {
        let period = system.ore_y_period;
        let mut volume = fns.prefill_volume(expected_volume, period);
        // A vein whose density is proven not to be positive anywhere in the chunk places
        // nothing: its density is never above zero and its richness never read, so neither is
        // sampled (nothing else reads their cache cells). Cells where that is proven are not
        // sampled either (#291). Around the box of the others the vein reads as the constant
        // outside its Y range, which is not positive.
        let mut absent = false;
        let mut cells = None;
        if system.ore_cells_private
            && let Some(full) = volume
        {
            let mut scratch = system.bounds_scratch.take_or(|| SamplerContext::new(true));
            cells = program.positive_cells(&mut scratch, fns.density, &full);
            system.bounds_scratch.give(scratch);
            match cells.as_ref().map(|cells| cells.hull) {
                Some(None) => absent = true,
                Some(Some(open)) if fns.y_range.is_some() => {
                    // Whole interpolation periods, so the cells stay the same.
                    let from = (math::floor_div(open.min_y, period) * period).max(full.min_y);
                    let to = ((math::floor_div(open.max_y(), period) + 1) * period)
                        .min(full.min_y + full.size_y);
                    volume = Some(DensityVolume::new(
                        open.size_x,
                        to - from,
                        open.size_z,
                        open.min_x,
                        from,
                        open.min_z,
                    ));
                }
                _ => {}
            }
        }
        let values = volume.filter(|_| !absent).map(|volume| {
            let mut density = system.ore_buffer(volume.len());
            let mut richness = system.ore_buffer(volume.len());
            if let Some(cells) = cells {
                density.fill(ABSENT_DENSITY);
                let mut part_density = system.ore_buffer(0);
                let mut part_richness = system.ore_buffer(0);
                for part in cells.columns(&volume, period) {
                    part_density.resize(part.len(), 0.0);
                    part_richness.resize(part.len(), 0.0);
                    let out = (&mut part_density[..], &mut part_richness[..]);
                    if sample_vein(system, program, samplers, fns, &part, out) {
                        copy_columns(&part, &part_density, &volume, &mut density);
                        copy_columns(&part, &part_richness, &volume, &mut richness);
                    }
                }
                system.ore_buffers.give(Box::new(part_density));
                system.ore_buffers.give(Box::new(part_richness));
            } else {
                // Every density is written: the reused buffer is not cleared.
                let out = (&mut density[..], &mut richness[..]);
                sample_vein(system, program, samplers, fns, &volume, out);
            }
            [density, richness]
        });
        Self {
            volume,
            values,
            absent,
            column: None,
            empty: Rows::NONE,
        }
    }

    /// The index of block `y` of the current column in the prefilled values, if `volume`
    /// holds it.
    #[inline]
    fn index(&self, y: i32) -> Option<usize> {
        let (volume, start) = (self.volume.as_ref()?, self.column?);
        let row = y.wrapping_sub(volume.min_y);
        (0..volume.size_y)
            .contains(&row)
            .then(|| start + jcast::index(row))
    }
}

/// Samples the density of a vein over `volume` and its richness where the density is above zero:
/// only there is it read. Returns whether the density is above zero anywhere.
fn sample_vein(
    system: &MaterialSystem,
    program: &Program,
    samplers: &mut SamplerContext,
    fns: &OreVeinFns,
    volume: &DensityVolume,
    (density, richness): (&mut [f32], &mut [f32]),
) -> bool {
    program.sample_volume(samplers, fns.density, density, volume);
    // (A NaN passes the vein's test.)
    let mask: Vec<bool> = density.iter().map(|&d| d > 0.0 || d.is_nan()).collect();
    let any = mask.contains(&true);
    if !system.ore_cells_private {
        program.sample_volume(samplers, fns.richness, richness, volume);
    } else if any {
        program.sample_volume_masked(samplers, fns.richness, richness, volume, &mask);
    }
    any
}

/// Copies the values over `part` to their places in `out`, the values over `volume`, which holds
/// `part`.
fn copy_columns(part: &DensityVolume, values: &[f32], volume: &DensityVolume, out: &mut [f32]) {
    let rows = jcast::index(part.size_y);
    let (from_x, from_y, from_z) = (
        part.min_x - volume.min_x,
        part.min_y - volume.min_y,
        part.min_z - volume.min_z,
    );
    for z in 0..part.size_z {
        for x in 0..part.size_x {
            let from = part.index(x, 0, z);
            let to = volume.index(from_x + x, from_y, from_z + z);
            out[to..to + rows].copy_from_slice(&values[from..from + rows]);
        }
    }
}

/// What a vein's density reads as where it is proven not to be positive (any such value has
/// the same effect: the vein places nothing).
const ABSENT_DENSITY: f32 = -1.0;

impl Drop for MaterialRuleContext<'_> {
    /// Gives the prefill buffers back for the next chunk.
    fn drop(&mut self) {
        for buffers in &mut self.ore_densities {
            if let Some(values) = buffers.values.take() {
                for values in values {
                    self.system.ore_buffers.give(Box::new(values));
                }
            }
        }
    }
}

impl<'a> MaterialRuleContext<'a> {
    /// The program and sampler context the rules sample through (for the aquifer of carved
    /// blocks, which shares the chunk's caches).
    pub(super) fn program_and_samplers(&mut self) -> (&Program, &mut SamplerContext) {
        (self.program, &mut *self.samplers)
    }

    /// The context plus `ruleSource.compile(context)`: `rules` is the rule tree folded with
    /// `biome_folds` (`MaterialRules::biome_folds`), and ore vein densities are prefilled over
    /// `expected_volume`, in the rule tree's compile order.
    #[allow(clippy::too_many_arguments, reason = "wires up separate parts")]
    pub(super) fn compile(
        system: &'a MaterialSystem,
        program: &'a Program,
        samplers: &'a mut SamplerContext,
        biomes: &'a BiomeRegistry,
        chunk_biomes: &'a ChunkBiomes,
        generation: WorldGenerationContext,
        expected_volume: DensityVolume,
        rules: &'a FoldedRules,
        biome_folds: Vec<Option<bool>>,
    ) -> Self {
        let ore_densities = system
            .ore_vein_fns
            .iter()
            .map(|fns| OreBuffers::prefill(system, program, samplers, fns, &expected_volume))
            .collect();
        Self {
            system,
            program,
            samplers,
            biomes,
            chunk_biomes,
            generation,
            expected_volume,
            preliminary_surface_volume: DensityVolume::new(
                expected_volume.size_x,
                1,
                expected_volume.size_z,
                expected_volume.min_x,
                0,
                expected_volume.min_z,
            ),
            preliminary_surface: Vec::new(),
            biome_folds,
            rules,
            ore_densities,
            noise_values: system
                .rules
                .noises
                .iter()
                .map(|key| {
                    if key.is_3d {
                        SlotNoise::Block {
                            from: 0,
                            values: [0.0; POINT_LANES],
                            update_xz: 0,
                        }
                    } else {
                        SlotNoise::Column(ColumnNoise::default())
                    }
                })
                .collect(),
            last_update_xz: 0,
            gradient_columns: [None; 2],
            block_x: 0,
            block_z: 0,
            surface_gradient_x: 0,
            surface_gradient_z: 0,
            surface_depth: 0,
            surface_noise: ColumnNoise::default(),
            surface_secondary_noise: ColumnNoise::default(),
            clay_bands_offset_noise: ColumnNoise::default(),
            min_surface_level_update: 0,
            min_surface_level: 0,
            biome: (0, Rows::NONE),
            block_y: 0,
            same_down_to: 0,
            block_index: None,
            column: None,
            water_height: 0,
            stone_depth_below: 0,
            stone_depth_above: 0,
        }
    }

    /// `updateXZ`: moves to a new column.
    pub(super) fn update_xz(
        &mut self,
        block_x: i32,
        block_z: i32,
        surface_gradient_x: i32,
        surface_gradient_z: i32,
    ) {
        self.last_update_xz += 1;
        self.biome.1 = Rows::NONE;
        self.block_x = block_x;
        self.block_z = block_z;
        self.surface_gradient_x = surface_gradient_x;
        self.surface_gradient_z = surface_gradient_z;
        let noise = self
            .surface_noise
            .get(&self.system.surface_noise, block_x, block_z);
        self.surface_depth = self
            .system
            .surface_depth_of(f64::from(noise), block_x, block_z);
        let volume = &self.expected_volume;
        let (column_x, column_z) = (block_x - volume.min_x, block_z - volume.min_z);
        self.column = ((0..volume.size_x).contains(&column_x)
            && (0..volume.size_z).contains(&column_z))
        .then_some(column_x + column_z * volume.size_x);
        for buffers in &mut self.ore_densities {
            buffers.empty = Rows::NONE;
            buffers.column = buffers.volume.and_then(|v| {
                let (x, z) = (block_x.wrapping_sub(v.min_x), block_z.wrapping_sub(v.min_z));
                ((0..v.size_x).contains(&x) && (0..v.size_z).contains(&z))
                    .then(|| jcast::index((x + z * v.size_x) * v.size_y))
            });
        }
    }

    /// `updateY`: moves to a new block of the column. The run of solid blocks it is in goes on
    /// below it: there the stone depth above grows and the one below shrinks by one per block,
    /// and the water height stays.
    pub(super) fn update_y(
        &mut self,
        stone_depth_above: i32,
        stone_depth_below: i32,
        water_height: i32,
        block_y: i32,
    ) {
        self.block_y = block_y;
        self.same_down_to = i32::MIN;
        let volume = &self.expected_volume;
        let row = block_y.wrapping_sub(volume.min_y);
        self.block_index = match self.column {
            Some(column) if (0..volume.size_y).contains(&row) => {
                Some(jcast::index(row + column * volume.size_y))
            }
            _ => None,
        };
        self.water_height = water_height;
        self.stone_depth_below = stone_depth_below;
        self.stone_depth_above = stone_depth_above;
    }

    /// Notes that something the evaluation read gives the same answer only down to `y`.
    #[inline]
    pub(super) fn limit(&mut self, y: i32) {
        self.same_down_to = self.same_down_to.max(y);
    }

    /// The lowest Y of the current run of solid blocks (or below it) down to which the rules do
    /// what they did at the current block since [`Self::update_y`].
    #[inline]
    pub(super) fn same_down_to(&self) -> i32 {
        self.same_down_to
    }

    /// `getSurfaceSecondary()`.
    pub(super) fn surface_secondary(&mut self) -> f64 {
        let noise = &self.system.surface_secondary_noise;
        let value = self
            .surface_secondary_noise
            .get(noise, self.block_x, self.block_z);
        f64::from(value)
    }

    /// `getBand(x, y, z)` at the current block.
    pub(super) fn band(&mut self) -> BlockState {
        self.limit(self.block_y);
        let noise = &self.system.clay_bands_offset_noise;
        let offset = self
            .clay_bands_offset_noise
            .get(noise, self.block_x, self.block_z);
        self.system.band_at(offset, self.block_y)
    }

    /// Whether `getBiome()` is in biome set `set`.
    pub(super) fn biome_in(&mut self, set: usize) -> bool {
        let bottom = self.run_bottom();
        if let Some((known, to)) = self.chunk_biomes.fold(set, self.block_y, bottom) {
            self.limit(to);
            return known;
        }
        self.system.rules.biome_sets[set].contains(self.biome())
    }

    /// The lowest block of the current run of solid blocks (or below the chunk).
    fn run_bottom(&self) -> i32 {
        self.block_y.saturating_sub(self.stone_depth_below - 1)
    }

    /// `getBiome()`.
    pub(super) fn biome(&mut self) -> BiomeId {
        if !self.biome.1.contains(self.block_y) {
            let from = self.block_y;
            let bottom = self.run_bottom();
            let (biome, to) = self
                .chunk_biomes
                .run(self.block_x, from, self.block_z, bottom);
            self.biome = (biome, Rows { from, to });
        }
        self.limit(self.biome.1.to);
        self.biome.0
    }

    /// Whether the value of noise slot `slot` at the current column (2D) or block (3D) is in
    /// `min..=max`.
    pub(super) fn noise_in_range(&mut self, slot: usize, min: f64, max: f64) -> bool {
        let in_range = |value: f64| value >= min && value <= max;
        let noise = &self.system.noises[slot];
        let (x, y, z) = (self.block_x, self.block_y, self.block_z);
        match &mut self.noise_values[slot] {
            SlotNoise::Column(values) => in_range(f64::from(values.get(noise, x, z))),
            SlotNoise::Block {
                from,
                values,
                update_xz,
            } => {
                let row = |from: i32| usize::try_from(i64::from(from) - i64::from(y)).ok();
                let mut at = row(*from)
                    .filter(|&row| *update_xz == self.last_update_xz && row < POINT_LANES);
                if at.is_none() {
                    // The rows below are likely read next.
                    let points = PointLanes {
                        x: [f64::from(x); POINT_LANES],
                        y: std::array::from_fn(|row| f64::from(y - jcast::len(row))),
                        z: [f64::from(z); POINT_LANES],
                    };
                    *values = noise.get_lanes(&points);
                    (*from, *update_xz) = (y, self.last_update_xz);
                    at = Some(0);
                }
                let values = &values[at.unwrap_or(0)..];
                let result = in_range(f64::from(values[0]));
                let same = values
                    .iter()
                    .take_while(|&&value| in_range(f64::from(value)) == result)
                    .count();
                self.limit(y - (jcast::len(same) - 1));
                result
            }
        }
    }

    /// `getMinSurfaceLevel()`: the preliminary surface level (`chunk_surface_level`) minus a
    /// margin, cached per column; the first call samples the whole layer of the chunk.
    #[inline]
    pub(super) fn min_surface_level(&mut self) -> i32 {
        if self.min_surface_level_update != self.last_update_xz {
            self.update_min_surface_level();
        }
        self.min_surface_level
    }

    /// Computes [`Self::min_surface_level`] for the current column.
    #[inline(never)]
    fn update_min_surface_level(&mut self) {
        {
            self.min_surface_level_update = self.last_update_xz;
            let function = self.system.preliminary_surface;
            let level =
                match self
                    .preliminary_surface_volume
                    .index_of_block(self.block_x, 0, self.block_z)
                {
                    Some(index) => {
                        if self.preliminary_surface.is_empty() {
                            let volume = self.preliminary_surface_volume;
                            self.preliminary_surface = vec![0.0; volume.len()];
                            self.program.sample_volume(
                                self.samplers,
                                function,
                                &mut self.preliminary_surface,
                                &volume,
                            );
                        }
                        self.preliminary_surface[index]
                    }
                    None => self.program.sample_value(
                        self.samplers,
                        function,
                        self.block_x,
                        0,
                        self.block_z,
                    ),
                };
            self.min_surface_level = floor_f(level)
                .wrapping_add(self.surface_depth)
                .wrapping_sub(BELOW_PRELIMINARY_SURFACE);
        }
    }

    /// Notes down to which row the density of ore vein `vein`, which is not positive at the
    /// current block, is known not to be.
    pub(super) fn limit_to_empty_vein(&mut self, vein: usize) {
        let y = self.block_y;
        if self.block_index.is_none() {
            // Sampled block by block there.
            self.limit(y);
            return;
        }
        let buffers = &mut self.ore_densities[vein];
        if !buffers.empty.contains(y) {
            // Outside the prefilled rows the density is a constant that is not positive.
            let mut to = self.expected_volume.min_y;
            if let (Some(volume), Some(start), Some(values)) =
                (&buffers.volume, buffers.column, &buffers.values)
                && y >= volume.min_y
            {
                let rows = jcast::index((y - volume.min_y + 1).min(volume.size_y));
                #[allow(
                    clippy::neg_cmp_op_on_partial_ord,
                    reason = "Java's negated comparison, which lets NaN through like Vanilla"
                )]
                let positive = |density: &f32| !(*density <= 0.0);
                if let Some(row) = values[0][start..start + rows].iter().rposition(positive) {
                    to = volume.min_y + jcast::len(row) + 1;
                }
            }
            buffers.empty = Rows { from: y, to };
        }
        let to = buffers.empty.to;
        self.limit(to);
    }

    /// `resolveAnchorY(anchor)`.
    pub(super) fn resolve_anchor_y(&self, anchor: VerticalAnchor) -> i32 {
        anchor.resolve_y(&self.generation)
    }

    /// Ore vein density (`which = 0`) or richness (`1`) at the current block
    /// (`getDensitiesInChunk(function, true)`): prefilled inside the expected volume, sampled
    /// outside it.
    pub(super) fn prefilled_density(&mut self, vein: usize, which: usize) -> f32 {
        let (x, y, z) = (self.block_x, self.block_y, self.block_z);
        if let (Some(_), Some(_)) = (self.block_index, self.column) {
            let buffers = &self.ore_densities[vein];
            if buffers.absent {
                return ABSENT_DENSITY;
            }
            if let (Some(index), Some(values)) = (buffers.index(y), &buffers.values) {
                return values[which][index];
            }
            // Inside the expected volume but outside the vein's Y range: only the density
            // is read there, and it is the constant outside the range.
            self.system.ore_vein_fns[vein].y_range.map_or(0.0, |r| r.2)
        } else {
            let fns = &self.system.ore_vein_fns[vein];
            let function = if which == 0 {
                fns.density
            } else {
                fns.richness
            };
            self.program.sample_value(self.samplers, function, x, y, z)
        }
    }

    /// Ore vein filler gap at the current block (`getDensitiesInChunk(function, false)`).
    pub(super) fn filler_gap(&mut self, vein: usize) -> f32 {
        let function = self.system.ore_vein_fns[vein].filler_gap;
        self.program.sample_value(
            self.samplers,
            function,
            self.block_x,
            self.block_y,
            self.block_z,
        )
    }
}
