//! What comes to the server while a handler of an event waits for a chunk that its plugin's slow
//! generator makes, in the player's world or another one: a stop, or a save and an unload of the
//! chunk's world. The handler gets its chunk, and what it did there is stored once.

use std::sync::{Condvar, Mutex};

use soulshale_abi::slots::GenStepMask;
use soulshale_plugin::prelude::{ConcurrentPlugin, Load};
use soulshale_plugin::slots::{ChunkGenerator, GenChunkView, Generator};
use soulshale_plugin::{BlockState, Concurrent, Vec3, abi, event};

use super::player_commands::types;
use super::travel::on;
use super::trim_own_generator_tests::Floor;
use super::*;

const PLAYER: u128 = 0x3123;
const LANDS: &str = "minecraft:lands";
const LANDS_WORLD: WorldHandle = WorldHandle {
    index: 3,
    generation: 0,
};
const WAITED: soulshale_base::ChunkPos = soulshale_base::ChunkPos::new(60, 60);
const GOLD_AT: abi::BlockPos = abi::BlockPos {
    x: 968,
    y: -60,
    z: 968,
};
const MANIFEST: &str = "id = \"lands\"\nname = \"lands\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"lands\"\nthreading = \"concurrent\"\n";

/// What the handler got.
static GOT: Mutex<Vec<soulshale_plugin::Result<()>>> = Mutex::new(Vec::new());

/// Holds the generator: whether it waits for the chunk, and whether it may go on.
static GATE: (Mutex<(bool, bool)>, Condvar) = (Mutex::new((false, false)), Condvar::new());

fn gold() -> u32 {
    u32::from(soulshale_data::block::ids::GOLD_BLOCK.default_state().0)
}

/// The generator of a stone floor, held at the chunk the handler waits for.
struct Gated;

impl ChunkGenerator for Gated {
    fn steps(&self) -> GenStepMask {
        Floor.steps()
    }

    fn step(&self, step: u32, chunks: &mut [GenChunkView<'_>]) -> soulshale_plugin::Result<()> {
        if chunks
            .iter()
            .any(|c| (c.x(), c.z()) == (WAITED.x, WAITED.z))
        {
            let mut state = GATE.0.lock().unwrap();
            state.0 = true;
            GATE.1.notify_all();
            drop(GATE.1.wait_while(state, |s| !s.1).unwrap());
        }
        Floor.step(step, chunks)
    }
}

struct Lands(soulshale_plugin::Key);

impl ConcurrentPlugin for Lands {
    fn load(load: &mut Load<Self, Concurrent>) -> soulshale_plugin::Result<Self> {
        Generator::named("lands").register(|_| Ok(Box::new(Gated)))?;
        load.on::<event::PlayerTeleport>().handle(|lands, ctx, _| {
            let world = ctx.world(LANDS_WORLD);
            if world.is_chunk_loaded(WAITED.x, WAITED.z)? {
                return Ok(());
            }
            let got = world.load_chunk(WAITED.x, WAITED.z).and_then(|()| {
                world.set_block_quietly(GOLD_AT, BlockState(gold()))?;
                let at = Vec3 {
                    x: 968.5,
                    y: -58.0,
                    z: 968.5,
                };
                world.spawn(lands.0, at, 0.0, 0.0, "{NoGravity:1b}")?;
                Ok(())
            });
            GOT.lock().unwrap().push(got);
            Ok(())
        })?;
        Ok(Self(load.key("minecraft:armor_stand")?))
    }
}

extern "C" fn entry() -> *const abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Lands>>()
}

/// The player teleports in `home`; `meanwhile` runs on another thread while the handler waits.
fn waits(
    dir: &Path,
    home: &str,
    meanwhile: impl FnOnce(&ServerHandle, &crate::plugins::Services) + Send + 'static,
) -> (Server, soulshale_protocol::InboundSender) {
    write_config(
        dir,
        "[performance.tick]\nparallel-dimensions = true\n\
         [extra-worlds.lands]\ngenerator = \"plugin:lands:lands\"\n",
    );
    let mut server = start_with(dir, true, |b| b.linked = Some((MANIFEST, entry))).unwrap();
    drop(std::panic::take_hook());
    let inbound = server.join_new_at(
        "Customer",
        PLAYER,
        None,
        2,
        (home, [8.5, 100.0, 8.5], [0.0; 2]),
    );
    let id = server.global.world.dimensions.world(home).unwrap();
    let deadline = Instant::now() + WAIT;
    while !on(&mut server, id, |w| {
        w.entities().player_by_uuid(PLAYER).is_some()
    }) {
        assert!(Instant::now() < deadline, "the player joins");
        server.step_once();
    }
    server.run_console_command("op Customer");
    let (handle, services) = (server.handle(), server.services());
    let asking = soulshale_platform::thread::named("asking".to_owned())
        .spawn(move || {
            let state = GATE.0.lock().unwrap();
            let waited = GATE.1.wait_timeout_while(state, WAIT, |s| !s.0).unwrap();
            assert!(!waited.1.timed_out(), "the generator is asked");
            drop(waited);
            assert!(GOT.lock().unwrap().is_empty(), "the handler waits");
            meanwhile(&handle, &services);
            GATE.0.lock().unwrap().1 = true;
            GATE.1.notify_all();
        })
        .unwrap();
    types(&mut server, &inbound, "tp ~ 90 ~");
    while !asking.is_finished() {
        assert!(Instant::now() < deadline, "the handler loads the chunk");
        server.step_once();
    }
    asking.join().unwrap();
    while GOT.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "the wait ends");
        server.step_once();
    }
    let got = std::mem::take(&mut *GOT.lock().unwrap());
    assert!(matches!(got[..], [Ok(())]), "{got:?}");
    (server, inbound)
}

/// The world has the handler's block and entity, each once.
fn assert_stored(server: &mut Server) {
    let lands = server.global.world.dimensions.world(LANDS).unwrap();
    let (block, stands) = on(server, lands, |w| {
        let level = w.level_mut();
        level.load_chunk_for_plugin(WAITED);
        let at = soulshale_base::BlockPos::new(GOLD_AT.x, GOLD_AT.y, GOLD_AT.z);
        let store = &level.entities.store;
        let there = store.ids().filter(|&id| {
            let pos = store.get(id).unwrap().pos();
            soulshale_base::BlockPos::containing(pos.x, pos.y, pos.z).chunk() == WAITED
        });
        let there = there.count();
        (level.block(at).0, there)
    });
    assert_eq!((u32::from(block), stands), (gold(), 1));
}

fn stops_while_it_waits(name: &str, home: &str) {
    let dir = new_dir(name);
    let (mut server, _inbound) = waits(&dir, home, |handle, _| handle.stop());
    let deadline = Instant::now() + WAIT;
    while server.running {
        assert!(Instant::now() < deadline, "the stop is heard");
        server.step_once();
    }
    assert!(server.shutdown_keeping(false).1, "everything is saved");

    // A process links a plugin once: new chunks come from another generator, this one from the files.
    let mut server = start_in(
        &dir,
        "[generation]\nswitch = true\n[extra-worlds.lands]\ngenerator = \"void\"\n",
    );
    assert_stored(&mut server);
    let data = server.player_store.load(PLAYER).unwrap().unwrap();
    assert_eq!(data.dimension, home);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_stop_waits_for_the_chunk_of_a_handler_in_its_own_world() {
    let name = "a_stop_waits_for_the_chunk_of_a_handler_in_its_own_world";
    if own_process::is_own(module_path!(), name) {
        stops_while_it_waits("stop-own-chunk", LANDS);
    }
}

#[test]
fn a_stop_waits_for_the_chunk_of_a_handler_in_another_world() {
    let name = "a_stop_waits_for_the_chunk_of_a_handler_in_another_world";
    if own_process::is_own(module_path!(), name) {
        stops_while_it_waits("stop-other-chunk", "minecraft:overworld");
    }
}

#[test]
fn a_world_that_saves_and_unloads_keeps_the_chunk_a_handler_waits_for() {
    let name = "a_world_that_saves_and_unloads_keeps_the_chunk_a_handler_waits_for";
    if !own_process::is_own(module_path!(), name) {
        return;
    }
    let dir = new_dir("unload-waited-chunk");
    let (mut server, _inbound) = waits(&dir, "minecraft:overworld", |handle, services| {
        handle.console("save-all flush".to_owned());
        let lands =
            (services.frame.upgrade()).and_then(|f| f.parts().world.dimensions.world(LANDS));
        services
            .unload(
                &Caller::server(),
                super::handle(services, lands.unwrap()),
                true,
            )
            .unwrap();
    });
    let lands = WorldId(3);
    server.step_until_unloaded(lands);
    let services = server.services();
    open(&services, "lands", world_create_flag::EXISTING).unwrap();
    server.step_until_loaded(lands);
    assert_stored(&mut server);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
