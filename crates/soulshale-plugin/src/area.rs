//! Areas: chunks the generator of a world makes for the plugin, apart from the world, to restore
//! or preview terrain. Nothing is loaded, stored, lit or ticked for them.
//!
//! [`World::open_area`] opens one, [`Area::generate`] fills it on the calling thread in slices,
//! and its readers give what a new chunk of the world would have. An area belongs on a thread of
//! the plugin or in [`crate::scheduler::run_async`]; in a tick it costs the tick its time.
//!
//! ```no_run
//! use std::time::Duration;
//!
//! use soulshale_plugin::area::{AreaChunks, AreaOptions};
//! use soulshale_plugin::chunk::{ChunkRead, ChunkSections, ChunkWrite};
//! use soulshale_plugin::{Result, World};
//!
//! /// Restores the blocks of 4×4 chunks as they were generated; on a thread of the plugin.
//! fn restore(world: World, x: i32, z: i32) -> Result<()> {
//!     let chunks = AreaChunks { x, z, width: 4, depth: 4 };
//!     let mut area = world.open_area(chunks, AreaOptions::new())?;
//!     while !area.generate(Duration::from_millis(50))?.finished() {}
//!     let mut buf = ChunkSections::new();
//!     for (x, z) in chunks.iter() {
//!         area.read_chunk(x, z, -4..=19, ChunkRead::new().block_entities(), &mut buf)?;
//!         world.write_chunk_queued(x, z, &mut buf, ChunkWrite::new().load())?;
//!     }
//!     Ok(())
//! }
//! ```
//!
//! # What an area is not
//!
//! The same area always comes out the same. Where the decorations of neighbouring chunks meet (a
//! tree over the border of two), it can differ from the world: there the order in which chunks
//! were generated decides, and the world's is not recorded. In plains that is a few blocks, in a
//! dense forest whole trees, as one that did not fit moves the next ones.
//!
//! `STRUCTURE_GENERATE` does not fire: a structure a plugin cancels or changes in the world is
//! whole and unchanged in an area.
//!
//! Containers carry their loot table, not items. Each write of them gives new loot, so restoring
//! an area refills its chests; what a container held before is lost, and an undo that puts it
//! back doubles what players took meanwhile. Spawn the [entities](Area::entities) once per write,
//! after removing those that are there: item frames and minecarts with chests carry items or loot.

use std::time::Duration;

use soulshale_abi::worldgen::{self as abi, area_flag, area_limits, area_update};
use soulshale_abi::{self, BlockPos};

use crate::chunk::{ChunkRead, ChunkSections};
use crate::error::Result;
use crate::nbt::{Compound, Nbt};
use crate::raw;
use crate::world::World;

/// The chunks of an area: `width` along X and `depth` along Z (1 to 32 each) from the chunk
/// (`x`, `z`) on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AreaChunks {
    /// The X of the lowest chunk.
    pub x: i32,
    /// The Z of the lowest chunk.
    pub z: i32,
    /// Chunks along X.
    pub width: u32,
    /// Chunks along Z.
    pub depth: u32,
}

impl AreaChunks {
    /// The chunks as (x, z).
    pub fn iter(self) -> impl Iterator<Item = (i32, i32)> {
        let zs = move |x| (0..self.depth).map(move |dz| (x, self.z.wrapping_add_unsigned(dz)));
        (0..self.width).flat_map(move |dx| zs(self.x.wrapping_add_unsigned(dx)))
    }
}

/// How an area is generated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AreaOptions {
    seed: Option<i64>,
    without_structures: bool,
}

impl AreaOptions {
    /// As the world generates: its seed, with structures if it has them.
    pub const fn new() -> AreaOptions {
        AreaOptions {
            seed: None,
            without_structures: false,
        }
    }

    /// Another seed. The first [`Area::generate`] builds its generator, which takes up to about
    /// a second and some MiB; areas of one world with the same seed share it.
    #[must_use]
    pub const fn seed(mut self, seed: i64) -> AreaOptions {
        self.seed = Some(seed);
        self
    }

    /// No structures.
    #[must_use]
    pub const fn without_structures(mut self) -> AreaOptions {
        self.without_structures = true;
        self
    }
}

/// How far an area is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AreaProgress {
    /// The steps done.
    pub done: u32,
    /// All steps, those of the chunks around the area included.
    pub total: u32,
}

impl AreaProgress {
    /// Whether the area can be read.
    pub const fn finished(self) -> bool {
        self.done == self.total
    }
}

/// What a finished chunk leaves to the live world. In the world Vanilla does it when the chunk
/// becomes live; without it a spring stays still and some fences do not connect.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct AreaUpdates {
    /// Blocks and fluids to work out from their neighbours.
    pub marks: Vec<BlockPos>,
    /// Blocks with a scheduled tick.
    pub block_ticks: Vec<BlockPos>,
    /// Fluids with a scheduled tick.
    pub fluid_ticks: Vec<BlockPos>,
}

/// Chunks generated apart from the world ([the module](self)); dropped, it is freed.
#[derive(Debug)]
pub struct Area(u64);

impl World {
    /// Opens an area for this world's generator; cheap, [`Area::generate`] does the work.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Unsupported`](crate::ErrorCode::Unsupported) when the generator cannot run
    /// apart from its world: a debug world's, a plugin's that does not allow it
    /// ([`Generator::areas`](crate::slots::Generator::areas)), and any plugin's with another
    /// seed. [`ErrorCode::Limit`](crate::ErrorCode::Limit) for more than 32 chunks on a side or
    /// more areas, chunks or other seeds than the server allows at once ([`area_limits`]).
    /// [`ErrorCode::InvalidArgument`](crate::ErrorCode::InvalidArgument) for no chunks or chunks
    /// outside the world.
    pub fn open_area(&self, chunks: AreaChunks, options: AreaOptions) -> Result<Area> {
        let mut flags = 0;
        if options.seed.is_some() {
            flags |= area_flag::SEED;
        }
        if options.without_structures {
            flags |= area_flag::NO_STRUCTURES;
        }
        raw::worldgen::area_open(
            self.0,
            &abi::AreaSpec {
                size: soulshale_abi::size_of::<abi::AreaSpec>(),
                x: chunks.x,
                z: chunks.z,
                width: chunks.width,
                depth: chunks.depth,
                flags,
                seed: options.seed.unwrap_or_default(),
            },
        )
        .map(Area)
    }
}

impl Area {
    /// The area's handle, for the calls in [`raw::worldgen`].
    pub fn handle(&self) -> u64 {
        self.0
    }

    /// Generates for about `time` (rounded up to milliseconds, at most a second) and says how
    /// far the area is; call it until that is [finished](AreaProgress::finished).
    ///
    /// It can take up to one step longer, mostly a few milliseconds. While as many calls work
    /// as the server lets (half its chunk workers), it waits for its turn within `time`.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WrongOwner`](crate::ErrorCode::WrongOwner) in a callback,
    /// [`crate::scheduler::run_async`] included, when the world's generation calls plugins (a
    /// plugin's generator, chunk populators): use a thread of your own there. So a WebAssembly
    /// plugin, which has none, cannot generate areas of such a world.
    /// [`ErrorCode::Other`](crate::ErrorCode::Other) once generating failed: the area stays
    /// without chunks. [`ErrorCode::NotFound`](crate::ErrorCode::NotFound) when its world was
    /// unloaded.
    pub fn generate(&mut self, time: Duration) -> Result<AreaProgress> {
        let progress = raw::worldgen::area_generate(self.0, millis(time))?;
        Ok(AreaProgress {
            done: progress.done,
            total: progress.total,
        })
    }

    /// Reads whole sections of a chunk into `out`, as
    /// [`WorldMut::read_chunk`](crate::WorldMut::read_chunk) reads a loaded one, on any thread.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::WrongPhase`](crate::ErrorCode::WrongPhase) before the area is finished,
    /// [`ErrorCode::InvalidArgument`](crate::ErrorCode::InvalidArgument) for a chunk outside the
    /// area, a section outside the world's height or [`ChunkRead::load`], which has no meaning
    /// here. `out` is empty after an error.
    pub fn read_chunk(
        &self,
        x: i32,
        z: i32,
        sections: impl IntoIterator<Item = i32>,
        read: ChunkRead,
        out: &mut ChunkSections,
    ) -> Result<()> {
        out.read((x, z), sections, read, |data| {
            // SAFETY: `ChunkSections` built the record from buffers it lends for the call.
            unsafe { raw::worldgen::area_read(self.0, data) }
        })
    }

    /// What the chunk (`x`, `z`) leaves to the live world; run it once its blocks and those of
    /// the chunks around it are written. Fails as [`Area::read_chunk`].
    pub fn updates(&self, x: i32, z: i32) -> Result<AreaUpdates> {
        let mut updates = AreaUpdates::default();
        raw::worldgen::area_updates(self.0, x, z, &mut |update| match update.kind {
            area_update::MARK => updates.marks.push(update.pos),
            area_update::BLOCK_TICK => updates.block_ticks.push(update.pos),
            area_update::FLUID_TICK => updates.fluid_ticks.push(update.pos),
            _ => {}
        })?;
        Ok(updates)
    }

    /// The entities generation put into the chunk (`x`, `z`), such as villagers, shulkers and
    /// item frames: each with its `id` and `Pos` and without a `UUID`. The animals a new chunk
    /// gets are not among them. Fails as [`Area::read_chunk`].
    pub fn entities(&self, x: i32, z: i32) -> Result<Vec<Compound>> {
        let mut root = Compound::from_bytes(&raw::worldgen::area_entities(self.0, x, z)?)?;
        let Some(Nbt::List(list)) = root.remove("entities") else {
            return Ok(Vec::new());
        };
        let compound = |entity| match entity {
            Nbt::Compound(entity) => Some(entity),
            _ => None,
        };
        Ok(list.into_iter().filter_map(compound).collect())
    }
}

impl Drop for Area {
    fn drop(&mut self) {
        let _ = raw::worldgen::area_release(self.0);
    }
}

/// `time` in the milliseconds one call takes.
fn millis(time: Duration) -> u32 {
    let millis = time.as_nanos().div_ceil(1_000_000);
    u32::try_from(millis)
        .unwrap_or(u32::MAX)
        .clamp(1, area_limits::MAX_MILLIS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_chunks_are_as_the_host_takes_them() {
        assert_eq!(millis(Duration::ZERO), 1);
        assert_eq!(millis(Duration::from_micros(1001)), 2);
        assert_eq!(millis(Duration::from_millis(50)), 50);
        assert_eq!(millis(Duration::MAX), area_limits::MAX_MILLIS);
        let chunks = AreaChunks {
            x: -1,
            z: 4,
            width: 2,
            depth: 2,
        };
        let all: Vec<_> = chunks.iter().collect();
        assert_eq!(all, [(-1, 4), (-1, 5), (0, 4), (0, 5)]);
    }
}
