//! A lane round ends exactly like the serial walk: the same ids, tick order, row order, UUID
//! index, removal log and sections, with the runners on threads of their own.

use soulshale_base::order::{DONE, Runner, Sequencer};
use soulshale_base::{SectionPos, Vec3};
use soulshale_data::entity::ids;

use super::super::{EntityId, EntityStore, NetworkId, NewEntity};

/// The cells of the test world; lanes take the first two, the main lane holds the others.
const CELLS: [(i32, i32); 4] = [(0, 0), (1, 0), (2, 0), (3, 0)];

/// Units of the walk; unit `k` acts in cell `CELLS[k % 4]`.
const UNITS: u64 = 12;

/// A partitioned store with three entities in each cell and a player in the main lane;
/// every chunk ticks.
fn world() -> EntityStore {
    let mut store = EntityStore::new();
    store.partition();
    for x in 0..16 {
        for z in 0..4 {
            store.set_chunk_ticking(x, z, true);
        }
    }
    for (c, &(cx, _)) in CELLS.iter().enumerate() {
        for i in 0..3 {
            let uuid = u128::try_from(c * 10 + i).unwrap_or(0);
            spawn(
                &mut store,
                uuid,
                base_x(cx) + f64::from(i32::try_from(i).unwrap_or(0)),
            );
        }
    }
    let player = NewEntity::new(
        ids::PLAYER,
        NetworkId(999),
        999,
        Vec3::new(150.0, 64.0, 5.0),
    );
    store.spawn(player, |_| 0);
    store
}

fn base_x(cell_x: i32) -> f64 {
    f64::from(cell_x * 64 + 8)
}

fn spawn(store: &mut EntityStore, uuid: u128, x: f64) {
    let pos = Vec3::new(x, 64.0, 5.0);
    let part = store.part_at(pos);
    let new = NewEntity::new(
        ids::ZOMBIE,
        NetworkId(i32::try_from(uuid).unwrap_or(0)),
        uuid,
        pos,
    );
    store.spawn_in(part, new, |_| 0);
}

/// Unit `k` on the store that holds its cell: it despawns one of the cell's first entities,
/// spawns one and moves it into another section, and reads the player.
fn unit(store: &mut EntityStore, k: u64) {
    let c = usize::try_from(k % 4).unwrap_or(0);
    let cx = CELLS[c].0;
    let gone = u128::try_from(c * 10).unwrap_or(0) + u128::from(k / 4);
    if let Some(id) = store.by_uuid(gone) {
        store.despawn(id);
    }
    let uuid = 1000 + u128::from(k);
    spawn(
        store,
        uuid,
        base_x(cx) + f64::from(u32::try_from(k % 3).unwrap_or(0)),
    );
    let id = store.by_uuid(uuid).expect("spawned");
    store
        .get_mut(id)
        .expect("own")
        .set_pos(Vec3::new(base_x(cx) + 1.0, 80.0, 5.0));
    let player = store.by_uuid(999).expect("player");
    assert!(store.get(player).is_some(), "the players are readable");
}

/// Everything a round must leave as the serial walk does.
#[derive(Debug, PartialEq)]
struct State {
    len: usize,
    tick_order: Vec<(EntityId, u64)>,
    rows: Vec<EntityId>,
    uuids: Vec<(u128, Option<EntityId>)>,
    removed: Vec<EntityId>,
    sections: Vec<(SectionPos, Vec<EntityId>)>,
}

fn state(store: &mut EntityStore) -> State {
    let mut cursor = store.tick_cursor();
    let mut tick_order = Vec::new();
    while let Some(id) = store.next_to_tick(&mut cursor) {
        let (_, loc) = store.get_at(id).expect("live");
        let seq = store.parts()[loc.part as usize].columns().tick_seq[loc.row as usize];
        tick_order.push((id, seq));
    }
    let uuids = (0..40)
        .chain(1000..1000 + u128::from(UNITS))
        .chain([999])
        .map(|u| (u, store.by_uuid(u)))
        .collect();
    let mut sections = Vec::new();
    for x in 0..16 {
        for y in [4, 5] {
            let section = SectionPos::new(x, y, 0);
            sections.push((
                section,
                store.sections().in_section(section, false).to_vec(),
            ));
        }
    }
    State {
        len: store.len(),
        tick_order,
        rows: store.ids().collect(),
        uuids,
        removed: store
            .changes()
            .iter()
            .filter_map(|c| match c {
                crate::entity::LevelChange::Left(r) => Some(r.id),
                crate::entity::LevelChange::Entered(_) => None,
            })
            .collect(),
        sections,
    }
}

/// Runs units `from..from + UNITS` in lanes: lane 0 and 1 on threads of their own, the main
/// lane on this one.
fn lane_round(store: &mut EntityStore, from: u64) -> u32 {
    let mut lanes = store
        .begin_lanes(&[vec![CELLS[0]], vec![CELLS[1]]])
        .expect("lanes");
    assert_eq!(lanes.len(), 2);
    let positions = |c: u64| (from..from + UNITS).filter(move |k| k % 4 == c);
    let runs: [Vec<u64>; 3] = [
        positions(2).chain(positions(3)).collect(),
        positions(0).collect(),
        positions(1).collect(),
    ];
    let mut main_units = runs[0].clone();
    main_units.sort_unstable();
    let firsts: Vec<u64> = [&main_units, &runs[1], &runs[2]]
        .iter()
        .map(|u| u.first().copied().unwrap_or(DONE))
        .collect();
    let sequencer = Sequencer::new(&firsts);
    let walk = |store: &mut EntityStore, me: usize, units: &[u64]| {
        let runner = Runner::enter(&sequencer, me);
        store.fill_lane_rows();
        for (i, &k) in units.iter().enumerate() {
            unit(store, k);
            store.mark_unit(k);
            runner.advance(units.get(i + 1).copied().unwrap_or(DONE));
        }
    };
    std::thread::scope(|scope| {
        let (first, second) = lanes.split_at_mut(1);
        let (a, b) = (&mut first[0], &mut second[0]);
        let (ua, ub) = (&runs[1], &runs[2]);
        scope.spawn(|| walk(a, 1, ua));
        scope.spawn(|| walk(b, 2, ub));
        walk(store, 0, &main_units);
    });
    store.end_lanes(lanes)
}

#[test]
fn a_lane_round_ends_like_the_serial_walk() {
    // Threads interleave differently from run to run: several runs shake the round.
    for _ in 0..20 {
        let mut serial = world();
        let mut lanes = world();
        // The second round reuses the slots the first gave back, as the serial walk does.
        for from in [0, UNITS] {
            for k in from..from + UNITS {
                unit(&mut serial, k);
            }
            assert_eq!(lane_round(&mut lanes, from), 0);
            assert_eq!(state(&mut lanes), state(&mut serial));
        }
    }
}

#[test]
fn a_lane_does_not_see_other_runners_entities() {
    let mut store = world();
    let mut lanes = store.begin_lanes(&[vec![CELLS[0]]]).expect("lanes");
    let lane = &mut lanes[0];
    lane.fill_lane_rows();
    let other = store.by_uuid(20).expect("main's");
    let own = lane.by_uuid(0).expect("lane's");
    assert!(lane.get(own).is_some());
    assert!(lane.get(other).is_none());
    assert!(lane.get_mut(other).is_none());
    assert_eq!(lane.lane_escapes(), 2);
    // The main lane misses the lent ones the same way.
    assert!(store.get(own).is_none());
    assert_eq!(store.lane_escapes(), 1);
    // The players are a read-only copy in a lane.
    let player = lane.by_uuid(999).expect("player");
    assert!(lane.get(player).is_some());
    assert!(lane.get_mut(player).is_none());
    assert_eq!(lane.lane_escapes(), 3);
    assert_eq!(store.end_lanes(lanes), 4);
}
