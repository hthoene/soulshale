//! Light of a square of 3 × 3 chunks being generated, a layer of blocks at a time: the same levels as
//! [`crate::grid::Grid`], which moves light cell by cell, for a square without light below the
//! world.
//!
//! A layer of the square is a row of bits per Z, a bit per X. Light loses one level in every
//! block it can enter ([`LightFacts::steps_alike`]), so the cells of level `n - 1` are those
//! next to a cell of level `n` that light can enter and that have no level yet. From level 15
//! down, the cells that got the last level (the front) move by one cell in all six directions at
//! once: shifts for X, the rows beside for Z, the layers beside for Y. Faces that occlusion
//! shapes close are bits too, of layers that have any. A level is kept as four bits in four
//! layers of bits.

#[cfg(test)]
mod tests;

use std::ops::Range;

use soulshale_base::Direction;
use soulshale_chunk::Chunk;
use soulshale_chunk::light::{ChunkLight, LightNibbles, NIBBLE_BYTES};
use soulshale_chunk::light_inputs::SectionInputs;

use crate::facts::LightFacts;
use crate::highest_filled_section;
use crate::inputs::Sections;

/// The furthest light of level 15 gets.
const REACH: usize = 14;

/// Columns along a side of the square: 3 chunks.
const W: usize = 48;

/// Per Z of the square the cells of a layer, bit X.
type Rows = [u64; W];

/// A chunk of the square.
pub(crate) struct LitChunk<'a> {
    pub(crate) chunk: &'a Chunk,
    pub(crate) sections: Sections<'a>,
    /// Per column (`x + z * 16`) its lowest sky light source, in cells above the bottom of the
    /// world.
    pub(crate) sources: [u16; 256],
    /// Whether the light of its sky light sources and of its blocks spreads.
    pub(crate) sends: [bool; 2],
}

impl LitChunk<'_> {
    /// Whether light can get out of the world through the bottom of the chunk.
    pub(crate) fn bottom_open(&self) -> bool {
        self.chunk.section_count() > 0
            && match self.sections.get(self.chunk, 0) {
                SectionInputs::Open => true,
                SectionInputs::Closed => false,
                SectionInputs::Cells(cells) => {
                    cells.passes[..16].iter().any(|&row| row != 0)
                        || cells.emitters.iter().any(|&(cell, _)| cell < 256)
                }
            }
    }

    /// The inputs of section `index`; the one above the world is air.
    fn section(&self, index: usize) -> &SectionInputs {
        if index < self.chunk.section_count() {
            self.sections.get(self.chunk, index)
        } else {
            &SectionInputs::Open
        }
    }
}

/// A layer of the square.
#[derive(Clone, Copy, Debug)]
struct Layer {
    /// The cells light can enter.
    passes: Rows,
    /// The cells whose level is found.
    done: Rows,
    /// The levels: bit `n` of each in row set `n`.
    levels: [Rows; 4],
}

impl Layer {
    const EMPTY: Self = Layer {
        passes: [0; W],
        done: [0; W],
        levels: [[0; W]; 4],
    };
}

/// A block that emits light.
#[derive(Debug)]
struct Emitter {
    level: u8,
    /// Its layer of the window.
    layer: usize,
    z: usize,
    /// Its bit in the row.
    bit: u64,
}

/// The layers of a square, reused between squares.
#[derive(Debug, Default)]
pub(crate) struct LayerBuffers {
    /// The layers of the window: from the lowest section light gets to up to the highest one.
    layers: Vec<Layer>,
    /// The cells that got the last level, and those that get the next: layer `n` of the window
    /// at `n + 1`, a dark one below and above. All dark between two floods.
    front: Vec<Rows>,
    next: Vec<Rows>,
    /// Per layer as in `front` whether it has cells in `front` and `next`.
    live: Vec<bool>,
    next_live: Vec<bool>,
    /// Per layer of the window whether it has levels.
    lit: Vec<bool>,
    /// Per layer as in `front` its faces in `closed` plus one, 0 without a closed one.
    faces: Vec<u32>,
    /// The closed faces to X + 1, Z + 1 and Y + 1.
    closed: Vec<[Rows; 3]>,
    emitters: Vec<Emitter>,
}

/// The light of the 3 × 3 `chunks` of a square, row by row, as [`crate::grid::Grid::light`]
/// gives it.
pub(crate) fn light(
    buffers: &mut LayerBuffers,
    chunks: &[Option<LitChunk<'_>>],
    has_sky: bool,
) -> Vec<Option<ChunkLight>> {
    let present = || chunks.iter().flatten();
    let sections = present().next().map_or(0, |c| c.chunk.section_count());
    // Above the highest section with blocks every cell is a sky light source, and no block light
    // gets past the section above it.
    let top = present()
        .filter_map(|c| highest_filled_section(c.chunk))
        .max();
    let height = top.map_or(0, |top| (top + 2).min(sections + 1)) * 16;
    // The layers sky light changes in: from what the lowest source reaches to the cell the
    // highest lowest source stands on.
    let lowest = present().flat_map(|c| c.sources).min().unwrap_or(0);
    let highest = present().flat_map(|c| c.sources).max().unwrap_or(0);
    let sources = if has_sky {
        usize::from(lowest).min(height)..(usize::from(highest) + 1).min(height)
    } else {
        0..0
    };
    let sky = sources.start.saturating_sub(REACH)..sources.end;
    let mut needed = vec![false; height];
    needed[sky.clone()].fill(true);
    buffers.find_emitters(chunks, &mut needed);

    let mut result: Vec<Option<ChunkLight>> = chunks
        .iter()
        .map(|chunk| {
            chunk.as_ref()?;
            let mut light = ChunkLight::new(sections);
            light.block_mut()[1..=sections].fill(LightNibbles::Uniform(0));
            if height > sections * 16 {
                light.block_mut()[sections + 1] = LightNibbles::Uniform(0);
            }
            light.sky_mut()[1..=(height / 16).min(sections)].fill(LightNibbles::Uniform(0));
            Some(light)
        })
        .collect();
    let Some(first) = needed.iter().position(|&needed| needed) else {
        return result;
    };
    // The window starts with a section.
    let first = first / 16;
    let base = first * 16;
    let needed = &needed[base..];
    buffers.fill(chunks, first, needed);

    if has_sky {
        let window = sky.start - base..sky.end - base;
        buffers.clear(window.clone());
        for (i, chunk) in chunks.iter().enumerate() {
            if let Some(chunk) = chunk {
                buffers.place_sources(i, chunk, sources.start - base..window.end, base);
            }
        }
        buffers.flood(false);
        for (i, light) in result.iter_mut().enumerate() {
            let (Some(light), Some(chunk)) = (light, &chunks[i]) else {
                continue;
            };
            let open = usize::from(chunk.sources.iter().copied().max().unwrap_or(0));
            for section in 0..sections.min(height / 16) {
                let y = section * 16;
                light.sky_mut()[section + 1] = if y >= sky.end || y >= open {
                    LightNibbles::Uniform(15)
                } else if y + 16 <= sky.start {
                    LightNibbles::Uniform(0)
                } else {
                    buffers.section(i, y - base, window.end)
                };
            }
        }
    }

    if buffers.emitters.is_empty() {
        return result;
    }
    for emitter in &mut buffers.emitters {
        emitter.layer -= base;
    }
    buffers.clear((0..needed.len()).filter(|&layer| needed[layer]));
    buffers.flood(true);
    for section in 0..needed.len() / 16 {
        let y = section * 16;
        if !buffers.lit[y..y + 16].contains(&true) {
            continue;
        }
        for (i, light) in result.iter_mut().enumerate() {
            if let Some(light) = light {
                light.block_mut()[first + section + 1] = buffers.section(i, y, usize::MAX);
            }
        }
    }
    result
}

/// The first column and row of chunk `i` of a square.
const fn corner(i: usize) -> (usize, usize) {
    let size = W / 16;
    (i % size * 16, i / size * 16)
}

impl LayerBuffers {
    /// Finds the light emitting blocks whose light spreads, the brightest first, and marks the
    /// layers it gets to in `needed`.
    fn find_emitters(&mut self, chunks: &[Option<LitChunk<'_>>], needed: &mut [bool]) {
        self.emitters.clear();
        for (i, chunk) in chunks.iter().enumerate() {
            let Some(chunk) = chunk.as_ref().filter(|chunk| chunk.sends[1]) else {
                continue;
            };
            let (x0, z0) = corner(i);
            for index in 0..chunk.chunk.section_count() {
                let SectionInputs::Cells(cells) = chunk.section(index) else {
                    continue;
                };
                for &(cell, level) in &cells.emitters {
                    let cell = usize::from(cell);
                    let (layer, reach) = (index * 16 + (cell >> 8), usize::from(level) - 1);
                    let end = (layer + reach + 1).min(needed.len());
                    needed[layer.saturating_sub(reach)..end].fill(true);
                    self.emitters.push(Emitter {
                        level,
                        layer,
                        z: z0 + ((cell >> 4) & 15),
                        bit: 1 << (x0 + (cell & 15)),
                    });
                }
            }
        }
        self.emitters
            .sort_unstable_by_key(|emitter| std::cmp::Reverse(emitter.level));
    }

    /// Takes the blocks of the layers `needed` of the window, which starts at section `first`:
    /// the cells light can enter and the closed faces.
    fn fill(&mut self, chunks: &[Option<LitChunk<'_>>], first: usize, needed: &[bool]) {
        let count = needed.len();
        if self.layers.len() < count {
            self.layers.resize(count, Layer::EMPTY);
            self.front.resize(count + 2, [0; W]);
            self.next.resize(count + 2, [0; W]);
        }
        self.live.clear();
        self.live.resize(count + 2, false);
        self.next_live.clear();
        self.next_live.resize(count + 2, false);
        self.lit.clear();
        self.lit.resize(count, false);
        self.faces.clear();
        self.faces.resize(count + 2, 0);
        self.closed.clear();
        for (layer, _) in self.layers.iter_mut().zip(needed).filter(|(_, n)| **n) {
            layer.passes = [0; W];
        }
        let facts = LightFacts::get();
        // The cells with a face covered in part, by their place in the window, with their shape.
        let mut partial: Vec<(usize, u16)> = Vec::new();
        for (section, needed) in needed.chunks(16).enumerate() {
            if !needed.contains(&true) {
                continue;
            }
            let base = section * 16;
            for (i, chunk) in chunks.iter().enumerate() {
                let Some(chunk) = chunk else { continue };
                let (x0, z0) = corner(i);
                let cells = match chunk.section(first + section) {
                    SectionInputs::Closed => continue,
                    SectionInputs::Open => None,
                    SectionInputs::Cells(cells) => Some(cells),
                };
                for y in (0..needed.len()).filter(|&y| needed[y]) {
                    let rows = &mut self.layers[base + y].passes[z0..z0 + 16];
                    let Some(cells) = cells else {
                        for row in rows {
                            *row |= 0xFFFF << x0;
                        }
                        continue;
                    };
                    for (row, &passes) in rows.iter_mut().zip(&cells.passes[y * 16..]) {
                        *row |= u64::from(passes) << x0;
                    }
                }
                for &(cell, shape) in cells.iter().flat_map(|cells| &cells.shaped) {
                    let cell = usize::from(cell);
                    let y = cell >> 8;
                    if !needed[y] {
                        continue;
                    }
                    let (x, y, z) = (x0 + (cell & 15), base + y, z0 + ((cell >> 4) & 15));
                    let [whole, part] = facts.covers(shape);
                    for dir in Direction::ALL {
                        if whole >> dir as u32 & 1 != 0 {
                            self.close(x, y, z, dir);
                        }
                    }
                    if part != 0 {
                        partial.push(((y * W + z) * W + x, shape));
                    }
                }
            }
        }
        // Two shapes that cover a face in part may close it together.
        partial.sort_unstable();
        for &(at, shape) in &partial {
            let (x, z, y) = (at % W, at / W % W, at / (W * W));
            let [_, part] = facts.covers(shape);
            for (dir, step, inside) in [
                (Direction::East, 1, x + 1 < W),
                (Direction::South, W, z + 1 < W),
                (Direction::Up, W * W, true),
            ] {
                if inside
                    && part >> dir as u32 & 1 != 0
                    && let Ok(other) = partial.binary_search_by_key(&(at + step), |&(at, _)| at)
                    && facts.shapes_close(usize::from(shape), usize::from(partial[other].1), dir)
                {
                    self.close(x, y, z, dir);
                }
            }
        }
    }

    /// Closes the face of a cell on side `dir`.
    fn close(&mut self, x: usize, y: usize, z: usize, dir: Direction) {
        // The layers of `faces` start one below the window.
        let (x, y, z, axis) = match dir {
            Direction::Down => (x, y, z, 2),
            Direction::Up => (x, y + 1, z, 2),
            Direction::North if z > 0 => (x, y + 1, z - 1, 1),
            Direction::South => (x, y + 1, z, 1),
            Direction::West if x > 0 => (x - 1, y + 1, z, 0),
            Direction::East => (x, y + 1, z, 0),
            // The edge of the square.
            Direction::North | Direction::West => return,
        };
        if self.faces[y] == 0 {
            self.closed.push([[0; W]; 3]);
            self.faces[y] = self.closed.len() as u32;
        }
        self.closed[self.faces[y] as usize - 1][axis][z] |= 1 << x;
    }

    /// Makes `layers` of the window dark.
    fn clear(&mut self, layers: impl Iterator<Item = usize>) {
        for layer in layers {
            let layer = &mut self.layers[layer];
            layer.done = [0; W];
            layer.levels = [[0; W]; 4];
        }
        self.lit.fill(false);
    }

    /// Sets the sky light sources of chunk `i` in the layers `range` of the window, which starts
    /// at cell `base`, and starts their light if the chunk sends it.
    fn place_sources(&mut self, i: usize, chunk: &LitChunk<'_>, range: Range<usize>, base: usize) {
        let (x0, z0) = corner(i);
        // The columns by the layer their sources start in.
        let mut starts = vec![[0u16; 16]; range.len() + 1];
        for (column, &source) in chunk.sources.iter().enumerate() {
            let start = (usize::from(source) - base).min(range.end) - range.start;
            starts[start][column >> 4] |= 1 << (column & 15);
        }
        let mut open = [0u16; 16];
        for (y, starts) in range.zip(&starts) {
            let layer = &mut self.layers[y];
            self.lit[y] = true;
            for (z, (open, start)) in open.iter_mut().zip(starts).enumerate() {
                *open |= start;
                let row = u64::from(*open) << x0;
                layer.done[z0 + z] |= row;
                for levels in &mut layer.levels {
                    levels[z0 + z] |= row;
                }
                if chunk.sends[0] {
                    self.front[y + 1][z0 + z] |= row;
                }
            }
            self.live[y + 1] |= chunk.sends[0];
        }
    }

    /// Spreads light from level 15 down: that of the sky light sources in the front, whose levels
    /// are set, or that of the emitters.
    fn flood(&mut self, emitters: bool) {
        let count = self.lit.len();
        let mut emitting = if emitters { &self.emitters[..] } else { &[] }
            .iter()
            .peekable();
        // The live layers lie in this range of `front`.
        let mut live = 1..count + 1;
        for level in (1..=15).rev() {
            while let Some(emitter) = emitting.next_if(|emitter| emitter.level == level) {
                // One that got more light than it emits spreads that.
                if self.layers[emitter.layer].done[emitter.z] & emitter.bit == 0 {
                    let y = emitter.layer + 1;
                    self.front[y][emitter.z] |= emitter.bit;
                    self.live[y] = true;
                    live = if live.is_empty() {
                        y..y + 1
                    } else {
                        live.start.min(y)..live.end.max(y + 1)
                    };
                }
            }
            if emitters || level < 15 {
                for y in live.clone().filter(|&y| self.live[y]) {
                    self.lit[y - 1] = true;
                    settle(&mut self.layers[y - 1], &self.front[y], level);
                }
            }
            if level == 1 {
                break;
            }
            let (mut start, mut end) = (count + 1, 1);
            for y in live.start.max(2) - 1..(live.end + 1).min(count + 1) {
                if !(self.live[y - 1] || self.live[y] || self.live[y + 1]) {
                    continue;
                }
                let Some(front) = self.front[y - 1..].first_chunk::<3>() else {
                    continue;
                };
                let (layer, next) = (&self.layers[y - 1], &mut self.next[y]);
                let any = if self.faces[y] == 0 && self.faces[y - 1] == 0 {
                    spread(front, layer, next)
                } else {
                    let faces = |y: usize| match self.faces[y] {
                        0 => &[[0; W]; 3],
                        index => &self.closed[index as usize - 1],
                    };
                    spread_between(front, faces(y), &faces(y - 1)[2], layer, next)
                };
                if any {
                    self.next_live[y] = true;
                    (start, end) = (start.min(y), y + 1);
                }
            }
            std::mem::swap(&mut self.front, &mut self.next);
            std::mem::swap(&mut self.live, &mut self.next_live);
            darken(&mut self.next, &mut self.next_live, live);
            live = start.min(end)..end;
        }
        std::mem::swap(&mut self.front, &mut self.next);
        std::mem::swap(&mut self.live, &mut self.next_live);
        darken(&mut self.next, &mut self.next_live, live);
    }

    /// The light layer of a section of chunk `i` that starts at layer `y0` of the window; from
    /// layer `full` on every cell has level 15.
    fn section(&self, i: usize, y0: usize, full: usize) -> LightNibbles {
        let (x0, z0) = corner(i);
        // Per bit of the levels the rows of the section.
        let mut rows = [[0u16; 256]; 4];
        for (y, layer) in (y0..y0 + 16).enumerate() {
            for (rows, bit) in rows.iter_mut().zip(0..) {
                let rows = &mut rows[y * 16..][..16];
                if layer >= full {
                    rows.fill(u16::MAX);
                } else if self.lit[layer] {
                    let levels = &self.layers[layer].levels[bit as usize][z0..z0 + 16];
                    for (row, &levels) in rows.iter_mut().zip(levels) {
                        *row = (levels >> x0) as u16;
                    }
                }
            }
        }
        nibbles(&rows)
    }
}

/// Makes the layers of `front` in the range `range` dark that are `live`.
fn darken(front: &mut [Rows], live: &mut [bool], range: Range<usize>) {
    for (layer, live) in front[range.clone()].iter_mut().zip(&mut live[range]) {
        if std::mem::take(live) {
            *layer = [0; W];
        }
    }
}

/// Gives the cells of `front` the level `level`.
#[inline]
fn settle(layer: &mut Layer, front: &Rows, level: u8) {
    for (done, front) in layer.done.iter_mut().zip(front) {
        *done |= front;
    }
    for (bit, levels) in layer.levels.iter_mut().enumerate() {
        if level >> bit & 1 != 0 {
            for (levels, front) in levels.iter_mut().zip(front) {
                *levels |= front;
            }
        }
    }
}

/// The cells of `layer` next to one of `front` (the layer below, the layer itself and the one
/// above) that light can enter and that have no level yet. Returns whether there are any.
#[inline]
fn spread([below, same, above]: &[Rows; 3], layer: &Layer, next: &mut Rows) -> bool {
    let mut beside = [0; W];
    beside[1..].copy_from_slice(&same[..W - 1]);
    for (beside, south) in beside.iter_mut().zip(&same[1..]) {
        *beside |= south;
    }
    let mut any = 0;
    for z in 0..W {
        let near = beside[z] | below[z] | above[z] | (same[z] << 1) | (same[z] >> 1);
        next[z] = near & layer.passes[z] & !layer.done[z];
        any |= next[z];
    }
    any != 0
}

/// [`spread`] where faces are closed: those of the layer, and those to it from the layer below.
fn spread_between(
    [below, same, above]: &[Rows; 3],
    [east, south, up]: &[Rows; 3],
    from_below: &Rows,
    layer: &Layer,
    next: &mut Rows,
) -> bool {
    let mut any = 0;
    for z in 0..W {
        let mut near = ((same[z] & !east[z]) << 1)
            | ((same[z] >> 1) & !east[z])
            | (below[z] & !from_below[z])
            | (above[z] & !up[z]);
        if z > 0 {
            near |= same[z - 1] & !south[z - 1];
        }
        if z + 1 < W {
            near |= same[z + 1] & !south[z];
        }
        next[z] = near & layer.passes[z] & !layer.done[z];
        any |= next[z];
    }
    any != 0
}

/// The eight bits of a byte as the lowest bits of eight nibbles.
const SPREAD: [u32; 256] = {
    let mut spread = [0; 256];
    let mut byte = 0;
    while byte < 256 {
        let mut bit = 0;
        while bit < 8 {
            spread[byte] |= ((byte as u32 >> bit) & 1) << (bit * 4);
            bit += 1;
        }
        byte += 1;
    }
    spread
};

/// The light layer whose levels have these bits: per bit the rows (`y << 4 | z`) of 16 cells.
fn nibbles(rows: &[[u16; 256]; 4]) -> LightNibbles {
    let first = rows.each_ref().map(|rows| rows[0]);
    let same = |(rows, &first): (&[u16; 256], &u16)| {
        (first == 0 || first == u16::MAX)
            && rows.iter().fold(0, |diff, row| diff | (row ^ first)) == 0
    };
    if rows.iter().zip(&first).all(same) {
        let level = first.iter().zip(0..).map(|(row, bit)| (row & 1) << bit);
        return LightNibbles::Uniform(level.sum::<u16>() as u8);
    }
    let mut bytes = [0; NIBBLE_BYTES];
    for (i, out) in bytes.as_chunks_mut::<8>().0.iter_mut().enumerate() {
        let (mut low, mut high) = (0, 0);
        for (bit, rows) in rows.iter().enumerate() {
            let [a, b] = rows[i].to_le_bytes();
            low |= SPREAD[usize::from(a)] << bit;
            high |= SPREAD[usize::from(b)] << bit;
        }
        *out = (u64::from(low) | u64::from(high) << 32).to_le_bytes();
    }
    LightNibbles::Data(std::sync::Arc::new(bytes))
}
