//! `GeneratorSpec::exact_spawn`: a new world takes the spawn its generator names, the main world
//! too; without it, or outside the world, the spawn is searched; a stored spawn stays.

use soulshale_plugin::Concurrent;
use soulshale_plugin::abi::BlockPos;
use soulshale_plugin::abi::slots::GenStepMask;
use soulshale_plugin::prelude::{ConcurrentPlugin, Load};
use soulshale_plugin::slots::{ChunkGenerator, ExactSpawn, GenChunkView, Generator};
use soulshale_plugin_host::GlobalWorlds as _;
use soulshale_plugin_host::api::{World, WorldsWrite};
use soulshale_storage::level_dat::{LevelData, Spawn};

use super::trim_own_generator_tests::Floor;
use super::unload_writes::creator;
use super::*;

/// [`Floor`] with a spawn in the air at this height.
struct Clearing(i32);

impl ChunkGenerator for Clearing {
    fn steps(&self) -> GenStepMask {
        Floor.steps()
    }

    fn step(&self, step: u32, chunks: &mut [GenChunkView<'_>]) -> soulshale_plugin::Result<()> {
        Floor.step(step, chunks)
    }

    fn spawn(&self) -> Option<BlockPos> {
        let (x, y, z) = (40, 0, -20);
        Some(BlockPos { x, y, z })
    }

    fn exact_spawn(&self) -> Option<ExactSpawn> {
        let (x, y, z) = (37, self.0, -21);
        Some(ExactSpawn::at(BlockPos { x, y, z }).facing(270.0, 10.0))
    }
}

struct Clearings;

impl ConcurrentPlugin for Clearings {
    fn load(_: &mut Load<Self, Concurrent>) -> soulshale_plugin::Result<Self> {
        for (name, y) in [("exact", 72), ("above", 2000)] {
            Generator::named(name)
                .spawn()
                .exact_spawn()
                .register(move |_| Ok(Box::new(Clearing(y))))?;
        }
        Generator::named("searched")
            .spawn()
            .register(|_| Ok(Box::new(Clearing(72))))?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Clearings>>()
}

/// The spawn a world's `level.dat` holds.
fn stored(world: &Path) -> Spawn {
    let level = LevelData::read(world).unwrap();
    level.and_then(|l| l.spawn).expect("a spawn")
}

const MANIFEST: &str = "id = \"clearings\"\nname = \"clearings\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"clearings\"\nthreading = \"concurrent\"\n";
const EXACT_MAIN: &str =
    "[worlds.\"minecraft:overworld\".generation]\ngenerator = \"plugin:exact\"\n";

/// Starts the server with the plugin, whose generator makes the main world.
fn start_exact(dir: &Path) -> Server {
    write_config(dir, EXACT_MAIN);
    let server = start_with(dir, true, |b| b.linked = Some((MANIFEST, entry))).unwrap();
    drop(std::panic::take_hook());
    server
}

/// Opens the extra world `name` of the generator `name`, whose creator gives no spawn, and does
/// `then` in it.
fn open(
    server: &mut Server,
    name: &str,
    new: bool,
    then: impl Fn(&mut dyn World, WorldHandle),
) -> WorldHandle {
    let generator = format!("plugin:{name}");
    let creator = WorldCreator {
        generator: &generator,
        spawn: None,
        ..creator(name)
    };
    let mut worlds = lent::LentWorlds::new(server);
    worlds.lend();
    let index = worlds.open_world(&creator, new).unwrap();
    let mut found = None;
    worlds.with_world(index, &mut |w| {
        let world = w.handle();
        then(w, world);
        found = Some(world);
        status::OK
    });
    found.unwrap()
}

#[test]
fn new_worlds_take_the_exact_spawn_of_their_generator() {
    let name = "new_worlds_take_the_exact_spawn_of_their_generator";
    if !own_process::is_own(module_path!(), name) {
        return;
    }
    let dir = new_dir("exact-spawn");
    let main = dir.join("world");
    let mut server = start_exact(&dir);
    let spawn = stored(&main);
    assert_eq!(spawn.pos, [37, 72, -21]);
    assert_eq!((spawn.yaw, spawn.pitch), (-90.0, 10.0));

    // Where it names no exact one or one outside the world, the search from `spawn`, which finds
    // no ground here (without the Vanilla data no block carries a player) and so ends at that
    // column.
    let searched = [40, 64, -20];
    for (name, expected) in [("searched", searched), ("above", searched)] {
        open(&mut server, name, true, |_, _| {});
        let found = stored(&main.join("dimensions/minecraft").join(name));
        assert_eq!(found.pos, expected, "{name}");
    }

    let at = |w: &mut dyn World, world| {
        let at = WorldsRead::spawn(w, world).unwrap();
        ([at.pos.x, at.pos.y, at.pos.z], at.yaw, at.pitch)
    };
    let world = open(&mut server, "exact", true, |w, world| {
        assert_eq!(at(w, world), ([37.0, 72.0, -21.0], -90.0, 10.0));
        let mut to = WorldsRead::spawn(w, world).unwrap();
        (to.pos.x, to.yaw) = (5.0, 30.0);
        WorldsWrite::set_spawn(w, world, &to).unwrap();
    });
    let mut worlds = lent::LentWorlds::new(&mut server);
    worlds.lend();
    assert_eq!(worlds.unload_now(world, true), Ok(()));
    drop(worlds);
    open(&mut server, "exact", false, |w, world| {
        assert_eq!(at(w, world), ([5.0, 72.0, -21.0], 30.0, 10.0));
    });
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// The main world has a spawn from an earlier start.
#[test]
fn a_stored_spawn_stays_with_an_exact_one() {
    let name = "a_stored_spawn_stays_with_an_exact_one";
    if !own_process::is_own(module_path!(), name) {
        return;
    }
    let (dir, mut server) = start("exact-spawn-stored", "");
    server.run_console_command("setworldspawn 5 90 6");
    server.step_once();
    server.shutdown();
    let main = dir.join("world");
    assert_eq!(stored(&main).pos, [5, 90, 6]);
    start_exact(&dir).shutdown();
    assert_eq!(stored(&main).pos, [5, 90, 6]);
    let _ = fs::remove_dir_all(&dir);
}
