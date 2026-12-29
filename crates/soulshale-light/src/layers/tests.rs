//! The light by layers is the light cell by cell ([`crate::grid`]), here of random blocks of
//! every kind; `soulshale-worldgen` compares generated chunks.

use soulshale_chunk::light::ChunkLight;
use soulshale_chunk::slots::WorldInfo;
use soulshale_chunk::{Chunk, facts};
use soulshale_data::block::{BlockState, STATE_COUNT};

use crate::BfsLightEngine;
use crate::facts::LightFacts;
use crate::grid::Kept;

struct Random(u64);

impl Random {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % bound
    }
}

fn install() {
    let flags = (0..STATE_COUNT).map(|id| {
        let air = BlockState(u16::try_from(id).unwrap()).is_air();
        if air { facts::AIR } else { 0 }
    });
    facts::install(facts::Tables {
        block_flags: Box::leak(flags.collect::<Vec<u8>>().into_boxed_slice()),
        biome_count: 1,
    });
}

/// States of every kind of light behaviour: a third of each clear, solid or anything, and those
/// that emit light or have an occlusion shape more often than they occur.
fn palette(random: &mut Random) -> Vec<u16> {
    let all: Vec<u16> = (0..u16::try_from(STATE_COUNT).unwrap()).collect();
    let facts = LightFacts::get();
    let emitting: Vec<u16> = all
        .iter()
        .copied()
        .filter(|&s| LightFacts::light(s).0 > 0)
        .collect();
    let shaped: Vec<u16> = all
        .iter()
        .copied()
        .filter(|&s| facts.shape_of(s) != 0)
        .collect();
    let mut pick = |from: &[u16]| from[random.below(from.len())];
    let mut palette = vec![0; 12];
    palette.extend([1; 6]);
    palette.push(pick(&emitting));
    palette.extend((0..6).map(|_| pick(&shaped)));
    palette.extend((0..4).map(|_| pick(&all)));
    palette
}

/// A chunk with hills, holes in them and things above; `full` up to the top of the world.
fn chunk(random: &mut Random, sections: usize, full: bool) -> Chunk {
    let height = sections * 16;
    let mut chunk = Chunk::new(0, u32::try_from(height).unwrap(), 0, 0);
    let palette = palette(random);
    let ground = random.below(height - 16) + 1;
    let holes = [2, 6, 40][random.below(3)];
    for column in 0..256u32 {
        let top = if full {
            height
        } else {
            ground + random.below(3)
        };
        for y in 0..top {
            let block = match (y, random.below(holes)) {
                (0, _) => 1,
                (_, 0) => palette[random.below(palette.len())],
                _ => 1,
            };
            chunk.set_block(column & 15, i32::try_from(y).unwrap(), column >> 4, block);
        }
        if random.below(20) == 0 {
            let y = i32::try_from(top + random.below(height - top + 1)).unwrap();
            chunk.set_block(
                column & 15,
                y,
                column >> 4,
                palette[random.below(palette.len())],
            );
        }
    }
    chunk
}

#[test]
fn layers_give_the_light_of_cells() {
    install();
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let mut lit = 0;
    for round in 0..60 {
        let sections = 2 + random.below(5);
        let info = WorldInfo {
            dimension: "minecraft:overworld".to_owned(),
            dir: std::env::temp_dir(),
            min_y: 0,
            height: u32::try_from(sections * 16).unwrap(),
            seed: 0,
            has_sky_light: round % 3 != 0,
            default_biome: 0,
            biomes: vec!["minecraft:plains".to_owned()].into(),
            air: 0,
        };
        let engine = BfsLightEngine::new(&info);
        // Some squares lack chunks, some reach the top of the world.
        let missing = round % 4 == 1;
        let chunks: Vec<Option<Chunk>> = (0..9)
            .map(|i| {
                let full = round % 5 == 2 && random.below(3) == 0;
                let there = i == 4 || !missing || random.below(3) != 0;
                there.then(|| chunk(&mut random, sections, full))
            })
            .collect();
        let square: [Option<&Chunk>; 9] = std::array::from_fn(|i| chunks[i].as_ref());
        let others = random.below(1 << 18);
        let sends =
            |i| [0, 9].map(|kind| i == 4 || (round % 2 == 1 && others >> (i + kind) & 1 != 0));
        for kept in [[Kept::Use; 9], [Kept::Keep; 9], [Kept::Use; 9]] {
            let layers = engine.light_layers(&square, &kept, sends);
            let layers = layers.expect("no light below the world");
            let cells = engine.light_cells(&square, &kept, sends);
            for (i, (layers, cells)) in layers.iter().zip(&cells).enumerate() {
                assert_eq!(layers.is_some(), cells.is_some());
                let (Some(layers), Some(cells)) = (layers, cells) else {
                    continue;
                };
                compare(&format!("round {round}, chunk {i}"), layers, cells);
                lit += 1;
            }
        }
    }
    assert!(lit > 1000);
}

fn compare(what: &str, layers: &ChunkLight, cells: &ChunkLight) {
    for (kind, layers, cells) in [
        ("sky", layers.sky(), cells.sky()),
        ("block", layers.block(), cells.block()),
    ] {
        for (index, (layers, cells)) in layers.iter().zip(cells).enumerate() {
            assert!(layers == cells, "{what}: {kind} light layer {index}");
        }
    }
}
