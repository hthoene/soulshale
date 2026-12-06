//! [`NeighbourBiomes`]: the noise biomes of the 3×3 chunks around a chunk in the terrain stage.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "offsets within the 3×3 area and quart coordinates within 0..4: small, non-negative values"
)]

use soulshale_base::ChunkPos;
use soulshale_chunk::{BiomeId, Biomes, PalettedContainer};

use crate::biome::BiomeManager;
use crate::proto::ProtoChunk;

/// The noise biomes of a 3×3 chunk area around a chunk (row-major, `dz` outer, `dx` inner, the
/// centre at index 4), as the terrain stage reads them from its neighbours.
#[derive(Clone, Debug)]
pub struct NeighbourBiomes {
    min_section: i32,
    chunks: [Vec<PalettedContainer<Biomes>>; 9],
}

impl NeighbourBiomes {
    /// Collects the biomes of the 3×3 chunks around `center`; `chunk(dx, dz)` returns the
    /// neighbour at that offset (offsets in `-1..=1`), which must have finished [`super::Stage::Biomes`].
    pub fn collect<'a>(mut chunk: impl FnMut(i32, i32) -> &'a ProtoChunk) -> Self {
        let mut min_section = 0;
        let chunks = std::array::from_fn(|i| {
            let (dx, dz) = (i as i32 % 3 - 1, i as i32 / 3 - 1);
            let c = chunk(dx, dz);
            min_section = c.min_y() >> 4;
            c.biome_sections()
                .iter()
                .map(|s| s.biomes().clone())
                .collect()
        });
        Self {
            min_section,
            chunks,
        }
    }

    /// The biomes of the 3×3 chunks around a chunk: each chunk's biome containers, bottom
    /// section first, in the order of [`Self::collect`]; `min_section` is the lowest section Y.
    pub fn new(min_section: i32, chunks: [Vec<PalettedContainer<Biomes>>; 9]) -> Self {
        Self {
            min_section,
            chunks,
        }
    }

    /// `ChunkAccess.getNoiseBiome` of the chunk containing the quart, for quarts of the 3×3
    /// area around `center`.
    pub(super) fn noise_biome(
        &self,
        center: ChunkPos,
        quart_x: i32,
        quart_y: i32,
        quart_z: i32,
    ) -> BiomeId {
        let dx = (quart_x >> 2) - center.x;
        let dz = (quart_z >> 2) - center.z;
        debug_assert!((-1..=1).contains(&dx) && (-1..=1).contains(&dz));
        let sections = &self.chunks[((dz + 1) * 3 + dx + 1) as usize];
        let min_quart = self.min_section << 2;
        let max_quart = min_quart + (sections.len() as i32) * 4 - 1;
        let qy = quart_y.clamp(min_quart, max_quart);
        let section = ((qy >> 2) - self.min_section) as usize;
        sections[section].get_at((quart_x & 3) as u32, (qy & 3) as u32, (quart_z & 3) as u32)
    }

    /// `collectPossibleBiomes(region, 1)`: every biome in the 3×3 area, sorted.
    pub(super) fn possible_biomes(&self) -> Vec<BiomeId> {
        let mut out = Vec::new();
        for container in self.chunks.iter().flatten() {
            container.for_each_count(|biome, count| {
                if count > 0 && !out.contains(&biome) {
                    out.push(biome);
                }
            });
        }
        out.sort_unstable();
        out
    }

    /// The biomes in the palettes of the per-block biome sections of chunk `center`
    /// (`ChunkAccess.collectBiomesInPalette` after `ChunkAccess.fillBiomes` with a
    /// `CachedChunkBiomeResolver`): per section the container's initial value, the noise biome of
    /// the chunk's first quart column at the section's bottom, and every biome a block of the
    /// section gets. Unsorted, without duplicates.
    pub(super) fn palette_biomes(&self, manager: BiomeManager, center: ChunkPos) -> Vec<BiomeId> {
        let mut out: Vec<BiomeId> = Vec::new();
        let push = |out: &mut Vec<BiomeId>, biome: BiomeId| {
            if !out.contains(&biome) {
                out.push(biome);
            }
        };
        let (qx0, qz0) = (center.x << 2, center.z << 2);
        let sections = self.chunks[4].len() as i32;
        for index in 0..sections {
            let qy0 = (self.min_section + index) << 2;
            push(&mut out, self.noise_biome(center, qx0, qy0, qz0));
            // The quarts around the section (one beyond each side) in one biome: every block
            // of the section gets it.
            if let Some(biome) = self.uniform_around(index) {
                push(&mut out, biome);
                continue;
            }
            // `fillUpscaledBiomes`: cells between the quart corners `q - 1 + c` and `q + c`
            // (`c` in 0..5); a cell with eight equal corners is filled with that biome, the
            // others block by block with the zoom, which picks one of the corners.
            for cx in 0..5 {
                for cz in 0..5 {
                    for cy in 0..5 {
                        let quart = (qx0 - 1 + cx, qy0 - 1 + cy, qz0 - 1 + cz);
                        let corners: [BiomeId; 8] = std::array::from_fn(|i| {
                            let i = i as i32;
                            self.noise_biome(
                                center,
                                quart.0 + (i >> 2),
                                quart.1 + ((i >> 1) & 1),
                                quart.2 + (i & 1),
                            )
                        });
                        let mut missing: Vec<BiomeId> = Vec::new();
                        for &corner in &corners {
                            if !out.contains(&corner) && !missing.contains(&corner) {
                                missing.push(corner);
                            }
                        }
                        if missing.is_empty() {
                            continue;
                        }
                        if corners.iter().all(|&b| b == corners[0]) {
                            push(&mut out, corners[0]);
                            continue;
                        }
                        let cell = |c: i32| ((c * 4 - 2).max(0), (c * 4 + 2).min(16) - 1);
                        let ((x0, x1), (y0, y1), (z0, z1)) = (cell(cx), cell(cy), cell(cz));
                        'cell: for x in x0..=x1 {
                            for z in z0..=z1 {
                                for y in y0..=y1 {
                                    let block =
                                        ((center.x << 4) + x, (qy0 << 2) + y, (center.z << 4) + z);
                                    let biome = self.zoomed_biome(manager, center, None, block);
                                    if let Some(i) = missing.iter().position(|&m| m == biome) {
                                        missing.swap_remove(i);
                                        push(&mut out, biome);
                                        if missing.is_empty() {
                                            break 'cell;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// The single biome of the noise sections below, at and above section `index` in all
    /// nine chunks (clamped at the bottom and top), if they hold only one.
    fn uniform_around(&self, index: i32) -> Option<BiomeId> {
        let mut biome = None;
        for sections in &self.chunks {
            let last = sections.len() as i32 - 1;
            for i in (index - 1).max(0)..=(index + 1).min(last) {
                let single = sections[i as usize].single()?;
                if *biome.get_or_insert(single) != single {
                    return None;
                }
            }
        }
        biome
    }

    /// `biomeManager.getBiome(x, y, z)` of a block of chunk `center` over these biomes; `only`
    /// is the single biome of the area, if it has one. The zoom picks one of the eight quarts
    /// around the block: when the area or those eight hold one biome, that is the answer
    /// without its hashing.
    pub(super) fn zoomed_biome(
        &self,
        manager: BiomeManager,
        center: ChunkPos,
        only: Option<BiomeId>,
        block: (i32, i32, i32),
    ) -> BiomeId {
        if let Some(biome) = only {
            return biome;
        }
        let (x, y, z) = block;
        let (qx, qy, qz) = (
            x.wrapping_sub(2) >> 2,
            y.wrapping_sub(2) >> 2,
            z.wrapping_sub(2) >> 2,
        );
        let first = self.noise_biome(center, qx, qy, qz);
        if (1..8).all(|i| {
            self.noise_biome(center, qx + (i >> 2), qy + ((i >> 1) & 1), qz + (i & 1)) == first
        }) {
            return first;
        }
        manager.get_biome(x, y, z, &mut |qx, qy, qz| {
            self.noise_biome(center, qx, qy, qz)
        })
    }
}
