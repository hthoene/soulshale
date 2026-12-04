//! `/soulshale` on a running server (#250): every subcommand answers, also those that ask
//! every world between the ticks, the profiler writes its report, and the commands only
//! exist where they should. No Vanilla data: the texts are the English fallbacks.

use super::*;

fn start(name: &str, toml: &str) -> (PathBuf, Server) {
    let dir = std::env::temp_dir().join(format!("soulshale-cmd-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("eula.txt"), "eula=true\n").unwrap();
    fs::write(
        dir.join("server.properties"),
        "view-distance=2\nsimulation-distance=2\n",
    )
    .unwrap();
    fs::write(dir.join(SOULSHALE_FILE), toml).unwrap();
    let mut builder = ServerBuilder::new(&dir);
    builder.vanilla_pack(VanillaPack::None).network(false);
    builder.harness = true;
    (dir, builder.start().expect("server starts"))
}

fn step(server: &mut Server) {
    server.wait_until_next_tick(0, true);
    server.tick_server();
    server.wait_until_next_tick(0, true);
}

/// Runs `line` as an RCON-like source on the overworld and steps until the feedback holds
/// `until` (answers that need every world come between the ticks), at most 20 s.
fn run(server: &mut Server, line: &str, until: &str) -> String {
    let buffer = Arc::new(Mutex::new(String::new()));
    let global = Arc::clone(&server.global);
    let world = match &mut server.worlds {
        Worlds::Sequential(worlds) => worlds[0].as_mut().unwrap(),
        Worlds::Parallel(_) => panic!("sequential worlds"),
    };
    crate::commands::run_collected(world, &global, line, &buffer);
    let deadline = Instant::now() + Duration::from_secs(20);
    while !buffer.lock().unwrap().contains(until) && Instant::now() < deadline {
        step(server);
    }
    buffer.lock().unwrap().clone()
}

#[test]
fn soulshale_commands_answer() {
    let (dir, mut server) = start("answer", "profile = \"vanilla\"\n");
    for _ in 0..5 {
        step(&mut server);
    }
    let help = run(&mut server, "soulshale", "debug");
    assert!(help.contains("Soulshale commands:"), "{help}");
    assert!(help.contains("/soulshale profile [<seconds>]"), "{help}");

    let version = run(&mut server, "soul version", "Apache");
    assert!(
        version.contains("Hannes Thöne · https://soulshale.org · Apache-2.0"),
        "{version}"
    );

    let tps = run(&mut server, "soulshale:tps", "TPS");
    assert!(tps.starts_with("TPS from last 5s, 1m, 5m: "), "{tps}");
    let mspt = run(&mut server, "soul mspt", "◴");
    assert!(mspt.contains("Server tick times (avg/min/max)"), "{mspt}");
    // Plain `/tps` only with the Paper commands.
    let plain = run(&mut server, "tps", "");
    assert!(!plain.starts_with("TPS"), "{plain}");

    let status = run(&mut server, "soul status", "Total");
    assert!(status.contains("Soulshale status"), "{status}");
    assert!(status.contains("minecraft:overworld: "), "{status}");
    assert!(status.contains("Memory: "), "{status}");
    assert!(status.contains("Total: "), "{status}");

    let memory = run(&mut server, "soul memory", "Other");
    assert!(
        memory.contains("Chunks (blocks, light, heightmaps): "),
        "{memory}"
    );
    assert!(memory.contains("Other (code, caches"), "{memory}");

    let chunks = run(&mut server, "soul chunks minecraft:overworld", "Top");
    assert!(
        chunks.contains("Top chunks in minecraft:overworld"),
        "{chunks}"
    );
    let entities = run(
        &mut server,
        "soul entities minecraft:overworld minecraft:zombie",
        "most zombie",
    );
    assert!(
        entities.contains("Entities in minecraft:overworld: "),
        "{entities}"
    );
    assert!(
        entities.contains("Chunks with the most zombie:"),
        "{entities}"
    );

    fs::write(
        dir.join(SOULSHALE_FILE),
        "profile = \"vanilla\"\n[performance.threads]\ncompute = 3\n[performance.survival]\ntime-sync-interval = 40\n",
    )
    .unwrap();
    let reload = run(&mut server, "soul reload config", "Reloaded");
    assert!(
        reload.contains("Reloaded soulshale.toml: 1 changes apply now, 1 need a restart"),
        "{reload}"
    );
    assert!(reload.contains("performance.threads.compute"), "{reload}");

    let debug = run(&mut server, "soul debug nobody", "");
    assert!(!debug.contains("Debug of"), "{debug}");

    let profile = run(&mut server, "soul profile 1", "Report");
    assert!(profile.contains("Profiling for 1 seconds..."), "{profile}");
    assert!(profile.contains("Profile of "), "{profile}");
    assert!(profile.contains("overworld: "), "{profile}");
    let reports: Vec<_> = fs::read_dir(dir.join("profiles"))
        .expect("profiles folder")
        .flatten()
        .collect();
    assert_eq!(reports.len(), 1);
    let text = fs::read_to_string(reports[0].path()).unwrap();
    assert!(text.contains("Tick phases:"), "{text}");
    assert!(!server.global.diagnostics.profiler.is_active());

    server.stop();
    drop(server);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn paper_profile_has_plain_tps_and_mspt() {
    let (dir, mut server) = start(
        "paper",
        "profile = \"paper\"\n[performance.tick]\nparallel-dimensions = false\n",
    );
    step(&mut server);
    let tps = run(&mut server, "tps", "TPS");
    assert!(tps.starts_with("TPS from last 5s, 1m, 5m: "), "{tps}");
    let mspt = run(&mut server, "mspt", "◴");
    assert!(mspt.contains("Server tick times"), "{mspt}");
    server.stop();
    drop(server);
    let _ = fs::remove_dir_all(&dir);
}

/// Console Tab completion (#562): asked through the handle, answered in the next pre-phase from
/// the full tree at level 4, with the replaced range of each argument.
#[test]
fn console_completion_suggests_from_the_tree() {
    let (dir, mut server) = start("complete", "profile = \"vanilla\"\n");
    step(&mut server);
    let ask = |server: &mut Server, input: &str| {
        let (tx, rx) = mpsc::channel();
        let input = input.to_owned();
        server.handle().run_global(move |s| {
            let _ = tx.send(crate::commands::console_suggestions(s.global(), &input));
        });
        step(server);
        rx.recv_timeout(Duration::from_secs(5)).expect("an answer")
    };
    let (start, roots) = ask(&mut server, "");
    assert_eq!(start, 0);
    assert!(roots.iter().any(|r| r == "stop"), "{roots:?}");
    assert!(roots.iter().any(|r| r == "soulshale"), "{roots:?}");
    assert_eq!(ask(&mut server, "gamem"), (0, vec!["gamemode".to_owned()]));
    let (start, modes) = ask(&mut server, "gamemode cr");
    assert_eq!((start, modes), (9, vec!["creative".to_owned()]));
    server.stop();
    drop(server);
    let _ = fs::remove_dir_all(&dir);
}
