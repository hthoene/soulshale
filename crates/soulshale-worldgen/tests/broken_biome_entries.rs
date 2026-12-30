//! Broken entries of a biome are logged once, however many generators read the biome.

mod common;

use std::fs;
use std::sync::{Arc, Mutex};

use common::dimension::Dimension;
use serde_json::{Value, json};

static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Errors;

impl log::Log for Errors {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        if record.level() == log::Level::Error {
            LINES.lock().unwrap().push(record.args().to_string());
        }
    }

    fn flush(&self) {}
}

#[test]
fn each_broken_entry_is_logged_once_per_load() {
    log::set_logger(&Errors).unwrap();
    log::set_max_level(log::LevelFilter::Error);
    let vanilla = common::own_packs();
    let biomes = vanilla.registry("minecraft:worldgen/biome").unwrap();
    let folder = std::env::temp_dir().join(format!("ss-broken-biome-{}", std::process::id()));
    let files = folder.join("data/minecraft/worldgen/biome");
    fs::create_dir_all(&files).unwrap();
    let meta = json!({"pack": {"description": "", "min_format": 1, "max_format": 9999}});
    fs::write(folder.join("pack.mcmeta"), meta.to_string()).unwrap();
    for name in ["plains", "desert"] {
        let entry = biomes.get(&format!("minecraft:{name}")).unwrap();
        let mut biome: Value = serde_json::from_str(entry.json.get()).unwrap();
        biome["carvers"] = json!([5]);
        biome["features"] = json!([[{"feature": "minecraft:ore_dirt"}, 6], 7]);
        fs::write(files.join(format!("{name}.json")), biome.to_string()).unwrap();
    }
    let packs = common::packs_with(&folder);
    let again = packs.reload(packs.packs()).unwrap();
    fs::remove_dir_all(&folder).unwrap();
    for packs in [&Arc::new(packs), &Arc::new(again)] {
        std::thread::scope(|scope| {
            for _ in 0..3 {
                scope.spawn(move || Dimension::new("plains", packs, 1));
            }
        });
        let lines = std::mem::take(&mut *LINES.lock().unwrap());
        for biome in ["plains", "desert"] {
            let start = format!("biome minecraft:{biome}: ");
            let of = lines.iter().filter(|l| l.starts_with(&start)).count();
            assert_eq!(of, 4, "{lines:#?}");
        }
        assert_eq!(lines.len(), 8, "{lines:#?}");
    }
}
