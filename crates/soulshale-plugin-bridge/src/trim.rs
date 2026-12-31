//! `soulshale.trim` for plugins: the world storage of trims ([`TrimPorts`], implemented by the
//! server). The bridge checks what plugins pass (worlds, ids of trims, chunks, labels, JSON);
//! the server reads and changes the world's records.

use soulshale_abi::trim::{
    TrimArea, TrimChunk, TrimJobSpec, TrimPlacesSpec, TrimRegion, TrimRemoved, TrimRestored,
    TrimRun, TrimWorld, trim_folder,
};
use soulshale_abi::{WorldHandle, status};
use soulshale_base::ChunkPos;
use soulshale_base::hash::FxHashSet;
use soulshale_plugin_host::api::{Caller, Error, Result, TrimGlobal};
use soulshale_plugin_host::{TrimPlacesReply, TrimReply};
use soulshale_server_state::WorldId;

use super::Services;

/// Largest `run.json` a plugin writes.
const MAX_RUN_JSON: usize = 64 << 20;

/// Chunks of a region.
const REGION_CHUNKS: usize = 32 * 32;

/// The most chunks of a job ([`TrimGlobal::begin_remove_chosen`]).
const JOB_CHUNKS: usize = 16 * REGION_CHUNKS;

/// A trim in a world's undo store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredRun {
    /// Its id.
    pub id: String,
    /// When it was made, in seconds since 1970.
    pub created: u64,
    /// Bytes of its undo store.
    pub bytes: u64,
}

/// The trim a removal in the background goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrimTo {
    /// This one of the plugin.
    Run(String),
    /// A new one with this `run.json`, a JSON object.
    New(serde_json::Value),
}

/// The chunks whose places a plugin asks for, a rectangle with its corners.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlacesRect {
    /// The corner with the smallest coordinates.
    pub min: ChunkPos,
    /// The corner with the largest ones, not below `min`.
    pub max: ChunkPos,
}

impl PlacesRect {
    /// Every chunk of a world.
    pub const WORLD: Self = Self {
        min: ChunkPos::new(i32::MIN, i32::MIN),
        max: ChunkPos::new(i32::MAX, i32::MAX),
    };

    /// Whether a chunk of `area` is in it.
    pub fn touches(&self, area: &TrimArea) -> bool {
        let near = |at: i32, min: i32, max: i32| {
            at.saturating_add(area.radius) >= min && at.saturating_sub(area.radius) <= max
        };
        near(area.x, self.min.x, self.max.x) && near(area.z, self.min.z, self.max.z)
    }
}

/// The world storage of trims, implemented by the server. Every function may block for files;
/// `places`, `remove`, `remove_chosen`, `restore` and `backup` wait for the world too.
pub trait TrimPorts: Send + Sync {
    /// Facts about a world for a trim.
    fn world(&self, world: WorldId) -> Result<TrimWorld>;
    /// The id of the plugin generator of a world; empty for the server's own.
    fn generator(&self, world: WorldId) -> Result<String>;
    /// The regions with a file in `folder` (`region` or `poi`).
    fn regions(&self, world: WorldId, folder: &str) -> Result<Vec<(i32, i32)>>;
    /// The stored chunks of a region with what the rules say.
    fn scan_region(
        &self,
        world: WorldId,
        region: (i32, i32),
        max_inhabited_ticks: i64,
    ) -> Result<Vec<TrimChunk>>;
    /// The areas around places of players, the spawns and the players in the world, each once.
    fn places(
        &self,
        world: WorldId,
        protect_radius: i32,
        spawn_radius: i32,
    ) -> Result<Vec<TrimArea>>;
    /// The areas around places of players in a POI region.
    fn poi_places(
        &self,
        world: WorldId,
        region: (i32, i32),
        protect_radius: i32,
    ) -> Result<Vec<TrimArea>>;
    /// Makes a trim of `plugin` in the undo store; its id. The functions below find a trim only
    /// for the plugin that made it, or when nobody knows who did.
    fn run_create(&self, plugin: &str, world: WorldId) -> Result<String>;
    /// The ids of the trims in the undo store, oldest first.
    fn runs(&self, plugin: &str, world: WorldId) -> Result<Vec<String>>;
    /// Facts about a trim.
    fn run_info(&self, plugin: &str, world: WorldId, run: &str) -> Result<StoredRun>;
    /// The dimension key of a world.
    fn dimension_of(&self, world: WorldId) -> Result<String>;
    /// A trim's `run.json`.
    fn run_read(&self, plugin: &str, world: WorldId, run: &str) -> Result<Vec<u8>>;
    /// Replaces a trim's `run.json` with a JSON object.
    fn run_write(
        &self,
        plugin: &str,
        world: WorldId,
        run: &str,
        json: serde_json::Value,
    ) -> Result<()>;
    /// Deletes a trim's undo store; `BUSY` while a removal or undo of the world goes on, with
    /// `wait` after up to a minute, else at once.
    fn run_remove(&self, plugin: &str, world: WorldId, run: &str, wait: bool) -> Result<()>;
    /// Removes `chunks` (with their stamps) of `region` into trim `run`.
    fn remove(
        &self,
        plugin: &str,
        world: WorldId,
        run: &str,
        region: (i32, i32),
        chunks: Vec<(ChunkPos, u64)>,
        max_inhabited_ticks: i64,
    ) -> Result<TrimRemoved>;
    /// Removes `chunks` of `region`, chosen by an operator, into trim `run`; `results` gets why
    /// each stayed.
    fn remove_chosen(
        &self,
        plugin: &str,
        world: WorldId,
        run: &str,
        region: (i32, i32),
        chunks: &[ChunkPos],
        results: &mut [u32],
    ) -> Result<TrimRemoved>;
    /// The number of undo files of a trim.
    fn undo_files(&self, plugin: &str, world: WorldId, run: &str) -> Result<u32>;
    /// Puts back the chunks of undo file `index` of a trim.
    fn restore(&self, plugin: &str, world: WorldId, run: &str, index: u32) -> Result<TrimRestored>;
    /// Removes `chunks` (each once) in the background as [`Self::remove_chosen`] does; `reply` gets
    /// the end unless this fails.
    fn begin_remove_chosen(
        &self,
        plugin: &str,
        world: WorldId,
        to: TrimTo,
        chunks: Vec<ChunkPos>,
        reply: TrimReply,
    ) -> Result<()>;
    /// Puts back every undo file of a trim in the background; `reply` gets the end unless this
    /// fails.
    fn begin_restore(
        &self,
        plugin: &str,
        world: WorldId,
        run: &str,
        reply: TrimReply,
    ) -> Result<()>;
    /// Lists what of [`Self::places`] touches `rect` in the background; `reply` gets it unless this
    /// fails.
    fn begin_places(
        &self,
        plugin: &str,
        world: WorldId,
        rect: PlacesRect,
        protect_radius: i32,
        spawn_radius: i32,
        reply: TrimPlacesReply,
    ) -> Result<()>;
    /// Makes the named backup `label` (or waits for the running one); blocks.
    fn backup(&self, label: &str) -> Result<()>;
    /// Whether the last ticks used most of their time.
    fn busy(&self) -> bool;
}

impl Services {
    /// The server's trim storage and the world of `handle`.
    fn trim_world(
        &self,
        handle: WorldHandle,
    ) -> Result<(std::sync::Arc<dyn super::PluginFrame>, WorldId)> {
        let frame = self.live()?;
        let world = super::owners::world_of(&*frame, handle)
            .ok_or_else(|| Error::not_found("the world is not loaded"))?;
        Ok((frame, world))
    }
}

/// Refuses a call that waits for a world's tick where that tick may wait for the caller: in a
/// callback, and with a plugin's lock (`run_async` of a serialized plugin, a child plugin). Before
/// anything else, so that nothing of a trim is begun.
fn may_wait_for_world(caller: Caller<'_>) -> Result<()> {
    if caller.may_wait_for_world() {
        return Ok(());
    }
    let why = if caller.sandboxed() {
        "this call waits for the world, which may wait for the plugin meanwhile: a plugin that \
         another one hosts cannot make it"
    } else {
        "this call waits for the world, which may wait for the plugin meanwhile: make it on a \
         thread of the plugin's own or in run_concurrent"
    };
    Err(Error::new(status::WRONG_OWNER, why))
}

/// An id of a trim as the server makes them: `0-9`, `a-z`, `A-Z`, `-` and `_`, never a path.
fn run_id(run: &str) -> Result<&str> {
    let ok = !run.is_empty()
        && run.len() <= 64
        && run
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if ok {
        Ok(run)
    } else {
        Err(Error::not_found("no trim with that id"))
    }
}

/// The `run.json` a plugin passes, checked.
fn run_json(json: &[u8]) -> Result<serde_json::Value> {
    if json.len() > MAX_RUN_JSON {
        return Err(Error::invalid("run.json is larger than 64 MiB"));
    }
    let value: serde_json::Value =
        serde_json::from_slice(json).map_err(|e| Error::invalid(e.to_string()))?;
    if value.is_object() {
        Ok(value)
    } else {
        Err(Error::invalid("run.json must be a JSON object"))
    }
}

/// Refuses a list that names a chunk twice.
fn each_once(chunks: &[ChunkPos]) -> Result<()> {
    let mut seen = FxHashSet::default();
    if chunks.iter().all(|&pos| seen.insert(pos)) {
        Ok(())
    } else {
        Err(Error::invalid("a chunk is named twice"))
    }
}

/// The chunks of a background job: 1 to [`JOB_CHUNKS`], each once and inside the world.
fn job_chunks(chunks: &[i64]) -> Result<Vec<ChunkPos>> {
    if chunks.is_empty() || chunks.len() > JOB_CHUNKS {
        return Err(Error::invalid("a job has 1 to 16384 chunks"));
    }
    let chunks: Vec<ChunkPos> = chunks.iter().map(|&c| ChunkPos::from_long(c)).collect();
    for c in &chunks {
        super::bounds::valid_chunk(c.x, c.z)?;
    }
    each_once(&chunks)?;
    Ok(chunks)
}

/// The chunks a plugin passes, checked: all of one region, at most a region's worth.
fn region_chunks(chunks: &[i64]) -> Result<RegionChunks> {
    if chunks.len() > REGION_CHUNKS {
        return Err(Error::invalid("more chunks than a region has"));
    }
    let list: Vec<ChunkPos> = chunks.iter().map(|&c| ChunkPos::from_long(c)).collect();
    let Some(first) = list.first() else {
        return Ok(None);
    };
    let region = (first.x >> 5, first.z >> 5);
    if list.iter().any(|pos| (pos.x >> 5, pos.z >> 5) != region) {
        return Err(Error::invalid("the chunks are not all of one region"));
    }
    Ok(Some((region, list)))
}

/// The region and the chunks of a removal; `None` for no chunks.
type RegionChunks = Option<((i32, i32), Vec<ChunkPos>)>;

/// The answer to a removal of no chunks.
const NONE_REMOVED: TrimRemoved = TrimRemoved {
    size: size_of::<TrimRemoved>() as u32,
    removed: 0,
    freed: 0,
    gone: 0,
};

impl TrimGlobal for Services {
    fn world(&self, _caller: &Caller<'_>, world: WorldHandle) -> Result<TrimWorld> {
        let (frame, world) = self.trim_world(world)?;
        frame.trim().world(world)
    }

    fn generator(&self, _caller: &Caller<'_>, world: WorldHandle) -> Result<String> {
        let (frame, world) = self.trim_world(world)?;
        frame.trim().generator(world)
    }

    fn regions(
        &self,
        _caller: &Caller<'_>,
        world: WorldHandle,
        folder: u32,
        out: &mut dyn FnMut(&TrimRegion),
    ) -> Result<()> {
        let folder = match folder {
            trim_folder::REGION => "region",
            trim_folder::POI => "poi",
            _ => return Err(Error::invalid("unknown folder")),
        };
        let (frame, world) = self.trim_world(world)?;
        for (x, z) in frame.trim().regions(world, folder)? {
            out(&TrimRegion {
                size: size_of::<TrimRegion>() as u32,
                x,
                z,
            });
        }
        Ok(())
    }

    fn scan_region(
        &self,
        _caller: &Caller<'_>,
        world: WorldHandle,
        x: i32,
        z: i32,
        max_inhabited_ticks: i64,
        out: &mut dyn FnMut(&TrimChunk),
    ) -> Result<()> {
        let (frame, world) = self.trim_world(world)?;
        for chunk in frame
            .trim()
            .scan_region(world, (x, z), max_inhabited_ticks)?
        {
            out(&chunk);
        }
        Ok(())
    }

    fn places(
        &self,
        caller: &Caller<'_>,
        world: WorldHandle,
        protect_radius: i32,
        spawn_radius: i32,
        out: &mut dyn FnMut(&TrimArea),
    ) -> Result<()> {
        may_wait_for_world(*caller)?;
        let (frame, world) = self.trim_world(world)?;
        for area in frame.trim().places(world, protect_radius, spawn_radius)? {
            out(&area);
        }
        Ok(())
    }

    fn poi_places(
        &self,
        _caller: &Caller<'_>,
        world: WorldHandle,
        x: i32,
        z: i32,
        protect_radius: i32,
        out: &mut dyn FnMut(&TrimArea),
    ) -> Result<()> {
        let (frame, world) = self.trim_world(world)?;
        for area in frame.trim().poi_places(world, (x, z), protect_radius)? {
            out(&area);
        }
        Ok(())
    }

    fn run_create(&self, caller: &Caller<'_>, world: WorldHandle) -> Result<String> {
        let (frame, world) = self.trim_world(world)?;
        frame.trim().run_create(caller.id(), world)
    }

    fn dimension(&self, _caller: &Caller<'_>, world: WorldHandle) -> Result<String> {
        let (frame, world) = self.trim_world(world)?;
        frame.trim().dimension_of(world)
    }

    fn runs(&self, caller: &Caller<'_>, world: WorldHandle) -> Result<String> {
        let (frame, world) = self.trim_world(world)?;
        Ok(frame.trim().runs(caller.id(), world)?.join("\n"))
    }

    fn run_info(&self, caller: &Caller<'_>, world: WorldHandle, run: &str) -> Result<TrimRun> {
        let (frame, world) = self.trim_world(world)?;
        let run = frame.trim().run_info(caller.id(), world, run_id(run)?)?;
        Ok(TrimRun {
            size: size_of::<TrimRun>() as u32,
            created: run.created,
            bytes: run.bytes,
        })
    }

    fn run_read(&self, caller: &Caller<'_>, world: WorldHandle, run: &str) -> Result<Vec<u8>> {
        let (frame, world) = self.trim_world(world)?;
        frame.trim().run_read(caller.id(), world, run_id(run)?)
    }

    fn run_write(
        &self,
        caller: &Caller<'_>,
        world: WorldHandle,
        run: &str,
        json: &[u8],
    ) -> Result<()> {
        let value = run_json(json)?;
        let (frame, world) = self.trim_world(world)?;
        frame
            .trim()
            .run_write(caller.id(), world, run_id(run)?, value)
    }

    fn run_remove(&self, caller: &Caller<'_>, world: WorldHandle, run: &str) -> Result<()> {
        let (frame, world) = self.trim_world(world)?;
        frame.trim().run_remove(
            caller.id(),
            world,
            run_id(run)?,
            caller.may_wait_for_world(),
        )
    }

    fn remove(
        &self,
        caller: &Caller<'_>,
        world: WorldHandle,
        run: &str,
        chunks: &[i64],
        stamps: &[u64],
        max_inhabited_ticks: i64,
    ) -> Result<TrimRemoved> {
        may_wait_for_world(*caller)?;
        let run = run_id(run)?;
        let (frame, world) = self.trim_world(world)?;
        if chunks.len() != stamps.len() {
            return Err(Error::invalid("stamps has another length than chunks"));
        }
        let Some((region, chunks)) = region_chunks(chunks)? else {
            return Ok(NONE_REMOVED);
        };
        let chunks = chunks.into_iter().zip(stamps.iter().copied()).collect();
        let plugin = caller.id();
        frame
            .trim()
            .remove(plugin, world, run, region, chunks, max_inhabited_ticks)
    }

    fn remove_chosen(
        &self,
        caller: &Caller<'_>,
        world: WorldHandle,
        run: &str,
        chunks: &[i64],
        results: &mut [u32],
    ) -> Result<TrimRemoved> {
        may_wait_for_world(*caller)?;
        let run = run_id(run)?;
        let (frame, world) = self.trim_world(world)?;
        if chunks.len() != results.len() {
            return Err(Error::invalid("results has another length than chunks"));
        }
        let Some((region, chunks)) = region_chunks(chunks)? else {
            return Ok(NONE_REMOVED);
        };
        each_once(&chunks)?;
        frame
            .trim()
            .remove_chosen(caller.id(), world, run, region, &chunks, results)
    }

    fn begin_remove_chosen(
        &self,
        caller: &Caller<'_>,
        world: WorldHandle,
        run: &str,
        json: &[u8],
        chunks: &[i64],
        spec: &TrimJobSpec,
    ) -> Result<()> {
        let to = match (run, json) {
            ("", []) => TrimTo::New(serde_json::json!({})),
            ("", json) => TrimTo::New(run_json(json)?),
            (run, []) => TrimTo::Run(run_id(run)?.to_owned()),
            _ => return Err(Error::invalid("run.json is only for a new trim")),
        };
        let chunks = job_chunks(chunks)?;
        let (frame, world) = self.trim_world(world)?;
        caller.trim_job(spec, |reply| {
            (frame.trim()).begin_remove_chosen(caller.id(), world, to, chunks, reply)
        })
    }

    fn begin_restore(
        &self,
        caller: &Caller<'_>,
        world: WorldHandle,
        run: &str,
        spec: &TrimJobSpec,
    ) -> Result<()> {
        let run = run_id(run)?;
        let (frame, world) = self.trim_world(world)?;
        caller.trim_job(spec, |reply| {
            (frame.trim()).begin_restore(caller.id(), world, run, reply)
        })
    }

    fn begin_places(
        &self,
        caller: &Caller<'_>,
        world: WorldHandle,
        protect_radius: i32,
        spawn_radius: i32,
        spec: &TrimPlacesSpec,
    ) -> Result<()> {
        let (frame, world) = self.trim_world(world)?;
        caller.trim_places(spec, |reply| {
            let rect = PlacesRect {
                min: ChunkPos::new(spec.min_x, spec.min_z),
                max: ChunkPos::new(spec.max_x, spec.max_z),
            };
            if rect.min.x > rect.max.x || rect.min.z > rect.max.z {
                return Err(Error::invalid(
                    "the rectangle's smallest chunk is above its largest",
                ));
            }
            let trim = frame.trim();
            trim.begin_places(
                caller.id(),
                world,
                rect,
                protect_radius,
                spawn_radius,
                reply,
            )
        })
    }

    fn undo_files(&self, caller: &Caller<'_>, world: WorldHandle, run: &str) -> Result<u32> {
        let (frame, world) = self.trim_world(world)?;
        frame.trim().undo_files(caller.id(), world, run_id(run)?)
    }

    fn restore(
        &self,
        caller: &Caller<'_>,
        world: WorldHandle,
        run: &str,
        index: u32,
    ) -> Result<TrimRestored> {
        may_wait_for_world(*caller)?;
        let (frame, world) = self.trim_world(world)?;
        frame
            .trim()
            .restore(caller.id(), world, run_id(run)?, index)
    }

    fn backup(&self, caller: &Caller<'_>, label: &str) -> Result<()> {
        may_wait_for_world(*caller)?;
        let ok = !label.is_empty()
            && label.len() <= 32
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !ok {
            return Err(Error::invalid(
                "a label is a-z, 0-9 and -, at most 32 bytes",
            ));
        }
        self.live()?.trim().backup(label)
    }

    fn busy(&self, _caller: &Caller<'_>) -> Result<bool> {
        Ok(self.live()?.trim().busy())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_ids_are_never_paths() {
        assert!(run_id("20261213-155700").is_ok());
        for bad in ["", "..", "../x", "a/b", "a\\b", "a.b", &"x".repeat(65)] {
            assert!(run_id(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_job_takes_chunks_of_the_world_once() {
        let pack = |x: i32, z: i32| ChunkPos::new(x, z).as_long();
        let code = |chunks: &[i64]| job_chunks(chunks).map_err(|e| e.code);
        let edges = [pack(-1_875_000, 1_874_999), pack(1_874_999, -1_875_000)];
        assert_eq!(code(&edges).map(|c| c.len()), Ok(2));
        for outside in [(-1_875_001, 0), (0, 1_875_000), (i32::MIN, i32::MAX)] {
            let chunks = [pack(0, 0), pack(outside.0, outside.1)];
            assert_eq!(code(&chunks), Err(status::INVALID_ARGUMENT), "{outside:?}");
        }
        let many: Vec<i64> = (0..=16_384).map(|x| pack(x, 0)).collect();
        for bad in [&[], &many[..], &[pack(1, 1); 2]] {
            assert_eq!(code(bad), Err(status::INVALID_ARGUMENT));
        }
    }

    #[test]
    fn chunks_must_lie_in_the_region() {
        let pack = |x: i32, z: i32| ChunkPos::new(x, z).as_long();
        let ok = region_chunks(&[pack(-1, 64), pack(-32, 95)]).unwrap();
        let list = vec![ChunkPos::new(-1, 64), ChunkPos::new(-32, 95)];
        assert_eq!(ok, Some(((-1, 2), list)));
        assert!(region_chunks(&[pack(-1, 64), pack(0, 64)]).is_err());
        assert!(region_chunks(&[pack(0, 0); 1025]).is_err());
        assert_eq!(region_chunks(&[]).unwrap(), None);
    }
}
