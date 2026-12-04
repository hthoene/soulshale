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

///  A Bedrock player answered or closed a form (`FormResponseEvent`); runs on the
///  global owner.
#[derive(Debug)]
pub enum BedrockFormResponse {}

impl EventKind for BedrockFormResponse {
    const KIND: u32 = abi::events::event::BEDROCK_FORM_RESPONSE;
    type Event<'a> = FormResponseEvent<'a>;
}
