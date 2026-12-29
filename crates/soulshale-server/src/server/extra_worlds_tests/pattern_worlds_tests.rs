//! Worlds of the generator `pattern`: they are the same after a restart without the plugin that
//! created them, never get chunks of another generator, and take their description with them.

use std::collections::BTreeMap;

use soulshale_abi::BlockPos;
use soulshale_base::ChunkPos;
use soulshale_plugin_host::GlobalWorlds as _;
use soulshale_plugin_host::api::{BlocksRead, ChunksWrite};
use soulshale_storage::backup;
use soulshale_storage::level_dat::LevelData;

use super::chosen_chunks::aside;
use super::new_world_files::CREATOR;
use super::*;
use crate::world_setup::pattern::FILE;

/// Seven blocks along X and five along Z, which 16 does not divide.
const PLOTS: &str = r#"{
    "size": [7, 5],
    "offset": [3, 0],
    "columns": [
        {"layers": [{"block": "bedrock", "height": 1}, {"block": "dirt", "height": 2}]},
        {"layers": [{"block": "bedrock", "height": 1}, {"block": "stone", "height": 3}]}
    ],
    "rows": [{"columns": [[7, 1]]}, {"repeat": 4, "columns": [[2, 1], [5, 0]]}]
}"#;

const ARENA: WorldCreator<'static> = WorldCreator {
    generator: "pattern",
    generator_settings: PLOTS,
    ..CREATOR
};

/// Bytes of every file in the folder.
type Files = BTreeMap<PathBuf, Vec<u8>>;

fn folder(dir: &Path, name: &str) -> PathBuf {
    dir.join("world/dimensions/minecraft").join(name)
}

fn files(folder: &Path) -> Files {
    let mut found = Files::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.append(&mut files(&path));
        } else {
            found.insert(path.clone(), fs::read(&path).unwrap());
        }
    }
    found
}

/// The blocks of [`PLOTS`] from the bottom up at `x`, `z`.
fn expected(x: i32, z: i32) -> [&'static str; 5] {
    let road = z.rem_euclid(5) == 0 || (x - 3).rem_euclid(7) < 2;
    if road {
        ["bedrock", "stone", "stone", "stone", "air"]
    } else {
        ["bedrock", "dirt", "dirt", "air", "air"]
    }
}

/// Every column of the `chunks` is the one of [`PLOTS`].
fn assert_pattern(server: &mut Server, world: WorldId, chunks: &[(i32, i32)]) {
    let mut worlds = lent::LentWorlds::new(server);
    worlds.lend();
    let status = worlds.with_world(u32::from(world.0), &mut |w| {
        let world = w.handle();
        for &(chunk_x, chunk_z) in chunks {
            ChunksWrite::load(w, world, chunk_x, chunk_z).unwrap();
            for (x, z) in (0..16).flat_map(|x| (0..16).map(move |z| (x, z))) {
                let (x, z) = (chunk_x * 16 + x, chunk_z * 16 + z);
                let found = [-64, -63, -62, -61, -60].map(|y| {
                    let state = BlocksRead::get(w, world, BlockPos { x, y, z }).unwrap();
                    let state = soulshale_data::block::BlockState(u16::try_from(state).unwrap());
                    state.block().name().trim_start_matches("minecraft:")
                });
                assert_eq!(found, expected(x, z), "{x} {z}");
            }
        }
        status::OK
    });
    assert_eq!(status, status::OK);
}

/// Opens the world as a plugin does in a global callback.
fn open_now(
    server: &mut Server,
    creator: &WorldCreator<'_>,
    create: bool,
) -> Result<WorldId, String> {
    let mut worlds = lent::LentWorlds::new(server);
    worlds.lend();
    let opened = worlds.open_world(creator, create);
    let index = opened.map_err(|e| e.message().to_owned())?;
    Ok(WorldId(u16::try_from(index).unwrap()))
}

/// Opened by its name alone, as after a restart without its plugin.
fn named(name: &str) -> WorldCreator<'_> {
    WorldCreator {
        name,
        generator: "",
        generator_settings: "",
        ..CREATOR
    }
}

/// The chunks beside the saved ones are generated after a restart where nobody describes the
/// pattern any more: there is no border. It is also so when the configuration switches generators,
/// and when the creation stopped before the record was in `level.dat`.
#[test]
fn a_pattern_goes_on_after_a_restart_without_its_plugin() {
    let (dir, mut server) = start("pattern-restart", "");
    let world = open_now(&mut server, &ARENA, true).unwrap();
    assert_pattern(&mut server, world, &[(0, 0), (-1, -1), (-1, 0)]);
    let settings = crate::world_setup::WorldGen::load(&folder(&dir, "arena")).unwrap();
    let settings = settings.unwrap().generator_json("minecraft:overworld");
    assert_eq!(
        settings.unwrap()["settings"]["layers"],
        serde_json::json!([])
    );
    server.shutdown();

    let switch = "[generation]\nswitch = true\n";
    for (toml, forgotten, x) in [("", false, 1), (switch, false, 2), ("", true, 3)] {
        if forgotten {
            let folder = folder(&dir, "arena");
            LevelData::new("Arena").write(&folder).unwrap();
            fs::remove_file(folder.join("level.dat_old")).unwrap();
        }
        let mut server = start_in(&dir, toml);
        // Not at once, as a plugin's `world_create` opens it.
        let opened = open(&server.services(), "Arena", world_create_flag::EXISTING).unwrap();
        let world = WorldId(u16::try_from(opened.index).unwrap());
        server.step_until_loaded(world);
        let near = [(0, 0), (-1, -1), (x, 0), (x, -1), (-1 - x, -1), (0, x)];
        assert_pattern(&mut server, world, &near);
        assert_pattern(&mut server, world, &[(1_874_000 + x, -1_874_000)]);
        server.shutdown();
        let level = LevelData::read(&folder(&dir, "arena")).unwrap().unwrap();
        let record = level.generator("minecraft:arena").unwrap();
        assert_eq!((&*record.generator, &*record.engine), ("", "pattern"));
    }
    let _ = fs::remove_dir_all(&dir);
}

/// Without its description, whole, the world stays closed on every way to open it, and all its files
/// stay as they are.
#[test]
fn a_world_without_its_description_does_not_open() {
    let (dir, mut server) = start("pattern-damaged", "");
    let world = open_now(&mut server, &ARENA, true).unwrap();
    assert_pattern(&mut server, world, &[(0, 0)]);
    server.unload_world(world, true).unwrap();
    server.shutdown();
    let mut server = start_in(&dir, "");
    let folder = folder(&dir, "arena");
    let path = folder.join(FILE);
    let whole = fs::read(&path).unwrap();
    let mut damaged = whole.clone();
    damaged[whole.len() / 2] ^= 0x10;
    for (bytes, why) in [(None, "missing"), (Some(damaged), "damaged")] {
        match bytes {
            Some(bytes) => fs::write(&path, bytes).unwrap(),
            None => fs::remove_file(&path).unwrap(),
        }
        let before = files(&folder);
        for (creator, create) in [(named("Arena"), false), (ARENA, true)] {
            let error = open_now(&mut server, &creator, create).unwrap_err();
            assert!(error.contains(FILE) && error.contains(why), "{error}");
        }
        let refused = open(&server.services(), "Arena", world_create_flag::EXISTING);
        assert_eq!(refused, Err(status::INVALID_ARGUMENT), "{why}");
        for _ in 0..5 {
            server.step_once();
        }
        let dims = &server.global.world.dimensions;
        assert!(
            dims.world("minecraft:arena")
                .is_none_or(|w| !dims.is_loaded(w))
        );
        assert!(files(&folder) == before, "{why}: a file changed");
    }
    fs::write(&path, whole).unwrap();
    let world = open_now(&mut server, &named("Arena"), false).unwrap();
    assert_pattern(&mut server, world, &[(0, 0), (1, 0)]);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// A copy, a limited one, a move and a backup have the description: each opens and goes on.
#[test]
fn copies_moves_and_backups_keep_the_pattern() {
    let (dir, mut server) = start("pattern-copies", "");
    let services = server.services();
    let caller = Caller::server();
    let world = open_now(&mut server, &ARENA, true).unwrap();
    assert_pattern(&mut server, world, &[(0, 0)]);
    let deadline = Instant::now() + WAIT;
    for (name, limit) in [("copy", 0), ("slow", 1 << 30)] {
        let source = handle(&services, world);
        services
            .snapshot_limited(&caller, source, name, limit)
            .unwrap();
        while server.global.world.dimensions.copies_worlds()
            || !folder(&dir, name).join("level.dat").is_file()
        {
            assert!(Instant::now() < deadline, "the copy ends");
            server.step_once();
        }
    }
    server.unload_world(world, true).unwrap();
    services.move_world(&caller, "Arena", "kept").unwrap();
    assert!(server.start_backup(None).is_ok());
    while server.backup_running() {
        assert!(Instant::now() < deadline, "the backup ends");
        server.step_once();
    }
    let archive = backup::resolve(&dir.join("backups"), "world", "latest").unwrap();
    backup::restore(&archive.path, &dir.join("restored"), false).unwrap();
    let kept = fs::read(folder(&dir, "kept").join(FILE)).unwrap();
    for name in ["copy", "slow", "kept"] {
        let world = open_now(&mut server, &named(name), false).unwrap();
        assert_pattern(&mut server, world, &[(0, 0), (-1, 0), (5, 5)]);
        let saved = fs::read(folder(&dir.join("restored"), name).join(FILE)).unwrap();
        assert_eq!(saved, kept, "{name}");
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// Any plugin removes the chunks it chooses: they come back the same. The rules of a trim, which
/// would take a building of plain blocks for the pattern, are refused.
#[test]
fn chosen_chunks_of_a_pattern_come_back_the_same() {
    use soulshale_abi::trim::trim_keep;
    let (dir, mut server) = start("pattern-trim", "");
    server.set_pause_when_empty(0);
    let world = open_now(&mut server, &ARENA, true).unwrap();
    assert_pattern(&mut server, world, &[(40, 40)]);
    for _ in 0..5 {
        server.step_once();
    }
    let run = aside(&mut server, move |trim| {
        assert_eq!(trim.generator(world).unwrap(), "pattern");
        let run = trim.run_create("editor", world).unwrap();
        let chunk = ChunkPos::new(40, 40);
        let refused = trim.remove("editor", world, &run, (1, 1), vec![(chunk, 0)], 0);
        assert_eq!(
            refused.map(drop).map_err(|e| e.code),
            Err(status::UNSUPPORTED)
        );
        let mut results = [u32::MAX];
        let done = trim.remove_chosen("editor", world, &run, (1, 1), &[chunk], &mut results);
        assert_eq!((done.unwrap().removed, results), (1, [trim_keep::NONE]));
        run
    });
    aside(&mut server, move |trim| {
        let done = trim.restore("editor", world, &run, 0).unwrap();
        assert_eq!((done.restored, done.present), (1, 0));
    });
    assert_pattern(&mut server, world, &[(40, 40), (41, 40)]);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// With the Vanilla data pack: columns beside each other have their own biomes, also at the border
/// of two chunks and at negative positions, before and after they were saved.
#[cfg(unix)]
#[test]
fn every_column_has_its_own_biome() {
    // The first server of a process sets how many biomes its chunks can hold
    // (`soulshale_chunk::facts`): the others of these tests have no Vanilla data pack.
    if !own_process::is_own(module_path!(), "every_column_has_its_own_biome") {
        return;
    }
    let dir = new_dir("pattern-biomes");
    let mut server = plugin_data_packs_tests::start_vanilla(&dir);
    let stripes = r#"{"size":[3,1],"columns":[{"biome":"desert","layers":[]},{"biome":"jungle","layers":[]},{"layers":[]}],"rows":[{"columns":[[1,0],[1,1],[1,2]]}]}"#;
    let creator = WorldCreator {
        generator_settings: stripes,
        ..ARENA
    };
    for creator in [creator, named("Arena")] {
        let world = open_now(&mut server, &creator, true).unwrap();
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        worlds.with_world(u32::from(world.0), &mut |w| {
            let world = w.handle();
            for chunk in [-1, 0] {
                ChunksWrite::load(w, world, chunk, 0).unwrap();
            }
            for x in -16..16_i32 {
                let at = BlockPos { x, y: 70, z: 9 };
                let biome = BlocksRead::biome(w, world, at).unwrap();
                let names = ["desert", "jungle", "plains"];
                let index = usize::try_from(x.rem_euclid(3)).unwrap();
                let expected = format!("minecraft:{}", names[index]);
                let found = soulshale_plugin_host::api::keys::name(biome);
                assert_eq!(found, Some(&*expected), "{x}");
            }
            status::OK
        });
        drop(worlds);
        server.unload_world(world, true).unwrap();
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
