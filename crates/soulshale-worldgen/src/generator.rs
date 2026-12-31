//! `NoiseBasedChunkGenerator`: the generation stages of one dimension.
//!
//! A [`TerrainGenerator`] is built once per dimension from the data packs and the seed. It holds
//! the compiled density program and everything derived from the seed, is `Send + Sync` and is
//! shared by all generation tasks. The stages are pure functions of the seed and the chunk
//! position (plus, for [`Stage::Terrain`], the biomes of the neighbouring chunks), so any
//! scheduler and any number of threads produce Vanilla's result.
//!
//! The entry points are batch-shaped: [`TerrainGenerator::generate_biomes`] and
//! [`TerrainGenerator::generate_terrain`] take many chunks per call and write into
//! caller-owned chunks, so a scheduler (or a future accelerated backend) can amortise setup over
//! a batch and complete batches asynchronously on its own threads.

use soulshale_base::jcast;
use soulshale_data::names;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

use serde_json::Value;
use soulshale_base::ChunkPos;
use soulshale_base::random::RandomSource;
use soulshale_base::scratch::ScratchPool;
use soulshale_chunk::{BiomeId, DensePool, HeightmapKind, facts};
use soulshale_data::block::{BlockId, BlockState};
use soulshale_datapack::LoadedPacks;

use crate::Error;
use crate::anchor::WorldGenerationContext;
use crate::aquifer::{Aquifer, AquiferFunctions, GlobalFluidPicker, SurfaceLevelCache};
use crate::biome::climate::{ClimateCache, ClimateSampler};
use crate::biome::{BiomeManager, BiomeRegistry, BiomeSource};
use crate::blocks::BlockSet;
use crate::carver::{CarverId, CarverPlans, CarverRegistry, CarvingMask, carve_chunk};
use crate::density::{ContextSampler, CornerCache, DensityCompiler, FnId, Program, SamplerContext};
use crate::feature::{FeatureEnv, FeatureSet};
use crate::material::{ColumnTerrain, MaterialSystem};
use crate::parts::SharedParts;
use crate::proto::ProtoChunk;
use crate::random::WorldgenRandom;
use crate::random_state::RandomState;
use crate::settings::NoiseGeneratorSettings;
use crate::spawn_finder::{SpawnTarget, find_spawn_chunk};
use crate::structure::rings::SearchControl;
use crate::structure::{
    Beardifier, GenerationContext, LevelHeight, NeighbourStarts, ReferencedStarts, StructureId,
    StructureRegistry, StructureStart, StructureState,
};
use crate::template::StructureTemplateManager;
use crate::volume::DensityVolume;

mod column;
mod fill;
#[cfg(test)]
mod fill_tests;
mod flat;
mod memo;
mod neighbours;
pub mod regions;
mod retrogen;
mod scratch;
#[cfg(test)]
mod shared_cache_tests;
pub use column::NoiseColumn;
pub use flat::FlatSettings;
use flat::FlatTerrain;
pub use memo::{TerrainMemo, memo_key};
pub use neighbours::NeighbourBiomes;
use scratch::TerrainScratch;

/// How many cells of the final density [`TerrainGenerator::base_height`] samples first; each
/// further time it samples twice as many.
const SEARCHED_CELLS: i32 = 2;

/// The most corner columns [`TerrainGenerator::base_height`] keeps: those of a few villages.
const HEIGHT_CORNER_COLUMNS: usize = 1024;

/// A generation step of Vanilla's chunk pyramid that this crate implements.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Stage {
    /// `structure_starts`: the structure starts whose start chunk this is.
    StructureStarts,
    /// `structure_references`: the starts of the 17×17 chunks around that reach this chunk.
    StructureReferences,
    /// `biomes`: noise biomes from the climate functions.
    Biomes,
    /// `terrain`: noise fill with aquifers, material rules (surface, bedrock, ore veins) and
    /// carvers.
    Terrain,
    /// `features`.
    Features,
}

impl Stage {
    /// All stages in pyramid order.
    pub const ALL: [Self; 5] = [
        Self::StructureStarts,
        Self::StructureReferences,
        Self::Biomes,
        Self::Terrain,
        Self::Features,
    ];

    /// Chebyshev radius of neighbours that must have reached the previous stage
    /// (`ChunkStep.addRequirement` of the previous status in `GENERATION_PYRAMID`). See
    /// [`Self::requirements`] for all requirements, including the structure starts.
    pub const fn dependency_radius(self) -> u32 {
        match self {
            Self::StructureStarts | Self::Biomes => 0,
            Self::StructureReferences => 8,
            Self::Terrain | Self::Features => 1,
        }
    }

    /// Every requirement of the stage (`ChunkStep.addRequirement(status, radius)` in Vanilla's
    /// `GENERATION_PYRAMID`): the neighbours within the Chebyshev radius must have reached the
    /// stage. Every stage after the starts needs the starts of radius 8: the references read
    /// them, and the terrain (`Beardifier`) and features (structure placement) stages read the
    /// starts the chunk references.
    pub const fn requirements(self) -> &'static [(Stage, u32)] {
        match self {
            Self::StructureStarts => &[],
            Self::StructureReferences | Self::Biomes => &[(Self::StructureStarts, 8)],
            Self::Terrain => &[(Self::StructureStarts, 8), (Self::Biomes, 1)],
            Self::Features => &[(Self::StructureStarts, 8), (Self::Terrain, 1)],
        }
    }

    /// Chebyshev radius of chunks the stage writes blocks into (`blockStateWriteRadius`).
    pub const fn write_radius(self) -> u32 {
        match self {
            Self::Features => 1,
            _ => 0,
        }
    }
}

/// The dimension a generator is built for: its `worldgen/noise_settings` id, its biome source
/// (the `biome_source` object of the dimension's generator) and the height of its levels.
#[derive(Clone, Copy, Debug)]
pub struct DimensionSpec<'a> {
    /// `worldgen/noise_settings` id, e.g. `minecraft:overworld`.
    pub noise_settings: &'a str,
    /// The generator's `biome_source` JSON.
    pub biome_source: &'a Value,
    /// Lowest block Y of the level (dimension type `min_y`).
    pub min_y: i32,
    /// Number of block rows of the level (dimension type `height`).
    pub height: i32,
    /// Whether the dimension has sky light (dimension type `has_skylight`).
    pub has_sky_light: bool,
}

/// What [`TerrainGenerator::generate_terrain_observed`] calls after each terrain step.
type Observer<'a> = &'a mut dyn FnMut(TerrainStep, &ProtoChunk);

/// The three steps of [`Stage::Terrain`], in order.
pub use soulshale_chunk::slots::{FeatureSteps, TerrainStep, TerrainSteps};

/// What [`TerrainGenerator::generate_terrain_steps`] calls after each terrain step, with the
/// chunk to change (through `block` / `set_block` only).
pub type TerrainHook<'a> = &'a mut dyn FnMut(TerrainStep, &mut ProtoChunk);

/// One chunk of a terrain batch: the chunk (at [`Stage::Biomes`]), its neighbours' biomes and
/// the structure starts it references (for the `Beardifier`; [`ReferencedStarts::empty`]
/// without structures).
#[derive(Debug)]
pub struct TerrainJob {
    pub chunk: ProtoChunk,
    pub neighbours: NeighbourBiomes,
    pub structures: ReferencedStarts,
    /// The chunk's blender if old chunks are around ([`crate::blending::Blender::of`]).
    pub blender: Option<Arc<crate::blending::Blender>>,
}

/// Most chunks of a world whose blocks are dense at once (between the terrain stage and full,
/// up to 8 KiB per section that is not only air); further chunks keep paletted blocks. A small
/// memory limit lowers it ([`TerrainGenerator::limit_dense_chunks`]).
pub const DENSE_CHUNKS: usize = 256;

/// Vanilla's `NoiseBasedChunkGenerator` with its `RandomState` for one dimension and seed.
#[derive(Debug)]
pub struct TerrainGenerator {
    seed: i64,
    level_min_y: i32,
    level_height: i32,
    has_sky_light: bool,
    kept_states: soulshale_block::KeptStates,
    settings: NoiseGeneratorSettings,
    random_state: RandomState,
    program: Program,
    final_density: FnId,
    climate: ClimateSampler,
    aquifer: Option<AquiferFunctions>,
    /// The surface levels the aquifers of all chunks share.
    surface_levels: Arc<SurfaceLevelCache>,
    fluid_picker: GlobalFluidPicker,
    material: MaterialSystem,
    biomes: Arc<BiomeRegistry>,
    biome_source: Arc<BiomeSource>,
    biome_manager: BiomeManager,
    carvers: CarverRegistry,
    /// The carvers' ellipsoids per source chunk, shared by the chunks they carve.
    carver_plans: CarverPlans,
    /// The buffers of the terrain jobs, reused from job to job ([`Self::release_scratch`]).
    terrain_scratch: ScratchPool<TerrainScratch>,
    /// The biome zooms of [`Self::upscale_biomes`], reused from chunk to chunk.
    zoom_scratch: ScratchPool<soulshale_chunk::biome_zoom::ChunkBiomeZoom>,
    /// The dense block arrays of the chunks between the terrain stage and full
    /// ([`ProtoChunk::end_terrain`]).
    dense_pool: Arc<DensePool>,
    /// The interpolation corners on chunk borders, kept for the neighbours (#291).
    corners: Arc<CornerCache>,
    /// The corners the searches of [`Self::base_height`] sampled: the pieces of a structure ask
    /// for many heights close to each other.
    height_corners: Arc<CornerCache>,
    /// Every how many terrain jobs one is built again on its own and compared (0: never):
    /// `SOULSHALE_VERIFY_TERRAIN=<n>` ([`Self::verify_terrain`], #367).
    verify_every: u32,
    /// Terrain jobs counted for [`Self::verify_every`].
    verify_count: AtomicU32,
    /// Carvers per biome id.
    biome_carvers: Vec<Vec<CarverId>>,
    /// The carvers of every biome of `biome_source` when all have the same, as in Vanilla's
    /// dimensions: then a chunk's carvers need no biome.
    common_carvers: Option<Vec<CarverId>>,
    /// Climates of the columns the carvers look up their biomes at.
    carver_climates: ClimateCache,
    uncarvable: BlockSet,
    /// The blocks world blending reads.
    blend_blocks: crate::blending::BlendBlocks,
    /// `BiomeTags.GENERATED_IN_BELOW_ZERO_RETROGEN`.
    below_zero_biomes: Vec<BiomeId>,
    /// The blending data of the old chunks around the chunks generated.
    old_chunks: crate::blending::OldChunkCache,
    features: FeatureSet,
    structures: StructureRegistry,
    /// The template cache the features and structures read through.
    templates: Arc<StructureTemplateManager>,
    dirt: BlockId,
    /// The compiled `spawn_target` of the settings.
    spawn_target: Vec<SpawnTarget>,
    /// `getOrigin(randomState)`, computed on first use.
    origin: OnceLock<ChunkPos>,
    /// A plugin's biome source instead of `biome_source` beyond the chunks' own biomes
    /// (structures, carvers, `/locate biome`).
    custom_biomes: OnceLock<Arc<dyn soulshale_chunk::slots::CustomBiomes>>,
    /// Ends its ring searches when the world stops.
    search_control: Arc<SearchControl>,
    /// The features plugins had planned ([`crate::slot::FeaturePlanner`]).
    planned: crate::slot::ParsedFeatures,
    /// The layers of a flat generator (`FlatLevelSource`); `None` for the noise generator.
    flat: Option<FlatTerrain>,
}

/// The carvers of `biomes` if all have the same.
fn the_same(biome_carvers: &[Vec<CarverId>], biomes: &[BiomeId]) -> Option<Vec<CarverId>> {
    let mut lists = biomes.iter().map(|&b| &biome_carvers[usize::from(b)]);
    let first = lists.next()?;
    lists.all(|list| list == first).then(|| first.clone())
}

impl TerrainGenerator {
    /// Builds the generator: parses the dimension's settings, derives the random state from
    /// `seed` and compiles every density function the stages use into one program.
    pub fn new(
        packs: &LoadedPacks,
        dimension: DimensionSpec<'_>,
        seed: i64,
    ) -> Result<Self, Error> {
        let templates = Arc::new(StructureTemplateManager::new(packs));
        Self::with_parts(packs, dimension, seed, &SharedParts::new(templates))
    }

    /// [`Self::new`] with the parts it has in common with the server's other generators, and the
    /// server's one template cache (Vanilla's `StructureTemplateManager`, which also sees the
    /// world's `generated` templates) instead of an own one over the packs.
    pub fn with_parts(
        packs: &LoadedPacks,
        dimension: DimensionSpec<'_>,
        seed: i64,
        parts: &SharedParts,
    ) -> Result<Self, Error> {
        let settings = NoiseGeneratorSettings::load(packs, dimension.noise_settings)?;
        Self::build(packs, dimension, settings, seed, parts, None)
    }

    /// [`Self::with_parts`] for already parsed `settings` (e.g. inline noise settings of a
    /// data pack dimension, [`NoiseGeneratorSettings::from_holder`]); `dimension.noise_settings`
    /// is their id for errors, empty for inline ones.
    pub fn with_settings(
        packs: &LoadedPacks,
        dimension: DimensionSpec<'_>,
        settings: NoiseGeneratorSettings,
        seed: i64,
        parts: &SharedParts,
    ) -> Result<Self, Error> {
        Self::build(packs, dimension, settings, seed, parts, None)
    }

    /// A flat generator (`FlatLevelSource`) of `flat` for a level of that height, with the parts it
    /// has in common with the server's other generators.
    pub fn flat_with_parts(
        packs: &LoadedPacks,
        flat: &FlatSettings,
        min_y: i32,
        height: i32,
        has_sky_light: bool,
        seed: i64,
        parts: &SharedParts,
    ) -> Result<Self, Error> {
        // What `FlatLevelSource` reports instead of noise settings: sea level -63, min Y 0,
        // generation depth 384, origin chunk 0, 0, no mobs at generation. The rest (no noise,
        // no aquifers, no surface) is never sampled.
        let mut json: Value = packs
            .registry(names::registry::WORLDGEN_NOISE_SETTINGS)
            .and_then(|r| r.get(names::worldgen::noise_settings::OVERWORLD))
            .and_then(|e| serde_json::from_str(e.json.get()).ok())
            .ok_or_else(|| Error::new("flat generator: no overworld noise settings"))?;
        if let Some(router) = json.get_mut("noise_router").and_then(Value::as_object_mut) {
            for function in router.values_mut() {
                *function = Value::from(0.0);
            }
        }
        if let Some(object) = json.as_object_mut() {
            object.remove("aquifers");
            object.insert("spawn_target".into(), Value::Array(Vec::new()));
            object.insert("sea_level".into(), Value::from(-63));
            object.insert("disable_mob_generation".into(), Value::Bool(true));
            object.insert(
                "noise".into(),
                serde_json::json!({"min_y": 0, "height": 384}),
            );
            object.insert(
                "material_rule".into(),
                serde_json::json!({"type": names::worldgen::material_rule_type::BLOCK, "result_state": names::block::AIR}),
            );
        }
        let mut parser = crate::density::DensityParser::new(packs);
        let settings = NoiseGeneratorSettings::from_json(&json, &mut parser).map_err(|e| {
            crate::settings::entry_error(names::worldgen::noise_settings::OVERWORLD, e)
        })?;
        let biome_source =
            serde_json::json!({"type": names::worldgen::biome_source::FIXED, "biome": flat.biome});
        let dimension = DimensionSpec {
            noise_settings: names::worldgen::noise_settings::OVERWORLD,
            biome_source: &biome_source,
            min_y,
            height,
            has_sky_light,
        };
        Self::build(packs, dimension, settings, seed, parts, Some(flat))
    }

    fn build(
        packs: &LoadedPacks,
        dimension: DimensionSpec<'_>,
        settings: NoiseGeneratorSettings,
        seed: i64,
        parts: &SharedParts,
        flat: Option<&FlatSettings>,
    ) -> Result<Self, Error> {
        let random_state = RandomState::new(packs, seed, settings.legacy_random_source)?;
        let biomes = parts.biomes(packs)?;
        let biome_source = parts.source(dimension.biome_source, packs, &biomes)?;
        let possible_biomes = biome_source.possible_biomes();
        let mut carvers = CarverRegistry::load(packs)?;
        let biome_carvers = biomes
            .all()
            .iter()
            .map(|b| carvers.ids(&b.carvers).map_err(|e| b.error(e)))
            .collect::<Result<Vec<_>, Error>>()?;

        let mut compiler = DensityCompiler::new(&random_state).replacing(&settings.replaced);
        let router = &settings.router;
        let climate = ClimateSampler {
            temperature: compiler.compile(&router.temperature),
            humidity: compiler.compile(&router.vegetation),
            continentalness: compiler.compile(&router.continents),
            erosion: compiler.compile(&router.erosion),
            depth: compiler.compile(&router.depth),
            weirdness: compiler.compile(&router.ridges),
        };
        let final_density = compiler.compile(&router.final_density);
        let spawn_target = settings
            .spawn_target
            .iter()
            .map(|point| {
                point
                    .parameters
                    .iter()
                    .map(|(function, parameter)| (compiler.compile(function), *parameter))
                    .collect()
            })
            .collect();
        let aquifer = settings
            .aquifers
            .as_ref()
            .map(|config| AquiferFunctions::compile(config, &mut compiler));
        let material = MaterialSystem::new(packs, &settings, &random_state, &biomes, &mut compiler)
            .map_err(|e| crate::settings::entry_error(dimension.noise_settings, e))?;
        let mut program = compiler.finish();
        // The final density is only sampled as whole volumes.
        program.set_masked_cache_root(final_density);
        // The pointwise parts of the functions run as compiled kernels (#291 S7);
        // `SOULSHALE_DENSITY_KERNELS=off` keeps the interpreter for all of them (A/B, debugging).
        if soulshale_platform::env::var_os("SOULSHALE_DENSITY_KERNELS").is_none_or(|v| v != "off") {
            program.bind_kernels(&crate::density_kernels::KERNELS);
        }

        // `adjustGenerationSettings`: layers that do not block motion become `fill_layer`
        // features (the layer list itself changes, as Vanilla's `validate()` does at start).
        let flat_terrain = flat.map(|flat| FlatTerrain {
            layers: flat
                .layers
                .iter()
                .map(|&state| {
                    HeightmapKind::MotionBlocking
                        .matches(facts::block_flags(state.0))
                        .then_some(state)
                })
                .collect(),
        });
        let flat_features = match (flat, &*biome_source) {
            (Some(flat), BiomeSource::Fixed(biome)) => Some(crate::feature::FlatFeatures {
                biome: *biome,
                lakes: flat.lakes,
                decoration: flat.features
                    && (!flat.layers.iter().all(|s| s.is_air())
                        || biomes.get(*biome).name == names::worldgen::biome::THE_VOID),
                fill_layers: flat
                    .layers
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| {
                        !HeightmapKind::MotionBlocking.matches(facts::block_flags(s.0))
                    })
                    .map(|(i, &s)| (jcast::len(i), s))
                    .collect(),
            }),
            _ => None,
        };
        let parsed = parts.features(packs, &biomes, flat_features.as_ref())?;
        let env = FeatureEnv::new(
            Arc::clone(&parsed),
            WorldGenerationContext::for_settings(&settings, dimension.min_y, dimension.height),
            random_state.seed(),
        );
        let features = FeatureSet::new(env, &possible_biomes)?;

        let parsed = parts.structures(packs, &biomes, &parsed)?;
        let mut structures = StructureRegistry::new(parsed, &possible_biomes);
        if let Some(names) = flat.and_then(|f| f.structure_overrides.as_ref()) {
            structures.restrict_possible_sets(
                names,
                packs.tags(names::registry::WORLDGEN_STRUCTURE_SET),
                &possible_biomes,
            );
        }

        let block = |name: &str| {
            BlockId::by_name(name).ok_or_else(|| Error::new(format!("unknown block {name}")))
        };
        Ok(Self {
            seed,
            level_min_y: dimension.min_y,
            level_height: dimension.height,
            has_sky_light: dimension.has_sky_light,
            kept_states: soulshale_block::KeptStates::default(),
            fluid_picker: GlobalFluidPicker::from_settings(&settings),
            settings,
            program,
            final_density,
            climate,
            aquifer,
            surface_levels: Arc::default(),
            material,
            biome_manager: BiomeManager::for_world_seed(seed),
            biome_source,
            carvers,
            carver_plans: CarverPlans::default(),
            terrain_scratch: ScratchPool::default(),
            zoom_scratch: ScratchPool::default(),
            // `SOULSHALE_DENSE_CHUNKS=<n>` changes the cap (0: no chunk stays dense; A/B).
            dense_pool: DensePool::new(
                soulshale_platform::env::var("SOULSHALE_DENSE_CHUNKS")
                    .ok()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(DENSE_CHUNKS),
            ),
            corners: Arc::default(),
            height_corners: Arc::new(CornerCache::everywhere(HEIGHT_CORNER_COLUMNS)),
            verify_every: soulshale_platform::env::var("SOULSHALE_VERIFY_TERRAIN")
                .ok()
                .and_then(|n| n.parse().ok())
                .unwrap_or(0),
            verify_count: AtomicU32::new(0),
            common_carvers: the_same(&biome_carvers, &possible_biomes),
            biome_carvers,
            carver_climates: ClimateCache::new(),
            uncarvable: BlockSet::from_tag(packs, soulshale_data::tags::block::UNCARVABLE.name()),
            blend_blocks: crate::blending::BlendBlocks::new(packs),
            below_zero_biomes: retrogen::below_zero_biomes(packs, &biomes),
            biomes,
            old_chunks: crate::blending::OldChunkCache::default(),
            features,
            structures,
            templates: Arc::clone(parts.templates()),
            dirt: block(names::block::DIRT)?,
            spawn_target,
            origin: OnceLock::new(),
            custom_biomes: OnceLock::new(),
            search_control: Arc::default(),
            planned: crate::slot::ParsedFeatures::default(),
            random_state,
            flat: flat_terrain,
        })
    }

    /// The concentric rings seed of `ChunkGeneratorStructureState`: the level seed, 0 for flat
    /// generators (`createForFlat`).
    pub fn concentric_rings_seed(&self) -> i64 {
        if self.flat.is_some() { 0 } else { self.seed }
    }

    /// Whether this is a flat generator (`FlatLevelSource`).
    pub fn is_flat(&self) -> bool {
        self.flat.is_some()
    }

    /// `getOrigin(randomState)`: the chunk `NoiseSpawnFinder` picks for the settings'
    /// `spawn_target`, or chunk 0, 0 without one.
    pub fn origin(&self) -> ChunkPos {
        if let Some(&origin) = self.origin.get() {
            return origin;
        }
        // Not in the initialisation: others would wait for this thread's search.
        let origin = if self.spawn_target.is_empty() {
            ChunkPos::new(0, 0)
        } else {
            find_spawn_chunk(&self.program, &self.spawn_target)
        };
        *self.origin.get_or_init(|| origin)
    }

    /// The world seed.
    pub fn seed(&self) -> i64 {
        self.seed
    }

    /// The noise settings.
    pub fn settings(&self) -> &NoiseGeneratorSettings {
        &self.settings
    }

    /// The biome registry the generator writes ids of.
    pub fn biomes(&self) -> &BiomeRegistry {
        &self.biomes
    }

    /// The compiled density program (for other backends and debugging).
    pub fn program(&self) -> &Program {
        &self.program
    }

    /// The seed-derived random state.
    pub fn random_state(&self) -> &RandomState {
        &self.random_state
    }

    /// A new, empty chunk with the level's height (`ProtoChunk` at status `empty`).
    pub fn new_chunk(&self, pos: ChunkPos) -> ProtoChunk {
        let plains = names::worldgen::biome::PLAINS;
        let plains = self.biomes.id_of(plains).unwrap_or(0);
        ProtoChunk::new(pos, self.level_min_y, self.level_height, plains)
    }

    /// The structure template cache of this generator.
    pub fn templates(&self) -> &Arc<StructureTemplateManager> {
        &self.templates
    }

    /// The dense blocks of its chunks between the terrain stage and full.
    pub fn dense_pool(&self) -> &Arc<DensePool> {
        &self.dense_pool
    }

    /// Lets at most `limit` chunks be dense at once ([`DENSE_CHUNKS`]; a lower
    /// `SOULSHALE_DENSE_CHUNKS` stays). Before the first chunk generates.
    pub fn limit_dense_chunks(&mut self, limit: usize) {
        if limit < self.dense_pool.limit() {
            self.dense_pool = DensePool::new(limit);
        }
    }

    /// Keeps the caches generators share across chunks (aquifer surface levels and statuses,
    /// carver climates) at `1 / 2^shift` of their size: on a small memory limit they would
    /// otherwise fill up to several MiB while players explore. Before the first chunk
    /// generates.
    pub fn shrink_caches(&mut self, shift: u32) {
        self.surface_levels = Arc::new(SurfaceLevelCache::with_shift(shift));
        self.carver_climates = ClimateCache::with_shift(shift);
    }

    /// Whether the dimension has sky light.
    pub(crate) fn has_sky_light(&self) -> bool {
        self.has_sky_light
    }

    /// The features plugins had planned.
    pub(crate) fn planned_features(&self) -> &crate::slot::ParsedFeatures {
        &self.planned
    }

    /// The parsed features and their global order.
    pub fn features(&self) -> &FeatureSet {
        &self.features
    }

    /// The parsed structures and structure sets.
    pub fn structures(&self) -> &StructureRegistry {
        &self.structures
    }

    /// The biome source.
    pub fn biome_source(&self) -> &BiomeSource {
        &self.biome_source
    }

    /// A plugin's biome source that replaces [`Self::biome_source`] outside the biome step.
    pub fn custom_biomes(&self) -> Option<&dyn soulshale_chunk::slots::CustomBiomes> {
        self.custom_biomes.get().map(|b| &**b)
    }

    /// The custom biome of a cell, `None` without a plugin's biome source.
    pub fn custom_biome(&self, quart_x: i32, quart_y: i32, quart_z: i32) -> Option<BiomeId> {
        let biomes = self.custom_biomes()?;
        let mut out = [BiomeId::default()];
        biomes.biomes(&[[quart_x, quart_y, quart_z]], &mut out);
        Some(out[0])
    }

    /// Makes `biomes` the biome source outside the biome step (once, before the first chunk
    /// and ring search).
    pub fn set_custom_biomes(&self, biomes: Arc<dyn soulshale_chunk::slots::CustomBiomes>) {
        let _ = self.custom_biomes.set(biomes);
    }

    /// The climate functions of the biome source (`Climate.Sampler`).
    pub fn climate(&self) -> &ClimateSampler {
        &self.climate
    }

    /// `getSeaLevel()`.
    pub fn sea_level(&self) -> i32 {
        self.settings.sea_level
    }

    /// `getMinY()`: the noise settings' lowest Y.
    pub fn min_y(&self) -> i32 {
        self.settings.min_y
    }

    /// `getGenDepth()`: the noise settings' height.
    pub fn gen_depth(&self) -> i32 {
        self.settings.height
    }

    /// The `WorldGenerationContext` of the generator for a level height range.
    pub fn generation_context(&self, level: LevelHeight) -> WorldGenerationContext {
        WorldGenerationContext::for_settings(&self.settings, level.min_y, level.height)
    }

    /// Runs `stage` on every chunk of `batch` that needs no neighbours. Panics for the stages
    /// that need neighbours (use [`Self::generate_structure_references`],
    /// [`Self::generate_terrain`] and [`Self::generate_features`]).
    #[allow(
        clippy::panic,
        reason = "documented misuse: the stages with neighbours have functions of their own"
    )]
    pub fn generate(&self, stage: Stage, batch: &mut [ProtoChunk]) {
        match stage {
            Stage::StructureStarts => self.generate_structure_starts(batch),
            Stage::StructureReferences => {
                panic!(
                    "the structure references stage needs neighbour starts: use generate_structure_references"
                )
            }
            Stage::Biomes => self.generate_biomes(batch),
            Stage::Terrain => {
                panic!("the terrain stage needs neighbour biomes: use generate_terrain")
            }
            Stage::Features => {
                panic!("the features stage needs neighbour chunks: use generate_features")
            }
        }
    }

    /// [`Stage::StructureStarts`] for a batch (`ChunkGenerator.createStructures` of fresh
    /// chunks: no chunk has a start yet, so every start is generated).
    pub fn generate_structure_starts(&self, batch: &mut [ProtoChunk]) {
        for chunk in batch {
            self.create_structures(chunk);
        }
    }

    /// `createStructures(registryAccess, state, structureManager, chunk, templates, level)`.
    fn create_structures(&self, chunk: &mut ProtoChunk) {
        let state = StructureState::new(self);
        let pos = chunk.pos();
        let level = LevelHeight {
            min_y: chunk.min_y(),
            height: chunk.height(),
        };
        let seed = state.level_seed();
        for &set_id in state.possible_structure_sets() {
            let set = self.structures.set(set_id);
            if set.structures.iter().any(|(id, _)| chunk.has_start(*id)) {
                continue;
            }
            if !set.placement.is_structure_chunk(&state, pos.x, pos.z) {
                continue;
            }
            if let [(structure, _)] = set.structures.as_slice() {
                self.try_generate_structure(*structure, chunk, level);
                continue;
            }
            let mut options = set.structures.clone();
            let mut random = WorldgenRandom::new(0);
            random.set_large_feature_seed(seed, pos.x, pos.z);
            let mut total: i32 = options.iter().map(|(_, weight)| weight).sum();
            while !options.is_empty() {
                let mut choice = random.random.next_int_bounded(total);
                let mut index = 0;
                for (_, weight) in &options {
                    choice -= weight;
                    if choice < 0 {
                        break;
                    }
                    index += 1;
                }
                let (structure, weight) = options[index];
                if self.try_generate_structure(structure, chunk, level) {
                    break;
                }
                options.remove(index);
                total -= weight;
            }
        }
    }

    /// The structure of `set_id` that `createStructures` starts in the chunk at `pos`, if any:
    /// the set's placement, then its weighted pick, each pick tried with a full generation of
    /// its pieces (`/locate`'s `getStructureGeneratingAt` without stored chunks).
    pub fn structure_start_in(
        &self,
        state: &StructureState<'_>,
        set_id: crate::structure::StructureSetId,
        pos: ChunkPos,
        level: LevelHeight,
    ) -> Option<StructureId> {
        let set = self.structures.set(set_id);
        if !set.placement.is_structure_chunk(state, pos.x, pos.z) {
            return None;
        }
        let valid = |id: StructureId| {
            let structure = self.structures.structure(id);
            let mut ctx = GenerationContext::new(self, pos, level, &structure.settings.biomes);
            structure.generate_pieces(&mut ctx).is_some_and(|pieces| {
                StructureStart::new(id, pos, 0, pieces, |bb| structure.adjust_bounding_box(bb))
                    .is_some()
            })
        };
        if let [(structure, _)] = set.structures.as_slice() {
            return valid(*structure).then_some(*structure);
        }
        let mut options = set.structures.clone();
        let mut random = WorldgenRandom::new(0);
        random.set_large_feature_seed(state.level_seed(), pos.x, pos.z);
        let mut total: i32 = options.iter().map(|(_, weight)| weight).sum();
        while !options.is_empty() {
            let mut choice = random.random.next_int_bounded(total);
            let mut index = 0;
            for (_, weight) in &options {
                choice -= weight;
                if choice < 0 {
                    break;
                }
                index += 1;
            }
            let (structure, weight) = options[index];
            if valid(structure) {
                return Some(structure);
            }
            options.remove(index);
            total -= weight;
        }
        None
    }

    /// `tryGenerateStructure(...)`: whether a valid start was generated and stored.
    fn try_generate_structure(
        &self,
        id: StructureId,
        chunk: &mut ProtoChunk,
        level: LevelHeight,
    ) -> bool {
        let structure = self.structures.structure(id);
        let pos = chunk.pos();
        let references = chunk
            .start_for_structure(id)
            .map_or(0, |start| start.references());
        let mut ctx = GenerationContext::new(self, pos, level, &structure.settings.biomes);
        let Some(pieces) = structure.generate_pieces(&mut ctx) else {
            return false;
        };
        let Some(start) = StructureStart::new(id, pos, references, pieces, |bb| {
            structure.adjust_bounding_box(bb)
        }) else {
            return false;
        };
        chunk.set_start_for_structure(id, Arc::new(start));
        true
    }

    /// [`Stage::StructureReferences`] for one chunk (`createReferences`): records every start
    /// of the 17×17 chunks around it whose box reaches the chunk.
    pub fn generate_structure_references(&self, chunk: &mut ProtoChunk, starts: &NeighbourStarts) {
        let pos = chunk.pos();
        debug_assert_eq!(starts.center(), pos, "starts of another chunk");
        let (min_x, min_z) = (pos.min_block_x(), pos.min_block_z());
        for (source, source_starts) in starts.iter() {
            let key = source.as_long();
            for (structure, start) in source_starts {
                if start
                    .bounding_box()
                    .intersects_xz(min_x, min_z, min_x + 15, min_z + 15)
                {
                    chunk.add_reference(*structure, key);
                }
            }
        }
    }

    /// `getBaseHeight(x, z, heightmap, heightAccessor, randomState)`: the first free Y above the
    /// highest block of the noise column that matches the heightmap, or the level's lowest Y.
    pub fn base_height(&self, x: i32, z: i32, heightmap: HeightmapKind, level: LevelHeight) -> i32 {
        if let Some(flat) = &self.flat {
            return flat.base_height(heightmap, level);
        }
        self.iterate_noise_column(level, x, z, None, Some(heightmap))
            .unwrap_or(level.min_y)
    }

    /// `getFirstFreeHeight(...)`.
    pub fn first_free_height(
        &self,
        x: i32,
        z: i32,
        heightmap: HeightmapKind,
        level: LevelHeight,
    ) -> i32 {
        self.base_height(x, z, heightmap, level)
    }

    /// `getFirstOccupiedHeight(...)`.
    pub fn first_occupied_height(
        &self,
        x: i32,
        z: i32,
        heightmap: HeightmapKind,
        level: LevelHeight,
    ) -> i32 {
        self.base_height(x, z, heightmap, level) - 1
    }

    /// `getBaseColumn(x, z, heightAccessor, randomState)`: the column's blocks as the noise
    /// step fills them (no surface, no carvers).
    pub fn base_column(&self, x: i32, z: i32, level: LevelHeight) -> NoiseColumn {
        if let Some(flat) = &self.flat {
            let states = flat
                .layers
                .iter()
                .take(jcast::index(level.height.max(0)))
                .map(|layer| layer.unwrap_or(BlockState::AIR))
                .collect();
            return NoiseColumn {
                min_y: level.min_y,
                states,
            };
        }
        let mut states = Vec::new();
        let min_y = self.iterate_noise_column_into(level, x, z, &mut states);
        NoiseColumn { min_y, states }
    }

    fn iterate_noise_column_into(
        &self,
        level: LevelHeight,
        x: i32,
        z: i32,
        states: &mut Vec<BlockState>,
    ) -> i32 {
        self.iterate_noise_column(level, x, z, Some(states), None);
        self.settings.min_y.max(level.min_y)
    }

    /// `iterateNoiseColumn(heightAccessor, randomState, x, z, column, tester)`: samples the
    /// final density and the aquifer of one column top-down (a fresh `NoiseChunk` without
    /// structures); fills `column` bottom-up and returns the first Y above the highest state
    /// matching `tester`. With a `tester` it samples from the top only as far as it has to.
    fn iterate_noise_column(
        &self,
        level: LevelHeight,
        x: i32,
        z: i32,
        mut column: Option<&mut Vec<BlockState>>,
        tester: Option<HeightmapKind>,
    ) -> Option<i32> {
        let min_y = self.settings.min_y.max(level.min_y);
        let height = (self.settings.min_y + self.settings.height).min(level.max_y() + 1) - min_y;
        if height <= 0 {
            return None;
        }
        let volume = DensityVolume::new(1, height, 1, x, min_y, z);
        if let Some(column) = column.as_deref_mut() {
            column.clear();
            column.resize(jcast::index(height), BlockState::AIR);
        }
        let mut ctx = SamplerContext::new(true);
        let mut aquifer = Aquifer::for_chunk(
            self.aquifer.as_ref(),
            &self.random_state,
            &volume,
            self.fluid_picker,
            &self.program,
            &mut ctx,
            Some(&self.surface_levels),
        );
        let (program, f) = (&self.program, self.final_density);
        // Only a search leaves blocks out and shares corners; a whole column needs neither.
        let cell = tester.and_then(|_| program.cut_cell(f));
        ctx.share_corners(tester.map(|_| Arc::clone(&self.height_corners)));
        // The blocks from `end` up are done; first those proven to be air, which match no
        // heightmap.
        let mut end = cell.map_or(min_y + height, |(xz, _)| {
            let (cell_x, cell_z) = (x.div_euclid(xz) * xz, z.div_euclid(xz) * xz);
            let cells = DensityVolume::new(xz, height, xz, cell_x, min_y, cell_z);
            let mut bounds = SamplerContext::new(true);
            program.not_positive_from(&mut bounds, f, &cells, aquifer.air_from_y(), false)
        });
        let mut density = Vec::new();
        let mut cells = SEARCHED_CELLS;
        while end > min_y {
            let start = cell.map_or(min_y, |(_, y)| {
                (((end - 1).div_euclid(y) + 1 - cells) * y).max(min_y)
            });
            cells *= 2;
            let slice = DensityVolume::new(1, end - start, 1, x, start, z);
            density.resize(slice.len(), 0.0_f32);
            program.sample_volume(&mut ctx, f, &mut density, &slice);
            for y in (0..slice.size_y).rev() {
                let block_y = slice.block_y(y);
                let value = density[slice.index(0, y, 0)];
                let state = aquifer
                    .compute_substance(program, &mut ctx, x, block_y, z, f64::from(value))
                    .unwrap_or(self.material.default_block());
                if let Some(column) = column.as_deref_mut() {
                    column[jcast::index(block_y - min_y)] = state;
                }
                if let Some(kind) = tester
                    && kind.matches(facts::block_flags(state.0))
                {
                    return Some(block_y + 1);
                }
            }
            end = start;
        }
        None
    }

    /// The biome of the block `(x, y, z)` of chunk `pos`: 26.4's per-block biomes
    /// (`CachedChunkBiomeResolver.getBiome`), the zoomed noise biome over the chunk and its
    /// eight neighbours (`neighbours`).
    pub fn block_biome(
        &self,
        neighbours: &NeighbourBiomes,
        pos: ChunkPos,
        (x, y, z): (i32, i32, i32),
    ) -> soulshale_chunk::BiomeId {
        neighbours.zoomed_biome(self.biome_manager, pos, None, (x, y, z))
    }

    /// Vanilla 26.4's `biomes` step (`ChunkStatusTasks.upscaleBiomes`), run at the start of
    /// the terrain step, which has the neighbours' noise biomes: the biomes per block of the
    /// chunk's sections, zoomed from the noise biomes of the chunk and the quarts around it.
    pub fn upscale_biomes(&self, chunk: &mut ProtoChunk, neighbours: &NeighbourBiomes) {
        let pos = chunk.pos();
        let mut zoom = self
            .zoom_scratch
            .take_or(soulshale_chunk::biome_zoom::ChunkBiomeZoom::default);
        neighbours.zoom(self.biome_manager.biome_zoom_seed(), pos, &mut zoom);
        chunk.fill_block_biomes(&zoom);
        self.zoom_scratch.give(zoom);
    }

    /// [`Stage::Biomes`] for a batch (`ChunkGenerator.createBiomes`).
    pub fn generate_biomes(&self, batch: &mut [ProtoChunk]) {
        for chunk in batch {
            self.generate_biomes_blended(chunk, None);
        }
    }

    /// [`Stage::Biomes`] for one chunk with its blender (`Blender.of(region)`), which takes
    /// the biomes of old chunks around (`decorateBiomeResolver`).
    pub fn generate_biomes_blended(
        &self,
        chunk: &mut ProtoChunk,
        blender: Option<&crate::blending::Blender>,
    ) {
        // Only the noise generator decorates the resolver.
        let blender = blender.filter(|_| self.flat.is_none());
        self.biome_source
            .create_biomes(chunk, &self.program, &self.climate, blender);
    }

    /// `Blender.of(region)` for the chunk at the center of `area`; `None` without old chunks
    /// around (and for flat worlds, whose generator does not blend).
    pub fn blender(
        &self,
        area: &crate::blending::Area<'_, '_>,
    ) -> Option<Arc<crate::blending::Blender>> {
        crate::blending::Blender::of(area, &self.old_chunks, &self.blend_blocks).map(Arc::new)
    }

    /// `Blender.generateBorderTicks(region, chunk)` at the end of the features step.
    pub fn generate_border_ticks(
        &self,
        area: &crate::blending::Area<'_, '_>,
        chunk: &mut ProtoChunk,
    ) {
        crate::blending::generate_border_ticks(area, chunk, &self.blend_blocks);
    }

    /// [`Stage::Terrain`] for a batch (`NoiseBasedChunkGenerator.buildTerrain`). One sampler
    /// context is reused across the batch; it is reset per chunk, as Vanilla creates a fresh
    /// `NoiseChunk` per chunk.
    pub fn generate_terrain(&self, batch: &mut [TerrainJob]) {
        self.generate_terrain_in(&self.dense_pool, batch);
    }

    /// [`Self::generate_terrain`] with the dense blocks in `pool` instead of the generator's own.
    pub fn generate_terrain_in(&self, pool: &Arc<DensePool>, batch: &mut [TerrainJob]) {
        if let Some(flat) = &self.flat {
            for job in batch {
                self.upscale_biomes(&mut job.chunk, &job.neighbours);
                flat.build(&mut job.chunk);
            }
            return;
        }
        let mut scratch = self.terrain_scratch.take_or(TerrainScratch::default);
        scratch.ctx.share_corners(self.corners_for(batch));
        for job in batch {
            let check = (self.verify_every > 0
                && self
                    .verify_count
                    .fetch_add(1, Ordering::Relaxed)
                    .is_multiple_of(self.verify_every))
            .then(|| job.chunk.clone());
            scratch.ctx.reset();
            self.bind_beardifier(&mut scratch.ctx, job.chunk.pos(), &job.structures);
            scratch.bind_blender(job.blender.clone());
            let parts = (None, None);
            self.build_terrain(&mut job.chunk, &job.neighbours, &mut scratch, parts, pool);
            if let Some(alone) = check {
                self.verify_terrain(job, alone);
            }
        }
        scratch.ctx.share_corners(None);
        scratch.ctx.set_beardifier(None);
        scratch.bind_blender(None);
        self.terrain_scratch.give(scratch);
    }

    /// [`Self::generate_terrain`] with only the parts of `steps`, calling `hook` with the chunk
    /// after each part (also after one that does not run): for plugin generators that run
    /// their own steps between the built-in ones.
    pub fn generate_terrain_steps(
        &self,
        batch: &mut [TerrainJob],
        steps: TerrainSteps,
        hook: TerrainHook<'_>,
    ) {
        self.generate_terrain_steps_in(&self.dense_pool, batch, steps, hook);
    }

    /// [`Self::generate_terrain_steps`] with the dense blocks in `pool`, as
    /// [`Self::generate_terrain_in`].
    pub fn generate_terrain_steps_in(
        &self,
        pool: &Arc<DensePool>,
        batch: &mut [TerrainJob],
        steps: TerrainSteps,
        hook: TerrainHook<'_>,
    ) {
        if let Some(flat) = &self.flat {
            for job in batch {
                self.upscale_biomes(&mut job.chunk, &job.neighbours);
                if steps.any() {
                    flat.place_layers(&mut job.chunk);
                }
                for step in [
                    TerrainStep::Noise,
                    TerrainStep::Surface,
                    TerrainStep::Carvers,
                ] {
                    hook(step, &mut job.chunk);
                }
                job.chunk.finish_terrain();
            }
            return;
        }
        let mut scratch = self.terrain_scratch.take_or(TerrainScratch::default);
        scratch.ctx.share_corners(self.corners_for(batch));
        for job in batch {
            scratch.ctx.reset();
            self.bind_beardifier(&mut scratch.ctx, job.chunk.pos(), &job.structures);
            scratch.bind_blender(job.blender.clone());
            self.build_terrain(
                &mut job.chunk,
                &job.neighbours,
                &mut scratch,
                (None, Some((steps, &mut *hook))),
                pool,
            );
        }
        scratch.ctx.share_corners(None);
        scratch.ctx.set_beardifier(None);
        scratch.bind_blender(None);
        self.terrain_scratch.give(scratch);
    }

    /// The terrain self-check: builds the terrain of `job` again from `alone` (its chunk before
    /// the terrain stage) with fresh buffers, without the shared corners and block by block where
    /// the noise is filled by cells, and logs an error
    /// if a block differs, so wrong terrain from shared state shows up in the log (#367).
    fn verify_terrain(&self, job: &TerrainJob, mut alone: ProtoChunk) {
        let mut scratch = TerrainScratch {
            by_blocks: true,
            ..TerrainScratch::default()
        };
        self.bind_beardifier(&mut scratch.ctx, alone.pos(), &job.structures);
        scratch.bind_blender(job.blender.clone());
        let (parts, pool) = ((None, None), &self.dense_pool);
        self.build_terrain(&mut alone, &job.neighbours, &mut scratch, parts, pool);
        let pos = alone.pos();
        let (x0, z0) = (pos.x << 4, pos.z << 4);
        let mut differ = 0_u32;
        let mut first = None;
        for y in alone.min_y()..=alone.max_y() {
            for z in z0..z0 + 16 {
                for x in x0..x0 + 16 {
                    if job.chunk.block(x, y, z) != alone.block(x, y, z) {
                        differ += 1;
                        first.get_or_insert((x, y, z));
                    }
                }
            }
        }
        if let Some(at) = first {
            log::error!(
                "Terrain self-check: chunk {}, {} differs in {differ} blocks (first at {at:?}) \
                 from the same chunk built on its own; please report this with the log",
                pos.x,
                pos.z
            );
        }
    }

    /// Drops the reused job buffers (they are made again by the next job): for idle times.
    pub fn release_scratch(&self) {
        self.terrain_scratch.release();
        self.zoom_scratch.release();
        self.dense_pool.release_memory();
        self.corners.clear();
        self.height_corners.clear();
        self.material.release_scratch();
        self.carver_plans.clear();
    }

    /// `Beardifier.forStructuresInChunk(structureManager, chunkPos)` bound to the context.
    fn bind_beardifier(&self, ctx: &mut SamplerContext, pos: ChunkPos, starts: &ReferencedStarts) {
        let beardifier = Beardifier::for_structures_in_chunk(&self.structures, starts, pos);
        ctx.set_beardifier(beardifier.map(|b| Arc::new(b) as Arc<dyn ContextSampler>));
    }

    /// [`Stage::Terrain`] for one chunk, calling `observe` with the chunk after each step (for
    /// parity tests and debugging).
    pub fn generate_terrain_observed(
        &self,
        job: &mut TerrainJob,
        mut observe: impl FnMut(TerrainStep, &ProtoChunk),
    ) {
        let mut scratch = TerrainScratch::default();
        self.bind_beardifier(&mut scratch.ctx, job.chunk.pos(), &job.structures);
        scratch.bind_blender(job.blender.clone());
        self.build_terrain(
            &mut job.chunk,
            &job.neighbours,
            &mut scratch,
            (Some(&mut observe), None),
            &self.dense_pool,
        );
    }

    /// `buildTerrain` for one chunk with a fresh caching context (`scratch.ctx`, reset);
    /// `observe` sees the chunk after each step. The blocks are built in the chunk's dense
    /// buffer, then in `pool`. With `hook`, only its steps run and it may change the chunk after
    /// each step.
    fn build_terrain(
        &self,
        chunk: &mut ProtoChunk,
        neighbours: &NeighbourBiomes,
        scratch: &mut TerrainScratch,
        (mut observe, mut hook): (
            Option<Observer<'_>>,
            Option<(TerrainSteps, TerrainHook<'_>)>,
        ),
        pool: &Arc<DensePool>,
    ) {
        let steps = hook.as_ref().map_or(TerrainSteps::ALL, |(steps, _)| *steps);
        // `upscale_biomes`, keeping the chunk's zoom for its biomes per block.
        neighbours.zoom(
            self.biome_manager.biome_zoom_seed(),
            chunk.pos(),
            &mut scratch.zoom,
        );
        chunk.fill_block_biomes(&scratch.zoom);
        let TerrainScratch {
            ctx,
            bounds,
            dense,
            columns,
            by_blocks,
            density,
            states,
            blender,
            ..
        } = scratch;
        // Whether something may look at or change the chunk between the steps.
        let watched = observe.is_some() || hook.is_some();
        let mut observe = |step: TerrainStep, chunk: &mut ProtoChunk, dense: &mut Vec<u16>| {
            if let Some(observe) = observe.as_mut() {
                chunk.end_dense(dense);
                observe(step, chunk);
                chunk.begin_dense(dense);
            }
        };
        // `NoiseSettings.clampToHeightAccessor`.
        let min_y = self.settings.min_y.max(chunk.min_y());
        let height = (self.settings.min_y + self.settings.height).min(chunk.terrain_top()) - min_y;
        if height <= 0 {
            return;
        }
        let pos = chunk.pos();
        let volume = DensityVolume::new(16, height, 16, pos.x << 4, min_y, pos.z << 4);

        // `new NoiseChunk(...)`: the aquifer samples the surface level while it is built. A
        // blended chunk's levels are its own.
        let shared_levels = (!ctx.has_blender()).then_some(&self.surface_levels);
        let mut aquifer = Aquifer::for_chunk(
            self.aquifer.as_ref(),
            &self.random_state,
            &volume,
            self.fluid_picker,
            &self.program,
            ctx,
            shared_levels,
        );
        chunk.begin_dense(dense);
        // The noise's columns as the surface step reads them, before the rules and carving change
        // the blocks (Vanilla's `NoiseChunk` columns).
        let noted = steps.noise
            && self.fill_from_noise(
                chunk,
                &volume,
                &mut aquifer,
                ctx,
                bounds,
                (!*by_blocks).then_some(&mut *columns),
                (density, states),
            );
        if noted && watched {
            columns.record_marks(chunk);
        }
        observe(TerrainStep::Noise, chunk, dense);
        if let Some((_, hook)) = hook.as_mut() {
            hook(TerrainStep::Noise, chunk);
        }

        let noise_marks = chunk.take_post_processing();
        if !noted || watched {
            columns.read(chunk, &noise_marks);
        }
        if steps.surface {
            let filter = blender
                .as_deref()
                .and_then(crate::blending::Blender::carving_filter);
            let mask = steps
                .carvers
                .then(|| self.carving_mask(chunk, filter))
                .flatten();
            let possible = neighbours.possible_biomes();
            let mut terrain = ColumnTerrain {
                mask: mask.as_ref(),
                aquifer: &mut aquifer,
                uncarvable: &self.uncarvable,
                dirt: self.dirt,
                columns,
            };
            self.material.build_surface(
                &self.program,
                ctx,
                chunk,
                &self.biomes,
                &volume,
                &possible,
                &mut terrain,
            );
        } else {
            for (x, y, z) in noise_marks {
                chunk.mark_post_processing(x, y, z);
            }
        }
        observe(TerrainStep::Surface, chunk, dense);
        if let Some((_, hook)) = hook.as_mut() {
            hook(TerrainStep::Surface, chunk);
        }
        if let Some((_, hook)) = hook.as_mut() {
            hook(TerrainStep::Carvers, chunk);
        }
        // Vanilla takes the heightmaps once the whole terrain is built, carvers included.
        chunk.finish_terrain();
        observe(TerrainStep::Carvers, chunk, dense);
        // The blocks stay dense until the chunk is full, if the pool has room.
        chunk.end_terrain(dense, pool);
    }

    /// `generateCarvingMask`: the carving mask of the carvers of the 17 × 17 chunks around
    /// `chunk`, `None` if it is empty. Each source chunk's carvers come from the biome of an
    /// uncached resolver at its corner, queried in Vanilla's loop order, unless all biomes have
    /// the same.
    fn carving_mask(
        &self,
        chunk: &ProtoChunk,
        filter: Option<&crate::blending::CarvingFilter>,
    ) -> Option<CarvingMask> {
        const RANGE: i32 = 8;
        let pos = chunk.pos();
        let context =
            WorldGenerationContext::for_settings(&self.settings, chunk.min_y(), chunk.height());
        let side = (2 * RANGE + 1) as usize;
        let custom = self.custom_biomes();
        let common = self.common_carvers.as_deref().filter(|_| custom.is_none());
        if common.is_some_and(<[_]>::is_empty) {
            return None;
        }
        let mut source_carvers: Vec<&[CarverId]> = Vec::new();
        if let Some(custom) = custom {
            let quarts: Vec<[i32; 3]> = (-RANGE..=RANGE)
                .flat_map(|dx| {
                    (-RANGE..=RANGE).map(move |dz| [(pos.x + dx) << 2, 0, (pos.z + dz) << 2])
                })
                .collect();
            let mut biomes = vec![BiomeId::default(); quarts.len()];
            custom.biomes(&quarts, &mut biomes);
            source_carvers.extend(biomes.into_iter().map(|b| {
                self.biome_carvers
                    .get(usize::from(b))
                    .map_or(&[][..], |c| &c[..])
            }));
        } else if common.is_none() {
            source_carvers.reserve(side * side);
            let mut resolver = self
                .biome_source
                .create_uncached_resolver(&self.program, &self.climate);
            for dx in -RANGE..=RANGE {
                for dz in -RANGE..=RANGE {
                    let biome = resolver.noise_biome_at_zero(
                        (pos.x + dx) << 2,
                        (pos.z + dz) << 2,
                        &self.carver_climates,
                    );
                    source_carvers.push(&self.biome_carvers[usize::from(biome)]);
                }
            }
        }
        let lookup = |source: ChunkPos| {
            if let Some(common) = common {
                return common;
            }
            let dx = jcast::index(source.x - pos.x + RANGE);
            let dz = jcast::index(source.z - pos.z + RANGE);
            source_carvers[dx * side + dz]
        };
        let mut mask = carve_chunk(
            &self.carvers,
            &lookup,
            self.seed,
            pos,
            &context,
            Some(&self.carver_plans),
        );
        // `mask.applyFilter(blender.getCarvingFilter())`.
        if let Some(filter) = filter {
            mask.retain(|x, y, z| filter.test(x, y, z));
        }
        (!mask.is_empty()).then_some(mask)
    }
}
