//! What the carvers of the chunks around a chunk cut, shared by the chunks they reach.
//!
//! Each chunk is carved by the carvers started in the 17 × 17 chunks around it, so each source
//! chunk is asked by 289 chunks. The rooms, tunnels and canyons a source starts are drawn once
//! ([`Source`]). Every one of them has a random of its own, so it is walked ([`Walk`]) only for a
//! chunk it may reach, and only the chunks its ellipsoids then touch look at it again.

use std::hash::Hash;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use rustc_hash::FxHashMap;
use soulshale_base::ChunkPos;
use soulshale_base::math::floor;
use soulshale_platform::thread::lock_briefly;

use super::{
    CarverId, CarverRandom, CarverRegistry, CarverRules, CarvingMask, Cuts, SOURCE_RANGE, Skip,
    Start, WorldGenerationContext, can_reach, carve_ellipsoid, new_mask,
};

/// One ellipsoid of a [`Walk`].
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
    /// `Some(floor_level)` for caves, `None` for a canyon ([`Walk::widths`]).
    floor_level: Option<f64>,
}

/// The ellipsoids of a room, a tunnel with its branches or a canyon, in order, independent of
/// the chunk they are carved into: that only decides where a tunnel stops (`canReach`) and which
/// blocks it marks.
#[derive(Debug, Default)]
struct Walk {
    cuts: Vec<Cut>,
    bores: Vec<Bore>,
    /// The width factors of a canyon and the lowest Y they are for.
    widths: Vec<f32>,
    min_gen_y: i32,
    /// The number of cuts when the last tunnel started ([`Cuts::mark`]).
    tunnel_start: usize,
}

impl Walk {
    /// The bore of a tunnel or room that starts with the next cut.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a walk has far fewer than 2^32 cuts"
    )]
    fn open(&mut self, reach: Option<(i32, f32)>, skip: Skip<'_>) {
        let floor_level = match skip {
            Skip::Cave { floor_level } => Some(floor_level),
            Skip::Canyon {
                width_factor_per_height,
                min_gen_y,
            } => {
                self.widths = width_factor_per_height.to_vec();
                self.min_gen_y = min_gen_y;
                None
            }
        };
        self.bores.push(Bore {
            reach,
            end: self.cuts.len() as u32 + 1,
            floor_level,
        });
    }

    /// Adds a cut of the bore opened last.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a walk has far fewer than 2^32 tunnels"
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

    /// Carves the walk into the mask of `chunk`, as the carver would.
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
                    width_factor_per_height: &self.widths,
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
                skip,
            );
            index += 1;
        }
    }

    /// The chunks its ellipsoids touch.
    fn area(&self, source: ChunkPos) -> Area {
        let areas =
            (self.cuts.iter()).map(|cut| Area::around(source, cut.x, cut.z, cut.horizontal));
        areas.fold(Area::NONE, Area::with)
    }

    fn heap_bytes(&self) -> usize {
        self.cuts.capacity() * size_of::<Cut>()
            + self.bores.capacity() * size_of::<Bore>()
            + self.widths.capacity() * size_of::<f32>()
    }
}

impl Cuts for Walk {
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
        reason = "a walk has far fewer than 2^32 cuts"
    )]
    fn close(&mut self, start: usize, own_end: usize) {
        if start < own_end {
            let bore = self.cuts[start].bore as usize;
            self.bores[bore].end = self.cuts.len() as u32;
        }
    }
}

/// A rectangle of chunks counted from a source chunk: the lowest and highest X, then Z.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Area([i8; 4]);

impl Area {
    const NONE: Self = Self([i8::MAX, i8::MIN, i8::MAX, i8::MIN]);
    const ALL: Self = Self([i8::MIN, i8::MAX, i8::MIN, i8::MAX]);

    /// The chunks an ellipsoid with this middle and horizontal radius may mark blocks in
    /// ([`carve_ellipsoid`]).
    fn around(source: ChunkPos, x: f64, z: f64, radius: f64) -> Self {
        let radius = radius.abs();
        if !(x.is_finite() && z.is_finite() && radius.is_finite()) {
            return Self::ALL;
        }
        #[allow(
            clippy::cast_possible_truncation,
            reason = "clamped to the range of i8"
        )]
        let chunk = |block: i32, source: i32| {
            (block >> 4)
                .saturating_sub(source)
                .clamp(i8::MIN.into(), i8::MAX.into()) as i8
        };
        let lowest = |d: f64, source| chunk(floor(d - radius).saturating_sub(1), source);
        let highest = |d: f64, source| chunk(floor(d + radius), source);
        Self([
            lowest(x, source.x),
            highest(x, source.x),
            lowest(z, source.z),
            highest(z, source.z),
        ])
    }

    /// The smallest area with both.
    fn with(self, other: Self) -> Self {
        let (Self([a0, a1, a2, a3]), Self([b0, b1, b2, b3])) = (self, other);
        Self([a0.min(b0), a1.max(b1), a2.min(b2), a3.max(b3)])
    }

    /// Whether the chunk `dx`, `dz` from the source is in it.
    #[inline]
    fn contains(self, dx: i32, dz: i32) -> bool {
        let [min_x, max_x, min_z, max_z] = self.0.map(i32::from);
        (min_x..=max_x).contains(&dx) && (min_z..=max_z).contains(&dz)
    }
}

/// A room, tunnel or canyon a source chunk starts.
#[derive(Debug)]
struct Piece {
    start: Start,
    carver: CarverId,
    /// The chunks it may cut ([`Area`]): all its steps could reach until it was walked once,
    /// then those its ellipsoids touch.
    area: AtomicU32,
}

impl Piece {
    fn area(&self) -> Area {
        Area((self.area.load(Ordering::Relaxed).to_ne_bytes()).map(u8::cast_signed))
    }

    fn set_area(&self, area: Area) {
        let bytes = area.0.map(i8::cast_unsigned);
        self.area
            .store(u32::from_ne_bytes(bytes), Ordering::Relaxed);
    }
}

/// What the carvers of one source chunk start.
#[derive(Clone, Debug)]
struct Source {
    /// The carvers of its biome: they come from a lookup that may differ between target chunks
    /// in rare ties.
    carvers: Arc<[CarverId]>,
    /// `None` if it depends on more than the source: a carver drew a Gaussian, whose cache
    /// `WorldgenRandom` keeps across sources.
    pieces: Option<Arc<[Piece]>>,
}

/// Chunks along a side of a [`Tile`].
const SIDE: i32 = 4;

/// The sources of 4 × 4 chunks (X outer, Z inner), `None` where none was asked for yet.
#[derive(Clone, Debug, Default)]
struct Tile([Option<Source>; (SIDE * SIDE) as usize]);

impl Tile {
    /// The place of a source in its tile.
    #[allow(clippy::cast_sign_loss, reason = "both remainders are below SIDE")]
    fn slot(source: ChunkPos) -> usize {
        (source.x.rem_euclid(SIDE) * SIDE + source.z.rem_euclid(SIDE)) as usize
    }

    fn heap_bytes(&self) -> usize {
        let pieces = |source: &Source| source.pieces.as_ref().map_or(0, |pieces| pieces.len());
        let pieces: usize = self.0.iter().flatten().map(pieces).sum();
        size_of::<Self>() + pieces * size_of::<Piece>()
    }
}

/// A cache in two generations: a value is stored or used in the young one, which becomes the old
/// one once it is full, and the old one goes. So what several workers use stays, however far
/// apart they carve.
#[derive(Debug)]
struct Generations<K, V> {
    young: FxHashMap<K, V>,
    old: FxHashMap<K, V>,
    /// The bytes of the young generation and the most it may have.
    bytes: usize,
    most: usize,
}

impl<K: Copy + Eq + Hash, V: Clone> Generations<K, V> {
    fn new(most: usize) -> Self {
        Self {
            young: FxHashMap::default(),
            old: FxHashMap::default(),
            bytes: 0,
            most,
        }
    }

    fn get(&mut self, key: K, bytes: impl Fn(&V) -> usize) -> Option<V> {
        if let Some(value) = self.young.get(&key) {
            return Some(value.clone());
        }
        let value = self.old.remove(&key)?;
        self.put(key, value.clone(), bytes);
        Some(value)
    }

    fn put(&mut self, key: K, value: V, bytes: impl Fn(&V) -> usize) {
        let more = bytes(&value);
        if self.bytes + more > self.most {
            self.old = std::mem::take(&mut self.young);
            self.bytes = 0;
        }
        self.bytes += more;
        if let Some(before) = self.young.insert(key, value) {
            self.bytes -= bytes(&before).min(self.bytes);
        }
    }
}

/// The caches of [`CarverPlans`].
#[derive(Debug)]
pub(crate) struct PlanCache {
    /// By the tile's position.
    tiles: Generations<(i32, i32), Arc<Tile>>,
    /// By the source and the place among its pieces.
    walks: Generations<(ChunkPos, u32), Arc<Walk>>,
}

impl Default for PlanCache {
    fn default() -> Self {
        Self {
            tiles: Generations::new(1 << 19),
            walks: Generations::new(3 << 19),
        }
    }
}

/// The plans of a generator's source chunks, shared by the chunks they reach (each source is
/// carved into the 17 × 17 chunks around it). One cache serves one seed and one generation
/// context.
#[derive(Debug, Default)]
pub struct CarverPlans {
    cache: Mutex<PlanCache>,
    /// How often the carvers start ([`Self::set_rules`]); the plans follow them.
    rules: CarverRules,
}

impl CarverPlans {
    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, PlanCache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Plans with `rules` from now on (dropping the plans made before).
    pub fn set_rules(&mut self, rules: CarverRules) {
        self.rules = rules;
        self.clear();
    }

    pub(super) fn rules(&self) -> &CarverRules {
        &self.rules
    }

    /// Drops every cached plan (and the maps' memory): they are recomputed from their source
    /// position when needed again.
    pub fn clear(&self) {
        *self.lock() = PlanCache::default();
    }

    /// The blocks the carvers of the sources around `chunk` cut in it; `None` if a source's plan
    /// depends on more than the source.
    pub(super) fn carve<'a>(
        &self,
        registry: &CarverRegistry,
        biome_carvers: &dyn Fn(ChunkPos) -> &'a [CarverId],
        seed: i64,
        chunk: ChunkPos,
        context: &WorldGenerationContext,
    ) -> Option<CarvingMask> {
        let tiles = self.tiles(registry, biome_carvers, seed, chunk, context);
        let mut reaching = Vec::new();
        for (tile_x, tile_z, tile) in &tiles {
            for (slot, source) in (0..).zip(&tile.0) {
                let source_pos =
                    ChunkPos::new(tile_x * SIDE + slot / SIDE, tile_z * SIDE + slot % SIDE);
                let (dx, dz) = (chunk.x - source_pos.x, chunk.z - source_pos.z);
                let Some(source) = source.as_ref().filter(|_| in_range(dx, dz)) else {
                    continue;
                };
                for (index, piece) in (0..).zip(source.pieces.as_ref()?.iter()) {
                    if piece.area().contains(dx, dz) {
                        reaching.push((source_pos, index, piece));
                    }
                }
            }
        }
        let mut mask = new_mask(context);
        if reaching.is_empty() {
            return Some(mask);
        }
        let known: Vec<Option<Arc<Walk>>> = match lock_briefly(&self.cache) {
            Some(mut cache) => (reaching.iter())
                .map(|&(source, index, _)| cache.walks.get((source, index), |w| w.heap_bytes()))
                .collect(),
            None => vec![None; reaching.len()],
        };
        let mut walked = Vec::new();
        for ((source, index, piece), known) in reaching.into_iter().zip(known) {
            if let Some(walk) = known {
                walk.apply(chunk, &mut mask);
                continue;
            }
            let mut walk = Walk::default();
            (registry.get(piece.carver)).walk(context, &piece.start, &mut walk);
            let area = walk.area(source);
            piece.set_area(area);
            if area.contains(chunk.x - source.x, chunk.z - source.z) {
                walk.apply(chunk, &mut mask);
                walk.cuts.shrink_to_fit();
                walked.push(((source, index), Arc::new(walk)));
            }
        }
        if !walked.is_empty()
            && let Some(mut cache) = lock_briefly(&self.cache)
        {
            for (key, walk) in walked {
                cache.walks.put(key, walk, |w| w.heap_bytes());
            }
        }
        Some(mask)
    }

    /// The tiles with the sources around `chunk`, by their position, those sources planned.
    fn tiles<'a>(
        &self,
        registry: &CarverRegistry,
        biome_carvers: &dyn Fn(ChunkPos) -> &'a [CarverId],
        seed: i64,
        chunk: ChunkPos,
        context: &WorldGenerationContext,
    ) -> Vec<(i32, i32, Arc<Tile>)> {
        let range =
            |at: i32| (at - SOURCE_RANGE).div_euclid(SIDE)..=(at + SOURCE_RANGE).div_euclid(SIDE);
        let positions = range(chunk.x).flat_map(|x| range(chunk.z).map(move |z| (x, z)));
        // With a single lock: the workers share it.
        let mut tiles: Vec<(i32, i32, Arc<Tile>)> = match lock_briefly(&self.cache) {
            Some(mut cache) => positions
                .map(|(x, z)| {
                    let tile = cache.tiles.get((x, z), |tile| tile.heap_bytes());
                    (x, z, tile.unwrap_or_default())
                })
                .collect(),
            None => positions.map(|(x, z)| (x, z, Arc::default())).collect(),
        };
        let mut made = Vec::new();
        // The list most sources share.
        let mut last: Arc<[CarverId]> = Arc::default();
        for source in around(chunk) {
            let carvers = biome_carvers(source);
            let (x, z) = (source.x.div_euclid(SIDE), source.z.div_euclid(SIDE));
            let first = (tiles[0].0, tiles[0].1);
            let row = range(chunk.z).count();
            let place = soulshale_base::jcast::index(x - first.0) * row
                + soulshale_base::jcast::index(z - first.1);
            let slot = Tile::slot(source);
            let tile = &mut tiles[place].2;
            if (tile.0[slot].as_ref()).is_some_and(|source| *source.carvers == *carvers) {
                continue;
            }
            if *last != *carvers {
                last = carvers.into();
            }
            Arc::make_mut(tile).0[slot] = Some(Source {
                carvers: Arc::clone(&last),
                pieces: self.pieces(registry, carvers, seed, source, context),
            });
            if !made.contains(&place) {
                made.push(place);
            }
        }
        if !made.is_empty()
            && let Some(mut cache) = lock_briefly(&self.cache)
        {
            for place in made {
                let (x, z, tile) = &tiles[place];
                (cache.tiles).put((*x, *z), Arc::clone(tile), |tile| tile.heap_bytes());
            }
        }
        tiles
    }

    /// What `carvers` start in `source` ([`Source::pieces`]).
    #[allow(
        clippy::cast_possible_wrap,
        reason = "Vanilla's (float)/(double)/(byte) casts of small counters and indices, bit for bit"
    )]
    fn pieces(
        &self,
        registry: &CarverRegistry,
        carvers: &[CarverId],
        seed: i64,
        source: ChunkPos,
        context: &WorldGenerationContext,
    ) -> Option<Arc<[Piece]>> {
        let mut random = CarverRandom::new();
        let factors = self.rules.factors(source, carvers);
        let mut pieces = Vec::new();
        for (index, &id) in carvers.iter().enumerate() {
            let carver = registry.get(id);
            random.set_large_feature_seed(seed.wrapping_add(index as i64), source.x, source.z);
            if carver.is_start_chunk(&mut random, self.rules.scale(id, &factors)) {
                carver.starts(context, &mut random, source, &mut |start| {
                    let piece = Piece {
                        carver: id,
                        area: AtomicU32::new(0),
                        start,
                    };
                    piece.set_area(Area::around(source, start.x, start.z, carver.reach(&start)));
                    pieces.push(piece);
                });
            }
        }
        (!random.drew_gaussian).then(|| pieces.into())
    }
}

/// Whether a source this far from a chunk carves it.
fn in_range(dx: i32, dz: i32) -> bool {
    dx.abs() <= SOURCE_RANGE && dz.abs() <= SOURCE_RANGE
}

/// The sources that carve `chunk`, in Vanilla's order.
fn around(chunk: ChunkPos) -> impl Iterator<Item = ChunkPos> {
    (-SOURCE_RANGE..=SOURCE_RANGE)
        .flat_map(|dx| (-SOURCE_RANGE..=SOURCE_RANGE).map(move |dz| (dx, dz)))
        .map(move |(dx, dz)| ChunkPos::new(chunk.x + dx, chunk.z + dz))
}
