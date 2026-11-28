//! The fast engine against the exact one (#350): the same areas generated with both engines
//! through the whole pipeline up to features, compared statistically. The fast engine is not
//! bit-exact; what must hold:
//!
//! - biomes: every quart equal;
//! - structures: the same starts (structure, start chunk, pieces by kind and orientation);
//! - terrain shape: the `OCEAN_FLOOR` heightmap differs little (RMSE, share of columns within
//!   2 blocks, 99th percentile), the water surface at sea level covers the same columns;
//! - ores: blocks per ore (deepslate variants counted with their ore) in total and per 32-block
//!   Y band within a few percent;
//! - caves and aquifers: the share of air, water and lava below the terrain surface per 32-block
//!   Y band within a few percentage points.
//!
//! Ignored by default; `cargo xtask worldgen compare` runs it with
//! `VANILLITE_COMPARE_OUT=<dir>` (report `summary.md`, images `*.png`),
//! `VANILLITE_COMPARE_AREAS=<kind>:<seed>:<chunk x>:<chunk z>:<size>,...` and
//! `VANILLITE_COMPARE_IMAGES=<n>` (images of the first n areas). It fails when a bound is not
//! met.

mod common;

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use serde_json::json;
use vanillite_base::ChunkPos;
use vanillite_chunk::HeightmapKind;
use vanillite_chunk::slots::{self, ChunkGenerator, ChunkStatus, Neighbours, WorldInfo};
use vanillite_data::block::BlockState;
use vanillite_worldgen::{
    DimensionSpec, Engine, ProtoChunk, TerrainGenerator, VanillaChunkGenerator,
};

/// Height of the Y bands ores and caves are counted in.
const BAND: i32 = 32;

/// Default areas: three overworld seeds, the other noise world types and dimensions.
const AREAS: &str = "overworld:1:-16:-16:32,overworld:-4172144997902289642:-16:-16:32,\
                     overworld:8675309:400:-300:32,amplified:2:-16:-16:24,\
                     large_biomes:3:-16:-16:24,nether:4:-12:-12:24,end:5:-12:-12:24";

/// The bounds the fast engine must meet.
mod bounds {
    /// `OCEAN_FLOOR` heightmap: root mean square difference in blocks.
    pub const HEIGHT_RMSE: f64 = 1.5;
    /// Share of columns whose `OCEAN_FLOOR` height differs by at most 2 blocks.
    pub const HEIGHT_WITHIN_2: f64 = 0.90;
    /// 99th percentile of the absolute `OCEAN_FLOOR` difference in blocks.
    pub const HEIGHT_P99: f64 = 8.0;
    /// Columns whose water surface is at sea level in one engine and not the other, as a share
    /// of all columns.
    pub const SEA_MISMATCH: f64 = 0.02;
    /// Relative difference of an ore's total count (ores with at least `ORE_MIN` blocks).
    pub const ORE_TOTAL: f64 = 0.05;
    /// Relative difference of an ore's count in a Y band, plus an allowance of
    /// `ORE_BAND_SLACK` blocks for the noise of small counts.
    pub const ORE_BAND: f64 = 0.10;
    pub const ORE_BAND_SLACK: f64 = 30.0;
    pub const ORE_MIN: u64 = 300;
    /// Absolute difference of the air, water and lava shares below the surface per Y band
    /// (percentage points) and relative to the exact share.
    pub const FILL_POINTS: f64 = 1.0;
    pub const FILL_RELATIVE: f64 = 0.15;
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

struct Kind {
    noise_settings: &'static str,
    source: serde_json::Value,
    min_y: i32,
    height: i32,
    has_sky_light: bool,
    dimension: &'static str,
}

fn kind(name: &str) -> Kind {
    let overworld = json!({"type": "minecraft:multi_noise", "preset": "minecraft:overworld"});
    let (noise_settings, source, min_y, height, has_sky_light, dimension) = match name {
        "nether" => (
            "minecraft:nether",
            json!({"type": "minecraft:multi_noise", "preset": "minecraft:nether"}),
            0,
            256,
            false,
            "minecraft:the_nether",
        ),
        "end" => (
            "minecraft:end",
            json!({"type": "minecraft:the_end"}),
            0,
            256,
            false,
            "minecraft:the_end",
        ),
        "amplified" => (
            "minecraft:amplified",
            overworld,
            -64,
            384,
            true,
            "minecraft:overworld",
        ),
        "large_biomes" => (
            "minecraft:large_biomes",
            overworld,
            -64,
            384,
            true,
            "minecraft:overworld",
        ),
        "overworld" => (
            "minecraft:overworld",
            overworld,
            -64,
            384,
            true,
            "minecraft:overworld",
        ),
        other => panic!("unknown kind {other}"),
    };
    Kind {
        noise_settings,
        source,
        min_y,
        height,
        has_sky_light,
        dimension,
    }
}

fn generator(kind: &Kind, seed: i64, engine: Engine) -> (VanillaChunkGenerator, Vec<String>) {
    let spec = DimensionSpec {
        noise_settings: kind.noise_settings,
        biome_source: &kind.source,
        min_y: kind.min_y,
        height: kind.height,
        has_sky_light: kind.has_sky_light,
    };
    let packs = common::packs();
    let templates = Arc::new(vanillite_worldgen::template::StructureTemplateManager::new(
        packs,
    ));
    let terrain =
        TerrainGenerator::with_engine(packs, spec, seed, templates, engine).expect("generator");
    let names: Vec<String> = terrain
        .biomes()
        .all()
        .iter()
        .map(|b| b.name.clone())
        .collect();
    let world = WorldInfo {
        dimension: kind.dimension.to_owned(),
        dir: PathBuf::from("unused"),
        min_y: kind.min_y,
        height: kind.height as u32,
        seed,
        has_sky_light: kind.has_sky_light,
        default_biome: terrain.biomes().id_of("minecraft:plains").unwrap(),
        biomes: names.iter().cloned().collect(),
        air: 0,
    };
    (VanillaChunkGenerator::new(terrain, world), names)
}

/// Generates the area up to features (plus the margins the steps need), like the Vanilla
/// sweep; returns the area's chunks by position.
fn generate(
    generator: &dyn ChunkGenerator,
    x0: i32,
    z0: i32,
    size: i32,
) -> HashMap<ChunkPos, Arc<slots::ProtoChunk>> {
    const MARGIN: i32 = 11;
    let (gx0, gz0, gx1, gz1) = (
        x0 - MARGIN,
        z0 - MARGIN,
        x0 + size - 1 + MARGIN,
        z0 + size - 1 + MARGIN,
    );
    let width = (gx1 - gx0 + 1) as usize;
    let index = |p: ChunkPos| (p.z - gz0) as usize * width + (p.x - gx0) as usize;
    let mut chunks: Vec<Arc<slots::ProtoChunk>> = (gz0..=gz1)
        .flat_map(|z| (gx0..=gx1).map(move |x| ChunkPos::new(x, z)))
        .map(|p| Arc::new(generator.new_chunk(p)))
        .collect();
    generator.prepare();
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let neighbours_of = |snapshot: &[Arc<slots::ProtoChunk>], p: ChunkPos, radius: i32| {
        (-radius..=radius)
            .flat_map(|dz| (-radius..=radius).map(move |dx| (dx, dz)))
            .filter(|&(dx, dz)| {
                (dx, dz) != (0, 0)
                    && (gx0..=gx1).contains(&(p.x + dx))
                    && (gz0..=gz1).contains(&(p.z + dz))
            })
            .map(|(dx, dz)| Arc::clone(&snapshot[index(ChunkPos::new(p.x + dx, p.z + dz))]))
            .collect::<Vec<_>>()
    };
    let run = |snapshot: &[Arc<slots::ProtoChunk>], p: ChunkPos, status: ChunkStatus| {
        let mut target = [slots::ProtoChunk::clone(&snapshot[index(p)])];
        let mut neighbours = neighbours_of(snapshot, p, 8);
        generator.generate(status, &mut target, &mut Neighbours::new(&mut neighbours));
        let [mut t] = target;
        t.status = status;
        (t, neighbours)
    };
    let step = |chunks: &mut Vec<Arc<slots::ProtoChunk>>, status: ChunkStatus, ring: i32| {
        let todo: Vec<ChunkPos> = chunks
            .iter()
            .map(|c| c.pos)
            .filter(|p| {
                p.x >= gx0 + ring && p.x <= gx1 - ring && p.z >= gz0 + ring && p.z <= gz1 - ring
            })
            .collect();
        let snapshot: Vec<Arc<slots::ProtoChunk>> = chunks.clone();
        let results: Vec<slots::ProtoChunk> = std::thread::scope(|s| {
            let handles: Vec<_> = todo
                .chunks(todo.len().div_ceil(threads))
                .map(|part| {
                    let (snapshot, run) = (&snapshot, &run);
                    s.spawn(move || {
                        part.iter()
                            .map(|&p| run(snapshot, p, status).0)
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap())
                .collect()
        });
        for chunk in results {
            let i = index(chunk.pos);
            chunks[i] = Arc::new(chunk);
        }
    };
    step(&mut chunks, ChunkStatus::StructureStarts, 0);
    step(&mut chunks, ChunkStatus::StructureReferences, MARGIN - 3);
    step(&mut chunks, ChunkStatus::Biomes, MARGIN - 3);
    step(&mut chunks, ChunkStatus::Terrain, MARGIN - 2);
    // Features one chunk at a time (they write into the 3×3 area), row by row.
    for z in z0 - 1..=z0 + size {
        for x in x0 - 1..=x0 + size {
            let p = ChunkPos::new(x, z);
            let (target, neighbours) = run(&chunks, p, ChunkStatus::Features);
            chunks[index(p)] = Arc::new(target);
            for n in neighbours {
                let i = index(n.pos);
                chunks[i] = n;
            }
        }
    }
    chunks
        .into_iter()
        .filter(|c| (x0..x0 + size).contains(&c.pos.x) && (z0..z0 + size).contains(&c.pos.z))
        .map(|c| (c.pos, c))
        .collect()
}

/// The ore a block counts for: `*_ore` (deepslate variants with their ore), the raw blocks of
/// ore veins and ancient debris.
fn ore_of(state: BlockState) -> Option<&'static str> {
    let name = state.block().name();
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    if name.ends_with("_ore") {
        Some(name.strip_prefix("deepslate_").unwrap_or(name))
    } else if (name.starts_with("raw_") && name.ends_with("_block")) || name == "ancient_debris" {
        Some(name)
    } else {
        None
    }
}

/// What one engine generated in one area, counted.
#[derive(Default)]
struct Counts {
    /// By ore: blocks per Y band.
    ores: BTreeMap<&'static str, Vec<u64>>,
    /// Per Y band: blocks below the `OCEAN_FLOOR` surface, of them air, water and lava.
    below: Vec<[u64; 4]>,
    /// Columns whose water surface is at sea level (top block water at `sea_level - 1`).
    sea: u64,
}

/// Side by side numbers of one area.
#[derive(Default)]
struct Compared {
    label: String,
    chunks: usize,
    blocks: u64,
    block_diffs: u64,
    quarts: u64,
    biome_diffs: u64,
    starts: (usize, usize),
    start_diffs: Vec<String>,
    /// Starts whose piece boxes moved while they were placed (pieces that follow the terrain).
    moved_pieces: usize,
    /// `OCEAN_FLOOR` differences per column (fast − exact).
    heights: Vec<i32>,
    /// `WORLD_SURFACE` differences per column.
    surface: Vec<i32>,
    sea_mismatch: u64,
    exact: Counts,
    fast: Counts,
    min_y: i32,
    failures: Vec<String>,
}

fn band_count(height: i32) -> usize {
    (height + BAND - 1) as usize / BAND as usize
}

fn count(
    chunks: &HashMap<ChunkPos, Arc<slots::ProtoChunk>>,
    min_y: i32,
    height: i32,
    sea_level: i32,
) -> Counts {
    let bands = band_count(height);
    let mut counts = Counts {
        below: vec![[0; 4]; bands],
        ..Counts::default()
    };
    for chunk in chunks.values() {
        let floor = chunk.chunk.heightmaps().get(HeightmapKind::OceanFloor);
        let surface = chunk.chunk.heightmaps().get(HeightmapKind::WorldSurface);
        let sections = chunk.chunk.sections();
        let block = |x: u32, y: i32, z: u32| {
            let rel = y - min_y;
            BlockState(sections[(rel >> 4) as usize].block(x, (rel & 15) as u32, z))
        };
        for z in 0..16 {
            for x in 0..16 {
                let floor = floor.map_or(height, |h| h.get(x, z) as i32) + min_y;
                let top = surface.map_or(height, |h| h.get(x, z) as i32) + min_y;
                if top == sea_level
                    && top > min_y
                    && block(x, top - 1, z).block().name() == "minecraft:water" {
                    counts.sea += 1;
                }
                for y in min_y..min_y + height {
                    let state = block(x, y, z);
                    let band = ((y - min_y) / BAND) as usize;
                    if let Some(ore) = ore_of(state) {
                        counts.ores.entry(ore).or_insert_with(|| vec![0; bands])[band] += 1;
                    }
                    if y < floor {
                        let slot = &mut counts.below[band];
                        slot[0] += 1;
                        if state.is_air() {
                            slot[1] += 1;
                        } else if !state.fluid_state().is_empty() {
                            let name = state.block().name();
                            if name == "minecraft:water" {
                                slot[2] += 1;
                            } else if name == "minecraft:lava" {
                                slot[3] += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    counts
}

/// The starts of a chunk: `structure @ chunk` → pieces (kind and orientation) and boxes.
fn starts(
    chunk: &slots::ProtoChunk,
    terrain: &TerrainGenerator,
) -> BTreeMap<String, (String, String)> {
    let mut out = BTreeMap::new();
    let Some(state) = chunk
        .generation
        .as_ref()
        .and_then(|g| g.0.downcast_ref::<ProtoChunk>())
    else {
        return out;
    };
    let registry = terrain.structures();
    for (structure, start) in state.structure_starts() {
        let pos = start.chunk_pos();
        let mut kinds = String::new();
        let mut boxes = String::new();
        for p in start.pieces().iter() {
            let _ = write!(kinds, "{}/{:?};", p.base().kind, p.orientation());
            let b = p.bounding_box();
            let _ = write!(
                boxes,
                "{} {} {} {} {} {};",
                b.min_x(),
                b.min_y(),
                b.min_z(),
                b.max_x(),
                b.max_y(),
                b.max_z()
            );
        }
        out.insert(
            format!(
                "{} @ {} {}",
                registry.structure(*structure).name,
                pos.x,
                pos.z
            ),
            (kinds, boxes),
        );
    }
    out
}

/// Colour of a block in the images (an own palette by block family, not Vanilla's map colours).
fn color(state: BlockState) -> [u8; 3] {
    if state.is_air() {
        return [12, 12, 16];
    }
    let name = state.block().name();
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    if let Some(ore) = ore_of(state) {
        return match ore {
            "coal_ore" => [40, 40, 40],
            "iron_ore" | "raw_iron_block" => [216, 160, 120],
            "copper_ore" | "raw_copper_block" => [230, 110, 50],
            "gold_ore" | "nether_gold_ore" | "raw_gold_block" => [255, 215, 0],
            "redstone_ore" => [230, 0, 0],
            "lapis_ore" => [30, 60, 220],
            "diamond_ore" => [80, 240, 240],
            "emerald_ore" => [0, 220, 80],
            "nether_quartz_ore" => [250, 250, 230],
            _ => [255, 0, 255],
        };
    }
    let has = |s: &str| name.contains(s);
    match () {
        _ if name == "water" || has("kelp") || has("seagrass") => [40, 80, 220],
        _ if name == "lava" || has("magma") => [255, 100, 0],
        _ if has("leaves") || has("vine") => [40, 120, 30],
        _ if has("grass_block") || name == "moss_block" => [100, 170, 60],
        _ if has("log") || has("wood") || has("stem") || has("hyphae") => [110, 80, 40],
        _ if has("snow") || has("ice") => [235, 240, 250],
        _ if has("sand") => [220, 205, 140],
        _ if has("terracotta") => [180, 100, 60],
        _ if has("deepslate") || name == "tuff" => [70, 70, 78],
        _ if name == "netherrack" || has("nylium") || has("wart") => [120, 40, 40],
        _ if has("end_stone") => [220, 220, 160],
        _ if has("basalt") || has("blackstone") => [50, 45, 55],
        _ if has("dirt") || has("mud") || name == "podzol" || name == "mycelium" => [125, 90, 60],
        _ if has("gravel") => [130, 125, 120],
        _ if has("granite") => [160, 110, 90],
        _ if has("diorite") || has("calcite") => [200, 200, 200],
        _ if has("andesite") => [140, 140, 140],
        _ if has("stone") => [118, 118, 118],
        _ if has("bedrock") => [30, 30, 30],
        _ if has("flower") || has("tulip") || has("poppy") || has("dandelion") => [220, 80, 160],
        _ if has("grass") || has("fern") || has("bush") => [90, 150, 50],
        _ => [160, 120, 160],
    }
}

/// An RGB image.
struct Image {
    width: usize,
    height: usize,
    data: Vec<u8>,
}

impl Image {
    fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            data: vec![255; width * height * 3],
        }
    }

    /// Writes a PNG (8-bit RGB, zlib through libdeflate).
    fn write_png(&self, path: &Path) {
        let mut raw = Vec::with_capacity((self.width * 3 + 1) * self.height);
        for row in self.data.chunks(self.width * 3) {
            raw.push(0);
            raw.extend_from_slice(row);
        }
        let mut compressor =
            libdeflater::Compressor::new(libdeflater::CompressionLvl::new(9).unwrap());
        let mut zlib = vec![0; compressor.zlib_compress_bound(raw.len())];
        let n = compressor.zlib_compress(&raw, &mut zlib).expect("zlib");
        zlib.truncate(n);
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut chunk = |kind: &[u8], body: &[u8]| {
            png.extend_from_slice(&(body.len() as u32).to_be_bytes());
            let mut crc = libdeflater::Crc::new();
            crc.update(kind);
            crc.update(body);
            png.extend_from_slice(kind);
            png.extend_from_slice(body);
            png.extend_from_slice(&crc.sum().to_be_bytes());
        };
        let mut header = Vec::new();
        header.extend_from_slice(&(self.width as u32).to_be_bytes());
        header.extend_from_slice(&(self.height as u32).to_be_bytes());
        header.extend_from_slice(&[8, 2, 0, 0, 0]);
        chunk(b"IHDR", &header);
        chunk(b"IDAT", &zlib);
        chunk(b"IEND", &[]);
        std::fs::write(path, png).expect("write png");
    }
}

/// A view of an area: width × height samples, each a block state (and a shade).
trait View {
    fn size(&self) -> (usize, usize);
    fn sample(
        &self,
        chunks: &HashMap<ChunkPos, Arc<slots::ProtoChunk>>,
        u: usize,
        v: usize,
    ) -> ([u8; 3], u16);
}

/// Draws exact | fast | difference side by side (difference: grey where equal, red where not).
fn draw(
    view: &dyn View,
    exact: &HashMap<ChunkPos, Arc<slots::ProtoChunk>>,
    fast: &HashMap<ChunkPos, Arc<slots::ProtoChunk>>,
    scale: usize,
    path: &Path,
) {
    let (w, h) = view.size();
    const GAP: usize = 4;
    let mut image = Image::new(w * scale * 3 + GAP * 2, h * scale);
    let panel = |image: &mut Image, offset: usize, u: usize, v: usize, rgb: [u8; 3]| {
        for dy in 0..scale {
            for dx in 0..scale {
                let i = ((v * scale + dy) * image.width + offset + u * scale + dx) * 3;
                image.data[i..i + 3].copy_from_slice(&rgb);
            }
        }
    };
    for v in 0..h {
        for u in 0..w {
            let (a, sa) = view.sample(exact, u, v);
            let (b, sb) = view.sample(fast, u, v);
            panel(&mut image, 0, u, v, a);
            panel(&mut image, w * scale + GAP, u, v, b);
            let diff = if sa == sb {
                let g = (u32::from(a[0]) + u32::from(a[1]) + u32::from(a[2])) / 3;
                let g = (g / 3 + 150) as u8;
                [g, g, g]
            } else {
                [230, 30, 30]
            };
            panel(&mut image, 2 * (w * scale + GAP), u, v, diff);
        }
    }
    image.write_png(path);
}

fn block_at(
    chunks: &HashMap<ChunkPos, Arc<slots::ProtoChunk>>,
    min_y: i32,
    x: i32,
    y: i32,
    z: i32,
) -> BlockState {
    let chunk = &chunks[&ChunkPos::new(x >> 4, z >> 4)];
    let rel = y - min_y;
    BlockState(chunk.chunk.sections()[(rel >> 4) as usize].block(
        (x & 15) as u32,
        (rel & 15) as u32,
        (z & 15) as u32,
    ))
}

/// Top-down: the top block (`WORLD_SURFACE`) shaded by the height step to the north, as on a
/// map.
struct TopDown {
    x0: i32,
    z0: i32,
    blocks: usize,
    min_y: i32,
}

impl TopDown {
    fn height(&self, chunks: &HashMap<ChunkPos, Arc<slots::ProtoChunk>>, x: i32, z: i32) -> i32 {
        let x = x.clamp(self.x0, self.x0 + self.blocks as i32 - 1);
        let z = z.clamp(self.z0, self.z0 + self.blocks as i32 - 1);
        let chunk = &chunks[&ChunkPos::new(x >> 4, z >> 4)];
        chunk
            .chunk
            .heightmaps()
            .get(HeightmapKind::WorldSurface)
            .map_or(0, |h| h.get((x & 15) as u32, (z & 15) as u32) as i32)
            + self.min_y
    }
}

impl View for TopDown {
    fn size(&self) -> (usize, usize) {
        (self.blocks, self.blocks)
    }

    fn sample(
        &self,
        chunks: &HashMap<ChunkPos, Arc<slots::ProtoChunk>>,
        u: usize,
        v: usize,
    ) -> ([u8; 3], u16) {
        let (x, z) = (self.x0 + u as i32, self.z0 + v as i32);
        let y = self.height(chunks, x, z);
        let state = block_at(chunks, self.min_y, x, (y - 1).max(self.min_y), z);
        let step = y - self.height(chunks, x, z - 1);
        let shade = match step.signum() {
            1 => 1.12,
            -1 => 0.80,
            _ => 1.0,
        };
        let rgb = color(state).map(|c| (f64::from(c) * shade).min(255.0) as u8);
        // Equal when block and height are equal.
        (rgb, state.0 ^ ((y as u16) << 1))
    }
}

/// A horizontal slice at `y`.
struct Horizontal {
    x0: i32,
    z0: i32,
    blocks: usize,
    min_y: i32,
    y: i32,
}

impl View for Horizontal {
    fn size(&self) -> (usize, usize) {
        (self.blocks, self.blocks)
    }

    fn sample(
        &self,
        chunks: &HashMap<ChunkPos, Arc<slots::ProtoChunk>>,
        u: usize,
        v: usize,
    ) -> ([u8; 3], u16) {
        let state = block_at(
            chunks,
            self.min_y,
            self.x0 + u as i32,
            self.y,
            self.z0 + v as i32,
        );
        (color(state), state.0)
    }
}

/// A vertical slice along X at `z`, top up.
struct Vertical {
    x0: i32,
    z: i32,
    blocks: usize,
    min_y: i32,
    height: i32,
}

impl View for Vertical {
    fn size(&self) -> (usize, usize) {
        (self.blocks, self.height as usize)
    }

    fn sample(
        &self,
        chunks: &HashMap<ChunkPos, Arc<slots::ProtoChunk>>,
        u: usize,
        v: usize,
    ) -> ([u8; 3], u16) {
        let y = self.min_y + self.height - 1 - v as i32;
        let state = block_at(chunks, self.min_y, self.x0 + u as i32, y, self.z);
        (color(state), state.0)
    }
}

fn percentile(sorted: &[i32], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let i = ((sorted.len() - 1) as f64 * p).round() as usize;
    f64::from(sorted[i])
}

struct HeightStats {
    rmse: f64,
    within_2: f64,
    p99: f64,
    max: i32,
}

fn height_stats(diffs: &[i32]) -> HeightStats {
    let mut abs: Vec<i32> = diffs.iter().map(|d| d.abs()).collect();
    abs.sort_unstable();
    let n = abs.len().max(1) as f64;
    HeightStats {
        rmse: (abs
            .iter()
            .map(|&d| f64::from(d) * f64::from(d))
            .sum::<f64>()
            / n)
            .sqrt(),
        within_2: abs.iter().filter(|&&d| d <= 2).count() as f64 / n,
        p99: percentile(&abs, 0.99),
        max: abs.last().copied().unwrap_or(0),
    }
}

#[allow(clippy::too_many_arguments)]
fn compare_area(
    label: &str,
    kind_name: &str,
    seed: i64,
    x0: i32,
    z0: i32,
    size: i32,
    images: Option<&Path>,
    timings: &mut [f64; 2],
) -> Compared {
    let kind = kind(kind_name);
    let mut generated = Vec::new();
    let mut terrains = Vec::new();
    let mut names = Vec::new();
    for (i, engine) in [Engine::Exact, Engine::Fast].into_iter().enumerate() {
        let (generator, biome_names) = generator(&kind, seed, engine);
        let started = Instant::now();
        generated.push(generate(&generator, x0, z0, size));
        timings[i] += started.elapsed().as_secs_f64();
        terrains.push(generator.generator());
        names = biome_names;
    }
    let (exact, fast) = (&generated[0], &generated[1]);
    let sea_level = terrains[0].sea_level();
    let mut c = Compared {
        label: label.to_owned(),
        chunks: exact.len(),
        min_y: kind.min_y,
        exact: count(exact, kind.min_y, kind.height, sea_level),
        fast: count(fast, kind.min_y, kind.height, sea_level),
        ..Compared::default()
    };
    let mut positions: Vec<ChunkPos> = exact.keys().copied().collect();
    positions.sort_unstable_by_key(|p| (p.z, p.x));
    for pos in positions {
        let (a, b) = (&exact[&pos], &fast[&pos]);
        for (sa, sb) in a.chunk.sections().iter().zip(b.chunk.sections()) {
            for y in 0..16 {
                for z in 0..16 {
                    for x in 0..16 {
                        c.blocks += 1;
                        c.block_diffs += u64::from(sa.block(x, y, z) != sb.block(x, y, z));
                    }
                }
            }
            for y in 0..4 {
                for z in 0..4 {
                    for x in 0..4 {
                        c.quarts += 1;
                        let (ba, bb) = (sa.biome(x, y, z), sb.biome(x, y, z));
                        c.biome_diffs +=
                            u64::from(names[usize::from(ba)] != names[usize::from(bb)]);
                    }
                }
            }
        }
        for (kind, out) in [
            (HeightmapKind::OceanFloor, &mut c.heights),
            (HeightmapKind::WorldSurface, &mut c.surface),
        ] {
            let (ha, hb) = (
                a.chunk.heightmaps().get(kind).expect("heightmap"),
                b.chunk.heightmaps().get(kind).expect("heightmap"),
            );
            for z in 0..16 {
                for x in 0..16 {
                    out.push(hb.get(x, z) as i32 - ha.get(x, z) as i32);
                }
            }
        }
        let (starts_a, starts_b) = (starts(a, &terrains[0]), starts(b, &terrains[1]));
        c.starts.0 += starts_a.len();
        c.starts.1 += starts_b.len();
        for (key, (kinds, boxes)) in &starts_a {
            match starts_b.get(key) {
                None => c.start_diffs.push(format!("{key}: only exact")),
                Some((k, _)) if k != kinds => c.start_diffs.push(format!("{key}: other pieces")),
                Some((_, b)) => c.moved_pieces += usize::from(b != boxes),
            }
        }
        for key in starts_b.keys().filter(|k| !starts_a.contains_key(*k)) {
            c.start_diffs.push(format!("{key}: only fast"));
        }
    }
    c.sea_mismatch = c.exact.sea.abs_diff(c.fast.sea);
    check(&mut c);
    if let Some(dir) = images {
        let blocks = (size * 16) as usize;
        let (bx, bz) = (x0 * 16, z0 * 16);
        let file = |name: &str| dir.join(format!("{}-{name}.png", label.replace(':', "_")));
        draw(
            &TopDown {
                x0: bx,
                z0: bz,
                blocks,
                min_y: kind.min_y,
            },
            exact,
            fast,
            2,
            &file("top"),
        );
        let ys: &[i32] = if kind.min_y < 0 {
            &[-40, 0, 40]
        } else {
            &[20, 60]
        };
        for &y in ys {
            draw(
                &Horizontal {
                    x0: bx,
                    z0: bz,
                    blocks,
                    min_y: kind.min_y,
                    y,
                },
                exact,
                fast,
                2,
                &file(&format!("y{y}")),
            );
        }
        draw(
            &Vertical {
                x0: bx,
                z: bz + blocks as i32 / 2,
                blocks,
                min_y: kind.min_y,
                height: kind.height,
            },
            exact,
            fast,
            2,
            &file("side"),
        );
    }
    c
}

/// Checks the bounds; failures go to `c.failures`.
fn check(c: &mut Compared) {
    let mut fail = |text: String| c.failures.push(text);
    if c.biome_diffs > 0 {
        fail(format!("{} quarts with another biome", c.biome_diffs));
    }
    if !c.start_diffs.is_empty() {
        fail(format!(
            "structure starts differ: {}",
            c.start_diffs.join("; ")
        ));
    }
    let h = height_stats(&c.heights);
    if h.rmse > bounds::HEIGHT_RMSE {
        fail(format!(
            "OCEAN_FLOOR RMSE {:.2} > {}",
            h.rmse,
            bounds::HEIGHT_RMSE
        ));
    }
    if h.within_2 < bounds::HEIGHT_WITHIN_2 {
        fail(format!(
            "OCEAN_FLOOR within 2 blocks {:.1} % < {} %",
            h.within_2 * 100.0,
            bounds::HEIGHT_WITHIN_2 * 100.0
        ));
    }
    if h.p99 > bounds::HEIGHT_P99 {
        fail(format!(
            "OCEAN_FLOOR p99 {} > {}",
            h.p99,
            bounds::HEIGHT_P99
        ));
    }
    let columns = c.heights.len().max(1) as f64;
    if c.sea_mismatch as f64 / columns > bounds::SEA_MISMATCH {
        fail(format!(
            "water surface at sea level: {} vs {} columns",
            c.exact.sea, c.fast.sea
        ));
    }
    for (ore, exact) in &c.exact.ores {
        let total: u64 = exact.iter().sum();
        if total < bounds::ORE_MIN {
            continue;
        }
        let fast = c.fast.ores.get(ore).cloned().unwrap_or_default();
        let fast_total: u64 = fast.iter().sum();
        let relative = (fast_total as f64 - total as f64).abs() / total as f64;
        if relative > bounds::ORE_TOTAL {
            fail(format!(
                "{ore}: {fast_total} blocks against {total} ({:+.1} %)",
                (fast_total as f64 / total as f64 - 1.0) * 100.0
            ));
        }
        for (band, &e) in exact.iter().enumerate() {
            let f = fast.get(band).copied().unwrap_or(0);
            let allowed = e as f64 * bounds::ORE_BAND + bounds::ORE_BAND_SLACK;
            if (f as f64 - e as f64).abs() > allowed {
                fail(format!(
                    "{ore} at Y {}..{}: {f} blocks against {e}",
                    c.min_y + band as i32 * BAND,
                    c.min_y + (band as i32 + 1) * BAND
                ));
            }
        }
    }
    for (band, (e, f)) in c.exact.below.iter().zip(&c.fast.below).enumerate() {
        if e[0] < 4096 || f[0] == 0 {
            continue;
        }
        for (what, i) in [("air", 1), ("water", 2), ("lava", 3)] {
            let (se, sf) = (
                e[i] as f64 / e[0] as f64 * 100.0,
                f[i] as f64 / f[0] as f64 * 100.0,
            );
            if (sf - se).abs() > bounds::FILL_POINTS + se * bounds::FILL_RELATIVE {
                fail(format!(
                    "{what} below the surface at Y {}..{}: {sf:.2} % against {se:.2} %",
                    c.min_y + band as i32 * BAND,
                    c.min_y + (band as i32 + 1) * BAND
                ));
            }
        }
    }
}

fn report(areas: &[Compared], timings: [f64; 2]) -> String {
    let mut md = String::new();
    let _ = writeln!(md, "# Fast engine against exact (#350)\n");
    let _ = writeln!(
        md,
        "Generation of the areas (with margins, all threads): exact {:.1} s, fast {:.1} s \
         (wall clock of this run, not a benchmark).\n",
        timings[0], timings[1]
    );
    let _ = writeln!(
        md,
        "| Area | Chunks | Biomes equal | Starts (exact/fast) | Starts equal | Starts with pieces \
         moved by terrain | OCEAN_FLOOR RMSE | within 2 | p99 | max | WORLD_SURFACE RMSE | Sea \
         level columns (exact/fast) | Blocks differing | Result |"
    );
    let _ = writeln!(
        md,
        "|---|---|---|---|---|---|---|---|---|---|---|---|---|---|"
    );
    for c in areas {
        let h = height_stats(&c.heights);
        let s = height_stats(&c.surface);
        let _ = writeln!(
            md,
            "| {} | {} | {:.3} % | {}/{} | {} | {} | {:.2} | {:.1} % | {} | {} | {:.2} | {}/{} | \
             {:.2} % | {} |",
            c.label,
            c.chunks,
            100.0 - c.biome_diffs as f64 / c.quarts.max(1) as f64 * 100.0,
            c.starts.0,
            c.starts.1,
            if c.start_diffs.is_empty() {
                "yes"
            } else {
                "**no**"
            },
            c.moved_pieces,
            h.rmse,
            h.within_2 * 100.0,
            h.p99,
            h.max,
            s.rmse,
            c.exact.sea,
            c.fast.sea,
            c.block_diffs as f64 / c.blocks.max(1) as f64 * 100.0,
            if c.failures.is_empty() {
                "ok"
            } else {
                "**fail**"
            }
        );
    }
    // Height difference distribution over all areas.
    let all: Vec<i32> = areas
        .iter()
        .flat_map(|c| c.heights.iter().copied())
        .collect();
    let _ = writeln!(
        md,
        "\n## OCEAN_FLOOR height difference (fast − exact), all areas\n"
    );
    let _ = writeln!(md, "| Δ blocks | Columns |\n|---|---|");
    let mut histogram: BTreeMap<i32, u64> = BTreeMap::new();
    for d in &all {
        *histogram.entry((*d).clamp(-9, 9)).or_default() += 1;
    }
    for (d, n) in histogram {
        let label = match d {
            -9 => "≤ −9".to_owned(),
            9 => "≥ 9".to_owned(),
            d => d.to_string(),
        };
        let _ = writeln!(
            md,
            "| {label} | {n} ({:.2} %) |",
            n as f64 / all.len().max(1) as f64 * 100.0
        );
    }
    // Ores per kind of world.
    let mut by_kind: BTreeMap<&str, Vec<&Compared>> = BTreeMap::new();
    for c in areas {
        by_kind
            .entry(c.label.split(':').next().unwrap_or(""))
            .or_default()
            .push(c);
    }
    for (kind, list) in &by_kind {
        let min_y = list[0].min_y;
        let _ = writeln!(md, "\n## {kind}: ores (blocks, exact → fast)\n");
        let mut exact: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
        let mut fast: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
        for c in list {
            for (side, counts) in [(&mut exact, &c.exact), (&mut fast, &c.fast)] {
                for (ore, bands) in &counts.ores {
                    let sum = side.entry(ore).or_insert_with(|| vec![0; bands.len()]);
                    for (s, b) in sum.iter_mut().zip(bands) {
                        *s += b;
                    }
                }
            }
        }
        let bands = exact.values().map(Vec::len).max().unwrap_or(0);
        let ores: Vec<&str> = exact
            .keys()
            .chain(fast.keys())
            .copied()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let _ = write!(md, "| Y |");
        for ore in &ores {
            let _ = write!(md, " {ore} |");
        }
        let _ = write!(md, "\n|---|");
        for _ in &ores {
            let _ = write!(md, "---|");
        }
        let _ = writeln!(md);
        let cell = |side: &BTreeMap<&str, Vec<u64>>, ore: &str, band: Option<usize>| -> u64 {
            side.get(ore).map_or(0, |b| match band {
                Some(i) => b.get(i).copied().unwrap_or(0),
                None => b.iter().sum(),
            })
        };
        for band in (0..bands).rev() {
            if ores
                .iter()
                .all(|o| cell(&exact, o, Some(band)) + cell(&fast, o, Some(band)) == 0)
            {
                continue;
            }
            let _ = write!(
                md,
                "| {}..{} |",
                min_y + band as i32 * BAND,
                min_y + (band as i32 + 1) * BAND - 1
            );
            for ore in &ores {
                let _ = write!(
                    md,
                    " {} → {} |",
                    cell(&exact, ore, Some(band)),
                    cell(&fast, ore, Some(band))
                );
            }
            let _ = writeln!(md);
        }
        let _ = write!(md, "| **total** |");
        for ore in &ores {
            let (e, f) = (cell(&exact, ore, None), cell(&fast, ore, None));
            let _ = write!(
                md,
                " **{e} → {f}** ({:+.1} %) |",
                (f as f64 / e.max(1) as f64 - 1.0) * 100.0
            );
        }
        let _ = writeln!(md);
        let _ = writeln!(
            md,
            "\n## {kind}: below the surface (share of blocks below OCEAN_FLOOR, exact → fast)\n"
        );
        let _ = writeln!(md, "| Y | air (caves) | water | lava |\n|---|---|---|---|");
        let mut e_sum = vec![[0_u64; 4]; list[0].exact.below.len()];
        let mut f_sum = e_sum.clone();
        for c in list {
            for (s, b) in e_sum.iter_mut().zip(&c.exact.below) {
                for i in 0..4 {
                    s[i] += b[i];
                }
            }
            for (s, b) in f_sum.iter_mut().zip(&c.fast.below) {
                for i in 0..4 {
                    s[i] += b[i];
                }
            }
        }
        for band in (0..e_sum.len()).rev() {
            let (e, f) = (e_sum[band], f_sum[band]);
            if e[0] == 0 && f[0] == 0 {
                continue;
            }
            let share = |v: [u64; 4], i: usize| v[i] as f64 / v[0].max(1) as f64 * 100.0;
            let _ = writeln!(
                md,
                "| {}..{} | {:.2} → {:.2} % | {:.2} → {:.2} % | {:.2} → {:.2} % |",
                min_y + band as i32 * BAND,
                min_y + (band as i32 + 1) * BAND - 1,
                share(e, 1),
                share(f, 1),
                share(e, 2),
                share(f, 2),
                share(e, 3),
                share(f, 3)
            );
        }
    }
    let failures: Vec<String> = areas
        .iter()
        .flat_map(|c| {
            c.failures
                .iter()
                .map(move |f| format!("- {}: {f}", c.label))
        })
        .collect();
    let _ = writeln!(md, "\n## Bounds\n");
    let _ = writeln!(
        md,
        "Biomes and structure starts 100 % equal; OCEAN_FLOOR RMSE ≤ {} blocks, ≥ {} % of \
         columns within 2 blocks, p99 ≤ {}; sea-level water columns differ by ≤ {} % of the \
         columns; ores with ≥ {} blocks: total within ±{} %, per {BAND}-block band within ±{} % \
         + {} blocks; air, water and lava shares below the surface per band within ±({} points \
         + {} % of the exact share).\n",
        bounds::HEIGHT_RMSE,
        bounds::HEIGHT_WITHIN_2 * 100.0,
        bounds::HEIGHT_P99,
        bounds::SEA_MISMATCH * 100.0,
        bounds::ORE_MIN,
        bounds::ORE_TOTAL * 100.0,
        bounds::ORE_BAND * 100.0,
        bounds::ORE_BAND_SLACK,
        bounds::FILL_POINTS,
        bounds::FILL_RELATIVE * 100.0
    );
    if failures.is_empty() {
        let _ = writeln!(md, "All areas within the bounds.");
    } else {
        let _ = writeln!(md, "Out of bounds:\n\n{}", failures.join("\n"));
    }
    md
}

#[test]
#[ignore = "generates whole areas twice; run with `cargo xtask worldgen compare`"]
fn fast_engine_looks_like_exact() {
    let out = env("VANILLITE_COMPARE_OUT").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/worldgen-compare"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&out).expect("output dir");
    let areas = env("VANILLITE_COMPARE_AREAS").unwrap_or_else(|| AREAS.replace(' ', ""));
    let images: usize =
        env("VANILLITE_COMPARE_IMAGES").map_or(usize::MAX, |n| n.parse().expect("images"));
    let mut timings = [0.0; 2];
    let mut results = Vec::new();
    for (i, area) in areas
        .split(',')
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .enumerate()
    {
        let parts: Vec<&str> = area.split(':').collect();
        let [kind, seed, x, z, size] = parts[..] else {
            panic!("area {area}: expected kind:seed:x:z:size");
        };
        let number = |s: &str| s.parse::<i64>().unwrap_or_else(|e| panic!("{area}: {e}"));
        let label = format!("{kind}:{seed}:{x}:{z}");
        let started = Instant::now();
        let c = compare_area(
            &label,
            kind,
            number(seed),
            number(x) as i32,
            number(z) as i32,
            number(size) as i32,
            (i < images).then_some(out.as_path()),
            &mut timings,
        );
        println!(
            "{label}: {} chunks in {:.1} s, {}",
            c.chunks,
            started.elapsed().as_secs_f64(),
            if c.failures.is_empty() {
                "ok".to_owned()
            } else {
                c.failures.join("; ")
            }
        );
        results.push(c);
    }
    let md = report(&results, timings);
    let summary = out.join("summary.md");
    std::fs::write(&summary, &md).expect("summary");
    println!("{}", summary.display());
    let failed = results.iter().filter(|c| !c.failures.is_empty()).count();
    assert_eq!(
        failed,
        0,
        "{failed} areas out of bounds, see {}",
        summary.display()
    );
}
