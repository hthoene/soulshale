//! Removals and undos in the background (`trim.begin_remove_chosen`, `begin_restore`): whatever
//! stops or crosses them, a chunk is in the world or in a trim, never in both and never in none.

use std::sync::mpsc::{Receiver, channel};

use soulshale_abi::interop::interop_status;
use soulshale_abi::trim::trim_keep;
use soulshale_base::ChunkPos;
use soulshale_plugin_bridge::{TrimPorts, TrimTo};
use soulshale_plugin_host::api::ChunksWrite;
use soulshale_plugin_host::{GlobalWorlds as _, TrimEnd};
use soulshale_storage::trim::{DIR, trash::RunDir};

use super::chosen_chunks::{
    CHOSEN, EDITOR, HOME, chest, choose, entities_there, hold, new_run, set_chest,
};
use super::travel::on;
use super::unload_transfers::killed;
use super::*;

const DIAMONDS: &str = "{Items:[{Slot:0b,id:\"minecraft:diamond\",count:3}]}";
/// A chunk of another region, and one that was never made.
const OTHER: ChunkPos = ChunkPos::new(-70, 40);
const NOWHERE: ChunkPos = ChunkPos::new(60, 60);

type End = Receiver<TrimEnd>;

fn remove_in(server: &Server, world: WorldId, chunks: &[ChunkPos]) -> Result<End, i32> {
    let (tx, rx) = channel();
    let reply = Box::new(move |end| tx.send(end).unwrap_or_default());
    let to = TrimTo::New(serde_json::json!({"why": "test"}));
    let begun = server
        .frame()
        .begin_remove_chosen(EDITOR, world, to, chunks.to_vec(), reply);
    begun.map(|()| rx).map_err(|e| e.code)
}

fn remove(server: &Server, chunks: &[ChunkPos]) -> End {
    remove_in(server, HOME, chunks).expect("the job waits")
}

/// Ticks until the job is done.
fn ended(server: &mut Server, end: &End) -> TrimEnd {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Ok(end) = end.try_recv() {
            return end;
        }
        assert!(Instant::now() < deadline, "the job ends");
        server.step_once();
    }
}

fn restore(server: &mut Server, run: &str) -> TrimEnd {
    let (tx, rx) = channel();
    let reply = Box::new(move |end| tx.send(end).unwrap_or_default());
    (server.frame().begin_restore(EDITOR, HOME, run, reply)).expect("the job waits");
    ended(server, &rx)
}

/// Puts back every trim there is: how many chunks came.
fn restore_all(server: &mut Server) -> u64 {
    let runs = server.frame().runs(EDITOR, HOME).unwrap();
    let mut changed = 0;
    for run in runs {
        let end = restore(server, &run);
        assert_eq!((&end.failed, end.damaged, end.gone), (&None, 0, false));
        changed += end.changed;
    }
    changed
}

fn load_chunk(server: &mut Server, pos: ChunkPos) {
    let mut worlds = lent::LentWorlds::new(server);
    worlds.lend();
    worlds.with_world(0, &mut |w| {
        let home = w.handle();
        ChunksWrite::load(w, home, pos.x, pos.z).unwrap();
        status::OK
    });
}

/// The full chest in [`CHOSEN`], which nothing keeps loaded: the ticket of a load right before
/// goes with the second tick. It is saved: a kill finds it.
fn chest_to_remove(server: &mut Server) {
    server.set_pause_when_empty(0);
    set_chest(server, DIAMONDS);
    load_chunk(server, OTHER);
    let home = handle(&server.services(), HOME);
    let mut worlds = lent::LentWorlds::new(server);
    worlds.lend();
    worlds.save_now(home, true).unwrap();
    drop(worlds);
    for _ in 0..3 {
        server.step_once();
    }
}

/// The full chest is there once: in the world or in a trim, which gives it back, and no trim has
/// another one once it was emptied.
fn check_once(server: &mut Server, what: &str) {
    restore_all(server);
    assert!(chest(server).contains("diamond"), "{what}: lost");
    set_chest(server, "{Items:[]}");
    let again = new_run(server, EDITOR);
    assert_eq!(choose(server, &again, &[CHOSEN]).0, 1, "{what}");
    restore_all(server);
    let last = chest(server);
    assert!(
        last.contains("chest") && !last.contains("diamond"),
        "{what}: twice: {last}"
    );
}

/// The same chunks and entities come back; `results` in the order given, a chunk a ticket or a
/// player keeps stays.
#[test]
fn a_job_removes_chunks_of_several_regions_and_puts_them_back() {
    for format in ["anvil", "soulshale"] {
        let toml = format!("[storage]\nworld-format = \"{format}\"\n");
        let (dir, mut server) = start(&format!("trim-job-{format}"), &toml);
        let _inbound = server.join_unread("Near", 1, None, 2);
        server.step_until_held(HOME, 1);
        let near = on(&mut server, HOME, |w| {
            let id = w.entities().player_by_uuid(1).unwrap();
            let pos = w.entities().store.get(id).unwrap().pos();
            let chunk = |v: f64| soulshale_base::math::floor(v) >> 4;
            ChunkPos::new(chunk(pos.x), chunk(pos.z))
        });
        set_chest(&mut server, DIAMONDS);
        hold(&mut server, true);
        server.run_console_command(
            "summon minecraft:chest_minecart 650 100 650 {NoGravity:1b,Items:[{Slot:0b,id:\"minecraft:emerald\",count:2}]}",
        );
        assert_eq!(entities_there(&mut server), 1, "{format}");
        load_chunk(&mut server, OTHER);
        let forced = ChunkPos::new(100, 40);
        on(&mut server, HOME, move |w| {
            w.level_mut().set_chunk_forced(forced, true)
        });
        for _ in 0..5 {
            server.step_once();
        }

        let begun = remove(&server, &[CHOSEN, near, OTHER, NOWHERE, forced]);
        let end = ended(&mut server, &begun);
        assert_eq!((&end.failed, end.gone), (&None, false), "{format}");
        assert_eq!(
            end.results,
            [
                trim_keep::NONE,
                trim_keep::PLAYER,
                trim_keep::NONE,
                trim_keep::MISSING,
                trim_keep::LOADED
            ],
            "{format}"
        );
        assert_eq!(end.changed, 2, "{format}");
        let json = server.frame().run_read(EDITOR, HOME, &end.run).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(
            (&json["why"], &json["plugin"]),
            (&"test".into(), &EDITOR.into())
        );

        let back = restore(&mut server, &end.run);
        assert_eq!((back.changed, back.present), (2, 0), "{format}");
        assert!(chest(&mut server).contains("diamond"), "{format}");
        assert_eq!(entities_there(&mut server), 1, "{format}");
        check_once(&mut server, format);
        server.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}

/// The files of the trims with their sizes.
fn trims(dir: &Path) -> Vec<(PathBuf, u64)> {
    files(dir.join(DIR))
}

/// The files below `folder` with their sizes.
fn files(folder: PathBuf) -> Vec<(PathBuf, u64)> {
    let mut out = Vec::new();
    let mut folders = vec![folder];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten() {
            let entry = entry.unwrap();
            match entry.metadata() {
                Ok(m) if m.is_dir() => folders.push(entry.path()),
                Ok(m) => out.push((entry.path(), m.len())),
                Err(_) => {}
            }
        }
    }
    out.sort();
    out
}

/// A server killed at each state the trims have during a removal and an undo, with another job
/// waiting.
#[test]
fn a_kill_during_a_job_loses_and_doubles_nothing() {
    let (dir, mut server) = start("trim-job-kill", "");
    chest_to_remove(&mut server);
    let mut images = Vec::new();
    let mut seen = trims(&dir);
    let mut watch = |server: &mut Server, end: &End| {
        let deadline = Instant::now() + WAIT;
        loop {
            // What does not need this thread is done then: the files are those of one moment.
            soulshale_platform::thread::sleep(Duration::from_millis(100));
            let now = trims(&dir);
            if now != seen {
                images.push(killed(&dir, &format!("image{}", images.len())));
                seen = now;
            }
            if let Ok(end) = end.try_recv() {
                return end;
            }
            assert!(Instant::now() < deadline, "the job ends");
            server.step_once();
        }
    };
    let first = remove(&server, &[CHOSEN, OTHER]);
    let second = remove(&server, &[NOWHERE]);
    let run = watch(&mut server, &first).run;
    watch(&mut server, &second);
    let (tx, undone) = channel();
    let reply = Box::new(move |end| tx.send(end).unwrap_or_default());
    server
        .frame()
        .begin_restore(EDITOR, HOME, &run, reply)
        .unwrap();
    assert_eq!(watch(&mut server, &undone).changed, 2);
    server.shutdown();
    assert!(images.len() >= 5, "{} states", images.len());
    let mut in_doubt = 0;
    for image in images {
        in_doubt += trims(&image)
            .iter()
            .filter(|(file, _)| file.extension().is_some_and(|e| e == "doubt"))
            .count();
        let mut server = start_in(&image, "");
        check_once(&mut server, &image.display().to_string());
        server.shutdown();
        let _ = fs::remove_dir_all(&image);
    }
    assert!(in_doubt > 0, "killed between a trim and the world too");
    let _ = fs::remove_dir_all(&dir);
}

/// Chunks are removed while a backup still has to read their files: nobody waits for the backup, a
/// kill meanwhile finds each chunk once, and the backup has them as they were when it listed the files.
#[test]
fn a_job_during_a_backup_changes_only_the_world() {
    // The backup comes to this file before that of the chest; no server opens it.
    const HELD: &str = "r.-98.-98.swr";
    let toml = "[storage]\nworld-format = \"soulshale\"\n";
    let (dir, mut server) = start("trim-job-backup", toml);
    chest_to_remove(&mut server);
    let home = server.global.world.dimensions.dir(HOME).unwrap();
    fs::write(home.join("region").join(HELD), "held").unwrap();
    let gate = soulshale_storage::region::gate(HELD);
    assert!(server.start_backup(None).is_ok());
    let deadline = Instant::now() + WAIT;
    while files(dir.join("backups")).is_empty() {
        assert!(Instant::now() < deadline, "the backup starts");
        server.step_once();
    }
    let end = remove(&server, &[CHOSEN, OTHER]);
    let end = ended(&mut server, &end);
    assert_eq!((&end.failed, end.changed, end.gone), (&None, 2, false));
    assert!(server.backup_running(), "the job waited for the backup");

    let image = killed(&dir, "image");
    let mut after_kill = start_in(&image, toml);
    check_once(&mut after_kill, "a kill during the backup");
    after_kill.shutdown();
    let _ = fs::remove_dir_all(&image);

    drop(gate);
    let deadline = Instant::now() + WAIT;
    while server.backup_running() {
        assert!(Instant::now() < deadline, "the backup ends");
        server.step_once();
    }
    check_once(&mut server, "after the backup");
    server.shutdown();
    let backups = soulshale_storage::backup::resolve(&dir.join("backups"), "world", "latest");
    soulshale_storage::backup::schedule(&dir, &backups.unwrap().file_name()).unwrap();
    let mut server = start_in(&dir, toml);
    assert!(chest(&mut server).contains("diamond"), "of its moment");
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// A stop after some ticks of a job: it and the one that waits end, and the next start has every
/// chunk once.
#[test]
fn a_stop_during_a_job_loses_and_doubles_nothing() {
    for ticks in [0, 1, 3, 6] {
        let (dir, mut server) = start(&format!("trim-job-stop-{ticks}"), "");
        chest_to_remove(&mut server);
        let jobs = [
            remove(&server, &[OTHER, CHOSEN]),
            remove(&server, &[CHOSEN]),
        ];
        for _ in 0..ticks {
            soulshale_platform::thread::sleep(Duration::from_millis(30));
            server.step_once();
        }
        let frame = Arc::downgrade(server.frame());
        server.shutdown();
        for job in jobs {
            job.recv_timeout(WAIT).expect("it hears of the stop");
        }
        // The next start is another process.
        let deadline = Instant::now() + WAIT;
        while frame.strong_count() > 0 && Instant::now() < deadline {
            soulshale_platform::thread::sleep(Duration::from_millis(5));
        }
        let mut server = start_in(&dir, "");
        check_once(&mut server, &format!("{ticks} ticks"));
        server.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}

/// Jobs for the same chunk: one of them gets it. The fifth that waits is refused, and nobody
/// deletes a trim meanwhile.
#[test]
fn jobs_run_one_after_another() {
    let (dir, mut server) = start("trim-job-many", "");
    chest_to_remove(&mut server);
    let kept = new_run(&mut server, EDITOR);
    let mut jobs = Vec::new();
    let refused = loop {
        match remove_in(&server, HOME, &[CHOSEN]) {
            Ok(end) => jobs.push(end),
            Err(code) => break code,
        }
        assert!(jobs.len() <= 5, "4 wait and one may run");
        // Time for the first to begin: it cannot go on without a tick.
        soulshale_platform::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!((refused, jobs.len()), (status::LIMIT, 5));
    let since = Instant::now();
    let deleted = server.frame().run_remove(EDITOR, HOME, &kept, false);
    assert_eq!(deleted.map_err(|e| e.code), Err(interop_status::BUSY));
    assert!(since.elapsed() < Duration::from_secs(20), "at once");

    let removed: Vec<u64> = jobs
        .iter()
        .map(|end| ended(&mut server, end).changed)
        .collect();
    assert_eq!(removed, [1, 0, 0, 0, 0]);
    (server.frame().run_remove(EDITOR, HOME, &kept, false)).unwrap();
    assert_eq!(restore_all(&mut server), 1);
    check_once(&mut server, "after five jobs");
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// The world of a job that waits is deleted and another one gets its name and number: the job
/// changes nothing there.
#[test]
fn a_job_never_works_on_another_world_of_the_same_name() {
    let (dir, mut server) = start("trim-job-replaced", "");
    let creator = arena_void_creator();
    let open = |server: &mut Server| {
        let mut worlds = lent::LentWorlds::new(server);
        worlds.lend();
        let index = worlds.open_world(&creator, true).unwrap();
        let mut handle = None;
        worlds.with_world(index, &mut |w| {
            let world = w.handle();
            ChunksWrite::load(w, world, CHOSEN.x, CHOSEN.z).unwrap();
            handle = Some(world);
            status::OK
        });
        worlds.save_now(handle.unwrap(), true).unwrap();
        handle.unwrap()
    };
    chest_to_remove(&mut server);
    let old = open(&mut server);
    // Without a tick it stays at its first chunk.
    let first = remove(&server, &[CHOSEN]);
    let world = WorldId(u16::try_from(old.index).unwrap());
    let waiting = remove_in(&server, world, &[CHOSEN]).unwrap();
    let mut worlds = lent::LentWorlds::new(&mut server);
    worlds.lend();
    worlds.unload_now(old, true).unwrap();
    drop(worlds);
    let services = server.services();
    services.delete_world(&Caller::server(), "Arena").unwrap();
    let new = open(&mut server);
    assert!(waiting.try_recv().is_err(), "it waited all the time");

    assert_eq!(ended(&mut server, &first).changed, 1);
    let end = ended(&mut server, &waiting);
    let failed = end.failed.map(|(code, _)| code);
    assert_eq!((failed, end.changed), (Some(status::NOT_FOUND), 0));
    let key = "minecraft:arena";
    assert_eq!(RunDir::list(&dir.join(DIR), key).len(), 0, "no trim");
    let new = WorldId(u16::try_from(new.index).unwrap());
    let there = remove_in(&server, new, &[CHOSEN]).unwrap();
    assert_eq!(ended(&mut server, &there).changed, 1, "it was still there");
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
