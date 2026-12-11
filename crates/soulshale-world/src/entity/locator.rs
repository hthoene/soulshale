//! Where every entity of a world is ([`Locator`]): a generational slot table, `EntityId` →
//! [`Loc`].
//!
//! **Lane rounds.** Each lane of a round gets a copy of the table ([`Locator::lane_copy`]):
//! its entities keep their slots with the lane's partition numbers, every other entity is
//! invisible (its slot's generation is marked foreign, so its id misses like a stale one).
//! The world's own table marks the lent entities foreign the same way
//! ([`Locator::lend`]). Entries are added and removed through one allocator all runners share
//! ([`SlotAlloc`]), in walk order (`soulshale_base::order::turn`), so every id is the one the
//! serial walk hands out. The end of the round copies the lanes' slots back
//! ([`Locator::end_round`]). Lookups stay plain loads.

use std::sync::{Arc, Mutex, PoisonError};

use soulshale_base::hash::FxHashMap;
use soulshale_base::slot_map::{RawKey, SlotKey};
use soulshale_data::entity::EntityTypeId;

use super::EntityId;
use super::store::Loc;

/// One slot. The generation is odd while occupied and even while vacant; a vacant slot keeps
/// the next vacant slot of the free list in `loc.row`.
#[derive(Clone, Copy, Debug)]
struct Slot {
    generation: u32,
    loc: Loc,
}

const VACANT: Slot = Slot {
    generation: 0,
    loc: Loc {
        part: 0,
        row: NO_FREE,
        kind_row: 0,
        kind: EntityTypeId(0),
    },
};

const NO_FREE: u32 = u32::MAX;

/// Marks the slot of an entity another runner of a lane round holds: its id misses there.
const FOREIGN: u32 = 1 << 31;

/// The slot table.
#[derive(Debug, Default)]
pub(super) struct Locator {
    slots: Vec<Slot>,
    free_head: Option<u32>,
    len: u32,
    /// The allocator of the running lane round; `None` outside rounds.
    round: Option<Arc<Mutex<SlotAlloc>>>,
}

/// The free list of a lane round, shared by its runners: each addition and removal takes the
/// walk's turn first, so the slots go and come back in the serial walk's order.
#[derive(Debug)]
pub(super) struct SlotAlloc {
    head: Option<u32>,
    /// Free-list links of the slots freed in the round; every other vacant slot keeps its link
    /// in every runner's table.
    links: FxHashMap<u32, u32>,
    /// Generations of the slots taken or freed in the round.
    generations: FxHashMap<u32, u32>,
    /// Length of the table.
    slots: u32,
    /// Entries at the start of the round, and those added and removed in it.
    start_len: u32,
    added: u32,
    removed: u32,
    /// The next `tick_seq` (handed out in walk order as well).
    next_seq: u64,
}

impl SlotAlloc {
    /// Locks the allocator of a round.
    pub(super) fn lock(alloc: &Mutex<SlotAlloc>) -> std::sync::MutexGuard<'_, SlotAlloc> {
        alloc.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Locator {
    /// Number of entries.
    #[inline]
    pub(super) fn len(&self) -> usize {
        self.len as usize
    }

    /// Whether there are none.
    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    fn slot(&self, id: EntityId) -> Option<&Slot> {
        let raw = id.raw();
        let slot = self.slots.get(raw.index() as usize)?;
        (slot.generation == raw.generation()).then_some(slot)
    }

    /// Whether `id` is live.
    #[inline]
    pub(super) fn contains(&self, id: EntityId) -> bool {
        self.slot(id).is_some()
    }

    /// The location of `id`, `None` if it is stale (or another runner's).
    #[inline]
    pub(super) fn get(&self, id: EntityId) -> Option<Loc> {
        self.slot(id).map(|s| s.loc)
    }

    /// Changes the location of `id` with `f`; `false` if it is stale.
    #[inline]
    pub(super) fn update(&mut self, id: EntityId, f: impl FnOnce(&mut Loc)) -> bool {
        let raw = id.raw();
        match self.slots.get_mut(raw.index() as usize) {
            Some(slot) if slot.generation == raw.generation() => {
                f(&mut slot.loc);
                true
            }
            _ => false,
        }
    }

    /// Whether `id` is an entity another runner of a lane round holds (not a stale id).
    pub(super) fn is_foreign(&self, id: EntityId) -> bool {
        let raw = id.raw();
        self.slots
            .get(raw.index() as usize)
            .is_some_and(|s| s.generation == raw.generation() ^ FOREIGN)
    }

    /// Adds an entry and returns its id.
    ///
    /// # Panics
    /// When more than `u32::MAX - 1` slots would be needed.
    pub(super) fn insert(&mut self, loc: Loc) -> EntityId {
        let (index, generation) = if let Some(alloc) = self.round.clone() {
            self.take_in_round(&alloc)
        } else {
            self.len += 1;
            let index = self.take_vacant();
            (index, self.slots[index as usize].generation.wrapping_add(1))
        };
        let slot = &mut self.slots[index as usize];
        slot.generation = generation;
        slot.loc = loc;
        EntityId::from_raw(raw_key(index, generation))
    }

    /// A vacant slot of the world's table: the free list's first, else a new one.
    fn take_vacant(&mut self) -> u32 {
        if let Some(index) = self.free_head {
            let next = self.slots[index as usize].loc.row;
            self.free_head = (next != NO_FREE).then_some(next);
            return index;
        }
        let index = next_index(self.slots.len());
        self.slots.push(VACANT);
        index
    }

    /// The slot and generation of an entry added in a lane round, in its turn.
    fn take_in_round(&mut self, alloc: &Mutex<SlotAlloc>) -> (u32, u32) {
        soulshale_base::order::turn();
        let mut alloc = SlotAlloc::lock(alloc);
        let index = if let Some(index) = alloc.head {
            // A slot freed in the round links in the allocator; any other vacant slot still
            // has its link in this table.
            let next = match alloc.links.remove(&index) {
                Some(next) => next,
                None => self
                    .slots
                    .get(index as usize)
                    .map_or(NO_FREE, |s| s.loc.row),
            };
            alloc.head = (next != NO_FREE).then_some(next);
            index
        } else {
            let index = next_index(alloc.slots as usize);
            alloc.slots += 1;
            index
        };
        if self.slots.len() <= index as usize {
            self.slots.resize(index as usize + 1, VACANT);
        }
        let before = alloc
            .generations
            .get(&index)
            .copied()
            .unwrap_or(self.slots[index as usize].generation);
        let generation = before.wrapping_add(1);
        alloc.generations.insert(index, generation);
        alloc.added += 1;
        self.len += 1;
        (index, generation)
    }

    /// Removes `id`; returns where it was. Its id and all copies go stale.
    pub(super) fn remove(&mut self, id: EntityId) -> Option<Loc> {
        let loc = self.get(id)?;
        let index = id.raw().index();
        let slot = &mut self.slots[index as usize];
        // An even generation marks the slot vacant. A slot whose generation wraps around to 0
        // is retired instead of reused, so stale ids can never become valid again.
        slot.generation = slot.generation.wrapping_add(1);
        let generation = slot.generation;
        let reuse = generation != 0;
        self.len -= 1;
        match self.round.clone() {
            Some(alloc) => {
                soulshale_base::order::turn();
                let mut alloc = SlotAlloc::lock(&alloc);
                alloc.generations.insert(index, generation);
                alloc.removed += 1;
                if reuse {
                    let next = alloc.head.unwrap_or(NO_FREE);
                    alloc.links.insert(index, next);
                    alloc.head = Some(index);
                }
            }
            None if reuse => self.push_free(index),
            None => {}
        }
        Some(loc)
    }

    fn push_free(&mut self, index: u32) {
        if let Some(slot) = self.slots.get_mut(index as usize) {
            slot.loc.row = self.free_head.unwrap_or(NO_FREE);
            self.free_head = Some(index);
        }
    }

    /// Starts a lane round on the world's table: `lent` are the entities lent to lanes (they
    /// turn foreign here until [`Self::end_round`]). Returns the allocator the lanes share
    /// and a copy of the table for their [`Self::lane_copy`].
    pub(super) fn begin_round(
        &mut self,
        next_seq: u64,
        lent: impl IntoIterator<Item = EntityId>,
    ) -> (Arc<Mutex<SlotAlloc>>, Arc<[SlotCopy]>) {
        let copy: Arc<[SlotCopy]> = self.slots.iter().map(|&s| SlotCopy(s)).collect();
        for id in lent {
            let raw = id.raw();
            if let Some(slot) = self.slots.get_mut(raw.index() as usize)
                && slot.generation == raw.generation()
            {
                slot.generation ^= FOREIGN;
            }
        }
        let alloc = Arc::new(Mutex::new(SlotAlloc {
            head: self.free_head,
            links: FxHashMap::default(),
            generations: FxHashMap::default(),
            slots: u32::try_from(self.slots.len()).unwrap_or(u32::MAX),
            start_len: self.len,
            added: 0,
            removed: 0,
            next_seq,
        }));
        self.round = Some(Arc::clone(&alloc));
        (alloc, copy)
    }

    /// A lane's table from the world's at the start of the round: `local` gives the lane's
    /// partition and row of an entity, `None` for entities the lane does not see (they turn
    /// foreign).
    pub(super) fn lane_copy(
        world: &[SlotCopy],
        alloc: &Arc<Mutex<SlotAlloc>>,
        len: usize,
        local: impl Fn(EntityId, &Loc) -> Option<(u32, u32)>,
    ) -> Locator {
        let slots = world
            .iter()
            .zip(0u32..)
            .map(|(&SlotCopy(s), index)| {
                if s.generation & 1 == 0 {
                    return s;
                }
                let id = EntityId::from_raw(raw_key(index, s.generation));
                match local(id, &s.loc) {
                    Some((part, row)) => Slot {
                        generation: s.generation,
                        loc: Loc { part, row, ..s.loc },
                    },
                    None => Slot {
                        generation: s.generation ^ FOREIGN,
                        loc: s.loc,
                    },
                }
            })
            .collect();
        Locator {
            slots,
            free_head: None,
            len: u32::try_from(len).unwrap_or(u32::MAX),
            round: Some(Arc::clone(alloc)),
        }
    }

    /// Ends the round on the world's table: every slot taken or freed in the round gets its
    /// final generation and free-list link from the allocator. The slots of the entities the
    /// lanes hold come back with [`Self::adopt`] afterwards. Returns the next `tick_seq`.
    pub(super) fn end_round(&mut self) -> u64 {
        let Some(alloc) = self.round.take() else {
            return 0;
        };
        let alloc = SlotAlloc::lock(&alloc);
        if self.slots.len() < alloc.slots as usize {
            self.slots.resize(alloc.slots as usize, VACANT);
        }
        for (&index, &generation) in &alloc.generations {
            self.slots[index as usize].generation = generation;
        }
        for (&index, &next) in &alloc.links {
            self.slots[index as usize].loc.row = next;
        }
        self.free_head = alloc.head;
        self.len = (alloc.start_len + alloc.added).saturating_sub(alloc.removed);
        alloc.next_seq
    }

    /// Takes the slot of `id` from a lane's table, at `part` and `row` of the world.
    pub(super) fn adopt(&mut self, lane: &Locator, id: EntityId, part: u32, row: u32) {
        let index = id.raw().index() as usize;
        if let (Some(slot), Some(from)) = (self.slots.get_mut(index), lane.slot(id)) {
            *slot = Slot {
                generation: from.generation,
                loc: Loc {
                    part,
                    row,
                    ..from.loc
                },
            };
        }
    }

    /// The next `tick_seq` in a lane round, in its turn; `None` outside rounds.
    pub(super) fn take_seq(&self) -> Option<u64> {
        let alloc = self.round.as_ref()?;
        soulshale_base::order::turn();
        let mut alloc = SlotAlloc::lock(alloc);
        let seq = alloc.next_seq;
        alloc.next_seq += 1;
        Some(seq)
    }

    /// Frees spare capacity.
    pub(super) fn shrink_to_fit(&mut self) {
        self.slots.shrink_to_fit();
    }
}

/// A slot of the world's table at the start of a lane round, for the lanes' copies.
#[derive(Clone, Copy, Debug)]
pub(super) struct SlotCopy(Slot);

/// The index of a new slot at the end of a table `len` long.
///
/// # Panics
/// When the table is full.
fn next_index(len: usize) -> u32 {
    #[allow(
        clippy::expect_used,
        reason = "u32 rows: four billion live entries exceed any memory first"
    )]
    u32::try_from(len)
        .ok()
        .filter(|&i| i != NO_FREE)
        .expect("entity table full")
}

fn raw_key(index: u32, generation: u32) -> RawKey {
    #[allow(
        clippy::expect_used,
        reason = "occupied generations are odd, which `from_bits` always accepts"
    )]
    RawKey::from_bits((u64::from(generation) << 32) | u64::from(index)).expect("odd generation")
}
