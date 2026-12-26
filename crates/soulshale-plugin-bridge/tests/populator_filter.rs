//! Per-world populator filtering (`soulshale.slots` 1.17 `PopulatorSpec::applies`): runs in its
//! own test binary because linked plugins allow one plugin per process.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use soulshale_abi::slots::gen_stage;
use soulshale_base::ChunkPos;
use soulshale_chunk::slots::{ChunkGenerator, ChunkStatus, Neighbours, ProtoChunk, WorldInfo};
use soulshale_plugin::Concurrent;
use soulshale_plugin::prelude::{ConcurrentPlugin, Load, Result, Uuid};
use soulshale_plugin::slots::{self, GenChunkView};
use soulshale_plugin_bridge::with_populators;
use soulshale_plugin_host::PluginHost;

const MARK: u16 = 7;
const SKIPPED: u16 = 6;

static SAW_MATCH: AtomicBool = AtomicBool::new(false);
static SAW_POPULATE: AtomicBool = AtomicBool::new(false);
static SKIP_CALLED: AtomicBool = AtomicBool::new(false);

fn put_mark(chunk: &mut GenChunkView<'_>, z: usize, block: u16) {
    let w = chunk.width();
    if let Some(cell) = chunk.blocks().get_mut(w * z) {
        *cell = u32::from(block);
    }
}

struct EmptyGen(WorldInfo);

impl ChunkGenerator for EmptyGen {
    fn new_chunk(&self, pos: ChunkPos) -> ProtoChunk {
        ProtoChunk::empty(pos, &self.0)
    }

    fn generate(&self, _status: ChunkStatus, _targets: &mut [ProtoChunk], _n: &mut Neighbours<'_>) {
    }

    fn generates_groups(&self) -> bool {
        true
    }
}

struct Filtered;

impl ConcurrentPlugin for Filtered {
    fn load(_load: &mut Load<Self, Concurrent>) -> Result<Self> {
        slots::Populator::at(gen_stage::AFTER_FEATURES)
            .when(|w| {
                let matched = w.dimension() == "test:world"
                    && w.name() == "chosen"
                    && w.uid() == Uuid::from_u128(77);
                if matched {
                    SAW_MATCH.store(true, Ordering::Relaxed);
                }
                matched
            })
            .register(|w, chunks| {
                assert_eq!(w.dimension(), "test:world");
                assert_eq!(w.name(), "chosen");
                assert_eq!(w.uid(), Uuid::from_u128(77));
                SAW_POPULATE.store(true, Ordering::Relaxed);
                for chunk in chunks {
                    put_mark(chunk, 1, MARK);
                }
                Ok(())
            })?;
        slots::Populator::at(gen_stage::AFTER_SURFACE)
            .when(|w| {
                assert_eq!(w.dimension(), "test:world");
                SKIP_CALLED.store(true, Ordering::Relaxed);
                false
            })
            .register(|_, chunks| {
                for chunk in chunks {
                    put_mark(chunk, 2, SKIPPED);
                }
                Ok(())
            })?;
        Ok(Filtered)
    }
}

extern "C" fn entry() -> *const soulshale_abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Filtered>>()
}

const MANIFEST: &str = r#"
id = "filtered"
name = "filtered"
version = "1.0.0"
api = "1.0"
library = "filtered"
threading = "concurrent"
"#;

fn world() -> WorldInfo {
    soulshale_chunk::facts::install_vanilla(&[], &[], 1);
    WorldInfo {
        dimension: "test:world".to_owned(),
        dir: soulshale_platform::env::temp_dir(),
        min_y: 0,
        height: 32,
        seed: 1,
        has_sky_light: true,
        biomes: vec!["minecraft:plains".to_owned()].into(),
        default_biome: 0,
        air: 0,
    }
}

fn generate_marks(generator: &Arc<dyn ChunkGenerator>) -> (u16, u16) {
    let mut chunk = generator.new_chunk(ChunkPos { x: 0, z: 0 });
    let mut around = Vec::new();
    let mut neighbours = Neighbours::new(&mut around);
    generator.generate(
        ChunkStatus::Terrain,
        std::slice::from_mut(&mut chunk),
        &mut neighbours,
    );
    generator.generate(
        ChunkStatus::Features,
        std::slice::from_mut(&mut chunk),
        &mut neighbours,
    );
    (
        chunk.chunk.block(0, 0, 1).unwrap_or(0),
        chunk.chunk.block(0, 0, 2).unwrap_or(0),
    )
}

#[test]
fn populators_filter_by_world_name_and_uid_and_keep_non_matching_unwrapped() {
    let host = PluginHost::empty();
    host.load_linked(MANIFEST, entry)
        .expect("filtered plugin loads");
    let info = world();

    let other = with_populators(
        Arc::new(EmptyGen(info.clone())),
        &info,
        ("other", 99),
        host.chunk_populators(),
    );
    assert!(other.generates_groups(), "unwrapped generator keeps groups");
    assert!(
        !other.plugins_write_blocks(),
        "unwrapped generator does not mark plugin writes"
    );
    assert_eq!(generate_marks(&other), (0, 0));

    let chosen = with_populators(
        Arc::new(EmptyGen(info.clone())),
        &info,
        ("chosen", 77),
        host.chunk_populators(),
    );
    assert!(!chosen.generates_groups());
    assert!(chosen.plugins_write_blocks());
    assert_eq!(generate_marks(&chosen), (MARK, 0));
    assert!(SAW_MATCH.load(Ordering::Relaxed));
    assert!(SAW_POPULATE.load(Ordering::Relaxed));
    assert!(SKIP_CALLED.load(Ordering::Relaxed));
    assert_eq!(
        std::mem::offset_of!(soulshale_abi::slots::PopulatorSpec, applies),
        24
    );
    assert_eq!(size_of::<soulshale_abi::slots::PopulatorSpec>(), 32);
}
