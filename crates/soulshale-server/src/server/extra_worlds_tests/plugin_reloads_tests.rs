//! Reloads and checks of data packs a plugin asks for: the number and the event with the result,
//! and what a check finds without a change to the server.

use std::sync::Mutex;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{
    ErrorCode, PackChange, PackPlace, PackProblem, abi, begin_check_packs, check_packs,
    reload_packs,
};

use super::failed_reloads::{
    BROKEN, finish_reloads, selected, start_reloading, write_folder, write_zip,
};
use super::plugin_data_packs_tests::start_vanilla;
use super::*;

/// The ends of reloads: number, whether it failed, problems.
static ENDED: Mutex<Vec<(u64, bool, Vec<PackProblem>)>> = Mutex::new(Vec::new());
/// How many `ResourcesReloaded` there were.
static RELOADED: Mutex<usize> = Mutex::new(0);

struct Watcher;

impl Plugin for Watcher {
    fn load(load: &mut Load<Self>) -> Result<Self> {
        load.on::<event::ResourcesReloaded>().handle(|_, _, _| {
            *RELOADED.lock().unwrap() += 1;
            Ok(())
        })?;
        load.on::<event::ResourcesReloadFinish>()
            .handle(|_, _, e| {
                let end = (e.number(), e.failed() != 0, e.problems());
                ENDED.lock().unwrap().push(end);
                Ok(())
            })?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Watcher>>()
}

fn enable(server: &mut Server) {
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"watcher\"\nname = \"watcher\"\nversion = \"1.0.0\"\napi = \"1.0\"\n\
                    library = \"watcher\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    host.enable_linked("watcher", &mut lent::LentWorlds::new(server));
    drop(std::panic::take_hook());
    server.step_once();
}

#[test]
fn a_plugin_gets_the_result_of_its_reload() {
    if !own_process::is_own(module_path!(), "a_plugin_gets_the_result_of_its_reload") {
        return;
    }
    let dir = new_dir("plugin-reloads");
    let packs = dir.join("world/datapacks");
    write_folder(&packs.join("old"), &[]);
    let mut server = start_reloading(&dir);
    enable(&mut server);
    let mut result = |change| {
        let number = reload_packs(change).unwrap();
        finish_reloads(&mut server);
        let mut ended = std::mem::take(&mut *ENDED.lock().unwrap());
        assert_eq!(ended.len(), 1);
        let (ended, failed, problems) = ended.remove(0);
        assert_eq!(ended, number);
        let reloaded = std::mem::take(&mut *RELOADED.lock().unwrap());
        assert_eq!(reloaded, usize::from(!failed));
        (number, failed, problems, selected(&server))
    };

    let (first, failed, problems, _) = result(PackChange::Reload);
    assert!(!failed && problems.is_empty(), "unchanged: {problems:?}");

    write_folder(&packs.join("good"), &[]);
    let (second, failed, problems, now) = result(PackChange::Enable("file/good"));
    assert!(second > first && !failed && problems.is_empty());
    assert_eq!(now, ["file/old", "file/good"]);

    write_folder(&packs.join("broken"), &[BROKEN]);
    let (_, failed, problems, now) = result(PackChange::Enable("file/broken"));
    assert!(failed);
    assert_eq!(now, ["file/old", "file/good"]);
    let [problem] = &problems[..] else {
        panic!("one problem: {problems:?}");
    };
    assert!(problem.fails_reload());
    assert_eq!(problem.id, "trial:broken");

    let place = PackPlace::Before("file/old");
    let (_, failed, _, now) = result(PackChange::EnableAt("file/good", place));
    assert!(failed, "the broken pack is a new one");
    assert_eq!(now, ["file/old", "file/good"]);

    // A pack that never loaded is a new one again.
    fs::remove_dir_all(packs.join("broken")).unwrap();
    let (_, failed, _, now) = result(PackChange::Disable("file/good"));
    assert!(!failed);
    assert_eq!(now, ["file/old"]);
    let (_, failed, _, now) = result(PackChange::EnableAt("file/good", place));
    assert!(!failed);
    assert_eq!(now, ["file/good", "file/old"]);
    let (_, failed, _, now) = result(PackChange::Disable("file/good"));
    assert!(!failed);
    assert_eq!(now, ["file/old"]);
    let refused = |change| reload_packs(change).unwrap_err().code();
    assert_eq!(refused(PackChange::Enable("file/no")), ErrorCode::NotFound);
    let place = PackPlace::After("file/good");
    let change = PackChange::EnableAt("file/old", place);
    assert_eq!(refused(change), ErrorCode::InvalidArgument);
    let file = PackChange::EnableFile(&packs);
    assert_eq!(refused(file), ErrorCode::InvalidArgument);

    // Four wait on what loads now, a fifth is refused.
    let (go, held) = std::sync::mpsc::channel::<()>();
    let packs = &server.global.systems.packs;
    packs.spawn(move || held.recv().unwrap()).unwrap();
    let four: Vec<u64> = (0..4)
        .map(|_| reload_packs(PackChange::Reload).unwrap())
        .collect();
    assert_eq!(refused(PackChange::Reload), ErrorCode::Limit);
    go.send(()).unwrap();
    finish_reloads(&mut server);
    let ended = std::mem::take(&mut *ENDED.lock().unwrap());
    let numbers: Vec<u64> = ended.iter().map(|e| e.0).collect();
    assert_eq!(numbers, four);
    reload_packs(PackChange::Reload).unwrap();
    finish_reloads(&mut server);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_check_finds_what_fails_and_changes_nothing() {
    if !own_process::is_own(
        module_path!(),
        "a_check_finds_what_fails_and_changes_nothing",
    ) {
        return;
    }
    let dir = new_dir("plugin-pack-check");
    let packs = dir.join("world/datapacks");
    fs::create_dir_all(&packs).unwrap();
    write_zip(&packs.join("used.zip"), &[]);
    let mut server = start_vanilla(&dir);
    enable(&mut server);
    let level = |server: &Server| server.global.world.level.data_pack_config().unwrap();
    let before = (selected(&server), level(&server));
    let game = server.global.world.game();

    assert_eq!(check_packs(PackChange::Reload).unwrap(), []);

    // One of the same name beside the folder, with mistakes for a reload and for a start.
    let noise = br#"{"type": "minecraft:overworld", "generator": {"type": "minecraft:noise",
        "settings": "trial:none", "biome_source": {"type": "minecraft:fixed",
        "biome": "minecraft:plains"}}}"#;
    let files: [(&str, &[u8]); 5] = [
        BROKEN,
        ("data/trial/recipe/broken.json", b"{"),
        ("data/trial/worldgen/biome/broken.json", b"{"),
        (
            "data/trial/worldgen/biome/aisle.json",
            br#"{"temperature": "warm"}"#,
        ),
        ("data/trial/dimension/cave.json", noise),
    ];
    let switched = dir.join("used.zip");
    write_zip(&switched, &files);
    let problems = check_packs(PackChange::EnableFile(&switched)).unwrap();
    let begin = |tell: std::sync::mpsc::Sender<_>| {
        begin_check_packs(PackChange::EnableFile(&switched), move |_, found| {
            tell.send(found.unwrap()).unwrap();
            Ok(())
        })
    };
    let (tell, told) = std::sync::mpsc::channel();
    let running = server.global.systems.packs.start_check().unwrap();
    assert_eq!(begin(tell.clone()).unwrap_err().code(), ErrorCode::Limit);
    drop(running);
    begin(tell).unwrap();
    let deadline = Instant::now() + WAIT;
    let found: Vec<PackProblem> = loop {
        // The ticks go on, and one of them tells the end.
        server.step_once();
        if let Ok(found) = told.try_recv() {
            break found;
        }
        assert!(Instant::now() < deadline, "the check ends");
    };
    assert_eq!(found, problems);
    assert!(told.recv().is_err(), "once");
    let of = |id: &str, registry: &str| {
        let mut found = problems.iter();
        let found = found.find(|p| p.id == id && p.registry == registry);
        found.unwrap_or_else(|| panic!("{registry} {id}: {problems:?}"))
    };
    let advancement = of("trial:broken", "minecraft:advancement");
    assert!(advancement.fails_reload() && advancement.fails_start());
    let biome = of("trial:broken", "minecraft:worldgen/biome");
    assert!(biome.fails_start() && !biome.fails_reload());
    assert_eq!(biome.file, "data/trial/worldgen/biome/broken.json");
    let aisle = of("trial:aisle", "minecraft:worldgen/biome");
    assert!(aisle.fails_start() && !aisle.fails_reload());
    let place = (&*aisle.pack, &*aisle.file);
    assert_eq!(
        place,
        ("file/used.zip", "data/trial/worldgen/biome/aisle.json")
    );
    let named = |p: &&PackProblem| p.message.contains("temperature");
    assert_eq!(problems.iter().filter(named).count(), 1, "{problems:?}");
    // Not one for each dimension, but the one that is broken itself.
    let dimensions = problems
        .iter()
        .filter(|p| p.registry == "minecraft:dimension");
    let dimensions: Vec<_> = dimensions.map(|p| (&*p.id, &*p.file)).collect();
    assert_eq!(
        dimensions,
        [("trial:cave", "data/trial/dimension/cave.json")]
    );
    assert!(of("trial:cave", "minecraft:dimension").fails_start());
    let recipe = of("trial:broken", "minecraft:recipe");
    assert!(recipe.fails_reload() && recipe.message.starts_with("EOF"));
    let place = dir.to_str().unwrap();
    assert!(
        problems.iter().all(|p| !p.message.contains(place)),
        "{problems:#?}"
    );

    server.step_once();
    assert_eq!((selected(&server), level(&server)), before);
    assert!(Arc::ptr_eq(&server.global.world.game(), &game));
    assert!(ENDED.lock().unwrap().is_empty());
    let leftover = fs::read_dir(dir.join("cache")).unwrap();
    let mut names = leftover.map(|e| e.unwrap().file_name().into_string().unwrap());
    assert!(
        names.all(|n| !n.contains("check")),
        "the check's folder is gone"
    );
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
