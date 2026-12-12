//! The entity store: core columns in partitions, a locator from id to partition and row, the
//! tick order, the section index and the UUID index.
//!
//! **Partitions.** The rows of the entities live in partitions ([`CorePart`]). A world without
//! the tile mode's entity rule has exactly one partition, and everything behaves as one dense
//! store. The locator ([`Loc`]) names each entity's partition and row; ids stay stable when an
//! entity moves between partitions.

use soulshale_base::hash::{FxHashMap, FxHashSet};
use soulshale_base::{Aabb, Vec3};

use super::cells::cell_of;
use super::locator::Locator;
use super::sections::Subset;
use super::tick_order::{self, TickCursor, TickOrder};
use super::{
    CoreColumns, Dimensions, EntityFlags, EntityId, EntityMut, EntityRef, LevelChange, NO_SEQ,
    NewEntity, Pose, Removed, RowOrder, SectionIndex, class_of, section_of,
};
use crate::entity::KindSet;
use soulshale_data::entity::EntityTypeId;

/// Where an entity's data is: its partition, its row there, and its kind with its row in
/// the kind store (copies of the core columns, so a lookup by id needs no column read).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Loc {
    /// The partition.
    pub part: u32,
    /// The row in the partition's columns.
    pub row: u32,
    /// The row in the kind store (as [`CoreColumns::kind_row`]).
    pub kind_row: u32,
    /// The kind.
    pub kind: EntityTypeId,
}

/// One partition of the store: the core columns of its entities and their tick order.
#[derive(Debug, Default)]
pub struct CorePart {
    pub(super) core: CoreColumns,
    /// Slot in the tick order per row, [`tick_order::NONE`] while not ticking.
    pub(super) order_slot: Vec<u32>,
}

impl CorePart {
    /// The core columns of the partition, for sweeps. Change entities through
    /// [`EntityStore::get_mut`].
    #[inline]
    pub fn columns(&self) -> &CoreColumns {
        &self.core
    }

    fn shrink_to_fit(&mut self) {
        self.core.shrink_to_fit();
        self.order_slot.shrink_to_fit();
    }
}

/// All entities as one run of rows, for sweeps that index rows (the tracker): the columns of
/// a world with one partition, or a copy of all partitions' columns one after the other.
#[derive(Clone, Copy, Debug)]
pub struct FlatRows<'a> {
    /// The columns.
    pub core: &'a CoreColumns,
    store: &'a EntityStore,
}

impl FlatRows<'_> {
    /// The flat row of `id`.
    #[inline]
    pub fn row(&self, id: EntityId) -> Option<usize> {
        match &self.store.order {
            None => Some(self.store.loc(id)?.row as usize),
            Some(order) => Some(order.position(id)? as usize),
        }
    }

    /// The store the rows are of.
    #[inline]
    pub fn store(&self) -> &EntityStore {
        self.store
    }
}

/// Room for [`EntityStore::flat_rows`] of a world with several partitions.
#[derive(Debug, Default)]
pub struct FlatScratch {
    core: CoreColumns,
}

/// The entities of one world.
#[derive(Debug)]
pub struct EntityStore {
    pub(super) rows: Locator,
    /// Never empty: partition 0 always exists.
    pub(super) parts: Vec<CorePart>,
    pub(super) sections: SectionIndex,
    /// Entities added and removed since the last [`EntityStore::clear_changes`].
    pub(super) changes: Vec<LevelChange>,
    /// Chunks whose entities tick (Vanilla's `Visibility.TICKING`), set by the world: only
    /// entities in these chunks are in the tick order.
    pub(super) ticking_chunks: FxHashSet<(i32, i32)>,
    /// UUID → entity (`EntityLookup.byUuid`). With duplicate UUIDs it names one of them.
    pub(super) by_uuid: FxHashMap<u128, EntityId>,
    /// Entities whose UUID another live entity had when they were added (not in `by_uuid`).
    pub(super) duplicate_uuids: usize,
    /// The next `tick_seq`.
    pub(super) next_seq: u64,
    /// The tick order of all partitions.
    pub(super) tick_order: TickOrder,
    /// With the entities in cell partitions: the order of the rows of a store with one
    /// partition ([`RowOrder`]); `None` with one partition.
    pub(super) order: Option<Box<RowOrder>>,
    /// Cell (chunk x and z `>> CELL_SHIFT`) → its partition, while partitioned.
    pub(super) cells: FxHashMap<(i32, i32), u32>,
    /// What a runner of a lane round keeps aside ([`EntityStore::begin_lanes`]); `None`
    /// outside rounds.
    pub(super) round: Option<Box<super::lane::StoreRound>>,
}

/// Chunks per cell side as a shift: a cell is 4 × 4 chunks.
pub const CELL_SHIFT: i32 = 2;

impl Default for EntityStore {
    fn default() -> Self {
        EntityStore {
            rows: Locator::default(),
            parts: vec![CorePart::default()],
            sections: SectionIndex::default(),
            changes: Vec::new(),
            ticking_chunks: FxHashSet::default(),
            by_uuid: FxHashMap::default(),
            duplicate_uuids: 0,
            next_seq: 0,
            tick_order: TickOrder::default(),
            order: None,
            cells: FxHashMap::default(),
            round: None,
        }
    }
}

impl EntityStore {
    /// An empty store.
    pub fn new() -> EntityStore {
        EntityStore::default()
    }

    /// Gives back the room of removed entities (for a world nobody plays in).
    pub fn shrink_to_fit(&mut self) {
        for part in &mut self.parts {
            part.shrink_to_fit();
        }
        self.sections.shrink_to_fit();
        self.tick_order.shrink_to_fit();
        self.rows.shrink_to_fit();
        self.changes.shrink_to_fit();
        self.ticking_chunks.shrink_to_fit();
        self.by_uuid.shrink_to_fit();
    }

    /// Number of entities.
    #[inline]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether the store is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Whether `id` refers to a live entity. In a lane round, an entity another runner holds
    /// is an escape (like every lookup through [`Self::loc`]).
    #[inline]
    pub fn contains(&self, id: EntityId) -> bool {
        self.loc(id).is_some()
    }

    /// Whether this store has a row of `id` (in a round: its own entities and the players
    /// it reads), without an escape for an entity another runner holds: for splitting state
    /// by owner when a round starts, not for entity ticks.
    #[inline]
    pub fn has_row(&self, id: EntityId) -> bool {
        self.rows.get(id).is_some()
    }

    /// Where `id` lives; [`Loc::part`] indexes [`Self::parts`] (a runner of a lane round
    /// does not see the entities another runner holds).
    #[inline]
    pub fn loc(&self, id: EntityId) -> Option<Loc> {
        let loc = self.rows.get(id);
        if loc.is_none() {
            self.missed(id);
        }
        loc
    }

    /// The partitions; [`Loc::part`] indexes them.
    #[inline]
    pub fn parts(&self) -> &[CorePart] {
        &self.parts
    }

    /// The core columns of a world with one partition, for sweeps (`None` with several).
    /// Change entities through [`Self::get_mut`].
    #[inline]
    pub fn single_part(&self) -> Option<&CoreColumns> {
        match self.parts.as_slice() {
            [part] => Some(&part.core),
            _ => None,
        }
    }

    /// All entities as one run of rows ([`FlatRows`]); with several partitions their columns
    /// are copied into `scratch` one after the other.
    pub fn flat_rows<'a>(&'a self, scratch: &'a mut FlatScratch) -> FlatRows<'a> {
        let Some(order) = &self.order else {
            return FlatRows {
                core: &self.parts[0].core,
                store: self,
            };
        };
        let core = &mut scratch.core;
        core.clear();
        for &id in order.ids() {
            if let Some(loc) = self.loc(id)
                && let Some(part) = self.parts.get(loc.part as usize)
            {
                core.push_row_of(&part.core, loc.row as usize);
            }
        }
        FlatRows { core, store: self }
    }

    /// The ids of all entities in row order: the order the rows were added in, a removal
    /// moving the last row into its place (with several partitions: [`RowOrder`]).
    pub fn ids(&self) -> impl DoubleEndedIterator<Item = EntityId> + '_ {
        self.id_slice().iter().copied()
    }

    fn id_slice(&self) -> &[EntityId] {
        if self.in_lane_round() {
            // No runner of a round holds every entity.
            self.round_escape();
            return &[];
        }
        match &self.order {
            Some(order) => order.ids(),
            None => &self.parts[0].core.id,
        }
    }

    /// The entity in the last row ([`Self::ids`]).
    pub fn last_row(&self) -> Option<EntityId> {
        self.id_slice().last().copied()
    }

    /// The entity with `uuid` in the last row that has it ([`Self::ids`]).
    pub fn last_with_uuid(&self, uuid: u128) -> Option<EntityId> {
        self.id_slice()
            .iter()
            .rev()
            .copied()
            .find(|&id| self.get(id).is_some_and(|e| e.uuid() == uuid))
    }

    /// Whether the entities live in cell partitions (tile mode's entity rule).
    #[inline]
    pub fn is_partitioned(&self) -> bool {
        self.order.is_some() || self.in_lane_round()
    }

    /// The row order of a world with one partition ([`RowOrder`]); `None` with one partition.
    #[inline]
    pub fn row_order(&self) -> Option<&RowOrder> {
        if self.in_lane_round() {
            self.round_escape();
        }
        self.order.as_deref()
    }

    /// The entity with a UUID (`getEntity(UUID)`), through the index.
    #[inline]
    pub fn by_uuid(&self, uuid: u128) -> Option<EntityId> {
        if self.in_lane_round() {
            return self.round_uuid(uuid);
        }
        self.by_uuid.get(&uuid).copied()
    }

    /// The section index.
    #[inline]
    pub fn sections(&self) -> &SectionIndex {
        &self.sections
    }

    /// Read access to one entity.
    #[inline]
    pub fn get(&self, id: EntityId) -> Option<EntityRef<'_>> {
        let loc = self.loc(id)?;
        Some(EntityRef {
            core: &self.parts.get(loc.part as usize)?.core,
            row: loc.row as usize,
        })
    }

    /// Read access to one entity, with where it lives.
    #[inline]
    pub fn get_at(&self, id: EntityId) -> Option<(EntityRef<'_>, Loc)> {
        let loc = self.loc(id)?;
        Some((
            EntityRef {
                core: &self.parts.get(loc.part as usize)?.core,
                row: loc.row as usize,
            },
            loc,
        ))
    }

    /// Write access to one entity. In a lane round only to the entities the runner holds
    /// (another one, or a lane's copy of a player, counts as an escape).
    #[inline]
    pub fn get_mut(&mut self, id: EntityId) -> Option<EntityMut<'_>> {
        let loc = self.loc(id)?;
        if self.is_read_only(id, &loc) {
            self.round_escape();
            return None;
        }
        Some(EntityMut {
            store: self,
            part: loc.part as usize,
            row: loc.row as usize,
        })
    }

    /// The partition a new entity at `pos` goes into ([`Self::spawn_in`]): its cell's while
    /// partitioned (made if missing), else the only one.
    pub fn part_at(&mut self, pos: Vec3) -> u32 {
        if !self.is_partitioned() {
            return 0;
        }
        self.part_of_cell(cell_of(section_of(pos)))
    }

    /// The partition of a cell, made if missing (partition 0 is no cell's). In a lane round
    /// only the runner's cells have theirs (see `round_part_of_cell`).
    pub(super) fn part_of_cell(&mut self, cell: (i32, i32)) -> u32 {
        if let Some(part) = self.round_part_of_cell(cell) {
            return part;
        }
        let parts = &mut self.parts;
        *self.cells.entry(cell).or_insert_with(|| {
            parts.push(CorePart::default());
            u32::try_from(parts.len() - 1).unwrap_or(u32::MAX)
        })
    }

    /// Adds an entity and appends it to the tick order. `kind_row` gets the new id and returns
    /// the entity's row in its kind store (e.g. `|id| players.push(id, data)`). It goes into
    /// partition 0; see [`Self::spawn_in`].
    pub fn spawn(&mut self, new: NewEntity, kind_row: impl FnOnce(EntityId) -> u32) -> EntityId {
        self.spawn_in(0, new, kind_row)
    }

    /// [`Self::spawn`] into partition `part` (from [`Self::part_at`]; partition 0 if it does
    /// not exist).
    pub fn spawn_in(
        &mut self,
        part: u32,
        new: NewEntity,
        kind_row: impl FnOnce(EntityId) -> u32,
    ) -> EntityId {
        let part = if (part as usize) < self.parts.len() {
            part
        } else {
            0
        };
        self.player_change_escapes(new.kind);
        #[allow(
            clippy::expect_used,
            reason = "u32 rows: four billion live entries exceed any memory first"
        )]
        let row = u32::try_from(self.parts[part as usize].core.len()).expect("entity store full");
        let id = self.rows.insert(Loc {
            part,
            row,
            kind_row: 0,
            kind: new.kind,
        });
        self.row_push(id);
        let dims = Dimensions::of(new.kind);
        let section = section_of(new.pos);
        let aabb = dims.bounding_box(new.pos);
        // `addEntity`: it starts ticking if its section ticks.
        let ticking = self.ticking_chunks.contains(&(section.x, section.z));
        let seq = if ticking { self.take_seq() } else { NO_SEQ };
        let slot = if ticking {
            self.order_push(id)
        } else {
            tick_order::NONE
        };
        let part = &mut self.parts[part as usize];
        let core = &mut part.core;
        core.id.push(id);
        core.network_id.push(new.network_id);
        core.uuid.push(new.uuid);
        core.kind.push(new.kind);
        let kind_row = kind_row(id);
        core.kind_row.push(kind_row);
        self.rows.update(id, |loc| loc.kind_row = kind_row);
        core.pos.push(new.pos);
        core.old_pos.push(new.pos);
        core.velocity.push(new.velocity);
        core.rot.push(new.rot);
        core.dims.push(dims);
        core.aabb.push(aabb);
        core.flags.push(new.flags);
        core.pose.push(Pose::Standing);
        core.section.push(section);
        core.tick_seq.push(seq);
        part.order_slot.push(slot);
        let section_slot = self
            .sections
            .insert(section, class_of(new.kind), new.kind, id, aabb);
        part.core.section_slot.push(section_slot);
        self.index_uuid(id, new.uuid);
        self.changes.push(LevelChange::Entered(id));
        id
    }

    /// The next `tick_seq` (in a lane round from the round's allocator, in walk order).
    #[inline]
    fn take_seq(&mut self) -> u64 {
        if let Some(seq) = self.rows.take_seq() {
            return seq;
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        seq
    }

    /// Appends `id` to the row order while partitioned.
    fn row_push(&mut self, id: EntityId) {
        if !self.round_row_op(id, true)
            && let Some(order) = &mut self.order
        {
            order.push(id);
        }
    }

    /// Removes `id` from the row order while partitioned.
    fn row_remove(&mut self, id: EntityId) {
        if !self.round_row_op(id, false)
            && let Some(order) = &mut self.order
        {
            order.remove(id);
        }
    }

    /// Indexes `id` under `uuid` (`EntityLookup.add`): another live entity with the UUID keeps
    /// the entry and `id` counts as a duplicate.
    pub(super) fn index_uuid(&mut self, id: EntityId, uuid: u128) {
        if self.round_index_uuid(id, uuid) {
            return;
        }
        match self.by_uuid.entry(uuid) {
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(id);
            }
            std::collections::hash_map::Entry::Occupied(_) => self.duplicate_uuids += 1,
        }
    }

    /// Gives `id` another UUID (`Entity.setUUID` while loading a summoned entity's data).
    pub fn set_uuid(&mut self, id: EntityId, uuid: u128) {
        let Some(loc) = self.loc(id) else {
            return;
        };
        let Some(old) = self.get(id).map(|e| e.uuid()) else {
            return;
        };
        if old == uuid || loc.part as usize >= self.parts.len() {
            return;
        }
        self.unindex_uuid(id, old);
        self.parts[loc.part as usize].core.uuid[loc.row as usize] = uuid;
        self.index_uuid(id, uuid);
    }

    /// Removes an entity. The caller removes the returned kind row from its kind store and
    /// reports the entity that moved into that row with [`Self::set_kind_row`]. The removal is
    /// also logged for the tracker until [`Self::clear_changes`].
    pub fn despawn(&mut self, id: EntityId) -> Option<Removed> {
        let loc = self.loc(id)?;
        if self.player_change_escapes(loc.kind) {
            return None;
        }
        if self.is_read_only(id, &loc) {
            self.round_escape();
            return None;
        }
        self.rows.remove(id)?;
        self.row_remove(id);
        let row = loc.row as usize;
        let uuid = self.parts[loc.part as usize].core.uuid[row];
        self.unindex_uuid(id, uuid);
        let part = &mut self.parts[loc.part as usize];
        let core = &mut part.core;
        let removed = Removed {
            id,
            network_id: core.network_id[row],
            kind: core.kind[row],
            kind_row: core.kind_row[row],
            pos: core.pos[row],
        };
        self.sections
            .remove(core.section[row], class_of(removed.kind), id);
        let slot = part.order_slot[row];
        core.swap_remove(row);
        part.order_slot.swap_remove(row);
        if let Some(&moved) = core.id.get(row) {
            self.rows.update(moved, |l| l.row = loc.row);
        }
        self.order_remove(slot);
        self.changes.push(LevelChange::Left(removed));
        Some(removed)
    }

    /// Removes `id` from the UUID index once it left the columns; another entity with the
    /// same UUID takes its place.
    pub(super) fn unindex_uuid(&mut self, id: EntityId, uuid: u128) {
        if self.round_unindex_uuid(id, uuid) {
            return;
        }
        if self.by_uuid.get(&uuid) != Some(&id) {
            self.duplicate_uuids = self.duplicate_uuids.saturating_sub(1);
            return;
        }
        self.by_uuid.remove(&uuid);
        if self.duplicate_uuids > 0 {
            self.index_duplicate(id, uuid);
        }
    }

    /// Indexes another live entity with `uuid` than `id`, if there is one (rare: duplicates).
    #[cold]
    fn index_duplicate(&mut self, id: EntityId, uuid: u128) {
        let other = self
            .ids()
            .find(|&o| o != id && self.get(o).is_some_and(|e| e.uuid() == uuid));
        if let Some(other) = other {
            self.by_uuid.insert(uuid, other);
            self.duplicate_uuids -= 1;
        }
    }

    /// Records that the kind store moved `id` to `kind_row`.
    pub fn set_kind_row(&mut self, id: EntityId, kind_row: u32) {
        if let Some(loc) = self.loc(id)
            && let Some(part) = self.parts.get_mut(loc.part as usize)
        {
            self.rows.update(id, |l| l.kind_row = kind_row);
            part.core.kind_row[loc.row as usize] = kind_row;
        }
    }

    /// Entities added and removed since the last [`Self::clear_changes`], in the order it
    /// happened.
    #[inline]
    pub fn changes(&self) -> &[LevelChange] {
        &self.changes
    }

    /// Clears the change log; called after the tracker took the changes.
    pub fn clear_changes(&mut self) {
        self.changes.clear();
    }

    /// Clears the per-tick sync flags (`hasImpulse`, `hurtMarked`, dirty data, position sync) of
    /// all entities;
    /// called after the tracker ran and the updates were encoded.
    pub fn clear_sync_flags(&mut self) {
        let sync = EntityFlags::HAS_IMPULSE
            | EntityFlags::HURT_MARKED
            | EntityFlags::DATA_DIRTY
            | EntityFlags::POSITION_SYNC;
        for part in &mut self.parts {
            for flags in &mut part.core.flags {
                flags.set(sync, false);
            }
        }
    }

    /// Appends `id` to the tick order and returns its slot (in a lane round, a slot of the
    /// round's own entries).
    #[inline]
    pub(super) fn order_push(&mut self, id: EntityId) -> u32 {
        match self.round_order_push(id) {
            Some(slot) => slot,
            None => self.tick_order.push(id),
        }
    }

    /// Takes the entity in `slot` out of the tick order (no-op for [`tick_order::NONE`]).
    #[inline]
    pub(super) fn order_remove(&mut self, slot: u32) {
        if !self.round_order_remove(slot) {
            self.tick_order.remove(slot);
        }
    }

    /// Whether an entity is in the tick order.
    pub fn is_ticking(&self, id: EntityId) -> bool {
        self.loc(id).is_some_and(|loc| {
            self.parts
                .get(loc.part as usize)
                .is_some_and(|p| p.order_slot[loc.row as usize] != tick_order::NONE)
        })
    }

    /// Whether the entities of a chunk tick.
    pub fn is_chunk_ticking(&self, x: i32, z: i32) -> bool {
        self.ticking_chunks.contains(&(x, z))
    }

    /// Sets whether the entities of a chunk tick (`updateChunkStatus`): its entities start
    /// ticking at the end of the tick order, section by section from the bottom, or stop.
    pub fn set_chunk_ticking(&mut self, x: i32, z: i32, ticking: bool) {
        let changed = if ticking {
            self.ticking_chunks.insert((x, z))
        } else {
            self.ticking_chunks.remove(&(x, z))
        };
        if !changed {
            return;
        }
        let ids: Vec<EntityId> = self.sections.in_chunk(x, z).collect();
        for id in ids {
            if ticking {
                self.start_ticking(id);
            } else {
                self.stop_ticking(id);
            }
        }
    }

    /// Adds an entity back to the end of the tick order (e.g. when its chunk starts ticking).
    pub fn start_ticking(&mut self, id: EntityId) {
        let Some(loc) = self.loc(id) else {
            return;
        };
        let row = loc.row as usize;
        if self
            .parts
            .get(loc.part as usize)
            .is_none_or(|p| p.order_slot[row] != tick_order::NONE)
        {
            return;
        }
        let seq = self.take_seq();
        let slot = self.order_push(id);
        let part = &mut self.parts[loc.part as usize];
        part.order_slot[row] = slot;
        part.core.tick_seq[row] = seq;
    }

    /// Takes an entity out of the tick order. The others keep their order.
    pub fn stop_ticking(&mut self, id: EntityId) {
        if let Some(loc) = self.loc(id)
            && let Some(part) = self.parts.get_mut(loc.part as usize)
        {
            let row = loc.row as usize;
            let slot = std::mem::replace(&mut part.order_slot[row], tick_order::NONE);
            part.core.tick_seq[row] = NO_SEQ;
            self.order_remove(slot);
        }
    }

    /// Starts a walk over the tick order (Vanilla's `entityTickList.forEach`): entities added
    /// during the walk are not visited, removed ones are skipped. One walk at a time.
    pub fn tick_cursor(&mut self) -> TickCursor {
        let rows = &self.rows;
        let parts = &mut self.parts;
        self.tick_order.compact(|id, slot| {
            if let Some(loc) = rows.get(id)
                && let Some(s) = parts
                    .get_mut(loc.part as usize)
                    .and_then(|p| p.order_slot.get_mut(loc.row as usize))
            {
                *s = slot;
            }
        });
        TickCursor::new(self.tick_order.len())
    }

    /// The next entity of a walk started with [`Self::tick_cursor`].
    #[inline]
    pub fn next_to_tick(&self, cursor: &mut TickCursor) -> Option<EntityId> {
        cursor.next(&self.tick_order)
    }

    /// [`Self::next_to_tick`] with the entity's slot in the tick order: its position in the
    /// walk (`soulshale_base::order`).
    #[inline]
    pub fn next_to_tick_slot(&self, cursor: &mut TickCursor) -> Option<(u32, EntityId)> {
        cursor.next_slot(&self.tick_order)
    }

    /// The slot of `id` in the tick order; `None` while it does not tick. A walk visits an
    /// entity at a slot only while it still holds that slot.
    pub fn tick_slot(&self, id: EntityId) -> Option<u32> {
        let loc = self.loc(id)?;
        let slot = *self
            .parts
            .get(loc.part as usize)?
            .order_slot
            .get(loc.row as usize)?;
        (slot != tick_order::NONE).then_some(slot)
    }

    /// Calls `f` for every entity (or only every player) whose bounding box intersects `aabb`,
    /// in Vanilla's order (`EntitySectionStorage.getEntities`).
    pub fn for_each_in(&self, aabb: &Aabb, players_only: bool, f: impl FnMut(EntityId)) {
        let subset = if players_only {
            Subset::Players
        } else {
            Subset::All
        };
        self.for_each_in_subset(aabb, subset, f);
    }

    /// Whether the store holds any entity of a type in `kinds` (a few bit tests).
    #[inline]
    pub fn has_any_of(&self, kinds: &KindSet) -> bool {
        self.sections.any_of(kinds)
    }

    /// Like [`Self::for_each_in`] for the entities of the types in `kinds` (players too when
    /// the set has them): the order of [`Self::for_each_in`] without the other entities.
    pub fn for_each_of_kinds_in(&self, aabb: &Aabb, kinds: &KindSet, f: impl FnMut(EntityId)) {
        self.check_reach(aabb);
        self.sections.for_each_intersecting_of(aabb, kinds, f);
    }

    /// Like [`Self::for_each_in`] for every entity that is not a player: queries for other
    /// kinds (items a player picks up) skip the players of crowded sections.
    pub fn for_each_non_player_in(&self, aabb: &Aabb, f: impl FnMut(EntityId)) {
        self.for_each_in_subset(aabb, Subset::Others, f);
    }

    /// Calls `f` for every player whose position is within `range` blocks of `pos` on the X
    /// and Z axes, and for some farther ones (the caller measures), in no particular order,
    /// until `f` returns `true`. For questions about positions without an order, like the
    /// distance to the nearest player; not for bounding boxes, which reach past a position.
    pub fn players_around(&self, pos: Vec3, range: f64, f: impl FnMut(EntityId) -> bool) {
        self.sections.players_around(pos.x, pos.z, range, f);
    }

    fn for_each_in_subset(&self, aabb: &Aabb, subset: Subset, mut f: impl FnMut(EntityId)) {
        self.check_reach(aabb);
        if subset == Subset::All {
            self.sections.for_each_intersecting(aabb, f);
            return;
        }
        self.sections.for_each_near(aabb, subset, |id| {
            if let Some(e) = self.get(id)
                && e.aabb().intersects(aabb)
            {
                f(id);
            }
        });
    }
}
