//! `MaterialSystem`: builds the surface of a chunk by running the material rule tree down the
//! runs of solid blocks of every column, plus the eroded badlands pillars and frozen ocean icebergs.

use soulshale_base::jcast;
use soulshale_data::names;
use std::sync::Arc;

use soulshale_base::math::{floor, floor_div, java_min};
use soulshale_base::random::{PositionalRandomFactory, RandomSource};
use soulshale_base::scratch::ScratchPool;
use soulshale_chunk::BiomeId;
use soulshale_data::block::{BlockId, BlockState};
use soulshale_datapack::LoadedPacks;

use super::context::{ChunkBiomes, MaterialRuleContext};
use super::rule::{FoldedRules, YBoundsInput};
use super::rules::MaterialRules;
use crate::Error;
use crate::anchor::WorldGenerationContext;
use crate::aquifer::Aquifer;
use crate::biome::{BiomeData, BiomeRegistry};
use crate::blocks::BlockSet;
use crate::blocks::default_state;
use crate::carver::CarvingMask;
use crate::density::{DensityCompiler, DensityParser, FnId, Program, SamplerContext};
use crate::noise::Noise;
use crate::noise_columns::{BlockKind, NoiseColumns, Run};
use crate::proto::{ProtoChunk, WgHeightmap};
use crate::random::AnyPositional;
use crate::random_state::RandomState;
use crate::settings::NoiseGeneratorSettings;
use crate::volume::DensityVolume;

/// Number of clay bands (`generateBands`).
pub const CLAY_BAND_COUNT: usize = 192;
/// `DimensionType.WAY_BELOW_MIN_Y`.
const WAY_BELOW_MIN_Y: i32 = -2032 << 4;

/// What 26.4's `ChunkTerrainBuilder.fillColumn` does besides the material rules: the carving
/// mask applied while a column is filled, and the post-processing marks in its order.
#[derive(Debug)]
pub struct ColumnTerrain<'a> {
    /// The chunk's carving mask, if a carver reached it.
    pub mask: Option<&'a CarvingMask>,
    /// The chunk's aquifer: `computeSubstance` of carved blocks at density 0.
    pub aquifer: &'a mut Aquifer,
    /// `#minecraft:uncarvable`.
    pub uncarvable: &'a BlockSet,
    /// `minecraft:dirt`: evaluated again as a top block below a carved-out top block.
    pub dirt: BlockId,
    /// The blocks of the noise, before any rule or extension ran.
    pub columns: &'a NoiseColumns,
}

/// Calls `f` with every set bit of `words` in `from..=to` (bits past the words are clear),
/// highest first.
#[allow(
    clippy::cast_possible_truncation,
    reason = "bit offsets within a word: below 64"
)]
fn for_each_set_bit_rev(words: &[u64], from: usize, to: usize, mut f: impl FnMut(usize)) {
    if from > to {
        return;
    }
    let (first, last) = (from / 64, to / 64);
    for index in (first..=last).rev() {
        let Some(&word) = words.get(index) else {
            continue;
        };
        let mut word = word;
        if index == last && to % 64 < 63 {
            word &= (1u64 << (to % 64 + 1)) - 1;
        }
        if index == first {
            word &= !0u64 << (from % 64);
        }
        while word != 0 {
            let bit = 63 - word.leading_zeros() as usize;
            f(index * 64 + bit);
            word &= !(1u64 << bit);
        }
    }
}

/// `getSurfaceGradientX`/`Z` of the noise column tops.
fn gradients(tops: &[i32; 256], x: usize, z: usize) -> (i32, i32) {
    let top = |x: usize, z: usize| tops[x + z * 16];
    (
        top((x + 1).min(15), z) - top(x.saturating_sub(1), z),
        top(x, (z + 1).min(15)) - top(x, z.saturating_sub(1)),
    )
}

/// The compiled density functions of one ore vein occurrence.
#[derive(Clone, Copy, Debug)]
pub(super) struct OreVeinFns {
    pub density: FnId,
    pub richness: FnId,
    pub filler_gap: FnId,
    /// `[min, max)` block Y outside of which the density is a constant `<= 0` (the third
    /// value), so the vein never places a block and its richness is never read there.
    pub y_range: Option<(i32, i32, f32)>,
}

impl OreVeinFns {
    /// The part of `expected` the densities are prefilled on (`None` when empty): its Y extent
    /// is cut to the vein's Y range, widened to multiples of `y_period` so interpolation sees
    /// the same cells.
    pub(super) fn prefill_volume(
        &self,
        expected: &DensityVolume,
        y_period: i32,
    ) -> Option<DensityVolume> {
        let Some((min, max, _)) = self.y_range else {
            return Some(*expected);
        };
        let end = expected.min_y + expected.size_y;
        let from = expected.min_y.max(floor_div(min, y_period) * y_period);
        let to = end.min((floor_div(max - 1, y_period) + 1) * y_period);
        (to > from).then(|| {
            DensityVolume::new(
                expected.size_x,
                to - from,
                expected.size_z,
                expected.min_x,
                from,
                expected.min_z,
            )
        })
    }
}

/// The surface builder of one world's noise settings (`MaterialSystem`) together with its
/// parsed material rule (`NoiseGeneratorSettings.material_rule`).
///
/// Immutable after construction and shared by all chunk tasks; every call takes the chunk's
/// [`SamplerContext`] (`noiseChunk.cachingSamplers()`), which is used in Vanilla's order.
#[derive(Debug)]
pub struct MaterialSystem {
    default_block: BlockState,
    pub(super) sea_level: i32,
    generator_min_y: i32,
    generator_height: i32,
    /// `preliminarySurfaceFunction`: the router's `chunk_surface_level`.
    pub(super) preliminary_surface: FnId,
    clay_bands: [BlockState; CLAY_BAND_COUNT],
    pub(super) clay_bands_offset_noise: Arc<Noise>,
    badlands_pillar_noise: Arc<Noise>,
    badlands_pillar_roof_noise: Arc<Noise>,
    badlands_surface_noise: Arc<Noise>,
    iceberg_pillar_noise: Arc<Noise>,
    iceberg_pillar_roof_noise: Arc<Noise>,
    iceberg_surface_noise: Arc<Noise>,
    noise_random: AnyPositional,
    pub(super) surface_noise: Arc<Noise>,
    pub(super) surface_secondary_noise: Arc<Noise>,
    pub(super) rules: MaterialRules,
    /// Noise instances of `rules.noises`.
    pub(super) noises: Vec<Arc<Noise>>,
    /// Random factories of `rules.random_names`.
    pub(super) gradient_randoms: Vec<AnyPositional>,
    /// Density functions of `rules.ore_veins`.
    pub(super) ore_vein_fns: Vec<OreVeinFns>,
    /// `getOrCreateRandomFactory("minecraft:ore")`.
    pub(super) ore_random: AnyPositional,
    /// [`Program::interpolation_y_period`] of the program the ore veins are compiled into.
    pub(super) ore_y_period: i32,
    /// Whether nothing but the ore vein functions reads their cache cells
    /// ([`Program::cells_private_to`]): then a vein that provably places nothing in a chunk
    /// need not be sampled there.
    pub(super) ore_cells_private: bool,
    /// The contexts the bounds of the ore vein densities are computed in, reused per chunk.
    pub(super) bounds_scratch: ScratchPool<SamplerContext>,
    /// The ore vein prefill buffers, reused per chunk.
    pub(super) ore_buffers: ScratchPool<Vec<f32>>,
    eroded_badlands: Option<BiomeId>,
    frozen_ocean: Option<BiomeId>,
    deep_frozen_ocean: Option<BiomeId>,
    water: BlockId,
    snow_block: BlockState,
    packed_ice: BlockState,
}

impl MaterialSystem {
    /// The material system of `settings` for a world with `random_state`: creates the noises
    /// and clay bands (`new MaterialSystem(randomState, ...)`), parses `settings.material_rule`
    /// and compiles the density functions it references into `compiler`.
    pub fn new(
        packs: &LoadedPacks,
        settings: &NoiseGeneratorSettings,
        random_state: &RandomState,
        biomes: &BiomeRegistry,
        compiler: &mut DensityCompiler<'_>,
    ) -> Result<Self, Error> {
        let rules =
            MaterialRules::parse(packs, &settings.material_rule, &|name| biomes.id_of(name))?;
        let default_block = settings
            .default_block
            .or_else(|| rules.trailing_block())
            .ok_or_else(|| {
                Error::new("noise settings: no default_block and no trailing block material rule")
            })?;
        let mut parser = DensityParser::new(packs);
        let mut compile = |json: &serde_json::Value| -> Result<FnId, Error> {
            Ok(compiler.compile(&parser.parse(json)?))
        };
        let ore_vein_fns = rules
            .ore_veins
            .iter()
            .map(|vein| {
                Ok(OreVeinFns {
                    density: compile(&vein.density)?,
                    richness: compile(&vein.richness)?,
                    filler_gap: compile(&vein.filler_gap)?,
                    y_range: None,
                })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let program = compiler.program();
        let ore_vein_fns: Vec<OreVeinFns> = ore_vein_fns
            .into_iter()
            .map(|fns| OreVeinFns {
                y_range: program
                    .y_range_choice(fns.density)
                    .filter(|&(_, _, outside)| outside <= 0.0),
                ..fns
            })
            .collect();
        let ore_y_period = program.interpolation_y_period();
        let ore_functions: Vec<FnId> = ore_vein_fns
            .iter()
            .flat_map(|fns| [fns.density, fns.richness, fns.filler_gap])
            .collect();
        let ore_cells_private = program.cells_private_to(&ore_functions);
        let preliminary_surface = compiler.compile(&settings.router.chunk_surface_level);
        let noise_random = *random_state.random();
        let noise = |id: &str| random_state.noise(id);
        Ok(Self {
            bounds_scratch: ScratchPool::default(),
            ore_buffers: ScratchPool::new(64),
            default_block,
            sea_level: settings.sea_level,
            generator_min_y: settings.min_y,
            generator_height: settings.height,
            preliminary_surface,
            clay_bands_offset_noise: noise(names::worldgen::noise::CLAY_BANDS_OFFSET),
            clay_bands: generate_bands(&mut noise_random.with_hash_of("minecraft:clay_bands")),
            surface_noise: noise(names::worldgen::noise::SURFACE),
            surface_secondary_noise: noise(names::worldgen::noise::SURFACE_SECONDARY),
            badlands_pillar_noise: noise(names::worldgen::noise::BADLANDS_PILLAR),
            badlands_pillar_roof_noise: noise(names::worldgen::noise::BADLANDS_PILLAR_ROOF),
            badlands_surface_noise: noise(names::worldgen::noise::BADLANDS_SURFACE),
            iceberg_pillar_noise: noise(names::worldgen::noise::ICEBERG_PILLAR),
            iceberg_pillar_roof_noise: noise(names::worldgen::noise::ICEBERG_PILLAR_ROOF),
            iceberg_surface_noise: noise(names::worldgen::noise::ICEBERG_SURFACE),
            noise_random,
            noises: rules.noises.iter().map(|key| noise(&key.id)).collect(),
            gradient_randoms: rules
                .random_names
                .iter()
                .map(|name| random_state.random_factory(name))
                .collect(),
            ore_vein_fns,
            ore_y_period,
            ore_cells_private,
            ore_random: random_state.random_factory(names::worldgen::feature_type::ORE),
            rules,
            eroded_badlands: biomes.id_of(names::worldgen::biome::ERODED_BADLANDS),
            frozen_ocean: biomes.id_of(names::worldgen::biome::FROZEN_OCEAN),
            deep_frozen_ocean: biomes.id_of(names::worldgen::biome::DEEP_FROZEN_OCEAN),
            water: soulshale_data::block::ids::WATER,
            snow_block: default_state(names::block::SNOW_BLOCK),
            packed_ice: default_state(names::block::PACKED_ICE),
        })
    }

    /// The block solid noise fills (settings' `default_block`, else the material rule's
    /// trailing block).
    pub fn default_block(&self) -> BlockState {
        self.default_block
    }

    /// `getSeaLevel()`.
    pub fn sea_level(&self) -> i32 {
        self.sea_level
    }

    /// The clay bands of the badlands (`clayBands`).
    pub fn clay_bands(&self) -> &[BlockState; CLAY_BAND_COUNT] {
        &self.clay_bands
    }

    /// `new WorldGenerationContext(generator, chunk.getHeightAccessorForGeneration())`.
    pub fn generation_context(&self, chunk: &ProtoChunk) -> WorldGenerationContext {
        WorldGenerationContext::clamped(
            self.generator_min_y,
            self.generator_height,
            self.sea_level,
            chunk.min_y(),
            chunk.height(),
        )
    }

    /// Drops the reused bounds contexts (made again by the next chunk).
    pub fn release_scratch(&self) {
        self.bounds_scratch.release();
        self.ore_buffers.release();
    }

    /// A buffer of `len` values from the ore buffer pool (contents unspecified).
    pub(super) fn ore_buffer(&self, len: usize) -> Vec<f32> {
        let mut buffer = *self.ore_buffers.take_or(Vec::new);
        buffer.resize(len, 0.0);
        buffer
    }

    /// `buildSurface`: applies the material rule to every solid block of the chunk, top down per
    /// column, and adds eroded badlands pillars and frozen ocean icebergs.
    ///
    /// `noise_volume` is the noise chunk's volume (`noiseChunk.volume()`), `samplers` its caching
    /// context and `possible_biomes` the biomes the chunk may contain (its biomes per block are
    /// already set).
    #[allow(clippy::too_many_arguments, reason = "hot path: plain inputs")]
    pub fn build_surface(
        &self,
        program: &Program,
        samplers: &mut SamplerContext,
        chunk: &mut ProtoChunk,
        biomes: &BiomeRegistry,
        noise_volume: &DensityVolume,
        possible_biomes: &[BiomeId],
        terrain: &mut ColumnTerrain<'_>,
    ) {
        let chunk_pos = chunk.pos();
        let min_block_x = chunk_pos.min_block_x();
        let min_block_z = chunk_pos.min_block_z();
        let min_y = chunk.min_y();
        let columns = terrain.columns;
        // `NoiseChunk.volumeWithBlocks()`: up to the highest block of the noise.
        let tops: [i32; 256] = std::array::from_fn(|column| columns.top(column));
        let max_block_y = tops.iter().copied().max().unwrap_or(min_y) - 1;
        let narrowed_volume = narrowed_volume(noise_volume, max_block_y);
        let generation = self.generation_context(chunk);
        let biome_folds = self.rules.biome_folds(Some(possible_biomes));
        let rules = FoldedRules::new(
            &self.rules,
            &biome_folds,
            Some(&YBoundsInput {
                generation: &generation,
                ore_veins: &self.ore_vein_fns,
            }),
        );
        let chunk_biomes = ChunkBiomes::new(chunk, &self.rules.biome_sets);
        let mut context = MaterialRuleContext::compile(
            self,
            program,
            samplers,
            biomes,
            &chunk_biomes,
            generation,
            narrowed_volume,
            &rules,
            biome_folds,
        );

        let mut runs: Vec<Run> = Vec::new();
        for x in 0..16 {
            for z in 0..16 {
                let block_x = min_block_x + jcast::len(x);
                let block_z = min_block_z + jcast::len(z);
                let starting_height = tops[x + z * 16];
                let surface_biome = chunk_biomes.get(block_x, starting_height, block_z);
                runs.clear();
                // What the rules need not write again.
                let mut solid_block = columns.solid_block;
                if Some(surface_biome) == self.eroded_badlands {
                    solid_block = None;
                    // Its pillars are solid blocks the noise does not have.
                    self.eroded_badlands_extension(chunk, block_x, block_z, starting_height);
                    runs_of_blocks(chunk, block_x, block_z, &mut runs);
                } else {
                    runs.extend(columns.runs(x + z * 16));
                }
                let (gradient_x, gradient_z) = gradients(&tops, x, z);
                context.update_xz(block_x, block_z, gradient_x, gradient_z);

                let mut stone_above_depth = 0;
                let mut water_height = i32::MIN;
                for run in &runs {
                    match run.kind {
                        BlockKind::Air => {
                            stone_above_depth = 0;
                            water_height = i32::MIN;
                        }
                        BlockKind::Fluid => {
                            if water_height == i32::MIN {
                                water_height = run.top + 1;
                            }
                        }
                        BlockKind::Solid => {
                            let ceiling = ceiling_of(run, min_y);
                            let mut y = run.top;
                            while y >= run.bottom {
                                context.update_y(
                                    stone_above_depth + run.top - y + 1,
                                    y - ceiling + 1,
                                    water_height,
                                    y,
                                );
                                let at = (block_x, y, block_z);
                                let bottom =
                                    context.apply_run(at, run.bottom, |bottom, top, state| {
                                        let blocks = Run {
                                            bottom,
                                            top,
                                            ..*run
                                        };
                                        if Some(state) != solid_block {
                                            set_rule_blocks(
                                                chunk, terrain, block_x, block_z, blocks, state,
                                            );
                                        }
                                    });
                                y = bottom - 1;
                            }
                            stone_above_depth += run.top - run.bottom + 1;
                        }
                    }
                }

                Self::finish_column(&mut context, chunk, terrain, &runs, block_x, block_z);
                if Some(surface_biome) == self.frozen_ocean
                    || Some(surface_biome) == self.deep_frozen_ocean
                {
                    let min_surface_level = context.min_surface_level();
                    self.frozen_ocean_extension(
                        min_surface_level,
                        biomes.get(surface_biome),
                        chunk,
                        terrain.mask,
                        block_x,
                        block_z,
                        starting_height,
                    );
                }
            }
        }
    }

    /// The rest of `fillColumn` after the rules ran down the column at `(block_x, block_z)`:
    /// carved solid blocks become what the aquifer has there (unless uncarvable), dirt below a
    /// carved-out top block is evaluated again as a top block, and the column's fluids are
    /// marked for post-processing top down, as Vanilla marks them while it fills the column.
    /// `runs` is the column before the rules.
    fn finish_column(
        context: &mut MaterialRuleContext<'_>,
        chunk: &mut ProtoChunk,
        terrain: &mut ColumnTerrain<'_>,
        runs: &[Run],
        block_x: i32,
        block_z: i32,
    ) {
        let (lx, lz) = (block_x & 15, block_z & 15);
        let min_y = chunk.min_y();
        // The noise fluids marked for post-processing, by row.
        let marks = terrain.columns.marks(jcast::index(lx + lz * 16));
        let row_of = |y: i32| jcast::index(y - min_y);
        let top = chunk.height_at(
            WgHeightmap::WorldSurface,
            lx.unsigned_abs() as usize,
            lz.unsigned_abs() as usize,
        );
        let carved = terrain
            .mask
            .and_then(|mask| Some((mask, mask.carved_range(lx, lz, min_y, top)?)));
        let Some((mask, (_, highest))) = carved else {
            // The marked fluids top down, straight from the set bits of the column.
            if top >= min_y {
                for_each_set_bit_rev(marks, 0, row_of(top), |row| {
                    chunk.mark_post_processing(block_x, min_y + jcast::len(row), block_z);
                });
            }
            return;
        };
        // The walk only changes the block it is at, and reads that one and the marked fluids,
        // which it does not change.
        let is_fluid = |state: BlockState| !state.is_air() && !state.fluid_state().is_empty();
        let carved_at = mask.column(lx, lz);
        let marked = |y: i32| marks[row_of(y) / 64] >> (row_of(y) % 64) & 1 != 0;
        // The marked noise fluids from `to_y` down to `from_y`, as the walk meets them.
        let mark_fluids = |chunk: &mut ProtoChunk, from_y: i32, to_y: i32| {
            if from_y <= to_y {
                for_each_set_bit_rev(marks, row_of(from_y), row_of(to_y), |row| {
                    let y = min_y + jcast::len(row);
                    if is_fluid(chunk.block(block_x, y, block_z)) {
                        chunk.mark_post_processing(block_x, y, block_z);
                    }
                });
            }
        };
        // `fillColumn`'s walk, top down. It skips from carved block to carved block while no
        // carved top is pending.
        let (mut y, mut carved_top) = (highest, false);
        // The run the walk is in.
        let mut at = 0;
        mark_fluids(chunk, highest + 1, top);
        while y >= min_y {
            if !carved_top && !carved_at(y) {
                let next = mask.carved_range(lx, lz, min_y, y).map(|(_, high)| high);
                mark_fluids(chunk, next.map_or(min_y, |next| next + 1), y);
                let Some(next) = next else {
                    break;
                };
                y = next;
            }
            while runs.get(at).is_some_and(|run| run.bottom > y) {
                at += 1;
            }
            let state = chunk.block(block_x, y, block_z);
            let carved = carved_at(y);
            let Some(run) = runs.get(at).filter(|run| run.is_solid_at(y)) else {
                if !state.is_air() && marked(y) {
                    chunk.mark_post_processing(block_x, y, block_z);
                }
                carved_top &= carved;
                y -= 1;
                continue;
            };
            if carved && !terrain.uncarvable.contains(state) {
                let (program, samplers) = context.program_and_samplers();
                let substance = terrain
                    .aquifer
                    .compute_substance(program, samplers, block_x, y, block_z, 0.0);
                if let Some(substance) = substance {
                    // The first solid block below air (fluids between do not count).
                    let first_solid = y == run.top.min(top)
                        && runs_above(runs, at, top)
                            .find(|above| above.kind != BlockKind::Fluid)
                            .is_none_or(|above| above.kind == BlockKind::Air);
                    carved_top |= first_solid;
                    chunk.set_block(block_x, y, block_z, substance);
                    if !substance.fluid_state().is_empty()
                        && terrain.aquifer.should_schedule_fluid_update()
                    {
                        chunk.mark_post_processing(block_x, y, block_z);
                    }
                    y -= 1;
                    continue;
                }
                if is_fluid(state) {
                    // A fluid of the rules that the aquifer left (see `set_rule_block`).
                    chunk.mark_post_processing(block_x, y, block_z);
                }
            }
            if carved_top {
                if state.block() == terrain.dirt {
                    // `getCeilingBelowIndex` and the top of the highest fluid below the last air.
                    let fluid_height = runs_above(runs, at, top)
                        .take_while(|above| above.kind != BlockKind::Air)
                        .filter(|above| above.kind == BlockKind::Fluid)
                        .last()
                        .map_or(i32::MIN, |above| above.top.min(top) + 1);
                    context.update_y(1, y - ceiling_of(run, min_y) + 1, fluid_height, y);
                    if let Some(state) = context.try_apply(block_x, y, block_z) {
                        set_column_block(chunk, block_x, y, block_z, state);
                    }
                }
                carved_top = false;
            }
            y -= 1;
        }
    }

    /// `getSurfaceDepth(x, z)`: the depth of the surface layer of a column.
    pub fn surface_depth(&self, block_x: i32, block_z: i32) -> i32 {
        let noise_value = f64::from(self.surface_noise.get(
            f64::from(block_x),
            0.0,
            f64::from(block_z),
        ));
        self.surface_depth_of(noise_value, block_x, block_z)
    }

    /// `getSurfaceDepth` from the surface noise value of the column.
    pub(super) fn surface_depth_of(&self, noise_value: f64, block_x: i32, block_z: i32) -> i32 {
        jcast::d2i(
            noise_value * 2.75
                + 3.0
                + self.noise_random.at(block_x, 0, block_z).next_double() * 0.25,
        )
    }

    /// `getSurfaceSecondary(x, z)`.
    pub fn surface_secondary(&self, block_x: i32, block_z: i32) -> f64 {
        f64::from(
            self.surface_secondary_noise
                .get(f64::from(block_x), 0.0, f64::from(block_z)),
        )
    }

    /// `getBand(x, y, z)`: the clay band at a position.
    pub fn band(&self, block_x: i32, y: i32, block_z: i32) -> BlockState {
        let offset = self
            .clay_bands_offset_noise
            .get(f64::from(block_x), 0.0, f64::from(block_z));
        self.band_at(offset, y)
    }

    /// `getBand` with the clay band offset noise of the column.
    pub(super) fn band_at(&self, offset: f32, y: i32) -> BlockState {
        let offset = crate::mth::round_f(offset * 4.0);
        let len = jcast::len(CLAY_BAND_COUNT);
        self.clay_bands[jcast::index(y.wrapping_add(offset).wrapping_add(len) % len)]
    }

    /// `erodedBadlandsExtension`: terracotta pillars above eroded badlands.
    fn eroded_badlands_extension(
        &self,
        chunk: &mut ProtoChunk,
        block_x: i32,
        block_z: i32,
        height: i32,
    ) {
        let (x, z) = (f64::from(block_x), f64::from(block_z));
        let pillar_buffer = java_min(
            (f64::from(self.badlands_surface_noise.get(x, 0.0, z)) * 8.25).abs(),
            f64::from(self.badlands_pillar_noise.get(x * 0.2, 0.0, z * 0.2) * 15.0),
        );
        if pillar_buffer <= 0.0 {
            return;
        }
        let pillar_floor =
            (f64::from(self.badlands_pillar_roof_noise.get(x * 0.75, 0.0, z * 0.75)) * 1.5).abs();
        let extension_top = 64.0
            + java_min(
                pillar_buffer * pillar_buffer * 2.5,
                (pillar_floor * 50.0).ceil() + 24.0,
            );
        let start_y = floor(extension_top);
        if height > start_y {
            return;
        }
        let min_y = chunk.min_y();
        for y in (min_y..=start_y).rev() {
            let old = chunk.block(block_x, y, block_z).block();
            if old == self.default_block.block() {
                break;
            }
            if old == self.water {
                return;
            }
        }
        let mut y = start_y;
        while y >= min_y && chunk.block(block_x, y, block_z).is_air() {
            set_column_block(chunk, block_x, y, block_z, self.default_block);
            y -= 1;
        }
    }

    /// `frozenOceanExtension`: icebergs in frozen oceans.
    #[allow(
        clippy::too_many_arguments,
        reason = "hot per-column path: plain inputs"
    )]
    fn frozen_ocean_extension(
        &self,
        min_surface_level: i32,
        surface_biome: &BiomeData,
        chunk: &mut ProtoChunk,
        mask: Option<&CarvingMask>,
        block_x: i32,
        block_z: i32,
        height: i32,
    ) {
        let (x, z) = (f64::from(block_x), f64::from(block_z));
        let carved = |y: i32| mask.is_some_and(|mask| mask.get(block_x & 15, y, block_z & 15));
        let iceberg = java_min(
            (f64::from(self.iceberg_surface_noise.get(x, 0.0, z)) * 8.25).abs(),
            f64::from(self.iceberg_pillar_noise.get(x * 1.28, 0.0, z * 1.28) * 15.0),
        );
        if iceberg <= 1.8 {
            return;
        }
        let iceberg_roof =
            (f64::from(self.iceberg_pillar_roof_noise.get(x * 1.17, 0.0, z * 1.17)) * 1.5).abs();
        let mut top = java_min(iceberg * iceberg * 1.2, (iceberg_roof * 40.0).ceil() + 14.0);
        let sea_level = self.sea_level;
        if should_melt_frozen_ocean_iceberg_slightly(
            surface_biome,
            block_x,
            sea_level,
            block_z,
            sea_level,
        ) {
            top -= 2.0;
        }
        if top <= 2.0 {
            return;
        }
        let extension_bottom = f64::from(sea_level) - top - 7.0;
        top += f64::from(sea_level);
        let extension_top = top;
        let mut random = self.noise_random.at(block_x, 0, block_z);
        let max_snow_depth = 2 + random.next_int_bounded(4);
        let min_snow_height = sea_level + 18 + random.next_int_bounded(10);
        let mut snow_depth = 0;
        let start_y = height.max(jcast::d2i(top).wrapping_add(1));
        for y in (min_surface_level..=start_y).rev() {
            let place = (chunk.block(block_x, y, block_z).is_air()
                && y < jcast::d2i(extension_top)
                && random.next_double() > 0.01)
                || (chunk.block(block_x, y, block_z).block() == self.water
                    && y > jcast::d2i(extension_bottom)
                    && y < sea_level
                    && random.next_double() > 0.15);
            if place {
                let state = if snow_depth <= max_snow_depth && y > min_snow_height {
                    // Snow in carved blocks counts, although Vanilla's column drops it.
                    snow_depth += 1;
                    self.snow_block
                } else {
                    self.packed_ice
                };
                if !carved(y) {
                    set_column_block(chunk, block_x, y, block_z, state);
                }
            }
        }
    }
}

/// `generateBands(random)`: the 192 terracotta bands of the badlands.
pub fn generate_bands(random: &mut impl RandomSource) -> [BlockState; CLAY_BAND_COUNT] {
    let terracotta = default_state(names::block::TERRACOTTA);
    let mut bands = [terracotta; CLAY_BAND_COUNT];
    let len = jcast::len(CLAY_BAND_COUNT);

    let orange = default_state(names::block::ORANGE_TERRACOTTA);
    let mut i = 0;
    while i < len {
        i += random.next_int_bounded(5) + 1;
        if i < len {
            bands[jcast::index(i)] = orange;
        }
        i += 1;
    }

    make_bands(
        random,
        &mut bands,
        1,
        default_state(names::block::YELLOW_TERRACOTTA),
    );
    make_bands(
        random,
        &mut bands,
        2,
        default_state(names::block::BROWN_TERRACOTTA),
    );
    make_bands(
        random,
        &mut bands,
        1,
        default_state(names::block::RED_TERRACOTTA),
    );

    let white = default_state(names::block::WHITE_TERRACOTTA);
    let light_gray = default_state(names::block::LIGHT_GRAY_TERRACOTTA);
    let white_band_count = random.next_int_between_inclusive(9, 15);
    let mut count = 0;
    let mut start = 0;
    while count < white_band_count && start < len {
        bands[jcast::index(start)] = white;
        if start - 1 > 0 && random.next_boolean() {
            bands[jcast::index(start) - 1] = light_gray;
        }
        if start + 1 < len && random.next_boolean() {
            bands[jcast::index(start) + 1] = light_gray;
        }
        count += 1;
        start += random.next_int_bounded(16) + 4;
    }
    bands
}

/// `makeBands`: `6..=15` bands of `state`, each `base_width..base_width + 2` wide.
fn make_bands(
    random: &mut impl RandomSource,
    bands: &mut [BlockState; CLAY_BAND_COUNT],
    base_width: i32,
    state: BlockState,
) {
    let len = jcast::len(CLAY_BAND_COUNT);
    let band_count = random.next_int_between_inclusive(6, 15);
    for _ in 0..band_count {
        let width = base_width + random.next_int_bounded(3);
        let start = random.next_int_bounded(len);
        let mut p = 0;
        while start + p < len && p < width {
            bands[jcast::index(start + p)] = state;
            p += 1;
        }
    }
}

/// The noise chunk's volume up to the highest block of the chunk (`max_block_y`).
fn narrowed_volume(noise_volume: &DensityVolume, max_block_y: i32) -> DensityVolume {
    DensityVolume::new(
        noise_volume.size_x,
        (max_block_y - noise_volume.min_y + 1).max(1),
        noise_volume.size_z,
        noise_volume.min_x,
        noise_volume.min_y,
        noise_volume.min_z,
    )
}

/// The runs of the column as its blocks are now, top down like [`NoiseColumns::runs`].
fn runs_of_blocks(chunk: &ProtoChunk, x: i32, z: i32, runs: &mut Vec<Run>) {
    let mut column = Vec::new();
    chunk.column_states(x, z, chunk.min_y(), chunk.max_y(), &mut column);
    for (y, &state) in (chunk.min_y()..=chunk.max_y())
        .rev()
        .zip(column.iter().rev())
    {
        let kind = BlockKind::of(state);
        match runs.last_mut() {
            Some(run) if run.kind == kind => run.bottom = y,
            _ => runs.push(Run {
                kind,
                bottom: y,
                top: y,
            }),
        }
    }
}

/// The runs above run `at` of the top down `runs`, from the lowest up, as far as they reach
/// below `top`.
fn runs_above(runs: &[Run], at: usize, top: i32) -> impl Iterator<Item = &Run> {
    let above = runs[..at].iter().rev();
    above.take_while(move |run| run.bottom <= top)
}

/// The look-ahead of `buildSurface`: the bottom of a run of solid blocks, `WAY_BELOW_MIN_Y` if
/// it reaches the lowest block (`getCeilingBelowIndex`: none below that).
fn ceiling_of(run: &Run, min_y: i32) -> i32 {
    if run.bottom == min_y {
        WAY_BELOW_MIN_Y
    } else {
        run.bottom
    }
}

/// Places the rules' `state` on the solid blocks of `run`, top down.
fn set_rule_blocks(
    chunk: &mut ProtoChunk,
    terrain: &ColumnTerrain<'_>,
    x: i32,
    z: i32,
    run: Run,
    state: BlockState,
) {
    if !chunk.replace_solid_run(x, z, run.bottom, run.top, state) {
        for y in (run.bottom..=run.top).rev() {
            set_rule_block(chunk, terrain, x, y, z, state);
        }
    }
}

/// Places the rules' `state` like [`set_column_block`], except a fluid in a carved block that is
/// not uncarvable: `fillColumn` gives that block the aquifer's block instead, so it is placed
/// unmarked and `MaterialSystem::finish_column` replaces it or marks it.
fn set_rule_block(
    chunk: &mut ProtoChunk,
    terrain: &ColumnTerrain<'_>,
    x: i32,
    y: i32,
    z: i32,
    state: BlockState,
) {
    if !state.fluid_state().is_empty()
        && terrain
            .mask
            .is_some_and(|mask| mask.column(x & 15, z & 15)(y))
        && !terrain.uncarvable.contains(state)
    {
        chunk.set_block(x, y, z, state);
    } else {
        set_column_block(chunk, x, y, z, state);
    }
}

/// The `BlockColumn.setBlock` of `buildSurface`: sets blocks inside the chunk's height and
/// marks fluids for post-processing.
fn set_column_block(chunk: &mut ProtoChunk, x: i32, y: i32, z: i32, state: BlockState) {
    if y >= chunk.min_y() && y <= chunk.max_y() {
        chunk.set_block(x, y, z, state);
        if !state.fluid_state().is_empty() {
            chunk.mark_post_processing(x, y, z);
        }
    }
}

/// `Biome.coldEnoughToSnow(pos, seaLevel)`.
pub(super) fn cold_enough_to_snow(
    biome: &BiomeData,
    x: i32,
    y: i32,
    z: i32,
    sea_level: i32,
) -> bool {
    biome.cold_enough_to_snow(x, y, z, sea_level)
}

/// `Biome.shouldMeltFrozenOceanIcebergSlightly(pos, seaLevel)`.
fn should_melt_frozen_ocean_iceberg_slightly(
    biome: &BiomeData,
    x: i32,
    y: i32,
    z: i32,
    sea_level: i32,
) -> bool {
    biome.should_melt_frozen_ocean_iceberg_slightly(x, y, z, sea_level)
}
