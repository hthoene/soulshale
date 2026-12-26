//! Worlds opened again in the callback that unloads them, and copies under another folder name.

use soulshale_plugin_host::GlobalWorlds;

use super::*;

/// `unload` and `create` (or `open`) of the same world without a tick between them: it opens
/// again, also when the unload saves nothing.
#[test]
fn a_world_opens_again_in_the_tick_of_its_unload() {
    let (dir, mut server) = start("reopened", "");
    server.set_pause_when_empty(0);
    let services = server.services();
    let dims = server.global.world.dimensions.clone();
    let first = open(&services, "twice", 0).unwrap();
    let id = WorldId(u16::try_from(first.index).unwrap());
    server.step_until_loaded(id);
    for (save, at_once) in [(true, false), (false, false), (true, true), (false, true)] {
        let case = format!("save {save}, at once {at_once}");
        let before = handle(&services, id);
        services.unload(&Caller::server(), before, save).unwrap();
        if at_once {
            let mut worlds = lent::LentWorlds::new(&mut server);
            worlds.lend();
            let creator = unload_writes::creator("twice");
            assert_eq!(worlds.open_world(&creator, false), Ok(before.index));
        } else {
            open(&services, "twice", world_create_flag::EXISTING).unwrap();
        }
        let deadline = Instant::now() + WAIT;
        while dims.generation(id) == Some(before.generation) || !dims.is_loaded(id) {
            assert!(Instant::now() < deadline, "{case}: it opens again");
            server.step_once();
        }
        for _ in 0..5 {
            server.step_once();
        }
        assert!(dims.is_loaded(id) && dims.closing(id).is_none(), "{case}");
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// A world in a folder of its own whose settings name only itself, as older versions saved it,
/// opens under the name of its copy, with its chunks, seed and generator.
#[test]
fn a_copy_of_a_world_opens_under_another_name() {
    use crate::world_setup::WorldGen;
    use soulshale_storage::level_dat::{GeneratorRecord, LevelData, Spawn};

    let (dir, mut server) = start("renamed-copy", "");
    let copy = dir.join("older2");
    let older = "minecraft:older";
    WorldGen::create_single(
        &copy,
        (older, "minecraft:the_nether"),
        None,
        41,
        (false, false),
    )
    .unwrap();
    let mut level = LevelData::new("older");
    level.initialized = true;
    level.spawn = Some(Spawn {
        dimension: older.to_owned(),
        pos: [3, 70, 4],
        yaw: 0.0,
        pitch: 0.0,
    });
    let stored = GeneratorRecord {
        generator: String::new(),
        engine: "from later".to_owned(),
        replaced: String::new(),
    };
    level.set_generator(older, &stored);
    level.write(&copy).unwrap();
    let mut worlds = lent::LentWorlds::new(&mut server);
    worlds.lend();
    let creator = unload_writes::creator("older2");
    let refused = worlds.open_world(&creator, false).unwrap_err();
    assert!(refused.message().contains("from later"), "{refused:?}");

    let exact = GeneratorRecord {
        engine: "exact".to_owned(),
        ..stored
    };
    level.set_generator(older, &exact);
    level.write(&copy).unwrap();
    let index = worlds.open_world(&creator, false).unwrap();
    drop(worlds);
    let id = WorldId(u16::try_from(index).unwrap());
    let dims = &server.global.world.dimensions;
    assert_eq!(dims.seed(id), Some(41));
    assert_eq!(dims.extra_environment(id), Some(Environment::Nether));
    let chunks = soulshale_storage::dimension_dir(&copy, older);
    assert_eq!(dims.dir(id).as_deref(), Some(&chunks));
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
