//! The loot table of a container whose menu is open already (`/data merge`, plugins). Vanilla's
//! menu reads its slots with `getItem` for every `broadcastChanges` and click, which rolls the
//! table (`unpackLootTable(null)`) into the slots still free.

use soulshale_base::BlockPos;

use super::{ContainerMenu, Storage, blocks_of};
use crate::block::chest_loot;
use crate::inventory::PlayerInventory;
use crate::level::Level;

/// The storage of an open menu and the block entities it was opened on: another container that
/// stands there by now is not the one it shows.
#[derive(Clone, Copy)]
pub(super) struct Shown {
    pub storage: Storage,
    pub opened_on: [Option<u32>; 2],
}

impl Shown {
    pub fn of(menu: &ContainerMenu) -> Self {
        Shown {
            storage: menu.storage,
            opened_on: menu.opened_on,
        }
    }

    /// The blocks whose loot table `getItem` rolls, a double chest's first half first.
    fn blocks(self, level: &Level) -> [Option<BlockPos>; 2] {
        let mut blocks = blocks_of(self.storage);
        for (block, opened_on) in blocks.iter_mut().zip(self.opened_on) {
            *block = block.filter(|&pos| {
                chest_loot::has_loot(level, pos)
                    && !chest_loot::reads_unrolled(level, pos)
                    && level.block_entity_identity(pos) == opened_on
            });
        }
        blocks
    }

    /// Whether [`Self::roll`] has a loot table to roll.
    pub fn has_loot(self, level: &Level) -> bool {
        self.blocks(level) != [None, None]
            || matches!(self.storage, Storage::Entity(id) if chest_loot::entity_has_loot(level, id))
    }

    /// Rolls it. The loot of a block whose maps still search their structures follows on its own
    /// ([`chest_loot::unpack_when_ready`]).
    pub fn roll(self, level: &mut Level) {
        for pos in self.blocks(level).into_iter().flatten() {
            chest_loot::unpack_when_ready(level, pos);
        }
        if let Storage::Entity(id) = self.storage {
            chest_loot::unpack_entity(level, id, None);
        }
    }
}

/// Rolls the loot table of the container the menu in `inv` shows, ahead of a click there. The
/// handlers of its event may close the menu or open another one.
pub(crate) fn roll_before_click(inv: &mut PlayerInventory, level: &mut Level) {
    let shown = inv.container.as_deref().map(Shown::of);
    if let Some(shown) = shown.filter(|s| s.has_loot(level)) {
        crate::hooks::acting::with_inventory(inv, level, None, |level| shown.roll(level));
    }
}
