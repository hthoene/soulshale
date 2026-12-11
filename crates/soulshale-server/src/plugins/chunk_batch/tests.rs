//! `chunks.read` in the read-only view of events fired while a world ticks (#553).

use std::sync::Arc;

use soulshale_abi::status;
use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::ProtoChunk;
use soulshale_chunk::light::ChunkLight;
use soulshale_chunk::slots::{
    FlatGenerator, LightEngine, Neighbours, NullCodec, NullStore, WorldInfo,
};
use soulshale_data::block::{BlockId, BlockState};
use soulshale_game::hooks::HookWorld;
use soulshale_game::level::{Level, LevelSettings};
use soulshale_plugin_host::api::chunks::{ChunkRead, SectionRead};
use soulshale_world::chunks::{ChunkSettings, ChunkSlots, Chunks, InlineExecutor};
use soulshale_world::entity::NetworkIds;

use super::read_loaded;
use crate::plugins::LevelView;
use crate::plugins::items::Stacks;

struct NoLight;

impl LightEngine for NoLight {
    fn initialize_light(&self, _: &mut [ProtoChunk]) {}
    fn light_chunks(&self, _: &mut [ProtoChunk], _: &mut Neighbours<'_>) {}
    fn relight(&self, _: &[BlockPos], _: &Neighbours<'_>) -> Vec<(ChunkPos, ChunkLight)> {
        Vec::new()
    }
}

/// A classic superflat level with the chunks around the origin loaded and block ticking.
pub(in crate::plugins) fn flat_level() -> Level {
    soulshale_chunk::facts::install_vanilla(&[], &[], 1);
    let info = WorldInfo {
        dimension: "minecraft:overworld".to_owned(),
        dir: std::env::temp_dir(),
        min_y: -64,
        height: 384,
        seed: 0,
        has_sky_light: true,
        biomes: Arc::from(["minecraft:plains".to_owned()]),
        default_biome: 0,
        air: BlockState::AIR.0,
    };
    let slots = ChunkSlots {
        store: Arc::new(NullStore),
        codec: Arc::new(NullCodec),
        generator: Arc::new(FlatGenerator::classic(&info)),
        light: Arc::new(NoLight),
        executor: Arc::new(InlineExecutor),
    };
    let settings = ChunkSettings {
        view_distance: 3,
        simulation_distance: 3,
        ..ChunkSettings::default()
    };
    let mut chunks = Chunks::new(info, settings, slots);
    let level = chunks.player_ticket_level();
    chunks.add_ticket(ChunkPos::new(0, 0), level);
    let simulation = chunks.player_simulation_level();
    chunks.add_simulation_ticket(ChunkPos::new(0, 0), simulation);
    for _ in 0..4 {
        chunks.tick();
    }
    let mut level = Level::new(
        chunks,
        LevelSettings::default(),
        Arc::new(soulshale_game::block::Behaviours::vanilla()),
        Arc::new(NetworkIds::new()),
        0,
    );
    level.tick_entity_manager();
    level
}

/// Reads the bottom section of chunk `x`, `z` through `view`; the states it holds.
fn read_bottom(view: &LevelView<'_>, x: i32, z: i32, load: bool) -> Result<Vec<u32>, i32> {
    let (mut palette, mut indices) = (vec![0u32; 4096], vec![0u16; 4096]);
    let mut read = ChunkRead {
        x,
        z,
        load,
        sections: vec![SectionRead {
            y: -4,
            palette: &mut palette,
            palette_len: 0,
            indices: &mut indices,
            biomes: None,
        }],
        block_entities: Some(Vec::new()),
    };
    read_loaded(view, &mut read)?;
    let len = read.sections[0].palette_len as usize;
    Ok(palette[..len].to_vec())
}

#[test]
fn a_read_only_view_reads_loaded_chunks() {
    let level = flat_level();
    let stacks = Stacks::default();
    let view = LevelView::new(HookWorld::of(&level), 0, 0, &stacks);
    let states = read_bottom(&view, 0, 0, true).expect("the loaded chunk reads with LOAD too");
    let bedrock = u32::from(
        BlockId::by_name("minecraft:bedrock")
            .expect("bedrock")
            .default_state()
            .0,
    );
    assert!(states.contains(&bedrock), "{states:?}");
    assert_eq!(
        read_bottom(&view, 0, 0, false).map(|s| s.len()),
        Ok(states.len())
    );
    // A chunk that is not loaded: loading it is the owner's, without LOAD it is not found.
    assert_eq!(
        read_bottom(&view, 1000, 1000, true),
        Err(status::WRONG_OWNER)
    );
    assert_eq!(
        read_bottom(&view, 1000, 1000, false),
        Err(status::NOT_FOUND)
    );
    // A view without the level reads nothing.
    let none = LevelView::new(HookWorld::NONE, 0, 0, &stacks);
    assert_eq!(read_bottom(&none, 0, 0, false), Err(status::WRONG_OWNER));
}
