//! Event records of blocks.

use crate::v2::prelude::*;

decl! {
    types {}
    consts {
        /// What set a block on fire ([`IgniteEvent::cause`]).
        pub mod ignite_cause: u32 {
            /// Anything else.
            UNKNOWN = 0,
            /// Flint and steel or a fire charge used by a player.
            FLINT_AND_STEEL = 1,
            /// Lava.
            LAVA = 2,
            /// Lightning.
            LIGHTNING = 3,
            /// Fire spreading.
            SPREAD = 4,
            /// A fireball.
            FIREBALL = 5,
            /// An explosion.
            EXPLOSION = 6,
            /// A burning projectile.
            ARROW = 7,
        }
    }
    structs {
        /// `BLOCK_DROP`.
        pub struct BlockDropEvent {
            /// Header; cancellable: nothing drops.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// Who broke it ([`Uuid::NIL`] for none).
            pub player: Uuid,
            /// The block.
            pub pos: BlockPos,
            /// The broken state.
            pub state: BlockState,
            /// The drops.
            pub drops: Items<ItemStack>,
            /// Replaces the drops.
            pub drops_out: *const ItemsOut,
            /// The experience; changeable.
            pub experience: i32,
        }
        /// `BLOCK_GROW`, `BLOCK_FORM`, `BLOCK_SPREAD`, `BLOCK_FADE`, `LEAVES_DECAY` and
        /// `BLOCK_BURN`.
        pub struct BlockChangeEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The block.
            pub pos: BlockPos,
            /// Its state now.
            pub old_state: BlockState,
            /// The state it gets ([`block_state::NONE`] for leaves that decay and burnt blocks:
            /// they become air).
            pub new_state: BlockState,
        }
        /// `BLOCK_FLUID_FLOW`.
        pub struct FluidFlowEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The block the fluid flows from.
            pub from: BlockPos,
            /// The block it flows into.
            pub pos: BlockPos,
            /// That block's state now.
            pub old_state: BlockState,
            /// The state it gets.
            pub new_state: BlockState,
        }
        /// `BLOCK_IGNITE`.
        pub struct IgniteEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The fire's block.
            pub pos: BlockPos,
            /// One of [`ignite_cause`].
            pub cause: u32,
            /// The entity that caused it ([`Uuid::NIL`] when unknown).
            pub entity: Uuid,
            /// The player that caused it ([`Uuid::NIL`] when unknown).
            pub player: Uuid,
        }
        /// `STRUCTURE_GROW`.
        pub struct StructureGrowEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The sapling or mushroom.
            pub pos: BlockPos,
            /// Its state.
            pub state: BlockState,
            /// The player when bone meal did it ([`Uuid::NIL`] otherwise).
            pub player: Uuid,
        }
        /// `BLOCK_PISTON`.
        pub struct PistonEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The piston.
            pub pos: BlockPos,
            /// Its state.
            pub state: BlockState,
            /// Whether it extends (else it retracts).
            pub extending: Bool,
            /// Its facing, one of [`face`].
            pub facing: u32,
            /// The blocks it moves.
            pub moved: Items<BlockPos>,
            /// The blocks it breaks.
            pub broken: Items<BlockPos>,
        }
        /// `SIGN_CHANGE`.
        pub struct SignChangeEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The player.
            pub player: Uuid,
            /// The sign.
            pub pos: BlockPos,
            /// Whether the front side changes (else the back).
            pub front: Bool,
            /// The four lines as plain text.
            pub lines: Items<Str>,
            /// Replaces the lines: a JSON array of four texts (strings or components).
            pub lines_out: *const TextOut,
        }
        /// `BLOCK_DISPENSE`.
        pub struct DispenseEvent {
            /// Header; cancellable.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The dispenser or dropper.
            pub pos: BlockPos,
            /// Its state.
            pub state: BlockState,
            /// The stack it dispenses; changeable.
            pub item: ItemStack,
        }
        /// `BLOCK_RECEIVE_GAME_EVENT`. Since 2.2.
        pub struct BlockGameEvent {
            /// Header; cancellable: the block ignores the game event.
            pub header: EventHeader,
            /// The world.
            pub world: WorldHandle,
            /// The listening block.
            pub pos: BlockPos,
            /// The game event, e.g. the key of `minecraft:step`.
            pub event: Key,
            /// The entity that caused it (zero for none).
            pub source: Uuid,
        }
    }
}
