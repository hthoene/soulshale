//! The functions of `soulshale.entities`.

use super::{
    ActionSpec, ActiveEffect, AttributeModifier, AttributeValue, DamageSpec, EffectSpec,
    EntityInfo, SpawnSpec, SpawnedEntity, declared,
};
use crate::prelude::*;

interface! {
    /// Entities on their owner.
    pub interface Entities = "soulshale.entities" (1, 42), export soulshale_entities {
        /// Where the entity is.
        fn location(ctx: Ctx, entity: Uuid) -> Location [read(entity)];
        /// Its type.
        fn kind(ctx: Ctx, entity: Uuid) -> Key [read(entity)];
        /// Teleports the entity (`teleport_with` without flags); players may go to another world,
        /// other entities only within theirs (`move_to` and `move_now` take them to another).
        fn teleport(ctx: Ctx, entity: Uuid, to: In<Location>) [write(entity)];
        /// Sets the entity's motion in blocks per tick; above 1024 per axis it counts as 1024.
        fn set_velocity(ctx: Ctx, entity: Uuid, velocity: Vec3) [write(entity)];
        /// Spawns an entity as `/summon` does; writes its UUID.
        /// In an event handler the spawn often waits until the event is over. [`status::OK`] then
        /// does not say yet that the entity stays: a handler of `ENTITY_SPAWN` can still cancel
        /// it (at once that is [`status::INVALID_ARGUMENT`]), and no entity is left. To learn it, read
        /// its `kind` in a task of the world a tick later: [`status::NOT_FOUND`] if refused.
        /// The same goes for `drop_slot` (the item then stays), `spawn_prepared`, `ai.spawn_npc`.
        fn spawn(ctx: Ctx, world: WorldHandle, spec: In<SpawnSpec>) -> Uuid [write(world)];
        /// Removes an entity (not a player).
        fn remove(ctx: Ctx, entity: Uuid) [write(entity)];
        /// The entities within a radius of a position, nearest first, of one type
        /// ([`key::NONE`]: any).
        fn near(ctx: Ctx, world: WorldHandle, center: Vec3, radius: f64, kind: Key) -> Each<Uuid> [read(world)];
        /// The entities whose bounding box intersects a box (each side at most
        /// [`entity_limits::MAX_BOX_SIDE`]), in the order of the world's entity sections, of
        /// one type ([`key::NONE`]: any).
        fn in_box(ctx: Ctx, world: WorldHandle, area: Aabb, kind: Key) -> Each<EntityInfo> [read(world)];
        /// A property ([`prop`]).
        fn get(ctx: Ctx, entity: Uuid, prop: u32) -> Value [read(entity)];
        /// Changes a property ([`prop`]).
        fn set(ctx: Ctx, entity: Uuid, prop: u32, value: In<Value>) [write(entity)];
        /// The custom name as JSON text; [`status::NOT_FOUND`] without one.
        fn name(ctx: Ctx, entity: Uuid) -> Str [read(entity)];
        /// Sets the custom name; an empty text removes it.
        fn set_name(ctx: Ctx, entity: Uuid, name: Text) [write(entity)];
        /// The passengers, first the controlling one.
        fn passengers(ctx: Ctx, entity: Uuid) -> Each<Uuid> [read(entity)];
        /// The vehicle; [`status::NOT_FOUND`] when it rides nothing.
        fn vehicle(ctx: Ctx, entity: Uuid) -> Uuid [read(entity)];
        /// Mounts the entity on a vehicle as `/ride mount` (it leaves its old vehicle); a
        /// player may be the vehicle too.
        fn mount(ctx: Ctx, entity: Uuid, vehicle: Uuid) [write(entity)];
        /// Dismounts the entity as `/ride dismount`.
        fn dismount(ctx: Ctx, entity: Uuid) [write(entity)];
        /// An attribute of a living entity, e.g. the key of `minecraft:movement_speed`.
        fn attribute(ctx: Ctx, entity: Uuid, attribute: Key) -> AttributeValue [read(entity)];
        /// Sets an attribute's base value as `/attribute ... base set`.
        fn set_attribute_base(ctx: Ctx, entity: Uuid, attribute: Key, base: f64) [write(entity)];
        /// The modifiers of an attribute, its own then those of a player's equipment.
        fn modifiers(ctx: Ctx, entity: Uuid, attribute: Key) -> Each<AttributeModifier> [read(entity)];
        /// Adds an attribute modifier as `/attribute ... modifier add`. It is saved with the
        /// entity: give one that a plugin sets again each time with `add_transient_modifier`.
        fn add_modifier(ctx: Ctx, entity: Uuid, attribute: Key, modifier: In<AttributeModifier>) [write(entity)];
        /// Removes an attribute modifier by its id.
        fn remove_modifier(ctx: Ctx, entity: Uuid, attribute: Key, id: Str) [write(entity)];
        /// Gives a living entity an effect.
        fn add_effect(ctx: Ctx, entity: Uuid, effect: In<EffectSpec>) [write(entity)];
        /// Removes an effect ([`key::NONE`]: all).
        fn remove_effect(ctx: Ctx, entity: Uuid, effect: Key) [write(entity)];
        /// The entity's data as `/data get entity` shows it, as SNBT.
        fn nbt(ctx: Ctx, entity: Uuid) -> Str [read(entity)];
        /// Merges SNBT into the entity's data as `/data merge entity`. For players only `Tags`
        /// (as `/tag`), `HasVisualFire` and `respawn` (the respawn point as saved: `dimension`,
        /// `pos`, `yaw`, `pitch`, `forced`; an empty compound clears it); with any other key
        /// nothing changes and it answers [`status::INVALID_ARGUMENT`].
        fn merge_nbt(ctx: Ctx, entity: Uuid, snbt: Str) [write(entity)];
        /// A persistent data value (one element); [`status::NOT_FOUND`] when there is none. Keys
        /// are `namespace:path`; without a namespace the plugin's id. Saved with the entity.
        fn data(ctx: Ctx, entity: Uuid, key: Str) -> Each<DataValue> [read(entity)];
        /// Sets a persistent data value (at most [`data_limits::MAX_KEYS`] keys).
        fn set_data(ctx: Ctx, entity: Uuid, key: Str, value: In<DataValue>) [write(entity)];
        /// Removes a persistent data value; OK when there is none.
        fn remove_data(ctx: Ctx, entity: Uuid, key: Str) [write(entity)];
        /// The persistent data keys.
        fn data_keys(ctx: Ctx, entity: Uuid) -> Each<Str> [read(entity)];
        /// The players the entity is shown to.
        fn viewers(ctx: Ctx, entity: Uuid) -> Each<Uuid> [read(entity)];
        /// Since 1.1. Gives a living entity an attribute its type does not have
        /// (`Attributable.registerAttribute`) at the attribute's default; writes true, also when it
        /// has the attribute already. [`status::INVALID_ARGUMENT`] for a key that is no attribute.
        fn register_attribute(ctx: Ctx, entity: Uuid, attribute: Key) -> Bool [write(entity)];
        /// Since 1.2. The entity does an action ([`entity_action`]); writes what the action
        /// says. [`status::INVALID_ARGUMENT`] for an entity the action is not for.
        fn act(ctx: Ctx, entity: Uuid, spec: In<ActionSpec>) -> Value [write(entity)];
        /// Since 1.3. Hurts the entity as `hurtServer` (Bukkit's `Damageable.damage`): armour,
        /// effects, invulnerability and the hurt events as for any damage. Writes whether it
        /// was hurt. The causing and direct entities must be in the same world.
        fn damage(ctx: Ctx, entity: Uuid, amount: f32, source: In<DamageSpec>) -> Bool [write(entity)];
        /// Since 1.11. An action that writes a text (the `entity_action`s marked "for
        /// `act_text`"); [`status::INVALID_ARGUMENT`] for an entity the action is not for.
        fn act_text(ctx: Ctx, entity: Uuid, spec: In<ActionSpec>) -> Str [write(entity)];
        /// Since 1.15. `AttributeMap.getInstance` (Paper's `getAttribute`): creates the living
        /// entity's instance of an attribute its type has at its current base, if it has none;
        /// from then on the entity's saved data lists it (`attributes`). No events, nothing
        /// sent. [`status::NOT_FOUND`] for an attribute the type does not have.
        fn touch_attribute(ctx: Ctx, entity: Uuid, attribute: Key) [write(entity)];
        /// Since 1.16. The entity's motion in blocks per tick (`getDeltaMovement`, saved as
        /// `Motion`), without reading its whole data.
        fn velocity(ctx: Ctx, entity: Uuid) -> Vec3 [read(entity)];
        /// Since 1.17. Several properties of the entity in one call: `out[i]` is what `get`
        /// answers for `props[i]`, a value tagged [`value_tag::NONE`] where the entity has no
        /// such property. `out` holds as many entries as `props`.
        /// [`status::NOT_FOUND`] when the entity is gone.
        fn get_many(ctx: Ctx, entity: Uuid, props: Items<u32>, out: ItemsMut<Value>) [read(entity)];
        /// Since 1.17. `nbt` as binary NBT (an uncompressed compound with an empty name),
        /// without formatting text.
        fn nbt_bytes(ctx: Ctx, entity: Uuid) -> Bytes [read(entity)];
        /// Since 1.17. `merge_nbt` from binary NBT (an uncompressed compound with an empty name).
        fn merge_nbt_bytes(ctx: Ctx, entity: Uuid, nbt: Bytes) [write(entity)];
        /// Since 1.19. Drops count items from a player's inventory slot (0 through 42) as
        /// one item entity. The slot must still match expected. A refused spawn leaves the slot
        /// unchanged. Until 1.25 the item in the spawn data must match the requested part;
        /// since 1.26 it may be another one, which drops in place of the items taken, and a
        /// handler of the spawn may change it too.
        fn drop_slot(ctx: Ctx, player: Uuid, slot: u32, expected: ItemStack, count: u32, spec: In<SpawnSpec>) -> Uuid [write(player)];
        /// Since 1.20. Finalize a mob outside the world. The caller owns the returned
        /// handle until `spawn_prepared` or `discard_prepared`. No spawn event yet.
        fn prepare_mob(ctx: Ctx, world: WorldHandle, kind: Key, pos: Vec3) -> u64 [write(world)];
        /// Since 1.20. Consume the prepared mob before firing the spawn event. The spec
        /// must name the same kind and a UUID, and may supply additional data but no passengers.
        fn spawn_prepared(ctx: Ctx, world: WorldHandle, draft: u64, spec: In<SpawnSpec>) -> Uuid [write(world)];
        /// Since 1.20. Forget an unspawned mob.
        fn discard_prepared(plugin: PluginId, draft: u64) [global];
        /// Since 1.20. Read `HEALTH`, `MAX_HEALTH`, `INVISIBLE`, `PERSISTENT` or `SAVED` (flags as zero or one).
        fn prepared_property(plugin: PluginId, draft: u64, prop: u32) -> f64 [global];
        /// Since 1.20. Set HEALTH, INVISIBLE, PERSISTENT or SAVED.
        fn set_prepared_property(plugin: PluginId, draft: u64, prop: u32, value: f64) [global];
        /// Since 1.20. The base and effective value of an attribute of the mob.
        fn prepared_attribute(plugin: PluginId, draft: u64, attribute: Key) -> AttributeValue [global];
        /// Since 1.20. Set the base of an attribute the mob has.
        fn set_prepared_base(plugin: PluginId, draft: u64, attribute: Key, base: f64) [global];
        /// Since 1.20. Copy a slot (main hand, off hand, feet, legs, chest, head, body, saddle).
        fn prepared_slot(plugin: PluginId, draft: u64, slot: u32) -> ItemStack [global];
        /// Since 1.20. Replace a slot with a copy of the stack, or EMPTY to clear it.
        fn set_prepared_slot(plugin: PluginId, draft: u64, slot: u32, stack: ItemStack) [global];
        /// Since 1.20. Prepared fields as an SNBT compound for an entity snapshot.
        fn prepared_data(plugin: PluginId, draft: u64) -> Str [global];
        /// Since 1.21. `in_box` into `found` instead of one push per entity: writes the first
        /// entities into `found` and how many there are, more than `found` holds when it was
        /// too short (the caller asks again with room for all).
        fn in_box_into(ctx: Ctx, world: WorldHandle, area: Aabb, kind: Key, found: ItemsMut<EntityInfo>) -> u32 [read(world)];
        /// Since 1.21. Every entity of the world (`ServerLevel.getAllEntities`, without the
        /// ones being moved between worlds) of one type ([`key::NONE`]: any), as
        /// `in_box_into` writes them.
        fn all_into(ctx: Ctx, world: WorldHandle, kind: Key, found: ItemsMut<EntityInfo>) -> u32 [read(world)];
        /// Since 1.22. Watches the removal of `entity` (`watch` true) or stops watching it: when it
        /// is about to leave its world (removed, dead, unloaded, moved to another world) the server
        /// fires its `ENTITY_WORLD_CHANGE` event `REMOVE_FROM_WORLD` also while every handler of
        /// the kind rests (`events.set_armed`), and forgets the watch. A layer that keeps the last
        /// state of the entities it handed out reads it then. From any thread; a player's removal
        /// is never watched. While no entity is watched a removal costs one load.
        fn watch_removal(plugin: PluginId, entity: Uuid, watch: Bool) [host];
        /// Since 1.23. Teleports the entity within its world: it gets off its vehicle (unless
        /// `flags` keep it), what rides it comes along, and its motion and theirs end except for
        /// what `flags` ([`teleport_flag`]) keep. As for `teleport`, only a player's teleport
        /// fires an event.
        fn teleport_with(ctx: Ctx, entity: Uuid, to: In<Location>, flags: u32) [write(entity)];
        /// Since 1.23. Moves the entity (a player too) and what rides it to another loaded
        /// world before returning, with `flags` as for `teleport_with`. Where `players.move_now`
        /// may be called; [`status::DENIED`] when it cannot leave. That changes nothing, unless a
        /// handler of the events on the way makes it impossible: then who rode it has got off.
        /// Its UUID stays, its network id changes. Every riding player gets `PLAYER_TELEPORT`,
        /// and one whose event is cancelled stays behind.
        fn move_now(ctx: Ctx, entity: Uuid, to: In<Location>, flags: u32) [host];
        /// Since 1.25. Loads binary NBT (an uncompressed compound with an empty name) as the
        /// entity's whole data (`Entity.load`: what it leaves out gets its default), where
        /// `merge_nbt_bytes` keeps it. The entity keeps its UUID, its world and what it rides
        /// or carries, whatever the compound says; contents it replaces are gone, not dropped.
        /// Not players. [`status::INVALID_ARGUMENT`] for the `id` of another type, nothing
        /// changes then.
        fn load_nbt_bytes(ctx: Ctx, entity: Uuid, nbt: Bytes) [write(entity)];
        /// Since 1.30. The entities of a box with their whole data, as a chunk saves them: binary
        /// NBT (an uncompressed compound with an empty name) with `DataVersion` and the list
        /// `entities`, each with its `id`, `Pos`, `UUID`, plugin data and `Passengers`.
        ///
        /// An entity belongs to the box when the position of its lowest vehicle lies in it, `min`
        /// included and `max` excluded, so boxes side by side give every entity once. Left out is
        /// what no chunk saves: players and what rides them, leash knots, fishing hooks, NPCs, dying
        /// mobs and entities a plugin made not persistent. A vehicle with a player on it is listed
        /// without the player.
        ///
        /// [`status::NOT_LOADED`]: a chunk of the box, or its entities, are not loaded (entities
        /// come up to two ticks after the blocks). [`status::LIMIT`]: more than `max` entities
        /// with passengers (at most [`entity_limits::MAX_LIST_ENTITIES`]), more than
        /// [`entity_limits::MAX_LIST_BYTES`], or data nested deeper than 512 levels. A list is
        /// never cut short. [`status::WRONG_OWNER`] in an event while the world ticks, as for
        /// `spawn_list` and `remove_list`: run a task of the world.
        fn read_box(ctx: Ctx, world: WorldHandle, area: Aabb, max: u32) -> Bytes [read(world)];
        /// Since 1.30. Spawns the entities of a list in the form of `read_box`, moved by `offset`,
        /// and tells of each what became of it: an entity before its passengers, in the order of
        /// the list. Their data is taken as complete, mobs are not finalized. Flags:
        /// [`spawn_list_flag`].
        ///
        /// The whole list is checked first. Nothing is spawned with
        /// [`status::INVALID_ARGUMENT`]: broken NBT, an entity without `id`, an entry without
        /// `Pos`, a `DataVersion` that is not the server's (without one it counts as the
        /// server's); or [`status::LIMIT`]: above [`entity_limits::MAX_LIST_ENTITIES`],
        /// [`entity_limits::MAX_LIST_BYTES`], [`entity_limits::MAX_LIST_MEMORY`] or 512 levels.
        /// When a vehicle is not spawned, its passengers are not either and have its result.
        ///
        /// `offset` moves `Pos`, the `block_pos` of item frames, paintings and cushions, and the
        /// position of a leash knot. Every other position in the data stays (homes, hives,
        /// memories of villagers). With new UUIDs a leash to another entity of the list holds on
        /// to its copy, and every other leash to an entity or player is removed.
        ///
        /// [`spawn_list_flag::KEEP_UUIDS`] leaves leashes as they are and finds a UUID in use only
        /// among the loaded entities of this world: if the entity walked into a chunk that is not
        /// loaded, or into another world, it is there twice afterwards, with all it carries. Bring
        /// back only what the plugin removed itself.
        ///
        /// The entities may hold commands (command block minecarts).
        fn spawn_list(ctx: Ctx, world: WorldHandle, entities: Bytes, offset: BlockPos, flags: u32) -> Each<SpawnedEntity> [write(world)];
        /// Since 1.30. Removes entities as `remove` does and writes how many it removed: a UUID
        /// that is not in this world, or a player's, is passed over. A passenger that is not in
        /// the list stays. Flags: [`remove_list_flag`]. [`status::LIMIT`] above
        /// [`entity_limits::MAX_LIST_ENTITIES`], nothing is removed then.
        fn remove_list(ctx: Ctx, world: WorldHandle, entities: Items<Uuid>, flags: u32) -> u32 [write(world)];
        /// Since 1.31. The entity of the world with this network id, the number packets name it
        /// with; [`status::NOT_FOUND`] without one.
        fn by_network_id(ctx: Ctx, world: WorldHandle, id: i32) -> Uuid [read(world)];
        /// Since 1.32. `add_modifier` for one that is never saved (`addTransientModifier`): it is
        /// in no saved data and gone once the entity is loaded again (a player who joins again, a
        /// restart, an unloaded chunk) or a mob moved to another world. `modifiers` lists it and
        /// `remove_modifier` removes it like any other. [`status::INVALID_ARGUMENT`] when the
        /// attribute has a modifier with its id, saved or not.
        fn add_transient_modifier(ctx: Ctx, entity: Uuid, attribute: Key, modifier: In<AttributeModifier>) [write(entity)];
        /// Since 1.32. `modifiers` of a prepared mob.
        fn prepared_modifiers(plugin: PluginId, draft: u64, attribute: Key) -> Each<AttributeModifier> [global];
        /// Since 1.32. `add_modifier` of a prepared mob, or without `saved`
        /// `add_transient_modifier`.
        fn add_prepared_modifier(plugin: PluginId, draft: u64, attribute: Key, modifier: In<AttributeModifier>, saved: Bool) [global];
        /// Since 1.32. `remove_modifier` of a prepared mob.
        fn remove_prepared_modifier(plugin: PluginId, draft: u64, attribute: Key, id: Str) [global];
        /// Since 1.34. The effects a living entity has (`activeEffects`), each followed by the
        /// weaker ones hidden behind it. `add_effect` for each from the last to the first gives a
        /// living entity without effects the same ones again, the hidden ones too.
        /// [`status::INVALID_ARGUMENT`] for an entity that is not living.
        fn effects(ctx: Ctx, entity: Uuid) -> Each<ActiveEffect> [read(entity)];
        /// Since 1.35. Whether `entity` left the world with its chunk while its removal was
        /// watched (`watch_removal`) and is still the same entity: the chunk stayed in memory
        /// since. Either it is stored there, where `remove_unloaded` removes it, or the chunk
        /// loaded again and it is back in the world. The chunk of an entity a plugin made stays
        /// loaded for 10 seconds after a player left, and then in memory as long as it is within 11
        /// chunks of a loaded one; `chunks.unload` ends that.
        fn is_unloaded(ctx: Ctx, world: WorldHandle, entity: Uuid) -> Bool [read(world)];
        /// Since 1.35. Removes an entity of `is_unloaded` from its chunk's saved entities without
        /// loading the chunk: it does not come back with it. Its passengers stay, what it holds
        /// drops. No event is fired. Writes 0 when there is no such entity (any more), also when
        /// it is loaded again: it is another one then.
        fn remove_unloaded(ctx: Ctx, world: WorldHandle, entity: Uuid) -> Bool [write(world)];
        /// Since 1.36. Brings an entity of `is_unloaded` that is stored with its chunk into the
        /// world for a change, with its vehicle and passengers: until `close_unloaded` every
        /// call finds it there. The chunk is not loaded and no event is fired. Writes 0 when
        /// there is no such entity (any more), also when it is loaded again.
        fn open_unloaded(ctx: Ctx, world: WorldHandle, entity: Uuid) -> Bool [write(world)];
        /// Since 1.36. Ends `open_unloaded` of the same entity: it is stored as it is now, in the
        /// chunk it is in now. In a loaded chunk it stays in the world. The next tick ends what
        /// was not ended. Nothing happens for another entity.
        fn close_unloaded(ctx: Ctx, world: WorldHandle, entity: Uuid) [write(world)];
        /// Since 1.37. Sends an entity and what rides it to another loaded world, with `flags` as
        /// for `move_now`, but without an exclusive task: it is queued, and [`status::OK`] says
        /// no more than that. All stay where they are until the chunks around `to` are loaded;
        /// then the entity gets off its own vehicle and moves in one step with who rides it at
        /// that moment, players too. Who got off or logged out stays behind, and so does what
        /// rides a player.
        ///
        /// Nothing moves when the entity is dead, removed or unloaded by then, one that rides it
        /// is dead, the target world is unloaded, or an entity there has one of the UUIDs. Every
        /// riding player gets `PLAYER_TELEPORT` (cause `PLUGIN`) before anything changes; when a
        /// handler cancels one or changes its destination, nothing moves either. No call or event
        /// reports a dropped move, `ENTITY_WORLD_CHANGE` shows the arrival. A newer move of the
        /// entity, also through a portal, replaces one that waits; a stop of the server drops it.
        /// UUIDs stay, network ids change.
        ///
        /// [`status::INVALID_ARGUMENT`] for a player (`players.move_to`) and for the world the
        /// entity is in; [`status::NOT_FOUND`] for a world that is not loaded; [`status::DENIED`]
        /// for a dead entity.
        fn move_to(ctx: Ctx, entity: Uuid, to: In<Location>, flags: u32) [write(entity)];
        /// Since 1.40. Shows entities that only clients know, by the network ids of the packets
        /// a plugin sends, as passengers of the entity: every `set_passengers` of it, also to
        /// players that see it later and to the player itself, names them after its own
        /// passengers. Replaces the ones shown before; none ends it. At most
        /// [`entity_limits::MAX_SHOWN_PASSENGERS`]. Only a view: `passengers` does not list them,
        /// no event is fired and nothing is saved. It ends when the entity is removed, a player
        /// respawns or it changes worlds.
        fn set_shown_passengers(ctx: Ctx, entity: Uuid, network_ids: Items<i32>) [write(entity)];
        /// Since 1.40. How many passengers of `set_shown_passengers` the entity still has.
        fn shown_passengers(ctx: Ctx, entity: Uuid) -> u32 [read(entity)];
    }
}

unit!(Entities);
