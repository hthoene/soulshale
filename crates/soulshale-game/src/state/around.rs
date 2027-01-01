//! What a mob remembers of the blocks around it ([`crate::mob::around`]).

use soulshale_base::BlockPos;

/// The blocks in a box around a mob, asked once and true until one of them changes. Not saved.
#[derive(Clone, Copy, Debug, Default, soulshale_macros::CutTracked)]
pub struct Around {
    /// The box of blocks: the lowest layer is the ground under the feet, and the outermost
    /// blocks on X, Z and above count for [`Around::flat`] only.
    pub(crate) min: BlockPos,
    /// How many blocks it reaches from `min` on X, Y and Z ([`Around::max`]).
    pub(crate) reach: [u8; 3],
    /// [`soulshale_world::chunks::Chunks::change_mark`] when they were asked; 0 for never.
    pub(crate) mark: u64,
    /// No inner block has a fluid, does anything to an entity inside it or is a portal.
    pub(crate) quiet: bool,
    /// No inner block has a collision shape.
    pub(crate) open: bool,
    /// The lowest layer is all full cubes, and nothing collides above it.
    pub(crate) flat: bool,
    /// An armor stand's last whole tick with these blocks did nothing
    /// ([`crate::mob::stand_rest`]).
    pub(crate) still: bool,
}

impl Around {
    /// The last block of the box.
    #[inline]
    pub(crate) fn max(&self) -> BlockPos {
        let [x, y, z] = self.reach.map(i32::from);
        BlockPos::new(self.min.x + x, self.min.y + y, self.min.z + z)
    }
}
