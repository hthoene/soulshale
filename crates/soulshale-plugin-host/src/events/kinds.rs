//! The kinds of the built-in events in both ABIs: an event has the same name in both.

use soulshale_abi::event as v1;
use soulshale_abi::v2::events::event as v2;

macro_rules! kinds {
    ($($name:ident),* $(,)?) => {
        /// Every built-in event as (ABI 1 kind, ABI 2 kind).
        const KINDS: &[(u32, u32)] = &[$((v1::$name, v2::$name)),*];
    };
}

kinds! {
        ANVIL_PREPARE,
        BEDROCK_FORM_RESPONSE,
        BLOCK_BREAK,
        BLOCK_BURN,
        BLOCK_DISPENSE,
        BLOCK_DROP,
        BLOCK_FADE,
        BLOCK_FERTILIZE,
        BLOCK_FLUID_FLOW,
        BLOCK_FORM,
        BLOCK_GROW,
        BLOCK_IGNITE,
        BLOCK_PISTON,
        BLOCK_PLACE,
        BLOCK_SPREAD,
        BREW,
        CHUNK_LOAD,
        CHUNK_UNLOAD,
        CRAFT_ITEM,
        CRAFT_PREPARE,
        ENCHANT_ITEM,
        ENTITY_ATTRIBUTE_CHANGE,
        ENTITY_BREED,
        ENTITY_DAMAGE,
        ENTITY_DEATH,
        ENTITY_DROPS,
        ENTITY_DROP_ITEM,
        ENTITY_EXPLODE,
        ENTITY_PICKUP_ITEM,
        ENTITY_PORTAL,
        ENTITY_RESURRECT,
        ENTITY_SPAWN,
        ENTITY_TAME,
        ENTITY_TARGET,
        ENTITY_TRANSFORM,
        FURNACE_BURN,
        FURNACE_EXTRACT,
        FURNACE_SMELT,
        INVENTORY_CLICK,
        INVENTORY_CLOSE,
        INVENTORY_DRAG,
        INVENTORY_MOVE_ITEM,
        INVENTORY_OPEN,
        LEAVES_DECAY,
        PLAYERS_MOVED,
        PLAYER_ADVANCEMENT_DONE,
        PLAYER_ATTACK_ENTITY,
        PLAYER_BED_ENTER,
        PLAYER_BED_LEAVE,
        PLAYER_CHANGE_WORLD,
        PLAYER_CHAT,
        PLAYER_COMMAND,
        PLAYER_DEATH,
        PLAYER_DROP_ITEM,
        PLAYER_EXP_CHANGE,
        PLAYER_FISH,
        PLAYER_GAME_MODE_CHANGE,
        PLAYER_INTERACT,
        PLAYER_INTERACT_ENTITY,
        PLAYER_ITEM_CONSUME,
        PLAYER_ITEM_HELD,
        PLAYER_JOIN,
        PLAYER_KICK,
        PLAYER_LAUNCH_PROJECTILE,
        PLAYER_LEAVE,
        PLAYER_LOGIN,
        PLAYER_MOVE,
        PLAYER_PLUGIN_MESSAGE,
        PLAYER_RESOURCE_PACK,
        PLAYER_RESPAWN,
        PLAYER_SPAWN_CHANGE,
        PLAYER_STATISTIC,
        PLAYER_SWAP_HANDS,
        PLAYER_TELEPORT,
        PLAYER_TOGGLE_FLIGHT,
        PLAYER_TOGGLE_SNEAK,
        PLAYER_TOGGLE_SPRINT,
        PORTAL_CREATE,
        PROJECTILE_HIT,
        PROJECTILE_LAUNCH,
        SHEEP_DYE_WOOL,
        SIGN_CHANGE,
        STRUCTURE_GROW,
        TIME_SKIP,
        VEHICLE_ENTER,
        VEHICLE_EXIT,
        WEATHER_CHANGE,
        WORLD_LOAD,
        WORLD_OVERLOAD,
        WORLD_SAVE,
        WORLD_UNLOAD,
}

/// The ABI 2 kind of an ABI 1 kind of a built-in event.
pub(crate) fn to_v2(kind: u32) -> Option<u32> {
    KINDS.iter().find(|&&(k1, _)| k1 == kind).map(|&(_, k2)| k2)
}

/// The host's slot of `PLAYER_CUSTOM_CLICK`, an event of ABI 2 only.
pub(crate) const PLAYER_CUSTOM_CLICK: u32 = 160;

/// The built-in events of ABI 2 only as (host slot, ABI 2 kind). Their slots lie between the
/// ABI 1 kinds and ABI 1's plugin events (192 on) and have a bit in the subscription mask; ABI 1
/// cannot subscribe them ([`to_v2`] knows only [`KINDS`]). The server's hook points name them
/// by their ABI 2 kind ([`slot_of_v2_only`]).
const V2_ONLY: &[(u32, u32)] = &[
    (PLAYER_CUSTOM_CLICK, v2::PLAYER_CUSTOM_CLICK),
    (161, v2::PLAYER_FOOD_LEVEL_CHANGE),
    (162, v2::ENTITY_REGAIN_HEALTH),
    (163, v2::ENTITY_COMBUST),
    (164, v2::ENTITY_SHOOT_BOW),
    (165, v2::ENTITY_CHANGE_BLOCK),
    (166, v2::POTION_SPLASH),
    (167, v2::PLAYER_BUCKET),
    (168, v2::PLAYER_LOCALE_CHANGE),
    (169, v2::PLAYER_PICKUP_ARROW),
    (170, v2::PLAYER_EGG_THROW),
    (171, v2::PLAYER_RECIPE_BOOK_CLICK),
    (172, v2::PLAYER_ADVANCEMENT_CRITERION),
    (173, v2::BLOCK_RECEIVE_GAME_EVENT),
    // Connections, clients and commands (2.3): slots 256 to 319.
    (256, v2::PLAYER_CLIENT_OPTIONS),
    (257, v2::PLAYER_CLIENT_LOADED),
    (258, v2::PLAYER_INPUT),
    (259, v2::PLAYER_ARM_SWING),
    (260, v2::PLAYER_USE_UNKNOWN_ENTITY),
    (261, v2::PLAYER_RECIPE_BOOK_SETTINGS),
    (262, v2::PLAYER_CONNECTION_CLOSE),
    (263, v2::PLAYER_SPAWN_LOCATION),
    (264, v2::SERVER_COMMAND),
    (265, v2::UNKNOWN_COMMAND),
];

/// The host's slot of a built-in event of ABI 2 only, by its ABI 2 kind (above the ABI 1
/// kinds, which end below 256).
#[inline]
pub(crate) fn slot_of_v2_only(kind: u32) -> Option<u32> {
    V2_ONLY
        .iter()
        .find(|&&(_, k2)| k2 == kind)
        .map(|&(slot, _)| slot)
}

/// The kind the subscription mask and the slots use: an ABI 1 kind as it is, an event of ABI
/// 2 only by its slot.
#[inline]
pub(crate) fn host_kind(kind: u32) -> u32 {
    if kind < 0x100 {
        kind
    } else {
        slot_of_v2_only(kind).unwrap_or(u32::MAX)
    }
}

/// The ABI 1 kind (or the host's slot of an event of ABI 2 only) of an ABI 2 kind of a
/// built-in event.
pub(crate) fn to_v1(kind: u32) -> Option<u32> {
    KINDS
        .iter()
        .chain(V2_ONLY)
        .find(|&&(_, k2)| k2 == kind)
        .map(|&(k1, _)| k1)
}
