//! The kinds of container menus (`MenuType`): their slots, titles and wire ids.

use crate::recipe::CookingKind;

/// The menu types this server opens (`MenuType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKind {
    /// `generic_9xN`: chests, barrels, ender chests.
    Generic {
        /// Rows of nine slots (3 or 6).
        rows: u8,
    },
    /// `jukebox`: a single chest above a jukebox (`JukeboxMenu`, three rows); its data slot
    /// is the jukebox's playlist position.
    Jukebox,
    /// `generic_3x3`: dispensers and droppers.
    Dispenser,
    /// `hopper`.
    Hopper,
    /// `shulker_box`.
    ShulkerBox,
    /// `crafting`: the crafting table.
    Crafting,
    /// `furnace`, `blast_furnace`, `smoker`.
    Furnace(CookingKind),
    /// `stonecutter`.
    Stonecutter,
    /// `anvil`.
    Anvil,
    /// `grindstone`.
    Grindstone,
    /// `smithing`.
    Smithing,
    /// `brewing_stand`.
    BrewingStand,
    /// `enchantment`: the enchanting table.
    Enchantment,
    /// `loom`.
    Loom,
    /// `cartography_table`.
    CartographyTable,
    /// `crafter_3x3`: the grid of a crafter block entity and a result display slot after the
    /// player's inventory.
    Crafter,
    /// `lectern`: the book of a lectern, without the player's inventory.
    Lectern,
    /// `beacon`: the payment slot (the menu's own) and the beacon's levels and powers.
    Beacon,
    /// `merchant`: two payment slots and the result of a villager's or wandering trader's
    /// offer (the menu's own slots).
    Merchant,
    /// The inventory of a horse, llama, camel or nautilus (`HorseInventoryMenu`,
    /// `NautilusInventoryMenu`): saddle, body armour, then the chest columns (three rows each).
    /// It has no `minecraft:menu` type: `mount_screen_open` opens it.
    Mount {
        /// `inventoryColumns`.
        columns: u8,
    },
}

impl MenuKind {
    /// The `minecraft:menu` registry id.
    pub fn type_id(self) -> i32 {
        if let MenuKind::Mount { .. } = self {
            return -1;
        }
        soulshale_data::registry::MENU
            .id(self.name())
            .map_or(0, i32::from)
    }

    /// The `minecraft:menu` key (`minecraft:mount` for mount inventories, which have none).
    pub fn name(self) -> &'static str {
        match self {
            MenuKind::Generic { rows } => match rows {
                1 => "minecraft:generic_9x1",
                2 => "minecraft:generic_9x2",
                3 => "minecraft:generic_9x3",
                4 => "minecraft:generic_9x4",
                5 => "minecraft:generic_9x5",
                _ => "minecraft:generic_9x6",
            },
            MenuKind::Jukebox => "minecraft:jukebox",
            MenuKind::Dispenser => "minecraft:generic_3x3",
            MenuKind::Hopper => "minecraft:hopper",
            MenuKind::ShulkerBox => "minecraft:shulker_box",
            MenuKind::Crafting => "minecraft:crafting",
            MenuKind::Furnace(CookingKind::Blasting) => "minecraft:blast_furnace",
            MenuKind::Furnace(CookingKind::Smoking) => "minecraft:smoker",
            MenuKind::Furnace(_) => "minecraft:furnace",
            MenuKind::Stonecutter => "minecraft:stonecutter",
            MenuKind::Anvil => "minecraft:anvil",
            MenuKind::Grindstone => "minecraft:grindstone",
            MenuKind::Smithing => "minecraft:smithing",
            MenuKind::BrewingStand => "minecraft:brewing_stand",
            MenuKind::Enchantment => "minecraft:enchantment",
            MenuKind::Loom => "minecraft:loom",
            MenuKind::CartographyTable => "minecraft:cartography_table",
            MenuKind::Crafter => "minecraft:crafter_3x3",
            MenuKind::Lectern => "minecraft:lectern",
            MenuKind::Beacon => "minecraft:beacon",
            MenuKind::Merchant => "minecraft:merchant",
            MenuKind::Mount { .. } => "minecraft:mount",
        }
    }

    /// Slots before the player's inventory.
    pub fn container_slots(self) -> usize {
        match self {
            MenuKind::Generic { rows } => usize::from(rows) * 9,
            MenuKind::Jukebox => 27,
            MenuKind::Dispenser => 9,
            MenuKind::Hopper => 5,
            MenuKind::ShulkerBox => 27,
            MenuKind::Crafting => 10,
            MenuKind::Furnace(_) | MenuKind::Anvil | MenuKind::Grindstone => 3,
            MenuKind::Merchant => 3,
            MenuKind::Stonecutter | MenuKind::Enchantment => 2,
            MenuKind::Smithing | MenuKind::Loom => 4,
            MenuKind::BrewingStand => 5,
            MenuKind::CartographyTable => 3,
            MenuKind::Crafter => 9,
            MenuKind::Lectern | MenuKind::Beacon => 1,
            MenuKind::Mount { columns } => 2 + usize::from(columns) * 3,
        }
    }

    /// Whether the menu's own slots are a workstation's inputs and result.
    pub fn is_workstation(self) -> bool {
        matches!(
            self,
            MenuKind::Stonecutter
                | MenuKind::Anvil
                | MenuKind::Grindstone
                | MenuKind::Smithing
                | MenuKind::Enchantment
                | MenuKind::Loom
                | MenuKind::CartographyTable
        )
    }

    /// Number of data slots.
    pub fn data_count(self) -> usize {
        match self {
            MenuKind::Furnace(_) | MenuKind::BrewingStand => 4,
            MenuKind::Stonecutter
            | MenuKind::Anvil
            | MenuKind::Smithing
            | MenuKind::Loom
            | MenuKind::Lectern
            | MenuKind::Jukebox => 1,
            MenuKind::Enchantment | MenuKind::Crafter => 10,
            MenuKind::Beacon => 3,
            _ => 0,
        }
    }
}
