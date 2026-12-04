//! Generated from the ABI's definition of the events by `tests/generated.rs`: do not edit.

#![allow(clippy::doc_markdown, reason = "the documentation is the definition's")]
#![allow(clippy::wildcard_imports, reason = "every record of the events")]

use soulshale_abi::v2 as abi;

use super::EventKind;
use super::records::*;

///  A player joined, after the join message (`PlayerJoinEvent`).
#[derive(Debug)]
pub enum PlayerJoin {}

impl EventKind for PlayerJoin {
    const KIND: u32 = abi::events::event::PLAYER_JOIN;
    type Event<'a> = PlayerJoinEvent<'a>;
}

///  A player left (`PlayerJoinEvent`).
#[derive(Debug)]
pub enum PlayerLeave {}

impl EventKind for PlayerLeave {
    const KIND: u32 = abi::events::event::PLAYER_LEAVE;
    type Event<'a> = PlayerJoinEvent<'a>;
}

///  A player logs in, after the server's own checks (bans, whitelist, player limit),
///  before configuration (`LoginEvent`); runs on the global owner. Cancelled means
///  refused: handlers may refuse with a message or let a refused player in.
#[derive(Debug)]
pub enum PlayerLogin {}

impl EventKind for PlayerLogin {
    const KIND: u32 = abi::events::event::PLAYER_LOGIN;
    type Event<'a> = LoginEvent<'a>;
}

///  A player sends a chat message (`PlayerTextEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerChat {}

impl EventKind for PlayerChat {
    const KIND: u32 = abi::events::event::PLAYER_CHAT;
    type Event<'a> = PlayerTextEvent<'a>;
}

///  A player runs a command (`PlayerTextEvent`, without `/`); cancellable.
#[derive(Debug)]
pub enum PlayerCommand {}

impl EventKind for PlayerCommand {
    const KIND: u32 = abi::events::event::PLAYER_COMMAND;
    type Event<'a> = PlayerTextEvent<'a>;
}

///  The players of a world that moved this tick (`PlayersMovedEvent`); batched.
#[derive(Debug)]
pub enum PlayersMoved {}

impl EventKind for PlayersMoved {
    const KIND: u32 = abi::events::event::PLAYERS_MOVED;
    type Event<'a> = PlayersMovedEvent<'a>;
}

///  A player moved or turned (`PlayerMoveEvent`), per movement packet; cancellable:
///  the player is set back. Read-only context.
#[derive(Debug)]
pub enum PlayerMove {}

impl EventKind for PlayerMove {
    const KIND: u32 = abi::events::event::PLAYER_MOVE;
    type Event<'a> = PlayerMoveEvent<'a>;
}

///  A player is about to be teleported (`PlayerTeleportEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerTeleport {}

impl EventKind for PlayerTeleport {
    const KIND: u32 = abi::events::event::PLAYER_TELEPORT;
    type Event<'a> = PlayerTeleportEvent<'a>;
}

///  A player uses its item on a block or in the air, hits a block or swings, or steps
///  on a pressure plate (`InteractEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerInteract {}

impl EventKind for PlayerInteract {
    const KIND: u32 = abi::events::event::PLAYER_INTERACT;
    type Event<'a> = InteractEvent<'a>;
}

///  A player uses its item on an entity (`InteractEntityEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerInteractEntity {}

impl EventKind for PlayerInteractEntity {
    const KIND: u32 = abi::events::event::PLAYER_INTERACT_ENTITY;
    type Event<'a> = InteractEntityEvent<'a>;
}

///  A player is about to attack an entity (`InteractEntityEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerAttackEntity {}

impl EventKind for PlayerAttackEntity {
    const KIND: u32 = abi::events::event::PLAYER_ATTACK_ENTITY;
    type Event<'a> = InteractEntityEvent<'a>;
}

///  A player drops an item (`PlayerItemEvent`); cancellable: the item stays.
#[derive(Debug)]
pub enum PlayerDropItem {}

impl EventKind for PlayerDropItem {
    const KIND: u32 = abi::events::event::PLAYER_DROP_ITEM;
    type Event<'a> = PlayerItemEvent<'a>;
}

///  A player starts or stops sneaking (`PlayerToggleEvent`).
#[derive(Debug)]
pub enum PlayerToggleSneak {}

impl EventKind for PlayerToggleSneak {
    const KIND: u32 = abi::events::event::PLAYER_TOGGLE_SNEAK;
    type Event<'a> = PlayerToggleEvent<'a>;
}

///  A player starts or stops sprinting (`PlayerToggleEvent`).
#[derive(Debug)]
pub enum PlayerToggleSprint {}

impl EventKind for PlayerToggleSprint {
    const KIND: u32 = abi::events::event::PLAYER_TOGGLE_SPRINT;
    type Event<'a> = PlayerToggleEvent<'a>;
}

///  A player starts or stops flying (`PlayerToggleEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerToggleFlight {}

impl EventKind for PlayerToggleFlight {
    const KIND: u32 = abi::events::event::PLAYER_TOGGLE_FLIGHT;
    type Event<'a> = PlayerToggleEvent<'a>;
}

///  A player selects another hotbar slot (`ItemHeldEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerItemHeld {}

impl EventKind for PlayerItemHeld {
    const KIND: u32 = abi::events::event::PLAYER_ITEM_HELD;
    type Event<'a> = ItemHeldEvent<'a>;
}

///  A player finishes eating or drinking (`PlayerItemEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerItemConsume {}

impl EventKind for PlayerItemConsume {
    const KIND: u32 = abi::events::event::PLAYER_ITEM_CONSUME;
    type Event<'a> = PlayerItemEvent<'a>;
}

///  A player is about to be kicked (`KickEvent`); cancellable (not for protocol
///  errors and shutdown).
#[derive(Debug)]
pub enum PlayerKick {}

impl EventKind for PlayerKick {
    const KIND: u32 = abi::events::event::PLAYER_KICK;
    type Event<'a> = KickEvent<'a>;
}

///  A player's statistic changes (`StatisticEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerStatistic {}

impl EventKind for PlayerStatistic {
    const KIND: u32 = abi::events::event::PLAYER_STATISTIC;
    type Event<'a> = StatisticEvent<'a>;
}

///  A player's client reports a resource pack status (`ResourcePackEvent`).
#[derive(Debug)]
pub enum PlayerResourcePack {}

impl EventKind for PlayerResourcePack {
    const KIND: u32 = abi::events::event::PLAYER_RESOURCE_PACK;
    type Event<'a> = ResourcePackEvent<'a>;
}

///  A player swaps the items of its hands (`SwapHandsEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerSwapHands {}

impl EventKind for PlayerSwapHands {
    const KIND: u32 = abi::events::event::PLAYER_SWAP_HANDS;
    type Event<'a> = SwapHandsEvent<'a>;
}

///  A player gains experience from an orb (`ExpChangeEvent`).
#[derive(Debug)]
pub enum PlayerExpChange {}

impl EventKind for PlayerExpChange {
    const KIND: u32 = abi::events::event::PLAYER_EXP_CHANGE;
    type Event<'a> = ExpChangeEvent<'a>;
}

///  A player is about to throw or shoot a projectile from an item it uses
///  (`LaunchProjectileEvent`); cancellable: the item stays.
#[derive(Debug)]
pub enum PlayerLaunchProjectile {}

impl EventKind for PlayerLaunchProjectile {
    const KIND: u32 = abi::events::event::PLAYER_LAUNCH_PROJECTILE;
    type Event<'a> = LaunchProjectileEvent<'a>;
}

///  A fishing rod action (`FishEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerFish {}

impl EventKind for PlayerFish {
    const KIND: u32 = abi::events::event::PLAYER_FISH;
    type Event<'a> = FishEvent<'a>;
}

///  A player is about to fall asleep (`PlayerBlockEvent`: the bed's head);
///  cancellable.
#[derive(Debug)]
pub enum PlayerBedEnter {}

impl EventKind for PlayerBedEnter {
    const KIND: u32 = abi::events::event::PLAYER_BED_ENTER;
    type Event<'a> = PlayerBlockEvent<'a>;
}

///  A player left its bed (`PlayerBlockEvent`).
#[derive(Debug)]
pub enum PlayerBedLeave {}

impl EventKind for PlayerBedLeave {
    const KIND: u32 = abi::events::event::PLAYER_BED_LEAVE;
    type Event<'a> = PlayerBlockEvent<'a>;
}

///  A bed or respawn anchor is about to become a player's respawn point
///  (`PlayerBlockEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerSpawnChange {}

impl EventKind for PlayerSpawnChange {
    const KIND: u32 = abi::events::event::PLAYER_SPAWN_CHANGE;
    type Event<'a> = PlayerBlockEvent<'a>;
}

///  A player died (`PlayerDeathEvent`).
#[derive(Debug)]
pub enum PlayerDeath {}

impl EventKind for PlayerDeath {
    const KIND: u32 = abi::events::event::PLAYER_DEATH;
    type Event<'a> = PlayerDeathEvent<'a>;
}

///  A player respawned (`PlayerWorldEvent`).
#[derive(Debug)]
pub enum PlayerRespawn {}

impl EventKind for PlayerRespawn {
    const KIND: u32 = abi::events::event::PLAYER_RESPAWN;
    type Event<'a> = PlayerWorldEvent<'a>;
}

///  A player arrived in another world (`PlayerWorldEvent`).
#[derive(Debug)]
pub enum PlayerChangeWorld {}

impl EventKind for PlayerChangeWorld {
    const KIND: u32 = abi::events::event::PLAYER_CHANGE_WORLD;
    type Event<'a> = PlayerWorldEvent<'a>;
}

///  A player's game mode is about to change (`GameModeEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerGameModeChange {}

impl EventKind for PlayerGameModeChange {
    const KIND: u32 = abi::events::event::PLAYER_GAME_MODE_CHANGE;
    type Event<'a> = GameModeEvent<'a>;
}

///  A player completed an advancement (`AdvancementEvent`).
#[derive(Debug)]
pub enum PlayerAdvancementDone {}

impl EventKind for PlayerAdvancementDone {
    const KIND: u32 = abi::events::event::PLAYER_ADVANCEMENT_DONE;
    type Event<'a> = AdvancementEvent<'a>;
}

///  A player sent a message on a channel a plugin registered
///  (`PluginMessageEvent`).
#[derive(Debug)]
pub enum PlayerPluginMessage {}

impl EventKind for PlayerPluginMessage {
    const KIND: u32 = abi::events::event::PLAYER_PLUGIN_MESSAGE;
    type Event<'a> = PluginMessageEvent<'a>;
}

///  Since 2.1. A player clicked a dialog button or link with a custom action
///  (`CustomClickEvent`).
#[derive(Debug)]
pub enum PlayerCustomClick {}

impl EventKind for PlayerCustomClick {
    const KIND: u32 = abi::events::event::PLAYER_CUSTOM_CLICK;
    type Event<'a> = CustomClickEvent<'a>;
}

///  Since 2.7. A criterion of an advancement was revoked from a player
///  (`AdvancementCriterionEvent`).
#[derive(Debug)]
pub enum PlayerAdvancementCriterionRevoke {}

impl EventKind for PlayerAdvancementCriterionRevoke {
    const KIND: u32 = abi::events::event::PLAYER_ADVANCEMENT_CRITERION_REVOKE;
    type Event<'a> = AdvancementCriterionEvent<'a>;
}

///  Since 2.7. A done advancement was revoked from a player, after its last
///  criterion (`AdvancementEvent`).
#[derive(Debug)]
pub enum PlayerAdvancementRevoke {}

impl EventKind for PlayerAdvancementRevoke {
    const KIND: u32 = abi::events::event::PLAYER_ADVANCEMENT_REVOKE;
    type Event<'a> = AdvancementEvent<'a>;
}

///  Since 2.2. A player's food level is about to change: eating, exhaustion, the
///  Saturation effect, cake (`FoodLevelEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerFoodLevelChange {}

impl EventKind for PlayerFoodLevelChange {
    const KIND: u32 = abi::events::event::PLAYER_FOOD_LEVEL_CHANGE;
    type Event<'a> = FoodLevelEvent<'a>;
}

///  Since 2.2. A player is about to empty or fill a bucket
///  (`BucketEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerBucket {}

impl EventKind for PlayerBucket {
    const KIND: u32 = abi::events::event::PLAYER_BUCKET;
    type Event<'a> = BucketEvent<'a>;
}

///  Since 2.2. A player's client reported another language
///  (`LocaleChangeEvent`).
#[derive(Debug)]
pub enum PlayerLocaleChange {}

impl EventKind for PlayerLocaleChange {
    const KIND: u32 = abi::events::event::PLAYER_LOCALE_CHANGE;
    type Event<'a> = LocaleChangeEvent<'a>;
}

///  Since 2.2. A player is about to pick up an arrow or trident from the ground
///  (`PickupArrowEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerPickupArrow {}

impl EventKind for PlayerPickupArrow {
    const KIND: u32 = abi::events::event::PLAYER_PICKUP_ARROW;
    type Event<'a> = PickupArrowEvent<'a>;
}

///  Since 2.2. An egg a player threw hit something and may hatch
///  (`EggThrowEvent`).
#[derive(Debug)]
pub enum PlayerEggThrow {}

impl EventKind for PlayerEggThrow {
    const KIND: u32 = abi::events::event::PLAYER_EGG_THROW;
    type Event<'a> = EggThrowEvent<'a>;
}

///  Since 2.2. A player clicked a recipe in the recipe book
///  (`RecipeBookClickEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerRecipeBookClick {}

impl EventKind for PlayerRecipeBookClick {
    const KIND: u32 = abi::events::event::PLAYER_RECIPE_BOOK_CLICK;
    type Event<'a> = RecipeBookClickEvent<'a>;
}

///  Since 2.2. A player is about to be granted a criterion of an advancement
///  (`AdvancementCriterionEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerAdvancementCriterion {}

impl EventKind for PlayerAdvancementCriterion {
    const KIND: u32 = abi::events::event::PLAYER_ADVANCEMENT_CRITERION;
    type Event<'a> = AdvancementCriterionEvent<'a>;
}

///  Since 2.3. A player's client sent its options: language, view distance, chat,
///  skin parts, main hand (`ClientOptionsEvent`).
#[derive(Debug)]
pub enum PlayerClientOptions {}

impl EventKind for PlayerClientOptions {
    const KIND: u32 = abi::events::event::PLAYER_CLIENT_OPTIONS;
    type Event<'a> = ClientOptionsEvent<'a>;
}

///  Since 2.3. A player's client loaded the world after joining or respawning, or the
///  server stopped waiting for it (`ClientLoadedEvent`).
#[derive(Debug)]
pub enum PlayerClientLoaded {}

impl EventKind for PlayerClientLoaded {
    const KIND: u32 = abi::events::event::PLAYER_CLIENT_LOADED;
    type Event<'a> = ClientLoadedEvent<'a>;
}

///  Since 2.3. A player pressed or released movement keys
///  (`InputEvent`).
#[derive(Debug)]
pub enum PlayerInput {}

impl EventKind for PlayerInput {
    const KIND: u32 = abi::events::event::PLAYER_INPUT;
    type Event<'a> = InputEvent<'a>;
}

///  Since 2.3. A player swings its arm (a left click)
///  (`ArmSwingEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerArmSwing {}

impl EventKind for PlayerArmSwing {
    const KIND: u32 = abi::events::event::PLAYER_ARM_SWING;
    type Event<'a> = ArmSwingEvent<'a>;
}

///  Since 2.3. A player attacked or used an entity id the server does not know
///  (`UnknownEntityEvent`).
#[derive(Debug)]
pub enum PlayerUseUnknownEntity {}

impl EventKind for PlayerUseUnknownEntity {
    const KIND: u32 = abi::events::event::PLAYER_USE_UNKNOWN_ENTITY;
    type Event<'a> = UnknownEntityEvent<'a>;
}

///  Since 2.3. A player opened, closed or filtered a recipe book
///  (`RecipeBookSettingsEvent`).
#[derive(Debug)]
pub enum PlayerRecipeBookSettings {}

impl EventKind for PlayerRecipeBookSettings {
    const KIND: u32 = abi::events::event::PLAYER_RECIPE_BOOK_SETTINGS;
    type Event<'a> = RecipeBookSettingsEvent<'a>;
}

///  Since 2.3. A player's connection closed after it joined
///  (`ConnectionCloseEvent`), after `PLAYER_LEAVE`.
#[derive(Debug)]
pub enum PlayerConnectionClose {}

impl EventKind for PlayerConnectionClose {
    const KIND: u32 = abi::events::event::PLAYER_CONNECTION_CLOSE;
    type Event<'a> = ConnectionCloseEvent<'a>;
}

///  Since 2.3. Where a joining player appears is decided
///  (`SpawnLocationEvent`); runs on the global owner.
#[derive(Debug)]
pub enum PlayerSpawnLocation {}

impl EventKind for PlayerSpawnLocation {
    const KIND: u32 = abi::events::event::PLAYER_SPAWN_LOCATION;
    type Event<'a> = SpawnLocationEvent<'a>;
}

///  Since 2.3. The console or RCON is about to run a command
///  (`ServerCommandEvent`); cancellable.
#[derive(Debug)]
pub enum ServerCommand {}

impl EventKind for ServerCommand {
    const KIND: u32 = abi::events::event::SERVER_COMMAND;
    type Event<'a> = ServerCommandEvent<'a>;
}

///  Since 2.3. A player or the console ran a command the server does not know
///  (`UnknownCommandEvent`).
#[derive(Debug)]
pub enum UnknownCommand {}

impl EventKind for UnknownCommand {
    const KIND: u32 = abi::events::event::UNKNOWN_COMMAND;
    type Event<'a> = UnknownCommandEvent<'a>;
}

///  An entity is about to take damage (`EntityDamageEvent`); cancellable.
#[derive(Debug)]
pub enum EntityDamage {}

impl EventKind for EntityDamage {
    const KIND: u32 = abi::events::event::ENTITY_DAMAGE;
    type Event<'a> = EntityDamageEvent<'a>;
}

///  A mob died (`EntityDeathEvent`).
#[derive(Debug)]
pub enum EntityDeath {}

impl EventKind for EntityDeath {
    const KIND: u32 = abi::events::event::ENTITY_DEATH;
    type Event<'a> = EntityDeathEvent<'a>;
}

///  An entity is about to be added to a world (`EntitySpawnEvent`); cancellable.
///  Not for players and entities loaded from disk.
#[derive(Debug)]
pub enum EntitySpawn {}

impl EventKind for EntitySpawn {
    const KIND: u32 = abi::events::event::ENTITY_SPAWN;
    type Event<'a> = EntitySpawnEvent<'a>;
}

///  An entity died and is about to drop its loot (`EntityDropsEvent`); players too,
///  before their inventory drops.
#[derive(Debug)]
pub enum EntityDrops {}

impl EventKind for EntityDrops {
    const KIND: u32 = abi::events::event::ENTITY_DROPS;
    type Event<'a> = EntityDropsEvent<'a>;
}

///  A mob is about to change its target (`EntityTargetEvent`); cancellable.
#[derive(Debug)]
pub enum EntityTarget {}

impl EventKind for EntityTarget {
    const KIND: u32 = abi::events::event::ENTITY_TARGET;
    type Event<'a> = EntityTargetEvent<'a>;
}

///  An explosion is about to happen (`ExplodeEvent`); cancellable.
#[derive(Debug)]
pub enum EntityExplode {}

impl EventKind for EntityExplode {
    const KIND: u32 = abi::events::event::ENTITY_EXPLODE;
    type Event<'a> = ExplodeEvent<'a>;
}

///  An entity picks up an item, arrow or trident (`PickupEvent`); cancellable.
#[derive(Debug)]
pub enum EntityPickupItem {}

impl EventKind for EntityPickupItem {
    const KIND: u32 = abi::events::event::ENTITY_PICKUP_ITEM;
    type Event<'a> = PickupEvent<'a>;
}

///  An animal is about to be tamed (`TameEvent`); cancellable.
#[derive(Debug)]
pub enum EntityTame {}

impl EventKind for EntityTame {
    const KIND: u32 = abi::events::event::ENTITY_TAME;
    type Event<'a> = TameEvent<'a>;
}

///  Two animals are about to make a child (`BreedEvent`); cancellable.
#[derive(Debug)]
pub enum EntityBreed {}

impl EventKind for EntityBreed {
    const KIND: u32 = abi::events::event::ENTITY_BREED;
    type Event<'a> = BreedEvent<'a>;
}

///  An entity is about to travel through a portal (`PortalEvent`); cancellable.
#[derive(Debug)]
pub enum EntityPortal {}

impl EventKind for EntityPortal {
    const KIND: u32 = abi::events::event::ENTITY_PORTAL;
    type Event<'a> = PortalEvent<'a>;
}

///  An entity is about to turn into another (`TransformEvent`); cancellable.
#[derive(Debug)]
pub enum EntityTransform {}

impl EventKind for EntityTransform {
    const KIND: u32 = abi::events::event::ENTITY_TRANSFORM;
    type Event<'a> = TransformEvent<'a>;
}

///  A death protection item is about to save an entity (`EntityEvent`);
///  cancellable: it dies.
#[derive(Debug)]
pub enum EntityResurrect {}

impl EventKind for EntityResurrect {
    const KIND: u32 = abi::events::event::ENTITY_RESURRECT;
    type Event<'a> = EntityEvent<'a>;
}

///  A player is about to dye a sheep (`SheepDyeEvent`); cancellable.
#[derive(Debug)]
pub enum SheepDyeWool {}

impl EventKind for SheepDyeWool {
    const KIND: u32 = abi::events::event::SHEEP_DYE_WOOL;
    type Event<'a> = SheepDyeEvent<'a>;
}

///  An entity is about to drop an item on its own, e.g. a chicken's egg
///  (`EntityDropItemEvent`); cancellable.
#[derive(Debug)]
pub enum EntityDropItem {}

impl EventKind for EntityDropItem {
    const KIND: u32 = abi::events::event::ENTITY_DROP_ITEM;
    type Event<'a> = EntityDropItemEvent<'a>;
}

///  A command is about to change an attribute (`AttributeChangeEvent`);
///  cancellable.
#[derive(Debug)]
pub enum EntityAttributeChange {}

impl EventKind for EntityAttributeChange {
    const KIND: u32 = abi::events::event::ENTITY_ATTRIBUTE_CHANGE;
    type Event<'a> = AttributeChangeEvent<'a>;
}

///  Since 2.7. An entity is inside a portal block (`PortalEvent`: `to` is the
///  portal block); cancellable: the portal ignores it.
#[derive(Debug)]
pub enum EntityPortalEnter {}

impl EventKind for EntityPortalEnter {
    const KIND: u32 = abi::events::event::ENTITY_PORTAL_ENTER;
    type Event<'a> = PortalEvent<'a>;
}

///  Since 2.7. An entity waited long enough in a nether portal and is about to look for
///  its destination (`PortalEvent`: only `to.world` is set; changeable);
///  cancellable: it stays.
#[derive(Debug)]
pub enum EntityPortalReady {}

impl EventKind for EntityPortalReady {
    const KIND: u32 = abi::events::event::ENTITY_PORTAL_READY;
    type Event<'a> = PortalEvent<'a>;
}

///  Since 2.7. An entity besides players is about to come out of a portal at its
///  destination (`PortalEvent`: `to` changeable in the destination world;
///  not cancellable).
#[derive(Debug)]
pub enum EntityPortalExit {}

impl EventKind for EntityPortalExit {
    const KIND: u32 = abi::events::event::ENTITY_PORTAL_EXIT;
    type Event<'a> = PortalEvent<'a>;
}

///  Since 2.2. A living entity is about to regain health
///  (`RegainHealthEvent`); cancellable.
#[derive(Debug)]
pub enum EntityRegainHealth {}

impl EventKind for EntityRegainHealth {
    const KIND: u32 = abi::events::event::ENTITY_REGAIN_HEALTH;
    type Event<'a> = RegainHealthEvent<'a>;
}

///  Since 2.2. An entity is about to be set on fire
///  (`CombustEvent`); cancellable.
#[derive(Debug)]
pub enum EntityCombust {}

impl EventKind for EntityCombust {
    const KIND: u32 = abi::events::event::ENTITY_COMBUST;
    type Event<'a> = CombustEvent<'a>;
}

///  Since 2.2. An entity is about to shoot a bow or crossbow
///  (`ShootBowEvent`); cancellable.
#[derive(Debug)]
pub enum EntityShootBow {}

impl EventKind for EntityShootBow {
    const KIND: u32 = abi::events::event::ENTITY_SHOOT_BOW;
    type Event<'a> = ShootBowEvent<'a>;
}

///  Since 2.2. An entity is about to change a block (players only where Bukkit fires it
///  for them: melting powder snow, trampling farmland)
///  (`ChangeBlockEvent`); cancellable.
#[derive(Debug)]
pub enum EntityChangeBlock {}

impl EventKind for EntityChangeBlock {
    const KIND: u32 = abi::events::event::ENTITY_CHANGE_BLOCK;
    type Event<'a> = ChangeBlockEvent<'a>;
}

///  Since 2.4. A player is about to get exhaustion (`ExhaustionEvent`);
///  cancellable.
#[derive(Debug)]
pub enum EntityExhaustion {}

impl EventKind for EntityExhaustion {
    const KIND: u32 = abi::events::event::ENTITY_EXHAUSTION;
    type Event<'a> = ExhaustionEvent<'a>;
}

///  Since 2.4. An item of an entity is about to lose durability
///  (`ItemDamageEvent`); cancellable.
#[derive(Debug)]
pub enum ItemDamage {}

impl EventKind for ItemDamage {
    const KIND: u32 = abi::events::event::ITEM_DAMAGE;
    type Event<'a> = ItemDamageEvent<'a>;
}

///  Since 2.4. An item of an entity broke (`EntityItemEvent`).
#[derive(Debug)]
pub enum ItemBreak {}

impl EventKind for ItemBreak {
    const KIND: u32 = abi::events::event::ITEM_BREAK;
    type Event<'a> = EntityItemEvent<'a>;
}

///  Since 2.4. An experience orb is about to mend an item of a player
///  (`ItemMendEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerItemMend {}

impl EventKind for PlayerItemMend {
    const KIND: u32 = abi::events::event::PLAYER_ITEM_MEND;
    type Event<'a> = ItemMendEvent<'a>;
}

///  Since 2.4. A player's experience level changed (`LevelChangeEvent`).
#[derive(Debug)]
pub enum PlayerLevelChange {}

impl EventKind for PlayerLevelChange {
    const KIND: u32 = abi::events::event::PLAYER_LEVEL_CHANGE;
    type Event<'a> = LevelChangeEvent<'a>;
}

///  Since 2.4. An entity is about to start or stop gliding, swimming or sitting
///  (`EntityToggleEvent`); cancellable.
#[derive(Debug)]
pub enum EntityToggle {}

impl EventKind for EntityToggle {
    const KIND: u32 = abi::events::event::ENTITY_TOGGLE;
    type Event<'a> = EntityToggleEvent<'a>;
}

///  Since 2.4. An item entity is about to despawn of age (`EntityEvent`);
///  cancellable: its age starts again.
#[derive(Debug)]
pub enum ItemDespawn {}

impl EventKind for ItemDespawn {
    const KIND: u32 = abi::events::event::ITEM_DESPAWN;
    type Event<'a> = EntityEvent<'a>;
}

///  Since 2.4. An item or experience orb is about to merge into another
///  (`MergeEvent`); cancellable.
#[derive(Debug)]
pub enum EntityMerge {}

impl EventKind for EntityMerge {
    const KIND: u32 = abi::events::event::ENTITY_MERGE;
    type Event<'a> = MergeEvent<'a>;
}

///  Since 2.4. A mob is about to be made by natural spawning or a spawner
///  (`PreSpawnEvent`); cancellable.
#[derive(Debug)]
pub enum PreCreatureSpawn {}

impl EventKind for PreCreatureSpawn {
    const KIND: u32 = abi::events::event::PRE_CREATURE_SPAWN;
    type Event<'a> = PreSpawnEvent<'a>;
}

///  Since 2.4. A status effect of a living entity is about to be added, changed or
///  removed (`PotionEffectEvent`); cancellable.
#[derive(Debug)]
pub enum EntityPotionEffect {}

impl EventKind for EntityPotionEffect {
    const KIND: u32 = abi::events::event::ENTITY_POTION_EFFECT;
    type Event<'a> = PotionEffectEvent<'a>;
}

///  Since 2.4. An entity's smaller action (`ActionEvent`):
///  teleports, explosions, leads, shearing, knockback, air and more; cancellable where
///  its `gameplay_action` says so.
#[derive(Debug)]
pub enum GameplayAction {}

impl EventKind for GameplayAction {
    const KIND: u32 = abi::events::event::GAMEPLAY_ACTION;
    type Event<'a> = ActionEvent<'a>;
}

///  Since 2.4. The air of an entity is about to change
///  (`ActionEvent` with
///  `gameplay_action::AIR_CHANGE`);
///  cancellable. Its own kind: it comes every tick while an entity is under water.
#[derive(Debug)]
pub enum EntityAirChange {}

impl EventKind for EntityAirChange {
    const KIND: u32 = abi::events::event::ENTITY_AIR_CHANGE;
    type Event<'a> = ActionEvent<'a>;
}

///  Since 2.4. An entity was added to or removed from a world
///  (`ActionEvent` with
///  `gameplay_action::ADD_TO_WORLD`
///  or `gameplay_action::REMOVE_FROM_WORLD`).
///  Its own kind: it comes for every entity of a chunk that loads or unloads.
#[derive(Debug)]
pub enum EntityWorldChange {}

impl EventKind for EntityWorldChange {
    const KIND: u32 = abi::events::event::ENTITY_WORLD_CHANGE;
    type Event<'a> = ActionEvent<'a>;
}

///  A projectile is launched (`ProjectileLaunchEvent`); cancellable: it is removed.
#[derive(Debug)]
pub enum ProjectileLaunch {}

impl EventKind for ProjectileLaunch {
    const KIND: u32 = abi::events::event::PROJECTILE_LAUNCH;
    type Event<'a> = ProjectileLaunchEvent<'a>;
}

///  A projectile hits something (`ProjectileHitEvent`); cancellable.
#[derive(Debug)]
pub enum ProjectileHit {}

impl EventKind for ProjectileHit {
    const KIND: u32 = abi::events::event::PROJECTILE_HIT;
    type Event<'a> = ProjectileHitEvent<'a>;
}

///  Since 2.2. A splash potion is about to apply its effects
///  (`PotionSplashEvent`); cancellable.
#[derive(Debug)]
pub enum PotionSplash {}

impl EventKind for PotionSplash {
    const KIND: u32 = abi::events::event::POTION_SPLASH;
    type Event<'a> = PotionSplashEvent<'a>;
}

///  An entity is about to mount a vehicle (`VehicleEvent`); cancellable.
#[derive(Debug)]
pub enum VehicleEnter {}

impl EventKind for VehicleEnter {
    const KIND: u32 = abi::events::event::VEHICLE_ENTER;
    type Event<'a> = VehicleEvent<'a>;
}

///  An entity is about to leave its vehicle (`VehicleEvent`); cancellable where
///  Vanilla lets it stay.
#[derive(Debug)]
pub enum VehicleExit {}

impl EventKind for VehicleExit {
    const KIND: u32 = abi::events::event::VEHICLE_EXIT;
    type Event<'a> = VehicleEvent<'a>;
}

///  Since 2.5. A boat or minecart is about to be placed from its item
///  (`VehicleEvent`: `passenger` is the player who
///  places it); cancellable: nothing is placed and the item stays.
#[derive(Debug)]
pub enum VehicleCreate {}

impl EventKind for VehicleCreate {
    const KIND: u32 = abi::events::event::VEHICLE_CREATE;
    type Event<'a> = VehicleEvent<'a>;
}

///  Since 2.5. A boat or minecart is about to take damage
///  (`VehicleDamageEvent`); cancellable.
#[derive(Debug)]
pub enum VehicleDamage {}

impl EventKind for VehicleDamage {
    const KIND: u32 = abi::events::event::VEHICLE_DAMAGE;
    type Event<'a> = VehicleDamageEvent<'a>;
}

///  Since 2.5. A boat or minecart is about to break from damage
///  (`VehicleDamageEvent`); cancellable: it
///  stays with its damage.
#[derive(Debug)]
pub enum VehicleDestroy {}

impl EventKind for VehicleDestroy {
    const KIND: u32 = abi::events::event::VEHICLE_DESTROY;
    type Event<'a> = VehicleDamageEvent<'a>;
}

///  Since 2.5. A boat or minecart moved this tick
///  (`VehicleMoveEvent`). Read-only context.
#[derive(Debug)]
pub enum VehicleMove {}

impl EventKind for VehicleMove {
    const KIND: u32 = abi::events::event::VEHICLE_MOVE;
    type Event<'a> = VehicleMoveEvent<'a>;
}

///  Since 2.5. A boat or minecart ticks (`VehicleEvent`,
///  no passenger). Read-only context.
#[derive(Debug)]
pub enum VehicleUpdate {}

impl EventKind for VehicleUpdate {
    const KIND: u32 = abi::events::event::VEHICLE_UPDATE;
    type Event<'a> = VehicleEvent<'a>;
}

///  Since 2.5. A boat or minecart ran into a block
///  (`VehicleBlockEvent`). Read-only context.
#[derive(Debug)]
pub enum VehicleBlockCollision {}

impl EventKind for VehicleBlockCollision {
    const KIND: u32 = abi::events::event::VEHICLE_BLOCK_COLLISION;
    type Event<'a> = VehicleBlockEvent<'a>;
}

///  Since 2.5. A boat or minecart is about to push or pick up an entity
///  (`VehicleCollisionEvent`); cancellable:
///  neither happens.
#[derive(Debug)]
pub enum VehicleEntityCollision {}

impl EventKind for VehicleEntityCollision {
    const KIND: u32 = abi::events::event::VEHICLE_ENTITY_COLLISION;
    type Event<'a> = VehicleCollisionEvent<'a>;
}

///  A player is about to break a block (`PlayerBlockEvent`); cancellable.
#[derive(Debug)]
pub enum BlockBreak {}

impl EventKind for BlockBreak {
    const KIND: u32 = abi::events::event::BLOCK_BREAK;
    type Event<'a> = PlayerBlockEvent<'a>;
}

///  A player is about to place a block (`PlayerBlockEvent`); cancellable.
#[derive(Debug)]
pub enum BlockPlace {}

impl EventKind for BlockPlace {
    const KIND: u32 = abi::events::event::BLOCK_PLACE;
    type Event<'a> = PlayerBlockEvent<'a>;
}

///  A broken block is about to drop (`BlockDropEvent`); cancellable.
#[derive(Debug)]
pub enum BlockDrop {}

impl EventKind for BlockDrop {
    const KIND: u32 = abi::events::event::BLOCK_DROP;
    type Event<'a> = BlockDropEvent<'a>;
}

///  A crop, stem, cactus, cane, sapling stage or similar grows
///  (`BlockChangeEvent`); cancellable.
#[derive(Debug)]
pub enum BlockGrow {}

impl EventKind for BlockGrow {
    const KIND: u32 = abi::events::event::BLOCK_GROW;
    type Event<'a> = BlockChangeEvent<'a>;
}

///  A block forms: snow, ice, concrete, obsidian, cobblestone
///  (`BlockChangeEvent`); cancellable.
#[derive(Debug)]
pub enum BlockForm {}

impl EventKind for BlockForm {
    const KIND: u32 = abi::events::event::BLOCK_FORM;
    type Event<'a> = BlockChangeEvent<'a>;
}

///  A block spreads: grass, mycelium, vines, fire, sculk (`BlockChangeEvent`);
///  cancellable.
#[derive(Debug)]
pub enum BlockSpread {}

impl EventKind for BlockSpread {
    const KIND: u32 = abi::events::event::BLOCK_SPREAD;
    type Event<'a> = BlockChangeEvent<'a>;
}

///  A block fades: ice and snow melt, coral dies, fire goes out, farmland dries
///  (`BlockChangeEvent`); cancellable.
#[derive(Debug)]
pub enum BlockFade {}

impl EventKind for BlockFade {
    const KIND: u32 = abi::events::event::BLOCK_FADE;
    type Event<'a> = BlockChangeEvent<'a>;
}

///  Leaves decay (`BlockChangeEvent`); cancellable.
#[derive(Debug)]
pub enum LeavesDecay {}

impl EventKind for LeavesDecay {
    const KIND: u32 = abi::events::event::LEAVES_DECAY;
    type Event<'a> = BlockChangeEvent<'a>;
}

///  A fluid flows into a block (`FluidFlowEvent`); cancellable.
#[derive(Debug)]
pub enum BlockFluidFlow {}

impl EventKind for BlockFluidFlow {
    const KIND: u32 = abi::events::event::BLOCK_FLUID_FLOW;
    type Event<'a> = FluidFlowEvent<'a>;
}

///  Fire destroys a block (`BlockChangeEvent`); cancellable.
#[derive(Debug)]
pub enum BlockBurn {}

impl EventKind for BlockBurn {
    const KIND: u32 = abi::events::event::BLOCK_BURN;
    type Event<'a> = BlockChangeEvent<'a>;
}

///  A block catches fire (`IgniteEvent`); cancellable.
#[derive(Debug)]
pub enum BlockIgnite {}

impl EventKind for BlockIgnite {
    const KIND: u32 = abi::events::event::BLOCK_IGNITE;
    type Event<'a> = IgniteEvent<'a>;
}

///  A player uses bone meal (`PlayerBlockEvent`); cancellable.
#[derive(Debug)]
pub enum BlockFertilize {}

impl EventKind for BlockFertilize {
    const KIND: u32 = abi::events::event::BLOCK_FERTILIZE;
    type Event<'a> = PlayerBlockEvent<'a>;
}

///  A sapling or mushroom grows into a tree or huge mushroom
///  (`StructureGrowEvent`); cancellable.
#[derive(Debug)]
pub enum StructureGrow {}

impl EventKind for StructureGrow {
    const KIND: u32 = abi::events::event::STRUCTURE_GROW;
    type Event<'a> = StructureGrowEvent<'a>;
}

///  A piston extends or retracts (`PistonEvent`); cancellable.
#[derive(Debug)]
pub enum BlockPiston {}

impl EventKind for BlockPiston {
    const KIND: u32 = abi::events::event::BLOCK_PISTON;
    type Event<'a> = PistonEvent<'a>;
}

///  A player changes a sign's text (`SignChangeEvent`); cancellable.
#[derive(Debug)]
pub enum SignChange {}

impl EventKind for SignChange {
    const KIND: u32 = abi::events::event::SIGN_CHANGE;
    type Event<'a> = SignChangeEvent<'a>;
}

///  A dispenser or dropper is about to dispense (`DispenseEvent`); cancellable.
#[derive(Debug)]
pub enum BlockDispense {}

impl EventKind for BlockDispense {
    const KIND: u32 = abi::events::event::BLOCK_DISPENSE;
    type Event<'a> = DispenseEvent<'a>;
}

///  Since 2.2. A sculk sensor or shrieker is about to receive a game event
///  (`BlockGameEvent`); cancellable.
#[derive(Debug)]
pub enum BlockReceiveGameEvent {}

impl EventKind for BlockReceiveGameEvent {
    const KIND: u32 = abi::events::event::BLOCK_RECEIVE_GAME_EVENT;
    type Event<'a> = BlockGameEvent<'a>;
}

///  Since 2.7. A note block is about to play (`NotePlayEvent`); cancellable.
#[derive(Debug)]
pub enum NotePlay {}

impl EventKind for NotePlay {
    const KIND: u32 = abi::events::event::NOTE_PLAY;
    type Event<'a> = NotePlayEvent<'a>;
}

///  Since 2.7. A bell is about to ring (`BellRingEvent`); cancellable.
#[derive(Debug)]
pub enum BellRing {}

impl EventKind for BellRing {
    const KIND: u32 = abi::events::event::BELL_RING;
    type Event<'a> = BellRingEvent<'a>;
}

///  Since 2.7. A rung bell is about to reveal raiders (`BellResonateEvent`);
///  cancellable: none glows.
#[derive(Debug)]
pub enum BellResonate {}

impl EventKind for BellResonate {
    const KIND: u32 = abi::events::event::BELL_RESONATE;
    type Event<'a> = BellResonateEvent<'a>;
}

///  Since 2.7. TNT is about to be primed (`TntPrimeEvent`); cancellable: it
///  stays.
#[derive(Debug)]
pub enum TntPrime {}

impl EventKind for TntPrime {
    const KIND: u32 = abi::events::event::TNT_PRIME;
    type Event<'a> = TntPrimeEvent<'a>;
}

///  Since 2.7. A sponge is about to absorb water (`SpongeAbsorbEvent`);
///  cancellable: it stays dry.
#[derive(Debug)]
pub enum SpongeAbsorb {}

impl EventKind for SpongeAbsorb {
    const KIND: u32 = abi::events::event::SPONGE_ABSORB;
    type Event<'a> = SpongeAbsorbEvent<'a>;
}

///  Since 2.7. Farmland's moisture changes (`BlockChangeEvent`); cancellable.
#[derive(Debug)]
pub enum MoistureChange {}

impl EventKind for MoistureChange {
    const KIND: u32 = abi::events::event::MOISTURE_CHANGE;
    type Event<'a> = BlockChangeEvent<'a>;
}

///  Since 2.7. A cauldron's level or content changes (`CauldronEvent`);
///  cancellable.
#[derive(Debug)]
pub enum CauldronLevelChange {}

impl EventKind for CauldronLevelChange {
    const KIND: u32 = abi::events::event::CAULDRON_LEVEL_CHANGE;
    type Event<'a> = CauldronEvent<'a>;
}

///  Since 2.7. A flowing fluid's level changes (`BlockChangeEvent`);
///  cancellable.
#[derive(Debug)]
pub enum FluidLevelChange {}

impl EventKind for FluidLevelChange {
    const KIND: u32 = abi::events::event::FLUID_LEVEL_CHANGE;
    type Event<'a> = BlockChangeEvent<'a>;
}

///  Since 2.7. A block is about to react to a change next to it
///  (`PhysicsEvent`); cancellable: it keeps its state. Very frequent.
#[derive(Debug)]
pub enum BlockPhysics {}

impl EventKind for BlockPhysics {
    const KIND: u32 = abi::events::event::BLOCK_PHYSICS;
    type Event<'a> = PhysicsEvent<'a>;
}

///  Since 2.7. A player starts to break a block (`BlockDamageEvent`);
///  cancellable.
#[derive(Debug)]
pub enum BlockDamage {}

impl EventKind for BlockDamage {
    const KIND: u32 = abi::events::event::BLOCK_DAMAGE;
    type Event<'a> = BlockDamageEvent<'a>;
}

///  Since 2.7. A player stops breaking a block before it broke
///  (`BlockDamageEvent`).
#[derive(Debug)]
pub enum BlockDamageAbort {}

impl EventKind for BlockDamageAbort {
    const KIND: u32 = abi::events::event::BLOCK_DAMAGE_ABORT;
    type Event<'a> = BlockDamageEvent<'a>;
}

///  Since 2.7. Whether a block may be placed where a player places it
///  (`CanBuildEvent`).
#[derive(Debug)]
pub enum BlockCanBuild {}

impl EventKind for BlockCanBuild {
    const KIND: u32 = abi::events::event::BLOCK_CAN_BUILD;
    type Event<'a> = CanBuildEvent<'a>;
}

///  Since 2.7. A dispenser is about to put armor on an entity
///  (`DispenseEntityEvent`); cancellable.
#[derive(Debug)]
pub enum BlockDispenseArmor {}

impl EventKind for BlockDispenseArmor {
    const KIND: u32 = abi::events::event::BLOCK_DISPENSE_ARMOR;
    type Event<'a> = DispenseEntityEvent<'a>;
}

///  Since 2.7. A dispenser is about to shear an entity
///  (`DispenseEntityEvent`); cancellable.
#[derive(Debug)]
pub enum BlockShearEntity {}

impl EventKind for BlockShearEntity {
    const KIND: u32 = abi::events::event::BLOCK_SHEAR_ENTITY;
    type Event<'a> = DispenseEntityEvent<'a>;
}

///  Since 2.7. A trial spawner or vault is about to eject loot
///  (`LootEvent`); cancellable.
#[derive(Debug)]
pub enum BlockDispenseLoot {}

impl EventKind for BlockDispenseLoot {
    const KIND: u32 = abi::events::event::BLOCK_DISPENSE_LOOT;
    type Event<'a> = LootEvent<'a>;
}

///  Since 2.7. A redstone component's power changes (`RedstoneEvent`): wire,
///  torches, lamps, buttons, levers, pressure plates, tripwire hooks, detector rails.
#[derive(Debug)]
pub enum BlockRedstone {}

impl EventKind for BlockRedstone {
    const KIND: u32 = abi::events::event::BLOCK_REDSTONE;
    type Event<'a> = RedstoneEvent<'a>;
}

///  Since 2.7. An entity forms a block: snow golems' snow, frost walker's ice
///  (`EntityBlockFormEvent`); cancellable.
#[derive(Debug)]
pub enum EntityBlockForm {}

impl EventKind for EntityBlockForm {
    const KIND: u32 = abi::events::event::ENTITY_BLOCK_FORM;
    type Event<'a> = EntityBlockFormEvent<'a>;
}

///  Since 2.7. A sculk catalyst is about to bloom (`SculkBloomEvent`);
///  cancellable.
#[derive(Debug)]
pub enum SculkBloom {}

impl EventKind for SculkBloom {
    const KIND: u32 = abi::events::event::SCULK_BLOOM;
    type Event<'a> = SculkBloomEvent<'a>;
}

///  Since 2.7. A vault is about to show an item (`BlockItemEvent`);
///  cancellable.
#[derive(Debug)]
pub enum VaultDisplayItem {}

impl EventKind for VaultDisplayItem {
    const KIND: u32 = abi::events::event::VAULT_DISPLAY_ITEM;
    type Event<'a> = BlockItemEvent<'a>;
}

///  Since 2.7. A vault's state is about to change (`PlayerBlockChangeEvent`);
///  cancellable.
#[derive(Debug)]
pub enum VaultChangeState {}

impl EventKind for VaultChangeState {
    const KIND: u32 = abi::events::event::VAULT_CHANGE_STATE;
    type Event<'a> = PlayerBlockChangeEvent<'a>;
}

///  Since 2.7. A beacon became active (`PlayerBlockEvent`, no player).
#[derive(Debug)]
pub enum BeaconActivate {}

impl EventKind for BeaconActivate {
    const KIND: u32 = abi::events::event::BEACON_ACTIVATE;
    type Event<'a> = PlayerBlockEvent<'a>;
}

///  Since 2.7. A beacon became inactive (`PlayerBlockEvent`, no player).
#[derive(Debug)]
pub enum BeaconDeactivate {}

impl EventKind for BeaconDeactivate {
    const KIND: u32 = abi::events::event::BEACON_DEACTIVATE;
    type Event<'a> = PlayerBlockEvent<'a>;
}

///  Since 2.7. A beacon is about to give a player its effect
///  (`BeaconApplyEvent`); cancellable.
#[derive(Debug)]
pub enum BeaconApplyEffect {}

impl EventKind for BeaconApplyEffect {
    const KIND: u32 = abi::events::event::BEACON_APPLY_EFFECT;
    type Event<'a> = BeaconApplyEvent<'a>;
}

///  Since 2.7. A block is broken by another block: a fluid or a piston
///  (`BlockBreakBlockEvent`).
#[derive(Debug)]
pub enum BlockBreakBlock {}

impl EventKind for BlockBreakBlock {
    const KIND: u32 = abi::events::event::BLOCK_BREAK_BLOCK;
    type Event<'a> = BlockBreakBlockEvent<'a>;
}

///  Since 2.7. The breaking progress of a block changes
///  (`BreakProgressEvent`).
#[derive(Debug)]
pub enum BlockBreakProgress {}

impl EventKind for BlockBreakProgress {
    const KIND: u32 = abi::events::event::BLOCK_BREAK_PROGRESS;
    type Event<'a> = BreakProgressEvent<'a>;
}

///  Since 2.7. A dispenser or dropper found nothing to dispense
///  (`PlayerBlockEvent`, no player).
#[derive(Debug)]
pub enum BlockFailedDispense {}

impl EventKind for BlockFailedDispense {
    const KIND: u32 = abi::events::event::BLOCK_FAILED_DISPENSE;
    type Event<'a> = PlayerBlockEvent<'a>;
}

///  Since 2.7. A dispenser or dropper chose the slot it dispenses from
///  (`PreDispenseEvent`); cancellable.
#[derive(Debug)]
pub enum BlockPreDispense {}

impl EventKind for BlockPreDispense {
    const KIND: u32 = abi::events::event::BLOCK_PRE_DISPENSE;
    type Event<'a> = PreDispenseEvent<'a>;
}

///  Since 2.7. A dragon egg is about to appear after a dragon fight
///  (`BlockChangeEvent`); cancellable.
#[derive(Debug)]
pub enum DragonEggForm {}

impl EventKind for DragonEggForm {
    const KIND: u32 = abi::events::event::DRAGON_EGG_FORM;
    type Event<'a> = BlockChangeEvent<'a>;
}

///  Since 2.7. A player is about to shear a block: a pumpkin, a beehive
///  (`ShearBlockEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerShearBlock {}

impl EventKind for PlayerShearBlock {
    const KIND: u32 = abi::events::event::PLAYER_SHEAR_BLOCK;
    type Event<'a> = ShearBlockEvent<'a>;
}

///  Since 2.7. A projectile hit a target block (`TargetHitEvent`);
///  cancellable: no signal.
#[derive(Debug)]
pub enum TargetHit {}

impl EventKind for TargetHit {
    const KIND: u32 = abi::events::event::TARGET_HIT;
    type Event<'a> = TargetHitEvent<'a>;
}

///  Since 2.7. A block is about to be destroyed by the world: it lost its support or
///  was removed with drops (`BlockDestroyEvent`); cancellable.
#[derive(Debug)]
pub enum BlockDestroy {}

impl EventKind for BlockDestroy {
    const KIND: u32 = abi::events::event::BLOCK_DESTROY;
    type Event<'a> = BlockDestroyEvent<'a>;
}

///  Since 2.7. An item is about to be composted by a hopper or a villager
///  (`CompostEvent`); cancellable.
#[derive(Debug)]
pub enum CompostItem {}

impl EventKind for CompostItem {
    const KIND: u32 = abi::events::event::COMPOST_ITEM;
    type Event<'a> = CompostEvent<'a>;
}

///  A player's menu opens (`MenuEvent`); cancellable: it stays closed.
#[derive(Debug)]
pub enum InventoryOpen {}

impl EventKind for InventoryOpen {
    const KIND: u32 = abi::events::event::INVENTORY_OPEN;
    type Event<'a> = MenuEvent<'a>;
}

///  A player clicks in its open menu (`ClickEvent`); cancellable: nothing changes
///  and the client is corrected.
#[derive(Debug)]
pub enum InventoryClick {}

impl EventKind for InventoryClick {
    const KIND: u32 = abi::events::event::INVENTORY_CLICK;
    type Event<'a> = ClickEvent<'a>;
}

///  A player drags its cursor stack over slots (`DragEvent`); cancellable.
#[derive(Debug)]
pub enum InventoryDrag {}

impl EventKind for InventoryDrag {
    const KIND: u32 = abi::events::event::INVENTORY_DRAG;
    type Event<'a> = DragEvent<'a>;
}

///  A player's menu closed (`MenuEvent`).
#[derive(Debug)]
pub enum InventoryClose {}

impl EventKind for InventoryClose {
    const KIND: u32 = abi::events::event::INVENTORY_CLOSE;
    type Event<'a> = MenuEvent<'a>;
}

///  A crafting grid's result is computed (`CraftPrepareEvent`).
#[derive(Debug)]
pub enum CraftPrepare {}

impl EventKind for CraftPrepare {
    const KIND: u32 = abi::events::event::CRAFT_PREPARE;
    type Event<'a> = CraftPrepareEvent<'a>;
}

///  A player takes a crafting result (`CraftEvent`); cancellable.
#[derive(Debug)]
pub enum CraftItem {}

impl EventKind for CraftItem {
    const KIND: u32 = abi::events::event::CRAFT_ITEM;
    type Event<'a> = CraftEvent<'a>;
}

///  An anvil's result is computed (`AnvilPrepareEvent`).
#[derive(Debug)]
pub enum AnvilPrepare {}

impl EventKind for AnvilPrepare {
    const KIND: u32 = abi::events::event::ANVIL_PREPARE;
    type Event<'a> = AnvilPrepareEvent<'a>;
}

///  A furnace, smoker or blast furnace finishes an item (`SmeltEvent`);
///  cancellable.
#[derive(Debug)]
pub enum FurnaceSmelt {}

impl EventKind for FurnaceSmelt {
    const KIND: u32 = abi::events::event::FURNACE_SMELT;
    type Event<'a> = SmeltEvent<'a>;
}

///  A furnace starts burning fuel (`FuelBurnEvent`); cancellable.
#[derive(Debug)]
pub enum FurnaceBurn {}

impl EventKind for FurnaceBurn {
    const KIND: u32 = abi::events::event::FURNACE_BURN;
    type Event<'a> = FuelBurnEvent<'a>;
}

///  A player takes results out of a furnace (`FurnaceExtractEvent`).
#[derive(Debug)]
pub enum FurnaceExtract {}

impl EventKind for FurnaceExtract {
    const KIND: u32 = abi::events::event::FURNACE_EXTRACT;
    type Event<'a> = FurnaceExtractEvent<'a>;
}

///  A hopper or hopper minecart moves an item (`ItemMoveEvent`); cancellable.
#[derive(Debug)]
pub enum InventoryMoveItem {}

impl EventKind for InventoryMoveItem {
    const KIND: u32 = abi::events::event::INVENTORY_MOVE_ITEM;
    type Event<'a> = ItemMoveEvent<'a>;
}

///  A player enchants an item at an enchanting table (`EnchantEvent`); cancellable.
#[derive(Debug)]
pub enum EnchantItem {}

impl EventKind for EnchantItem {
    const KIND: u32 = abi::events::event::ENCHANT_ITEM;
    type Event<'a> = EnchantEvent<'a>;
}

///  A brewing stand finishes brewing (`BrewEvent`); cancellable.
#[derive(Debug)]
pub enum Brew {}

impl EventKind for Brew {
    const KIND: u32 = abi::events::event::BREW;
    type Event<'a> = BrewEvent<'a>;
}

///  Since 2.5. A smithing table, grindstone, stonecutter, loom or cartography table
///  computed its result (`ResultPrepareEvent`).
#[derive(Debug)]
pub enum PrepareResult {}

impl EventKind for PrepareResult {
    const KIND: u32 = abi::events::event::PREPARE_RESULT;
    type Event<'a> = ResultPrepareEvent<'a>;
}

///  Since 2.5. An enchanting table computed its offers for an item
///  (`EnchantPrepareEvent`); cancellable: no
///  offers.
#[derive(Debug)]
pub enum EnchantPrepare {}

impl EventKind for EnchantPrepare {
    const KIND: u32 = abi::events::event::ENCHANT_PREPARE;
    type Event<'a> = EnchantPrepareEvent<'a>;
}

///  Since 2.5. A furnace, smoker or blast furnace starts cooking an item
///  (`CookStartEvent`).
#[derive(Debug)]
pub enum FurnaceStartSmelt {}

impl EventKind for FurnaceStartSmelt {
    const KIND: u32 = abi::events::event::FURNACE_START_SMELT;
    type Event<'a> = CookStartEvent<'a>;
}

///  Since 2.5. A campfire starts cooking an item
///  (`CookStartEvent`).
#[derive(Debug)]
pub enum CampfireStart {}

impl EventKind for CampfireStart {
    const KIND: u32 = abi::events::event::CAMPFIRE_START;
    type Event<'a> = CookStartEvent<'a>;
}

///  Since 2.5. A brewing stand starts brewing
///  (`CookStartEvent`).
#[derive(Debug)]
pub enum BrewingStart {}

impl EventKind for BrewingStart {
    const KIND: u32 = abi::events::event::BREWING_START;
    type Event<'a> = CookStartEvent<'a>;
}

///  Since 2.5. A campfire finishes cooking an item
///  (`SmeltEvent`); cancellable: the item stays.
#[derive(Debug)]
pub enum CampfireCook {}

impl EventKind for CampfireCook {
    const KIND: u32 = abi::events::event::CAMPFIRE_COOK;
    type Event<'a> = SmeltEvent<'a>;
}

///  Since 2.5. A brewing stand is about to take fuel
///  (`BrewFuelEvent`); cancellable.
#[derive(Debug)]
pub enum BrewingFuel {}

impl EventKind for BrewingFuel {
    const KIND: u32 = abi::events::event::BREWING_FUEL;
    type Event<'a> = BrewFuelEvent<'a>;
}

///  Since 2.5. A hopper or hopper minecart is about to pick up an item entity
///  (`ContainerPickupEvent`); cancellable.
#[derive(Debug)]
pub enum InventoryPickupItem {}

impl EventKind for InventoryPickupItem {
    const KIND: u32 = abi::events::event::INVENTORY_PICKUP_ITEM;
    type Event<'a> = ContainerPickupEvent<'a>;
}

///  Since 2.5. A hopper looks for the container it pulls from or pushes into
///  (`HopperSearchEvent`).
#[derive(Debug)]
pub enum HopperSearch {}

impl EventKind for HopperSearch {
    const KIND: u32 = abi::events::event::HOPPER_SEARCH;
    type Event<'a> = HopperSearchEvent<'a>;
}

///  Since 2.5. A crafter is about to craft
///  (`CrafterCraftEvent`); cancellable.
#[derive(Debug)]
pub enum CrafterCraft {}

impl EventKind for CrafterCraft {
    const KIND: u32 = abi::events::event::CRAFTER_CRAFT;
    type Event<'a> = CrafterCraftEvent<'a>;
}

///  Since 2.5. A creative player sets a slot of its inventory
///  (`CreativeSlotEvent`); cancellable.
#[derive(Debug)]
pub enum InventoryCreative {}

impl EventKind for InventoryCreative {
    const KIND: u32 = abi::events::event::INVENTORY_CREATIVE;
    type Event<'a> = CreativeSlotEvent<'a>;
}

///  Since 2.5. A player selects a trade in a merchant menu
///  (`TradeSelectEvent`); cancellable.
#[derive(Debug)]
pub enum TradeSelect {}

impl EventKind for TradeSelect {
    const KIND: u32 = abi::events::event::TRADE_SELECT;
    type Event<'a> = TradeSelectEvent<'a>;
}

///  Since 2.5. A player is about to trade with a villager or wandering trader
///  (`PlayerTradeEvent`); cancellable.
#[derive(Debug)]
pub enum PlayerTrade {}

impl EventKind for PlayerTrade {
    const KIND: u32 = abi::events::event::PLAYER_TRADE;
    type Event<'a> = PlayerTradeEvent<'a>;
}

///  Since 2.5. A merchant is about to get a new trade
///  (`TradeEvent`); cancellable.
#[derive(Debug)]
pub enum VillagerAcquireTrade {}

impl EventKind for VillagerAcquireTrade {
    const KIND: u32 = abi::events::event::VILLAGER_ACQUIRE_TRADE;
    type Event<'a> = TradeEvent<'a>;
}

///  Since 2.5. A villager is about to restock a trade
///  (`TradeEvent`); cancellable.
#[derive(Debug)]
pub enum VillagerReplenishTrade {}

impl EventKind for VillagerReplenishTrade {
    const KIND: u32 = abi::events::event::VILLAGER_REPLENISH_TRADE;
    type Event<'a> = TradeEvent<'a>;
}

///  Since 2.5. A slot of a player's inventory changed
///  (`SlotChangeEvent`).
#[derive(Debug)]
pub enum InventorySlotChange {}

impl EventKind for InventorySlotChange {
    const KIND: u32 = abi::events::event::INVENTORY_SLOT_CHANGE;
    type Event<'a> = SlotChangeEvent<'a>;
}

///  Since 2.5. A player's armour changed (`SlotChangeEvent`).
#[derive(Debug)]
pub enum ArmorChange {}

impl EventKind for ArmorChange {
    const KIND: u32 = abi::events::event::ARMOR_CHANGE;
    type Event<'a> = SlotChangeEvent<'a>;
}

///  Since 2.5. A player is about to unlock a recipe
///  (`RecipeDiscoverEvent`); cancellable.
#[derive(Debug)]
pub enum RecipeDiscover {}

impl EventKind for RecipeDiscover {
    const KIND: u32 = abi::events::event::RECIPE_DISCOVER;
    type Event<'a> = RecipeDiscoverEvent<'a>;
}

///  Since 2.5. A player selects a stonecutter recipe or a loom pattern
///  (`MenuSelectEvent`); cancellable.
#[derive(Debug)]
pub enum MenuSelect {}

impl EventKind for MenuSelect {
    const KIND: u32 = abi::events::event::MENU_SELECT;
    type Event<'a> = MenuSelectEvent<'a>;
}

///  Since 2.5. A player confirms the effects of a beacon
///  (`BeaconEffectEvent`); cancellable.
#[derive(Debug)]
pub enum BeaconEffect {}

impl EventKind for BeaconEffect {
    const KIND: u32 = abi::events::event::BEACON_EFFECT;
    type Event<'a> = BeaconEffectEvent<'a>;
}

///  Since 2.5. A player selects an item in a bundle
///  (`BundleSelectEvent`).
#[derive(Debug)]
pub enum BundleSelect {}

impl EventKind for BundleSelect {
    const KIND: u32 = abi::events::event::BUNDLE_SELECT;
    type Event<'a> = BundleSelectEvent<'a>;
}

///  Since 2.5. Using an anvil is about to damage it
///  (`AnvilDamageEvent`); cancellable.
#[derive(Debug)]
pub enum AnvilDamage {}

impl EventKind for AnvilDamage {
    const KIND: u32 = abi::events::event::ANVIL_DAMAGE;
    type Event<'a> = AnvilDamageEvent<'a>;
}

///  Since 2.5. A player is about to take the book from a lectern
///  (`LecternEvent`); cancellable.
#[derive(Debug)]
pub enum LecternTake {}

impl EventKind for LecternTake {
    const KIND: u32 = abi::events::event::LECTERN_TAKE;
    type Event<'a> = LecternEvent<'a>;
}

///  Since 2.5. A player is about to put a book on a lectern
///  (`LecternEvent`); cancellable.
#[derive(Debug)]
pub enum LecternInsert {}

impl EventKind for LecternInsert {
    const KIND: u32 = abi::events::event::LECTERN_INSERT;
    type Event<'a> = LecternEvent<'a>;
}

///  Since 2.5. A player turns a lectern's page
///  (`LecternEvent`); cancellable.
#[derive(Debug)]
pub enum LecternPage {}

impl EventKind for LecternPage {
    const KIND: u32 = abi::events::event::LECTERN_PAGE;
    type Event<'a> = LecternEvent<'a>;
}

///  A chunk was loaded (`ChunkEvent`).
#[derive(Debug)]
pub enum ChunkLoad {}

impl EventKind for ChunkLoad {
    const KIND: u32 = abi::events::event::CHUNK_LOAD;
    type Event<'a> = ChunkEvent<'a>;
}

///  A chunk is about to be unloaded (`ChunkEvent`).
#[derive(Debug)]
pub enum ChunkUnload {}

impl EventKind for ChunkUnload {
    const KIND: u32 = abi::events::event::CHUNK_UNLOAD;
    type Event<'a> = ChunkEvent<'a>;
}

///  A world is about to be saved (`WorldEvent`).
#[derive(Debug)]
pub enum WorldSave {}

impl EventKind for WorldSave {
    const KIND: u32 = abi::events::event::WORLD_SAVE;
    type Event<'a> = WorldEvent<'a>;
}

///  A world's weather is about to change (`WeatherChangeEvent`); cancellable.
#[derive(Debug)]
pub enum WeatherChange {}

impl EventKind for WeatherChange {
    const KIND: u32 = abi::events::event::WEATHER_CHANGE;
    type Event<'a> = WeatherChangeEvent<'a>;
}

///  A world's time is about to skip ahead by sleeping (`TimeSkipEvent`);
///  cancellable.
#[derive(Debug)]
pub enum TimeSkip {}

impl EventKind for TimeSkip {
    const KIND: u32 = abi::events::event::TIME_SKIP;
    type Event<'a> = TimeSkipEvent<'a>;
}

///  A nether portal is about to be created (`PortalCreateEvent`); cancellable.
#[derive(Debug)]
pub enum PortalCreate {}

impl EventKind for PortalCreate {
    const KIND: u32 = abi::events::event::PORTAL_CREATE;
    type Event<'a> = PortalCreateEvent<'a>;
}

///  A world was loaded (`WorldLoadEvent`).
#[derive(Debug)]
pub enum WorldLoad {}

impl EventKind for WorldLoad {
    const KIND: u32 = abi::events::event::WORLD_LOAD;
    type Event<'a> = WorldLoadEvent<'a>;
}

///  An extra world is about to be unloaded (`WorldLoadEvent`); cancellable: it
///  stays loaded.
#[derive(Debug)]
pub enum WorldUnload {}

impl EventKind for WorldUnload {
    const KIND: u32 = abi::events::event::WORLD_UNLOAD;
    type Event<'a> = WorldLoadEvent<'a>;
}

///  A world's overload regulator changed its level (`OverloadEvent`).
#[derive(Debug)]
pub enum WorldOverload {}

impl EventKind for WorldOverload {
    const KIND: u32 = abi::events::event::WORLD_OVERLOAD;
    type Event<'a> = OverloadEvent<'a>;
}

///  Since 2.7. A game event (vibration) is about to be sent out
///  (`GameSignalEvent`); cancellable. Very frequent.
#[derive(Debug)]
pub enum GenericGameEvent {}

impl EventKind for GenericGameEvent {
    const KIND: u32 = abi::events::event::GENERIC_GAME_EVENT;
    type Event<'a> = GameSignalEvent<'a>;
}

///  Since 2.7. A loot table is about to fill a container
///  (`LootEvent`); cancellable: it stays empty.
#[derive(Debug)]
pub enum LootGenerate {}

impl EventKind for LootGenerate {
    const KIND: u32 = abi::events::event::LOOT_GENERATE;
    type Event<'a> = LootEvent<'a>;
}

///  Since 2.7. A world's spawn point changed (`SpawnChangeEvent`).
#[derive(Debug)]
pub enum SpawnChange {}

impl EventKind for SpawnChange {
    const KIND: u32 = abi::events::event::SPAWN_CHANGE;
    type Event<'a> = SpawnChangeEvent<'a>;
}

///  Since 2.7. The difficulty changed (`DifficultyEvent`).
#[derive(Debug)]
pub enum DifficultyChange {}

impl EventKind for DifficultyChange {
    const KIND: u32 = abi::events::event::DIFFICULTY_CHANGE;
    type Event<'a> = DifficultyEvent<'a>;
}

///  Since 2.7. A game rule is about to change (`GameRuleEvent`);
///  cancellable.
#[derive(Debug)]
pub enum GameRuleChange {}

impl EventKind for GameRuleChange {
    const KIND: u32 = abi::events::event::GAME_RULE_CHANGE;
    type Event<'a> = GameRuleEvent<'a>;
}

///  Since 2.7. A world border's size is about to change (`BorderEvent`);
///  cancellable.
#[derive(Debug)]
pub enum BorderSizeChange {}

impl EventKind for BorderSizeChange {
    const KIND: u32 = abi::events::event::BORDER_SIZE_CHANGE;
    type Event<'a> = BorderEvent<'a>;
}

///  Since 2.7. A world border finished changing its size (`BorderEvent`).
#[derive(Debug)]
pub enum BorderSizeFinish {}

impl EventKind for BorderSizeFinish {
    const KIND: u32 = abi::events::event::BORDER_SIZE_FINISH;
    type Event<'a> = BorderEvent<'a>;
}

///  Since 2.7. A world border's center is about to move (`BorderEvent`);
///  cancellable.
#[derive(Debug)]
pub enum BorderCenterChange {}

impl EventKind for BorderCenterChange {
    const KIND: u32 = abi::events::event::BORDER_CENTER_CHANGE;
    type Event<'a> = BorderEvent<'a>;
}

///  Since 2.7. Lightning is about to strike (`LightningEvent`); cancellable.
#[derive(Debug)]
pub enum LightningStrike {}

impl EventKind for LightningStrike {
    const KIND: u32 = abi::events::event::LIGHTNING_STRIKE;
    type Event<'a> = LightningEvent<'a>;
}

///  Since 2.7. A raid is about to start (`RaidEvent`); cancellable.
#[derive(Debug)]
pub enum RaidTrigger {}

impl EventKind for RaidTrigger {
    const KIND: u32 = abi::events::event::RAID_TRIGGER;
    type Event<'a> = RaidEvent<'a>;
}

///  Since 2.7. A raid's wave spawned (`RaidEvent`).
#[derive(Debug)]
pub enum RaidSpawnWave {}

impl EventKind for RaidSpawnWave {
    const KIND: u32 = abi::events::event::RAID_SPAWN_WAVE;
    type Event<'a> = RaidEvent<'a>;
}

///  Since 2.7. A raid was won (`RaidEvent`: the heroes).
#[derive(Debug)]
pub enum RaidFinish {}

impl EventKind for RaidFinish {
    const KIND: u32 = abi::events::event::RAID_FINISH;
    type Event<'a> = RaidEvent<'a>;
}

///  Since 2.7. A raid stopped (`RaidEvent`).
#[derive(Debug)]
pub enum RaidStop {}

impl EventKind for RaidStop {
    const KIND: u32 = abi::events::event::RAID_STOP;
    type Event<'a> = RaidEvent<'a>;
}

///  A Bedrock player answered or closed a form (`FormResponseEvent`); runs on the
///  global owner.
#[derive(Debug)]
pub enum BedrockFormResponse {}

impl EventKind for BedrockFormResponse {
    const KIND: u32 = abi::events::event::BEDROCK_FORM_RESPONSE;
    type Event<'a> = FormResponseEvent<'a>;
}
