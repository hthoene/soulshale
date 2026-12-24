//! Chunks generated apart from a world for plugins ([`soulshale_plugin_host::areas`]): the
//! world's generator [apart](ChunkGenerator::detached) from it, driven by a [`ChunkArea`].

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use soulshale_abi::{BlockPos, status};
use soulshale_base::ChunkPos;
use soulshale_chunk::slots::{Apart, ChunkGenerator, ProtoChunk, SavedTick};
use soulshale_data::block::BlockState;
use soulshale_nbt::{Budget, Compound, List, Tag};
use soulshale_plugin_host::api::chunks::ChunkRead;
use soulshale_plugin_host::api::{Error, Result};
use soulshale_plugin_host::areas::{Area, AreaRequest, AreaSource};
use soulshale_world::area::ChunkArea;

use crate::chunk_batch;

/// The generator of a loaded world, for the areas of plugins.
pub struct WorldAreas {
    generator: Arc<dyn ChunkGenerator>,
    seed: i64,
    /// Whether nobody plays on the server now.
    empty: Box<dyn Fn() -> bool + Send + Sync>,
    /// An area made the generator build tables it had released.
    rebuilt: Arc<AtomicBool>,
}

impl std::fmt::Debug for WorldAreas {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorldAreas")
            .field("seed", &self.seed)
            .finish_non_exhaustive()
    }
}

impl WorldAreas {
    /// The areas of the world with this `generator` and `seed`; `empty` tells whether nobody is
    /// online.
    pub fn new(
        generator: Arc<dyn ChunkGenerator>,
        seed: i64,
        empty: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        WorldAreas {
            generator,
            seed,
            empty: Box::new(empty),
            rebuilt: Arc::default(),
        }
    }
}

impl AreaSource for WorldAreas {
    fn seed(&self) -> i64 {
        self.seed
    }

    fn calls_plugins(&self) -> bool {
        self.generator.calls_plugins()
    }

    fn own_tables(&self) -> bool {
        self.generator.own_tables_apart()
    }

    fn open(&self, request: &AreaRequest<'_>) -> Result<Box<dyn Area>> {
        let apart = Apart {
            seed: request.seed,
            structures: request.structures,
            plugin: request.plugin,
            own: None,
        };
        let generator = self
            .generator
            .detached(&apart)
            .map_err(|why| Error::new(status::UNSUPPORTED, why))?;
        let [x, z] = request.min;
        let [width, depth] = request.size;
        Ok(Box::new(Work {
            area: ChunkArea::new(generator, ChunkPos::new(x, z), (width, depth)),
            // Other tables than the world's go with their last area.
            shares: (request.seed.is_none() && !self.own_tables()).then(|| Shared {
                world: Arc::downgrade(&self.generator),
                rebuilt: Arc::clone(&self.rebuilt),
            }),
        }))
    }

    /// An empty server released the tables, and nothing but an area needed them since.
    fn all_closed(&self) {
        if self.rebuilt.swap(false, Ordering::AcqRel) && (self.empty)() {
            self.generator.release_memory();
        }
    }
}

/// The world's generator whose tables an area uses.
struct Shared {
    /// Weak: an area keeps nothing of a world that is gone.
    world: std::sync::Weak<dyn ChunkGenerator>,
    rebuilt: Arc<AtomicBool>,
}

/// An area of a plugin.
struct Work {
    area: ChunkArea,
    shares: Option<Shared>,
}

impl Work {
    fn chunk(&self, x: i32, z: i32) -> Result<&ProtoChunk> {
        let chunk = self.area.chunk(ChunkPos::new(x, z));
        chunk.ok_or_else(|| Error::invalid("the chunk is outside the area"))
    }
}

impl Area for Work {
    fn advance(&mut self) -> Result<()> {
        if let Some(shared) = &self.shares
            && let Some(world) = shared.world.upgrade()
            && !world.tables_in_memory()
        {
            shared.rebuilt.store(true, Ordering::Release);
        }
        let failed = |_| Error::new(status::ERROR, "the world's generator failed in the area");
        self.area.advance().map_err(failed)
    }

    fn progress(&self) -> (u32, u32) {
        self.area.progress()
    }

    fn read(&self, read: &mut ChunkRead<'_>) -> Result<()> {
        let chunk = self.chunk(read.x, read.z)?;
        chunk_batch::read_blocks(&chunk.chunk, &mut read.sections).map_err(Error::code)?;
        if let Some(out) = &mut read.block_entities {
            // A populator may have replaced the block of one after its features.
            let mut list: Vec<_> = (chunk.block_entities.iter())
                .filter(|data| data.kind == block_entity_at(chunk, data.pos))
                .collect();
            list.sort_unstable_by_key(|data| (data.pos.y, data.pos.z, data.pos.x));
            out.extend(
                list.into_iter()
                    .filter_map(soulshale_game::level::stored_block_entity),
            );
        }
        Ok(())
    }

    fn updates(&self, x: i32, z: i32) -> Result<[Vec<BlockPos>; 3]> {
        let chunk = self.chunk(x, z)?;
        let ticks = |ticks: &[SavedTick]| ticks.iter().map(|tick| block_pos(tick.pos)).collect();
        Ok([
            chunk
                .post_processing
                .iter()
                .copied()
                .map(block_pos)
                .collect(),
            ticks(&chunk.block_ticks),
            ticks(&chunk.fluid_ticks),
        ])
    }

    fn entities(&self, x: i32, z: i32) -> Result<Vec<u8>> {
        let mut entities = generated_entities(self.chunk(x, z)?);
        entities.iter_mut().for_each(forget_uuids);
        let root = Compound::new().with("entities", Tag::List(List(entities)));
        let mut out = Vec::new();
        soulshale_nbt::write::write_named("", &root, &mut out)
            .map_err(|_| Error::new(status::ERROR, "cannot write entity NBT"))?;
        Ok(out)
    }
}

/// The block entity type of the block at `pos` in `chunk`.
fn block_entity_at(chunk: &ProtoChunk, pos: soulshale_base::BlockPos) -> Option<u16> {
    let [x, z] = [pos.x, pos.z].map(|c| (c & 15).cast_unsigned());
    let state = chunk.chunk.block(x, pos.y, z)?;
    let kind = BlockState(state).block().info().block_entity;
    (kind != u16::MAX).then_some(kind)
}

fn block_pos(pos: soulshale_base::BlockPos) -> BlockPos {
    BlockPos {
        x: pos.x,
        y: pos.y,
        z: pos.z,
    }
}

/// The entities generation added to a chunk that never was live.
fn generated_entities(chunk: &ProtoChunk) -> Vec<Tag> {
    let Some(bytes) = &chunk.extra else {
        return Vec::new();
    };
    let mut budget = Budget::record(bytes.len());
    match soulshale_nbt::read::read_network(&mut &bytes[..], &mut budget) {
        Ok(Some(Tag::Compound(mut tags))) => match tags.remove("entities") {
            Some(Tag::List(List(list))) => list,
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// Removes the UUID of an entity and of those that ride it: an entity put into a world gets its
/// own, and an area may be put into it more than once.
fn forget_uuids(entity: &mut Tag) {
    let Tag::Compound(entity) = entity else {
        return;
    };
    entity.remove("UUID");
    if let Some(Tag::List(List(passengers))) = entity.get_mut("Passengers") {
        passengers.iter_mut().for_each(forget_uuids);
    }
}
