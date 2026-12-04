//! Event records of players.

use crate::v2::prelude::*;

decl! {
    types {}
    consts {
        /// Why a login was refused ([`LoginEvent::reason`]).
        pub mod login_reason: u32 {
            /// Not refused.
            ALLOWED = 0,
            /// The player or its address is banned.
            BANNED = 1,
            /// The whitelist is on and the player is not on it.
            NOT_WHITELISTED = 2,
            /// The server is full.
            FULL = 3,
            /// Refused by a plugin.
            PLUGIN = 4,
        }
        /// What a player does ([`InteractEvent::action`]).
        pub mod interact: u32 {
            /// Uses the item on a block (right click on a block).
            USE_ON_BLOCK = 0,
            /// Uses the item in the air (right click).
            USE_ITEM = 1,
            /// Hits a block (left click, start of breaking it).
            LEFT_CLICK_BLOCK = 2,
            /// Swings in the air (left click).
            LEFT_CLICK_AIR = 3,
            /// Steps on a pressure plate, tripwire or farmland (the item is empty).
            PHYSICAL = 4,
        }
        /// Why a player is teleported ([`PlayerTeleportEvent::cause`]).
        pub mod teleport_cause: u32 {
            /// Anything else.
            UNKNOWN = 0,
            /// `/tp`, `/teleport`, `/spreadplayers` and similar commands.
            COMMAND = 1,
            /// A plugin.
            PLUGIN = 2,
            /// An ender pearl.
            ENDER_PEARL = 3,
            /// A chorus fruit or another consumable that teleports.
            CONSUMABLE = 4,
            /// A spectator teleports to an entity.
            SPECTATE = 5,
            /// An end gateway.
            END_GATEWAY = 6,
            /// Dismounting a vehicle.
            DISMOUNT = 7,
        }
        /// Resource pack statuses ([`ResourcePackEvent::status`]), Vanilla's action ids.
        pub mod resource_pack_status: u32 {
            /// Loaded.
            SUCCESSFULLY_LOADED = 0,
            /// The player declined it.
            DECLINED = 1,
            /// The download failed.
            FAILED_DOWNLOAD = 2,
            /// The player accepted it.
            ACCEPTED = 3,
            /// Downloaded.
            DOWNLOADED = 4,
            /// The URL is invalid.
            INVALID_URL = 5,
            /// Reloading failed.
            FAILED_RELOAD = 6,
            /// The client discarded it.
            DISCARDED = 7,
        }
        /// What a player does with a fishing rod ([`FishEvent::state`]).
        pub mod fish_state: u32 {
            /// The rod is cast.
            FISHING = 0,
            /// The bobber pulls a hooked entity.
            CAUGHT_ENTITY = 1,
            /// A fish (or other fishing loot) is caught.
            CAUGHT_FISH = 2,
            /// The bobber is reeled in from the ground.
            IN_GROUND = 3,
            /// The bobber is reeled in with nothing.
            REEL_IN = 4,
        }
        /// Since 2.2. Formats of [`PlayerTextEvent::text_out`] beyond [`text_format`], for
        /// `PLAYER_CHAT` only; hosts before 2.2 ignore them.
        pub mod chat_format: u32 {
            /// The whole chat line as a JSON text component (a plugin's chat format): sent as
            /// the message's unsigned content with a chat type that shows only the content, the
            /// sender stays the player and the signature stays.
            CHAT_LINE = 2,
        }
    }
    structs {
        /// `PLAYER_JOIN` and `PLAYER_LEAVE`.
        pub struct PlayerJoinEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// Its name.
            pub name: Str,
            /// Its world.
            pub world: WorldHandle,
            /// The join or leave message as a JSON text component (empty for none).
            pub message: Str,
            /// Replaces the message; an empty text shows none.
            pub message_out: *const TextOut,
        }
        /// `PLAYER_LOGIN`.
        pub struct LoginEvent {
            /// Header; `cancelled` is non-zero while the login is refused.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// Its name.
            pub name: Str,
            /// Its IP address.
            pub address: Str,
            /// Why the server refused it, one of [`login_reason`] (`ALLOWED` when not).
            pub reason: u32,
            /// The refusal message as a JSON text component; empty when not refused.
            pub message: Str,
            /// Replaces the refusal message.
            pub message_out: *const TextOut,
        }
        /// `PLAYER_CHAT` and `PLAYER_COMMAND`.
        pub struct PlayerTextEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// Its name.
            pub name: Str,
            /// The message, or the command line without `/`.
            pub text: Str,
            /// Replaces the text: for chat what the players see (the message stays signed, the
            /// new text is sent as its unsigned content; [`chat_format::CHAT_LINE`] replaces the
            /// whole line), for commands the command line that runs (plain).
            pub text_out: *const TextOut,
        }
        /// One move of [`PlayersMovedEvent`].
        pub struct PlayerMove {
            /// The player.
            pub player: Uuid,
            /// Position at the start of the tick.
            pub from: Vec3,
            /// Position after its movement packets.
            pub to: Vec3,
        }
        /// `PLAYERS_MOVED`: all moves of one world in one tick.
        pub struct PlayersMovedEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The moves.
            pub moves: Items<PlayerMove>,
        }
        /// `PLAYER_MOVE`.
        pub struct PlayerMoveEvent {
            /// Header; cancellable: the player is set back to `from`.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// Where it was.
            pub from: Location,
            /// Where it moves; changeable: the player is teleported there.
            pub to: Location,
            /// What the client's packet claims ([`worlds::move_flag`]: `ON_GROUND`,
            /// `HORIZONTAL_COLLISION`).
            pub flags: u32,
        }
        /// `PLAYER_TELEPORT`.
        pub struct PlayerTeleportEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// One of [`teleport_cause`].
            pub cause: u32,
            /// Where it is.
            pub from: Location,
            /// Where it goes; changeable, also its world.
            pub to: Location,
        }
        /// `PLAYER_INTERACT`.
        pub struct InteractEvent {
            /// Header; cancellable: nothing happens and the client is corrected.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The player.
            pub player: Uuid,
            /// One of [`interact`].
            pub action: u32,
            /// One of [`hand`].
            pub hand: u32,
            /// The item in that hand.
            pub item: ItemStack,
            /// The block (`USE_ON_BLOCK`, `LEFT_CLICK_BLOCK`, `PHYSICAL`).
            pub pos: BlockPos,
            /// The face clicked, one of [`face`].
            pub face: u32,
            /// The block's state ([`block_state::NONE`] without a block).
            pub state: BlockState,
        }
        /// `PLAYER_INTERACT_ENTITY` and `PLAYER_ATTACK_ENTITY`.
        pub struct InteractEntityEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The entity.
            pub entity: Uuid,
            /// One of [`hand`] (the main hand for attacks).
            pub hand: u32,
            /// The item in that hand.
            pub item: ItemStack,
            /// The point clicked on the entity (interactions).
            pub point: Vec3,
        }
        /// `PLAYER_DROP_ITEM` and `PLAYER_ITEM_CONSUME`.
        pub struct PlayerItemEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The stack.
            pub item: ItemStack,
            /// One of [`hand`] (consuming).
            pub hand: u32,
        }
        /// `PLAYER_TOGGLE_SNEAK`, `PLAYER_TOGGLE_SPRINT` and `PLAYER_TOGGLE_FLIGHT`.
        pub struct PlayerToggleEvent {
            /// Header; cancellable for flight: the client is corrected.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// Whether it starts.
            pub on: Bool,
        }
        /// `PLAYER_ITEM_HELD`.
        pub struct ItemHeldEvent {
            /// Header; cancellable: the client is set back.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The new hotbar slot.
            pub slot: u32,
            /// The previous one.
            pub previous: u32,
        }
        /// `PLAYER_KICK`.
        pub struct KickEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The reason as a JSON text component.
            pub reason: Str,
            /// Replaces the reason.
            pub reason_out: *const TextOut,
        }
        /// `PLAYER_STATISTIC`.
        pub struct StatisticEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The statistic as scoreboard criteria name it, e.g.
            /// `minecraft.custom:minecraft.jump`.
            pub statistic: Str,
            /// The new value.
            pub value: i32,
            /// The old value.
            pub previous: i32,
        }
        /// `PLAYER_RESOURCE_PACK`.
        pub struct ResourcePackEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The pack.
            pub pack: Uuid,
            /// One of [`resource_pack_status`].
            pub status: u32,
        }
        /// `PLAYER_SWAP_HANDS`.
        pub struct SwapHandsEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The main hand's stack.
            pub main_hand: ItemStack,
            /// The off hand's stack.
            pub off_hand: ItemStack,
        }
        /// `PLAYER_EXP_CHANGE`.
        pub struct ExpChangeEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The orb.
            pub orb: Uuid,
            /// The points; changeable.
            pub amount: i32,
        }
        /// `PLAYER_LAUNCH_PROJECTILE`.
        pub struct LaunchProjectileEvent {
            /// Header; cancellable: the item stays.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The projectile's entity type, e.g. the key of `minecraft:snowball`.
            pub projectile: Key,
        }
        /// `PLAYER_FISH`.
        pub struct FishEvent {
            /// Header; cancellable: no cast, or the bobber stays without pulling or loot.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// One of [`fish_state`].
            pub state: u32,
        }
        /// `PLAYER_BED_ENTER`, `PLAYER_BED_LEAVE`, `PLAYER_SPAWN_CHANGE`, `BLOCK_BREAK`,
        /// `BLOCK_PLACE` and `BLOCK_FERTILIZE`.
        pub struct PlayerBlockEvent {
            /// Header; cancellable where the kind says so.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The player.
            pub player: Uuid,
            /// The block.
            pub pos: BlockPos,
            /// The state broken, the one to be placed, the bed's.
            pub state: BlockState,
        }
        /// `PLAYER_DEATH`.
        pub struct PlayerDeathEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The player.
            pub player: Uuid,
            /// The damage type that killed it.
            pub damage_type: Key,
            /// The entity responsible ([`Uuid::NIL`] for none).
            pub killer: Uuid,
            /// The death message as a JSON text component; empty when none is shown.
            pub message: Str,
            /// Replaces the death message; an empty text shows none.
            pub message_out: *const TextOut,
            /// Whether the player keeps its inventory and experience; changeable.
            pub keep_inventory: Bool,
        }
        /// `PLAYER_RESPAWN` and `PLAYER_CHANGE_WORLD`.
        pub struct PlayerWorldEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The world it came from.
            pub from: WorldHandle,
            /// Where it is now.
            pub to: Location,
        }
        /// `PLAYER_GAME_MODE_CHANGE`.
        pub struct GameModeEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// Its game mode, one of [`game_mode`].
            pub from: u32,
            /// The new game mode.
            pub to: u32,
        }
        /// `PLAYER_ADVANCEMENT_DONE`.
        pub struct AdvancementEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The advancement, e.g. `minecraft:story/mine_stone`.
            pub advancement: Str,
        }
        /// `PLAYER_PLUGIN_MESSAGE`.
        pub struct PluginMessageEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The channel, e.g. `myplugin:sync`.
            pub channel: Str,
            /// The payload.
            pub data: Bytes,
        }
        /// `PLAYER_CUSTOM_CLICK`. Since 2.1.
        pub struct CustomClickEvent {
            /// Header (not cancellable).
            pub header: EventHeader,
            /// The player.
            pub player: Uuid,
            /// The action's id, e.g. `myplugin:confirm`.
            pub id: Str,
            /// The action's payload as SNBT (a dialog's inputs as a compound); empty without one.
            pub payload: Str,
        }
    }
}
