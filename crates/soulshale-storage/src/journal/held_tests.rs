//! A backup or copy reads the files of one moment while saves go on.

use super::*;
use crate::backup::{self, BackupSettings, Files, Format, Readers};
use crate::compression::Compression;
use crate::player_data::{PlayerFiles, PlayerRecordStore};
use crate::world_copy;
use crate::writer::FileWriter;
use crate::{IoPool, StoreSettings, blocking};
use soulshale_chunk::store::ChunkStore as _;
use soulshale_nbt::Compound;
use soulshale_platform::time::Duration;
use std::sync::mpsc;

/// A chunk in the region file 0, one in the region file 1, one in a file that comes later, and
/// one too large for an Anvil region file.
const CHUNKS: [i32; 4] = [0, 32, 64, 5];
const LARGE: i32 = 5;

struct World {
    base: PathBuf,
    level: PathBuf,
    dir: PathBuf,
    format: WorldFormat,
    writer: FileWriter,
    store: RegionStore,
    players: PlayerFiles,
    pool: IoPool,
}

fn key(x: i32) -> RecordKey {
    RecordKey::chunk(DimensionId(0), ChunkPos::new(x, 0))
}

fn record(x: i32, version: u8) -> Vec<u8> {
    let len = if x == LARGE { 1_200_000 } else { 9000 };
    // No repeated bytes, so that nothing shortens it.
    let mut bytes: Vec<u8> = (0..len as u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8 ^ version)
        .collect();
    bytes[0] = Compression::None.id();
    bytes
}

impl World {
    fn new(name: &str, format: WorldFormat) -> World {
        let base = std::env::temp_dir().join(format!(
            "soulshale-held-{name}-{}-{}",
            format.name(),
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let level = base.join("world");
        let dir = level.join("dimensions/minecraft/overworld");
        fs::create_dir_all(&dir).unwrap();
        let pool = IoPool::new(2).unwrap();
        let mut writer = FileWriter::start().unwrap();
        writer.enable_journal(&base, &level);
        let store = RegionStore::new(dir.clone(), format, StoreSettings::default(), pool.clone())
            .staged(&writer, &dir);
        let players = PlayerFiles::journaled(&level, writer.journal().unwrap().clone());
        World {
            base,
            level,
            dir,
            format,
            writer,
            store,
            players,
            pool,
        }
    }

    fn put(&self, chunks: &[i32], version: u8) {
        let records = chunks
            .iter()
            .map(|&x| (key(x), record(x, version).into()))
            .collect();
        for result in blocking::put(&self.store, records) {
            result.unwrap();
        }
        self.players.write_data(1, &state(version)).unwrap();
    }

    /// Saves as the server does; whether that ends while the copy goes on.
    fn save(&self) -> bool {
        let (told, wait) = mpsc::channel();
        self.writer.publish(move |saved| {
            let _ = told.send(saved);
        });
        wait.recv_timeout(Duration::from_secs(20)).unwrap_or(false)
    }

    fn region(&self, x: i32) -> PathBuf {
        self.dir
            .join(format!("region/r.{x}.0.{}", self.format.extension()))
    }

    fn settings(&self, format: Format) -> BackupSettings {
        BackupSettings {
            directory: self.base.join("backups"),
            keep: 0,
            compression_level: 1,
            format,
        }
    }

    fn list(&self, settings: &BackupSettings) -> (Files, HeldFiles) {
        let _paused = self.writer.pause();
        let sources = std::slice::from_ref(&self.level);
        let files = Files::list(&self.base, sources, settings, &|_| false).unwrap();
        let journal = self.writer.journal().unwrap();
        let held = journal
            .hold_files(Files::aside(settings), backup::KEEP_FREE, files.paths())
            .unwrap();
        (files, held)
    }

    /// The versions of the chunks and the player that a server finds in the server folder `base`.
    fn found(&self, base: &Path) -> ([Option<u8>; 4], Option<Compound>) {
        let level = base.join("world");
        let dir = level.join("dimensions/minecraft/overworld");
        let store = RegionStore::new(
            dir,
            self.format,
            StoreSettings::default(),
            self.pool.clone(),
        );
        let chunks = CHUNKS.map(|x| {
            let found = blocking::get(&store, &[key(x)]).pop().unwrap().unwrap()?;
            (0..20).find(|&version| *found == *record(x, version))
        });
        (chunks, PlayerFiles::new(&level).read_data(1).unwrap())
    }

    /// What a kill leaves now. The log comes first: it goes once the files have its records.
    fn after_a_kill(&self) -> ([Option<u8>; 4], Option<Compound>) {
        let image = self.base.join("image");
        let log = "world/soulshale/transfer.redo";
        fs::create_dir_all(image.join("world/soulshale")).unwrap();
        let _ = fs::copy(self.base.join(log), image.join(log));
        copy(&self.level, &image.join("world"));
        recover(&image, &image.join("world")).unwrap();
        let found = self.found(&image);
        fs::remove_dir_all(&image).unwrap();
        found
    }

    fn end(self) {
        drop(self.store);
        self.pool.shutdown();
        fs::remove_dir_all(&self.base).unwrap();
    }
}

fn state(version: u8) -> Compound {
    Compound::new().with("Inventory", i32::from(version))
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap().flatten() {
        let to = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &to);
        } else if !to.exists() {
            let _ = fs::copy(entry.path(), to);
        }
    }
}

const FORMATS: [WorldFormat; 2] = [WorldFormat::Anvil, WorldFormat::Soulshale];

/// Chunks, players and small files that change after the start are in the backup as they were, in
/// both kinds of backup, also after a trim and a removed chunk; the next backup has the new ones.
#[test]
fn a_backup_has_the_state_of_its_start() {
    for format in FORMATS {
        for kind in [Format::Incremental, Format::Zip] {
            let world = World::new(&format!("state-{kind:?}"), format);
            let small = world.level.join("data/minecraft/raids.dat");
            let write_small = |text: &'static str| {
                let small = small.clone();
                world
                    .writer
                    .submit(move || files::write_atomic(&small, text.as_bytes(), false).unwrap());
                world.writer.flush();
            };
            write_small("old");
            world.put(&[0, 32, LARGE], 1);
            assert!(world.save());
            let settings = world.settings(kind);

            // One is being read just now: a save waits for that file only, and is safe meanwhile.
            let (_, held) = world.list(&settings);
            let reading = held.take(&world.region(1)).unwrap();
            assert!(!reading.is_copy());
            world.put(&CHUNKS, 2);
            write_small("new");
            let (told, wait) = mpsc::channel();
            world.writer.publish(move |saved| told.send(saved).unwrap());
            assert!(wait.recv_timeout(Duration::from_millis(200)).is_err());
            let killed = world.after_a_kill();
            assert_eq!(killed, ([Some(2); 4], Some(state(2))), "{format:?}");
            drop(reading);
            assert!(wait.recv_timeout(Duration::from_secs(20)).unwrap());
            drop(held);

            let (files, held) = world.list(&settings);
            world.put(&[0, 32, LARGE], 3);
            write_small("newer");
            assert!(world.save());
            blocking::run(&world.store, vec![StoreOp::Delete(key(32))]);
            world.put(&[0], 4);
            assert!(world.save());
            for x in 0..3 {
                world.store.compact(Stream::Chunk, (x, 0)).unwrap();
            }
            let now = ([Some(4), None, Some(2), Some(3)], Some(state(4)));
            assert_eq!(world.after_a_kill(), now, "{format:?}");
            let backup = create(&world, (&files, held), &settings);
            let old = ([Some(2); 4], Some(state(2)));
            assert_eq!(restored(&world, &backup), old, "{format:?} {kind:?}");
            let small = world.base.join("restored/world/data/minecraft/raids.dat");
            assert_eq!(fs::read(small).unwrap(), b"new");

            let (files, held) = world.list(&settings);
            let backup = create(&world, (&files, held), &settings);
            assert_eq!(restored(&world, &backup), now, "{format:?} {kind:?}");
            let left = fs::read_dir(&settings.directory).unwrap().flatten();
            assert!(
                left.into_iter()
                    .all(|e| !e.path().to_string_lossy().ends_with(".tmp"))
            );
            world.end();
        }
    }
}

fn create(world: &World, (files, held): (&Files, HeldFiles), settings: &BackupSettings) -> PathBuf {
    let files = (files, Some(held));
    let readers = Readers::default();
    backup::create_backup_of("world", None, &world.base, files, settings, &readers).unwrap()
}

fn restored(world: &World, backup: &Path) -> ([Option<u8>; 4], Option<Compound>) {
    let to = world.base.join("restored");
    let _ = fs::remove_dir_all(&to);
    fs::create_dir_all(&to).unwrap();
    backup::restore(backup, &to, false).unwrap();
    world.found(&to)
}

/// A file that cannot be kept (a full disk) ends the backup, never the save; a backup that ends
/// early leaves nothing and holds nobody up.
#[test]
fn a_failed_or_dropped_backup_lets_saves_go() {
    for format in FORMATS {
        let world = World::new("failed", format);
        world.put(&[0, 32], 1);
        assert!(world.save());
        let settings = world.settings(Format::Incremental);
        fs::create_dir_all(&settings.directory).unwrap();
        let (files, held) = world.list(&settings);
        world.put(&[32], 2);
        assert!(world.save());
        let aside = Files::aside(&settings);
        assert!(fs::read_dir(&aside).unwrap().count() > 0);
        // Nothing more goes into the folder.
        fs::remove_dir_all(&aside).unwrap();
        fs::write(&aside, "full").unwrap();
        world.put(&[0], 2);
        assert!(world.save(), "{format:?}");
        let readers = Readers::default();
        let files = (&files, Some(held));
        let failed =
            backup::create_backup_of("world", None, &world.base, files, &settings, &readers);
        assert!(
            failed
                .unwrap_err()
                .to_string()
                .contains("could not be kept")
        );
        assert!(backup::list(&settings.directory, "world").is_empty());
        fs::remove_file(&aside).unwrap();

        let (_, held) = world.list(&settings);
        world.put(&[0], 3);
        assert!(world.save());
        let reading = held.take(&world.region(1)).unwrap();
        world.put(&[32], 3);
        let (told, wait) = mpsc::channel();
        world.writer.publish(move |saved| told.send(saved).unwrap());
        assert!(wait.recv_timeout(Duration::from_millis(100)).is_err());
        drop(reading);
        drop(held);
        assert!(wait.recv_timeout(Duration::from_secs(20)).unwrap());
        assert!(!aside.exists() && !world.writer.journal().unwrap().copies().any());
        let (chunks, player) = world.found(&world.base);
        assert_eq!(chunks, [Some(3), Some(3), None, None]);
        assert_eq!(player, Some(state(3)));
        world.end();
    }
}

/// Files copied aside leave disk space free, a backup less than a copy of a world, so that a small
/// server can still make one; without it the backup ends and the save goes on.
#[test]
fn files_copied_aside_leave_disk_space_free() {
    let world = World::new("space", WorldFormat::Soulshale);
    world.put(&[0], 1);
    assert!(world.save());
    let settings = world.settings(Format::Incremental);
    let (files, of_backup) = world.list(&settings);
    let journal = world.writer.journal().unwrap();
    let hold = |keep_free| {
        let aside = Files::aside(&settings);
        journal.hold_files(aside, keep_free, files.paths()).unwrap()
    };
    let of_copy = hold(world_copy::KEEP_FREE);
    for (held, least) in [(&of_backup, 256 << 20), (&of_copy, 1 << 30)] {
        assert!(held.held.has_room(least + 5, 5));
        assert!(!held.held.has_room(least + 4, 5));
    }
    drop((of_backup, of_copy));

    let held = hold(u64::MAX);
    world.put(&[0], 2);
    assert!(world.save());
    let failed = held.take(&world.region(0)).unwrap_err().to_string();
    assert!(failed.contains("MiB are free"), "{failed}");
    let kept = fs::read_dir(Files::aside(&settings)).unwrap().count();
    assert_eq!(kept, 0);
    drop(held);
    assert_eq!(world.found(&world.base).0, [Some(2), None, None, None]);
    world.end();
}

/// A state that waited for its player file takes its place while a backup runs: the backup has
/// both files as they were, so the player's items are in it, and in the world, exactly once.
#[test]
fn a_waiting_player_state_moves_during_a_backup() {
    let world = World::new("waiting", WorldFormat::Soulshale);
    world.put(&[0], 1);
    assert!(world.save());
    let data = world.level.join("players/data");
    let file = data.join(format!("{}.dat", crate::player_data::uuid_string(1)));
    let waiting = files::with_suffix(&file, ".waiting");
    // The newer state waits, and cannot be moved at the start: a folder is in its place.
    let newer = world.base.join("newer");
    PlayerFiles::new(&newer).write_data(1, &state(2)).unwrap();
    let newer = newer.join("players/data").join(file.file_name().unwrap());
    fs::create_dir(&waiting).unwrap();
    world.players.create_data_dir().unwrap();
    fs::remove_dir(&waiting).unwrap();
    fs::copy(newer, &waiting).unwrap();

    let settings = world.settings(Format::Incremental);
    let (files, held) = world.list(&settings);
    assert_eq!(world.players.read_data(1).unwrap(), Some(state(2)));
    assert!(!waiting.exists());
    let backup = create(&world, (&files, held), &settings);
    let to = world.base.join("restored");
    fs::create_dir_all(&to).unwrap();
    backup::restore(&backup, &to, false).unwrap();
    let restored = PlayerFiles::new(&to.join("world"));
    let place = |file: &Path| to.join(file.strip_prefix(&world.base).unwrap());
    let read = |file: &Path| files::read_gzip_nbt(&place(file)).unwrap();
    assert_eq!(read(&file), Some(state(1)));
    assert_eq!(read(&waiting), Some(state(2)));
    restored.create_data_dir().unwrap();
    assert_eq!(restored.read_data(1).unwrap(), Some(state(2)));
    assert!(!place(&waiting).exists());
    assert_eq!(world.players.read_data(1).unwrap(), Some(state(2)));
    world.end();
}

/// A value set aside that other threads replace, more than once, is in a backup and in a copy of
/// the world as its record at the start needs it.
#[test]
fn values_set_aside_stay_as_they_were() {
    use crate::set_aside::{self, SetAside};
    use crate::world_copy::{Pace, Progress};
    let world = World::new("aside", WorldFormat::Soulshale);
    let copies = world.writer.journal().unwrap().copies().clone();
    let aside = SetAside::new(set_aside::folder(&world.dir)).asking(Some(copies));
    let write = |n: u8| {
        let mut nbt = Vec::new();
        soulshale_nbt::write::write_stored_compound(&state(n), &mut nbt).unwrap();
        aside.write("block.0.0.0", "A chest", &nbt).unwrap()
    };
    let has = |dimension: &Path, hash| {
        let aside = SetAside::new(set_aside::folder(dimension));
        aside.read("block.0.0.0", hash).unwrap().is_some()
    };
    let settings = world.settings(Format::Incremental);
    let old = write(1);
    let (files, held) = world.list(&settings);
    write(2);
    let old_of_copy = write(3);
    assert!(!has(&world.dir, old));
    let backup = create(&world, (&files, held), &settings);
    restored(&world, &backup);
    let place = "restored/world/dimensions/minecraft/overworld";
    assert!(has(&world.base.join(place), old));

    let files = world_copy::list_records(&world.dir).unwrap();
    let paths = files.iter().map(|(path, _)| &**path);
    let journal = world.writer.journal().unwrap();
    let held = journal
        .hold_files(world.base.join("held.tmp"), world_copy::KEEP_FREE, paths)
        .unwrap();
    write(4);
    write(5);
    let to = world.base.join("copy");
    let (pace, progress) = (Pace::new(0, 0), Progress::default());
    let stop = AtomicBool::new(false);
    world_copy::records(&files, &held, (&world.dir, &to), pace, &progress, &stop).unwrap();
    drop(held);
    assert!(has(&to, old_of_copy) && !has(&world.dir, old_of_copy));
    world.end();
}

/// A large group goes into its region files on several threads. The records of a file that cannot be
/// written stay in the log, for the next save and for a start after a kill; the others are installed.
#[test]
fn a_large_group_survives_a_region_that_cannot_be_written() {
    for format in FORMATS {
        let w = World::new("large-group", format);
        let chunks: Vec<ChunkPos> = (0..6)
            .flat_map(|region| (0..600).map(move |i| ChunkPos::new(region * 32 + i % 32, i / 32)))
            .collect();
        let value = |pos: ChunkPos, version: u8| {
            let mut bytes = vec![version, pos.x as u8, pos.z as u8, (pos.x >> 8) as u8];
            bytes.resize(200 + pos.z as usize, pos.x as u8);
            bytes[0] = Compression::None.id();
            bytes.push(version);
            bytes
        };
        let keys: Vec<RecordKey> = chunks
            .iter()
            .map(|&pos| RecordKey::chunk(DimensionId(0), pos))
            .collect();
        let put = |version| {
            let records = chunks.iter().zip(&keys);
            let records = records.map(|(&pos, &key)| (key, value(pos, version).into()));
            for result in blocking::put(&w.store, records.collect()) {
                result.unwrap();
            }
        };
        let holds = |store: &RegionStore, version: u8, except: Option<i32>| {
            let found = blocking::get(store, &keys);
            for (&pos, found) in chunks.iter().zip(found) {
                let blocked = except.is_some_and(|region| pos.x / 32 == region);
                assert!(blocked || *found.unwrap().unwrap() == *value(pos, version));
            }
        };
        let open = |base: &Path| {
            let dir = base.join("world/dimensions/minecraft/overworld");
            RegionStore::new(dir, format, StoreSettings::default(), w.pool.clone())
        };

        // A folder stands where the file of one region belongs.
        let blocked = w.region(3);
        fs::create_dir_all(blocked.join("in-the-way")).unwrap();
        put(1);
        assert!(!w.save());
        holds(&w.store, 1, None);
        holds(&open(&w.base), 1, Some(3));
        fs::remove_dir_all(&blocked).unwrap();

        let image = w.base.join("image");
        copy(&w.level, &image.join("world"));
        recover(&image, &image.join("world")).unwrap();
        holds(&open(&image), 1, None);

        put(2);
        assert!(w.save());
        holds(&open(&w.base), 2, None);
        assert!(!w.base.join("world/soulshale/transfer.redo").exists());
        w.end();
    }
}
