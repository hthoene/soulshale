//! `soulshale.trim`: the world storage a plugin needs to remove barely visited chunks with an
//! undo store, or chunks an operator chose. The plugin finds the chunks and decides; only the
//! server changes the world:
//! it removes a chunk on the world's owner only when the chunk is not loaded, no player is near
//! and its records are the ones the plugin looked at, after it wrote them durably into the
//! undo store.

use super::prelude::*;

decl! {
    types {
        /// Since 1.3. Takes how a job ended ([`TrimJobSpec::done`]), on the global owner.
        pub type TrimDoneFn =
            unsafe extern "C" fn(user: *mut c_void, ctx: Ctx, done: *const TrimDone) -> Status;
        /// Since 1.4. Takes the places of a world ([`TrimPlacesSpec::done`]), on the global owner.
        pub type TrimPlacesDoneFn =
            unsafe extern "C" fn(user: *mut c_void, ctx: Ctx, done: *const TrimPlacesDone) -> Status;
    }
    consts {
        /// Why a chunk stays ([`TrimChunk::keep`], [`TrimArea::keep`]).
        pub mod trim_keep: u32 {
            /// It may be removed.
            NONE = 0,
            /// Players spent more time near it than the limit (`InhabitedTime`).
            INHABITED = 1,
            /// A block entity players made or used (signs, filled containers, ...).
            BLOCK_ENTITY = 2,
            /// An entity players made, named, tamed, leashed or left (items, frames, boats, ...).
            ENTITY = 3,
            /// Near a place of players: a respawn point, last position or death location, a lit
            /// portal, a lodestone.
            PROTECTED = 4,
            /// Near a spawn of the world.
            SPAWN = 5,
            /// A player is near it, or it is loaded.
            PLAYER = 6,
            /// It holds data the server does not know (plugins, mods, a newer version).
            UNKNOWN_DATA = 7,
            /// A record of it could not be read.
            UNREADABLE = 8,
            /// Since 1.1. A ticket keeps it loaded (a player's view, `/forceload`, a portal, a
            /// plugin), or it did not unload in time ([`Trim::remove_chosen`]).
            LOADED = 9,
            /// Since 1.1. It was saved while it was being removed: try again
            /// ([`Trim::remove_chosen`]).
            CHANGED = 10,
            /// Since 1.1. Nothing of it is stored ([`Trim::remove_chosen`]).
            MISSING = 11,
        }
        /// The record folders of a dimension ([`Trim::regions`]).
        pub mod trim_folder: u32 {
            /// Chunks (`region/`).
            REGION = 0,
            /// Points of interest (`poi/`).
            POI = 1,
        }
        /// World formats ([`TrimWorld::format`]).
        pub mod trim_format: u32 {
            /// Anvil region files (`.mca`).
            ANVIL = 0,
            /// Soulshale's own format.
            SOULSHALE = 1,
        }
    }
    structs {
        /// Since 1.3. What became of a job of [`Trim::begin_remove_chosen`] or
        /// [`Trim::begin_restore`].
        pub struct TrimDone {
            /// Size of this record in bytes.
            pub size: u32,
            /// [`status::OK`], or why the job ended early, as the blocking function would answer.
            /// What was done before that stays done and is counted below.
            pub status: Status,
            /// The reason beside `status`; empty when it is OK.
            pub message: Str,
            /// The trim: the one given, or the one the job made. Empty when it came to none.
            pub run: Str,
            /// Of a removal, one [`trim_keep`] for each chunk, in the order given;
            /// [`trim_keep::LOADED`] for one the job did not come to. Empty for an undo.
            pub results: Items<u32>,
            /// Chunks removed or put back.
            pub changed: u64,
            /// Of an undo: chunks left as they are ([`TrimRestored::present`]).
            pub present: u64,
            /// Of an undo: undo files that are damaged and were skipped.
            pub damaged: u32,
            /// Non-zero when the world or the server went away: `results` has no meaning, a chunk
            /// may be in the world, in the undo store or in both, which the server settles when
            /// the world opens again.
            pub gone: Bool,
        }
        /// Since 1.3. Who gets the end of a job ([`Trim::begin_remove_chosen`],
        /// [`Trim::begin_restore`]).
        pub struct TrimJobSpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// Runs once with the end; not when the calling plugin or the server stops before.
            pub done: TrimDoneFn,
            /// Frees `user` after `done`, or without it.
            pub drop: Option<DropFn>,
            /// Passed to `done` and `drop`.
            pub user: *mut c_void,
        }
        /// Since 1.4. The answer to [`Trim::begin_places`].
        pub struct TrimPlacesDone {
            /// Size of this record in bytes.
            pub size: u32,
            /// [`status::OK`], or why there are no places: [`status::NOT_FOUND`] when the world is
            /// not loaded any more, [`status::LIMIT`] when more than 65536 areas
            /// touch the rectangle (ask for smaller ones),
            /// [`status::WRONG_PHASE`] when the server stops. Nothing is known to be free then.
            pub status: Status,
            /// The reason beside `status`; empty when it is OK.
            pub message: Str,
            /// What [`Trim::places`] lists and touches the rectangle, all of it or, with another
            /// `status`, nothing: the list is never cut short. The records are `size` bytes apart.
            pub areas: Items<TrimArea>,
            /// Player files of the server that cannot be read, whatever the rectangle: the respawn
            /// points, last positions and death locations of these players are missing in `areas`, so
            /// a chunk in no area may be somebody's home. Tell it to who decides before chunks are
            /// removed; the log names the files. 0 with another `status`.
            pub unread_players: u32,
        }
        /// Since 1.4. Which places of a world to list and who gets them ([`Trim::begin_places`]).
        /// The rectangle is in chunks, its corners belong to it; `i32::MIN` and `i32::MAX` in both
        /// directions stand for the whole world.
        pub struct TrimPlacesSpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// Runs once with the answer; not when the calling plugin or the server stops before.
            pub done: TrimPlacesDoneFn,
            /// Frees `user` after `done`, or without it.
            pub drop: Option<DropFn>,
            /// Passed to `done` and `drop`.
            pub user: *mut c_void,
            /// Smallest chunk X of the rectangle.
            pub min_x: i32,
            /// Smallest chunk Z of the rectangle.
            pub min_z: i32,
            /// Largest chunk X of the rectangle.
            pub max_x: i32,
            /// Largest chunk Z of the rectangle.
            pub max_z: i32,
        }
        /// A world as a trim needs it ([`Trim::world`]).
        pub struct TrimWorld {
            /// Size of this record in bytes.
            pub size: u32,
            /// One of [`trim_format`]: the format of the records in an undo store.
            pub format: u32,
            /// The world's view distance in chunks.
            pub view_distance: i32,
            /// Non-zero when a plugin generator makes its chunks ([`Trim::generator`]): it may not
            /// make removed chunks the same way again, so the server removes none, except the ones
            /// the generator's own plugin chooses ([`Trim::remove_chosen`]). Also in a world of the
            /// server's generator `pattern`, where any plugin may choose them.
            pub plugin_generator: Bool,
            /// Bytes free on the disk of the undo stores; `u64::MAX` when the system does not
            /// tell.
            pub free_bytes: u64,
            /// Non-zero when backups are set up: [`Trim::backup`] makes one.
            pub backups: Bool,
        }
        /// A region of a dimension (32 by 32 chunks).
        pub struct TrimRegion {
            /// Size of this record in bytes.
            pub size: u32,
            /// Region x.
            pub x: i32,
            /// Region z.
            pub z: i32,
        }
        /// A stored chunk as a scan found it ([`Trim::scan_region`]).
        pub struct TrimChunk {
            /// Size of this record in bytes.
            pub size: u32,
            /// Chunk x.
            pub x: i32,
            /// Chunk z.
            pub z: i32,
            /// One of [`trim_keep`]: why the rules keep it, [`trim_keep::NONE`] when they do not.
            pub keep: u32,
            /// The ticks players spent near it (`InhabitedTime`), 0 when unreadable.
            pub inhabited_ticks: i64,
            /// Bytes of its records (chunk, entities, POI).
            pub bytes: u64,
            /// A fingerprint of its records, never 0: [`Trim::remove`] removes the chunk only
            /// while its records still have it (a stamp of 0 there: whatever they hold now,
            /// judged again).
            pub stamp: u64,
        }
        /// Chunks that stay whatever they hold: the square of `radius` chunks around a chunk.
        pub struct TrimArea {
            /// Size of this record in bytes.
            pub size: u32,
            /// Chunk x of the centre.
            pub x: i32,
            /// Chunk z of the centre.
            pub z: i32,
            /// Chebyshev radius in chunks, 0 to 64.
            pub radius: i32,
            /// One of [`trim_keep`]: why they stay.
            pub keep: u32,
        }
        /// What [`Trim::remove`] did.
        pub struct TrimRemoved {
            /// Size of this record in bytes.
            pub size: u32,
            /// Chunks removed (each is in the undo store).
            pub removed: u64,
            /// Bytes the record files shrank by.
            pub freed: u64,
            /// Non-zero when the world's owner is gone (the server stops, the world unloaded):
            /// nothing was removed; the chunks it wrote into the undo store stay in the world as
            /// well.
            pub gone: Bool,
        }
        /// What [`Trim::restore`] did.
        pub struct TrimRestored {
            /// Size of this record in bytes.
            pub size: u32,
            /// Chunks put back.
            pub restored: u64,
            /// Chunks left as they are: generated again meanwhile, loaded or with players near.
            pub present: u64,
            /// Non-zero when the undo file is damaged and was skipped.
            pub damaged: Bool,
            /// Non-zero when the world's owner is gone: nothing was put back.
            pub gone: Bool,
        }
        /// A trim in the undo store of a world ([`Trim::runs`]).
        pub struct TrimRun {
            /// Size of this record in bytes.
            pub size: u32,
            /// When it was made, in seconds since 1970.
            pub created: u64,
            /// Bytes of its undo store.
            pub bytes: u64,
        }
    }
}

output_by_pointer!(TrimWorld, TrimRemoved, TrimRestored, TrimRun);

interface! {
    /// The world storage of trims: region index, chunk records with their inhabited time,
    /// removal by the world's owner after the undo store has the chunks, the undo store, and
    /// the backup before a first trim.
    ///
    /// Every function is `[global]`. [`Trim::places`], [`Trim::remove`], [`Trim::remove_chosen`],
    /// [`Trim::restore`] and [`Trim::backup`] wait for the world, maybe for long: call them from a
    /// thread of the plugin's own or a background task that runs without the plugin's lock (any of a
    /// concurrent plugin, [`task_flag::CONCURRENT`](crate::scheduler::task_flag::CONCURRENT) in a
    /// serialized one). Anywhere else they answer [`status::WRONG_OWNER`] at once, and always to a
    /// plugin that another one hosts (WebAssembly): the world's tick may wait for the plugin's
    /// lock while they wait for the world. Servers up to 0.1.0-beta.40 could hang there.
    /// [`Trim::begin_remove_chosen`] and [`Trim::begin_restore`] do the same work without a wait,
    /// from everywhere, and since 1.4 [`Trim::begin_places`] that of [`Trim::places`].
    ///
    /// The others wait for no world since 1.3, but read and write files: a background task is the
    /// place for [`Trim::regions`], [`Trim::scan_region`] and [`Trim::poi_places`].
    ///
    /// The undo stores are `trim/` in the server folder, one folder per trim with
    /// the plugin's `run.json` (written through [`Trim::run_write`]) and the records the
    /// server wrote. [`Trim::run_create`], [`Trim::remove`] and [`Trim::remove_chosen`] answer
    /// [`status::UNSUPPORTED`] for worlds whose chunks a plugin generator makes. Since 1.2 the
    /// plugin that registered the generator, by name or in the `chunk-generator` slot, may use
    /// the first and the last there, while the generator is neither missing nor failed;
    /// `bukkit:` generators stay refused. In worlds of the server's generator `pattern`
    /// (`soulshale.worlds` 1.37) the first and the last work for every plugin, [`Trim::remove`]
    /// for none.
    pub interface Trim = "soulshale.trim" (1, 4), export soulshale_trim {
        /// Facts about a world for a trim.
        fn world(plugin: PluginId, world: WorldHandle) -> TrimWorld [global];
        /// The id of the plugin generator that makes the world's chunks; empty for the
        /// server's own generation. `chunk-generator:<plugin id>` for the plugin that fills the
        /// `chunk-generator` slot, in the worlds it generates; servers up to 0.1.0-beta.39 answer
        /// empty there. `pattern` in a world of the server's generator of that name.
        fn generator(plugin: PluginId, world: WorldHandle) -> Str [global];
        /// The world's dimension key, e.g. `minecraft:overworld` (it names the world's undo
        /// stores).
        fn dimension(plugin: PluginId, world: WorldHandle) -> Str [global];
        /// The regions of the world with a file in `folder` ([`trim_folder`]), sorted.
        fn regions(plugin: PluginId, world: WorldHandle, folder: u32) -> Each<TrimRegion> [global];
        /// Every stored chunk of a region with what the rules say about it: chunks players
        /// spent more than `max_inhabited_ticks` near, and chunks with block entities or
        /// entities of players, unknown or unreadable data are kept. Changes nothing.
        fn scan_region(plugin: PluginId, world: WorldHandle, x: i32, z: i32, max_inhabited_ticks: i64) -> Each<TrimChunk> [global];
        /// The chunks that stay around places of players and the spawn: the last positions,
        /// respawn points and death locations of the player files (`protect_radius`), the spawns
        /// of the world (`spawn_radius`) and the players in the world now (the view distance and
        /// two chunks). An area is listed once.
        ///
        /// The spawns are the world's own ([`Worlds::spawn`](crate::worlds::Worlds::spawn)), the
        /// server's (`/setworldspawn`) when it lies in this world, and in the End 0 0 too. Servers
        /// up to 0.1.0-beta.44 leave out the own spawn of the Nether, the End and extra worlds:
        /// ask [`Worlds::spawn`](crate::worlds::Worlds::spawn) there.
        ///
        /// The places of a player whose file cannot be read are missing. Only the log of the server
        /// tells it here; [`Trim::begin_places`] answers with their number
        /// ([`TrimPlacesDone::unread_players`]).
        fn places(plugin: PluginId, world: WorldHandle, protect_radius: i32, spawn_radius: i32) -> Each<TrimArea> [global];
        /// The chunks that stay around the lit portals and lodestones of a POI region
        /// (`protect_radius`), and POI chunks that cannot be read (radius 0).
        fn poi_places(plugin: PluginId, world: WorldHandle, x: i32, z: i32, protect_radius: i32) -> Each<TrimArea> [global];
        /// Makes a new trim in the world's undo store and writes its id. It belongs to the
        /// plugin: for any other plugin it is not in [`Trim::runs`] and every function answers
        /// [`status::NOT_FOUND`]. Trims of servers before 1.1 belong to nobody and are
        /// everybody's.
        fn run_create(plugin: PluginId, world: WorldHandle) -> Str [global];
        /// The ids of the trims in the world's undo store, oldest first, one per line (an id
        /// sorts by its start).
        fn runs(plugin: PluginId, world: WorldHandle) -> Str [global];
        /// When trim `run` was made and the size of its undo store.
        fn run_info(plugin: PluginId, world: WorldHandle, run: Str) -> TrimRun [global];
        /// A trim's `run.json` (UTF-8 JSON); [`status::NOT_FOUND`] for an unknown trim.
        fn run_read(plugin: PluginId, world: WorldHandle, run: Str) -> Bytes [global];
        /// Replaces a trim's `run.json` atomically with a JSON object (at most 64 MiB); the
        /// server keeps its own keys in it (`format`, `plugin`). [`status::INVALID_ARGUMENT`] for anything
        /// but a JSON object.
        fn run_write(plugin: PluginId, world: WorldHandle, run: Str, json: Bytes) [global];
        /// Deletes a trim's undo store: its chunks can no longer be put back. While a removal or
        /// undo runs in the world, or a job that names the trim waits, it answers
        /// [`interop_status::BUSY`](crate::interop::interop_status::BUSY) and deletes nothing: at
        /// once where [`Trim::remove`] would be refused, else after up to a minute. Before 1.3 it
        /// waited everywhere and answered [`status::ERROR`].
        fn run_remove(plugin: PluginId, world: WorldHandle, run: Str) [global];
        /// Removes `chunks` (all of one region, each packed as Vanilla's `ChunkPos.toLong`: x in
        /// the low 32 bits, z in the high ones) of the world into trim `run`: reads their
        /// records again and keeps every chunk whose fingerprint differs from its entry in
        /// `stamps` (the same length; [`TrimChunk::stamp`] of the scan) or that the rules keep
        /// now (`max_inhabited_ticks`), writes the others into the undo store and syncs it, then,
        /// on the world's owner, deletes those that are not loaded, have no player within the
        /// view distance and two chunks and that nobody wrote since they were read; then it
        /// compacts the region's files. [`status::INVALID_ARGUMENT`] for chunks of more than one
        /// region, more than 1024 chunks or `stamps` of another length.
        fn remove(plugin: PluginId, world: WorldHandle, run: Str, chunks: Items<i64>, stamps: Items<u64>, max_inhabited_ticks: i64) -> TrimRemoved [global];
        /// The number of undo files of trim `run` (one per region it removed chunks of).
        fn undo_files(plugin: PluginId, world: WorldHandle, run: Str) -> u32 [global];
        /// Puts back the chunks of undo file `index` of trim `run` where the world holds none
        /// now, on the world's owner, where they are not loaded and have no player near. Each
        /// comes back once: the file does not hold it any more afterwards.
        /// [`status::ERROR`] when the world's format changed since the trim.
        fn restore(plugin: PluginId, world: WorldHandle, run: Str, index: u32) -> TrimRestored [global];
        /// Makes a named backup (`label`: `a-z`, `0-9`, `-`, at most 32 bytes) and returns once
        /// it is written; when a backup runs already, waits for that one instead.
        /// [`status::UNSUPPORTED`] when backups are not set up (`backup.interval`),
        /// [`status::ERROR`] when it failed or a plugin cancelled it.
        fn backup(plugin: PluginId, label: Str) [global];
        /// Whether the last ticks used most of their time: a trim waits then.
        fn busy(plugin: PluginId) -> Bool [global];
        /// Since 1.1. Removes `chunks` (packed as in [`Trim::remove`], all of one region, at most
        /// 1024) into trim `run` because an operator chose them, whatever they hold: buildings,
        /// containers, entities of players. Loaded chunks no ticket keeps are saved and unloaded
        /// first; then the chunk, entity and POI records go as in [`Trim::remove`], into the
        /// undo store before anything is deleted.
        ///
        /// `results` (as many as `chunks`) gets a [`trim_keep`] for each chunk:
        /// [`trim_keep::NONE`] when it was removed, else [`trim_keep::PLAYER`] (within the view
        /// distance and two chunks), [`trim_keep::LOADED`], [`trim_keep::CHANGED`],
        /// [`trim_keep::MISSING`] or [`trim_keep::UNREADABLE`]. It has no meaning when
        /// [`TrimRemoved::gone`] is set: the chunks may be in the world, in the undo store or in
        /// both.
        ///
        /// Since 1.2 also in a world whose generator the calling plugin registered: the generator
        /// makes the chunks again, so it must know what belongs there ([`Trim`]).
        ///
        /// The server asks nobody: a command that calls this needs a permission of its own and a
        /// confirmation that shows the number of chunks. Beds, last positions of players, lit
        /// portals and lodestones are not protected ([`Trim::places`], [`Trim::poi_places`] name
        /// them). [`status::INVALID_ARGUMENT`] as for [`Trim::remove`], and for a chunk named
        /// twice or `results` of another length.
        fn remove_chosen(plugin: PluginId, world: WorldHandle, run: Str, chunks: Items<i64>, results: ItemsMut<u32>) -> TrimRemoved [global];
        /// Since 1.3. [`Trim::remove_chosen`] that does not wait, from any thread and callback:
        /// the server removes the chunks on a thread of its own, one job after another and region
        /// by region, and `spec.done` gets the end. `chunks` may be of any regions, 1 to 16384.
        /// With an empty `run` the job makes a new trim with `json` (a JSON object, or empty for
        /// `{}`) as its `run.json`, which is on the disk before the first chunk goes: after a crash
        /// or an update the plugin finds it with [`Trim::runs`] although `done` never came. With a
        /// `run`, `json` is empty.
        ///
        /// The job runs even when the plugin is disabled meanwhile: its trim is in the undo store.
        /// It belongs to the world it was asked for: when that is not loaded any more as the job
        /// begins, `done` gets [`status::NOT_FOUND`] and nothing changes. When a region fails, the
        /// job ends there.
        ///
        /// Refused at once, without a call of `done` or `drop`: [`status::INVALID_ARGUMENT`] for a
        /// chunk named twice or outside the world's limits, no or too many chunks and `json` that is
        /// no object;
        /// [`status::NOT_FOUND`] for an unknown world or trim; [`status::UNSUPPORTED`] as for
        /// [`Trim::remove_chosen`]; [`status::LIMIT`] when 4 jobs of the plugin wait already;
        /// [`status::WRONG_PHASE`] while the server stops.
        fn begin_remove_chosen(plugin: PluginId, world: WorldHandle, run: Str, json: Bytes, chunks: Items<i64>, spec: In<TrimJobSpec>) [global];
        /// Since 1.3. [`Trim::restore`] of all undo files of trim `run` that does not wait, else as
        /// [`Trim::begin_remove_chosen`]. A damaged undo file is skipped and counted.
        ///
        /// What the plugin still has of a removed chunk (a capture, an area, a backup) must not be
        /// written into the world after an undo: its containers would be there twice.
        fn begin_restore(plugin: PluginId, world: WorldHandle, run: Str, spec: In<TrimJobSpec>) [global];
        /// Since 1.4. [`Trim::places`] that does not wait, from any thread and callback: the server
        /// reads the player files on a thread of its own, in turn with the jobs of
        /// [`Trim::begin_remove_chosen`], and `spec.done` gets at once all areas of which
        /// at least one chunk is in the rectangle of `spec`, at most 65536. An area whose centre is
        /// outside counts too, so a chunk of the rectangle that is in none of them is in no area of
        /// the world. They are those of that moment: a player may join or sleep elsewhere
        /// afterwards.
        ///
        /// Refused at once, without a call of `done` or `drop`: [`status::INVALID_ARGUMENT`] for a
        /// rectangle whose smallest chunk is above its largest; [`status::NOT_FOUND`] for an unknown
        /// world; [`status::LIMIT`] when 4 jobs of the plugin wait already;
        /// [`status::WRONG_PHASE`] while the server stops.
        fn begin_places(plugin: PluginId, world: WorldHandle, protect_radius: i32, spawn_radius: i32, spec: In<TrimPlacesSpec>) [global];
    }
}

unit!(Trim);
