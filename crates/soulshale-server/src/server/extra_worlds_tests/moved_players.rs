//! A plugin that moves players between servers: it replaces the records of players that are not
//! here, up to the last save of a stop, and hears once all are on the disk. Then it reads their
//! last state.

use soulshale_nbt::{Compound, List, Tag};
use soulshale_plugin::server::LastSave;
use soulshale_plugin::{
    Concurrent, ConcurrentPlugin, Ctx, ErrorCode, Load, OfflinePlayer, Result, abi,
};
use soulshale_storage::player_data::{PlayerFiles, PlayerRecordStore as _};

use super::held_stops::play;
use super::*;

/// The player of [`play`], with 7 levels.
const ONLINE: u128 = 0x2578;
const AWAY: u128 = 0x2880;
const STATS: &str =
    "{\"stats\":{\"minecraft:custom\":{\"minecraft:jump\":3}},\"DataVersion\":4000}";

static FOLDER: Mutex<Option<PathBuf>> = Mutex::new(None);
/// How the save ended, what the disk had then, and the answers of the server to other calls.
type Heard = (LastSave, Option<i64>, bool, [Option<ErrorCode>; 2]);
/// The level and diamonds of the online player, its statistics and advancements, and the level of
/// the one that is away, as the server gave them after the last save.
type Read = (
    Result<Option<(i64, usize)>>,
    [Result<Option<String>>; 2],
    Result<Option<(i64, usize)>>,
);
static READ: Mutex<Option<Read>> = Mutex::new(None);
static HEARD: Mutex<Option<Heard>> = Mutex::new(None);

struct Mover;

fn player(uuid: u128) -> OfflinePlayer {
    OfflinePlayer::of(Uuid::from_u128(uuid))
}

fn record() -> Vec<u8> {
    let root = Compound::new()
        .with("DataVersion", soulshale_data::version::DATA_VERSION)
        .with("Pos", List([1.0, 70.0, 2.0].map(Tag::Double).to_vec()))
        .with("Inventory", List(Vec::new()))
        .with("XpLevel", 9);
    let mut out = Vec::new();
    soulshale_nbt::write::write_named("", &root, &mut out).unwrap();
    out
}

fn code<T>(result: Result<T>) -> Option<ErrorCode> {
    result.err().map(|e| e.code())
}

fn saved_level(uuid: u128) -> Option<i64> {
    let folder = FOLDER.lock().unwrap().clone().unwrap();
    let data = PlayerFiles::new(&folder).read_data(uuid).unwrap()?;
    data.get("XpLevel")?.as_i64()
}

/// The level and the diamonds in the saved data the server gives.
fn given(uuid: u128) -> Result<Option<(i64, usize)>> {
    Ok(player(uuid).saved_data()?.map(|nbt| {
        let mut budget = soulshale_nbt::read::Budget::file();
        let data = soulshale_nbt::read::read_named(&mut &nbt[..], &mut budget).unwrap();
        let level = data.get("XpLevel").and_then(Tag::as_i64).unwrap();
        let Some(Tag::List(items)) = data.get("Inventory") else {
            panic!("no inventory");
        };
        let diamonds = format!("{items:?}").matches("minecraft:diamond").count();
        (level, diamonds)
    }))
}

impl ConcurrentPlugin for Mover {
    fn load(_: &mut Load<Self, Concurrent>) -> Result<Self> {
        soulshale_plugin::server::after_last_save(|save| {
            let away = saved_level(AWAY) == Some(9);
            let refused = [
                code(player(AWAY).replace_data(&record())),
                code(player(ONLINE).data_on_disk()),
            ];
            let online = player(ONLINE);
            let json = [online.saved_statistics(), online.saved_advancements()];
            *READ.lock().unwrap() = Some((given(ONLINE), json, given(AWAY)));
            *HEARD.lock().unwrap() = Some((save, saved_level(ONLINE), away, refused));
            Ok(())
        })?;
        Ok(Self)
    }

    fn disable(&self, _: &Ctx<'_>) -> Result<()> {
        // The player is online until after the plugins.
        let refused = code(player(ONLINE).replace_data(&record()));
        assert_eq!(refused, Some(ErrorCode::WrongPhase));
        let refused = code(player(ONLINE).replace_statistics(STATS));
        assert_eq!(refused, Some(ErrorCode::WrongPhase));
        assert_eq!(player(AWAY).saved_statistics()?, None);
        assert_eq!(player(AWAY).saved_advancements()?, None);
        let half = code(player(AWAY).replace_data(b"\x0a\0\0\0"));
        assert_eq!(half, Some(ErrorCode::InvalidArgument));
        player(AWAY).replace_data(&record())?;
        player(AWAY).replace_statistics(STATS)?;
        player(AWAY).replace_advancements("{\"DataVersion\":4000}")?;
        assert_eq!(player(AWAY).saved_statistics()?.as_deref(), Some(STATS));
        Ok(())
    }
}

extern "C" fn mover() -> *const abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Mover>>()
}

const MANIFEST: &str = "id = \"mover\"\nname = \"mover\"\nversion = \"1.0.0\"\napi = \"1.0\"\n\
                        library = \"mover\"\nthreading = \"concurrent\"\n";

#[test]
fn a_plugin_hears_of_the_last_save_once_all_players_are_on_the_disk() {
    let name = "a_plugin_hears_of_the_last_save_once_all_players_are_on_the_disk";
    if !own_process::is_own(module_path!(), name) {
        return;
    }
    let dir = new_dir("moved-players");
    write_config(&dir, "");
    *FOLDER.lock().unwrap() = Some(dir.join("world"));
    let mut server = start_with(&dir, true, |b| b.linked = Some((MANIFEST, mover))).unwrap();
    drop(std::panic::take_hook());
    play(&mut server);
    let (_, saved) = server.shutdown_keeping(false);
    assert!(saved);
    let heard = HEARD
        .lock()
        .unwrap()
        .take()
        .expect("the plugin hears of it");
    let (save, online, away, refused) = heard;
    assert!(save.saved && save.missing.is_empty(), "{save:?}");
    assert_eq!(online, Some(7), "the player that was online until the stop");
    assert!(away, "what the plugin replaced in `disable`");
    assert_eq!(refused, [Some(ErrorCode::Disabled); 2]);
    let (online, json, away) = READ.lock().unwrap().take().unwrap();
    assert_eq!(online.unwrap(), Some((7, 1)), "its last state");
    for json in json {
        assert!(json.unwrap().unwrap().contains("DataVersion"));
    }
    assert_eq!(away.unwrap(), Some((9, 0)));
    let _ = fs::remove_dir_all(&dir);
}

/// A world crashed, so the players keep an older save: the plugin gets an error, not that one.
#[test]
fn a_plugin_reads_no_older_state_after_a_last_save_that_failed() {
    let name = "a_plugin_reads_no_older_state_after_a_last_save_that_failed";
    if !own_process::is_own(module_path!(), name) {
        return;
    }
    let dir = new_dir("moved-players-crash");
    write_config(&dir, "");
    *FOLDER.lock().unwrap() = Some(dir.join("world"));
    let mut server = start_with(&dir, true, |b| b.linked = Some((MANIFEST, mover))).unwrap();
    drop(std::panic::take_hook());
    play(&mut server);
    super::crashes::save_and_wait(&mut server);
    server.crashed.push(WorldId(1));
    let (_, saved) = server.shutdown_keeping(false);
    assert!(!saved);
    let (save, online, ..) = HEARD.lock().unwrap().take().unwrap();
    assert!(!save.saved);
    assert_eq!(online, Some(7), "the older save is there");
    let (online, json, away) = READ.lock().unwrap().take().unwrap();
    for refused in [code(online), code(away)].into_iter().chain(json.map(code)) {
        assert_eq!(refused, Some(ErrorCode::Other));
    }
    let _ = fs::remove_dir_all(&dir);
}
