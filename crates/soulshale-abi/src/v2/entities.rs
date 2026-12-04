//! `soulshale.entities`: entities (players too) on their owner: where they are, spawning and
//! removing them, properties, names, passengers, attributes, effects, persistent data.

use super::prelude::*;

decl! {
    types {}
    consts {
        /// Properties of entities for `get` and `set` (players too; the `PLAYER_*` ones only
        /// players). Flags are [`value_tag::BOOL`], counts [`value_tag::INT`], the others
        /// [`value_tag::FLOAT`] unless they say otherwise; `set` converts numbers.
        pub mod prop: u32 {
            /// Health of a living entity (0 kills it).
            HEALTH = 1,
            /// Its maximum health (read only; the `max_health` attribute).
            MAX_HEALTH = 2,
            /// Absorption hearts.
            ABSORPTION = 3,
            /// Ticks it still burns.
            FIRE_TICKS = 4,
            /// Ticks it froze in powder snow.
            FREEZE_TICKS = 5,
            /// Air supply in ticks.
            AIR = 6,
            /// Fall distance in blocks.
            FALL_DISTANCE = 7,
            /// Without gravity.
            NO_GRAVITY = 8,
            /// Silent.
            SILENT = 9,
            /// Glowing (the flag of its data, not the effect).
            GLOWING = 10,
            /// Invulnerable (except to creative players and the void).
            INVULNERABLE = 11,
            /// A mob without AI.
            NO_AI = 12,
            /// A mob that never despawns.
            PERSISTENT = 13,
            /// Its custom name is always shown.
            CUSTOM_NAME_VISIBLE = 14,
            /// Invisible (the shared flag, not the effect).
            INVISIBLE = 15,
            /// On the ground (read only).
            ON_GROUND = 16,
            /// The age of an animal or villager (negative: a baby).
            AGE = 17,
            /// Ticks it exists (read only for players).
            TICKS_LIVED = 18,
            /// Ticks before it may use a portal again.
            PORTAL_COOLDOWN = 19,
            /// Sneaking (the shared crouching flag; settable since 2.3, a player's client sets its
            /// own again with its next input).
            SNEAKING = 20,
            /// Sprinting (the shared flag; settable since 2.3, a player's client sets its own
            /// again with its next input).
            SPRINTING = 21,
            /// The entity's network id in packets (read only).
            NETWORK_ID = 22,
            /// The width of its bounding box in blocks, for its current pose and size (read
            /// only).
            WIDTH = 23,
            /// The height of its bounding box in blocks (read only).
            HEIGHT = 24,
            /// Its yaw (`yRot`) in degrees; setting it turns it in place without a teleport.
            YAW = 25,
            /// Its pitch (`xRot`) in degrees, -90 to 90.
            PITCH = 26,
            /// The yaw of its head (`yHeadRot`) in degrees.
            HEAD_YAW = 27,
            /// The yaw of a living entity's body (`yBodyRot`) in degrees.
            BODY_YAW = 28,
            /// Its pose (`Pose` in protocol order: 0 standing, 1 fall flying, 2 sleeping, 3
            /// swimming, 5 crouching, ...); set only for an NPC or a mannequin.
            POSE = 29,
            /// An NPC's Vanilla AI (its goals, target selection and kind-specific AI); its
            /// navigation and movement run either way. [`status::INVALID_ARGUMENT`] for an
            /// entity that is no NPC.
            NPC_AI = 30,
            /// Whether a mob follows a path of its navigation (read only).
            NAVIGATING = 31,
            /// Setting it makes a mob jump with its next AI tick; reads false.
            JUMP = 32,
            /// Whether a player NPC is shown in the tab list.
            NPC_LISTED = 33,
            /// The hand ([`hand`]) whose item a living entity uses now, -1 while it uses none
            /// (read only).
            ITEM_USE_HAND = 34,
            /// Ticks the item use still takes (0 while none goes on). Set (players): the use
            /// going on ends that many ticks from now.
            ITEM_USE_REMAINING = 35,
            /// Setting it to a hand ([`hand`]) starts using the item in that hand as
            /// `LivingEntity.startUsingItem` does (players; reads 0).
            ITEM_USE_START = 36,
            /// Setting it ends the item use as one of [`item_use_end`] says; mobs take only
            /// `STOP` (reads 0).
            ITEM_USE_END = 37,
            /// Ticks left in which hits only count by what they deal above the last one
            /// (`invulnerableTime`).
            NO_DAMAGE_TICKS = 38,
            /// Since 2.1. The damage of the last hit that counted in full (`lastHurt`): within
            /// [`prop::NO_DAMAGE_TICKS`] a hit counts only by what it deals above it.
            LAST_DAMAGE = 39,
            /// Since 2.1. The ticks of invulnerability a full hit gives (20 in Vanilla, not
            /// saved); hits count only above the last one while more than half of them are left.
            MAX_NO_DAMAGE_TICKS = 40,
            /// Since 2.1. Whether players see the entity unless one is told otherwise by
            /// `Players.set_entity_hidden` (not saved).
            VISIBLE_BY_DEFAULT = 41,
            /// Since 2.2. Whether a `Shearable` (sheep, mooshroom, snow golem, bogged, copper
            /// golem, sulfur cube) is ready to be sheared (`readyForShearing`; read only).
            READY_TO_SHEAR = 42,
            /// Since 2.3. Gliding (`setSharedFlag(7)`, fall flying): the next tick ends it
            /// unless the entity can glide, as in Vanilla.
            GLIDING = 43,
            /// Since 2.3. Swimming (`setSwimming`): the next tick ends it out of water, as in
            /// Vanilla.
            SWIMMING = 44,
            /// Since 2.4. Tame (`TamableAnimal.isTame`, `AbstractHorse.isTamed`): a tamable
            /// animal set wild loses its owner, a wolf gets its tame or wild health.
            TAMED = 45,
            /// Since 2.4. An axolotl playing dead (`DATA_PLAYING_DEAD`; its next tick sets it
            /// from its brain again, as in Vanilla).
            PLAYING_DEAD = 46,
            /// Since 2.4. The spell an evoker or illusioner casts (`IllagerSpell` id: 0 none,
            /// 1 summon vex, 2 fangs, 3 wololo, 4 disappear, 5 blindness).
            SPELL = 47,
            /// Since 2.4. A strider shivering out of warm blocks (`DATA_SUFFOCATING`).
            SHIVERING = 48,
            /// Since 2.4. A vex or ghast charging its attack (`isCharging`).
            CHARGING = 49,
            /// Since 2.4. The game time a neutral mob's anger ends (`anger_end_time`; -1 or a
            /// time not after the world's game time: not angry).
            ANGER_END = 50,
            /// Since 2.5. Whether a living entity collides (Paper's `LivingEntity.collides`): 0, it
            /// neither pushes nor is pushed. Not saved, as on Paper.
            COLLIDABLE = 51,
            /// Since 2.5. Whether a mob is aware (Paper's `Mob.aware`): 0, it runs no AI (goals,
            /// brain, navigation), only physics. Saved as Paper's `Bukkit.Aware`.
            AWARE = 52,
            /// Since 2.5. Whether a fireball's or primed TNT's explosion (a small fireball's hit)
            /// sets fire (`Explosive.isIncendiary`): 0 or 1; -1 (also to set) leaves it to
            /// Vanilla (`mobGriefing` for fireballs, no fire for TNT). Not saved, as on Paper.
            INCENDIARY = 53,
            /// Since 2.5. A living entity's maximum air in ticks (`getMaxAirSupply`, 300 for most
            /// types): the cap its air refills to. Saved as Paper's `Bukkit.MaxAirSupply`.
            MAX_AIR = 54,
            /// Players: food level, 0 to 20.
            PLAYER_FOOD = 64,
            /// Players: saturation, 0 to the food level.
            PLAYER_SATURATION = 65,
            /// Players: exhaustion, 0 to 40.
            PLAYER_EXHAUSTION = 66,
            /// Players: experience level.
            PLAYER_XP_LEVEL = 67,
            /// Players: progress to the next level, 0 to 1.
            PLAYER_XP_PROGRESS = 68,
            /// Players: total experience points (read only).
            PLAYER_XP_TOTAL = 69,
            /// Players: game mode, one of [`game_mode`] (set: as `/gamemode`, with its event).
            PLAYER_GAME_MODE = 70,
            /// Players: flying now.
            PLAYER_FLYING = 71,
            /// Players: may fly (a game mode change sets it again; taking it away ends the
            /// flight).
            PLAYER_MAY_FLY = 72,
            /// Players: flying speed, -1 to 1 (Vanilla's default 0.05).
            PLAYER_FLY_SPEED = 73,
            /// Players: walking speed, -1 to 1 (Vanilla's default 0.1; set: the
            /// `movement_speed` base too).
            PLAYER_WALK_SPEED = 74,
            /// Players: the selected hotbar slot, 0 to 8.
            PLAYER_SELECTED_SLOT = 75,
            /// Players: ignored by the night skip: counts as sleeping while another player
            /// sleeps (not saved).
            PLAYER_SLEEPING_IGNORED = 76,
            /// Players: an own time, only sent to the player (not saved). Set: an own time that
            /// runs on with the world's, this many ticks ahead (0: the world's time again).
            /// Get: the offset, 0 without one.
            PLAYER_TIME = 77,
            /// Players: set: an own time that stands still at the world's day start plus this
            /// many ticks. Get: whether the own time stands still.
            PLAYER_TIME_FIXED = 78,
            /// Players: an own weather, only sent to the player (not saved): 0 the world's, 1
            /// clear, 2 downfall.
            PLAYER_WEATHER = 79,
            /// Since 2.3. Players: ticks per heal while saturated with a full food bar (Vanilla's
            /// 10, not saved; a respawn starts over at it).
            PLAYER_SATURATED_REGEN_RATE = 80,
            /// Since 2.3. Players: ticks per heal at a food level of 18 or more without
            /// saturation (Vanilla's 80, not saved).
            PLAYER_UNSATURATED_REGEN_RATE = 81,
            /// Since 2.3. Players: ticks per starvation hit at food level 0 (Vanilla's 80, not
            /// saved).
            PLAYER_STARVATION_RATE = 82,
            /// Since 2.6. A fishing hook's state (`FishHookState` id: 0 flying, 1 hooked in an
            /// entity, 2 bobbing; read only).
            HOOK_STATE = 128,
            /// Since 2.6. Whether a fishing hook fishes in open water (`openWater`: treasure
            /// can bite; read only).
            HOOK_OPEN_WATER = 129,
            /// Since 2.6. The entity a fishing hook is hooked in (`hookedIn`), a
            /// [`value_tag::UUID`] (nil: none). Set: as `setHookedEntity`, an entity of the
            /// hook's world or nil; the hook's next tick follows it.
            HOOK_HOOKED = 130,
            /// Since 2.6. Ticks until a fish starts to swim to a bobbing hook
            /// (`timeUntilLured`).
            HOOK_LURE_TIME = 131,
            /// Since 2.6. Ticks until the fish that swims to the hook bites
            /// (`timeUntilHooked`).
            HOOK_BITE_TIME = 132,
            /// Since 2.6. Where an eye of ender flies (`target`), a [`value_tag::VEC3`];
            /// [`value_tag::NONE`] without one. Set: that target as it is, without the reset of
            /// [`prop::EYE_SIGNAL_TO`].
            EYE_TARGET = 133,
            /// Since 2.6. Setting a [`value_tag::VEC3`] sends an eye of ender there as
            /// `signalTo`: at most 12 blocks on and 8 up, its life starts over and it rolls
            /// again whether it drops (reads [`value_tag::NONE`]).
            EYE_SIGNAL_TO = 134,
            /// Since 2.6. Ticks an eye of ender flew (`life`): after 80 it drops or shatters.
            EYE_LIFE = 135,
            /// Since 2.6. Whether an eye of ender drops as an item at its end
            /// (`surviveAfterDeath`).
            EYE_DROP = 136,
            /// Since 2.6. A boat's status (`AbstractBoat.Status` id: 0 in water, 1 under water,
            /// 2 under flowing water, 3 on land, 4 in the air; -1 before its first tick; read
            /// only).
            BOAT_STATUS = 137,
        }
        /// How [`prop::ITEM_USE_END`] ends an item use.
        pub mod item_use_end: u32 {
            /// `stopUsingItem`: the use stops without its effect.
            STOP = 0,
            /// `releaseUsingItem`, as when the client lets go: a drawn bow shoots, a trident is
            /// thrown.
            RELEASE = 1,
            /// `completeUsingItem`: the use finishes now, a consumable is consumed.
            COMPLETE = 2,
        }
        /// Since 2.2. Actions of [`Entities::act`]: what entities do that no property or data
        /// merge gives. Each says what it takes from [`ActionSpec`] and what it writes.
        pub mod entity_action: u32 {
            /// A creeper explodes at once as at the end of its fuse (`Creeper.explodeCreeper`).
            /// Writes true.
            CREEPER_EXPLODE = 1,
            /// A `Shearable` ready for it ([`prop::READY_TO_SHEAR`]) is sheared as by shears, its
            /// sounds in the sound source `arg` (`SoundSource` in protocol order: 0 master, 1
            /// music, 2 records, 3 weather, 4 blocks, 5 hostile, 6 neutral, 7 players, ...).
            /// Writes whether it was sheared.
            SHEAR = 2,
            /// A goat rams the entity `target` (its `ram_target` memory set to the target's
            /// position). Writes true.
            GOAT_RAM = 3,
            /// A villager restocks every offer (`Villager.restock`). Writes true.
            VILLAGER_RESTOCK = 4,
            /// A villager updates the demand of its offers (`updateDemand`). Writes true.
            VILLAGER_UPDATE_DEMAND = 5,
            /// A villager rises `arg` levels (`increaseMerchantCareer` per level: the offers of
            /// each new level added). [`status::INVALID_ARGUMENT`] when `arg` is below 1 or the
            /// level would pass 5. Writes true.
            VILLAGER_INCREASE_LEVEL = 6,
            /// A villager gets the offers of its current level `arg` times more
            /// (`updateTrades`). [`status::INVALID_ARGUMENT`] when `arg` is below 1. Writes true.
            VILLAGER_ADD_TRADES = 7,
            /// A villager shakes its head with a no (`setUnhappy`). Writes true.
            VILLAGER_SHAKE_HEAD = 8,
            /// A sleeping villager wakes up (`stopSleeping`). Writes whether it slept.
            VILLAGER_WAKE_UP = 9,
            /// A villager lies down in the bed at `pos` (`startSleeping`). Writes false when no
            /// free villager bed is there or it sleeps already.
            VILLAGER_SLEEP = 10,
            /// A villager turns into a zombie villager as one a zombie killed
            /// (`convertVillagerToZombieVillager`, on any difficulty). Writes the UUID of the
            /// zombie villager; [`status::ERROR`] when a plugin cancelled the conversion.
            VILLAGER_ZOMBIFY = 11,
            /// Since 2.5. A living entity collides with the entity `target` against its
            /// [`prop::COLLIDABLE`] (Paper's `collidableExemptions`, not saved): `arg` 1 adds
            /// `target`, 0 removes it, 2 removes all. Writes whether anything changed.
            COLLIDABLE_EXEMPT = 12,
            /// Since 2.6. A mob or boat is tied to the entity `target` as `setLeashedTo(target,
            /// true)`, after its old lead came off without a lead item (`removeLeash`); a nil
            /// `target` only takes the old lead off. Writes whether anything changed.
            LEASH = 32,
            /// Since 2.6. A player lies down in the bed at `pos` as `startSleepInBed`, the bed
            /// event included; `arg` 1 ignores the time of day and monsters nearby (Bukkit's
            /// `force`). Writes whether the player sleeps now.
            PLAYER_SLEEP = 33,
            /// Since 2.6. A sleeping player wakes up as `stopSleepInBed(true, arg == 1)` (`arg`
            /// 1 updates the world's sleeping players at once). Writes whether it slept.
            PLAYER_WAKE_UP = 34,
            /// Since 2.6. A fishing hook pulls the entity it is hooked in toward its owner
            /// (`pullEntity`). Writes whether it is hooked in one.
            HOOK_PULL = 35,
            /// Since 2.6. Writes where part `arg` of an ender dragon is (`EnderDragonPart`, 0
            /// head, 1 neck, 2 body, 3 to 5 tail, 6 and 7 wings), a [`value_tag::VEC3`]; its
            /// network id is the dragon's plus `arg` plus 1.
            DRAGON_PART = 36,
        }
        /// Flags of [`EffectSpec::flags`].
        pub mod effect_flag: u32 {
            /// Ambient (as from a beacon).
            AMBIENT = 1,
            /// Without particles.
            HIDE_PARTICLES = 2,
            /// Without the icon in the inventory and HUD.
            HIDE_ICON = 4,
        }
        /// Attribute modifier operations, as `/attribute`.
        pub mod attribute_op: u32 {
            /// `add_value`.
            ADD_VALUE = 0,
            /// `add_multiplied_base`.
            ADD_MULTIPLIED_BASE = 1,
            /// `add_multiplied_total`.
            ADD_MULTIPLIED_TOTAL = 2,
        }
        /// Limits of entity queries.
        pub mod entity_limits: u32 {
            /// The longest side of a box `in_box` takes, in blocks.
            MAX_BOX_SIDE = 2048,
        }
    }
    structs {
        /// Where `damage` comes from (Vanilla's `DamageSource`). Since 2.3.
        pub struct DamageSpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// The damage type (`minecraft:damage_type`); [`key::NONE`]: `minecraft:generic`.
            pub kind: Key,
            /// The responsible entity (`causingEntity`), nil for none.
            pub causing: Uuid,
            /// The entity that hit (`directEntity`), nil for none.
            pub direct: Uuid,
            /// Whether `pos` is set.
            pub has_pos: u32,
            /// Where it came from (`sourcePosition`), else the direct entity's position.
            pub pos: Vec3,
        }
        /// An entity to spawn (`spawn`).
        pub struct SpawnSpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// Its type, e.g. the key of `minecraft:zombie`.
            pub kind: Key,
            /// Where.
            pub pos: Vec3,
            /// Yaw in degrees.
            pub yaw: f32,
            /// Pitch in degrees.
            pub pitch: f32,
            /// Data as `/summon` takes it (SNBT); empty for none.
            pub nbt: Str,
        }
        /// An entity as `in_box` reports it.
        pub struct EntityInfo {
            /// Its UUID.
            pub uuid: Uuid,
            /// Its position.
            pub pos: Vec3,
            /// Yaw in degrees.
            pub yaw: f32,
            /// Pitch in degrees.
            pub pitch: f32,
            /// Its type.
            pub kind: Key,
        }
        /// An attribute's base and its value with modifiers.
        pub struct AttributeValue {
            /// The base value.
            pub base: f64,
            /// The value with every modifier.
            pub value: f64,
        }
        /// An attribute modifier.
        pub struct AttributeModifier {
            /// Its id (`namespace:path`; without a namespace the plugin's id).
            pub id: Str,
            /// Its amount.
            pub amount: f64,
            /// One of [`attribute_op`].
            pub operation: u32,
        }
        /// An effect to give (`add_effect`).
        pub struct EffectSpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// The effect, e.g. the key of `minecraft:speed`.
            pub effect: Key,
            /// Duration in ticks (-1: infinite).
            pub duration_ticks: i32,
            /// Amplifier (0 is level I).
            pub amplifier: i32,
            /// Bits of [`effect_flag`].
            pub flags: u32,
        }
        /// Since 2.2. An action of an entity ([`Entities::act`]).
        pub struct ActionSpec {
            /// Size of this record in bytes.
            pub size: u32,
            /// One of [`entity_action`].
            pub action: u32,
            /// The number the action takes, 0 otherwise.
            pub arg: i64,
            /// The entity the action is aimed at, [`Uuid::NIL`] otherwise.
            pub target: Uuid,
            /// The block the action is aimed at.
            pub pos: BlockPos,
        }
    }
}

output_by_pointer!(AttributeValue);

interface! {
    /// Entities on their owner.
    pub interface Entities = "soulshale.entities" (2, 6), export soulshale_entities {
        /// Where the entity is.
        fn location(ctx: Ctx, entity: Uuid) -> Location [read(entity)];
        /// Its type.
        fn kind(ctx: Ctx, entity: Uuid) -> Key [read(entity)];
        /// Teleports the entity; players may go to another world, other entities only within
        /// theirs.
        fn teleport(ctx: Ctx, entity: Uuid, to: In<Location>) [write(entity)];
        /// Sets the entity's motion in blocks per tick (at most 10 per axis).
        fn set_velocity(ctx: Ctx, entity: Uuid, velocity: Vec3) [write(entity)];
        /// Spawns an entity as `/summon` does; writes its UUID.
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
        /// Mounts the entity on a vehicle as `/ride mount` (it leaves its old vehicle).
        fn mount(ctx: Ctx, entity: Uuid, vehicle: Uuid) [write(entity)];
        /// Dismounts the entity as `/ride dismount`.
        fn dismount(ctx: Ctx, entity: Uuid) [write(entity)];
        /// An attribute of a living entity, e.g. the key of `minecraft:movement_speed`.
        fn attribute(ctx: Ctx, entity: Uuid, attribute: Key) -> AttributeValue [read(entity)];
        /// Sets an attribute's base value as `/attribute ... base set`.
        fn set_attribute_base(ctx: Ctx, entity: Uuid, attribute: Key, base: f64) [write(entity)];
        /// The modifiers of an attribute, its own then those of a player's equipment.
        fn modifiers(ctx: Ctx, entity: Uuid, attribute: Key) -> Each<AttributeModifier> [read(entity)];
        /// Adds an attribute modifier as `/attribute ... modifier add`.
        fn add_modifier(ctx: Ctx, entity: Uuid, attribute: Key, modifier: In<AttributeModifier>) [write(entity)];
        /// Removes an attribute modifier by its id.
        fn remove_modifier(ctx: Ctx, entity: Uuid, attribute: Key, id: Str) [write(entity)];
        /// Gives a living entity an effect.
        fn add_effect(ctx: Ctx, entity: Uuid, effect: In<EffectSpec>) [write(entity)];
        /// Removes an effect ([`key::NONE`]: all).
        fn remove_effect(ctx: Ctx, entity: Uuid, effect: Key) [write(entity)];
        /// The entity's data as `/data get entity` shows it, as SNBT.
        fn nbt(ctx: Ctx, entity: Uuid) -> Str [read(entity)];
        /// Merges SNBT into the entity's data as `/data merge entity` (not players).
        fn merge_nbt(ctx: Ctx, entity: Uuid, snbt: Str) [write(entity)];
        /// A persistent data value (one element); [`status::NOT_FOUND`] when there is none.
        /// Keys are `namespace:path`; without a namespace the plugin's id. Saved with the
        /// entity.
        fn data(ctx: Ctx, entity: Uuid, key: Str) -> Each<DataValue> [read(entity)];
        /// Sets a persistent data value (at most [`data_limits::MAX_VALUE`] bytes and
        /// [`data_limits::MAX_KEYS`] keys).
        fn set_data(ctx: Ctx, entity: Uuid, key: Str, value: In<DataValue>) [write(entity)];
        /// Removes a persistent data value; OK when there is none.
        fn remove_data(ctx: Ctx, entity: Uuid, key: Str) [write(entity)];
        /// The persistent data keys.
        fn data_keys(ctx: Ctx, entity: Uuid) -> Each<Str> [read(entity)];
        /// The players the entity is shown to.
        fn viewers(ctx: Ctx, entity: Uuid) -> Each<Uuid> [read(entity)];
        /// Since 2.1. Gives a living entity an attribute its type does not have
        /// (`Attributable.registerAttribute`) at the attribute's default; writes true, also
        /// when it has the attribute already. [`status::INVALID_ARGUMENT`] for a key that is no
        /// attribute.
        fn register_attribute(ctx: Ctx, entity: Uuid, attribute: Key) -> Bool [write(entity)];
        /// Since 2.2. The entity does an action ([`entity_action`]); writes what the action
        /// says. [`status::INVALID_ARGUMENT`] for an entity the action is not for.
        fn act(ctx: Ctx, entity: Uuid, spec: In<ActionSpec>) -> Value [write(entity)];
        /// Since 2.3. Hurts the entity as `hurtServer` (Bukkit's `Damageable.damage`): armour,
        /// effects, invulnerability and the hurt events as for any damage. Writes whether it
        /// was hurt. The causing and direct entities must be in the same world.
        fn damage(ctx: Ctx, entity: Uuid, amount: f32, source: In<DamageSpec>) -> Bool [write(entity)];
    }
}

unit!(Entities);
