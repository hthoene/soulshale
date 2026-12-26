//! The files of a world a plugin creates: there at once, on the disk later, and a power failure
//! between the two leaves a world that loads or none.

use soulshale_plugin_host::GlobalWorlds;

use super::*;

mod generator_settings;

pub(super) const CREATOR: WorldCreator<'static> = WorldCreator {
    name: "Arena",
    environment: environment::NORMAL,
    generator: "void",
    generator_settings: "",
    seed: Some(7),
    structures: false,
    bonus_chest: false,
    dimension_type: "",
    spawn: Some(([0.0, 80.0, 0.0], [0.0; 2])),
    base: "",
    replaces: None,
    only_new: false,
};

#[test]
fn a_new_world_never_waits_for_the_disk() {
    let (dir, mut server) = start("new-world-files", "");
    let folder = dir.join("world/dimensions/minecraft/arena");
    let settings = folder.join("data/minecraft/world_gen_settings.dat");
    let marker = folder.join("soulshale-unfinished-world");
    let writer = server.global.world.level.writer().clone();
    let (release, disk) = std::sync::mpsc::channel::<()>();
    writer.submit(move || {
        let _ = disk.iter().next();
    });
    let started = Instant::now();
    let index = {
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        worlds.open_world(&CREATOR, true).unwrap()
    };
    println!("created in {:?}", started.elapsed());
    // All of it with the disk still busy.
    let id = WorldId(u16::try_from(index).unwrap());
    assert!(server.global.world.dimensions.is_loaded(id));
    assert!(folder.join("level.dat").is_file() && settings.is_file());
    assert!(marker.is_file());
    release.send(()).unwrap();
    assert!(writer.barrier());
    assert!(!marker.exists(), "finished once it is on the disk");
    server.shutdown();

    // A power failure before that: the settings never got their contents.
    fs::write(&marker, "").unwrap();
    fs::write(&settings, "").unwrap();
    let mut server = start_in(&dir, "");
    {
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        let missing = worlds.open_world(&CREATOR, false).map_err(|e| e.code);
        assert_eq!(missing, Err(status::NOT_FOUND));
        worlds.open_world(&CREATOR, true).unwrap();
    }
    server.shutdown();
    assert!(!marker.exists());
    assert!(fs::metadata(&settings).unwrap().len() > 0);
    let _ = fs::remove_dir_all(&dir);
}

/// A new world gets its id table beside the ticks, the same as every other world's, and complete
/// before its first chunk; a server killed while it wrote these files goes on with them.
#[test]
fn a_new_world_gets_its_id_table_off_the_server_thread() {
    let version = soulshale_data::version::DATA_VERSION;
    let table =
        |level: &Path| fs::read(soulshale_storage::upgrade::id_table_path(level, version)).unwrap();
    let (dir, mut server) = start("new-world-ids", "");
    let expected = table(&dir.join("world"));
    let mut spec = crate::worlds::WorldSpec::from_creator(&CREATOR).unwrap();
    let folder = |name: &str| dir.join("world/dimensions/minecraft").join(name);
    let chunks = |folder: &Path| {
        fs::read_dir(folder.join("region")).is_ok_and(|mut files| files.next().is_some())
    };
    for name in ["first", "second"] {
        name.clone_into(&mut spec.name);
        let id = server.open_world_in_background(&spec, true).unwrap();
        let folder = folder(name);
        // Its level.dat follows the table, and comes from this thread.
        assert!(!folder.join("level.dat").exists() && !chunks(&folder));
        let key = crate::worlds::dimension_key(name).unwrap();
        let deadline = Instant::now() + WAIT;
        while !folder.join("level.dat").exists() {
            assert!(server.converting.contains_key(&key) && Instant::now() < deadline);
            assert!(!chunks(&folder), "no chunk before the table");
            server.step_once();
        }
        assert!(table(&folder) == expected && !chunks(&folder));
        server.step_until_loaded(id);
    }
    server.shutdown();

    // What a kill leaves: the files up to one of these.
    let folder = folder("second");
    let files = [
        soulshale_storage::upgrade::id_table_path(&folder, version),
        soulshale_storage::format::marker_path(&folder),
        folder.join("level.dat"),
    ];
    for written in 0..files.len() {
        for stream in ["region", "entities", "poi"] {
            let _ = fs::remove_dir_all(folder.join(stream));
        }
        for file in &files[written..] {
            fs::remove_file(file).unwrap();
        }
        fs::write(folder.join("soulshale-unfinished-world"), "").unwrap();
        let mut server = start_in(&dir, "");
        let id = server.open_world_in_background(&spec, true).unwrap();
        server.step_until_loaded(id);
        assert!(table(&folder) == expected, "{written} files written");
        server.shutdown();
        assert!(files.iter().all(|f| f.is_file()), "{written} files written");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn invalid_density_rejects_world_before_saving_generator() {
    use crate::world_setup::{BuiltInGenerators, GeneratorSlot, WorldGen};
    use soulshale_storage::level_dat::{LevelData, Spawn};
    use soulshale_worldgen::parts::SharedParts;
    use soulshale_worldgen::template::StructureTemplateManager;

    let (dir, mut server) = start("invalid-density", "");
    let folder = dir.join("Broken");
    let key = "minecraft:broken";
    let generator = serde_json::json!({
        "type": "minecraft:noise",
        "biome_source": {},
        "settings": {
            "noise": {},
            "noise_router": {"temperature": {"type": "minecraft:interpolated"}}
        }
    });
    WorldGen::create_single(
        &folder,
        (key, "minecraft:overworld"),
        Some(&generator),
        37,
        (true, false),
    )
    .unwrap();
    let mut level = LevelData::new("Broken");
    level.spawn = Some(Spawn {
        dimension: key.to_owned(),
        pos: [0, 64, 0],
        yaw: 0.0,
        pitch: 0.0,
    });
    level.write(&folder).unwrap();
    let file = folder.join("level.dat");
    let before = fs::read(&file).unwrap();

    let packs = soulshale_datapack::load(&[]).unwrap();
    server.factory.generator = GeneratorSlot::BuiltIn(Arc::new(BuiltInGenerators {
        parts: Arc::new(SharedParts::new(Arc::new(StructureTemplateManager::new(
            &packs,
        )))),
        packs: Some(Arc::new(packs)),
        world_gen: WorldGen::empty(),
        created: Arc::clone(&server.factory.terrains),
        extra: Arc::clone(&server.factory.extra_gens),
        config: Arc::new(server.config.clone()),
        dense_chunks: 0,
        worldgen_cache_shift: 0,
        java_math: None,
    }));
    let spec = crate::worlds::WorldSpec::from_config(&soulshale_config::ExtraWorld::new("Broken"))
        .unwrap();
    let error = server.open_world(&spec, false).unwrap_err().to_string();
    assert!(error.contains(key), "{error}");
    assert!(
        error.contains("density function: unknown type interpolated"),
        "{error}"
    );
    assert_eq!(fs::read(file).unwrap(), before);
    assert!(!server.factory.terrains.lock().unwrap().contains_key(key));
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
