//! `soulshale.worlds`: the worlds: listing, creating, loading and unloading them, time,
//! weather, game rules, spawn, border, explosions, ray traces and the physics queries of the
//! server's own movement checks.

use super::prelude::*;

decl! {
    types {}
    consts {
        /// Weather.
        pub mod weather: u32 {
            /// Clear.
            CLEAR = 0,
            /// Rain.
            RAIN = 1,
            /// Thunder.
            THUNDER = 2,
        }
        /// The environment of a world: its dimension type.
        pub mod environment: u32 {
            /// `minecraft:overworld`.
            NORMAL = 0,
            /// `minecraft:the_nether`.
            NETHER = 1,
            /// `minecraft:the_end`.
            THE_END = 2,
            /// Another dimension type (a data pack's).
            CUSTOM = 3,
        }
        /// Flags of [`WorldCreate`].
        pub mod world_create_flag: u32 {
            /// `seed` is set; without it the seed is random.
            SEED = 1,
            /// No structures are generated.
            NO_STRUCTURES = 2,
            /// Only load a world its folder holds; [`status::NOT_FOUND`] when it holds none.
            EXISTING = 4,
        }
        /// Flags of [`WorldInfo`].
        pub mod world_flag: u32 {
            /// The world is loaded.
            LOADED = 1,
            /// An extra world (own folder); otherwise a dimension of the default world.
            EXTRA = 2,
        }
        /// Flags of an explosion (`explode`, the event `ENTITY_EXPLODE`).
        pub mod explode_flag: u32 {
            /// It breaks blocks.
            BREAK_BLOCKS = 1,
            /// It sets fire.
            FIRE = 2,
        }
        /// What a ray stops at (`raytrace`).
        pub mod raytrace_flag: u32 {
            /// Block collision shapes.
            BLOCKS = 1,
            /// Fluids (sources and flowing).
            FLUIDS = 2,
            /// Entities that can be hit (not spectators).
            ENTITIES = 4,
            /// Since 2.4. Blocks by their outline shape (`ClipContext.Block.OUTLINE`, what a
            /// player's cursor hits: also blocks without collision, such as grass) instead of
            /// their collision shape.
            OUTLINE = 8,
            /// Since 2.4. With [`FLUIDS`]: only fluid sources.
            SOURCE_FLUIDS = 16,
        }
        /// What `place_feature` does ([`FeatureSpec::flags`]).
        pub mod feature_flag: u32 {
            /// The feature's random is [`FeatureSpec::seed`] (Java's `Random` algorithm,
            /// `LegacyRandomSource`); without it the world's random.
            SEEDED = 1,
            /// Changes nothing: the result lists the blocks the feature would set.
            CAPTURE = 2,
        }
        /// What a ray hit ([`RayHit::kind`]).
        pub mod ray_hit: u32 {
            /// Nothing.
            MISS = 0,
            /// A block.
            BLOCK = 1,
            /// An entity.
            ENTITY = 2,
        }
        /// What collision queries collide with besides blocks (`collision_boxes`, `box_check`).
        pub mod collide_flag: u32 {
            /// The world border, as entities collide with it.
            BORDER = 1,
        }
        /// What `box_check` found in a box.
        pub mod box_hit: u32 {
            /// A block's collision shape overlaps the box (touching faces do not count), or the
            /// world border with [`collide_flag::BORDER`].
            COLLISION = 1,
            /// A block the box touches holds a fluid.
            LIQUID = 2,
        }
        /// Bits of [`MoveQuery::flags`], [`MoveResult::flags`] and of the event `PLAYER_MOVE`.
        pub mod move_flag: u32 {
            /// Query: the box stands on the ground, so it may step up. Result: the movement ends
            /// on the ground. Event: the client says so.
            ON_GROUND = 1,
            /// Result: the movement was cut along X.
            COLLIDED_X = 2,
            /// Result: the movement was cut along Y.
            COLLIDED_Y = 4,
            /// Result: the movement was cut along Z.
            COLLIDED_Z = 8,
            /// Result: cut along X or Z. Event: the client says so.
            HORIZONTAL_COLLISION = 16,
        }
        /// How `strike_lightning` strikes. Since 2.1.
        pub mod lightning_flag: u32 {
            /// Only the flash and the sound: no fire, no damage, no conversions
            /// (`LightningBolt.setVisualOnly`).
            VISUAL_ONLY = 1,
        }
        /// Limits of `set_view_distance` and `set_simulation_distance` in chunks. Since 2.3.
        pub mod distance_limits: i32 {
            /// The shortest distance.
            MIN = 2,
            /// The longest distance.
            MAX = 32,
        }
        /// Limits of the physics queries.
        pub mod query_limits: u32 {
            /// The longest side of a box `collision_boxes` and `box_check` take, and the longest
            /// movement `collide_move` takes along an axis, in blocks.
            MAX_EXTENT = 64,
        }
    }
    structs {
        /// A new extra world for `create`.
        pub struct WorldCreate {
            /// Size of this record in bytes.
            pub size: u32,
            /// Its name and folder (letters, digits, `_`, `-`, `.`); the dimension key is
            /// `minecraft:<name in lower case>`.
            pub name: Str,
            /// One of [`environment`] (not `CUSTOM`).
            pub environment: u32,
            /// `normal`, `flat`, `void`, `amplified`, `large_biomes`, the key of a dimension
            /// whose generator it takes, or a named plugin generator (`plugin:<name>[:<id>]`);
            /// empty for `normal`.
            pub generator: Str,
            /// The seed with [`world_create_flag::SEED`].
            pub seed: i64,
            /// Flags from [`world_create_flag`].
            pub flags: u32,
        }
        /// What `info` tells about a world.
        pub struct WorldInfo {
            /// Size of this record in bytes.
            pub size: u32,
            /// The world.
            pub world: WorldHandle,
            /// One of [`environment`].
            pub environment: u32,
            /// Flags from [`world_flag`].
            pub flags: u32,
            /// Its seed.
            pub seed: i64,
            /// Its dimension key, e.g. `minecraft:overworld`.
            pub dimension: Str,
            /// Its folder name (the default world's `level-name` for its dimensions).
            pub folder: Str,
            /// Lowest block Y.
            pub min_y: i32,
            /// Height in blocks.
            pub height: u32,
        }
        /// A world's weather as `level.dat` keeps it: times in ticks, 0 when not set (Vanilla
        /// then rolls a new one).
        pub struct WeatherInfo {
            /// Size of this record in bytes.
            pub size: u32,
            /// The weather now, one of [`weather`].
            pub weather: u32,
            /// Ticks until the rain starts or stops (`rainTime`).
            pub rain_time: i32,
            /// Ticks until the thunder starts or stops (`thunderTime`).
            pub thunder_time: i32,
            /// Ticks of clear weather left that `/weather clear` set (`clearWeatherTime`).
            pub clear_time: i32,
        }
        /// A world border, as `/worldborder` shows it.
        pub struct BorderInfo {
            /// Size of this record in bytes.
            pub size: u32,
            /// Centre X.
            pub center_x: f64,
            /// Centre Z.
            pub center_z: f64,
            /// The diameter now.
            pub diameter: f64,
            /// The diameter it grows or shrinks to (`set`: equal to `diameter` for none).
            pub target: f64,
            /// Ticks until it reaches `target`.
            pub lerp_ticks: i64,
            /// Damage per block outside the safe zone per second.
            pub damage_per_block: f64,
            /// Blocks outside the border without damage.
            pub safe_zone: f64,
            /// Warning distance in blocks.
            pub warning_blocks: i32,
            /// Warning time in seconds.
            pub warning_time: i32,
        }
        /// An explosion (`explode`).
        pub struct ExplosionSpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// Its centre.
            pub center: Vec3,
            /// Its radius (power).
            pub radius: f32,
            /// Bits of [`explode_flag`].
            pub flags: u32,
            /// Its source entity, [`Uuid::NIL`] for none.
            pub source: Uuid,
        }
        /// A ray (`raytrace`).
        pub struct RaySpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// Where it starts.
            pub from: Vec3,
            /// Where it ends.
            pub to: Vec3,
            /// Bits of [`raytrace_flag`].
            pub flags: u32,
            /// An entity it passes through, [`Uuid::NIL`] for none.
            pub ignore: Uuid,
        }
        /// What a ray hit.
        pub struct RayHit {
            /// Size of this record in bytes.
            pub size: u32,
            /// One of [`ray_hit`].
            pub kind: u32,
            /// The point hit.
            pub pos: Vec3,
            /// The block hit (`BLOCK`).
            pub block: BlockPos,
            /// The face hit (`BLOCK`), one of [`face`].
            pub face: u32,
            /// The entity hit (`ENTITY`).
            pub entity: Uuid,
        }
        /// A configured feature to place (`place_feature`).
        pub struct FeatureSpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// The configured feature's key (`minecraft:worldgen/feature`), e.g.
            /// `minecraft:fancy_oak`.
            pub feature: Str,
            /// Where it grows from, as a sapling's position.
            pub origin: BlockPos,
            /// Bits of [`feature_flag`].
            pub flags: u32,
            /// The random's seed with [`feature_flag::SEEDED`].
            pub seed: i64,
        }
        /// A block a feature set (`place_feature`).
        pub struct FeatureBlock {
            /// Size of this record in bytes.
            pub size: u32,
            /// Where.
            pub pos: BlockPos,
            /// Its numeric block state after the feature.
            pub state: BlockState,
        }
        /// A movement to collide (`collide_move`).
        pub struct MoveQuery {
            /// Size of this record in bytes.
            pub size: u32,
            /// [`move_flag::ON_GROUND`] when the box stands on the ground.
            pub flags: u32,
            /// The moving box, e.g. a player's bounding box.
            pub bounds: Aabb,
            /// The movement in blocks, at most [`query_limits::MAX_EXTENT`] along each axis.
            pub movement: Vec3,
            /// How high the box steps up onto blocks (0.6 for players), 0 for no step.
            pub step_height: f32,
        }
        /// What `collide_move` answers.
        pub struct MoveResult {
            /// Size of this record in bytes.
            pub size: u32,
            /// [`move_flag`] bits.
            pub flags: u32,
            /// The movement that is left after the collisions, including a step up.
            pub movement: Vec3,
        }
    }
}

output_by_pointer!(WeatherInfo, BorderInfo, RayHit, MoveResult);

interface! {
    /// The worlds.
    pub interface Worlds = "soulshale.worlds" (2, 4), export soulshale_worlds {
        /// The worlds, loaded or not, in index order.
        fn list(plugin: PluginId) -> Each<WorldHandle> [global];
        /// What a world is (one element).
        fn info(plugin: PluginId, world: WorldHandle) -> Each<WorldInfo> [global];
        /// The world of a dimension key or folder name; [`status::NOT_FOUND`] for none.
        fn find(plugin: PluginId, name: Str) -> WorldHandle [global];
        /// Creates an extra world, or loads it when its folder holds one (which keeps its seed
        /// and generator), and writes its handle. It loads in the next global phase (the event
        /// `WORLD_LOAD`); until then it is not usable.
        fn create(plugin: PluginId, spec: In<WorldCreate>) -> WorldHandle [global];
        /// `create` that opens the world before it returns: an exclusive context can use it at
        /// once. Its `WORLD_LOAD` follows in the next global phase.
        fn open(ctx: Ctx, spec: In<WorldCreate>) -> WorldHandle [host];
        /// Unloads an extra world in the next global phase, its chunks saved when `save` is
        /// non-zero. [`status::DENIED`] for the default world's dimensions,
        /// [`status::INVALID_ARGUMENT`] while players are in it.
        fn unload(plugin: PluginId, world: WorldHandle, save: Bool) [global];
        /// The time of day in ticks (`/time query daytime` without the modulo).
        fn time(plugin: PluginId, world: WorldHandle) -> i64 [global];
        /// Sets the time of day (`/time set`).
        fn set_time(plugin: PluginId, world: WorldHandle, time: i64) [global];
        /// The weather. The weather is the server's (Vanilla keeps one for all dimensions), so
        /// every world reports the same.
        fn weather(plugin: PluginId, world: WorldHandle) -> WeatherInfo [global];
        /// Sets the weather ([`weather`]) for a duration in ticks (-1: Vanilla's random
        /// duration), as `/weather`.
        fn set_weather(plugin: PluginId, world: WorldHandle, weather: u32, duration_ticks: i32) [global];
        /// A game rule's value as `/gamerule` shows it, by its name (e.g. `keep_inventory`).
        fn game_rule(plugin: PluginId, world: WorldHandle, rule: Str) -> Str [global];
        /// Sets a game rule (`true`, `false` or a number).
        fn set_game_rule(plugin: PluginId, world: WorldHandle, rule: Str, value: Str) [global];
        /// The world's spawn: where players without a respawn point appear in it.
        fn spawn(ctx: Ctx, world: WorldHandle) -> Location [read(world)];
        /// Sets the world's spawn (`to.world` is ignored), as `/setworldspawn` there.
        fn set_spawn(ctx: Ctx, world: WorldHandle, to: In<Location>) [write(world)];
        /// The world border.
        fn border(ctx: Ctx, world: WorldHandle) -> BorderInfo [read(world)];
        /// Changes the world border as `/worldborder` (clients are told).
        fn set_border(ctx: Ctx, world: WorldHandle, border: In<BorderInfo>) [write(world)];
        /// An explosion as TNT makes it.
        fn explode(ctx: Ctx, world: WorldHandle, spec: In<ExplosionSpec>) [write(world)];
        /// Traces a ray and writes the nearest hit (`kind` [`ray_hit::MISS`] for none).
        fn raytrace(ctx: Ctx, world: WorldHandle, ray: In<RaySpec>) -> RayHit [read(world)];
        /// The collision boxes of the blocks that intersect `area`, as entities collide with
        /// them (Vanilla's `getBlockCollisions`; flags from [`collide_flag`]: the world
        /// border's too, cut to the area). Chunks that are not loaded have none.
        /// [`status::INVALID_ARGUMENT`] for a side longer than [`query_limits::MAX_EXTENT`].
        fn collision_boxes(ctx: Ctx, world: WorldHandle, area: Aabb, flags: u32) -> Each<Aabb> [read(world)];
        /// What a box overlaps ([`box_hit`] bits; flags from [`collide_flag`]).
        fn box_check(ctx: Ctx, world: WorldHandle, area: Aabb, flags: u32) -> u32 [read(world)];
        /// Collides a movement of a box as Vanilla's `Entity.collide` does (blocks, the world
        /// border, the step up), the same physics the server's own movement check uses.
        fn collide_move(ctx: Ctx, world: WorldHandle, query: In<MoveQuery>) -> MoveResult [read(world)];
        /// Since 2.1. Strikes a lightning bolt at `pos` (`flags` from [`lightning_flag`]); writes
        /// the bolt's UUID.
        fn strike_lightning(ctx: Ctx, world: WorldHandle, pos: Vec3, flags: u32) -> Uuid [write(world)];
        /// Since 2.2. The game time (`Level.getGameTime`): ticks the world has run, which
        /// `set_time` does not change.
        fn game_time(ctx: Ctx, world: WorldHandle) -> i64 [read(world)];
        /// Since 2.2. How much this tick darkens the sky light (`skyDarken`, 0 to 11: the time
        /// of day and the weather).
        fn sky_darken(ctx: Ctx, world: WorldHandle) -> i32 [read(world)];
        /// Since 2.3. The world's view distance in chunks (`World.getViewDistance`): its
        /// configured one or the last a plugin set; memory pressure
        /// (`performance.overload.memory-percent`) may send less for a while.
        /// [`status::NOT_FOUND`] for a world that is not loaded.
        fn view_distance(plugin: PluginId, world: WorldHandle) -> i32 [global];
        /// Since 2.3. Sets the world's view distance in chunks, [`distance_limits::MIN`] to
        /// [`distance_limits::MAX`] (`World.setViewDistance`): the players' chunks follow in
        /// the world's next tick and their clients learn it. [`status::INVALID_ARGUMENT`]
        /// outside the limits, [`status::NOT_FOUND`] for a world that is not loaded.
        fn set_view_distance(plugin: PluginId, world: WorldHandle, distance: i32) [global];
        /// Since 2.3. The world's simulation distance in chunks (`World.getSimulationDistance`):
        /// its configured one or the last a plugin set; the overload regulator
        /// (`performance.overload`) may tick less for a while. [`status::NOT_FOUND`] for a
        /// world that is not loaded.
        fn simulation_distance(plugin: PluginId, world: WorldHandle) -> i32 [global];
        /// Since 2.3. Sets the world's simulation distance in chunks, [`distance_limits::MIN`]
        /// to [`distance_limits::MAX`] (`World.setSimulationDistance`), in the world's next
        /// tick. [`status::INVALID_ARGUMENT`] outside the limits, [`status::NOT_FOUND`] for a
        /// world that is not loaded.
        fn set_simulation_distance(plugin: PluginId, world: WorldHandle, distance: i32) [global];
        /// Since 2.4. Places a tree-like configured feature of the data packs (types `tree`,
        /// `huge_fungus`, `huge_red_mushroom`, `huge_brown_mushroom` and `chorus_plant`) at
        /// `origin` as a growing sapling does (`ConfiguredFeature.place` on the live world, its
        /// blocks set with neighbour updates); [`feature_flag::CAPTURE`] only answers what it
        /// would set. The result lists each block it set once, in order, with its state after;
        /// none when it did not place (no soil or room, or a chunk of the 3 × 3 around `origin`
        /// is not loaded). [`status::NOT_FOUND`] for another feature,
        /// [`status::INVALID_ARGUMENT`] for an origin outside the world.
        fn place_feature(ctx: Ctx, world: WorldHandle, spec: In<FeatureSpec>) -> Each<FeatureBlock> [write(world)];
    }
}

unit!(Worlds);
