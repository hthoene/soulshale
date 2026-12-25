//! The world heights the stored chunks of a dimension need.
//!
//! An Anvil chunk loads with any height, but its sections outside of it are dropped, as in
//! Vanilla; a chunk of the own format loads only with the height it was stored with. Before a
//! dimension gets another height, [`StoredHeights`] tells whether its chunks survive that.

use soulshale_platform::fs;
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use soulshale_nbt::{Compound, Tag};

use crate::compression::{Compression, record_budget, zstd_decompress};
use crate::format::{WorldFormat, region_files};
use crate::region::RegionFile;
use crate::service::OpenFile;

/// The build limits of a dimension type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Bounds {
    pub min_y: i32,
    pub height: u32,
}

impl Bounds {
    /// Its sections, the last one exclusive.
    fn sections(self) -> (i64, i64) {
        let min = i64::from(self.min_y).div_euclid(16);
        (min, min.saturating_add(i64::from(self.height / 16)))
    }
}

/// What the stored chunks of a dimension need.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StoredHeights {
    /// The lowest and highest section of Anvil chunks with a block other than air.
    blocks: Option<(i64, i64)>,
    /// The first section and the number of sections of own-format chunks.
    own: BTreeSet<(i32, u16)>,
}

impl StoredHeights {
    /// Reads every chunk of the dimension folder `dir` (nothing is written). Chunks that cannot
    /// be read are left out: they do not load with any height.
    pub fn read(dir: &Path) -> io::Result<StoredHeights> {
        let folder = dir.join("region");
        let mut files = Vec::new();
        for format in [WorldFormat::Anvil, WorldFormat::Soulshale] {
            let found = region_files(&folder, format)?;
            files.extend(found.into_iter().map(|(path, at)| (format, path, at)));
        }
        let threads = soulshale_platform::thread::cores()
            .map_or(1, usize::from)
            .min(files.len());
        let next = AtomicUsize::new(0);
        let all = Mutex::new(StoredHeights::default());
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| {
                    let mut heights = StoredHeights::default();
                    while let Some((format, path, at)) =
                        files.get(next.fetch_add(1, Ordering::Relaxed))
                    {
                        if let Err(e) = heights.add_file(*format, path, *at) {
                            log::warn!("{}: {e}", path.display());
                        }
                    }
                    all.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .merge(heights);
                });
            }
        });
        Ok(all.into_inner().unwrap_or_else(PoisonError::into_inner))
    }

    /// Whether every chunk loads whole with these build limits.
    pub fn fit(&self, bounds: Bounds) -> bool {
        let (min, end) = bounds.sections();
        self.blocks
            .is_none_or(|(low, high)| low >= min && high < end)
            && self.own.iter().all(|&(first, count)| {
                i64::from(first) == min && u32::from(count) == bounds.height / 16
            })
    }

    fn merge(&mut self, other: StoredHeights) {
        for y in other.blocks.into_iter().flat_map(|(a, b)| [a, b]) {
            self.add_section(y);
        }
        self.own.extend(other.own);
    }

    fn add_section(&mut self, y: i64) {
        let (low, high) = self.blocks.unwrap_or((y, y));
        self.blocks = Some((low.min(y), high.max(y)));
    }

    fn add_file(&mut self, format: WorldFormat, path: &Path, at: (i32, i32)) -> io::Result<()> {
        let file = match format {
            WorldFormat::Anvil => {
                RegionFile::open_read_only(path)?.map(|f| OpenFile::Anvil(Box::new(f)))
            }
            WorldFormat::Soulshale => OpenFile::open(format, path, false)?,
        };
        let Some(file) = file else {
            return Ok(());
        };
        let slots: Vec<usize> = (0..1024).collect();
        let mut records = Vec::new();
        // A row at a time: the records of a whole region can take tens of megabytes.
        for row in slots.chunks(32) {
            records.clear();
            file.read_many(at, row, &[], &mut records);
            for record in records.drain(..) {
                let Ok(Some(record)) = record.record else {
                    continue;
                };
                match format {
                    WorldFormat::Anvil => {
                        if let Some(chunk) = anvil_chunk(&record) {
                            self.add_anvil(&chunk);
                        }
                    }
                    WorldFormat::Soulshale => self.own.extend(
                        zstd_decompress(&record)
                            .ok()
                            .and_then(|raw| crate::own_codec::stored_sections(&raw)),
                    ),
                }
            }
        }
        Ok(())
    }

    fn add_anvil(&mut self, chunk: &Compound) {
        let Some(Tag::List(sections)) = chunk.get("sections") else {
            return;
        };
        for section in sections.0.iter().filter_map(Tag::as_compound) {
            if let Some(y) = section.get("Y").and_then(Tag::as_i64)
                && has_blocks(section)
            {
                self.add_section(y);
            }
        }
    }
}

fn anvil_chunk(record: &[u8]) -> Option<Compound> {
    let (&id, data) = record.split_first()?;
    let nbt = Compression::from_id(id)?.decompress(data).ok()?;
    let mut budget = record_budget(&nbt).ok()?;
    soulshale_nbt::read::read_named(&mut nbt.as_slice(), &mut budget).ok()
}

/// Whether a section has a block other than air.
fn has_blocks(section: &Compound) -> bool {
    let palette = section
        .get("block_states")
        .and_then(Tag::as_compound)
        .and_then(|states| states.get("palette"));
    let Some(Tag::List(palette)) = palette else {
        return false;
    };
    palette.0.iter().any(|state| {
        let name = match state {
            Tag::Compound(state) => state.get("Name").and_then(Tag::as_str),
            other => other.as_str(),
        };
        !matches!(
            name,
            Some("minecraft:air" | "minecraft:cave_air" | "minecraft:void_air")
        )
    })
}

/// The file in a dimension folder that says which build limits its chunks were checked for.
fn checked_path(dir: &Path) -> PathBuf {
    dir.join("data").join("soulshale-checked-height.txt")
}

fn checked_text(bounds: Bounds) -> String {
    format!("{} {}\n", bounds.min_y, bounds.height)
}

/// Whether the chunks of `dir` were found to fit `bounds` before ([`set_checked`]): since then
/// the dimension only ran with them.
pub fn is_checked(dir: &Path, bounds: Bounds) -> bool {
    fs::read_to_string(checked_path(dir)).is_ok_and(|text| text == checked_text(bounds))
}

/// Records that the chunks of `dir` fit `bounds`, so that a later start need not read them all.
pub fn set_checked(dir: &Path, bounds: Bounds) -> io::Result<()> {
    let path = checked_path(dir);
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    crate::files::write_atomic(&path, checked_text(bounds).as_bytes(), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk_nbt::tests::{codec, golden};
    use soulshale_chunk::slots::ChunkCodec;

    #[test]
    fn own_format_chunks_fit_only_their_own_height() {
        let dir = std::env::temp_dir().join(format!("soulshale-heights-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("region")).unwrap();
        let chunks = golden();
        let anvil = codec(&chunks);
        let (pos, _, root) = &chunks[0];
        let chunk = anvil.read(*pos, root).unwrap();
        let info = anvil.info();
        let (meta, record) = crate::OwnCodec::new(info, 3).encode(&chunk).unwrap();
        let (x, z) = pos.region();
        let path = dir.join(format!("region/r.{x}.{z}.swr"));
        let mut file = OpenFile::open(WorldFormat::Soulshale, &path, true)
            .unwrap()
            .unwrap();
        file.write(*pos, meta, &record).unwrap();
        let OpenFile::Own(mut file) = file else {
            unreachable!("an own-format file")
        };
        file.flush(true).unwrap();
        let stored = StoredHeights::read(&dir).unwrap();
        let (min_y, height) = (info.min_y, info.height);
        assert!(stored.fit(Bounds { min_y, height }));
        let taller = height + 16;
        assert!(!stored.fit(Bounds {
            min_y,
            height: taller
        }));
        fs::remove_dir_all(dir).unwrap();
    }
}
