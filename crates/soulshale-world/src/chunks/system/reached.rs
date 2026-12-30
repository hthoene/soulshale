//! What the chunks reached, one byte each in tiles: a check of a step compares the whole square
//! of chunks it needs (up to 17×17) at once, instead of looking up every chunk.
//!
//! The map only knows less than the chunks do, never more: a chunk it does not know, or knows at a
//! lower status, is looked up as before ([`super::check`]). So a chunk has to be forgotten when it
//! unloads ([`Reached::forget`]), as its status never falls while it is loaded, and nothing breaks
//! if a status is noted late.

use soulshale_base::hash::FxHashMap;
use soulshale_base::{ChunkPos, jcast};
use soulshale_chunk::{ChunkStatus, ProtoChunk};

/// The widest square a step needs.
const MAX_SIDE: usize = 17;
/// Chunks along a tile: a square of [`MAX_SIDE`] lies in at most four tiles.
const TILE: usize = 32;
const TILE_BITS: u32 = TILE.trailing_zeros();
/// Set beside the status of a chunk without structure starts ([`ProtoChunk::without_starts`]).
const WITHOUT_STARTS: u8 = 0x80;

/// The bytes of a square of chunks, row by row (z, then x).
pub(super) type Square = [u8; MAX_SIDE * MAX_SIDE];

/// A square of which nothing is known.
pub(super) const NOTHING: Square = [0; MAX_SIDE * MAX_SIDE];

struct Tile {
    cells: [u8; TILE * TILE],
    known: u16,
}

/// The status the chunks of a world reached, as far as it was noted.
#[derive(Default)]
pub(super) struct Reached {
    tiles: FxHashMap<ChunkPos, Box<Tile>>,
}

/// The tile of a chunk and its place in it.
#[inline]
fn place(pos: ChunkPos) -> (ChunkPos, usize) {
    let low = |c: i32| jcast::index(c & (jcast::len(TILE) - 1));
    let tile = ChunkPos::new(pos.x >> TILE_BITS, pos.z >> TILE_BITS);
    (tile, low(pos.z) * TILE + low(pos.x))
}

/// The byte of a status; 0 is a chunk not known.
#[inline]
#[allow(clippy::cast_possible_truncation, reason = "there are ten statuses")]
const fn byte(status: ChunkStatus) -> u8 {
    status.index() as u8 + 1
}

/// Whether a chunk with this byte has no structure starts.
#[inline]
pub(super) const fn without_starts(cell: u8) -> bool {
    cell & WITHOUT_STARTS != 0
}

impl Reached {
    /// Notes the status of a loaded chunk.
    pub(super) fn note(&mut self, chunk: &ProtoChunk) {
        let (tile, at) = place(chunk.pos);
        let flag = if chunk.without_starts {
            WITHOUT_STARTS
        } else {
            0
        };
        let tile = self.tiles.entry(tile).or_insert_with(|| {
            Box::new(Tile {
                cells: [0; TILE * TILE],
                known: 0,
            })
        });
        if let Some(cell) = tile.cells.get_mut(at) {
            tile.known += u16::from(*cell == 0);
            *cell = byte(chunk.status) | flag;
        }
    }

    /// Forgets a chunk that unloads.
    pub(super) fn forget(&mut self, pos: ChunkPos) {
        let (at, cell) = place(pos);
        let Some(tile) = self.tiles.get_mut(&at) else {
            return;
        };
        if let Some(cell) = tile.cells.get_mut(cell)
            && std::mem::take(cell) != 0
        {
            tile.known -= 1;
            if tile.known == 0 {
                self.tiles.remove(&at);
            }
        }
    }

    /// The bytes of the chunks from `min`, `width` along x and `depth` along z, into `out` row by
    /// row (0: not known).
    pub(super) fn copy(&self, min: ChunkPos, width: usize, depth: usize, out: &mut [u8]) {
        let mut row = 0;
        while row < depth {
            let z = min.z + jcast::len(row);
            let rows = (TILE - place(ChunkPos::new(0, z)).1 / TILE).min(depth - row);
            let mut column = 0;
            while column < width {
                let (tile, at) = place(ChunkPos::new(min.x + jcast::len(column), z));
                let columns = (TILE - at % TILE).min(width - column);
                let cells = self.tiles.get(&tile).map(|tile| &tile.cells);
                for r in 0..rows {
                    let to = (row + r) * width + column;
                    let Some(to) = out.get_mut(to..to + columns) else {
                        continue;
                    };
                    let from = at + r * TILE;
                    match cells.and_then(|cells| cells.get(from..from + columns)) {
                        Some(from) => to.copy_from_slice(from),
                        None => to.fill(0),
                    }
                }
                column += columns;
            }
            row += rows;
        }
    }

    /// Frees spare room.
    pub(super) fn shrink_to_fit(&mut self) {
        self.tiles.shrink_to_fit();
    }
}

/// Whether `cell` shows at least the status of `need` ([`Needs`]).
#[inline]
pub(super) const fn is_ready(cell: u8, need: u8) -> bool {
    (cell & !WITHOUT_STARTS) >= need
}

/// The status a chunk known by this byte reached at least.
pub(super) fn shows(cell: u8) -> ChunkStatus {
    let index = usize::from((cell & !WITHOUT_STARTS).saturating_sub(1));
    ChunkStatus::ALL[index]
}

/// The byte every chunk of the square around a chunk must have for each step, 0 for none (the
/// chunk itself).
pub(super) struct Needs(Box<[Square; ChunkStatus::ALL.len()]>);

impl Default for Needs {
    fn default() -> Self {
        let mut needs = Box::new([NOTHING; ChunkStatus::ALL.len()]);
        for (status, square) in ChunkStatus::ALL.into_iter().zip(needs.iter_mut()) {
            let radius = status.requirement_radius();
            let side = 2 * radius + 1;
            for (i, need) in (0..side * side).zip(square.iter_mut()) {
                let distance = (i % side).abs_diff(radius).max((i / side).abs_diff(radius));
                if distance > 0 {
                    *need = status.direct_requirement_at(distance).map_or(0, byte);
                }
            }
        }
        Needs(needs)
    }
}

impl Needs {
    /// What the step to `status` needs around the chunk, row by row.
    #[inline]
    pub(super) fn of(&self, status: ChunkStatus) -> &Square {
        &self.0[status.index()]
    }
}

/// Whether every chunk is ready.
#[inline]
pub(super) fn all_ready(cells: &[u8], needs: &[u8]) -> bool {
    let mut missing = false;
    for (&cell, &need) in cells.iter().zip(needs) {
        missing |= !is_ready(cell, need);
    }
    !missing
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Squares across tiles, also at negative positions, show each chunk at its place and no
    /// other; a chunk that unloaded is not known any more.
    #[test]
    fn squares_across_tiles_show_each_chunk_at_its_place() {
        soulshale_chunk::facts::install_vanilla(&[], &[], 1);
        let info = soulshale_chunk::slots::WorldInfo {
            dimension: "minecraft:overworld".to_owned(),
            dir: std::env::temp_dir(),
            min_y: 0,
            height: 16,
            seed: 0,
            has_sky_light: true,
            biomes: std::sync::Arc::from(["minecraft:plains".to_owned()]),
            default_biome: 0,
            air: 0,
        };
        for corner in [ChunkPos::new(0, 0), ChunkPos::new(-32, 64)] {
            let mut reached = Reached::default();
            let min = ChunkPos::new(corner.x - 20, corner.z - 9);
            let (width, depth) = (40, 17);
            let noted: Vec<ChunkPos> = (0..width * depth)
                .step_by(7)
                .map(|i| {
                    let (x, z) = (jcast::len(i % width), jcast::len(i / width));
                    ChunkPos::new(min.x + x, min.z + z)
                })
                .collect();
            for (i, &pos) in noted.iter().enumerate() {
                let mut chunk = ProtoChunk::empty(pos, &info);
                chunk.status = ChunkStatus::ALL[i % ChunkStatus::ALL.len()];
                chunk.without_starts = i % 3 == 0;
                reached.note(&chunk);
            }
            let mut out = vec![0xff; width * depth];
            reached.copy(min, width, depth, &mut out);
            for (i, &cell) in out.iter().enumerate() {
                assert_eq!(cell != 0, i % 7 == 0, "cell {i}");
                if cell != 0 {
                    let n = i / 7;
                    assert_eq!(shows(cell), ChunkStatus::ALL[n % ChunkStatus::ALL.len()]);
                    assert_eq!(without_starts(cell), n % 3 == 0);
                }
            }
            for pos in noted {
                reached.forget(pos);
                reached.forget(pos);
            }
            assert!(reached.tiles.is_empty());
        }
    }
}
