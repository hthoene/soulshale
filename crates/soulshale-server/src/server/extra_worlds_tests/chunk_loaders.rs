//! Chunk loaders far from every player run on as in Vanilla: nether portals with a stream of
//! items both ways, also over a restart, and ender pearls that stay in flight. The ticks follow
//! each other at once here, so chunks may take longer to load than a ticket lasts.

use super::refused_portals::{found, portal, step_until};
use super::travel::on;
use super::*;
use soulshale_base::{BlockPos, ChunkPos};
use soulshale_data::entity::ids;
use soulshale_data::names::dimension::{OVERWORLD, THE_NETHER};
use soulshale_nbt::{Compound, List, Tag};

const HOME: WorldId = WorldId(0);
const NETHER: WorldId = WorldId(1);
/// Each side's portal: the world, its name and the portal's x. Without data packs a block of the
/// test Nether is one of the overworld.
const SIDES: [(WorldId, &str, i32); 2] = [(HOME, OVERWORLD, 4008), (NETHER, THE_NETHER, 4008)];
/// Items in each side's dropper at first: nine stacks.
const ITEMS: i32 = 576;

fn start_far(dir: &Path, profile: &str, parallel: bool) -> Server {
    write_config(dir, "");
    let toml =
        format!("profile = \"{profile}\"\n[performance.tick]\nparallel-dimensions = {parallel}\n");
    fs::write(dir.join(SOULSHALE_FILE), toml).unwrap();
    start_with(dir, false, |_| {}).expect("server starts")
}

/// The items in the lists named `Items` or the item `Item` of stored data.
fn count(data: &Compound) -> i32 {
    let of = |stack: &Compound| match stack.get("count") {
        Some(Tag::Int(n)) => *n,
        _ => 1,
    };
    match (data.get("Items"), data.get("Item")) {
        (Some(Tag::List(all)), _) => all.0.iter().filter_map(Tag::as_compound).map(of).sum(),
        (_, Some(Tag::Compound(stack))) => of(stack),
        _ => 0,
    }
}

/// What is left in the dropper of each side; `None`: its chunk is not loaded.
fn left(server: &mut Server) -> [Option<i32>; 2] {
    SIDES.map(|(world, _, x)| {
        let at = BlockPos::new(x + 1, 200, 7);
        on(server, world, |w| {
            Some(count(&w.level().block_entity_nbt(at)?))
        })
    })
}

/// A tick; as long as on a real server while an item waits for the chunks of the other side.
fn step(server: &mut Server) {
    let waits = |w: &mut ServerWorld| w.in_transit();
    if SIDES
        .into_iter()
        .any(|(world, ..)| on(server, world, waits))
    {
        soulshale_platform::thread::sleep(Duration::from_millis(50));
    }
    server.step_once();
}

/// Whether what stands and moves at the portal at `x` ticks: some time after its chunk is there.
fn ticks(server: &mut Server, world: WorldId, x: i32) -> bool {
    let chunk = ChunkPos::new(x >> 4, 0);
    on(server, world, |w| {
        w.level().chunks.is_entity_ticking_loaded(chunk) && w.level().is_block_ticking(chunk)
    })
}

/// Both droppers go on, over more than two tickets' time.
fn runs(server: &mut Server, case: &str) {
    for _ in 0..7 {
        let before = left(server);
        for _ in 0..100 {
            step(server);
        }
        let after = left(server);
        for side in 0..2 {
            assert!(
                after[side].is_some() && after[side] < before[side],
                "{case}: side {side} stands: {before:?}, then {after:?}"
            );
        }
    }
}

/// A clock of two observers on each side drops items into the portal. Only the arrivals keep the
/// two sides loaded. No item is lost or doubled.
fn portal_loader(case: &str, profile: &str, parallel: bool) {
    let dir = new_dir(&format!("loader-{case}"));
    let mut server = start_far(&dir, profile, parallel);
    for (world, name, x) in SIDES {
        portal(&mut server, world, x);
        let items: Vec<String> = (0..9)
            .map(|slot| format!("{{Slot:{slot}b,id:\"minecraft:cobblestone\",count:64}}"))
            .collect();
        for line in [
            format!("fill {} 199 4 {} 199 14 stone keep", x - 3, x + 5),
            format!(
                "setblock {} 200 7 dropper[facing=south]{{Items:[{}]}}",
                x + 1,
                items.join(",")
            ),
        ] {
            server.run_console_command(&format!("execute in {name} run {line}"));
        }
    }
    assert_eq!(left(&mut server), [Some(ITEMS); 2], "{case}: built");
    // What the search for the exit portal reads (`PortalForcer.findClosestPortalPosition`).
    for (from, to) in [(3840, 3999), (4000, 4175)] {
        server.run_console_command(&format!("forceload add {from} -128 {to} 143"));
    }
    let ready = step_until(&mut server, |server| {
        on(server, HOME, |w| {
            let chunks = &w.level().chunks;
            (240..=260).all(|x| (-8..=8).all(|z| chunks.chunk(ChunkPos::new(x, z)).is_some()))
        })
    });
    assert!(ready, "{case}: the chunks around the portal load");
    for (_, name, x) in SIDES {
        for line in [
            format!("setblock {} 200 7 observer[facing=east]", x + 2),
            format!("setblock {} 200 7 observer[facing=west]", x + 3),
        ] {
            server.run_console_command(&format!("execute in {name} run {line}"));
        }
    }
    let started = step_until(&mut server, |server| {
        step(server);
        SIDES
            .iter()
            .all(|&(world, ..)| on(server, world, |w| !w.saved_tickets().portal.is_empty()))
    });
    assert!(started, "{case}: items arrive on both sides");
    for (_, name, _) in SIDES {
        server.run_console_command(&format!("execute in {name} run forceload remove all"));
    }
    runs(&mut server, case);
    server.shutdown();

    let mut server = start_far(&dir, profile, parallel);
    let back = step_until(&mut server, |server| {
        SIDES.iter().all(|&(world, _, x)| ticks(server, world, x))
    });
    assert!(back, "{case}: the saved tickets load both sides");
    runs(&mut server, case);
    let whole = step_until(&mut server, |server| {
        let mut all: i32 = left(server).iter().flatten().sum();
        for (world, ..) in SIDES {
            let items = found(server, world, ids::ITEM);
            all += items.iter().map(|(item, _)| count(item)).sum::<i32>();
        }
        assert!(all <= 2 * ITEMS, "{case}: {all} items");
        // Less while one waits for the other world's next tick.
        all == 2 * ITEMS
    });
    assert!(whole, "{case}: items are missing");
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn portal_loaders_run_far_from_players() {
    portal_loader("balanced", "balanced", true);
}

#[test]
fn portal_loaders_run_in_the_performance_profile() {
    portal_loader("performance", "performance", false);
}

/// The pearls of a player that joins again, one in its world and one in the Nether, keep their
/// chunks ticking while it stays far away.
#[test]
fn pearls_in_flight_keep_their_chunks() {
    const OWNER: u128 = 0x9ea1;
    let dir = new_dir("loader-pearls");
    let mut server = start_far(&dir, "balanced", false);
    let pearl = |(uuid, (_, name, x)): (u128, (WorldId, &str, i32))| {
        let mut pearl = Compound::new();
        pearl.insert("id", Tag::String("minecraft:ender_pearl".to_owned()));
        let pos = [f64::from(x) + 0.5, 250.0, 8.5].map(Tag::Double);
        pearl.insert("Pos", Tag::List(List(pos.to_vec())));
        pearl.insert("NoGravity", Tag::Byte(1));
        pearl.insert("UUID", Tag::uuid(uuid));
        pearl.insert("Owner", Tag::uuid(OWNER));
        pearl.insert(
            soulshale_game::mob::DIMENSION_TAG,
            Tag::String(name.to_owned()),
        );
        Tag::Compound(pearl)
    };
    let mut saved = soulshale_storage::player_data::PlayerData {
        pos: [0.5, 200.0, 0.5],
        dimension: OVERWORLD.to_owned(),
        ..Default::default()
    };
    let pearls = (OWNER + 1..).zip(SIDES).map(pearl).collect();
    saved.other.insert("ender_pearls", Tag::List(List(pearls)));
    let _inbound = server.join_saved("Thrower", OWNER, None, 2, Some(saved), None);
    let ticking = |server: &mut Server| {
        SIDES.map(|(world, _, x)| {
            let chunk = ChunkPos::new(x >> 4, 0);
            on(server, world, |w| {
                w.level().chunks.is_entity_ticking_loaded(chunk)
            })
        })
    };
    let loaded = step_until(&mut server, |server| ticking(server) == [true; 2]);
    assert!(loaded, "both chunks load: {:?}", ticking(&mut server));
    for tick in 0..300 {
        server.step_once();
        assert_eq!(ticking(&mut server), [true; 2], "tick {tick}");
    }
    for (world, ..) in SIDES {
        assert_eq!(found(&mut server, world, ids::ENDER_PEARL).len(), 1);
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// Pearls in soul sand bubble columns, owned by a player that is online far away.
#[test]
fn pearls_in_bubble_columns_keep_their_chunks() {
    const OWNER: u128 = 0x9ea2;
    let dir = new_dir("loader-columns");
    let mut server = start_far(&dir, "balanced", false);
    let _inbound = server.join_unread("Thrower", OWNER, None, 2);
    server.step_until_held(HOME, OWNER);
    for (world, name, x) in SIDES {
        portal(&mut server, world, x);
        assert!(step_until(&mut server, |server| ticks(server, world, x)));
        for line in [
            format!("fill {x} 209 12 {} 216 14 glass", x + 2),
            format!("setblock {} 210 13 soul_sand", x + 1),
            format!("setblock {} 216 13 air", x + 1),
            // Placed as it stands: without data packs no block makes a column.
            format!(
                "fill {0} 211 13 {0} 215 13 bubble_column[drag=false] strict",
                x + 1
            ),
        ] {
            server.run_console_command(&format!("execute in {name} run {line}"));
        }
        server.run_console_command(&format!(
            "execute in {name} run summon ender_pearl {}.5 214.0 13.5 {{Owner:[I;0,0,0,{OWNER}]}}",
            x + 1
        ));
        server.step_once();
        server.step_once();
        server.run_console_command(&format!("execute in {name} run forceload remove all"));
    }
    for tick in 0..600 {
        server.step_once();
        for (world, _, x) in SIDES {
            let ticks = ticks(&mut server, world, x);
            let pearls = found(&mut server, world, ids::ENDER_PEARL);
            assert!(
                ticks && pearls.len() == 1,
                "tick {tick}, {world:?}: {ticks}"
            );
        }
    }
    for (world, _, x) in SIDES {
        let column = on(&mut server, world, |w| {
            w.level().block(BlockPos::new(x + 1, 211, 13)).block()
        });
        assert_eq!(column, soulshale_data::block::ids::BUBBLE_COLUMN);
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// A minecart cools down far from every player at Vanilla's pace and goes back through the
/// portal just before the other side's ticket expires. That one waits for the chunks at home, as
/// Vanilla's whole server does: the cart arrives, and one that came meanwhile stays loaded.
fn minecart_loader(case: &str, load: &str) {
    let dir = new_dir(&format!("loader-{case}"));
    let mut server = start_far(&dir, "balanced", false);
    let x = SIDES[0].2;
    for (world, ..) in SIDES {
        portal(&mut server, world, x);
    }
    let send = |server: &mut Server, tag: &str| {
        server.run_console_command(&format!(
            "summon minecart {x} 200 8.5 {{NoGravity:1b,Tags:[\"{tag}\"]{load}}}"
        ));
    };
    let carts = |server: &mut Server, world| found(server, world, ids::MINECART).len();
    let nether = |line: &str| format!("execute in {THE_NETHER} run {line}");
    send(&mut server, "first");
    let there = step_until(&mut server, |server| {
        step(server);
        carts(server, NETHER) == 1
    });
    assert!(there, "it arrives");
    let ticking = step_until(&mut server, |server| ticks(server, NETHER, x));
    assert!(ticking, "the chunks around it load");
    server.run_console_command(&nether("forceload remove all"));
    server.run_console_command(&nether(&format!("tp @e[tag=first] {x} 200 12")));
    let cooldown = |server: &mut Server| {
        let first = found(server, NETHER, ids::MINECART);
        match first
            .first()
            .and_then(|(data, _)| data.get("PortalCooldown"))
        {
            Some(Tag::Int(n)) => *n,
            _ => panic!("the cart is gone"),
        }
    };
    let from = cooldown(&mut server);
    assert!(from > 250, "{from}");
    for _ in 0..200 {
        server.step_once();
    }
    assert_eq!(cooldown(&mut server), from - 200);
    send(&mut server, "second");
    let two = step_until(&mut server, |server| {
        step(server);
        carts(server, NETHER) == 2
    });
    assert!(two, "the second one arrives");
    let nearly_over = step_until(&mut server, |server| {
        let tickets = on(server, NETHER, |w| w.saved_tickets().portal);
        tickets.iter().all(|t| t.ticks_left <= 10)
    });
    assert!(nearly_over, "the ticket's time passes");
    assert_eq!(
        (carts(&mut server, HOME), carts(&mut server, NETHER)),
        (0, 2)
    );
    server.run_console_command(&nether(&format!("tp @e[tag=first] {x} 200 8.5")));
    let back = step_until(&mut server, |server| {
        step(server);
        carts(server, HOME) == 1
    });
    assert!(back, "it goes back");
    assert_eq!(carts(&mut server, NETHER), 1);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn minecarts_go_back_and_forth() {
    minecart_loader("carts", "");
}

/// With something on it the cart stays in its chunk until the other side is loaded.
#[test]
fn loaded_minecarts_go_back_and_forth() {
    let pig = ",Passengers:[{id:\"minecraft:pig\",NoAI:1b}]";
    minecart_loader("loaded-carts", pig);
}
