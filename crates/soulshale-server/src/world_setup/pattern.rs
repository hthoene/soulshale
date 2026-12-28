//! The generator `pattern` of plugins' new worlds: a cell of block columns that repeats in all
//! directions (plots and roads).
//!
//! Its description, the `generator_settings` it was created with, is kept in a file of its own
//! ([`FILE`]) in the world's folder, so the world needs no plugin afterwards. The world's record in
//! `level.dat` names the engine [`ENGINE`]: a server that does not know it refuses the world. For
//! Vanilla, `world_gen_settings.dat` names a void world.

use std::collections::BTreeMap;
use std::io::{self, Read as _, Write as _};
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use soulshale_chunk::slots::{Apart, ChunkGenerator, ChunkGeneratorProvider, Neighbours};
use soulshale_chunk::{
    BiomeId, BlockBiomes, BlockStateId, ChunkStatus, PalettedContainer, ProtoChunk, Section,
    WorldInfo,
};
use soulshale_data::names;
use soulshale_data::registry::qualify;
use soulshale_plugin_bridge::parse_state;
use soulshale_storage::files;
use soulshale_storage::level_dat::{GeneratorRecord, LevelData};

use super::flat_settings::{MAX_OWN, Y_SIZE, shortened};

/// The name plugins give the generator.
pub(crate) const NAME: &str = "pattern";

/// [`GeneratorRecord::engine`] of a world of this generator. No value of `generation.engine`.
pub(crate) const ENGINE: &str = "pattern";

/// The description in the world's folder: gzip, whose checksum tells a damaged file, of the JSON
/// of [`Saved`].
pub(crate) const FILE: &str = "soulshale-pattern.json.gz";

/// The most blocks a cell has along X and along Z.
const MAX_SIZE: u32 = 1024;

/// The most different columns: as many as [`Pattern::cell`] can tell apart.
const MAX_COLUMNS: usize = 1 << 16;

/// The most the weights of a mixture make together.
const MAX_WEIGHT: u32 = 1_000_000;

/// The largest description read from a file, in bytes: the settings and what [`Saved`] adds.
const MAX_SAVED: u64 = MAX_OWN as u64 + 1024;

/// The settings as a plugin writes them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Description {
    /// The blocks of a cell along X and Z.
    size: [u32; 2],
    /// The block, X and Z, where a cell begins.
    #[serde(default)]
    offset: [i32; 2],
    columns: Vec<ColumnText>,
    /// Along Z.
    rows: Vec<RowText>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ColumnText {
    biome: Option<String>,
    /// From the bottom of the world up.
    layers: Vec<LayerText>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LayerText {
    block: Option<String>,
    /// Instead of `block`: blocks with their weights.
    mix: Option<Vec<(String, u32)>>,
    /// Of `mix`.
    seed: Option<i64>,
    height: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RowText {
    /// How many blocks along Z are the same.
    #[serde(default = "once")]
    repeat: u32,
    /// Along X: how many blocks have which column.
    columns: Vec<(u32, usize)>,
}

fn once() -> u32 {
    1
}

/// The contents of [`FILE`].
#[derive(Deserialize)]
struct Saved {
    /// The Minecraft data version whose names the pattern has.
    #[serde(rename = "data_version")]
    _data_version: u32,
    pattern: Description,
}

/// Blocks of which a hash of the position picks one. The format of the pattern documents the hash
/// (`docs/plugins-worlds.md`): it must never change, the old chunks would not fit the new ones.
#[derive(Debug, PartialEq)]
struct Mix {
    /// The hash of the seed.
    seed: u64,
    /// Each block state with the weights up to its own.
    blocks: Vec<(u32, BlockStateId)>,
}

/// `SplitMix64`'s step for the state `value`.
const fn scramble(value: u64) -> u64 {
    let value = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

impl Mix {
    /// The hash of the column `x`, `z` of the world.
    fn column(&self, x: i64, z: i64) -> u64 {
        scramble(scramble(self.seed ^ x.cast_unsigned()) ^ z.cast_unsigned())
    }

    /// The block at the height `y` of the world in a [`Mix::column`].
    fn block(&self, column: u64, y: i32) -> BlockStateId {
        let hash = scramble(column ^ i64::from(y).cast_unsigned());
        let total = self.blocks.last().map_or(0, |&(end, _)| end);
        let place = ((hash >> 32) * u64::from(total)) >> 32;
        let index = self
            .blocks
            .partition_point(|&(end, _)| u64::from(end) <= place);
        self.blocks[index].1
    }
}

/// What a layer is made of.
#[derive(Debug, PartialEq)]
enum Fill {
    Block(BlockStateId),
    Mix(Box<Mix>),
}

/// One column of blocks.
#[derive(Debug, PartialEq)]
struct Column {
    biome: BiomeId,
    /// From the bottom of the world up, each with the row above its last one.
    layers: Vec<(usize, Fill)>,
}

impl Column {
    fn height(&self) -> usize {
        self.layers.last().map_or(0, |(end, _)| *end)
    }
}

/// A checked description.
#[derive(Debug, PartialEq)]
pub(crate) struct Pattern {
    size: [usize; 2],
    offset: [i32; 2],
    columns: Vec<Column>,
    /// The column at each block of the cell, X fastest.
    cell: Vec<u16>,
}

impl Pattern {
    /// The settings `raw` of a new world whose data packs have the `biomes`. The first mistake in
    /// them is the error.
    pub(crate) fn parse(raw: &str, biomes: &[String]) -> Result<Self, String> {
        let parsed = if raw.len() > MAX_OWN {
            Err(format!("longer than {MAX_OWN} bytes"))
        } else if raw.trim().is_empty() {
            Err(format!("the generator {NAME} needs a description"))
        } else {
            serde_json::from_str(raw)
                .map_err(|e| e.to_string())
                .and_then(|description| Self::new(description, biomes))
        };
        parsed.map_err(|why| shortened(format!("generator-settings: {why}")))
    }

    fn new(description: Description, biomes: &[String]) -> Result<Self, String> {
        let Description {
            size,
            offset,
            columns,
            rows,
        } = description;
        if size.iter().any(|&blocks| !(1..=MAX_SIZE).contains(&blocks)) {
            return Err(format!("size {size:?}: each has to be 1 to {MAX_SIZE}"));
        }
        if columns.len() > MAX_COLUMNS {
            return Err(format!("more than {MAX_COLUMNS} columns"));
        }
        let columns: Vec<Column> = (columns.iter().enumerate())
            .map(|(i, column)| {
                Self::column(column, biomes).map_err(|why| format!("column {i}: {why}"))
            })
            .collect::<Result<_, _>>()?;
        let [width, depth] = size.map(|blocks| blocks as usize);
        let mut cell = Vec::with_capacity(width * depth);
        for (i, row) in rows.iter().enumerate() {
            let line = Self::row(row, columns.len()).map_err(|why| format!("row {i}: {why}"))?;
            if line.len() != width {
                return Err(format!(
                    "row {i}: its columns make {} blocks, the size is {width}",
                    line.len()
                ));
            }
            let repeat = row.repeat as usize;
            if repeat == 0 {
                return Err(format!("row {i}: repeat is 0"));
            }
            if repeat > depth - cell.len() / width {
                return Err(format!("the rows make more than {depth} blocks, the size"));
            }
            for _ in 0..repeat {
                cell.extend_from_slice(&line);
            }
        }
        if cell.len() != width * depth {
            return Err(format!(
                "the rows make {} blocks, the size is {depth}",
                cell.len() / width
            ));
        }
        Ok(Self {
            size: [width, depth],
            offset,
            columns,
            cell,
        })
    }

    fn column(column: &ColumnText, biomes: &[String]) -> Result<Column, String> {
        let biome = (column.biome.as_deref()).unwrap_or(names::worldgen::biome::PLAINS);
        let id = qualify(biome);
        let biome = biomes
            .iter()
            .position(|known| *known == *id)
            .and_then(|i| BiomeId::try_from(i).ok())
            .ok_or_else(|| format!("unknown biome {biome:?}"))?;
        let mut layers = Vec::with_capacity(column.layers.len());
        let mut end = 0;
        for (i, layer) in column.layers.iter().enumerate() {
            let fill = Self::fill(layer).map_err(|why| format!("layer {i}: {why}"))?;
            end += u64::from(layer.height);
            if end > Y_SIZE {
                return Err(format!("more than {Y_SIZE} blocks high"));
            }
            layers.push((usize::try_from(end).unwrap_or(usize::MAX), fill));
        }
        Ok(Column { biome, layers })
    }

    fn fill(layer: &LayerText) -> Result<Fill, String> {
        let mix = match (&layer.block, &layer.mix) {
            (Some(_), None) if layer.seed.is_some() => {
                return Err("a seed without a mix".to_owned());
            }
            (Some(block), None) => return Self::state(block).map(Fill::Block),
            (None, Some(mix)) => mix,
            _ => return Err("needs either a block or a mix".to_owned()),
        };
        let mut end = 0_u32;
        let mut blocks = Vec::with_capacity(mix.len());
        for (block, weight) in mix {
            let state = Self::state(block)?;
            if *weight == 0 {
                return Err(format!("the weight of {block:?} is 0"));
            }
            end = end.saturating_add(*weight);
            blocks.push((end, state));
        }
        if !(1..=MAX_WEIGHT).contains(&end) {
            return Err(format!(
                "the weights of a mix have to make 1 to {MAX_WEIGHT} together"
            ));
        }
        let seed = scramble(layer.seed.unwrap_or_default().cast_unsigned());
        Ok(Fill::Mix(Box::new(Mix { seed, blocks })))
    }

    fn state(block: &str) -> Result<BlockStateId, String> {
        let state = parse_state(block).ok_or_else(|| format!("unknown block state {block:?}"))?;
        if state.block().info().block_entity != u16::MAX {
            return Err(format!(
                "{block:?} has data of its own (a block entity), which a pattern cannot give it"
            ));
        }
        Ok(state.0)
    }

    /// The columns of one row along X, at most one more than the largest cell has.
    fn row(row: &RowText, columns: usize) -> Result<Vec<u16>, String> {
        let mut line = Vec::new();
        for &(count, column) in &row.columns {
            if count == 0 {
                return Err(format!("0 blocks of column {column}"));
            }
            let id = u16::try_from(column).ok().filter(|_| column < columns);
            let id = id.ok_or_else(|| {
                format!("there is no column {column}, the first of the {columns} is 0")
            })?;
            let count = count.min(MAX_SIZE + 1) as usize;
            line.extend(std::iter::repeat_n(id, count));
            if line.len() > MAX_SIZE as usize {
                return Err(format!("more than {MAX_SIZE} blocks"));
            }
        }
        Ok(line)
    }

    /// The number of the column at the block `x`, `z` of the world.
    fn at(&self, x: i64, z: i64) -> u16 {
        let inner = |block: i64, axis: usize| {
            let from = block - i64::from(self.offset[axis]);
            let size = i64::try_from(self.size[axis]).unwrap_or(1);
            usize::try_from(from.rem_euclid(size)).unwrap_or_default()
        };
        self.cell[inner(z, 1) * self.size[0] + inner(x, 0)]
    }

    /// The columns of the chunk `pos`, those that differ and which of them each block has
    /// (`x + z * 16`).
    fn of_chunk(&self, pos: soulshale_base::ChunkPos) -> (Vec<&Column>, [usize; 256]) {
        let mut used = Vec::new();
        let mut found = BTreeMap::new();
        let (from_x, from_z) = (i64::from(pos.x) * 16, i64::from(pos.z) * 16);
        let mut blocks = [0; 256];
        for (block, (z, x)) in blocks
            .iter_mut()
            .zip((0..16).flat_map(|z| (0..16).map(move |x| (z, x))))
        {
            let id = self.at(from_x + x, from_z + z);
            *block = *found.entry(id).or_insert_with(|| {
                used.push(&self.columns[usize::from(id)]);
                used.len() - 1
            });
        }
        (used, blocks)
    }

    /// Writes the biomes of the chunk, each column its own.
    fn write_biomes(&self, proto: &mut ProtoChunk) {
        let (used, blocks) = self.of_chunk(proto.pos);
        let layer = blocks.map(|column| used[column].biome);
        let biomes = if layer.iter().all(|biome| *biome == layer[0]) {
            PalettedContainer::<BlockBiomes>::new(layer[0])
        } else {
            PalettedContainer::from_values(&layer.repeat(16))
        };
        for index in 0..proto.chunk.section_count() {
            *proto.chunk.section_mut(index).biomes_mut() = biomes.clone();
        }
    }

    /// Writes the blocks of the chunk, whose sections are empty.
    fn write_blocks(&self, proto: &mut ProtoChunk, air: BlockStateId) {
        let pos = proto.pos;
        let (used, blocks) = self.of_chunk(pos);
        let height = used.iter().map(|c| c.height()).max().unwrap_or_default();
        // How many layers of each column end below the section.
        let mut done = vec![0; used.len()];
        let mut states = vec![[air; 16]; used.len()];
        // The mixtures in the section: the column, the row and what is mixed.
        let mut mixed: Vec<(usize, usize, &Mix)> = Vec::new();
        let sections = height.div_ceil(16).min(proto.chunk.section_count());
        let mut from_y = proto.chunk.min_y();
        for index in 0..sections {
            mixed.clear();
            for (id, column) in used.iter().enumerate() {
                let done = &mut done[id];
                for (row, state) in states[id].iter_mut().enumerate() {
                    let y = index * 16 + row;
                    while (column.layers.get(*done)).is_some_and(|(end, _)| *end <= y) {
                        *done += 1;
                    }
                    *state = match column.layers.get(*done) {
                        None => air,
                        Some((_, Fill::Block(state))) => *state,
                        Some((_, Fill::Mix(mix))) => {
                            mixed.push((id, row, mix));
                            air
                        }
                    };
                }
            }
            let section = proto.chunk.section_mut(index);
            let biomes = section.biomes().clone();
            *section = if mixed.is_empty() {
                Section::from_columns(|block| &states[blocks[block]], biomes)
            } else {
                let states = mix_section((pos, from_y), &blocks, &states, &mixed);
                Section::from_columns(|block| &states[block], biomes)
            };
            from_y += 16;
        }
        proto.chunk.prime_heightmaps();
    }
}

/// The states of the 256 block columns of the section from the height `from_y` in the chunk `pos`:
/// those of the pattern's columns, `states`, with the blocks of the `mixed` rows.
fn mix_section(
    (pos, from_y): (soulshale_base::ChunkPos, i32),
    blocks: &[usize; 256],
    states: &[[BlockStateId; 16]],
    mixed: &[(usize, usize, &Mix)],
) -> Vec<[BlockStateId; 16]> {
    let mut out: Vec<_> = blocks.iter().map(|&id| states[id]).collect();
    let (from_x, from_z) = (i64::from(pos.x) * 16, i64::from(pos.z) * 16);
    let places = (0..16).flat_map(|z| (0..16).map(move |x| (from_x + x, from_z + z)));
    for ((states, &id), (x, z)) in out.iter_mut().zip(blocks).zip(places) {
        // The rows of a column are beside each other in the list, as those of a layer are.
        let first = mixed.partition_point(|&(of, ..)| of < id);
        let mut last: Option<(&Mix, u64)> = None;
        for &(_, row, mix) in mixed[first..].iter().take_while(|&&(of, ..)| of == id) {
            let column = match last {
                Some((before, column)) if std::ptr::eq(before, mix) => column,
                _ => mix.column(x, z),
            };
            last = Some((mix, column));
            let y = from_y.wrapping_add(i32::try_from(row).unwrap_or_default());
            states[row] = mix.block(column, y);
        }
    }
    out
}

/// Makes the chunks of a world of a [`Pattern`].
#[derive(Clone, Debug)]
struct PatternGenerator {
    world: WorldInfo,
    pattern: Arc<Pattern>,
}

impl ChunkGenerator for PatternGenerator {
    fn new_chunk(&self, pos: soulshale_base::ChunkPos) -> ProtoChunk {
        ProtoChunk::empty(pos, &self.world)
    }

    fn generate(&self, status: ChunkStatus, targets: &mut [ProtoChunk], _: &mut Neighbours<'_>) {
        for target in targets {
            match status {
                ChunkStatus::Biomes => self.pattern.write_biomes(target),
                ChunkStatus::Terrain => self.pattern.write_blocks(target, self.world.air),
                _ => {}
            }
        }
    }

    fn spawns_original_mobs(&self) -> bool {
        false
    }

    fn chunks_stand_alone(&self) -> bool {
        true
    }

    /// The same columns whatever the seed.
    fn detached(&self, _apart: &Apart<'_>) -> Result<Arc<dyn ChunkGenerator>, &'static str> {
        Ok(Arc::new(self.clone()))
    }
}

/// The [`ChunkGeneratorProvider`] of one world of a pattern.
pub(crate) struct Provider(Arc<Pattern>);

impl ChunkGeneratorProvider for Provider {
    fn create(&self, world: &WorldInfo) -> Result<Arc<dyn ChunkGenerator>, String> {
        Ok(Arc::new(PatternGenerator {
            world: world.clone(),
            pattern: Arc::clone(&self.0),
        }))
    }
}

/// What makes the chunks of a world with the choice `record` whose files keep `kept`; `None` when
/// that is no pattern.
pub(crate) fn provider(
    record: &GeneratorRecord,
    kept: Option<&Arc<Pattern>>,
) -> Result<Option<Provider>, String> {
    is_record(record)
        .then(|| {
            let kept = kept.ok_or("the description of its pattern was not read")?;
            Ok(Provider(Arc::clone(kept)))
        })
        .transpose()
}

/// The record of a world of a pattern.
pub(crate) fn record() -> GeneratorRecord {
    GeneratorRecord {
        engine: ENGINE.to_owned(),
        ..GeneratorRecord::default()
    }
}

/// Whether `record` is the one of a world of a pattern.
pub(crate) fn is_record(record: &GeneratorRecord) -> bool {
    record.engine == ENGINE && record.generator.is_empty()
}

/// Keeps the checked settings `raw` in the folder of a new world, on the disk when it returns.
pub(crate) fn save(folder: &Path, raw: &str) -> io::Result<()> {
    let version = soulshale_data::version::DATA_VERSION;
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    write!(
        gzip,
        "{{\"data_version\":{version},\"pattern\":{}}}",
        raw.trim()
    )?;
    let path = folder.join(FILE);
    files::write_atomic(&path, &gzip.finish()?, false)?;
    files::sync_parent(&path)
}

/// Removes what an attempt to create a world of a pattern left in the folder of another new world.
pub(crate) fn forget(folder: &Path) -> io::Result<()> {
    match soulshale_platform::fs::remove_file(folder.join(FILE)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Gives the world in `to` the description of the one in `from`.
pub(crate) fn copy(from: &Path, to: &Path) -> io::Result<()> {
    let at = |e: io::Error| io::Error::new(e.kind(), format!("{FILE}: {e}"));
    let bytes = files::read_limited(&from.join(FILE), MAX_SAVED).map_err(at)?;
    files::write_atomic(&to.join(FILE), &bytes, false).map_err(at)
}

/// The pattern kept in the world folder `folder`; writes nothing.
pub(crate) fn load(folder: &Path, biomes: &[String]) -> Result<Arc<Pattern>, String> {
    let read = || -> Result<Pattern, String> {
        let bytes = files::read_limited(&folder.join(FILE), MAX_SAVED).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                "it is missing".to_owned()
            } else {
                e.to_string()
            }
        })?;
        let mut text = String::new();
        flate2::read::GzDecoder::new(&*bytes)
            .take(MAX_SAVED)
            .read_to_string(&mut text)
            .map_err(|e| format!("it is damaged ({e})"))?;
        let saved: Saved =
            serde_json::from_str(&text).map_err(|e| format!("it is damaged ({e})"))?;
        Pattern::new(saved.pattern, biomes)
    };
    read().map(Arc::new).map_err(|why| {
        shortened(format!(
            "the description of its pattern, {FILE} in its folder, cannot be used: {why}. \
             Put the file back from a backup; the world is not generated with another generator"
        ))
    })
}

/// The pattern of the saved world in `folder` with the dimension `key`, stored under the key
/// `files`; `None` for a world of another generator. Writes nothing.
///
/// A world whose creation stopped before its record was stored has the file already.
pub(crate) fn of_saved(
    folder: &Path,
    (key, files): (&str, &str),
    biomes: &[String],
) -> Result<Option<Arc<Pattern>>, String> {
    // A `level.dat` that cannot be read is told by who opens the world.
    let level = LevelData::read(folder).ok().flatten();
    let has = match level.and_then(|l| crate::worlds::stored_generator(&l, key, files)) {
        Some(record) => is_record(&record),
        None => folder.join(FILE).is_file(),
    };
    has.then(|| load(folder, biomes)).transpose()
}

#[cfg(test)]
#[path = "pattern_tests.rs"]
mod tests;
