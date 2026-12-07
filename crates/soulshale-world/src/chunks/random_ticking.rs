//! The random tick phase's check of a tile's chunks ([`Chunks::random_ticking_of`]).

use std::sync::Arc;

use soulshale_base::ChunkPos;
use soulshale_chunk::ProtoChunk;

use super::{BLOCK_TICKING_LEVEL, Chunks, Holder};

impl Chunks {
    /// The chunks of `chunks` that tick randomly ([`Self::is_random_ticking`]), in their
    /// order, each with its full chunk ([`Self::chunk`]). For chunks close to each other (one
    /// tile): every holder is looked up once, not once per neighbour.
    pub fn random_ticking_of<'a>(
        &'a self,
        chunks: &[ChunkPos],
        out: &mut Vec<(ChunkPos, Option<&'a Arc<ProtoChunk>>)>,
    ) {
        let (Some(min_x), Some(max_x)) = (
            chunks.iter().map(|c| c.x).min(),
            chunks.iter().map(|c| c.x).max(),
        ) else {
            return;
        };
        let min_z = chunks.iter().map(|c| c.z).min().unwrap_or(0);
        let max_z = chunks.iter().map(|c| c.z).max().unwrap_or(0);
        // The box around the chunks and their neighbours; fullness per cell: 0 not looked up
        // yet, 1 full, 2 not full.
        let width = usize::try_from(i64::from(max_x) - i64::from(min_x) + 3).unwrap_or(usize::MAX);
        let depth = usize::try_from(i64::from(max_z) - i64::from(min_z) + 3).unwrap_or(usize::MAX);
        if width.saturating_mul(depth) > 1 << 16 {
            out.extend(
                chunks
                    .iter()
                    .filter(|&&c| self.is_ticking_chunk(c))
                    .map(|&c| (c, self.chunk(c))),
            );
            return;
        }
        let mut full = vec![0u8; width * depth];
        let cell = |pos: ChunkPos| {
            usize::try_from(pos.z - min_z + 1).unwrap_or(0) * width
                + usize::try_from(pos.x - min_x + 1).unwrap_or(0)
        };
        for &pos in chunks {
            let holder = self.holders.get(&pos);
            let is_full = holder.is_some_and(Holder::is_full);
            full[cell(pos)] = if is_full { 1 } else { 2 };
            if !holder.is_some_and(|h| h.level <= BLOCK_TICKING_LEVEL && is_full) {
                continue;
            }
            let neighbours_full = (-1..=1).all(|dz| {
                (-1..=1).all(|dx| {
                    let next = ChunkPos::new(pos.x + dx, pos.z + dz);
                    let at = cell(next);
                    if full[at] == 0 {
                        full[at] = if self.holders.get(&next).is_some_and(Holder::is_full) {
                            1
                        } else {
                            2
                        };
                    }
                    full[at] == 1
                })
            });
            if neighbours_full {
                out.push((pos, holder.and_then(|h| h.chunk.as_ref())));
            }
        }
    }
}
