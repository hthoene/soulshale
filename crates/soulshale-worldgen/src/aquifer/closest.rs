//! The search for the aquifer cells closest to a block, for eight blocks above each other at once.

use soulshale_base::jcast;
use wide::i16x8;

use super::AnchorCells;

/// Blocks searched together.
const ROWS: i32 = 8;

/// The four closest cells of each of eight blocks above each other.
#[derive(Clone, Copy, Debug)]
pub(super) struct ClosestCells {
    x: i32,
    z: i32,
    /// The highest of the blocks.
    top: i32,
    /// Per rank and block, from the highest down: the squared distance times 16, plus 15 minus
    /// the cell's place in the search order. So a smaller number is a closer cell, or, as in
    /// Vanilla, the later one of two equally close.
    ranks: [[i16; 8]; 4],
}

impl ClosestCells {
    /// Searches `cells`, those of the anchor of block `(x, y, z)`, for the block and the seven
    /// below it. (Those with another anchor get distances that mean nothing.)
    pub(super) fn search(cells: &AnchorCells, x: i32, y: i32, z: i32) -> Self {
        // The cells of a block's anchor are at most 22 blocks away along each axis, and the
        // blocks below add at most 7 to that: the numbers fit.
        let below = i16x8::new([0, 1, 2, 3, 4, 5, 6, 7]);
        let mut ranks = [i16x8::splat(i16::MAX); 4];
        for (place, &(cell_x, cell_y, cell_z, _)) in (0..).zip(cells) {
            let (dx, dz) = (cell_x.wrapping_sub(x), cell_z.wrapping_sub(z));
            let flat = dx.wrapping_mul(dx).wrapping_add(dz.wrapping_mul(dz));
            let number = flat.wrapping_mul(16).wrapping_add(15 - place);
            let dy = i16x8::splat(jcast::i2s(cell_y.wrapping_sub(y))) + below;
            let mut cell = i16x8::splat(jcast::i2s(number)) + dy * dy * i16x8::splat(16);
            for rank in &mut ranks {
                let closer = rank.min(cell);
                cell = rank.max(cell);
                *rank = closer;
            }
        }
        Self {
            x,
            z,
            top: y,
            ranks: ranks.map(i16x8::to_array),
        }
    }

    /// Whether the block is one of those searched for.
    #[inline]
    pub(super) fn holds(&self, x: i32, y: i32, z: i32) -> bool {
        x == self.x && z == self.z && (0..ROWS).contains(&self.top.wrapping_sub(y))
    }

    /// The squared distances of the closest cells of the block at `y`, ascending, and their
    /// indices.
    #[inline]
    pub(super) fn at(&self, cells: &AnchorCells, y: i32) -> ([i32; 4], [usize; 4]) {
        let row = jcast::index(self.top.wrapping_sub(y)) & 7;
        let numbers = self.ranks.map(|rank| i32::from(rank[row]));
        (
            numbers.map(|number| number >> 4),
            numbers.map(|number| cells[jcast::index(15 - (number & 15))].3),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vanilla's search: a new cell goes in front of those not closer.
    fn one_by_one(cells: &AnchorCells, x: i32, y: i32, z: i32) -> ([i32; 4], [usize; 4]) {
        let mut found: Vec<(i32, usize)> = Vec::new();
        for &(cell_x, cell_y, cell_z, index) in cells {
            let distance = (cell_x - x).pow(2) + (cell_y - y).pow(2) + (cell_z - z).pow(2);
            let place = found.iter().take_while(|(d, _)| *d < distance).count();
            found.insert(place, (distance, index));
        }
        (
            std::array::from_fn(|i| found[i].0),
            std::array::from_fn(|i| found[i].1),
        )
    }

    #[test]
    fn eight_blocks_find_the_cells_of_each() {
        let mut state = 1_u32;
        let mut random = |bound: u32| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            jcast::len(((state >> 16) % bound) as usize)
        };
        for _ in 0..2_000 {
            // A cell grid of 16 x 12 x 16 blocks, the block anywhere its anchor is 0, 0, 0.
            let mut cells: AnchorCells = [(0, 0, 0, 0); 12];
            for (i, cell) in cells.iter_mut().enumerate() {
                let i = jcast::len(i);
                let (x, y, z) = (i / 6, i / 2 % 3 - 1, i % 2);
                *cell = (
                    x * 16 + random(10),
                    y * 12 + random(9),
                    z * 16 + random(10),
                    100 + jcast::index(i),
                );
            }
            let (x, z) = (5 + random(16), 5 + random(16));
            let top = random(12) - 1;
            let closest = ClosestCells::search(&cells, x, top, z);
            for y in (-1..=top).rev().take(8) {
                assert!(closest.holds(x, y, z));
                assert_eq!(closest.at(&cells, y), one_by_one(&cells, x, y, z));
            }
        }
    }
}
