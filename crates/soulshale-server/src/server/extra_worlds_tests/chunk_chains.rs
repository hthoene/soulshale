//! How many rounds a chain of chunk requests gets through: a task of a world requests a chunk that
//! is loaded, and the answer orders the next task of the world.

use std::sync::atomic::{AtomicU32, Ordering};

use soulshale_abi::WorldHandle;
use soulshale_plugin::{Concurrent, ConcurrentPlugin, Load, Owner, World, scheduler};

use super::*;

static ROUNDS: AtomicU32 = AtomicU32::new(0);
/// The chain that goes on; the others end.
static CHAIN: AtomicU32 = AtomicU32::new(0);

struct Chains;

impl ConcurrentPlugin for Chains {
    fn load(_: &mut Load<Self, Concurrent>) -> soulshale_plugin::Result<Self> {
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Chains>>()
}

/// One round of `chain` with the chunk `x`, 0.
fn round(chain: u32, world: WorldHandle, x: i32) -> soulshale_plugin::Result<()> {
    scheduler::run_on(Owner::World(world), 0, move |_| {
        if CHAIN.load(Ordering::Relaxed) != chain {
            return Ok(());
        }
        ROUNDS.fetch_add(1, Ordering::Relaxed);
        World(world).request_chunk(x, 0, true, move |_| round(chain, world, x))
    })
    .map(drop)
}

const TICKS: u32 = 100;

/// The rounds in [`TICKS`] ticks with the chunk `x`, 0, without time between the ticks; `joint`:
/// each tick has the joint input phase.
fn rounds(server: &mut Server, x: i32, joint: bool) -> u32 {
    let world = World::find("minecraft:overworld").unwrap().0;
    let chain = CHAIN.fetch_add(1, Ordering::Relaxed) + 1;
    let step = |server: &mut Server| {
        if joint {
            crate::world::wait_for_joint_input(&server.global);
        }
        server.step_once();
    };
    // The first rounds may wait for the chunk to generate.
    let loaded = ROUNDS.load(Ordering::Relaxed) + 3;
    round(chain, world, x).unwrap();
    let deadline = Instant::now() + WAIT;
    while ROUNDS.load(Ordering::Relaxed) < loaded {
        assert!(Instant::now() < deadline, "the chain goes on");
        step(server);
    }
    let before = ROUNDS.load(Ordering::Relaxed);
    for _ in 0..TICKS {
        step(server);
    }
    ROUNDS.load(Ordering::Relaxed) - before
}

fn check(name: &str, parallel: bool) {
    let toml = format!("[performance.tick]\nparallel-dimensions = {parallel}\n");
    let (dir, mut server) = start(name, &toml);
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"chains\"\nname = \"chains\"\nversion = \"1.0.0\"\napi = \"1.0\"\n\
                    library = \"chains\"\nthreading = \"concurrent\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    host.enable_linked("chains", &mut lent::LentWorlds::new(&mut server));
    drop(std::panic::take_hook());
    let _inbound = server.join_unread("Waits", 77, None, 2);
    let deadline = Instant::now() + WAIT;
    while server.global.roster.players.count() == 0 && Instant::now() < deadline {
        server.step_once();
    }
    // The first chunk is in the player's view. Only the request's ticket holds the other, and it
    // needs a tick to take effect when there is no time between the ticks.
    for (x, ticks) in [(0, 1), (40, 2)] {
        for joint in [false, true] {
            let rounds = rounds(&mut server, x, joint);
            let case = format!("parallel {parallel}, chunk {x}, joint {joint}: {rounds} rounds");
            assert!(rounds + 1 >= TICKS / ticks, "{case}");
            assert!(rounds <= TICKS, "no second round in a tick: {case}");
        }
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_chain_of_chunk_requests_goes_on_each_tick() {
    let name = "a_chain_of_chunk_requests_goes_on_each_tick";
    if own_process::is_own(module_path!(), name) {
        check("chunk-chains", true);
    }
}

#[test]
fn a_chain_of_chunk_requests_goes_on_each_tick_in_turn() {
    let name = "a_chain_of_chunk_requests_goes_on_each_tick_in_turn";
    if own_process::is_own(module_path!(), name) {
        check("chunk-chains-in-turn", false);
    }
}
