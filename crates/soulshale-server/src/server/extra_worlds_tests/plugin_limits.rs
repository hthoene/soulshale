//! What a sandboxed plugin may not do holds for what it leaves behind to run later too, and
//! `commands.blocked` for the plugin calls that do the same as a command.

use std::sync::atomic::{AtomicU32, Ordering};

use soulshale_abi::hosting::ChildPlugin;
use soulshale_abi::{Str, size_of, status};
use soulshale_plugin::{Command, Load, Plugin, raw};
use soulshale_plugin_host::Switched;
use soulshale_plugin_host::api::ServerGlobal;

use super::*;

/// How often the command of the plugin that runs others ran.
static MANAGED: AtomicU32 = AtomicU32::new(0);

/// A plugin that runs another one in a sandbox and has a command to manage it.
struct Layer;

impl Plugin for Layer {
    fn load(load: &mut Load<Self>) -> soulshale_plugin::Result<Self> {
        load.command(Command::literal("sandboxes").executes(|_, _, _| {
            MANAGED.fetch_add(1, Ordering::Relaxed);
            Ok(1)
        }))?;
        let guest = ChildPlugin {
            size: size_of::<ChildPlugin>(),
            id: Str::new("guest"),
            name: Str::new("guest"),
            version: Str::new("1"),
            description: Str::EMPTY,
            authors: Str::EMPTY,
            website: Str::EMPTY,
            group: Str::EMPTY,
            flags: 0,
            sha256: Str::EMPTY,
        };
        // SAFETY: the record and its strings live during the call.
        unsafe { raw::hosting::add_child(&guest) }?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Layer>>()
}

/// Runs `line` as a plugin's console command, and what it left behind for the next ticks.
fn run(server: &mut Server, sandboxed: bool, line: &str) {
    server.handle().plugin_console(line.to_owned(), sandboxed);
    for _ in 0..4 {
        server.step_once();
    }
}

#[test]
fn a_sandboxed_plugin_leaves_nothing_behind_that_may_do_more() {
    if !own_process::is_own(
        module_path!(),
        "a_sandboxed_plugin_leaves_nothing_behind_that_may_do_more",
    ) {
        return;
    }
    let dir = new_dir("plugin-limits");
    let functions = dir.join("world/datapacks/trial/data/trial/function");
    fs::create_dir_all(&functions).unwrap();
    let meta = r#"{"pack": {"description": "T", "min_format": 100, "max_format": 9999}}"#;
    fs::write(dir.join("world/datapacks/trial/pack.mcmeta"), meta).unwrap();
    fs::write(functions.join("go.mcfunction"), "soulshale schedule run t").unwrap();
    write_config(&dir, "");
    let properties = dir.join("server.properties");
    let text = fs::read_to_string(&properties).unwrap() + "function-permission-level=4\n";
    fs::write(&properties, text).unwrap();
    let mut server = start_with(&dir, true, |_| {}).expect("server starts");
    let host = server.global.plugin.plugins.clone();
    let manifest =
        "id = \"layer\"\nname = \"layer\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"l\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    let on = host.enable_linked("layer", &mut lent::LentWorlds::new(&mut server));
    assert_eq!(on, Switched::On { pack: false });
    drop(std::panic::take_hook());
    server.step_once();

    let has_task = |server: &Server, name| server.config().schedule.task(name).is_some();
    let required = |server: &Server| server.config().server.plugins.required.len();
    let ran = |server: &Server| {
        let storage = server.global.systems.game.storage();
        storage.get("trial:task").is_some()
    };
    let add = |name: &str| {
        format!(
            "soulshale schedule add {name} command \"daily 04:00\" \
             data merge storage trial:task {{ran:1b}}"
        )
    };
    run(&mut server, false, &add("t"));
    assert!(has_task(&server, "t"), "a trusted plugin adds one");
    for line in [
        &*add("s"),
        "soulshale schedule run t",
        "soulshale schedule remove t",
        "schedule function trial:go 1t",
        "soulshale config set plugins.required [\"guest\"]",
        "sandboxes",
        "execute run sandboxes",
        "soulshale schedule add a announce \"daily 04:00\" Hello",
    ] {
        run(&mut server, true, line);
    }
    assert!(!has_task(&server, "s"), "no task with a command");
    assert!(has_task(&server, "t"), "the operator's task stays");
    assert!(has_task(&server, "a"), "other tasks are allowed");
    assert!(!ran(&server), "neither at once nor over the function");
    assert_eq!(required(&server), 0);
    assert_eq!(MANAGED.load(Ordering::Relaxed), 0);

    run(&mut server, false, "schedule function trial:go 1t");
    assert!(ran(&server), "the same function and task of the operator");
    let required_guest = "soulshale config set plugins.required [\"guest\"]";
    run(&mut server, false, required_guest);
    assert_eq!(required(&server), 1);
    run(&mut server, false, "sandboxes");
    assert_eq!(MANAGED.load(Ordering::Relaxed), 1);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn blocked_commands_are_blocked_for_plugin_calls() {
    let calls = |server: &mut Server| {
        let services = server.services();
        let caller = Caller::server();
        let world = handle(&services, WorldId(0));
        let answers = [
            services.schedule_restart(&caller, 3600, ""),
            services.start_backup(&caller),
            services.start_pregen(&caller, world, 0, 0, 1),
        ];
        server.step_once();
        answers.map(|answer| answer.map_err(|e| e.code))
    };
    let blocked = "[commands]\nblocked = [\"soul restart\", \"soulshale backup\", \
                   \"soulshale pregen\"]\n";
    let (dir, mut server) = start("blocked-calls", blocked);
    assert_eq!(calls(&mut server), [Err(status::DENIED); 3]);
    assert!(server.frame().operator.restart.plan().is_none());
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
    let (dir, mut server) = start("allowed-calls", "");
    let restart = server
        .services()
        .schedule_restart(&Caller::server(), 3600, "");
    assert!(restart.is_ok());
    server.step_once();
    assert!(server.frame().operator.restart.plan().is_some());
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
