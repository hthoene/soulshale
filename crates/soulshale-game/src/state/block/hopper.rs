/// A hopper block entity: its stacks and the transfer timing.
#[derive(Clone, Debug, PartialEq)]
pub struct Hopper {
    /// The five stacks.
    pub items: [crate::item::ItemStack; 5],
    /// `CustomName`.
    pub custom_name: Option<soulshale_protocol::text::Component>,
    /// `cooldownTime`: ticks until the next transfer attempt (`TransferCooldown`).
    pub cooldown_time: i32,
    /// `tickedGameTime`: the game time of the last tick.
    pub ticked_game_time: i64,
    /// The loot table that fills it.
    pub loot: Option<Box<super::loot::Loot>>,
    /// `lock` (`LockCode`).
    pub lock: Option<soulshale_nbt::Tag>,
    /// What the hopper waits for while it sleeps (runtime only).
    pub sleep: sleep::Sleep,
}
pub(crate) mod sleep {
    use std::num::NonZeroU32;

    use soulshale_data::block::BlockState;

    /// The place of a [`Rest`] in [`Rests`].
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) struct RestId(NonZeroU32);

    /// Whether the hopper sleeps, and when it last asked plugins (runtime only, never saved).
    #[derive(Debug, Default)]
    pub struct Sleep {
        /// What it waits for while it sleeps. Its `ticked_game_time` is [`Rest::ticked`] then.
        pub(crate) rest: Option<RestId>,
        /// When plugins were last asked about a move that found no room, asleep or awake.
        pub(crate) asked_at: Option<i64>,
    }

    /// A copy of a hopper does not sleep: the rest belongs to the ticker of the original.
    impl Clone for Sleep {
        fn clone(&self) -> Self {
            Sleep {
                rest: None,
                asked_at: self.asked_at,
            }
        }
    }

    /// A block the last attempt read.
    #[derive(Clone, Copy, Debug)]
    pub(crate) struct Watched {
        /// Where it is, from the hopper.
        pub(crate) at: [i8; 3],
        /// Whether it had a block entity.
        pub(crate) block_entity: bool,
        pub(crate) state: BlockState,
        /// Whether that block entity is a container: the attempt reads its slots, so its changes
        /// count. Of any other block entity only its presence counts (a campfire or beehive above
        /// changes every tick, but the attempt reads none of it).
        pub(crate) container: bool,
    }

    /// What a sleeping hopper waits for. Small and apart from the hopper, so that the block
    /// entity pass asks thousands of them without a look at their block entities.
    #[derive(Clone, Copy, Debug)]
    pub(crate) struct Rest {
        /// Nothing it reads of block entities changed up to this
        /// [`crate::level::block_entity::BlockEntities::change_seq`].
        pub(crate) since: u64,
        /// Nothing it reads of blocks changed up to this
        /// [`soulshale_world::chunks::Chunks::change_mark`].
        pub(crate) mark: u64,
        /// The game time of the hopper's last tick.
        pub(crate) ticked: i64,
        /// The hopper's own state (`enabled`, `facing`).
        pub(crate) state: BlockState,
        /// The blocks in front and above, and the other halves of double chests there.
        pub(crate) watched: [Watched; 4],
        pub(crate) len: u8,
        /// The attempt came to a move plugins are asked about.
        pub(crate) moves: bool,
        /// No block container in front: container entities there count.
        pub(crate) entities_front: bool,
        /// No block container above: container entities and items above count.
        pub(crate) entities_above: bool,
        /// The cooldown stands at 0, so a tick of the sleeping hopper changes [`Rest::ticked`]
        /// alone.
        pub(crate) still: bool,
    }

    /// The rests of the sleeping hoppers. The ticker of a hopper owns its rest: the block
    /// entity pass frees it when the hopper woke or is gone.
    #[derive(Debug, Default)]
    pub(crate) struct Rests {
        slots: Vec<Rest>,
        free: Vec<RestId>,
        /// The rest of the hopper that ticked last, for the pass.
        pub(crate) now: Option<RestId>,
    }

    impl Rests {
        fn index(id: RestId) -> usize {
            usize::try_from(id.0.get() - 1).unwrap_or(usize::MAX)
        }

        #[inline]
        pub(crate) fn get(&self, id: RestId) -> Option<&Rest> {
            self.slots.get(Self::index(id))
        }

        #[inline]
        pub(crate) fn get_mut(&mut self, id: RestId) -> Option<&mut Rest> {
            self.slots.get_mut(Self::index(id))
        }

        /// `None` past the largest number of rests: the hopper stays awake.
        pub(crate) fn add(&mut self, rest: Rest) -> Option<RestId> {
            if let Some(id) = self.free.pop() {
                *self.get_mut(id)? = rest;
                return Some(id);
            }
            let id = RestId(NonZeroU32::new(
                u32::try_from(self.slots.len()).ok()?.checked_add(1)?,
            )?);
            if self.slots.len() == self.slots.capacity() {
                // An eighth more, not twice as much: thousands of them stay for long.
                self.slots.reserve_exact(self.slots.len() / 8 + 16);
            }
            self.slots.push(rest);
            Some(id)
        }

        pub(crate) fn release(&mut self, id: RestId) {
            self.free.push(id);
            if self.slots.len() > 64 && self.free.len() == self.slots.len() {
                *self = Rests {
                    now: self.now,
                    ..Rests::default()
                };
            }
        }

        /// How many hoppers sleep.
        #[cfg(test)]
        pub(crate) fn live(&self) -> usize {
            self.slots.len() - self.free.len()
        }

        /// Bytes of the rests.
        pub(crate) fn memory_bytes(&self) -> usize {
            self.slots.capacity() * size_of::<Rest>() + self.free.capacity() * size_of::<RestId>()
        }
    }
}
