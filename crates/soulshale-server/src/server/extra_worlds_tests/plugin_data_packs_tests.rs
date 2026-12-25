//! What a plugin gets from the server's data packs, on a server with the Vanilla data pack: the tags
//! in use after `/reload` and trees planned on blocks of no world; and which of its suggestions the
//! console sees.
//!
//! The Vanilla pack is extracted from the pinned server jar into `$SOULSHALE_CACHE` (default
//! `<workspace>/target/vanilla-cache`); `$SOULSHALE_SERVER_JAR` is used instead of a download.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use soulshale_plugin::abi::worlds::{FeatureSpec, feature_flag};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{ArgType, BlockState, ErrorCode, Feature, abi, raw, tag_entries};

use super::*;

const BLOCKS: &str = "minecraft:block";
const BIOMES: &str = "minecraft:worldgen/biome";
const TAG: &str = "trial:some";

/// The block and the biome tag as `ResourcesReloaded` found them, each time.
static SEEN: Mutex<Vec<[Vec<String>; 2]>> = Mutex::new(Vec::new());

/// Which tick events' handlers read a block: 1 the start's, 2 the end's.
static READ: AtomicU32 = AtomicU32::new(0);

/// Reads a block of the overworld in an event of no world.
fn read_spawn(ctx: &Ctx<'_>) -> Result<()> {
    let spawn = BlockPos { x: 0, y: 64, z: 0 };
    ctx.world(World::find("overworld")?.0).block(spawn)?;
    Ok(())
}

struct Reader;

impl Plugin for Reader {
    fn load(load: &mut Load<Self>) -> Result<Self> {
        load.on::<event::TickStart>().handle(|_, ctx, _| {
            read_spawn(ctx)?;
            READ.fetch_or(1, Relaxed);
            Ok(())
        })?;
        load.on::<event::TickEnd>().handle(|_, ctx, _| {
            read_spawn(ctx)?;
            READ.fetch_or(2, Relaxed);
            Ok(())
        })?;
        load.on::<event::ResourcesReloaded>().handle(|_, ctx, _| {
            read_spawn(ctx)?;
            let tags = [tag_entries(BLOCKS, TAG)?, tag_entries(BIOMES, TAG)?];
            assert!(soulshale_plugin::registry_tags(BLOCKS)?.contains(&TAG.to_owned()));
            SEEN.lock().unwrap().push(tags);
            Ok(())
        })?;
        load.command(Command::literal("plan").executes(|_, _, _| {
            plan_trees()?;
            Ok(1)
        }))?;
        load.command(Command::literal("pick").then(
            Command::argument("what", ArgType::GreedyString).suggests(|_, _, request| {
                if request.remaining().contains('%') {
                    request.show_all()?;
                }
                Ok(["minecraft:stone", "50%stone,dirt"]
                    .map(str::to_owned)
                    .into())
            }),
        ))?;
        Ok(Self)
    }
}

/// Whether `/plan` came to its end.
static PLANNED: Mutex<bool> = Mutex::new(false);

/// An oak on a dirt floor of 3 by 3 chunks: as SDK 2.0.0 asks for it (without `CAPTURE`), as the
/// SDK does now, and without a seed.
fn plan_trees() -> Result<()> {
    let (dirt, air) = (BlockState::parse("dirt")?.0, BlockState::parse("air")?.0);
    let mut states = vec![air; 48 * 48 * 32];
    states[..48 * 48].fill(dirt);
    let min = BlockPos { x: 0, y: 64, z: 0 };
    let origin = BlockPos {
        x: 24,
        y: 65,
        z: 24,
    };
    let oak = Feature::new("minecraft:oak");
    let at = |(pos, state): (BlockPos, BlockState)| ([pos.x, pos.y, pos.z], state);
    let planned: Vec<_> = oak
        .seed(7)
        .plan(origin, min, &states)?
        .into_iter()
        .map(at)
        .collect();
    let trunk = at((origin, BlockState::parse("oak_log")?));
    assert!(planned.contains(&trunk), "{planned:?}");
    let unseeded = oak.plan(origin, min, &states).unwrap_err();
    assert_eq!(unseeded.code(), ErrorCode::InvalidArgument);

    let spec = FeatureSpec {
        size: abi::size_of::<FeatureSpec>(),
        feature: abi::Str::new("minecraft:oak"),
        origin,
        flags: feature_flag::SEEDED,
        seed: 7,
    };
    let mut blocks = Vec::new();
    // SAFETY: the record's string is static.
    unsafe {
        raw::worlds::plan_feature(&spec, min, &states, &mut |b| {
            blocks.push(at((b.pos, BlockState(b.state))));
        })?;
    }
    assert_eq!(blocks, planned);
    *PLANNED.lock().unwrap() = true;
    Ok(())
}

extern "C" fn entry() -> *const abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Reader>>()
}

/// Links the cache with the Vanilla data pack into the server folder `dir`.
pub(super) fn link_vanilla_pack(dir: &Path) {
    let cache = std::env::var_os("SOULSHALE_CACHE").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/vanilla-cache"),
        PathBuf::from,
    );
    let jar = std::env::var_os("SOULSHALE_SERVER_JAR").map(PathBuf::from);
    soulshale_datapack::vanilla::ensure_vanilla_pack(&cache, jar.as_deref())
        .expect("Vanilla data pack (set SOULSHALE_SERVER_JAR for an offline copy)");
    let cache = cache.canonicalize().unwrap();
    std::os::unix::fs::symlink(cache, dir.join("cache")).unwrap();
}

/// A server of a flat world with the Vanilla data pack.
pub(super) fn start_vanilla(dir: &Path) -> Server {
    link_vanilla_pack(dir);
    fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
    let properties = format!(
        "level-type=flat\nview-distance=2\nsimulation-distance=2\nmax-tick-time={}\n",
        2 * WAIT.as_millis()
    );
    fs::write(dir.join("server.properties"), properties).unwrap();
    fs::write(dir.join(SOULSHALE_FILE), "profile = \"vanilla\"\n").unwrap();
    let packs = |builder: &mut ServerBuilder| {
        builder.vanilla_pack(VanillaPack::Download);
    };
    start_with(dir, true, packs).expect("server starts")
}

/// [`start_vanilla`] with the plugin.
fn start_with_packs(dir: &Path) -> Server {
    let mut server = start_vanilla(dir);
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"reader\"\nname = \"reader\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"reader\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    let on = host.enable_linked("reader", &mut lent::LentWorlds::new(&mut server));
    assert_eq!(on, soulshale_plugin_host::Switched::On { pack: false });
    // The SDK's hook logs panics in the plugin's name: this test's own would not be seen.
    drop(std::panic::take_hook());
    server.step_once();
    server
}

#[test]
fn plugins_use_the_data_packs_of_the_running_server() {
    if !own_process::is_own(
        module_path!(),
        "plugins_use_the_data_packs_of_the_running_server",
    ) {
        return;
    }
    let dir = new_dir("plugin-data-packs");
    let mut server = start_with_packs(&dir);

    server.step_once();
    assert_eq!(READ.load(Relaxed), 3, "the tick events read a block");

    server.run_console_command("plan");
    assert!(*PLANNED.lock().unwrap(), "the trees are planned");

    let pack = dir.join("world/datapacks/trial");
    let tags = pack.join("data/trial/tags");
    fs::create_dir_all(tags.join("block")).unwrap();
    fs::create_dir_all(tags.join("worldgen/biome")).unwrap();
    let meta = r#"{"pack": {"description": "T", "min_format": 100, "max_format": 9999}}"#;
    fs::write(pack.join("pack.mcmeta"), meta).unwrap();
    for (block, biome) in [("stone", "plains"), ("gold_block", "desert")] {
        let tag = |entry: &str| format!(r#"{{"values": ["{entry}"]}}"#);
        fs::write(tags.join("block/some.json"), tag(block)).unwrap();
        fs::write(tags.join("worldgen/biome/some.json"), tag(biome)).unwrap();
        let old = server.global.world.game();
        server.run_console_command("reload");
        server.step_once();
        // Worlds that tick one after another have the new data too.
        let new = server.global.world.game();
        assert!(!Arc::ptr_eq(&old, &new));
        let Worlds::Sequential(worlds) = &server.worlds else {
            panic!("sequential worlds");
        };
        for world in worlds.iter().flatten() {
            let data = world.level().game_data_arc();
            assert!(Arc::ptr_eq(data.unwrap(), &new), "{}", world.dimension());
        }
        let seen = std::mem::take(&mut *SEEN.lock().unwrap());
        let expected = [block, biome].map(|e| vec![format!("minecraft:{e}")]);
        assert_eq!(seen, [expected]);
    }

    let ask = |input: &str| {
        let global = server.global.parts();
        crate::commands::console_suggestions(&global, &*server.frame, input).1
    };
    assert_eq!(ask("pick sto"), ["minecraft:stone"]);
    assert_eq!(
        ask("pick 50%stone,di"),
        ["50%stone,dirt", "minecraft:stone"]
    );
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
