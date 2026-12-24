//! `soulshale.worldgen`: a plugin's callbacks while chunks generate: the block and entity
//! transformers of a structure's part in a chunk (Bukkit's `AsyncStructureGenerateEvent`); and
//! areas, chunks the generator of a world makes apart from it.
//!
//! The callbacks run on the world generation threads, on many at once, with no world: they must not
//! call world, chunk, block or entity functions (those are refused there). Records and texts
//! are valid only during a call.

use super::chunks::ChunkData;
use super::prelude::*;

decl! {
    types {
        /// A block transformer: the block `current` (the structure's, or what an earlier
        /// transformer made of it) is about to be placed at `pos`, where `world` is now; writes
        /// the block to place to `out` (pre-filled with `current`).
        pub type TransformBlockFn = unsafe extern "C" fn(
            user: *mut c_void,
            pos: BlockPos,
            current: BlockState,
            world: BlockState,
            out: *mut BlockState,
        ) -> Status;
        /// An entity transformer: the structure is about to add an entity, `data` its SNBT
        /// with `id` and `Pos`; writes to `keep` (pre-filled with true) whether it is added,
        /// and may replace its SNBT through `data_out` (an unreadable one keeps the old).
        pub type TransformEntityFn = unsafe extern "C" fn(
            user: *mut c_void,
            data: Str,
            data_out: *const TextOut,
            keep: *mut Bool,
        ) -> Status;
    }
    consts {
        /// Since 1.1. Bits of [`AreaSpec::flags`].
        pub mod area_flag: u32 {
            /// Generates with [`AreaSpec::seed`] instead of the world's seed.
            SEED = 1,
            /// Without structures.
            NO_STRUCTURES = 2,
        }
        /// Since 1.1. The limits of areas; beyond one, `area_open` answers
        /// [`crate::status::LIMIT`]. How many of the server's `area_generate` calls work at the
        /// same time is limited too: at most half as many as it has chunk workers, at least one.
        pub mod area_limits: u32 {
            /// The most chunks an area has on each side.
            MAX_SIDE = 32,
            /// The most areas a plugin holds at once.
            MAX_OPEN = 64,
            /// The most chunks all areas of a plugin have together.
            MAX_CHUNKS = 2048,
            /// The most chunks all areas of the server have together.
            MAX_SERVER_CHUNKS = 4096,
            /// The most other seeds ([`area_flag::SEED`]) all areas of the server have together;
            /// areas of one world with the same seed share it. The areas of a world whose built-in
            /// parts ask a plugin's generator (for biomes at single cells, density functions or
            /// factors of features) count as one too: they have tables of their own.
            MAX_SERVER_SEEDS = 2,
            /// The longest one `area_generate` call works, in milliseconds.
            MAX_MILLIS = 1000,
        }
        /// Since 1.1. What a finished chunk of an area leaves to the live world
        /// ([`AreaUpdate::kind`]).
        pub mod area_update: u32 {
            /// The block or fluid at the position is to be worked out from its neighbours, as
            /// Vanilla does when the chunk becomes live: a fluid flows, a fence connects.
            MARK = 0,
            /// The block ticks as soon as the chunk is live ([`crate::tick_kind::SCHEDULED`]).
            BLOCK_TICK = 1,
            /// The fluid ticks as soon as the chunk is live ([`crate::tick_kind::FLUID`]).
            FLUID_TICK = 2,
        }
    }
    structs {
        /// Since 1.1. An area to open (`area_open`).
        pub struct AreaSpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// The X of the lowest chunk.
            pub x: i32,
            /// The Z of the lowest chunk.
            pub z: i32,
            /// Chunks along X, 1 to [`area_limits::MAX_SIDE`].
            pub width: u32,
            /// Chunks along Z, 1 to [`area_limits::MAX_SIDE`].
            pub depth: u32,
            /// Bits of [`area_flag`].
            pub flags: u32,
            /// The seed with [`area_flag::SEED`], else ignored.
            pub seed: i64,
        }
        /// Since 1.1. How far an area is (`area_generate`).
        pub struct AreaProgress {
            /// Size of this record in bytes.
            pub size: u32,
            /// The steps done, each of one chunk.
            pub done: u32,
            /// All steps, those of the chunks around the area included; the area is finished
            /// when as many are done.
            pub total: u32,
        }
        /// Since 1.1. Something a chunk of an area leaves to the live world (`area_updates`).
        pub struct AreaUpdate {
            /// Size of this record in bytes.
            pub size: u32,
            /// One of [`area_update`].
            pub kind: u32,
            /// The block.
            pub pos: BlockPos,
        }
        /// Transformers of one structure part ([`Worldgen`]'s `transform`).
        pub struct StructureTransformer {
            /// Size of this record in bytes.
            pub size: u32,
            /// Passed to the functions.
            pub user: *mut c_void,
            /// The block transformer; none: blocks are placed as they are.
            pub block: Option<TransformBlockFn>,
            /// The entity transformer; none: entities are added as they are.
            pub entity: Option<TransformEntityFn>,
            /// Called once with `user` when the part is placed or its placing is given up.
            pub drop: Option<DropFn>,
        }
    }
}

output_by_pointer!(AreaProgress);

interface! {
    /// Callbacks into a plugin while chunks generate, and chunks generated apart from a world.
    ///
    /// An area (since 1.1) is a rectangle of chunks the generator of a world makes for a plugin
    /// without the world: nothing is loaded, stored, lit or ticked, and no event fires. Open it,
    /// call `area_generate` until it is finished, read it, release it. The `area_` functions are
    /// thread-safe; every handle belongs to the plugin that opened it, for any other it is
    /// unknown. It ends with `area_release`, before the plugin's `disable`, and with its world: when the world
    /// is unloaded, its areas are gone before its generator is.
    pub interface Worldgen = "soulshale.worldgen" (1, 1), export soulshale_worldgen {
        /// Adds transformers to the structure part whose `STRUCTURE_GENERATE` event the
        /// calling handler runs for, after those added before (each gets what the earlier
        /// made); [`status::WRONG_PHASE`] outside such a handler. The part is placed with them
        /// unless the event ends cancelled; `drop` is called either way.
        fn transform(plugin: PluginId, spec: In<StructureTransformer>) [host];
        /// Since 1.1. Opens an area for the generator of `world` and writes its handle; cheap,
        /// generates nothing yet. [`status::INVALID_ARGUMENT`] for a side of 0, an unknown flag
        /// or chunks outside the world's coordinate limits, [`status::LIMIT`] beyond one of
        /// [`area_limits`], [`status::NOT_FOUND`] for an unknown world. [`status::UNSUPPORTED`]
        /// when the generator cannot run apart from its world: a debug world's, a plugin's
        /// without [`crate::slots::generator_flag::AREAS`], and a plugin's with another seed.
        fn area_open(plugin: PluginId, world: WorldHandle, spec: In<AreaSpec>) -> u64 [host];
        /// Since 1.1. Generates the area on the calling thread, up to and including the
        /// features, for about `max_ms` milliseconds (1 to [`area_limits::MAX_MILLIS`], else
        /// [`status::INVALID_ARGUMENT`]), and writes how far it is. Call it again until it is
        /// finished, on a thread of the plugin or in a background task: in a tick it costs the
        /// tick its time.
        ///
        /// It ends between two steps, so it takes up to one step longer: mostly a few
        /// milliseconds, but the first call for another seed builds that seed's generator and
        /// the first search for strongholds is one step (each up to about a second). When as
        /// many calls work as may ([`area_limits`]), it waits for a place within `max_ms`; its
        /// progress is then unchanged if none got free.
        ///
        /// [`status::WRONG_PHASE`] while another thread works on the area.
        /// [`status::WRONG_OWNER`] in a plugin callback, background tasks included, when the
        /// world's generation calls plugins (a plugin's generator, chunk populators): use a
        /// thread of the plugin's own there. [`status::ERROR`] once a step failed: the area has
        /// lost its chunks and can only be released. [`status::NOT_FOUND`] also when the area
        /// was released or its world unloaded meanwhile.
        fn area_generate(plugin: PluginId, area: u64, max_ms: u32) -> AreaProgress [host];
        /// Since 1.1. Reads sections of a chunk of a finished area as `chunks.read` reads a
        /// loaded one; `data.flags` is 0. The chunk has no light, and its block entities are
        /// those a new chunk has (containers carry a loot table, not items).
        /// [`status::WRONG_PHASE`] before the area is finished, [`status::INVALID_ARGUMENT`]
        /// for a chunk or section outside it.
        fn area_read(plugin: PluginId, area: u64, data: InOut<ChunkData>) [host];
        /// Since 1.1. Lists what the chunk (`x`, `z`) of a finished area leaves to the live
        /// world: the blocks Vanilla updates and the ticks it runs when the chunk becomes live.
        /// Without them a spring does not flow and some fences do not connect. Fails as
        /// `area_read`.
        fn area_updates(plugin: PluginId, area: u64, x: i32, z: i32) -> Each<AreaUpdate> [host];
        /// Since 1.1. The entities generation put into the chunk (`x`, `z`) of a finished area
        /// (villagers, shulkers, item frames), as binary NBT: a compound with the list
        /// `entities`, each with its `id` and `Pos` and without a `UUID`. Not the animals a new
        /// chunk of the world gets, which are spawned after the features. Fails as `area_read`.
        fn area_entities(plugin: PluginId, area: u64, x: i32, z: i32) -> Bytes [host];
        /// Since 1.1. Frees an area; an `area_generate` that runs for it ends after its step
        /// with [`status::NOT_FOUND`]. [`status::NOT_FOUND`] for an unknown handle.
        fn area_release(plugin: PluginId, area: u64) [host];
    }
}

unit!(Worldgen);
