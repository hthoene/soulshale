//! A serialized plugin that handles structure generation loads chunks in its own calls.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use soulshale_base::{BlockPos, ChunkPos};
use soulshale_chunk::slots::{
    ChunkGenerator, ChunkGeneratorProvider, ChunkStatus, FlatGenerator, Neighbours, ProtoChunk,
    StructureDecision, StructureHook, StructurePart, WorldInfo, step_given_up,
};
use soulshale_plugin::event::Event as _;
use soulshale_plugin::{Command, ErrorCode, Load, Owner, Plugin, World, event, scheduler};

use super::*;
use crate::server::builder::GeneratorWrap;

/// The chunks each call loads, far from each other: workers and the loading thread itself run
/// their jobs.
const CHUNKS: i32 = 12;
const HANDLER_Z: i32 = 300;
const TASK_Z: i32 = 400;

/// The structure events the plugin got.
static ASKED: AtomicU32 = AtomicU32::new(0);
/// What the plugin's loads answered.
static LOADS: Mutex<Vec<Result<(), ErrorCode>>> = Mutex::new(Vec::new());
/// Whether the structure of a chunk was left out, for each chunk whose step was not given up.
static LEFT_OUT: Mutex<Option<HashMap<ChunkPos, bool>>> = Mutex::new(None);

/// Flat chunks with a structure in each.
struct Towns {
    flat: FlatGenerator,
    hook: Mutex<Option<Arc<dyn StructureHook>>>,
}

impl ChunkGenerator for Towns {
    fn new_chunk(&self, pos: ChunkPos) -> ProtoChunk {
        self.flat.new_chunk(pos)
    }

    fn generate(
        &self,
        status: ChunkStatus,
        targets: &mut [ProtoChunk],
        neighbours: &mut Neighbours<'_>,
    ) {
        self.flat.generate(status, targets, neighbours);
        let hook = self.hook.lock().unwrap().clone();
        let Some(hook) = hook.filter(|h| status == ChunkStatus::Features && h.wants()) else {
            return;
        };
        for chunk in targets {
            let at = BlockPos::new(chunk.pos.x << 4, 0, chunk.pos.z << 4);
            let decision = hook.placing(&StructurePart {
                structure: "minecraft:village_plains",
                chunk: chunk.pos,
                bounds: (at, at),
            });
            if !step_given_up() {
                let left_out = matches!(decision, StructureDecision::Skip);
                let mut chunks = LEFT_OUT.lock().unwrap();
                chunks.get_or_insert_default().insert(chunk.pos, left_out);
            }
        }
    }

    fn set_structure_hook(&self, hook: Arc<dyn StructureHook>) {
        *self.hook.lock().unwrap() = Some(hook);
    }
}

struct TownsProvider;

impl ChunkGeneratorProvider for TownsProvider {
    fn create(&self, world: &WorldInfo) -> std::result::Result<Arc<dyn ChunkGenerator>, String> {
        Ok(Arc::new(Towns {
            flat: FlatGenerator::classic(world),
            hook: Mutex::new(None),
        }))
    }
}

/// Protects the world from structures.
struct Guard;

fn load_row(ctx: &soulshale_plugin::Ctx<'_>, z: i32) -> soulshale_plugin::Result<()> {
    let world = ctx.world(World::find("world")?.0);
    for i in 0..CHUNKS {
        let loaded = world.load_chunk(100 + i * 40, z).map_err(|e| e.code());
        LOADS.lock().unwrap().push(loaded);
    }
    Ok(())
}

impl Plugin for Guard {
    fn load(load: &mut Load<Self>) -> soulshale_plugin::Result<Self> {
        load.on::<event::StructureGenerate>().handle(|_, _, e| {
            ASKED.fetch_add(1, Relaxed);
            e.cancel();
            Ok(())
        })?;
        load.command(Command::literal("in-handler").executes(|_, ctx, _| {
            load_row(ctx, HANDLER_Z)?;
            Ok(1)
        }))?;
        // A task has the plugin's lock, but not its state.
        load.command(Command::literal("in-task").executes(|_, _, _| {
            let world = World::find("world")?.0;
            scheduler::run_on(Owner::World(world), 0, |ctx| load_row(ctx, TASK_Z))?;
            Ok(1)
        }))?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Guard>>()
}

#[test]
fn a_plugin_that_handles_structures_loads_chunks_in_its_calls() {
    let name = "a_plugin_that_handles_structures_loads_chunks_in_its_calls";
    if !own_process::is_own(module_path!(), name) {
        return;
    }
    let dir = new_dir("structure-events");
    write_config(&dir, "");
    let manifest = "id = \"guard\"\nname = \"guard\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"guard\"\n";
    let mut server = start_with(&dir, true, |b| {
        b.linked = Some((manifest, entry));
        b.wrap_generator = Some(GeneratorWrap(Box::new(|_| Box::new(TownsProvider))));
    })
    .unwrap();
    // The SDK's hook logs panics in the plugin's name: this test's own would not be seen.
    drop(std::panic::take_hook());
    server.step_once();
    let started = Instant::now();

    // The task can be asked while it waits: every chunk loads, without its structure.
    ASKED.store(0, Relaxed);
    server.run_console_command("in-task");
    server.step_once();
    server.step_once();
    let loads = std::mem::take(&mut *LOADS.lock().unwrap());
    assert_eq!(loads, vec![Ok(()); usize::try_from(CHUNKS).unwrap()]);
    assert!(ASKED.load(Relaxed) >= u32::try_from(CHUNKS).unwrap());

    // The handler has the plugin's state: its loads fail, and no structure comes unasked.
    server.run_console_command("in-handler");
    let loads = std::mem::take(&mut *LOADS.lock().unwrap());
    let failed = Err(ErrorCode::NotLoaded);
    assert_eq!(loads, vec![failed; usize::try_from(CHUNKS).unwrap()]);
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "no load stalls"
    );

    // Afterwards the same chunks load, and the plugin is asked.
    LEFT_OUT
        .lock()
        .unwrap()
        .get_or_insert_default()
        .retain(|pos, _| pos.z < HANDLER_Z - 50);
    let Worlds::Sequential(worlds) = &mut server.worlds else {
        unreachable!("sequential test server")
    };
    let level = worlds[0].as_mut().unwrap().level_mut();
    for i in 0..CHUNKS {
        let pos = ChunkPos::new(100 + i * 40, HANDLER_Z);
        level.load_chunk(pos);
        assert!(level.chunks.is_full(pos), "{pos:?}");
        let left_out = LEFT_OUT
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .get(&pos)
            .copied();
        assert_eq!(left_out, Some(true), "{pos:?}");
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
