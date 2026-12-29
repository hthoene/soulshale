//! An empty server pauses after `pause-when-empty-seconds`, but plugins' chunk requests
//! (pregeneration) resume it and are served.

use soulshale_base::ChunkPos;
use soulshale_plugin_host::ServerHost;
use soulshale_plugin_host::api::ServerGlobal;
use std::sync::atomic::AtomicBool;

use super::super::*;

impl Server {
    fn pause_test_step(&mut self) {
        self.wait_until_next_tick(0, true);
        self.tick_server();
        self.wait_until_next_tick(0, true);
    }

    fn overworld_has_full(&self, pos: ChunkPos) -> bool {
        match &self.worlds {
            Worlds::Sequential(worlds) => worlds
                .first()
                .and_then(Option::as_ref)
                .is_some_and(|w| w.level().chunks.is_full(pos)),
            Worlds::Parallel(_) => false,
        }
    }
}

#[test]
fn plugin_chunk_requests_resume_a_paused_server() {
    let dir = std::env::temp_dir().join(format!("soulshale-pause-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
    fs::write(
        dir.join("server.properties"),
        "view-distance=2\nsimulation-distance=2\npause-when-empty-seconds=1\n",
    )
    .unwrap();
    fs::write(dir.join(SOULSHALE_FILE), "profile = \"vanilla\"\n").unwrap();
    let mut builder = ServerBuilder::new(&dir);
    builder.vanilla_pack(VanillaPack::None).network(false);
    builder.harness = true;
    let mut server = builder.start().expect("server starts");

    // Empty for a second: paused, the game time stands.
    for _ in 0..30 {
        server.pause_test_step();
    }
    let paused_at = server.tick_count;
    server.pause_test_step();
    assert_eq!(server.tick_count, paused_at, "an empty server pauses");

    // A plugin asks for a chunk far from spawn: the server resumes and generates it.
    let services = crate::plugins::services(
        &server.frame,
        &server.compute,
        &server.config,
        &server.dir,
        &server.player_store,
    );
    let pos = ChunkPos::new(40, 40);
    services
        .request_chunk(soulshale_plugin_host::ChunkRequest {
            world: 0,
            plugin: "test",
            x: pos.x,
            z: pos.z,
            generate: true,
            hold: false,
            token: 1,
        })
        .expect("the request is queued");
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut loaded = false;
    while !loaded && Instant::now() < deadline {
        server.pause_test_step();
        loaded = server.overworld_has_full(pos);
    }
    assert!(
        loaded,
        "the requested chunk is generated while nobody is online"
    );
    assert!(
        server.tick_count > paused_at,
        "the request resumed the server"
    );
    drop(server);
    let _ = fs::remove_dir_all(&dir);
}

/// An edit without players: the chunk it holds stays loaded, not ticking, from the read to the
/// write, while requests of other chunks go on. The hold does not keep the server from pausing;
/// its release does resume it, and the chunk unloads with its changes saved.
#[test]
fn a_held_chunk_is_loaded_once_and_does_not_stop_the_pause() {
    use soulshale_base::BlockPos;
    use soulshale_data::block::ids;
    use soulshale_game::level::update;

    let dir = std::env::temp_dir().join(format!("soulshale-pause-hold-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
    fs::write(
        dir.join("server.properties"),
        "view-distance=2\nsimulation-distance=2\npause-when-empty-seconds=3\nlevel-type=flat\n",
    )
    .unwrap();
    fs::write(dir.join(SOULSHALE_FILE), "profile = \"vanilla\"\n").unwrap();
    let mut builder = ServerBuilder::new(&dir);
    builder.vanilla_pack(VanillaPack::None).network(false);
    builder.harness = true;
    let mut server = builder.start().expect("server starts");
    let services = crate::plugins::services(
        &server.frame,
        &server.compute,
        &server.config,
        &server.dir,
        &server.player_store,
    );
    let request = |x: i32, hold: bool, token: u64| {
        let request = soulshale_plugin_host::ChunkRequest {
            world: 0,
            plugin: "test",
            x,
            z: 40,
            generate: token != 2,
            hold,
            token,
        };
        services.request_chunk(request).expect("it is queued");
    };
    let step_until = |server: &mut Server, pos, full| {
        let deadline = Instant::now() + Duration::from_secs(120);
        while server.overworld_has_full(pos) != full {
            assert!(Instant::now() < deadline, "{pos:?} full: {full}");
            server.pause_test_step();
        }
    };
    let pos = ChunkPos::new(40, 40);
    let block = BlockPos::new(pos.x * 16 + 3, 100, pos.z * 16 + 3);
    let stone = ids::STONE.default_state();
    request(pos.x, true, 1);
    step_until(&mut server, pos, true);
    services.release_chunks(0, vec![1], true);
    step_until(&mut server, pos, false);

    // Saved now: the edit reads it, waits and writes.
    request(pos.x, true, 2);
    step_until(&mut server, pos, true);
    for i in 0..50 {
        request(60 + 3 * i, false, 10 + u64::from(i.unsigned_abs()));
        server.pause_test_step();
        assert!(server.overworld_has_full(pos), "still loaded after {i}");
    }
    let Worlds::Sequential(worlds) = &mut server.worlds else {
        unreachable!("sequential test server")
    };
    let level = worlds[0].as_mut().expect("the overworld").level_mut();
    assert!(!level.chunks.is_block_ticking(pos), "a hold does not tick");
    assert!(level.set_block(block, stone, update::CLIENTS));

    let mut ticks = server.tick_count;
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        server.pause_test_step();
        if server.tick_count == ticks {
            break;
        }
        ticks = server.tick_count;
        assert!(Instant::now() < deadline, "the empty server pauses");
    }
    assert!(server.overworld_has_full(pos), "held through the pause");
    services.release_chunks(0, vec![2], true);
    step_until(&mut server, pos, false);
    assert!(server.tick_count > ticks, "the release resumed the server");

    request(pos.x, true, 3);
    step_until(&mut server, pos, true);
    let Worlds::Sequential(worlds) = &server.worlds else {
        unreachable!("sequential test server")
    };
    let level = worlds[0].as_ref().expect("the overworld").level();
    assert_eq!(level.block(block), stone, "the change was saved");
    // A stop does not wait for the hold.
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_restart_scheduled_while_paused_stops_the_server() {
    let dir = std::env::temp_dir().join(format!("soulshale-pause-restart-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
    fs::write(
        dir.join("server.properties"),
        "view-distance=2\nsimulation-distance=2\npause-when-empty-seconds=1\n",
    )
    .unwrap();
    fs::write(dir.join(SOULSHALE_FILE), "profile = \"vanilla\"\n").unwrap();
    let mut builder = ServerBuilder::new(&dir);
    builder.vanilla_pack(VanillaPack::None).network(false);
    builder.harness = true;
    let mut server = builder.start().expect("server starts");

    for _ in 0..30 {
        server.pause_test_step();
    }
    let paused_at = server.tick_count;
    server.pause_test_step();
    assert_eq!(server.tick_count, paused_at, "an empty server pauses");

    assert!(crate::operator::restart::schedule(&mut server, 0, "test"));
    server.pause_test_step();
    assert!(!server.running, "the paused server stops for the restart");
    assert!(server.frame.operator.restart.restarting());
    drop(server);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_pause_that_a_plugin_allows_late_saves_first() {
    let dir = std::env::temp_dir().join(format!("soulshale-pause-late-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
    fs::write(
        dir.join("server.properties"),
        "view-distance=2\nsimulation-distance=2\npause-when-empty-seconds=0\n",
    )
    .unwrap();
    fs::write(dir.join(SOULSHALE_FILE), "profile = \"vanilla\"\n").unwrap();
    let mut builder = ServerBuilder::new(&dir);
    builder.vanilla_pack(VanillaPack::None).network(false);
    builder.harness = true;
    let mut server = builder.start().expect("server starts");
    for _ in 0..30 {
        server.pause_test_step();
    }
    // Empty for longer than the new time already: it pauses at once, and saves before.
    server.set_pause_when_empty(1);
    let (ticks, until_save) = (server.tick_count, server.ticks_until_autosave);
    server.pause_test_step();
    assert_eq!(server.tick_count, ticks, "the server pauses");
    assert!(server.ticks_until_autosave > until_save, "the pause saves");
    // Once per pause.
    let until_save = server.ticks_until_autosave;
    server.pause_test_step();
    assert_eq!(server.ticks_until_autosave, until_save);
    drop(server);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn plugins_read_the_pause_and_the_planned_restart() {
    let dir = std::env::temp_dir().join(format!("soulshale-pause-read-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
    fs::write(
        dir.join("server.properties"),
        "view-distance=2\nsimulation-distance=2\npause-when-empty-seconds=1\n",
    )
    .unwrap();
    fs::write(dir.join(SOULSHALE_FILE), "profile = \"vanilla\"\n").unwrap();
    let mut builder = ServerBuilder::new(&dir);
    builder.vanilla_pack(VanillaPack::None).network(false);
    builder.harness = true;
    let mut server = builder.start().expect("server starts");
    let services = crate::plugins::services(
        &server.frame,
        &server.compute,
        &server.config,
        &server.dir,
        &server.player_store,
    );
    let caller = soulshale_plugin_host::api::Caller::server();
    let planned = || {
        let mut found = Vec::new();
        services
            .planned_restart(&caller, &mut |r| {
                let reason = soulshale_plugin_bridge::field_str(r, r.reason).unwrap();
                let reason = reason.to_owned();
                found.push((r.seconds, r.running != 0, reason));
            })
            .unwrap();
        found
    };

    assert_eq!(services.pause_when_empty(&caller).unwrap(), 1);
    services.set_pause_when_empty(&caller, 0).unwrap();
    assert_eq!(services.pause_when_empty(&caller).unwrap(), 0);
    for _ in 0..30 {
        server.pause_test_step();
    }
    let ticks = server.tick_count;
    server.pause_test_step();
    assert_eq!(server.tick_count, ticks + 1, "the server does not pause");
    // Empty for longer than the new time already: it pauses at once, and saves before.
    services.set_pause_when_empty(&caller, 1).unwrap();
    let until_save = server.ticks_until_autosave;
    server.pause_test_step();
    assert_eq!(server.tick_count, ticks + 1, "the server pauses");
    assert!(server.ticks_until_autosave > until_save, "the pause saves");
    let until_save = server.ticks_until_autosave;
    server.pause_test_step();
    assert_eq!(server.ticks_until_autosave, until_save);
    services.set_pause_when_empty(&caller, 0).unwrap();
    server.pause_test_step();
    assert_eq!(server.tick_count, ticks + 2, "the server goes on");

    assert_eq!(planned(), []);
    services.schedule_restart(&caller, 3600, "update").unwrap();
    server.pause_test_step();
    let [(seconds, false, reason)] = &planned()[..] else {
        panic!("one planned restart: {:?}", planned());
    };
    assert!((3500..=3600).contains(seconds), "{seconds}");
    assert_eq!(reason, "update");
    assert!(services.cancel_restart(&caller).unwrap());
    server.pause_test_step();
    assert_eq!(planned(), [], "a cancelled restart is none");

    services.schedule_restart(&caller, 0, "now").unwrap();
    server.pause_test_step();
    server.pause_test_step();
    assert!(!server.running, "the server stops for the restart");
    assert_eq!(planned(), [(0, true, "now".to_owned())]);
    // Nothing takes it back any more.
    assert!(!services.cancel_restart(&caller).unwrap());
    server.pause_test_step();
    assert_eq!(planned(), [(0, true, "now".to_owned())]);
    drop(server);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_save_while_paused_finishes_without_ticks() {
    let dir = std::env::temp_dir().join(format!("soulshale-pause-save-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
    fs::write(
        dir.join("server.properties"),
        "view-distance=2\nsimulation-distance=2\npause-when-empty-seconds=1\n",
    )
    .unwrap();
    fs::write(dir.join(SOULSHALE_FILE), "profile = \"vanilla\"\n").unwrap();
    let mut builder = ServerBuilder::new(&dir);
    builder.vanilla_pack(VanillaPack::None).network(false);
    builder.harness = true;
    let mut server = builder.start().expect("server starts");

    for _ in 0..30 {
        server.pause_test_step();
    }
    let paused_at = server.tick_count;
    // The save of a paused server (backups, `save-all`) runs in the held ticks.
    let saved = Arc::new(AtomicBool::new(false));
    let done = Arc::clone(&saved);
    server.save_everything(
        true,
        true,
        Some(Box::new(move |ok| done.store(ok.is_ok(), Ordering::SeqCst))),
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while !saved.load(Ordering::SeqCst) && Instant::now() < deadline {
        server.pause_test_step();
    }
    assert!(
        saved.load(Ordering::SeqCst),
        "the save finishes while paused"
    );
    assert_eq!(server.tick_count, paused_at, "the server stays paused");
    drop(server);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn after_a_ping_the_memory_release_keeps_what_a_join_needs_only_for_a_while() {
    let dir = std::env::temp_dir().join(format!("soulshale-pause-ping-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
    fs::write(
        dir.join("server.properties"),
        "view-distance=2\nsimulation-distance=2\npause-when-empty-seconds=1\n",
    )
    .unwrap();
    fs::write(dir.join(SOULSHALE_FILE), "profile = \"vanilla\"\n").unwrap();
    let mut builder = ServerBuilder::new(&dir);
    builder.vanilla_pack(VanillaPack::None).network(false);
    builder.harness = true;
    let mut server = builder.start().expect("server starts");

    for _ in 0..30 {
        server.pause_test_step();
    }
    let paused_at = server.tick_count;
    // A server-list ping (the client of the player who just left) right at the pause.
    let ping = server.empty_ticks;
    server.last_join_hint = Some(ping);
    let _ = server.global.systems.game.advancements();
    server.memory_settle_ticks = 0;
    let mut released_at = None;
    let mut dropped_at = None;
    for _ in 0..(super::HINT_HOLD_TICKS + 2 * 1200) {
        server.pause_test_step();
        if server.memory_settle_ticks > 0 {
            released_at.get_or_insert(server.empty_ticks - ping);
        }
        // Starts a read only when they are not in memory.
        if server.global.systems.game.begin_prefetch() {
            dropped_at = Some(server.empty_ticks - ping);
            break;
        }
    }
    assert_eq!(server.tick_count, paused_at, "the server stays paused");
    assert!(
        released_at.is_some_and(|ticks| ticks <= 1200),
        "the rest is released as without a ping: {released_at:?}"
    );
    assert!(
        dropped_at.is_some_and(|ticks| ticks >= super::HINT_HOLD_TICKS),
        "the advancements stay for the hold and go after it: {dropped_at:?}"
    );
    drop(server);
    let _ = fs::remove_dir_all(&dir);
}

/// The scheduling policy of the calling thread (Linux; 5 is `SCHED_IDLE`).
fn scheduling_policy() -> Option<u32> {
    let stat = fs::read_to_string("/proc/thread-self/stat").ok()?;
    // Field 41; the name in field 2 may contain spaces.
    stat.rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(38)?
        .parse()
        .ok()
}

/// The release takes the allocator locks of the tick threads: it runs on a thread that always
/// gets a core again, and on no tick thread.
#[test]
fn memory_is_released_on_the_writer_thread_only() {
    type Release = (Option<String>, bool, Option<u32>);
    static RELEASES: std::sync::Mutex<Vec<Release>> = std::sync::Mutex::new(Vec::new());
    fn release() {
        let name = std::thread::current().name().map(str::to_owned);
        let lowered = crate::compute::on_lowered_worker();
        RELEASES
            .lock()
            .unwrap()
            .push((name, lowered, scheduling_policy()));
    }
    let dir = std::env::temp_dir().join(format!("soulshale-release-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
    fs::write(
        dir.join("server.properties"),
        "view-distance=2\nsimulation-distance=2\npause-when-empty-seconds=0\n",
    )
    .unwrap();
    let mut builder = ServerBuilder::new(&dir);
    builder.vanilla_pack(VanillaPack::None).network(false);
    builder.memory_release(release);
    builder.harness = true;
    let mut server = builder.start().expect("server starts");
    let released = |server: &Server| {
        server.global.world.level.writer().flush();
        RELEASES.lock().unwrap().len()
    };
    let after_start = released(&server);
    assert!(after_start >= 1, "released after the start");
    // The empty server's release, 100 ticks after the worlds freed theirs.
    while server.tick_count < 200 {
        server.pause_test_step();
    }
    let empty = released(&server);
    assert!(empty > after_start, "released while empty");
    while server.tick_count <= super::super::MEMORY_RELEASE_TICKS {
        server.pause_test_step();
    }
    assert!(released(&server) > empty, "released regularly");
    drop(server);
    for (name, lowered, policy) in RELEASES.lock().unwrap().iter() {
        assert_eq!(name.as_deref(), Some("Storage writer"));
        assert!(!lowered);
        assert_ne!(*policy, Some(5), "in the idle class");
    }
    let _ = fs::remove_dir_all(&dir);
}
