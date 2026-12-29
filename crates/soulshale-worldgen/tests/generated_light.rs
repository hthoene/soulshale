//! The light steps of generated chunks give the light their blocks have by the propagation cell
//! by cell ([`BfsLightEngine::relight_chunk`], checked against Vanilla), in every dimension: with
//! caves, lava and structures, up to the top of the world, and below it where nothing closes it
//! (the End).

mod common;

use std::sync::Arc;

use serde_json::json;
use soulshale_base::ChunkPos;
use soulshale_chunk::light::LightNibbles;
use soulshale_chunk::slots::{
    Apart, ApartPopulators, ChunkGenerator, ChunkStatus, LightEngine, Neighbours, ProtoChunk,
    WorldInfo,
};
use soulshale_data::block::ids;
use soulshale_light::BfsLightEngine;
use soulshale_world::area::ChunkArea;
use soulshale_worldgen::{DimensionSpec, TerrainGenerator, VanillaChunkGenerator};

/// Chunks along a side of an area; those at its edge are not compared.
const SIDE: i32 = 7;

/// The decorated chunks of an area from `min` on, before their light, and their world.
fn decorated(name: &str, seed: i64, min: ChunkPos) -> (WorldInfo, Vec<Arc<ProtoChunk>>) {
    let preset = |p: &str| json!({"type": "minecraft:multi_noise", "preset": p});
    let (noise_settings, source, min_y, height) = match name {
        "overworld" => (
            "minecraft:overworld",
            preset("minecraft:overworld"),
            -64,
            384,
        ),
        "the_nether" => ("minecraft:nether", preset("minecraft:nether"), 0, 256),
        _ => (
            "minecraft:end",
            json!({"type": "minecraft:the_end"}),
            0,
            256,
        ),
    };
    let spec = DimensionSpec {
        noise_settings,
        biome_source: &source,
        min_y,
        height,
        has_sky_light: name != "the_nether",
    };
    let terrain = TerrainGenerator::new(common::packs(), spec, seed).expect("generator");
    let biomes = terrain.biomes();
    let info = WorldInfo {
        dimension: format!("minecraft:{name}"),
        dir: std::env::temp_dir(),
        min_y,
        height: height.cast_unsigned(),
        seed,
        has_sky_light: name != "the_nether",
        default_biome: biomes.id_of("minecraft:plains").expect("plains"),
        biomes: biomes.all().iter().map(|b| b.name.clone()).collect(),
        air: 0,
    };
    let generator = VanillaChunkGenerator::new(terrain, info.clone());
    let apart = Apart {
        seed: None,
        structures: true,
        plugin: "test",
        populators: ApartPopulators::All,
        own: None,
    };
    let side = SIDE.cast_unsigned();
    let detached = generator.detached(&apart).expect("can run apart");
    let mut area = ChunkArea::new(detached, min, (side, side));
    while !area.finished() {
        area.advance().expect("does not fail");
    }
    let chunks = (0..SIDE * SIDE)
        .map(|i| {
            let pos = ChunkPos::new(min.x + i % SIDE, min.z + i / SIDE);
            Arc::new(area.chunk(pos).expect("finished").clone())
        })
        .collect();
    (info, chunks)
}

/// Lights the chunks one after the other as the light steps do and compares them.
fn check(what: &str, info: &WorldInfo, mut chunks: Vec<Arc<ProtoChunk>>) {
    let engine = BfsLightEngine::new(info);
    for chunk in &mut chunks {
        let chunk = Arc::make_mut(chunk);
        engine.initialize_light(std::slice::from_mut(chunk));
        chunk.status = ChunkStatus::InitializeLight;
    }
    let mut cells = chunks.clone();
    let all: Vec<ChunkPos> = chunks.iter().map(|chunk| chunk.pos).collect();
    // In an order that is neither row by row nor the same around every chunk.
    for i in 0..all.len() {
        let pos = all[i * 5 % all.len()];
        let at = chunks.iter().position(|chunk| chunk.pos == pos).unwrap();
        let mut target = [Arc::unwrap_or_clone(chunks.swap_remove(at))];
        engine.light_chunks(&mut target, &mut Neighbours::new(&mut chunks));
        let [mut target] = target;
        target.status = ChunkStatus::Light;
        chunks.push(Arc::new(target));
    }
    assert!(chunks.iter().all(|chunk| chunk.light_on));
    let min = all[0];
    let inner = |pos: ChunkPos| {
        (2..SIDE - 2).contains(&(pos.x - min.x)) && (2..SIDE - 2).contains(&(pos.z - min.z))
    };
    let mut light = 0;
    for pos in all.into_iter().filter(|&pos| inner(pos)) {
        engine.relight_chunk(pos, &mut Neighbours::new(&mut cells));
        let find = |chunks: &[Arc<ProtoChunk>]| {
            let chunk = chunks.iter().find(|chunk| chunk.pos == pos).unwrap();
            chunk.chunk.light().clone()
        };
        let (steps, cells) = (find(&chunks), find(&cells));
        for index in 0..steps.len() {
            for (kind, steps, cells) in [
                ("sky", &steps.sky()[index], &cells.sky()[index]),
                ("block", &steps.block()[index], &cells.block()[index]),
            ] {
                assert_eq!(
                    *steps == LightNibbles::Absent,
                    *cells == LightNibbles::Absent,
                    "{what}: {kind} light layer {index} of {pos:?} kept"
                );
                assert!(
                    steps.same_levels(cells),
                    "{what}: {kind} light layer {index} of {pos:?}"
                );
                light += usize::from(matches!(steps, LightNibbles::Data(_)));
            }
        }
    }
    assert!(light > 0, "{what}: no light");
}

#[test]
fn light_steps_give_the_light_of_the_blocks() {
    for (seed, x, z) in [(1, -3, 40), (-7_201, 900, -350), (8_675_309, -2_000, 1_700)] {
        for name in ["overworld", "the_nether", "the_end"] {
            // In the End the main island: most else is empty.
            let (x, z) = if name == "the_end" {
                (x % 3 - 3, z % 3 - 3)
            } else {
                (x, z)
            };
            let (info, chunks) = decorated(name, seed, ChunkPos::new(x, z));
            check(&format!("{name}, seed {seed}"), &info, chunks);
        }
    }
    // Lights and roofs in the highest section and at the open bottom of the world.
    let (info, mut chunks) = decorated("the_end", 3, ChunkPos::new(-3, -3));
    for (i, chunk) in (0..).zip(&mut chunks) {
        let chunk = &mut Arc::make_mut(chunk).chunk;
        for y in [0, 9, 243, 255] {
            for x in 0..16 {
                chunk.set_block(x, y, (x * 7 + i) & 15, ids::END_STONE.default_state().0);
            }
            chunk.set_block(i & 15, y, 5, ids::GLOWSTONE.default_state().0);
        }
    }
    check("the_end, built", &info, chunks);
    let (info, mut chunks) = decorated("overworld", 4, ChunkPos::new(50, 9));
    for (i, chunk) in (0u32..).zip(&mut chunks) {
        let chunk = &mut Arc::make_mut(chunk).chunk;
        let roof = 317 + i32::from(i % 3 == 0) * 2;
        for x in 0..12 {
            for z in 0..14 {
                chunk.set_block(x, roof, z, ids::STONE.default_state().0);
            }
        }
        chunk.set_block(i & 15, 318, 3, ids::GLOWSTONE.default_state().0);
    }
    check("overworld, built to the top", &info, chunks);
}
