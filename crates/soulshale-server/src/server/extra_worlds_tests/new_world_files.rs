//! The files of a world a plugin creates: there at once, on the disk later, and a power failure
//! between the two leaves a world that loads or none.

use soulshale_plugin_host::GlobalWorlds;

use super::*;

mod generator_settings;

const CREATOR: WorldCreator<'static> = WorldCreator {
    name: "Arena",
    environment: environment::NORMAL,
    generator: "void",
    generator_settings: "",
    seed: Some(7),
    structures: false,
    bonus_chest: false,
    dimension_type: "",
    spawn: Some(([0.0, 80.0, 0.0], 0.0)),
    base: "",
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
