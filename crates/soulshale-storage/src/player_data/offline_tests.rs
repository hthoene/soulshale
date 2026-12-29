use std::path::PathBuf;
use std::sync::mpsc;

use super::super::{
    MenuReturn, PlayerDataStoreProvider as _, PlayerDataWorld, PlayerFilesProvider,
};
use super::*;
use crate::writer::FileWriter;

const PLAYER: u128 = 0x2880;

fn temp(name: &str) -> PathBuf {
    let dir = soulshale_platform::env::temp_dir().join(format!(
        "soulshale-offline-{name}-{}",
        soulshale_platform::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn items(name: &str) -> Tag {
    let item = Compound::new().with("id", name).with("count", 1);
    Tag::List(List(vec![Tag::Compound(item)]))
}

/// A whole record of this version with one item.
fn record(item: &str) -> Compound {
    Compound::new()
        .with("DataVersion", soulshale_data::version::DATA_VERSION)
        .with("Pos", List([1.0, 70.0, 2.0].map(Tag::Double).to_vec()))
        .with("Inventory", items(item))
}

fn whole(root: Compound) -> WholeRecord {
    WholeRecord::new(root).unwrap()
}

/// What a player has on it when it quits.
fn wears(armour: &'static str) -> impl FnOnce(&mut PlayerData) + Clone + Send + 'static {
    move |data| {
        data.other.insert("Inventory", items("minecraft:dirt"));
        data.other.insert("equipment", items(armour));
    }
}

/// A merge keeps the armour of the old record, a replacement leaves nothing of it, also when the
/// save of the player that just left still waits for the disk.
#[test]
fn a_replacement_leaves_nothing_of_the_record_before() {
    let dir = temp("replace");
    let writer = FileWriter::start().unwrap();
    let store = PlayerDataStore::files(&dir).with_writer(writer.clone());
    let quits = || {
        store.joined(PLAYER, None, "Steve");
        let (go, wait) = mpsc::channel::<()>();
        writer.submit(move || wait.recv().unwrap());
        store.save_json(JsonFile::Stats, PLAYER, "{\"old\":1}".to_owned());
        store.save_live(PLAYER, true, wears("minecraft:diamond_helmet"));
        store.left(PLAYER);
        go
    };
    let go = quits();
    assert!(store.merge_offline(PLAYER, record("minecraft:stone"), || false));
    go.send(()).unwrap();
    let merged = store.load_nbt(PLAYER).unwrap().unwrap();
    assert!(merged.get("equipment").is_some());

    let go = quits();
    let new = whole(record("minecraft:stone"));
    assert!(store.replace_offline(PLAYER, new, || false));
    let stats = "{\"stats\":{},\"DataVersion\":4000}";
    assert!(store.replace_json_offline(JsonFile::Stats, PLAYER, stats.to_owned(), || false));
    go.send(()).unwrap();
    for store in [&store, &PlayerDataStore::files(&dir)] {
        let join = store.load_join(PLAYER).unwrap();
        let data = join.data.unwrap();
        assert_eq!(data.other.get("equipment"), None, "the armour is doubled");
        assert_eq!(data.other.get("Inventory"), Some(&items("minecraft:stone")));
        assert_eq!(data.pos, [1.0, 70.0, 2.0]);
        assert_eq!(join.stats.as_deref(), Some(stats));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The live state of a player that joins or is online is not written over, and a change that could
/// miss the last save of a stop is not accepted.
#[test]
fn records_are_not_replaced_while_the_player_joins_or_the_server_ended() {
    let dir = temp("refused");
    let store = PlayerDataStore::files(&dir).with_writer(FileWriter::start().unwrap());
    let replace = |online: bool| {
        let new = whole(record("minecraft:stone"));
        let text = "{\"DataVersion\":4000}".to_owned();
        let data = store.replace_offline(PLAYER, new, || online);
        let json = store.replace_json_offline(JsonFile::Advancements, PLAYER, text, || online);
        assert_eq!(data, json);
        data
    };
    let joining = store.joining(PLAYER);
    assert!(!replace(false), "it joins");
    drop(joining);
    assert!(!replace(true), "it is online");
    assert_eq!(store.load(PLAYER).unwrap(), None);
    let none = store.load_json(JsonFile::Advancements, PLAYER).unwrap();
    assert_eq!(none, None);
    assert!(replace(false));
    assert!(store.load(PLAYER).unwrap().is_some());
    store.end_offline_changes();
    assert!(!replace(false), "the last save is over");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Items of a menu that the server gave back once are not given back again to a replaced record,
/// and what another server says about its own does not count.
#[test]
fn a_replaced_record_keeps_the_receipt_of_this_server() {
    let dir = temp("receipt");
    let store = PlayerDataStore::files(&dir).with_writer(FileWriter::start().unwrap());
    let give = |id| store.commit_menu_return(PLAYER, id, Some(wears("minecraft:stick")));
    assert_eq!(give(42).unwrap(), MenuReturn::Committed);
    let other = record("minecraft:stone")
        .with(MENU_RETURN, Tag::uuid(43))
        .with(crate::set_aside::MARK, "of another server");
    assert!(store.replace_offline(PLAYER, whole(other), || false));
    assert_eq!(give(42).unwrap(), MenuReturn::AlreadyCommitted);
    let saved = store.load_nbt(PLAYER).unwrap().unwrap();
    assert_eq!(saved.get("equipment"), None);
    assert_eq!(saved.get(crate::set_aside::MARK), None);
    assert_eq!(give(43).unwrap(), MenuReturn::Committed);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Whatever is accepted can be read by the next join; the rest is refused before it is written.
#[test]
fn records_the_next_join_cannot_read_are_refused() {
    let version = |v: i32| record("minecraft:stone").with("DataVersion", v);
    let now = soulshale_data::version::DATA_VERSION;
    for (why, root) in [
        ("newer", version(now + 1)),
        ("too old", version(100)),
        ("no version", Compound::new().with("Inventory", items("a"))),
        ("a part", Compound::new().with("DataVersion", now)),
        (
            "no inventory",
            record("a").with("Inventory", Compound::new()),
        ),
    ] {
        assert!(WholeRecord::new(root).is_err(), "{why}");
    }
    // Upgraded as at a join: 1.20.4 had counts as `Count`.
    let stack = Compound::new()
        .with("Slot", Tag::Byte(0))
        .with("id", "minecraft:stone")
        .with("Count", Tag::Byte(3));
    let old = version(3700).with("Inventory", List(vec![Tag::Compound(stack)]));
    let new = whole(old).map(|root| root).0;
    let inventory = format!("{:?}", new.other.get("Inventory"));
    assert!(inventory.contains("\"count\""), "{inventory}");

    let stats = JsonFile::Stats;
    assert!(check_json(stats, &format!("{{\"stats\":{{}},\"DataVersion\":{now}}}")).is_ok());
    for text in [
        "",
        "[]",
        "{\"stats\":{}}",
        "{\"DataVersion\":4000}",
        &format!("{{\"stats\":{{}},\"DataVersion\":{}}}", now + 1),
    ] {
        assert!(check_json(stats, text).is_err(), "{text}");
    }
}

/// A join that failed because the records could not be read leaves nothing behind that would keep a
/// plugin from replacing them.
#[test]
fn a_replacement_is_written_after_a_join_that_could_not_read() {
    let dir = temp("unread");
    let world = PlayerDataWorld {
        level_name: "world",
        level_dir: &dir,
    };
    let records = PlayerFilesProvider.open(&world).unwrap();
    let store = PlayerDataStore::new(records).with_writer(FileWriter::start().unwrap());
    // A folder in the place of the file cannot be read.
    let file = dir
        .join("players/stats")
        .join(format!("{}.json", super::super::uuid_string(PLAYER)));
    std::fs::create_dir_all(&file).unwrap();
    assert!(store.load_join(PLAYER).is_err());
    std::fs::remove_dir(&file).unwrap();
    let new = whole(record("minecraft:stone"));
    assert!(store.replace_offline(PLAYER, new, || false));
    assert!(store.load(PLAYER).unwrap().is_some());
    let _ = std::fs::remove_dir_all(&dir);
}
