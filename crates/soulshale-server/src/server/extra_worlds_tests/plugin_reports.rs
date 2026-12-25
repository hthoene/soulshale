//! Plugins reading structured lag, profile and memory reports as JSON (`soulshale.server::report`).

use std::sync::mpsc;

use serde_json::Value;
use soulshale_abi::server::report_kind;
use soulshale_abi::status;
use soulshale_base::ChunkPos;
use soulshale_plugin_host::PluginTime;
use soulshale_plugin_host::api::{Caller, ServerGlobal};

use super::super::{Instant, WAIT, start};
use crate::profiler::{Finished, Kind, Phase, WorldProfile};

fn aside<T: Send + 'static>(
    server: &mut crate::server::Server,
    f: impl FnOnce(soulshale_plugin_bridge::Services) -> T + Send + 'static,
) -> T {
    let services = server.services();
    let (tx, rx) = mpsc::channel();
    soulshale_platform::thread::named("plugin-reports-test".to_owned())
        .spawn(move || {
            let _ = tx.send(f(services));
        })
        .unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        match rx.try_recv() {
            Ok(done) => return done,
            Err(mpsc::TryRecvError::Disconnected) => panic!("report thread disconnected"),
            Err(mpsc::TryRecvError::Empty) => {}
        }
        assert!(Instant::now() < deadline, "report call finished");
        server.step_once();
    }
}

fn sample_world() -> WorldProfile {
    let mut world = WorldProfile::new(
        (0, soulshale_platform::time::Duration::ZERO),
        soulshale_world::chunks::Relights::default(),
    );
    world.begin_tick();
    world.add(
        Phase::Entities,
        soulshale_platform::time::Duration::from_millis(30),
    );
    world.add(
        Phase::BlockEntities,
        soulshale_platform::time::Duration::from_millis(50),
    );
    let zombie = soulshale_data::entity::EntityTypeId::by_name("minecraft:zombie").unwrap();
    let hopper = soulshale_data::registry::BLOCK_ENTITY_TYPE
        .id("minecraft:hopper")
        .unwrap();
    world.entities.by.insert(
        (zombie, ChunkPos::new(1, -2)),
        (soulshale_platform::time::Duration::from_millis(20), 4),
    );
    world.blocks.costs.insert(
        (
            soulshale_game::level::BlockCost::BlockEntity(hopper),
            ChunkPos::new(3, -5),
        ),
        (soulshale_platform::time::Duration::from_millis(40), 10),
    );
    world.blocks.spawning[soulshale_game::mob::Category::Ambient.index()] =
        (soulshale_platform::time::Duration::from_millis(2), 5);
    world.sync_loads = (2, soulshale_platform::time::Duration::from_millis(12));
    world.relights = soulshale_world::chunks::Relights {
        computed: 3,
        discarded: 1,
        time: soulshale_platform::time::Duration::from_millis(7),
    };
    world.waste.made_full = 5;
    world.waste.steps_skipped = 2;
    world.waste.loads_cancelled = 1;
    world.waste.done_unneeded = 3;
    world.waste.unloaded_unfinished = 4;
    world.waste.unloaded_unsent = 6;
    world.waste.reloaded = 7;
    world
}

fn sample_finished(server: &crate::server::Server, kind: Kind) -> Finished {
    Finished {
        source: crate::commands::CommandSource::new(
            server.frame().shared(),
            crate::commands::SourceKind::Server,
            4,
            crate::world::WorldId(0),
            soulshale_base::Vec3::new(0.0, 0.0, 0.0),
            (0.0, 0.0),
            None,
        ),
        kind,
        wall: soulshale_platform::time::Duration::from_secs(2),
        ticks: 20,
        server: [
            soulshale_platform::time::Duration::from_millis(4),
            soulshale_platform::time::Duration::ZERO,
            soulshale_platform::time::Duration::from_millis(2),
        ],
        tick_time: soulshale_platform::time::Duration::from_millis(100),
        plugins: vec![PluginTime {
            name: "Example".into(),
            time: soulshale_platform::time::Duration::from_millis(5),
            calls: 7,
        }],
    }
}

#[test]
fn report_returns_not_found_and_rejects_unknown_kind() {
    let (_dir, server) = start("plugin-reports-empty", "");
    let services = server.services();
    let caller = Caller::server();
    assert_eq!(
        ServerGlobal::report(&services, &caller, report_kind::LAG)
            .unwrap_err()
            .code,
        status::NOT_FOUND
    );
    assert_eq!(
        ServerGlobal::report(&services, &caller, report_kind::PROFILE)
            .unwrap_err()
            .code,
        status::NOT_FOUND
    );
    assert_eq!(
        ServerGlobal::report(&services, &caller, 99)
            .unwrap_err()
            .code,
        status::INVALID_ARGUMENT
    );
}

#[test]
fn report_returns_lag_and_profile_json() {
    let (dir, server) = start("plugin-reports-lag-profile", "");
    let worlds = vec![("minecraft:overworld".to_owned(), sample_world())];
    crate::commands::lag_finished(
        &server.global,
        &sample_finished(&server, Kind::Lag),
        &worlds,
    );
    crate::commands::profile_finished(
        &server.global,
        &dir.join("profiles"),
        &sample_finished(&server, Kind::Profile),
        &worlds,
    );
    let services = server.services();
    let caller = Caller::server();

    let lag: Value =
        serde_json::from_str(&ServerGlobal::report(&services, &caller, report_kind::LAG).unwrap())
            .unwrap();
    assert_eq!(lag["schema"], 1);
    assert_eq!(lag["kind"], "lag");
    assert_eq!(lag["ticks"], 20);
    assert!((lag["mspt"].as_f64().unwrap() - 5.0).abs() < 1e-9);
    assert!((lag["tps"].as_f64().unwrap() - 10.0).abs() < 1e-9);
    let top_chunk = &lag["rankings"]["chunks"][0];
    assert_eq!(top_chunk["chunk"]["dimension"], "minecraft:overworld");
    assert_eq!(top_chunk["chunk"]["x"], 3);
    assert_eq!(top_chunk["chunk"]["z"], -5);
    assert_eq!(lag["rankings"]["entities"][0]["name"], "zombie");
    assert_eq!(
        lag["rankings"]["blocks"][0]["name"],
        "hopper (block entity)"
    );
    assert_eq!(lag["rankings"]["worlds"][0]["name"], "overworld");
    assert_eq!(lag["rankings"]["plugins"][0]["name"], "Example");
    assert_eq!(lag["rankings"]["plugins"][0]["count"], 7);

    let prof: Value = serde_json::from_str(
        &ServerGlobal::report(&services, &caller, report_kind::PROFILE).unwrap(),
    )
    .unwrap();
    assert_eq!(prof["schema"], 1);
    assert_eq!(prof["kind"], "profile");
    assert_eq!(prof["ticks"], 20);
    assert!((prof["mspt"].as_f64().unwrap() - 5.0).abs() < 1e-9);
    assert!((prof["tps"].as_f64().unwrap() - 10.0).abs() < 1e-9);
    assert_eq!(prof["sync_loads"]["count"], 2);
    assert_eq!(prof["sync_loads"]["millis"], 12);
    assert_eq!(prof["relights"]["computed"], 3);
    assert_eq!(prof["relights"]["discarded"], 1);
    assert_eq!(prof["relights"]["millis"], 7);
    assert_eq!(prof["waste"]["made_full"], 5);
    assert_eq!(prof["waste"]["steps_skipped"], 2);
    assert_eq!(prof["waste"]["loads_cancelled"], 1);
    assert_eq!(prof["waste"]["done_unneeded"], 3);
    assert_eq!(prof["waste"]["unloaded_unfinished"], 4);
    assert_eq!(prof["waste"]["unloaded_unsent"], 6);
    assert_eq!(prof["waste"]["reloaded"], 7);
    assert_ne!(prof["phases"].as_array().unwrap().len(), 0);
    assert_ne!(prof["unattributed"].as_array().unwrap().len(), 0);
    assert_eq!(prof["spawning"][0]["name"], "ambient");
    assert_eq!(prof["entity_types"][0]["name"], "zombie");
    assert_eq!(prof["chunks"][0]["chunk"]["x"], 1);
    assert_eq!(prof["chunks"][0]["chunk"]["z"], -2);
    assert_eq!(prof["plugins"][0]["name"], "Example");
    assert_eq!(prof["block_work"][0]["name"], "hopper (block entity)");
}

#[test]
fn tps_is_zero_when_seconds_is_zero_or_causes_overflow() {
    let (_dir, server) = start("plugin-reports-tps-guard", "");
    let worlds = vec![("minecraft:overworld".to_owned(), sample_world())];
    for wall in [
        soulshale_platform::time::Duration::ZERO,
        soulshale_platform::time::Duration::from_nanos(1),
    ] {
        let mut f_lag = sample_finished(&server, Kind::Lag);
        f_lag.wall = wall;
        crate::commands::lag_finished(&server.global, &f_lag, &worlds);
        let lag: Value = serde_json::from_str(
            &ServerGlobal::report(&server.services(), &Caller::server(), report_kind::LAG).unwrap(),
        )
        .unwrap();
        assert!(lag["tps"].as_f64().is_some_and(f64::is_finite), "{lag}");
    }
    let mut prof = crate::profiler::report(&sample_finished(&server, Kind::Profile), &worlds);
    prof.seconds = f64::MIN_POSITIVE;
    let parsed: Value = serde_json::from_str(&crate::profiler::json::profile_json(&prof)).unwrap();
    assert_eq!(parsed["tps"], 0.0);
    prof.seconds = 0.0;
    let parsed: Value = serde_json::from_str(&crate::profiler::json::profile_json(&prof)).unwrap();
    assert_eq!(parsed["tps"], 0.0);
}

#[test]
fn memory_json_matches_memory_data_totals_and_fields() {
    let mut facts = crate::commands::soulshale_cmd::ServerFacts::for_test();
    facts.allocator = crate::budget::AllocatorMemory {
        active: Some(40 << 20),
        reserve: Some(4 << 20),
    };
    facts.net = Some(soulshale_net::NetMemory {
        connections: 2,
        buffers: 1 << 20,
        queued: 512,
    });
    let worlds = [crate::diagnostics::WorldSnapshot {
        dimension: "minecraft:overworld".to_owned(),
        memory: Some(crate::diagnostics::WorldMemory {
            chunks: 2 << 20,
            chunk_stored: 4096,
            entities: 2048,
            block_entities: 1024,
            packets: 8192,
            generation_state: 512,
            generation: 256,
            generation_jobs: 2,
            generator: true,
        }),
        ..crate::diagnostics::WorldSnapshot::default()
    }];
    let process = soulshale_platform::limits::ProcessStats {
        rss: Some(64 << 20),
        owned: Some(56 << 20),
        peak: Some(80 << 20),
        threads: Some(8),
        cpu_seconds: Some(1.0),
    };
    let data = crate::commands::memory_data(&facts, &worlds, process, Some(8192));
    let mem: Value = serde_json::from_str(&crate::profiler::json::memory_json(&data)).unwrap();
    assert_eq!(mem["process_rss_bytes"], 64 << 20);
    assert_eq!(mem["process_peak_bytes"], 80 << 20);
    assert_eq!(mem["process_owned_bytes"], 56 << 20);
    assert_eq!(mem["memory_limit_bytes"], 1 << 30);
    assert_eq!(mem["huge_pages_bytes"], 8192);
    assert_eq!(mem["program_bytes"], 8 << 20);
    assert_eq!(mem["allocator_reserve_bytes"], 4 << 20);
    assert_eq!(mem["outside_heap_bytes"], 12 << 20);
    assert_eq!(mem["other_bytes"], data.other_bytes.unwrap());
    assert_eq!(mem["network"]["connections"], 2);
    assert_eq!(mem["network"]["buffers_bytes"], 1 << 20);
    assert_eq!(mem["network"]["queued_bytes"], 512);
    let w = &mem["worlds"][0];
    assert_eq!(mem["totals"]["chunks_bytes"], w["chunks_bytes"]);
    assert_eq!(mem["totals"]["chunk_stored_bytes"], w["chunk_stored_bytes"]);
    assert_eq!(mem["totals"]["entities_bytes"], w["entities_bytes"]);
    assert_eq!(
        mem["totals"]["block_entities_bytes"],
        w["block_entities_bytes"]
    );
    assert_eq!(
        mem["totals"]["chunk_packets_bytes"],
        w["chunk_packets_bytes"]
    );
    assert_eq!(
        mem["totals"]["generation_state_bytes"],
        w["generation_state_bytes"]
    );
    assert_eq!(
        mem["totals"]["generation_jobs_bytes"],
        w["generation_jobs_bytes"]
    );
    assert_eq!(w["generation_jobs"], 2);
    assert_eq!(w["generator_loaded"], true);
}

#[test]
fn report_returns_memory_json_from_background_thread_and_stops_when_stopping() {
    let (_dir, mut server) = start("plugin-reports-memory", "");
    let raw = aside(&mut server, |services| {
        ServerGlobal::report(&services, &Caller::server(), report_kind::MEMORY)
    })
    .unwrap();
    let mem: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(mem["schema"], 1);
    assert_eq!(mem["kind"], "memory");
    assert_eq!(mem["tick_history_bytes"], crate::tick_rate::HISTORY * 8);
    assert_eq!(mem["jvm"], false);
    assert_ne!(mem["worlds"].as_array().unwrap().len(), 0);
    assert_eq!(mem["worlds"][0]["dimension"], "minecraft:overworld");
    let worlds = mem["worlds"].as_array().unwrap();
    let sum = |key: &str| worlds.iter().map(|w| w[key].as_u64().unwrap()).sum::<u64>();
    assert_eq!(
        mem["totals"]["chunks_bytes"].as_u64().unwrap(),
        sum("chunks_bytes")
    );
    assert_eq!(
        mem["totals"]["chunk_stored_bytes"].as_u64().unwrap(),
        sum("chunk_stored_bytes")
    );

    crate::operator::trim::stop(server.frame());
    let err = ServerGlobal::report(&server.services(), &Caller::server(), report_kind::MEMORY)
        .unwrap_err();
    assert_eq!(err.code, status::WRONG_PHASE);
}

struct ReportReader;

impl soulshale_plugin::Plugin for ReportReader {
    fn load(_: &mut soulshale_plugin::Load<Self>) -> soulshale_plugin::Result<Self> {
        use soulshale_plugin::ErrorCode;
        use soulshale_plugin::server::{report, report_kind as kind};
        // Inside a plugin callback, LAG/PROFILE work and MEMORY refuses to wait.
        assert_eq!(report(kind::LAG).unwrap_err().code(), ErrorCode::NotFound);
        assert_eq!(
            report(kind::PROFILE).unwrap_err().code(),
            ErrorCode::NotFound
        );
        assert_eq!(report(99).unwrap_err().code(), ErrorCode::InvalidArgument);
        assert_eq!(
            report(kind::MEMORY).unwrap_err().code(),
            ErrorCode::WrongPhase
        );
        Ok(Self)
    }
}

extern "C" fn report_reader() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<ReportReader>>()
}

#[test]
fn serialized_background_task_refuses_memory_but_concurrent_and_sdk_work() {
    if !super::own_process::is_own(
        module_path!(),
        "serialized_background_task_refuses_memory_but_concurrent_and_sdk_work",
    ) {
        return;
    }
    let (dir, mut server) = start("plugin-reports-sdk", "");
    let manifest = "id = \"report-reader\"\nname = \"report-reader\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"report-reader\"\n";
    server
        .global
        .plugin
        .plugins
        .load_linked(manifest, report_reader)
        .expect("the plugin loads");
    let host = server.global.plugin.plugins.clone();
    host.enable_linked(
        "report-reader",
        &mut super::lent::LentWorlds::new(&mut server),
    );

    // Default `run_async` on a serialized plugin holds SerialLock: MEMORY must refuse!
    let (async_tx, async_rx) = mpsc::channel();
    soulshale_plugin::scheduler::run_async(move || {
        let code = soulshale_plugin::server::report(report_kind::MEMORY)
            .expect_err("serialized run_async must not wait for server")
            .code();
        let _ = async_tx.send(code);
    })
    .unwrap();
    let deadline = Instant::now() + WAIT;
    let async_code = loop {
        if let Ok(code) = async_rx.try_recv() {
            break code;
        }
        assert!(Instant::now() < deadline, "run_async finished");
        server.step_once();
    };
    assert_eq!(async_code, soulshale_plugin::ErrorCode::WrongPhase);

    // `run_concurrent` holds no SerialLock: MEMORY succeeds!
    let (conc_tx, conc_rx) = mpsc::channel();
    soulshale_plugin::scheduler::run_concurrent(move || {
        let _ = conc_tx.send(soulshale_plugin::server::report(report_kind::MEMORY));
    })
    .unwrap();
    let deadline = Instant::now() + WAIT;
    let conc_json = loop {
        if let Ok(res) = conc_rx.try_recv() {
            break res.expect("run_concurrent reads memory report");
        }
        assert!(Instant::now() < deadline, "run_concurrent finished");
        server.step_once();
    };
    let mem: Value = serde_json::from_str(&conc_json).unwrap();
    assert_eq!(mem["schema"], 1);
    assert_eq!(mem["kind"], "memory");

    let worlds = vec![("minecraft:overworld".to_owned(), sample_world())];
    crate::commands::lag_finished(
        &server.global,
        &sample_finished(&server, Kind::Lag),
        &worlds,
    );
    crate::commands::profile_finished(
        &server.global,
        &dir.join("profiles"),
        &sample_finished(&server, Kind::Profile),
        &worlds,
    );
    let lag: Value =
        serde_json::from_str(&soulshale_plugin::server::report(report_kind::LAG).unwrap()).unwrap();
    assert_eq!(lag["schema"], 1);
    assert_eq!(lag["kind"], "lag");
    let prof: Value =
        serde_json::from_str(&soulshale_plugin::server::report(report_kind::PROFILE).unwrap())
            .unwrap();
    assert_eq!(prof["schema"], 1);
    assert_eq!(prof["kind"], "profile");
    server.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}
