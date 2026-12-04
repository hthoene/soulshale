//! `soulshale.chunks` for plugins (ABI 2): how far chunks are loaded, loading and keeping
//! them, snapshots for other threads and whole-section batches.

use soulshale_abi::v2::chunks::ChunkData;
use soulshale_abi::v2::{WorldHandle, status};
use soulshale_plugin_host::v2::{
    Caller, ChunksGlobal, ChunksRead, ChunksWrite, Error, Result, chunks as host_chunks,
};

use super::{LevelView, PluginWorld, ReadWorld, Services, chunk_batch, chunk_state};

/// Whether chunk coordinates are inside the world's coordinate limits.
fn valid_chunk(x: i32, z: i32) -> Result<()> {
    if x.unsigned_abs() < 1_875_000 && z.unsigned_abs() < 1_875_000 {
        Ok(())
    } else {
        Err(Error::invalid("the chunk is outside the world"))
    }
}

impl ChunksGlobal for Services {
    fn capture_nbt(&self, _caller: &Caller<'_>, capture: u64) -> Result<Vec<u8>> {
        let capture = host_chunks::take_capture(capture)
            .ok_or_else(|| Error::not_found("no such chunk capture"))?;
        capture
            .nbt()?
            .ok_or_else(|| Error::not_found("the chunk was never generated"))
    }
}

macro_rules! chunks_read {
    ($ty:ty) => {
        impl ChunksRead for $ty {
            fn state(&self, _world: WorldHandle, x: i32, z: i32) -> Result<u32> {
                Ok(chunk_state::chunk_state(self, x, z)?)
            }

            fn capture(&self, _world: WorldHandle, x: i32, z: i32) -> Result<u64> {
                valid_chunk(x, z)?;
                host_chunks::add_capture(chunk_state::chunk_capture(self, x, z)?)
            }

            fn is_force_loaded(&self, _world: WorldHandle, x: i32, z: i32) -> Result<bool> {
                Ok(self
                    .level()?
                    .forced
                    .contains(soulshale_base::ChunkPos::new(x, z)))
            }

            fn force_loaded(&self, _world: WorldHandle, out: &mut dyn FnMut(&i64)) -> Result<()> {
                for pos in self.level()?.forced.sorted() {
                    out(&soulshale_game::level::forced::pack(pos));
                }
                Ok(())
            }
        }
    };
}

chunks_read!(PluginWorld<'_>);
chunks_read!(LevelView<'_>);

impl ChunksWrite for PluginWorld<'_> {
    fn load(&mut self, _world: WorldHandle, x: i32, z: i32) -> Result<()> {
        valid_chunk(x, z)?;
        self.0
            .level_mut()
            .load_chunk(soulshale_base::ChunkPos::new(x, z));
        Ok(())
    }

    fn set_force_loaded(
        &mut self,
        _world: WorldHandle,
        x: i32,
        z: i32,
        loaded: bool,
    ) -> Result<()> {
        valid_chunk(x, z)?;
        Ok(chunk_state::force_load(self, x, z, loaded)?)
    }

    fn unload(&mut self, _world: WorldHandle, x: i32, z: i32, save: bool) -> Result<bool> {
        valid_chunk(x, z)?;
        Ok(self
            .0
            .chunks_mut()
            .request_unload(soulshale_base::ChunkPos::new(x, z), save))
    }

    fn refresh(&mut self, _world: WorldHandle, x: i32, z: i32) -> Result<bool> {
        valid_chunk(x, z)?;
        let pos = soulshale_base::ChunkPos::new(x, z);
        if chunk_state::chunk_state(self, x, z)? == soulshale_abi::chunk_state::UNLOADED {
            return Ok(false);
        }
        for (_, player) in self.0.level_mut().entities.players.iter_mut() {
            player.connection.chunks.resend(pos);
        }
        Ok(true)
    }

    fn set_ticket(&mut self, _world: WorldHandle, x: i32, z: i32, held: bool) -> Result<()> {
        valid_chunk(x, z)?;
        // The ticket is the calling plugin's: the one whose callback runs on this thread.
        let plugin = soulshale_plugin_host::crash::current_plugin()
            .ok_or_else(|| Error::new(status::WRONG_PHASE, "no plugin call"))?;
        Ok(chunk_state::chunk_ticket(self, &plugin, x, z, held)?)
    }

    fn read(&mut self, _world: WorldHandle, data: &mut ChunkData) -> Result<()> {
        // SAFETY: the record comes from the plugin's call, its pointers valid for it.
        unsafe { host_chunks::read_batch(data, |read| Ok(chunk_batch::read_chunk(self, read)?)) }
    }

    fn write(&mut self, _world: WorldHandle, data: &mut ChunkData) -> Result<()> {
        // SAFETY: as in `read`.
        unsafe {
            host_chunks::write_batch(data, |write| Ok(chunk_batch::write_chunk(self, write)?))
        }
    }
}

/// A read-only view writes nothing but reads chunks that are loaded: block
/// entities in a chunk's load event.
impl ChunksWrite for LevelView<'_> {
    fn read(&mut self, _world: WorldHandle, data: &mut ChunkData) -> Result<()> {
        // SAFETY: the record comes from the plugin's call, its pointers valid for it.
        unsafe { host_chunks::read_batch(data, |read| Ok(chunk_batch::read_loaded(self, read)?)) }
    }
}
