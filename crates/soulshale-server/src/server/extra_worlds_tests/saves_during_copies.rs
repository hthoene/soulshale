//! Saves go on while a copy or a backup reads the worlds, which have the state of one moment in it.

use soulshale_storage::backup;

use super::super::unload_transfers::{killed, open as open_gone};
use super::*;

/// The first region file a copy or backup comes to. No server opens it: whoever holds its gate
/// stops them before the files with the chests. No file of the test shares that gate (that of
/// `r.-99.-99.swr` is also that of `r.1.-1.swr`): the saves would wait for the test.
const FIRST: &str = "r.-98.-98.swr";

/// Saves everything in the background, as an autosave does.
fn saved(server: &mut Server) -> bool {
    let (told, wait) = std::sync::mpsc::channel();
    let told = Box::new(move |saved: Result<(), _>| {
        let _ = told.send(saved.is_ok());
    });
    server.save_everything(false, false, Some(told));
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if let Ok(saved) = wait.try_recv() {
            return saved;
        }
        server.step_once();
    }
    panic!("no answer to the save: {}", save_waits_for(server));
}

/// What a save that got no answer waits for.
fn save_waits_for(server: &mut Server) -> String {
    use std::fmt::Write as _;

    let fence = &server.factory.save_fence;
    let mut text = format!(
        "saves waiting for a joint cut {}, cut being written {}, all encoded {}",
        server.waiting_saves.waiting(),
        fence.holding(),
        fence.drained(),
    );
    let mut worlds = lent::LentWorlds::new(server);
    worlds.lend();
    for index in 0..16 {
        let Some(world) = worlds.world(index) else {
            continue;
        };
        let name = world.dimension().to_owned();
        let chunks = &world.level().chunks;
        let _ = write!(
            text,
            "; {name}: round {}, unconfirmed commit {:?}, not stored {}",
            chunks.save_round_running(),
            chunks.unconfirmed_commit(),
            chunks.left_out().len(),
        );
    }
    text
}

/// The state of the world `Gone` that a server started after a kill finds.
fn after_kill(dir: &Path, toml: &str) -> [u32; 3] {
    let image = killed(dir, "image");
    let mut server = start_in(&image, toml);
    let left = fs::read_dir(image.join("backups")).map_or(0, |dir| {
        let held = |e: &fs::DirEntry| e.file_name().to_string_lossy().starts_with("held.");
        dir.flatten().filter(held).count()
    });
    assert_eq!(left, 0, "files kept for the backup that was killed");
    let gone = open_gone(&mut server);
    let state = read_state(&mut server, gone);
    server.shutdown();
    let _ = fs::remove_dir_all(&image);
    state
}

fn any_file(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries
        .flatten()
        .any(|e| e.path().is_file() || any_file(&e.path()))
}

/// `format`: that of the backup, `None` for a copy of the world.
fn saves_go_on(format: Option<&str>) {
    let toml = format!(
        "backup.format = \"{}\"\nstorage.world-format = \"soulshale\"\n",
        format.unwrap_or("incremental")
    );
    let (dir, mut server, gone) = prepared(&format!("saves-{}", format.unwrap_or("copy")), &toml);
    listen(&mut server);
    assert!(saved(&mut server));
    let id = |world: WorldHandle| WorldId(u16::try_from(world.index).unwrap());
    let other = open_in(&server.services(), "other", 0, environment::NORMAL).unwrap();
    server.step_until_loaded(id(other));
    let region = folder(&dir, "gone/region");
    fs::write(region.join(FIRST), "held").unwrap();
    let gate = soulshale_storage::region::gate(FIRST);
    let backups = dir.join("backups");
    if format.is_some() {
        assert!(server.start_backup(None).is_ok());
        let deadline = Instant::now() + WAIT;
        while !any_file(&backups) {
            assert!(Instant::now() < deadline, "the backup starts");
            server.step_once();
        }
        // Until it has come to the file.
        soulshale_platform::thread::sleep(Duration::from_millis(200));
    } else {
        snapshot(&server, gone, "copy").unwrap();
        step_until_held_back(&dir, &mut server);
    }
    write_state(&mut server, gone.index, 2);
    assert!(saved(&mut server), "saves wait for the whole copy");
    assert_eq!(after_kill(&dir, &toml), [2; 3], "a kill during the copy");
    if format.is_none() {
        // Waiting for its files would hold up the tick; without waiting it goes.
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        for save in [true, false] {
            let refused = worlds.unload_now(other, save).unwrap_err();
            assert_eq!(refused.code, status::DENIED, "{refused:?}");
        }
        drop(worlds);
        let services = server.services();
        for world in [gone, other] {
            services.unload(&Caller::server(), world, true).unwrap();
        }
        server.step_until_unloaded(id(other));
        assert!(server.global.world.dimensions.is_loaded(id(gone)));
    }
    write_state(&mut server, gone.index, 3);
    // What plugins wait for on the server thread, with a region file that was not there.
    let mut worlds = lent::LentWorlds::new(&mut server);
    worlds.lend();
    worlds.with_world(gone.index, &mut |w| {
        let world = w.handle();
        ChunksWrite::load(w, world, 100, 100).unwrap();
        status::OK
    });
    worlds.save_now(gone, true).unwrap();
    worlds.save_players_now().unwrap();
    drop(worlds);
    assert_eq!(after_kill(&dir, &toml), [3; 3]);
    assert!(region.join("r.3.3.swr").is_file());

    drop(gate);
    let deadline = Instant::now() + WAIT;
    while server.backup_running() || (format.is_none() && TOLD.lock().unwrap().is_empty()) {
        assert!(Instant::now() < deadline, "the copy ends");
        server.step_once();
    }
    if format.is_none() {
        let told = std::mem::take(&mut *TOLD.lock().unwrap());
        assert!(told.len() == 1 && told[0].2, "{told:?}");
        assert_eq!(staged(&dir), [] as [PathBuf; 0]);
        let copy = folder(&dir, "copy");
        assert!(!copy.join("region/r.3.3.swr").exists());
        let copy = open_in(&server.services(), "copy", 0, environment::NORMAL).unwrap();
        server.step_until_loaded(id(copy));
        assert_eq!(read_state(&mut server, copy.index), [1; 3]);
        assert_eq!(read_state(&mut server, gone.index), [3; 3]);
    }
    server.shutdown();
    if format.is_some() {
        let left = fs::read_dir(&backups).unwrap().flatten();
        let left = left.filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"));
        assert_eq!(left.count(), 0, "nothing of the kept files stays");
        let archive = backup::resolve(&backups, "world", "latest").unwrap();
        backup::schedule(&dir, &archive.file_name()).unwrap();
        let mut server = start_in(&dir, &toml);
        assert!(!region.join("r.3.3.swr").exists());
        let gone = open_gone(&mut server);
        assert_eq!(read_state(&mut server, gone), [1; 3]);
        server.shutdown();
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn saves_go_on_while_a_world_is_copied() {
    if own_process::is_own(module_path!(), "saves_go_on_while_a_world_is_copied") {
        saves_go_on(None);
    }
}

#[test]
fn saves_go_on_during_a_backup() {
    if own_process::is_own(module_path!(), "saves_go_on_during_a_backup") {
        saves_go_on(Some("incremental"));
    }
}

#[test]
fn saves_go_on_during_a_zip_backup() {
    if own_process::is_own(module_path!(), "saves_go_on_during_a_zip_backup") {
        saves_go_on(Some("zip"));
    }
}
