//! Trims refuse the worlds the plugin in the `chunk-generator` slot makes, except for that plugin.

use std::ffi::c_void;

use soulshale_abi::slots::{
    GenChunk, GenStepMask, GenWorld, GeneratorSpec, gen_step, generator_flag,
};
use soulshale_abi::trim::trim_keep;
use soulshale_abi::{Items, Status, Str};
use soulshale_base::ChunkPos;
use soulshale_plugin::Concurrent;
use soulshale_plugin::prelude::{ConcurrentPlugin, Load};
use soulshale_plugin_bridge::TrimPorts;
use soulshale_plugin_host::GlobalWorlds as _;
use soulshale_plugin_host::api::ChunksWrite;
use soulshale_storage::trim::trash::RunDir;

use super::chosen_chunks::aside;
use super::*;

const FILLER: &str = "filler";
const CHOSEN: ChunkPos = ChunkPos::new(40, 40);
const REFUSED: std::result::Result<(), i32> = Err(status::UNSUPPORTED);
/// The world the plugin leaves to the server's own generator.
const LEFT: &str = "minecraft:left";

/// No generator for [`LEFT`], for the others one without state.
extern "C" fn create(_: *mut c_void, world: *const GenWorld, out: *mut *mut c_void) -> Status {
    // SAFETY: the host passes a valid record and output.
    unsafe {
        if (*world).dimension.to_str() != Some(LEFT) {
            *out = std::ptr::dangling_mut();
        }
    }
    status::OK
}

extern "C" fn destroy(_: *mut c_void) {}

extern "C" fn steps(_: *mut c_void, out: *mut GenStepMask) -> Status {
    // SAFETY: the host passes a valid record.
    unsafe { (*out).plugin = gen_step::NOISE };
    status::OK
}

extern "C" fn run_step(_: *mut c_void, _: u32, _: Items<GenChunk>) -> Status {
    status::OK
}

struct Filler;

impl ConcurrentPlugin for Filler {
    fn load(_: &mut Load<Self, Concurrent>) -> soulshale_plugin::Result<Self> {
        let spec = GeneratorSpec {
            size: soulshale_abi::size_of::<GeneratorSpec>(),
            name: Str::new(""),
            flags: generator_flag::REPLACE,
            user: std::ptr::null_mut(),
            create,
            destroy,
            steps,
            run_step,
            biomes: None,
            populate: None,
            populate_with_data: None,
            densities: None,
            features: None,
            spawn: None,
            feature_factors: None,
            carvers: None,
            populates: None,
        };
        // SAFETY: the functions live as long as the process and use no user data.
        unsafe { soulshale_plugin::raw::slots::generator(&spec) }?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Filler>>()
}

#[test]
fn trims_leave_the_worlds_of_the_plugin_in_the_generator_slot_alone() {
    let name = "trims_leave_the_worlds_of_the_plugin_in_the_generator_slot_alone";
    if !own_process::is_own(module_path!(), name) {
        return;
    }
    let dir = new_dir("trim-slot-generator");
    write_config(
        &dir,
        "[extra-worlds.lands]\ngenerator = \"void\"\n\n[extra-worlds.left]\ngenerator = \"void\"\n",
    );
    let manifest = "id = \"filler\"\nname = \"filler\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"filler\"\nthreading = \"concurrent\"\nprovides = [\"chunk-generator\"]\n";
    let mut server = start_with(&dir, true, |b| b.linked = Some((manifest, entry))).unwrap();
    drop(std::panic::take_hook());
    server.set_pause_when_empty(0);
    let dims = server.global.world.dimensions.clone();
    let [lands, left] = ["minecraft:lands", LEFT].map(|w| dims.world(w).unwrap());
    let folder = server
        .frame()
        .operator
        .dir()
        .join(soulshale_storage::trim::DIR);

    for (world, generator) in [
        (WorldId(0), "chunk-generator:filler"),
        (lands, "chunk-generator:filler"),
        (left, ""),
    ] {
        let trim = &**server.frame();
        assert_eq!(trim.generator(world).unwrap(), generator);
        let facts = TrimPorts::world(trim, world).unwrap();
        assert_eq!(facts.plugin_generator, u32::from(!generator.is_empty()));
    }

    // A trim everybody may use, for `/trim`'s way and for chosen chunks.
    let shared = RunDir::create(&folder, "minecraft:lands").unwrap();
    shared.write_meta(&serde_json::json!({})).unwrap();
    let shared = shared.id();
    let mut choose = |plugin: &'static str, run: &str| {
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        worlds.with_world(u32::from(lands.0), &mut |w| {
            let handle = w.handle();
            ChunksWrite::load(w, handle, CHOSEN.x, CHOSEN.z).unwrap();
            status::OK
        });
        drop(worlds);
        // The ticket of the load keeps the chunk for two ticks.
        for _ in 0..2 {
            server.step_once();
        }
        let run = run.to_owned();
        aside(&mut server, move |trim| {
            let mut results = [u32::MAX];
            trim.remove_chosen(plugin, lands, &run, (1, 1), &[CHOSEN], &mut results)
                .map(|done| (done.removed, results[0]))
                .map_err(|e| e.code)
        })
    };
    assert_eq!(choose("editor", &shared).map(drop), REFUSED);
    assert_eq!(choose(FILLER, &shared), Ok((1, trim_keep::NONE)));
    for plugin in [FILLER, "editor"] {
        let run = shared.clone();
        let refused = aside(&mut server, move |trim| {
            trim.remove(plugin, lands, &run, (1, 1), vec![(CHOSEN, 0)], i64::MAX)
        });
        assert_eq!(refused.map(drop).map_err(|e| e.code), REFUSED, "{plugin}");
    }
    let mut create = |plugin: &'static str, world| {
        let made = aside(&mut server, move |trim| trim.run_create(plugin, world));
        made.map(drop).map_err(|e| e.code)
    };
    assert_eq!(create("editor", lands), REFUSED);
    assert_eq!(create(FILLER, lands), Ok(()));
    assert_eq!(create("editor", left), Ok(()));

    // Without the plugin the worlds would get no new chunks: it cannot be turned off.
    let host = server.global.plugin.plugins.clone();
    let mut worlds = lent::LentWorlds::new(&mut server);
    let off = host.turn_off(FILLER, &mut worlds, Box::new(|_| ()));
    assert!(off.unwrap_err().contains("it generates terrain"));
    drop(worlds);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
