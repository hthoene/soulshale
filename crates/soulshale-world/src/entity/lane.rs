//! Lane rounds of the entity store: [`EntityStore::begin_lanes`] moves the partitions of each
//! lane's cells into a store of its own, so that lanes tick their entities at the same time as
//! the world's store (the main lane) with the same code; [`EntityStore::end_lanes`] puts
//! everything back. The result is the serial walk's to the bit.
//!
//! - **Ids**: every runner adds and removes entries through one allocator in walk order
//!   ([`Locator`]), so the ids, `tick_seq`s and free lists are the serial walk's.
//! - **World-wide state** whose order matters (the UUID index, the row order, the appended
//!   tick order entries, the removal log) is logged by every runner, main included, with the
//!   unit that made each entry, and applied in walk order at the end
//!   ([`soulshale_base::order::merge_runs`]). The UUID index of the round's start is shared
//!   read-only; each runner sees its own changes on top.
//! - **Players** live in partition 0 (no cell's) between rounds. A round lends each player to
//!   the runner whose territory holds its cell: a lane gets its players' rows in a partition
//!   of its own and writes them back into their rows of partition 0 at the end, so the
//!   players keep their rows and order. Every runner reads the players it does not hold
//!   (a read-only copy in a lane; the main lane's rows of the lent players stay as they were
//!   at the start and are read-only); writing them is an escape, as is adding or removing a
//!   player in a round.
//! - **What a runner may not touch**: a lane sees its cells' entities and players; the main
//!   lane sees everything but the lanes' cells. A lookup, query, spawn or move beyond that is
//!   an *escape*: the planner's reach data missed a case. Escapes are counted
//!   ([`EntityStore::lane_escapes`]); the caller fails tests on them and falls back to serial
//!   rounds for the kinds involved.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use soulshale_base::hash::{FxHashMap, FxHashSet};
use soulshale_base::order::{Runs, merge_runs};
use soulshale_base::{Aabb, Vec3};
use soulshale_data::entity::ids;

use super::locator::{Locator, SlotAlloc, SlotCopy};
use super::store::Loc;
use super::store::{CELL_SHIFT, CorePart, EntityStore};
use super::tick_order::{self, TickOrder};
use super::{EntityId, LevelChange};

/// A change of the UUID index in a round: `Some` indexes the entity, `None` unindexes it.
type UuidOp = (u128, EntityId, bool);

/// A change of the row order in a round: an entity appended (`true`) or removed.
type RowOp = (EntityId, bool);

/// What one runner of a lane round keeps aside until the end of the round.
#[derive(Debug)]
pub(super) struct StoreRound {
    /// The UUID index at the start of the round, read by every runner.
    uuids: Arc<FxHashMap<u128, EntityId>>,
    /// This runner's changes of the index: an entity, or `None` for a removed entry.
    uuid_changes: FxHashMap<u128, Option<EntityId>>,
    uuid_ops: Vec<UuidOp>,
    uuid_runs: Runs,
    row_ops: Vec<RowOp>,
    row_runs: Runs,
    change_runs: Runs,
    /// Entities that started ticking in the round, at tick-order slots from `slot_base` on.
    appended: TickOrder,
    appended_runs: Runs,
    slot_base: u32,
    /// Tick-order slots below `slot_base` of entities that stopped ticking (a lane's; the
    /// main lane takes them out at once).
    untick: Vec<u32>,
    /// A lane's link to its world; `None` for the main lane.
    lane: Option<Box<LaneLink>>,
    /// Cells lent to lanes (the main lane's; empty for a lane, whose cells are its own).
    lent: FxHashSet<(i32, i32)>,
    /// The main lane's change log at the start (the round's changes follow it).
    changes_before: Vec<LevelChange>,
    /// The players lent to lanes (the main lane's: their rows in partition 0 are read-only
    /// in the round; empty for a lane).
    lent_players: FxHashSet<EntityId>,
    /// The players that moved since [`EntityStore::drain_moved_players`] last took them, with
    /// where they were before ([`super::EntityMut::set_pos`]).
    moved_players: Vec<(EntityId, Vec3)>,
    escapes: AtomicU32,
}

/// A lane's store's link to its world.
#[derive(Debug)]
struct LaneLink {
    /// The world's partition of each of the lane's cell partitions (the first ones).
    world_parts: Vec<u32>,
    /// The lane's partition with the players of its territory (moved from partition 0).
    own_players: u32,
    /// The lane's partition with the read-only copy of the other players.
    players: u32,
    /// The world's table at the start, until the lane makes its own copy
    /// ([`EntityStore::fill_lane_rows`]), and its number of entries.
    copy: Option<Arc<[SlotCopy]>>,
    len: usize,
    /// The lane's partition of each world partition (`u32::MAX`: not the lane's).
    local_of: Vec<u32>,
    alloc: Arc<Mutex<SlotAlloc>>,
    /// The section index's counts per type at the start.
    start_totals: Vec<u32>,
}

impl StoreRound {
    fn new(uuids: Arc<FxHashMap<u128, EntityId>>, slot_base: u32) -> StoreRound {
        StoreRound {
            uuids,
            uuid_changes: FxHashMap::default(),
            uuid_ops: Vec::new(),
            uuid_runs: Runs::default(),
            row_ops: Vec::new(),
            row_runs: Runs::default(),
            change_runs: Runs::default(),
            appended: TickOrder::default(),
            appended_runs: Runs::default(),
            slot_base,
            untick: Vec::new(),
            lane: None,
            lent: FxHashSet::default(),
            changes_before: Vec::new(),
            lent_players: FxHashSet::default(),
            moved_players: Vec::new(),
            escapes: AtomicU32::new(0),
        }
    }

    /// Counts an escape.
    #[cold]
    fn escape(&self) {
        soulshale_base::order::escape("an entity lookup, query or move beyond the runner's");
        self.escapes.fetch_add(1, Ordering::Relaxed);
    }
}

impl EntityStore {
    /// Starts a lane round: one store per lane with the partitions of its cells (made if
    /// missing) and a read-only copy of the players, and this store as the main lane with
    /// everything else. Each lane's store needs [`Self::fill_lane_rows`] (on its own thread)
    /// before its first use. Until [`Self::end_lanes`] the stores keep their changes of
    /// world-wide state aside; mark the end of every unit with [`Self::mark_unit`]. `None`
    /// (and nothing changes) unless the store is partitioned and the lanes have cells and
    /// share none.
    pub fn begin_lanes(&mut self, lanes: &[Vec<(i32, i32)>]) -> Option<Vec<EntityStore>> {
        if self.order.is_none() || self.round.is_some() {
            return None;
        }
        let mut lent = FxHashSet::default();
        for lane in lanes {
            if lane.is_empty() || !lane.iter().all(|&cell| lent.insert(cell)) {
                return None;
            }
        }
        // Per lane: its cells with their world partitions.
        let cells: Vec<Vec<((i32, i32), u32)>> = lanes
            .iter()
            .map(|lane| {
                lane.iter()
                    .map(|&cell| (cell, self.part_of_cell(cell)))
                    .collect()
            })
            .collect();
        let lent_ids: Vec<EntityId> = cells
            .iter()
            .flatten()
            .flat_map(|&(_, p)| self.parts[p as usize].core.id.iter().copied())
            .collect();
        let (alloc, copy) = self.rows.begin_round(self.next_seq, lent_ids);
        let owners = self.player_owners(lanes);
        let uuids = Arc::new(std::mem::take(&mut self.by_uuid));
        let slot_base = u32::try_from(self.tick_order.len()).unwrap_or(u32::MAX);
        let mut stores = Vec::with_capacity(lanes.len());
        for (lane, mine) in cells.into_iter().enumerate() {
            let players = self.split_players(&owners, lane);
            stores.push(self.lend_lane(&mine, players, &uuids, &alloc, &copy, slot_base));
        }
        let mut round = StoreRound::new(uuids, slot_base);
        round.lent = lent;
        round.changes_before = std::mem::take(&mut self.changes);
        round.lent_players = owners
            .iter()
            .filter(|&&(_, _, lane)| lane.is_some())
            .map(|&(id, _, _)| id)
            .collect();
        self.round = Some(Box::new(round));
        Some(stores)
    }

    /// The players of partition 0 in row order: each with its row and the lane whose cells
    /// hold it (`None`: the main lane's).
    fn player_owners(&self, lanes: &[Vec<(i32, i32)>]) -> Vec<(EntityId, usize, Option<usize>)> {
        let lane_of: FxHashMap<(i32, i32), usize> = lanes
            .iter()
            .enumerate()
            .flat_map(|(lane, cells)| cells.iter().map(move |&cell| (cell, lane)))
            .collect();
        let core = &self.parts[0].core;
        (0..core.len())
            .filter(|&row| core.kind[row] == ids::PLAYER)
            .map(|row| {
                let cell = super::cells::cell_of(core.section[row]);
                (core.id[row], row, lane_of.get(&cell).copied())
            })
            .collect()
    }

    /// Lane `lane`'s players: its own (rows moved out of partition 0, their kind rows
    /// counting from 0 in row order, as the caller lends their kind data) and a read-only copy
    /// of every other player.
    fn split_players(
        &self,
        owners: &[(EntityId, usize, Option<usize>)],
        lane: usize,
    ) -> (CorePart, CorePart) {
        let part = &self.parts[0];
        let (mut own, mut others) = (CorePart::default(), CorePart::default());
        for &(_, row, owner) in owners {
            let to = if owner == Some(lane) {
                &mut own
            } else {
                &mut others
            };
            to.core.push_row_of(&part.core, row);
            to.order_slot.push(part.order_slot[row]);
        }
        for (row, kind_row) in own.core.kind_row.iter_mut().zip(0u32..) {
            *row = kind_row;
        }
        (own, others)
    }

    /// The store of one lane: its cells' partitions, sections and ticking chunks.
    fn lend_lane(
        &mut self,
        cells: &[((i32, i32), u32)],
        (own, others): (CorePart, CorePart),
        uuids: &Arc<FxHashMap<u128, EntityId>>,
        alloc: &Arc<Mutex<SlotAlloc>>,
        copy: &Arc<[SlotCopy]>,
        slot_base: u32,
    ) -> EntityStore {
        let mut lane = EntityStore {
            parts: Vec::new(),
            sections: self.sections.lane_index(),
            ..EntityStore::default()
        };
        let mut world_parts = Vec::new();
        let mut local_of = vec![u32::MAX; self.parts.len()];
        for &(cell, p) in cells {
            let local = u32::try_from(lane.parts.len()).unwrap_or(u32::MAX);
            lane.parts.push(std::mem::take(&mut self.parts[p as usize]));
            lane.cells.insert(cell, local);
            world_parts.push(p);
            local_of[p as usize] = local;
            self.drain_cell(cell, &mut lane);
        }
        let own_players = u32::try_from(lane.parts.len()).unwrap_or(u32::MAX);
        lane.parts.push(own);
        let players_part = u32::try_from(lane.parts.len()).unwrap_or(u32::MAX);
        lane.parts.push(others);
        let start_totals = lane.sections.totals().to_vec();
        let mut round = StoreRound::new(Arc::clone(uuids), slot_base);
        round.lane = Some(Box::new(LaneLink {
            world_parts,
            own_players,
            players: players_part,
            copy: Some(Arc::clone(copy)),
            len: self.rows.len(),
            local_of,
            alloc: Arc::clone(alloc),
            start_totals,
        }));
        lane.duplicate_uuids = self.duplicate_uuids;
        lane.round = Some(Box::new(round));
        lane
    }

    /// Moves the sections and the ticking chunks of `cell` into `lane`.
    fn drain_cell(&mut self, (cx, cz): (i32, i32), lane: &mut EntityStore) {
        let side = 1 << CELL_SHIFT;
        for x in (cx << CELL_SHIFT)..(cx << CELL_SHIFT) + side {
            for z in (cz << CELL_SHIFT)..(cz << CELL_SHIFT) + side {
                self.sections.drain_chunk(x, z, &mut lane.sections);
                if self.ticking_chunks.contains(&(x, z)) {
                    lane.ticking_chunks.insert((x, z));
                }
            }
        }
    }

    /// Makes a lane's slot table from the world's at the start of the round (on the lane's
    /// thread, before its first lookup): its entities in its partitions, its players in
    /// theirs, the other players in their copy, every other entity foreign.
    pub fn fill_lane_rows(&mut self) {
        let Some(link) = self.round.as_mut().and_then(|r| r.lane.as_mut()) else {
            return;
        };
        let Some(copy) = link.copy.take() else {
            return;
        };
        // The players: where each is in the lane, and its kind row there (the lane's own
        // count from 0; the copy keeps the world's, the lane has no data for them).
        let players: FxHashMap<EntityId, (u32, u32, u32)> = [link.own_players, link.players]
            .into_iter()
            .flat_map(|part| {
                let core = &self.parts[part as usize].core;
                core.id
                    .iter()
                    .zip(&core.kind_row)
                    .zip(0u32..)
                    .map(move |((&id, &kind_row), row)| (id, (part, row, kind_row)))
            })
            .collect();
        let local_of = &link.local_of;
        self.rows = Locator::lane_copy(&copy, &link.alloc, link.len, |id, loc| {
            if let Some(&(part, row, kind_row)) = players.get(&id) {
                return Some(Loc {
                    part,
                    row,
                    kind_row,
                    ..*loc
                });
            }
            let local = *local_of.get(loc.part as usize)?;
            (local != u32::MAX).then_some(Loc {
                part: local,
                ..*loc
            })
        });
    }

    /// The unit at `position` of the round ended: the logs note what it added.
    pub fn mark_unit(&mut self, position: u64) {
        if let Some(round) = &mut self.round {
            round.uuid_runs.mark(position, round.uuid_ops.len());
            round.row_runs.mark(position, round.row_ops.len());
            round.change_runs.mark(position, self.changes.len());
            round.appended_runs.mark(position, round.appended.len());
        }
    }

    /// Escapes so far in this round (lookups, queries, spawns and moves beyond what the
    /// runner holds).
    pub fn lane_escapes(&self) -> u32 {
        self.round
            .as_ref()
            .map_or(0, |r| r.escapes.load(Ordering::Relaxed))
    }

    /// A lane's world partition of each of its cell partitions (the first ones; its players'
    /// partitions follow); empty for the main lane and outside rounds.
    pub fn lane_world_parts(&self) -> &[u32] {
        self.round
            .as_ref()
            .and_then(|r| r.lane.as_ref())
            .map_or(&[], |l| &l.world_parts)
    }

    /// A lane's partition with the players of its territory and their ids in row order (their
    /// kind rows count from 0 in this order); `None` for the main lane and outside rounds.
    pub fn lane_players(&self) -> Option<(u32, &[EntityId])> {
        let link = self.round.as_ref()?.lane.as_ref()?;
        let part = self.parts.get(link.own_players as usize)?;
        Some((link.own_players, &part.core.id))
    }

    /// Whether the runner holds `id` (may change it): every entity it finds outside rounds; in
    /// a round not the players it only reads (see [`Self::is_read_only`]).
    #[inline]
    pub fn holds(&self, id: EntityId) -> bool {
        self.round.is_none() || self.loc(id).is_some_and(|loc| !self.is_read_only(id, &loc))
    }

    /// Whether `id` is a player the main lane lent to a lane in this round.
    pub fn is_lent_player(&self, id: EntityId) -> bool {
        self.round
            .as_ref()
            .is_some_and(|r| r.lent_players.contains(&id))
    }

    /// Counts an escape the caller found (a lookup in state only the main lane holds); a
    /// no-op outside rounds.
    #[cold]
    pub fn lane_escape(&self) {
        self.round_escape();
    }

    /// Whether a lane round runs on this store (the main lane's or a lane's).
    #[inline]
    pub fn in_lane_round(&self) -> bool {
        self.round.is_some()
    }

    /// Ends the round: the lanes' partitions and sections come back, then every change of
    /// world-wide state, the main lane's and the lanes', is applied in walk order. Returns
    /// the escapes of all runners.
    pub fn end_lanes(&mut self, lanes: Vec<EntityStore>) -> u32 {
        let Some(round) = self.round.take() else {
            return 0;
        };
        let StoreRound {
            uuids,
            uuid_changes: _,
            uuid_ops,
            uuid_runs,
            row_ops,
            row_runs,
            change_runs,
            appended,
            appended_runs,
            slot_base,
            untick: _,
            lane: _,
            lent: _,
            changes_before,
            lent_players: _,
            moved_players: _,
            escapes,
        } = *round;
        let mut escapes = escapes.into_inner();
        self.next_seq = self.rows.end_round();
        let mut uuid_lists = vec![(uuid_ops, uuid_runs)];
        let mut row_lists = vec![(row_ops, row_runs)];
        let mut change_lists = vec![(std::mem::take(&mut self.changes), change_runs)];
        let mut appended_lists = vec![(appended.into_slots(), appended_runs)];
        for lane in lanes {
            let back = self.take_back(lane);
            escapes += back.escapes;
            uuid_lists.push(back.uuids);
            row_lists.push(back.rows);
            change_lists.push(back.changes);
            appended_lists.push(back.appended);
        }
        self.by_uuid = Arc::try_unwrap(uuids).unwrap_or_else(|shared| (*shared).clone());
        let mut merged = Vec::new();
        merge(&mut merged, uuid_lists);
        for (uuid, id, add) in merged {
            if add {
                self.index_uuid(id, uuid);
            } else {
                self.unindex_uuid(id, uuid);
            }
        }
        let mut merged = Vec::new();
        merge(&mut merged, row_lists);
        if let Some(order) = &mut self.order {
            for (id, add) in merged {
                if add {
                    order.push(id);
                } else {
                    order.remove(id);
                }
            }
        }
        self.changes = changes_before;
        merge(&mut self.changes, change_lists);
        let mut merged = Vec::new();
        merge(&mut merged, appended_lists);
        self.append_ticking(merged.into_iter().flatten(), slot_base);
        escapes
    }

    /// Puts one lane back: its partitions and slots, its sections, and the tick-order slots
    /// it took out of the world's order. Returns its logs.
    fn take_back(&mut self, lane: EntityStore) -> LaneLogs {
        let EntityStore {
            rows,
            parts,
            sections,
            changes,
            ticking_chunks: _,
            by_uuid: _,
            duplicate_uuids: _,
            next_seq: _,
            tick_order: _,
            order: _,
            cells: _,
            round,
        } = lane;
        let Some(round) = round else {
            return LaneLogs::default();
        };
        let StoreRound {
            uuids: _,
            uuid_changes: _,
            uuid_ops,
            uuid_runs,
            row_ops,
            row_runs,
            change_runs,
            appended,
            appended_runs,
            slot_base: _,
            untick,
            lane: link,
            lent: _,
            changes_before: _,
            lent_players: _,
            moved_players: _,
            escapes,
        } = *round;
        let mut escapes = escapes.into_inner();
        let Some(link) = link else {
            return LaneLogs::default();
        };
        // The cell partitions first (`world_parts` drives the zip, so the partition after them
        // stays in `parts`), then the lane's players'.
        let mut parts = parts.into_iter();
        for (&p, part) in link.world_parts.iter().zip(parts.by_ref()) {
            for (row, &id) in (0u32..).zip(&part.core.id) {
                self.rows.adopt(&rows, id, p, row);
            }
            self.parts[p as usize] = part;
        }
        if let Some(own) = parts.next() {
            escapes += self.put_players_back(&own);
        }
        self.sections.absorb(sections, &link.start_totals);
        for slot in untick {
            self.tick_order.remove(slot);
        }
        LaneLogs {
            escapes,
            uuids: (uuid_ops, uuid_runs),
            rows: (row_ops, row_runs),
            changes: (changes, change_runs),
            appended: (appended.into_slots(), appended_runs),
        }
    }

    /// Writes the rows of a lane's players back into their rows of partition 0 (keeping the
    /// world's kind rows). Returns the escapes: players that have no row there.
    fn put_players_back(&mut self, own: &CorePart) -> u32 {
        let mut escapes = 0;
        for (row, &id) in own.core.id.iter().enumerate() {
            match self.rows.get(id) {
                Some(loc) if loc.part == 0 && loc.kind == ids::PLAYER => {
                    let to = &mut self.parts[0];
                    to.core.set_row_of(loc.row as usize, &own.core, row);
                    to.order_slot[loc.row as usize] = own.order_slot[row];
                }
                _ => {
                    soulshale_base::order::escape("a player without its row");
                    escapes += 1;
                }
            }
        }
        escapes
    }

    /// Appends the entities that started ticking in the round to the tick order, in walk
    /// order, and moves their slots from the round's to the world's.
    fn append_ticking(&mut self, ids: impl Iterator<Item = EntityId>, slot_base: u32) {
        for id in ids {
            let Some(loc) = self.rows.get(id) else {
                continue;
            };
            let Some(slot) = self
                .parts
                .get_mut(loc.part as usize)
                .and_then(|p| p.order_slot.get_mut(loc.row as usize))
            else {
                continue;
            };
            if *slot != tick_order::NONE && *slot >= slot_base {
                *slot = self.tick_order.push(id);
            }
        }
    }

    // ---- The store's operations during a round ----

    /// The location of a lookup that missed: an entity another runner holds counts as an
    /// escape.
    #[cold]
    pub(super) fn missed(&self, id: EntityId) {
        if let Some(round) = &self.round
            && self.rows.is_foreign(id)
        {
            round.escape();
        }
    }

    /// The entity with `uuid` in a round's UUID index: this runner's changes over the index at
    /// the start. Outside rounds the index has none.
    #[inline]
    pub(super) fn round_uuid(&self, uuid: u128) -> Option<EntityId> {
        let round = self.round.as_ref()?;
        match round.uuid_changes.get(&uuid) {
            Some(&change) => change,
            None => round.uuids.get(&uuid).copied(),
        }
    }

    /// Indexes `id` under `uuid` in a round; `false` outside rounds. Another entity with the
    /// same UUID needs the world's index (an escape).
    pub(super) fn round_index_uuid(&mut self, id: EntityId, uuid: u128) -> bool {
        let had = self.round_uuid(uuid);
        let Some(round) = &mut self.round else {
            return false;
        };
        if had.is_some() {
            round.escape();
        } else {
            round.uuid_changes.insert(uuid, Some(id));
        }
        round.uuid_ops.push((uuid, id, true));
        true
    }

    /// Unindexes `id` from `uuid` in a round; `false` outside rounds. Duplicate UUIDs need
    /// the world's index (an escape).
    pub(super) fn round_unindex_uuid(&mut self, id: EntityId, uuid: u128) -> bool {
        let had = self.round_uuid(uuid);
        let duplicates = self.duplicate_uuids > 0;
        let Some(round) = &mut self.round else {
            return false;
        };
        if had == Some(id) && !duplicates {
            round.uuid_changes.insert(uuid, None);
        } else {
            round.escape();
        }
        round.uuid_ops.push((uuid, id, false));
        true
    }

    /// Notes a change of the row order in a round; `false` outside rounds.
    pub(super) fn round_row_op(&mut self, id: EntityId, add: bool) -> bool {
        match &mut self.round {
            Some(round) => {
                round.row_ops.push((id, add));
                true
            }
            None => false,
        }
    }

    /// Appends `id` to the round's tick-order entries; `None` outside rounds.
    pub(super) fn round_order_push(&mut self, id: EntityId) -> Option<u32> {
        let round = self.round.as_mut()?;
        Some(round.appended.push(id).saturating_add(round.slot_base))
    }

    /// Takes `slot` out of the tick order in a round; `false` outside rounds. The world's
    /// slots go at once in the main lane and at the end of the round in a lane.
    pub(super) fn round_order_remove(&mut self, slot: u32) -> bool {
        let Some(round) = &mut self.round else {
            return false;
        };
        match slot {
            tick_order::NONE => {}
            s if s >= round.slot_base => round.appended.remove(s - round.slot_base),
            s if round.lane.is_some() => round.untick.push(s),
            s => self.tick_order.remove(s),
        }
        true
    }

    /// The partition of `cell` in a round, `None` outside rounds: a lane's own cells, or the
    /// main lane's cells that are not lent. Any other cell is an escape and gets partition 0
    /// (a lane's first cell's, the main lane's own): the next barrier moves its entity home.
    pub(super) fn round_part_of_cell(&mut self, cell: (i32, i32)) -> Option<u32> {
        let round = self.round.as_ref()?;
        let own = if round.lane.is_some() {
            self.cells.get(&cell).copied()
        } else if round.lent.contains(&cell) {
            None
        } else {
            return None;
        };
        if own.is_none() {
            round.escape();
        }
        Some(own.unwrap_or(0))
    }

    /// Checks in a round that a query around `aabb` (with the section index's margins) stays
    /// in what the runner holds; an escape otherwise.
    #[inline]
    pub(super) fn check_reach(&self, aabb: &Aabb) {
        if let Some(round) = &self.round {
            self.check_reach_in(round, aabb);
        }
    }

    #[cold]
    fn check_reach_in(&self, round: &StoreRound, aabb: &Aabb) {
        let cell = |v: f64| (soulshale_base::math::floor(v) >> 4) >> CELL_SHIFT;
        let (min_x, max_x) = (cell(aabb.min_x - 2.0), cell(aabb.max_x + 2.0));
        let (min_z, max_z) = (cell(aabb.min_z - 2.0), cell(aabb.max_z + 2.0));
        for x in min_x..=max_x {
            for z in min_z..=max_z {
                if !self.holds_cell(round, (x, z)) {
                    round.escape();
                    return;
                }
            }
        }
    }

    /// Checks in a round that an entity moving into `section`'s cell stays in what the
    /// runner holds.
    #[inline]
    pub(super) fn check_move(&self, cell: (i32, i32)) {
        if let Some(round) = &self.round
            && !self.holds_cell(round, cell)
        {
            round.escape();
        }
    }

    fn holds_cell(&self, round: &StoreRound, cell: (i32, i32)) -> bool {
        if round.lane.is_some() {
            self.cells.contains_key(&cell)
        } else {
            !round.lent.contains(&cell)
        }
    }

    /// Counts an escape of a read the round cannot answer (a sweep over all entities).
    #[cold]
    pub(super) fn round_escape(&self) {
        if let Some(round) = &self.round {
            round.escape();
        }
    }

    /// Whether the runner of a round may only read `id` at `loc`: a lane's copy of the players
    /// it does not hold, the main lane's rows of the players it lent.
    #[inline]
    pub(super) fn is_read_only(&self, id: EntityId, loc: &super::Loc) -> bool {
        match &self.round {
            None => false,
            Some(round) => match &round.lane {
                Some(link) => link.players == loc.part,
                None => loc.part == 0 && round.lent_players.contains(&id),
            },
        }
    }

    /// Counts an escape for adding or removing a player in a round (the players are fixed for
    /// a round: lanes hold their rows); `true` if it is one.
    #[inline]
    /// Notes in a round that player `id` moves away from `from`.
    #[cold]
    pub(super) fn player_moves(&mut self, id: EntityId, from: Vec3) {
        if let Some(round) = &mut self.round {
            round.moved_players.push((id, from));
        }
    }

    /// Calls `f` with every player that moved in this round since the last call, in the
    /// order of their moves: where it was before the move and where it is now.
    pub fn drain_moved_players(&mut self, mut f: impl FnMut(EntityId, Vec3, Vec3)) {
        let Some(round) = &mut self.round else {
            return;
        };
        if round.moved_players.is_empty() {
            return;
        }
        let mut moved = std::mem::take(&mut round.moved_players);
        for &(id, from) in &moved {
            if let Some(to) = self.get(id).map(|e| e.pos()) {
                f(id, from, to);
            }
        }
        moved.clear();
        if let Some(round) = &mut self.round {
            round.moved_players = moved;
        }
    }

    pub(super) fn player_change_escapes(&self, kind: soulshale_data::entity::EntityTypeId) -> bool {
        if kind == ids::PLAYER && self.round.is_some() {
            self.round_escape();
            return true;
        }
        false
    }
}

/// One runner's logs at the end of a round, with their runs.
#[derive(Default)]
struct LaneLogs {
    escapes: u32,
    uuids: (Vec<UuidOp>, Runs),
    rows: (Vec<RowOp>, Runs),
    changes: (Vec<LevelChange>, Runs),
    appended: (Vec<Option<EntityId>>, Runs),
}

/// [`merge_runs`] over runners' logs.
fn merge<T>(out: &mut Vec<T>, logs: Vec<(Vec<T>, Runs)>) {
    let (lists, runs): (Vec<Vec<T>>, Vec<Runs>) = logs.into_iter().unzip();
    merge_runs(out, lists.into_iter().zip(&runs).collect());
}

#[cfg(test)]
mod tests;
