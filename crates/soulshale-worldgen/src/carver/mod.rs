//! Carvers (`net.minecraft.world.level.levelgen.carver`): caves and canyons cut into the
//! terrain after the surface is placed.
//!
//! Ports `WorldCarver` (with `carveEllipsoid` and `canReach`), `CaveWorldCarver`,
//! `CanyonWorldCarver`, `WorldCarverTypes`, `CarvingMask` and the carver loop of
//! `NoiseBasedChunkGenerator.generateCarvers` ([`carve_chunk`]).
//!
//! In 26.3 carvers only mark blocks in a [`CarvingMask`]; they never read or write the chunk.
//! The generator then applies the mask (`applyCarvingMask`: uncarvable blocks, the aquifer with
//! density `0.0`, top material under carved grass).

mod canyon;
mod cave;
mod mask;
pub mod providers;

use soulshale_base::jcast;
use soulshale_data::names;
use std::sync::{Arc, Mutex, PoisonError};

use rustc_hash::FxHashMap;
use serde_json::Value;
use soulshale_base::ChunkPos;
use soulshale_base::math::floor;
use soulshale_base::random::{
    LegacyPositionalFactory, LegacyRandom, PositionalRandomFactory, RandomSource,
};
use soulshale_chunk::slots::{CarverRule, FeatureFactors};
use soulshale_data::registry::{HolderSetRef, qualify};
use soulshale_datapack::LoadedPacks;
use soulshale_platform::thread::lock_briefly;

use crate::Error;
use crate::feature::MAX_FEATURE_FACTORS;
use crate::random::WorldgenRandom;

pub use canyon::{CanyonCarver, CanyonShape};
pub use cave::CaveCarver;
pub use mask::CarvingMask;
pub use providers::WorldGenerationContext;

/// `WorldCarver.getRange()`: how many chunks a carver started in one chunk may reach.
const RANGE: i32 = 4;

/// Chunks carved from each side of the target chunk (`generateCarvers`' `range`).
const SOURCE_RANGE: i32 = 8;

/// Blocks at the top of the generation range that carvers leave alone (`protectedBlocksOnTop`
/// for chunks that are not being upgraded).
const PROTECTED_BLOCKS_ON_TOP: i32 = 7;

/// A configured carver (`WorldCarver`), dispatched on its type (`WorldCarverTypes`).
#[derive(Clone, Debug, PartialEq)]
pub enum WorldCarver {
    /// `minecraft:cave`.
    Cave(CaveCarver),
    /// `minecraft:canyon`.
    Canyon(CanyonCarver),
}

impl WorldCarver {
    /// Parses `WorldCarver.DIRECT_CODEC`.
    pub fn from_json(json: &Value) -> Result<Self, Error> {
        let kind = json
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::new("carver without type"))?;
        match kind.strip_prefix("minecraft:").unwrap_or(kind) {
            "cave" => Ok(Self::Cave(CaveCarver::from_json(json)?)),
            "canyon" => Ok(Self::Canyon(CanyonCarver::from_json(json)?)),
            other => Err(Error::new(format!("unknown carver type {other}"))),
        }
    }

    /// `isStartChunk(random)`: `random.nextFloat() <= probability`, with the probability
    /// times `scale` ([`CarverRules`]; 1 is Vanilla's).
    pub fn is_start_chunk<R: RandomSource>(&self, random: &mut R, scale: f32) -> bool {
        let probability = match self {
            Self::Cave(c) => c.probability,
            Self::Canyon(c) => c.probability,
        };
        random.next_float() <= probability * scale
    }

    /// `carve(context, random, chunkPos, sourceChunkPos, output)`: marks the blocks of `chunk`
    /// that the carver started in `source` cuts.
    pub fn carve<R: RandomSource>(
        &self,
        context: &WorldGenerationContext,
        random: &mut R,
        chunk: ChunkPos,
        source: ChunkPos,
        output: &mut CarvingMask,
    ) {
        self.carve_into(context, random, source, &mut Direct { chunk, output });
    }

    /// `carve` with the ellipsoids going to `cuts`.
    fn carve_into<R: RandomSource>(
        &self,
        context: &WorldGenerationContext,
        random: &mut R,
        source: ChunkPos,
        cuts: &mut impl Cuts,
    ) {
        match self {
            Self::Cave(c) => c.carve(context, random, source, cuts),
            Self::Canyon(c) => c.carve(context, random, source, cuts),
        }
    }
}

/// How a carver decides to leave a block of an ellipsoid alone (`shouldSkip`).
#[derive(Clone, Copy, Debug)]
enum Skip<'a> {
    /// `CaveWorldCarver.shouldSkip(xd, yd, zd, floorLevel)`.
    Cave { floor_level: f64 },
    /// The canyon's `shouldSkip`, over its squared width factor per Y above `min_gen_y`.
    Canyon {
        width_factor_per_height: &'a [f32],
        min_gen_y: i32,
    },
}

impl Skip<'_> {
    #[inline]
    fn skip(&self, xd: f64, yd: f64, zd: f64, y: i32) -> bool {
        match *self {
            Self::Cave { floor_level } => yd <= floor_level || xd * xd + yd * yd + zd * zd >= 1.0,
            Self::Canyon {
                width_factor_per_height,
                min_gen_y,
            } => {
                let y_index = y - min_gen_y;
                (xd * xd + zd * zd) * f64::from(width_factor_per_height[jcast::index(y_index - 1)])
                    + yd * yd / 6.0
                    >= 1.0
            }
        }
    }
}

/// Where a carver's ellipsoids go: carved into a chunk's mask at once ([`Direct`]), or
/// recorded for every chunk the carver may reach ([`CarverPlan`]).
trait Cuts {
    /// A room: `carveEllipsoid` without a reach test.
    fn room(&mut self, x: f64, y: f64, z: f64, horizontal: f64, vertical: f64, skip: Skip<'_>);

    /// A tunnel step with `(step, steps, thickness)`: `canReach`, then `carveEllipsoid`.
    /// `false` if the tunnel cannot reach the chunk (it ends there).
    #[allow(clippy::too_many_arguments, reason = "Vanilla's method parameters")]
    fn step(
        &mut self,
        reach: (i32, i32, f32),
        x: f64,
        y: f64,
        z: f64,
        horizontal: f64,
        vertical: f64,
        skip: Skip<'_>,
    ) -> bool;

    /// The number of cuts so far (where a tunnel starts or ends its own steps).
    fn mark(&mut self) -> usize {
        0
    }

    /// The tunnel whose own steps are the cuts `start..own_end` has ended, branches included.
    fn close(&mut self, _start: usize, _own_end: usize) {}
}

/// Carves into the mask of `chunk`.
struct Direct<'a> {
    chunk: ChunkPos,
    output: &'a mut CarvingMask,
}

impl Cuts for Direct<'_> {
    fn room(&mut self, x: f64, y: f64, z: f64, horizontal: f64, vertical: f64, skip: Skip<'_>) {
        carve_ellipsoid(
            self.chunk,
            x,
            y,
            z,
            horizontal,
            vertical,
            self.output,
            |xd, yd, zd, y| skip.skip(xd, yd, zd, y),
        );
    }

    fn step(
        &mut self,
        (step, steps, thickness): (i32, i32, f32),
        x: f64,
        y: f64,
        z: f64,
        horizontal: f64,
        vertical: f64,
        skip: Skip<'_>,
    ) -> bool {
        if !can_reach(self.chunk, x, z, step, steps, thickness) {
            return false;
        }
        self.room(x, y, z, horizontal, vertical, skip);
        true
    }
}

/// One recorded ellipsoid of a [`CarverPlan`].
#[derive(Clone, Copy, Debug)]
struct Cut {
    x: f64,
    y: f64,
    z: f64,
    horizontal: f64,
    vertical: f64,
    /// Its step in the tunnel.
    step: i32,
    /// Index of its [`Bore`].
    bore: u32,
}

/// What the steps of a tunnel have in common; a room is a tunnel of its own.
#[derive(Clone, Copy, Debug)]
struct Bore {
    /// The rest of the reach test before each step: steps, thickness. `None` for a room.
    reach: Option<(i32, f32)>,
    /// Index past the last cut of the tunnel and its branches: where a chunk the tunnel
    /// cannot reach goes on.
    end: u32,
    /// `Some(floor_level)` for caves; otherwise the canyon's width factors (`widths[index]`).
    floor_level: Option<f64>,
    widths: u32,
}

/// The ellipsoids the carvers started in one chunk cut, in order, independent of the chunk
/// they are carved into: the carvers draw the same randoms for every target chunk, which only
/// decides where each tunnel stops (`canReach`) and which blocks it marks.
#[derive(Debug, Default)]
pub struct CarverPlan {
    cuts: Vec<Cut>,
    bores: Vec<Bore>,
    widths: Vec<Vec<f32>>,
    min_gen_y: i32,
    /// The number of cuts when the last tunnel started ([`Cuts::mark`]).
    tunnel_start: usize,
}

impl CarverPlan {
    /// The bore of a tunnel or room that starts with the next cut.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a plan holds far fewer than 2^32 cuts and canyons"
    )]
    fn open(&mut self, reach: Option<(i32, f32)>, skip: Skip<'_>) {
        let mut bore = Bore {
            reach,
            end: self.cuts.len() as u32 + 1,
            floor_level: None,
            widths: 0,
        };
        match skip {
            Skip::Cave { floor_level } => bore.floor_level = Some(floor_level),
            Skip::Canyon {
                width_factor_per_height,
                min_gen_y,
            } => {
                bore.widths = self.widths.len() as u32;
                self.widths.push(width_factor_per_height.to_vec());
                self.min_gen_y = min_gen_y;
            }
        }
        self.bores.push(bore);
    }

    /// Adds a cut of the bore opened last.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a plan holds far fewer than 2^32 tunnels"
    )]
    fn push(&mut self, step: i32, x: f64, y: f64, z: f64, horizontal: f64, vertical: f64) {
        self.cuts.push(Cut {
            x,
            y,
            z,
            horizontal,
            vertical,
            step,
            bore: self.bores.len() as u32 - 1,
        });
    }

    /// Carves the plan into the mask of `chunk`, as the carvers would.
    fn apply(&self, chunk: ChunkPos, output: &mut CarvingMask) {
        let mut index = 0;
        while let Some(cut) = self.cuts.get(index) {
            let bore = &self.bores[cut.bore as usize];
            if let Some((steps, thickness)) = bore.reach
                && !can_reach(chunk, cut.x, cut.z, cut.step, steps, thickness)
            {
                index = bore.end as usize;
                continue;
            }
            let skip = match bore.floor_level {
                Some(floor_level) => Skip::Cave { floor_level },
                None => Skip::Canyon {
                    width_factor_per_height: &self.widths[bore.widths as usize],
                    min_gen_y: self.min_gen_y,
                },
            };
            carve_ellipsoid(
                chunk,
                cut.x,
                cut.y,
                cut.z,
                cut.horizontal,
                cut.vertical,
                output,
                |xd, yd, zd, y| skip.skip(xd, yd, zd, y),
            );
            index += 1;
        }
    }
}

impl Cuts for CarverPlan {
    fn room(&mut self, x: f64, y: f64, z: f64, horizontal: f64, vertical: f64, skip: Skip<'_>) {
        self.open(None, skip);
        self.push(0, x, y, z, horizontal, vertical);
    }

    fn step(
        &mut self,
        (step, steps, thickness): (i32, i32, f32),
        x: f64,
        y: f64,
        z: f64,
        horizontal: f64,
        vertical: f64,
        skip: Skip<'_>,
    ) -> bool {
        if self.cuts.len() == self.tunnel_start {
            self.open(Some((steps, thickness)), skip);
        }
        self.push(step, x, y, z, horizontal, vertical);
        true
    }

    fn mark(&mut self) -> usize {
        self.tunnel_start = self.cuts.len();
        self.tunnel_start
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "a plan holds far fewer than 2^32 cuts"
    )]
    fn close(&mut self, start: usize, own_end: usize) {
        if start < own_end {
            let bore = self.cuts[start].bore as usize;
            self.bores[bore].end = self.cuts.len() as u32;
        }
    }
}

/// The [`CarverPlan`]s of a generator's source chunks, shared by the chunks they reach (each
/// source is carved into the 17 × 17 chunks around it). One cache serves one seed and one
/// generation context.
#[derive(Debug, Default)]
pub struct CarverPlans {
    plans: Mutex<PlanCache>,
    /// How often the carvers start ([`Self::set_rules`]); the plans follow them.
    rules: CarverRules,
}

/// The plans by packed source position, per carver list (the list comes from a biome lookup
/// that may differ between target chunks in rare ties), in two generations: a plan is made or
/// used in the young one, which becomes the old one once it is full, and the old one goes. So
/// the plans several workers use stay, however far apart they carve.
#[derive(Debug, Default)]
pub(crate) struct PlanCache {
    young: FxHashMap<i64, Vec<PlanEntry>>,
    old: FxHashMap<i64, Vec<PlanEntry>>,
    /// The cuts of the young generation.
    cuts: usize,
}

impl PlanCache {
    /// Most cuts of a generation (about 3 MiB).
    const MAX_CUTS: usize = 1 << 16;

    /// The entry of the source `key` with `carvers`.
    fn get(&mut self, key: i64, carvers: &[CarverId]) -> Option<&PlanEntry> {
        if !self.young.contains_key(&key) {
            for (ids, plan) in self.old.remove(&key)? {
                self.put(key, ids, plan);
            }
        }
        let entries = self.young.get(&key)?;
        entries.iter().find(|(ids, _)| **ids == *carvers)
    }

    fn put(&mut self, key: i64, carvers: Box<[CarverId]>, plan: Option<Arc<CarverPlan>>) {
        let cuts = plan.as_ref().map_or(0, |plan| plan.cuts.len());
        if self.cuts + cuts > Self::MAX_CUTS {
            self.old = std::mem::take(&mut self.young);
            self.cuts = 0;
        }
        self.cuts += cuts;
        self.young.entry(key).or_default().push((carvers, plan));
    }
}

impl CarverPlans {
    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, PlanCache> {
        self.plans.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Plans with `rules` from now on (dropping the plans made before).
    pub fn set_rules(&mut self, rules: CarverRules) {
        self.rules = rules;
        self.clear();
    }

    /// Drops every cached plan (and the map's memory): they are recomputed from their source
    /// position when needed again.
    pub fn clear(&self) {
        *self.lock() = PlanCache::default();
    }

    /// The plan of `source` with `carvers`; `None` if it depends on more than the source (a
    /// carver drew a Gaussian, whose cache `WorldgenRandom` keeps across sources).
    #[allow(
        clippy::cast_possible_wrap,
        reason = "Vanilla's (float)/(double)/(byte) casts of small counters and indices, bit for bit"
    )]
    fn get(
        &self,
        registry: &CarverRegistry,
        carvers: &[CarverId],
        seed: i64,
        source: ChunkPos,
        context: &WorldGenerationContext,
    ) -> Option<Arc<CarverPlan>> {
        let key = source.as_long();
        if let Some(mut cache) = lock_briefly(&self.plans)
            && let Some((_, plan)) = cache.get(key, carvers)
        {
            return plan.clone();
        }
        let mut random = CarverRandom::new();
        let mut plan = CarverPlan::default();
        let factors = self.rules.factors(source, carvers);
        for (index, &id) in carvers.iter().enumerate() {
            let carver = registry.get(id);
            random.set_large_feature_seed(seed.wrapping_add(index as i64), source.x, source.z);
            if carver.is_start_chunk(&mut random, self.rules.scale(id, &factors)) {
                carver.carve_into(context, &mut random, source, &mut plan);
            }
        }
        plan.cuts.shrink_to_fit();
        let plan = (!random.drew_gaussian).then(|| Arc::new(plan));
        if let Some(mut cache) = lock_briefly(&self.plans) {
            cache.put(key, carvers.into(), plan.clone());
        }
        plan
    }
}

/// A carver list with the plan it gives at one source.
type PlanEntry = (Box<[CarverId]>, Option<Arc<CarverPlan>>);

/// The greatest scale of a [`CarverRule`].
pub const MAX_CARVER_SCALE: f32 = 64.0;

/// How often the carvers start compared to Vanilla ([`CarverRule`]): per carver whose start
/// probability changes, its scale and the index of the per-chunk factor it is multiplied by
/// in the chunk the carver starts in.
#[derive(Clone, Debug, Default)]
pub struct CarverRules {
    /// Per carver id; `None`: Vanilla's probability.
    scales: Vec<Option<(f32, Option<u32>)>>,
    /// The per-chunk factors, when a scale names one.
    factors: Option<Arc<dyn FeatureFactors>>,
    /// One more than the greatest factor index a scale names.
    factor_count: usize,
}

impl CarverRules {
    /// The rules of `registry`'s carvers: a later rule overrides an earlier one, a factor of
    /// `factors` multiplies a rule's scale in each chunk a carver starts in. An error for an
    /// unknown carver or tag, a scale that is not finite or outside 0 to
    /// [`MAX_CARVER_SCALE`] or a factor index of [`MAX_FEATURE_FACTORS`] or more.
    pub fn new(
        registry: &CarverRegistry,
        packs: &LoadedPacks,
        rules: &[CarverRule],
        factors: Option<Arc<dyn FeatureFactors>>,
    ) -> Result<Self, Error> {
        let mut scales = vec![None; registry.len()];
        for rule in rules {
            let err = |what: &str| Error::new(format!("carver rule for {}: {what}", rule.carver));
            if !(0.0..=MAX_CARVER_SCALE).contains(&rule.scale) {
                return Err(err("the scale must be 0 to 64"));
            }
            if rule.factor.is_some_and(|i| i >= MAX_FEATURE_FACTORS) {
                return Err(err("the factor index must be below 64"));
            }
            let keys = match HolderSetRef::parse(&rule.carver) {
                HolderSetRef::Tag(tag) => packs
                    .tags(names::registry::WORLDGEN_CARVER)
                    .and_then(|t| t.get(&*tag))
                    .ok_or_else(|| err("no such carver tag"))?
                    .clone(),
                HolderSetRef::Id(id) => vec![id.into_owned()],
            };
            for key in keys {
                let id = registry
                    .id(&key)
                    .ok_or_else(|| err(&format!("no carver {key}")))?;
                scales[id.0 as usize] = Some((rule.scale, rule.factor));
            }
        }
        #[allow(clippy::float_cmp, reason = "a scale of exactly 1 is Vanilla's")]
        for scale in &mut scales {
            if scale.is_some_and(|(scale, factor)| scale == 1.0 && factor.is_none()) {
                *scale = None;
            }
        }
        let factor_count = scales
            .iter()
            .filter_map(|s| s.and_then(|(_, factor)| factor))
            .max()
            .map_or(0, |i| i as usize + 1);
        Ok(Self {
            scales,
            factors: factors.filter(|_| factor_count > 0),
            factor_count,
        })
    }

    /// The per-chunk factors of `source` when one of `carvers` names one (1 otherwise).
    fn factors(
        &self,
        source: ChunkPos,
        carvers: &[CarverId],
    ) -> [f32; MAX_FEATURE_FACTORS as usize] {
        let mut out = [1.0; MAX_FEATURE_FACTORS as usize];
        if let Some(factors) = &self.factors
            && carvers.iter().any(|id| {
                self.scales
                    .get(id.0 as usize)
                    .is_some_and(|s| s.is_some_and(|(_, factor)| factor.is_some()))
            })
        {
            factors.factors(source, &mut out[..self.factor_count]);
        }
        out
    }

    /// The scale of `carver`'s start probability in a chunk with the per-chunk `factors`.
    fn scale(&self, carver: CarverId, factors: &[f32]) -> f32 {
        let Some(Some((scale, factor))) = self.scales.get(carver.0 as usize).copied() else {
            return 1.0;
        };
        let factor = factor
            .and_then(|i| factors.get(i as usize))
            .copied()
            .unwrap_or(1.0);
        let scale = scale * factor;
        // A factor that is not a number skips the carver.
        if scale.is_nan() {
            0.0
        } else {
            scale.clamp(0.0, MAX_CARVER_SCALE)
        }
    }
}

/// Handle of a carver in a [`CarverRegistry`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CarverId(pub u32);

/// One entry of a biome's `carvers` (`Holder<WorldCarver>`).
#[derive(Clone, Debug, PartialEq)]
pub enum CarverRef {
    /// The id of a `worldgen/carver` entry.
    Id(String),
    /// A carver written in place.
    Inline(Box<WorldCarver>),
}

impl CarverRef {
    /// The id, `None` for a carver written in place.
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Id(id) => Some(id),
            Self::Inline(_) => None,
        }
    }
}

/// The `minecraft:worldgen/carver` registry and the carvers biomes hold in place.
#[derive(Clone, Debug, Default)]
pub struct CarverRegistry {
    /// `None` for a carver written in place.
    names: Vec<Option<String>>,
    carvers: Vec<WorldCarver>,
}

impl CarverRegistry {
    /// Reads `minecraft:worldgen/carver` of `packs`.
    pub fn load(packs: &LoadedPacks) -> Result<Self, Error> {
        let mut registry = Self::default();
        if let Some(entries) = packs.registry(names::registry::WORLDGEN_CARVER) {
            for entry in entries.entries() {
                let carver = serde_json::from_str::<Value>(entry.json.get())
                    .map_err(Error::from)
                    .and_then(|json| WorldCarver::from_json(&json))
                    .map_err(|e| {
                        e.of_entry(names::registry::WORLDGEN_CARVER, &entry.id)
                            .within(format_args!("carver {}", entry.id))
                    })?;
                registry.insert(entry.id.clone(), carver);
            }
        }
        Ok(registry)
    }

    /// Adds (or replaces) a carver.
    pub fn insert(&mut self, name: String, carver: WorldCarver) -> CarverId {
        if let Some(id) = self.id(&name) {
            self.carvers[id.0 as usize] = carver;
            return id;
        }
        self.push(Some(name), carver)
    }

    #[allow(
        clippy::cast_possible_truncation,
        reason = "data packs hold far fewer than 2^32 carvers"
    )]
    fn push(&mut self, name: Option<String>, carver: WorldCarver) -> CarverId {
        self.names.push(name);
        self.carvers.push(carver);
        CarverId(self.carvers.len() as u32 - 1)
    }

    /// The id of a carver written in place; equal ones share it, and with it their plans.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "data packs hold far fewer than 2^32 carvers"
    )]
    fn inline(&mut self, carver: &WorldCarver) -> CarverId {
        let known = self
            .names
            .iter()
            .zip(&self.carvers)
            .position(|(name, known)| name.is_none() && known == carver);
        match known {
            Some(index) => CarverId(index as u32),
            None => self.push(None, carver.clone()),
        }
    }

    /// The id of a carver by registry name (`minecraft:` may be omitted).
    #[allow(
        clippy::cast_possible_truncation,
        reason = "Vanilla's (float)/(double)/(byte) casts of small counters and indices, bit for bit"
    )]
    pub fn id(&self, name: &str) -> Option<CarverId> {
        let name = qualify(name.strip_prefix('#').unwrap_or(name));
        self.names
            .iter()
            .position(|n| n.as_deref() == Some(&*name))
            .map(|i| CarverId(i as u32))
    }

    /// The ids of a biome's carver list, failing on unknown names; carvers written in place
    /// are added.
    pub fn ids(&mut self, carvers: &[CarverRef]) -> Result<Vec<CarverId>, Error> {
        carvers
            .iter()
            .map(|carver| match carver {
                CarverRef::Id(name) => self
                    .id(name)
                    .ok_or_else(|| Error::new(format!("unknown carver {name}"))),
                CarverRef::Inline(carver) => Ok(self.inline(carver)),
            })
            .collect()
    }

    /// A carver by id.
    pub fn get(&self, id: CarverId) -> &WorldCarver {
        &self.carvers[id.0 as usize]
    }

    /// The registry name of a carver, `None` for one written in place.
    pub fn name(&self, id: CarverId) -> Option<&str> {
        self.names[id.0 as usize].as_deref()
    }

    /// Number of carvers.
    pub fn len(&self) -> usize {
        self.carvers.len()
    }

    /// Whether the registry is empty.
    pub fn is_empty(&self) -> bool {
        self.carvers.is_empty()
    }
}

/// The carver loop of `NoiseBasedChunkGenerator.generateCarvers`: runs the carvers of every
/// chunk within 8 chunks of `chunk` and returns the blocks they cut in `chunk`.
///
/// `biome_carvers(source)` is the carver list of the biome at
/// `(QuartPos.fromBlock(source.minBlockX), 0, QuartPos.fromBlock(source.minBlockZ))` from an
/// uncached biome resolver (`getBiomeGenerationSettingsForCarver`). The mask spans
/// `min_gen_y + 1 ..= min_gen_y + gen_depth - 8` (a chunk that is not being upgraded).
///
/// With `plans`, each source's ellipsoids come from its shared [`CarverPlan`] where it has one,
/// and the carvers start as the plans' [`CarverRules`] say; without, as in Vanilla.
pub fn carve_chunk<'a>(
    registry: &CarverRegistry,
    biome_carvers: &dyn Fn(ChunkPos) -> &'a [CarverId],
    seed: i64,
    chunk: ChunkPos,
    context: &WorldGenerationContext,
    plans: Option<&CarverPlans>,
) -> CarvingMask {
    let Some(plans) = plans else {
        return carve_unplanned(
            registry,
            &CarverRules::default(),
            biome_carvers,
            seed,
            chunk,
            context,
        );
    };
    let around = (-SOURCE_RANGE..=SOURCE_RANGE)
        .flat_map(|dx| (-SOURCE_RANGE..=SOURCE_RANGE).map(move |dz| (dx, dz)))
        .map(|(dx, dz)| ChunkPos::new(chunk.x + dx, chunk.z + dz));
    // Those known already with a single lock: the workers share it.
    let known: Vec<_> = match lock_briefly(&plans.plans) {
        Some(mut cache) => around
            .clone()
            .map(|source| {
                let entry = cache.get(source.as_long(), biome_carvers(source));
                entry.map(|(_, plan)| plan.clone())
            })
            .collect(),
        None => Vec::new(),
    };
    let mut known = known.into_iter();
    let sources = around.map(|source| {
        let plan = known.next().flatten();
        plan.unwrap_or_else(|| plans.get(registry, biome_carvers(source), seed, source, context))
    });
    let Some(sources) = sources.collect::<Option<Vec<_>>>() else {
        // A source whose plan depends on the carvers before it: the whole chunk the way
        // Vanilla carves it.
        let rules = &plans.rules;
        return carve_unplanned(registry, rules, biome_carvers, seed, chunk, context);
    };
    let mut mask = new_mask(context);
    for plan in &sources {
        plan.apply(chunk, &mut mask);
    }
    mask
}

/// An empty mask over the carvable heights of `context`.
fn new_mask(context: &WorldGenerationContext) -> CarvingMask {
    let max_y = context.min_gen_y() + context.gen_depth() - 1 - PROTECTED_BLOCKS_ON_TOP;
    CarvingMask::new(context.min_gen_y() + 1, max_y)
}

/// [`carve_chunk`] source by source, carver by carver, as Vanilla carves, with `rules`.
#[allow(
    clippy::cast_possible_wrap,
    reason = "Vanilla's (float)/(double)/(byte) casts of small counters and indices, bit for bit"
)]
fn carve_unplanned<'a>(
    registry: &CarverRegistry,
    rules: &CarverRules,
    biome_carvers: &dyn Fn(ChunkPos) -> &'a [CarverId],
    seed: i64,
    chunk: ChunkPos,
    context: &WorldGenerationContext,
) -> CarvingMask {
    let mut mask = new_mask(context);
    // Vanilla seeds this from `RandomSupport.generateUniqueSeed()`, but every use reseeds it.
    let mut random = CarverRandom::new();
    for dx in -SOURCE_RANGE..=SOURCE_RANGE {
        for dz in -SOURCE_RANGE..=SOURCE_RANGE {
            let source = ChunkPos::new(chunk.x + dx, chunk.z + dz);
            let carvers = biome_carvers(source);
            let factors = rules.factors(source, carvers);
            for (index, &id) in carvers.iter().enumerate() {
                let carver = registry.get(id);
                random.set_large_feature_seed(seed.wrapping_add(index as i64), source.x, source.z);
                if carver.is_start_chunk(&mut random, rules.scale(id, &factors)) {
                    carver.carve(context, &mut random, chunk, source, &mut mask);
                }
            }
        }
    }
    mask
}

/// `new WorldgenRandom(new LegacyRandomSource(seed))` exactly as the carver loop sees it.
///
/// `WorldgenRandom` extends `LegacyRandomSource` but overrides `setSeed` to reseed only the
/// wrapped source, so its own Gaussian cache (`nextGaussian` of the outer object) is never
/// reset between carvers. Only providers with a normal distribution observe this.
#[derive(Clone, Debug)]
pub struct CarverRandom {
    inner: WorldgenRandom,
    next_next_gaussian: Option<f64>,
    /// Whether `next_gaussian` was called.
    drew_gaussian: bool,
}

impl CarverRandom {
    /// A generator to be seeded with [`Self::set_large_feature_seed`].
    pub fn new() -> Self {
        Self {
            inner: WorldgenRandom::new(0),
            next_next_gaussian: None,
            drew_gaussian: false,
        }
    }

    /// `setLargeFeatureSeed(seed, chunkX, chunkZ)`.
    pub fn set_large_feature_seed(&mut self, seed: i64, chunk_x: i32, chunk_z: i32) {
        self.inner.set_large_feature_seed(seed, chunk_x, chunk_z);
    }
}

impl From<LegacyRandom> for CarverRandom {
    /// A plain `LegacyRandomSource` (what `fork` and positional factories hand out).
    fn from(random: LegacyRandom) -> Self {
        Self {
            inner: WorldgenRandom { random },
            next_next_gaussian: None,
            drew_gaussian: false,
        }
    }
}

/// `LegacyRandomSource.LegacyPositionalRandomFactory` handing out [`CarverRandom`]s.
#[derive(Clone, Copy, Debug)]
pub struct CarverPositional(pub LegacyPositionalFactory);

impl PositionalRandomFactory for CarverPositional {
    type Random = CarverRandom;

    fn at(&self, x: i32, y: i32, z: i32) -> CarverRandom {
        self.0.at(x, y, z).into()
    }

    fn with_hash_of(&self, name: &str) -> CarverRandom {
        self.0.with_hash_of(name).into()
    }

    fn with_seed(&self, seed: i64) -> CarverRandom {
        self.0.with_seed(seed).into()
    }
}

impl Default for CarverRandom {
    fn default() -> Self {
        Self::new()
    }
}

impl RandomSource for CarverRandom {
    type Positional = CarverPositional;

    fn set_seed(&mut self, seed: i64) {
        self.inner.random.set_seed(seed);
    }

    fn fork(&mut self) -> Self {
        Self::from(self.inner.random.fork())
    }

    fn fork_positional(&mut self) -> CarverPositional {
        CarverPositional(self.inner.random.fork_positional())
    }

    fn next_int(&mut self) -> i32 {
        self.inner.random.next_int()
    }

    fn next_int_bounded(&mut self, bound: i32) -> i32 {
        self.inner.random.next_int_bounded(bound)
    }

    fn next_long(&mut self) -> i64 {
        self.inner.random.next_long()
    }

    fn next_boolean(&mut self) -> bool {
        self.inner.random.next_boolean()
    }

    fn next_float(&mut self) -> f32 {
        self.inner.random.next_float()
    }

    fn next_double(&mut self) -> f64 {
        self.inner.random.next_double()
    }

    /// `MarsagliaPolarGaussian.nextGaussian()` over the outer object's own cache.
    fn next_gaussian(&mut self) -> f64 {
        self.drew_gaussian = true;
        if let Some(value) = self.next_next_gaussian.take() {
            return value;
        }
        loop {
            let x = 2.0 * self.next_double() - 1.0;
            let y = 2.0 * self.next_double() - 1.0;
            let radius_squared = x * x + y * y;
            if radius_squared < 1.0 && radius_squared != 0.0 {
                let multiplier =
                    (-2.0 * soulshale_base::jmath::log(radius_squared) / radius_squared).sqrt();
                self.next_next_gaussian = Some(y * multiplier);
                return x * multiplier;
            }
        }
    }

    fn consume_count(&mut self, count: i32) {
        self.inner.random.consume_count(count);
    }
}

/// `chunkPos.getBlockX(offset)`.
#[inline]
fn block_x(chunk: ChunkPos, offset: i32) -> i32 {
    chunk.min_block_x() + offset
}

/// `chunkPos.getBlockZ(offset)`.
#[inline]
fn block_z(chunk: ChunkPos, offset: i32) -> i32 {
    chunk.min_block_z() + offset
}

/// The `probability` field: `Codec.floatRange(0, 1)`.
fn probability(json: &Value) -> Result<f32, Error> {
    let p = jcast::d2f(
        json.get("probability")
            .and_then(Value::as_f64)
            .ok_or_else(|| Error::new("carver: missing probability"))?,
    );
    if (0.0..=1.0).contains(&p) {
        Ok(p)
    } else {
        Err(Error::new(format!("carver: probability out of range: {p}")))
    }
}

/// `WorldCarver.carveEllipsoid(…)`: marks the blocks of `chunk` inside an ellipsoid unless
/// `skip(xd, yd, zd, y)` says otherwise.
#[allow(clippy::too_many_arguments, reason = "Vanilla's method parameters")]
fn carve_ellipsoid(
    chunk: ChunkPos,
    x: f64,
    y: f64,
    z: f64,
    horizontal_radius: f64,
    vertical_radius: f64,
    output: &mut CarvingMask,
    skip: impl Fn(f64, f64, f64, i32) -> bool,
) {
    let center_x = f64::from(block_x(chunk, 8));
    let center_z = f64::from(block_z(chunk, 8));
    let max_delta = 16.0 + horizontal_radius * 2.0;
    if (x - center_x).abs() > max_delta || (z - center_z).abs() > max_delta {
        return;
    }
    let chunk_min_x = chunk.min_block_x();
    let chunk_min_z = chunk.min_block_z();
    let min_x_index = (floor(x - horizontal_radius) - chunk_min_x - 1).max(0);
    let max_x_index = (floor(x + horizontal_radius) - chunk_min_x).min(15);
    let min_y = (floor(y - vertical_radius) - 1).max(output.min_y());
    let max_y = (floor(y + vertical_radius) + 1).min(output.max_y());
    let min_z_index = (floor(z - horizontal_radius) - chunk_min_z - 1).max(0);
    let max_z_index = (floor(z + horizontal_radius) - chunk_min_z).min(15);
    for x_index in min_x_index..=max_x_index {
        let world_x = block_x(chunk, x_index);
        let xd = (f64::from(world_x) + 0.5 - x) / horizontal_radius;
        for z_index in min_z_index..=max_z_index {
            let world_z = block_z(chunk, z_index);
            let zd = (f64::from(world_z) + 0.5 - z) / horizontal_radius;
            #[allow(
                clippy::neg_cmp_op_on_partial_ord,
                reason = "`!(xd * xd + zd * zd >= 1.0)`: NaN carves on, like Java"
            )]
            let inside = !(xd * xd + zd * zd >= 1.0);
            if inside {
                let mut world_y = max_y;
                while world_y > min_y {
                    let yd = (f64::from(world_y) - 0.5 - y) / vertical_radius;
                    if !skip(xd, yd, zd, world_y) {
                        output.carve(x_index, world_y, z_index);
                    }
                    world_y -= 1;
                }
            }
        }
    }
}

/// `WorldCarver.canReach(…)`: whether a tunnel at `x, z` can still reach `chunk` in its
/// remaining steps.
fn can_reach(
    chunk: ChunkPos,
    x: f64,
    z: f64,
    current_step: i32,
    total_steps: i32,
    thickness: f32,
) -> bool {
    let x_mid = f64::from(block_x(chunk, 8));
    let z_mid = f64::from(block_z(chunk, 8));
    let xd = x - x_mid;
    let zd = z - z_mid;
    let remaining = f64::from(total_steps - current_step);
    let rr = f64::from(thickness + 2.0 + 16.0);
    xd * xd + zd * zd - remaining * remaining <= rr * rr
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::packs;

    #[test]
    fn loads_vanilla_carvers() {
        let registry = CarverRegistry::load(packs()).expect("carvers");
        for name in ["cave", "cave_extra_underground", "canyon", "nether_cave"] {
            assert!(registry.id(name).is_some(), "{name}");
        }
        let nether = registry.get(registry.id("minecraft:nether_cave").unwrap());
        let WorldCarver::Cave(cave) = nether else {
            panic!("nether_cave is a cave carver")
        };
        assert_eq!(
            cave.start_vertical_radius_multiplier,
            providers::FloatProvider::Constant(5.0)
        );
        assert!(!cave.weird_thickness_bias);
    }

    #[test]
    fn carver_random_keeps_gaussian_across_reseeds() {
        let mut random = CarverRandom::new();
        random.set_large_feature_seed(1, 2, 3);
        let first = random.next_gaussian();
        random.set_large_feature_seed(1, 2, 3);
        let second = random.next_gaussian();
        assert_ne!(first.to_bits(), second.to_bits());
    }
}
