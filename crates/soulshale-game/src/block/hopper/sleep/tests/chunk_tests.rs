//! A hopper and what it reads in two chunks, while either of them leaves the world and comes back.

use std::sync::Arc;

use soulshale_base::{BlockPos, Direction};
use soulshale_data::block::ids;
use soulshale_data::block::property::FACING;
use soulshale_data::item::ids as items;

use soulshale_world::chunks::TicketId;

use super::{count, load, place, put, settle};
use crate::level::stranded_tests::{Disk, start};
use crate::level::tests::tick;
use crate::level::{BlockEntity, Level, update};

/// The hopper faces east, over the border between two chunks.
const HOPPER: BlockPos = BlockPos::new(20 * 16 + 15, -60, 4);
const FRONT: BlockPos = BlockPos::new(21 * 16, -60, 4);

struct World {
    level: Level,
    disk: Arc<Disk>,
    tickets: Option<[TicketId; 2]>,
}

/// A world with sleeping hoppers and one without.
struct Twin([World; 2]);

fn open(disk: &Arc<Disk>, sleep: bool) -> Level {
    let mut level = start(disk);
    level.settings.hopper_sleep = sleep;
    level
}

impl Twin {
    fn new() -> Twin {
        Twin([true, false].map(|sleep| {
            let disk = Arc::new(Disk::default());
            World {
                level: open(&disk, sleep),
                disk,
                tickets: None,
            }
        }))
    }

    fn apply<R: PartialEq + std::fmt::Debug>(&mut self, f: impl Fn(&mut Level) -> R) -> R {
        let [a, b] = self.0.each_mut().map(|w| f(&mut w.level));
        assert_eq!(a, b);
        a
    }

    /// `n` ticks, with the same hopper and container after each.
    fn ticks(&mut self, n: usize) {
        for i in 0..n {
            self.apply(|level| {
                level.chunks.purge_stale_tickets();
                tick(level);
                settle(level, HOPPER);
            });
            let [sleeping, awake] = self.0.each_ref().map(|w| &w.level);
            for pos in [HOPPER, FRONT] {
                let saved = [sleeping, awake].map(|l| l.block_entity(pos));
                assert_eq!(saved[0], saved[1], "tick {i} {pos:?}");
            }
            assert_eq!(cart_items(sleeping), cart_items(awake), "tick {i}");
        }
    }

    fn asleep(&self) -> bool {
        matches!(self.0[0].level.block_entity(HOPPER), Some(BlockEntity::Hopper(h)) if h.sleep.is_asleep())
    }

    /// Both worlds stop and start again from their disks.
    fn restart(&mut self) {
        for (world, sleep) in self.0.iter_mut().zip([true, false]) {
            world.level.save(true);
            world.level = open(&world.disk, sleep);
            world.tickets = None;
        }
    }

    /// The chunk of the hopper ticks, and those around it are loaded.
    fn wake(&mut self) {
        for world in &mut self.0 {
            let chunks = &mut world.level.chunks;
            let simulation = chunks.player_simulation_level();
            let chunk = HOPPER.chunk();
            world.tickets = Some([
                chunks.add_simulation_ticket(chunk, simulation),
                chunks.add_ticket(chunk, 31),
            ]);
        }
    }

    /// The chunk of the hopper no longer ticks, and what nothing else holds unloads soon.
    fn leave(&mut self) {
        for world in &mut self.0 {
            if let Some([simulation, load]) = world.tickets.take() {
                world.level.chunks.remove_simulation_ticket(simulation);
                world.level.chunks.remove_ticket(load);
            }
        }
    }

    /// A hopper with three stones before `front` sleeps.
    fn resting(front: impl Fn(&mut Level)) -> Twin {
        let mut twin = Twin::new();
        twin.wake();
        twin.ticks(8);
        twin.apply(|l| {
            let state = ids::HOPPER.default_state().set(FACING, Direction::East);
            l.set_block(HOPPER, state, update::ALL);
            put(l, HOPPER, 0, items::STONE, 3);
            front(l);
        });
        twin.ticks(10);
        assert!(twin.asleep());
        twin
    }
}

fn cart_items(level: &Level) -> Vec<i32> {
    let ids = level.entities.store.ids();
    ids.filter_map(|id| level.entities.container_items(id))
        .map(|s| s.iter().map(|s| s.count).sum())
        .collect()
}

/// The chunk of the container, that of the hopper or both leave the loaded levels and come back with
/// other contents in the container (one beside a loaded chunk stays in memory, both unload); then the server stops and starts again around a sleeping hopper.
#[test]
fn a_chunk_that_comes_back_wakes() {
    for stays in [None, Some(HOPPER), Some(FRONT)] {
        let mut twin = Twin::resting(|l| {
            place(l, FRONT, ids::CHEST);
            for slot in 0..27 {
                put(l, FRONT, slot, items::DIRT, 64);
            }
        });
        twin.apply(|l| {
            if let Some(stays) = stays {
                l.chunks.add_ticket(stays.chunk(), 33);
            }
        });
        twin.ticks(3);
        assert!(twin.asleep());
        twin.leave();
        twin.apply(|l| put(l, FRONT, 5, items::AIR, 0));
        twin.ticks(200);
        for pos in [HOPPER, FRONT] {
            let block = twin.apply(|l| l.loaded_block(pos));
            assert_eq!(block.is_some(), stays == Some(pos), "{pos:?}");
            let in_memory = twin.apply(|l| l.block_entity(pos).is_some());
            assert_eq!(in_memory, stays.is_some(), "{pos:?}");
        }

        twin.wake();
        twin.ticks(60);
        assert_eq!(twin.apply(|l| count(l, HOPPER)), 0);
        assert_eq!(twin.apply(|l| count(l, FRONT)), 26 * 64 + 3);
        assert!(twin.asleep());

        twin.apply(|l| put(l, HOPPER, 1, items::IRON_SWORD, 1));
        twin.ticks(1);
        twin.apply(|l| put(l, HOPPER, 1, items::DIRT, 2));
        twin.apply(|l| put(l, FRONT, 5, items::DIRT, 64));
        twin.ticks(12);
        assert!(twin.asleep());
        twin.restart();
        twin.wake();
        twin.ticks(20);
        assert!(twin.asleep());
        assert_eq!(twin.apply(|l| count(l, HOPPER)), 2);
        twin.apply(|l| put(l, FRONT, 7, items::DIRT, 62));
        twin.ticks(20);
        assert_eq!(twin.apply(|l| count(l, HOPPER)), 0);
        assert_eq!(twin.apply(|l| count(l, FRONT)), 27 * 64);
    }
}

/// A container minecart whose chunk loads beside a sleeping hopper gets its items.
#[test]
fn a_minecart_of_a_loaded_chunk_wakes() {
    let mut twin = Twin::resting(|_| {});
    twin.apply(|l| {
        l.chunks.add_ticket(HOPPER.chunk(), 33);
    });
    twin.ticks(3);
    twin.leave();
    let (x, y, z) = (FRONT.x, FRONT.y, FRONT.z);
    let cart =
        format!("{{id:\"minecraft:chest_minecart\",UUID:[I;1,2,3,4],Pos:[{x}.5d,{y}.0d,{z}.5d]}}");
    twin.apply(|l| load(l, &cart));
    twin.ticks(200);
    assert_eq!(twin.apply(|l| l.loaded_block(FRONT)), None);
    assert_eq!(twin.apply(|l| cart_items(l)), [] as [i32; 0]);
    assert!(twin.asleep());
    twin.wake();
    twin.ticks(40);
    assert_eq!(twin.apply(|l| cart_items(l)), [3]);
    assert_eq!(twin.apply(|l| count(l, HOPPER)), 0);
}
