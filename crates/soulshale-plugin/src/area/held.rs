//! Copies of chunks that are not loaded yet: requested, held until all are there, copied at once.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use soulshale_abi::worldgen::area_limits;

use super::{Area, AreaChunks, AreaCopy};
use crate::Ctx;
use crate::error::{Error, ErrorCode, Result};
use crate::world::{ChunkHold, World};

type Run = Box<dyn FnOnce(Result<Area>) -> Result<()> + Send>;

/// The chunks on their way.
struct Loading {
    /// Those whose request has not ended.
    left: usize,
    holds: Vec<ChunkHold>,
    /// The chunks are copied or given up: a hold that comes now is let go at once.
    over: bool,
    run: Option<Run>,
}

/// Ends the holds and drops what has not run, outside of the lock.
fn let_go(loading: &Mutex<Loading>) {
    let ended = {
        let mut loading = lock(loading);
        loading.over = true;
        (std::mem::take(&mut loading.holds), loading.run.take())
    };
    drop(ended);
}

fn lock(loading: &Mutex<Loading>) -> MutexGuard<'_, Loading> {
    loading.lock().unwrap_or_else(PoisonError::into_inner)
}

impl World {
    /// [`WorldMut::copy_area`](crate::WorldMut::copy_area) of chunks that need not be loaded: loads
    /// and holds them, copies them all in one go on the world's owner, so they show one moment,
    /// and lets them go. From any thread, without waiting. With `generate` it generates, and the
    /// world later saves, chunks that never were.
    ///
    /// `f` runs once on the world's owner: hand the area to a background task there. It is dropped
    /// unrun with the plugin, and when this call fails.
    ///
    /// ```no_run
    /// use soulshale_plugin::area::{AreaChunks, AreaCopy};
    /// use soulshale_plugin::{Result, World, scheduler};
    ///
    /// fn look(world: World, chunks: AreaChunks) -> Result<()> {
    ///     world.load_area(chunks, AreaCopy::new(), false, move |area| {
    ///         let area = area?;
    ///         scheduler::run_concurrent(move || println!("{:?}", area.entities(chunks.x, chunks.z)))?;
    ///         Ok(())
    ///     })
    /// }
    /// ```
    ///
    /// With [`AreaCopy::block_entities`] the area has the containers' real contents. The world goes
    /// on while the plugin works: written back later, or somewhere else, an old copy doubles what
    /// players took out since and deletes what they put in. Compare with the world before writing.
    ///
    /// # Errors
    ///
    /// Of this call: [`ErrorCode::Limit`] for more than 400 chunks, more than 32 on a side, or more
    /// than the plugin may still hold
    /// ([`MAX_HOLDS`](soulshale_abi::chunks::chunk_limits::MAX_HOLDS)),
    /// [`ErrorCode::InvalidArgument`] for no chunks or chunks outside the world,
    /// [`ErrorCode::NotFound`] when the world is not loaded. Nothing stays held then.
    ///
    /// `f` gets those of [`WorldMut::copy_area`](crate::WorldMut::copy_area):
    /// [`ErrorCode::NotLoaded`] when a chunk was never generated (without `generate`) or cannot be
    /// read, [`ErrorCode::Busy`] while there are too many areas, and any other when the world was
    /// unloaded meanwhile; `f` then runs on the global owner.
    pub fn load_area(
        &self,
        chunks: AreaChunks,
        copy: AreaCopy,
        generate: bool,
        f: impl FnOnce(Result<Area>) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let count = u64::from(chunks.width) * u64::from(chunks.depth);
        if count == 0 {
            return Err(Error::new(
                ErrorCode::InvalidArgument,
                "an area has at least one chunk",
            ));
        }
        if count > area_limits::MAX_COPY.into()
            || chunks.width.max(chunks.depth) > area_limits::MAX_SIDE
        {
            return Err(Error::new(
                ErrorCode::Limit,
                "a copy has at most 400 chunks, 32 on a side",
            ));
        }
        let loading = Arc::new(Mutex::new(Loading {
            left: chunks.iter().count(),
            holds: Vec::new(),
            over: false,
            run: Some(Box::new(f)),
        }));
        for (x, z) in chunks.iter() {
            let (world, all) = (*self, Arc::clone(&loading));
            let arrived = move |ctx: &Ctx<'_>| {
                let run = {
                    let mut loading = lock(&all);
                    loading.left -= 1;
                    if loading.left > 0 {
                        return Ok(());
                    }
                    loading.run.take()
                };
                let area = ctx.world(world.0).copy_area(chunks, copy);
                let_go(&all);
                run.map_or(Ok(()), |run| run(area))
            };
            match self.hold_chunk(x, z, generate, arrived) {
                // The last chunk can arrive before the call that asked for it has returned.
                Ok(hold) => {
                    let mut loading = lock(&loading);
                    if !loading.over {
                        loading.holds.push(hold);
                    }
                }
                Err(e) => {
                    let_go(&loading);
                    return Err(e);
                }
            }
        }
        Ok(())
    }
}
