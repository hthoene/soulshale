//! The planner of a lane round: which units of the walk may tick apart from the rest.
//!
//! Every entity's tick reaches the cells (4 × 4 chunks) its reach box ([`super::reach`])
//! touches; union-find merges those cells into components. The cells at both ends of every
//! link of a tick ([`LaneLink`]: owners, targets, trading partners, open containers) and of a
//! mob and every player that might cross one of its despawn ranges ([`super::boundary`]) are
//! merged too, and the cells of an entity whose tick reads the POI with the cells holding POI
//! within its POI reach. A component joins the main lane (node [`MAIN`]) when it holds an
//! entity of a main-only type, one linked through state only the main lane holds (NPCs,
//! plugin goals) or to something of another world, a section with a block whose reaction
//! reaches beyond it (redstone, portals, TNT) or a cell near a raid. Every other component
//! may become a lane's territory: its cells' entities, players, chunks and POI.

use soulshale_base::hash::{FxHashMap, FxHashSet};
use soulshale_base::{ChunkPos, Vec3};
use soulshale_data::entity::ids;
use soulshale_game::entities::{Entities, LaneLink};
use soulshale_game::level::{LanePlan, Level};
use soulshale_game::mob::MobSettings;
use soulshale_world::entity::{CELL_SHIFT, EntityId};

use super::boundary::Boundary;
use super::reach::REACH;

/// The node of the main lane.
const MAIN: u32 = 0;

/// The reach beyond which no round runs this tick (a very fast entity would claim too much).
const MAX_REACH: f64 = 256.0;

/// How far from its center a raid finds the entities it concerns (`Raids.getNearbyRaid` with
/// `VALID_RAID_RADIUS_SQR`).
const RAID_RADIUS: f64 = 96.0;

/// One unit of a round: a root of the walk at its tick-order slot (its position).
#[derive(Clone, Copy, Debug)]
pub(super) struct Unit {
    pub(super) position: u64,
    pub(super) root: EntityId,
}

/// What the planner found: the units in walk order with their component, and the components
/// that may tick apart.
#[derive(Debug, Default)]
pub(super) struct Plan {
    /// Every unit in walk order with its component (0: the main lane).
    units: Vec<(Unit, u32)>,
    /// The components from 1 on: their cells and number of units.
    components: Vec<Component>,
    /// Whether each lane also reads the chunks around its own (a forced plan: its ends sit
    /// right at the border, whose chunks the planner's lanes never need).
    read_ring: bool,
}

#[derive(Debug, Default)]
struct Component {
    cells: Vec<(i32, i32)>,
    units: usize,
}

/// The round as split over its runners.
#[derive(Debug)]
pub(super) struct Split {
    /// One per lane (runner 1 on).
    pub(super) lanes: Vec<LanePlan>,
    /// Per runner (0: the main lane) its units in walk order.
    pub(super) units: Vec<Vec<Unit>>,
}

/// Union-find over cells; node [`MAIN`] is the main lane and stays the root of its set.
#[derive(Debug)]
struct Cells {
    index: FxHashMap<(i32, i32), u32>,
    parent: Vec<u32>,
    cell: Vec<(i32, i32)>,
}

impl Cells {
    fn new() -> Cells {
        Cells {
            index: FxHashMap::default(),
            parent: vec![MAIN],
            cell: vec![(i32::MIN, i32::MIN)],
        }
    }

    fn node(&mut self, cell: (i32, i32)) -> u32 {
        let next = u32::try_from(self.parent.len()).unwrap_or(MAIN);
        let node = *self.index.entry(cell).or_insert(next);
        if node == next {
            self.parent.push(next);
            self.cell.push(cell);
        }
        node
    }

    fn find(&mut self, mut node: u32) -> u32 {
        while self.parent[node as usize] != node {
            let grand = self.parent[self.parent[node as usize] as usize];
            self.parent[node as usize] = grand;
            node = grand;
        }
        node
    }

    /// Merges two sets; the smaller root wins, so [`MAIN`] stays a root.
    fn union(&mut self, a: u32, b: u32) {
        let (a, b) = (self.find(a), self.find(b));
        match a.cmp(&b) {
            std::cmp::Ordering::Less => self.parent[b as usize] = a,
            std::cmp::Ordering::Greater => self.parent[a as usize] = b,
            std::cmp::Ordering::Equal => {}
        }
    }
}

/// The cell of a block position.
pub(super) fn cell_at(x: f64, z: f64) -> (i32, i32) {
    (
        (x.floor() as i32 >> 4) >> CELL_SHIFT,
        (z.floor() as i32 >> 4) >> CELL_SHIFT,
    )
}

/// Plans a round over the level's entity walk with the mob `settings`; `None` when fewer than
/// `min_units` units could tick apart from the main lane or an entity reaches too far.
pub(super) fn plan(level: &mut Level, settings: MobSettings, min_units: usize) -> Option<Plan> {
    let mut cursor = level.entities.store.tick_cursor();
    let ents = &level.entities;
    let dimension = level.chunks.info().dimension.as_str();
    let mut cells = Cells::new();
    let poi_cells: FxHashSet<(i32, i32)> = ents
        .poi
        .chunks_with_poi()
        .map(|c| (c.x >> CELL_SHIFT, c.z >> CELL_SHIFT))
        .collect();
    for center in ents.raids.centers() {
        let (x, z) = (f64::from(center.x), f64::from(center.z));
        let (x0, z0) = cell_at(x - RAID_RADIUS, z - RAID_RADIUS);
        let (x1, z1) = cell_at(x + RAID_RADIUS, z + RAID_RADIUS);
        for cx in x0..=x1 {
            for cz in z0..=z1 {
                let node = cells.node((cx, cz));
                cells.union(node, MAIN);
            }
        }
    }
    let mut linked = FxHashSet::default();
    ents.linked_entities(&mut linked);
    let mut links = Vec::new();
    let mut units = Vec::new();
    let mut mobs = Vec::new();
    let mut pearls = Vec::new();
    while let Some((slot, id)) = ents.store.next_to_tick_slot(&mut cursor) {
        let Some(e) = ents.store.get(id) else {
            continue;
        };
        let Some(home) = ents.store.cell_of(id) else {
            continue;
        };
        let (kind, pos, velocity) = (e.kind(), e.pos(), e.velocity());
        let node = cells.node(home);
        let mob = ents.mob(id);
        let reach = REACH.blocks(kind, mob.map(|m| m.attrs.follow_range)) + speed(velocity);
        if reach > MAX_REACH {
            return None;
        }
        let (x0, z0) = cell_at(pos.x - reach, pos.z - reach);
        let (x1, z1) = cell_at(pos.x + reach, pos.z + reach);
        for x in x0..=x1 {
            for z in z0..=z1 {
                let other = cells.node((x, z));
                cells.union(node, other);
            }
        }
        if let Some(poi) = REACH.poi(kind).filter(|_| !poi_cells.is_empty()) {
            let (x0, z0) = cell_at(pos.x - poi, pos.z - poi);
            let (x1, z1) = cell_at(pos.x + poi, pos.z + poi);
            for x in x0..=x1 {
                for z in z0..=z1 {
                    if poi_cells.contains(&(x, z)) {
                        let other = cells.node((x, z));
                        cells.union(node, other);
                    }
                }
            }
        }
        if REACH.is_main(kind) || linked.contains(&id) {
            cells.union(node, MAIN);
        }
        links.clear();
        ents.lane_links(id, dimension, &mut links);
        for &link in &links {
            if let Some(other) = link_node(ents, &mut cells, link) {
                cells.union(node, other);
            }
        }
        if mob.is_some() {
            mobs.push((node, kind, pos, home));
        } else if kind == ids::ENDER_PEARL {
            pearls.push(id);
        }
        units.push((
            Unit {
                position: u64::from(slot),
                root: id,
            },
            node,
        ));
    }
    let boundary = Boundary::new(ents, settings, &pearls);
    for (node, kind, pos, home) in mobs {
        boundary.crossing(kind, pos, home, |cell| {
            let other = cells.node(cell);
            cells.union(node, other);
        });
    }
    main_cells(level, &mut cells);
    components(units, &mut cells, min_units)
}

/// A round over the cells a test gives instead of the planner's: lane `k` gets `lanes[k]`,
/// the main lane everything else. Tests force the two ends of a link or transfer into
/// different runners with it, to prove that the access escapes instead of reaching across.
#[cfg(feature = "test-support")]
pub(super) fn forced(level: &mut Level, lanes: &[Vec<(i32, i32)>]) -> Plan {
    let mut cursor = level.entities.store.tick_cursor();
    let store = &level.entities.store;
    let mut components: Vec<Component> = lanes
        .iter()
        .map(|cells| Component {
            cells: cells.clone(),
            units: 0,
        })
        .collect();
    let mut units = Vec::new();
    while let Some((slot, id)) = store.next_to_tick_slot(&mut cursor) {
        let Some(home) = store.cell_of(id) else {
            continue;
        };
        let lane = lanes.iter().position(|cells| cells.contains(&home));
        if let Some(c) = lane.and_then(|k| components.get_mut(k)) {
            c.units += 1;
        }
        let component = lane.map_or(MAIN, |k| u32::try_from(k + 1).unwrap_or(MAIN));
        units.push((
            Unit {
                position: u64::from(slot),
                root: id,
            },
            component,
        ));
    }
    Plan {
        units,
        components,
        read_ring: true,
    }
}

/// The node of the other end of a link; `None` when it is nowhere (gone, never loaded). A
/// player of another world is the main lane's.
fn link_node(ents: &Entities, cells: &mut Cells, link: LaneLink) -> Option<u32> {
    let id = match link {
        LaneLink::Entity(id) => id,
        LaneLink::Uuid(uuid) => match ents.store.by_uuid(uuid) {
            Some(id) => id,
            None => return ents.elsewhere.find(uuid).map(|_| MAIN),
        },
        LaneLink::Block(pos) => {
            return Some(cells.node(cell_at(f64::from(pos.x), f64::from(pos.z))));
        }
        LaneLink::Elsewhere => return Some(MAIN),
    };
    ents.store.cell_of(id).map(|cell| cells.node(cell))
}

/// The most an entity moves in one tick.
pub(super) fn speed(velocity: Vec3) -> f64 {
    velocity.x.abs() + velocity.y.abs() + velocity.z.abs()
}

/// Joins the cells with a chunk whose blocks react beyond themselves to the main lane.
fn main_cells(level: &Level, cells: &mut Cells) {
    let side = 1 << CELL_SHIFT;
    for node in 1..cells.cell.len() {
        let node = u32::try_from(node).unwrap_or(MAIN);
        if cells.find(node) == MAIN {
            continue;
        }
        let (cx, cz) = cells.cell[node as usize];
        let main = (0..side).any(|dx| {
            (0..side).any(|dz| {
                let pos = ChunkPos::new((cx << CELL_SHIFT) + dx, (cz << CELL_SHIFT) + dz);
                level
                    .chunks
                    .chunk(pos)
                    .is_some_and(|c| c.chunk.maybe_interactive())
            })
        });
        if main {
            cells.union(node, MAIN);
        }
    }
}

/// The components of the cells, with the units of each; `None` when fewer than `min_units`
/// units lie outside the main lane.
fn components(mut units: Vec<(Unit, u32)>, cells: &mut Cells, min_units: usize) -> Option<Plan> {
    let mut of_root: FxHashMap<u32, u32> = FxHashMap::default();
    let mut components: Vec<Component> = Vec::new();
    let mut apart = 0;
    for (_, node) in &mut units {
        let root = cells.find(*node);
        *node = if root == MAIN {
            0
        } else {
            apart += 1;
            let next = u32::try_from(components.len() + 1).unwrap_or(0);
            let c = *of_root.entry(root).or_insert(next);
            if c == next {
                components.push(Component::default());
            }
            components[c as usize - 1].units += 1;
            c
        };
    }
    if apart < min_units {
        return None;
    }
    for node in 1..cells.cell.len() {
        let node = u32::try_from(node).unwrap_or(MAIN);
        let root = cells.find(node);
        if let Some(&c) = of_root.get(&root) {
            components[c as usize - 1]
                .cells
                .push(cells.cell[node as usize]);
        }
    }
    Some(Plan {
        units,
        components,
        read_ring: false,
    })
}

impl Plan {
    /// The same territories with the players of `ents` as the units, in player order (a
    /// player's position is its index in it): a player ticks in the component holding its
    /// cell, as its entity does in the walk. Components without a player stay with the main
    /// lane (nothing ticks in them). `None` when fewer than `min_units` players lie outside
    /// the main lane.
    pub(super) fn for_players(self, ents: &Entities, min_units: usize) -> Option<Plan> {
        let Plan {
            units: _,
            components,
            read_ring,
        } = self;
        let mut of_cell: FxHashMap<(i32, i32), usize> = FxHashMap::default();
        for (c, component) in components.iter().enumerate() {
            of_cell.extend(component.cells.iter().map(|&cell| (cell, c)));
        }
        let mut found: Vec<(Unit, Option<usize>)> = Vec::with_capacity(ents.player_count());
        let mut players = vec![0usize; components.len()];
        for (position, (id, _)) in (0u64..).zip(ents.all_players()) {
            let c = ents
                .store
                .cell_of(id)
                .and_then(|cell| of_cell.get(&cell).copied());
            if let Some(c) = c {
                players[c] += 1;
            }
            found.push((Unit { position, root: id }, c));
        }
        if players.iter().sum::<usize>() < min_units {
            return None;
        }
        // The components with players, numbered from 1 again.
        let mut node = vec![MAIN; components.len()];
        let mut kept = Vec::new();
        for (c, component) in components.into_iter().enumerate() {
            if players[c] > 0 {
                kept.push(Component {
                    cells: component.cells,
                    units: players[c],
                });
                node[c] = u32::try_from(kept.len()).unwrap_or(MAIN);
            }
        }
        Some(Plan {
            units: found
                .into_iter()
                .map(|(unit, c)| (unit, c.map_or(MAIN, |c| node[c])))
                .collect(),
            components: kept,
            read_ring,
        })
    }

    /// The lanes worth asking threads for: one per component, at most `threads`.
    pub(super) fn wanted(&self, threads: usize) -> usize {
        self.components.len().min(threads)
    }

    /// Splits the round over the main lane and `lanes` lanes: the components go to the runner
    /// with the fewest units so far (the largest first), the main lane counting its own. A
    /// component left with the main lane stays in it.
    pub(super) fn split(&self, lanes: usize) -> Split {
        let mut load = vec![0usize; lanes + 1];
        load[0] = self.units.iter().filter(|(_, c)| *c == 0).count();
        let mut order: Vec<usize> = (0..self.components.len()).collect();
        order.sort_by_key(|&c| std::cmp::Reverse(self.components[c].units));
        let mut runner_of = vec![0usize; self.components.len() + 1];
        for c in order {
            let lightest = (0..load.len()).min_by_key(|&r| load[r]).unwrap_or(0);
            load[lightest] += self.components[c].units;
            runner_of[c + 1] = lightest;
        }
        let mut plans = vec![LanePlan::default(); lanes];
        for (c, component) in self.components.iter().enumerate() {
            let runner = runner_of[c + 1];
            if runner == 0 {
                continue;
            }
            let plan = &mut plans[runner - 1];
            plan.cells.extend_from_slice(&component.cells);
            let side = 1 << CELL_SHIFT;
            for &(cx, cz) in &component.cells {
                for dx in 0..side {
                    for dz in 0..side {
                        plan.written.push(ChunkPos::new(
                            (cx << CELL_SHIFT) + dx,
                            (cz << CELL_SHIFT) + dz,
                        ));
                    }
                }
            }
        }
        if self.read_ring {
            for plan in &mut plans {
                plan.read = ring(&plan.written);
            }
        }
        let mut units = vec![Vec::new(); lanes + 1];
        for &(unit, c) in &self.units {
            units[runner_of[c as usize]].push(unit);
        }
        // A lane that got no component (more threads than worth it) is dropped.
        let keep: Vec<bool> = (1..=lanes)
            .map(|r| !plans[r - 1].cells.is_empty())
            .collect();
        let mut kept_plans = Vec::new();
        let mut kept_units = vec![std::mem::take(&mut units[0])];
        for (r, keep) in keep.into_iter().enumerate() {
            if keep {
                kept_plans.push(std::mem::take(&mut plans[r]));
                kept_units.push(std::mem::take(&mut units[r + 1]));
            }
        }
        Split {
            lanes: kept_plans,
            units: kept_units,
        }
    }
}

/// The chunks around `chunks` that are not among them.
fn ring(chunks: &[ChunkPos]) -> Vec<ChunkPos> {
    let own: FxHashSet<ChunkPos> = chunks.iter().copied().collect();
    let mut ring: Vec<ChunkPos> = chunks
        .iter()
        .flat_map(|c| {
            (-1..=1).flat_map(move |dx| (-1..=1).map(move |dz| ChunkPos::new(c.x + dx, c.z + dz)))
        })
        .filter(|c| !own.contains(c))
        .collect();
    ring.sort_unstable_by_key(|c| (c.x, c.z));
    ring.dedup();
    ring
}

#[cfg(test)]
mod tests;
