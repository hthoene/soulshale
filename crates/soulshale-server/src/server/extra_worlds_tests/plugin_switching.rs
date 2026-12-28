//! A plugin that turns others on and off (`lifecycle.set_plugin_enabled`): under the rules of
//! `/soulshale plugins`, and only after its own call ended.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use soulshale_abi::entities::{Entities, prop};
use soulshale_abi::hosting::{ChildPlugin, Hosting};
use soulshale_abi::lifecycle::{ChangeSpec, Lifecycle, PluginChange};
use soulshale_abi::scheduler::Scheduler;
use soulshale_abi::worlds::Worlds;
use soulshale_abi::{
    self as abi, Bytes, DataValue, HostRoot, PluginId, Status, Str, Value, WorldHandle, data_type,
    size_of, status,
};
use soulshale_plugin::plugins::{self, ChangeResult, PluginKind, PluginState};
use soulshale_plugin::{Command, ErrorCode, Load, Owner, Plugin, raw, scheduler};
use soulshale_plugin_host::{
    CHILD_MANAGER_SERVICE, ManagedPlugin, ManagerEnd, ManagerRequest, ManagerTable, Switched,
    manager_end,
};

use super::*;

/// What the plugin turns on (or off) with its next command.
static ASKS: Mutex<(&str, bool)> = Mutex::new(("", false));
/// The answers to it, and the ends it heard of.
static ANSWERS: Mutex<Vec<Result<(), ErrorCode>>> = Mutex::new(Vec::new());
static ENDS: Mutex<Vec<ChangeResult>> = Mutex::new(Vec::new());
/// Whether the command runs right now, and how often the guest's manager was asked meanwhile.
static IN_COMMAND: AtomicBool = AtomicBool::new(false);
static EARLY: AtomicU32 = AtomicU32::new(0);
/// The server's functions, and the guest's number.
static ROOT: OnceLock<&HostRoot> = OnceLock::new();
static GUEST: AtomicU32 = AtomicU32::new(0);

/// A player, and what a task of the plugin read of it ([`say`]).
const ALEX: u128 = 0x2829;
static SAID: Mutex<Vec<[bool; 6]>> = Mutex::new(Vec::new());

/// A plugin that runs another one in a sandbox and turns plugins on and off.
struct Layer;

unsafe extern "C" fn manage(request: *const ManagerRequest) -> Status {
    if IN_COMMAND.load(Ordering::Relaxed) {
        EARLY.fetch_add(1, Ordering::Relaxed);
    }
    let end = ManagerEnd {
        size: size_of::<ManagerEnd>(),
        result: manager_end::OFF,
        text: Str::EMPTY,
    };
    // SAFETY: the server's request and function; the records live for the call.
    unsafe { ((*request).done)((*request).ticket, &raw const end) };
    status::OK
}

unsafe extern "C" fn no_plugins(
    _: *mut std::ffi::c_void,
    _: unsafe extern "C" fn(*mut std::ffi::c_void, *const ManagedPlugin),
) {
}

static MANAGER: ManagerTable = ManagerTable {
    size: size_of::<ManagerTable>(),
    run: manage,
    plugins: no_plugins,
};

impl Plugin for Layer {
    fn load(load: &mut Load<Self>) -> soulshale_plugin::Result<Self> {
        load.command(Command::literal("turn").executes(|_, _, _| {
            IN_COMMAND.store(true, Ordering::Relaxed);
            let (id, on) = *ASKS.lock().unwrap();
            let answer = plugins::set_enabled(id, on, |_, end| {
                ENDS.lock().unwrap().push(end.result);
                Ok(())
            });
            ANSWERS.lock().unwrap().push(answer.map_err(|e| e.code()));
            let guest = plugins::all()?.into_iter().find(|p| p.id == "guest");
            let guest = guest.expect("the guest is listed");
            assert_eq!(guest.kind, PluginKind::Sandboxed);
            assert_eq!(guest.state, PluginState::Running, "not during this call");
            IN_COMMAND.store(false, Ordering::Relaxed);
            Ok(1)
        }))?;
        for (command, owner) in [("exclusive", Owner::Exclusive), ("global", Owner::Global)] {
            load.command(Command::literal(command).executes(move |_, _, _| {
                let exclusive = matches!(owner, Owner::Exclusive);
                scheduler::run_on(owner, 0, move |ctx| {
                    say(ctx.raw(), true);
                    say(ctx.raw(), false);
                    store(ctx.raw());
                    save(ctx.raw(), exclusive);
                    Ok(())
                })?;
                Ok(1)
            }))?;
        }
        load.command(Command::literal("remove").executes(|_, _, _| {
            raw::hosting::remove_child(GUEST.load(Ordering::Relaxed))?;
            Ok(1)
        }))?;
        soulshale_plugin::provide_service(CHILD_MANAGER_SERVICE, 2, &MANAGER)?;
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
        let guest = unsafe { raw::hosting::add_child(&guest) }?;
        GUEST.store(guest, Ordering::Relaxed);
        Ok(Self)
    }
}

/// The SDK's `load`, which notes the server's functions first.
unsafe extern "C" fn load(root: *const HostRoot, id: PluginId) -> Status {
    // SAFETY: the server's table lives as long as the process.
    let _ = ROOT.set(unsafe { &*root });
    // SAFETY: the arguments of this call.
    unsafe { ((*sdk()).load)(root, id) }
}

fn sdk() -> *const abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Layer>>()
}

extern "C" fn entry() -> *const abi::PluginInfo {
    // SAFETY: the SDK's record is static.
    Box::leak(Box::new(abi::PluginInfo {
        load,
        ..unsafe { *sdk() }
    }))
}

unsafe extern "C" fn never(
    _: *mut std::ffi::c_void,
    _: abi::Ctx,
    _: *const PluginChange,
) -> Status {
    panic!("a refused change ends nowhere");
}

/// The interface `name` for the guest.
fn table<T>((name, major): (&str, u16), minor: u16) -> &'static T {
    let guest = GUEST.load(Ordering::Relaxed);
    let root = ROOT.get().expect("the plugin loaded");
    let mut has = 0;
    // SAFETY: the server's function; its tables live as long as the process.
    unsafe { &*(root.interface)(guest, Str::new(name), major, minor, &raw mut has).cast::<T>() }
}

/// What the server answers the guest that asks itself.
fn asked_by_the_guest() -> Status {
    let guest = GUEST.load(Ordering::Relaxed);
    let table: &Lifecycle = table((Lifecycle::NAME, Lifecycle::MAJOR), 3);
    let spec = ChangeSpec {
        size: size_of::<ChangeSpec>(),
        done: never,
        drop: None,
        user: std::ptr::null_mut(),
    };
    // SAFETY: the server's function; the record lives for the call.
    unsafe { (table.set_plugin_enabled)(guest, Str::new("layer"), 0, &raw const spec) }
}

/// Runs `f` while the calls through the hosting plugin's context `own` count for the guest.
fn as_guest<R>(own: abi::Ctx, f: impl FnOnce() -> R) -> R {
    let hosting: &Hosting = table((Hosting::NAME, Hosting::MAJOR), 9);
    let guest = GUEST.load(Ordering::Relaxed);
    // SAFETY: the server's function, with the context of the running task.
    let speak_for = |child| unsafe { (hosting.speak_for)(own, child) };
    assert_eq!(speak_for(u32::MAX), status::NOT_FOUND);
    assert_eq!(speak_for(guest), status::OK);
    let r = f();
    assert_eq!(speak_for(0), status::OK);
    r
}

/// Stores a value of Alex under a key without a namespace, once for the guest and once for the
/// hosting plugin.
fn store(own: abi::Ctx) {
    let entities: &Entities = table((Entities::NAME, Entities::MAJOR), 0);
    let set = |value: u8| {
        let value = DataValue {
            kind: data_type::BYTE,
            bytes: Bytes::new(&[value]),
        };
        let (alex, key) = (abi::Uuid::from_u128(ALEX), Str::new("points"));
        // SAFETY: the server's function; the value lives for the call.
        let set = unsafe { (entities.set_data)(own, alex, key, &raw const value) };
        assert_eq!(set, status::OK);
    };
    as_guest(own, || set(1));
    set(2);
}

/// The guest reaches what the task may: every world to itself only in an exclusive one.
fn save(own: abi::Ctx, exclusive: bool) {
    let worlds: &Worlds = table((Worlds::NAME, Worlds::MAJOR), 0);
    let unknown = WorldHandle {
        index: 999,
        generation: 1,
    };
    // SAFETY: the server's function.
    let saved = as_guest(own, || unsafe { (worlds.save_now)(own, unknown, 0) });
    assert_eq!(saved == status::WRONG_OWNER, !exclusive, "{saved}");
}

/// Says for the guest, in a task of the hosting plugin with the context `own`, whether Alex is
/// pushed. Notes what the hosting plugin says then, what the guest says, and whether Alex is
/// pushed, each on the server and on the client.
fn say(own: abi::Ctx, pushed: bool) {
    let alex = abi::Uuid::from_u128(ALEX);
    let threads: &Scheduler = table((Scheduler::NAME, Scheduler::MAJOR), 2);
    let entities: &Entities = table((Entities::NAME, Entities::MAJOR), 39);
    let mut guests: abi::Ctx = std::ptr::null_mut();
    // SAFETY: the server's functions; the places and values live for the calls.
    unsafe {
        let guest = GUEST.load(Ordering::Relaxed);
        assert_eq!((threads.thread_ctx)(guest, &raw mut guests), status::OK);
        let get = |ctx, prop| {
            let mut value = std::mem::zeroed::<Value>();
            let read = (entities.get)(ctx, alex, prop, &raw mut value);
            assert_eq!(read, status::OK);
            value
        };
        for prop in [prop::PUSHED_ON_SERVER, prop::PUSHED_ON_CLIENT] {
            let mut value = get(guests, prop);
            value.i = i64::from(pushed);
            let set = (entities.set)(guests, alex, prop, &raw const value);
            assert_eq!(set, status::OK);
        }
        let read = [
            (own, prop::PUSHED_ON_SERVER),
            (own, prop::PUSHED_ON_CLIENT),
            (guests, prop::PUSHED_ON_SERVER),
            (guests, prop::PUSHED_ON_CLIENT),
            (own, prop::PUSHED_ON_SERVER_NOW),
            (own, prop::PUSHED_ON_CLIENT_NOW),
        ];
        let read = read.map(|(ctx, prop)| get(ctx, prop).i != 0);
        SAID.lock().unwrap().push(read);
    }
}

/// A plugin that hosts others starts and stops them in its own tasks: there it says through the
/// guest's context of the thread what counts for the guest alone, and that ends with the guest.
/// What it stores while it speaks for the guest has the guest's name.
#[test]
fn a_hosting_plugin_speaks_for_its_guest() {
    if !own_process::is_own(module_path!(), "a_hosting_plugin_speaks_for_its_guest") {
        return;
    }
    let (dir, mut server) = start("speaks-for-guest", "");
    let _alex = server.join_unread("Alex", ALEX, None, 2);
    server.step_until_held(WorldId(0), ALEX);
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"layer\"\nname = \"layer\"\nversion = \"1.0.0\"\napi = \"1.0\"\n\
                    library = \"l\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    host.enable_linked("layer", &mut lent::LentWorlds::new(&mut server));
    drop(std::panic::take_hook());
    server.step_once();
    let unpushed = |server: &mut Server| {
        travel::on(server, WorldId(0), |w| {
            let entities = &w.level().entities;
            let id = entities.player_by_uuid(ALEX).unwrap();
            entities.paper(id).is_some_and(|p| p.unpushed)
        })
    };
    for command in ["exclusive", "global"] {
        server.run_console_command(command);
        for _ in 0..3 {
            server.step_once();
        }
        let said = std::mem::take(&mut *SAID.lock().unwrap());
        let not = [true, true, false, false, false, false];
        assert_eq!(said, [[true; 6], not], "{command}");
        assert!(unpushed(&mut server), "{command}");
        let mut points = travel::on(&mut server, WorldId(0), |w| {
            let entities = &mut w.level_mut().entities;
            let id = entities.store.by_uuid(ALEX).unwrap();
            let data = std::mem::take(entities.persistent_data_mut(id).unwrap());
            data.iter()
                .map(|(key, value)| (key.to_owned(), value.clone()))
                .collect::<Vec<_>>()
        });
        points.sort_by(|a, b| a.0.cmp(&b.0));
        let byte = |key: &str, value| (key.to_owned(), soulshale_nbt::Tag::Byte(value));
        assert_eq!(
            points,
            [byte("guest:points", 1), byte("layer:points", 2)],
            "{command}"
        );
    }
    server.run_console_command("remove");
    server.step_once();
    server.step_once();
    assert!(!unpushed(&mut server), "it ends with the guest");
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_plugin_turns_others_off_under_the_rules_of_the_command() {
    if !own_process::is_own(
        module_path!(),
        "a_plugin_turns_others_off_under_the_rules_of_the_command",
    ) {
        return;
    }
    let blocked = "[commands]\nblocked = [\"soulshale plugins enable\"]\n";
    let (dir, mut server) = start("plugin-switching", blocked);
    let host = server.global.plugin.plugins.clone();
    let manifest =
        "id = \"layer\"\nname = \"layer\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"l\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    let on = host.enable_linked("layer", &mut lent::LentWorlds::new(&mut server));
    assert_eq!(on, Switched::On { pack: false });
    server.step_once();

    let mut turn = |id, on| {
        *ASKS.lock().unwrap() = (id, on);
        server.handle().plugin_console("turn".to_owned(), false);
        for _ in 0..4 {
            server.step_once();
        }
        let answers = std::mem::take(&mut *ANSWERS.lock().unwrap());
        (answers, std::mem::take(&mut *ENDS.lock().unwrap()))
    };
    let refused = |code| (vec![Err(code)], Vec::new());
    assert_eq!(turn("guest", true), refused(ErrorCode::Denied), "blocked");
    assert_eq!(turn("layer", false), refused(ErrorCode::Denied), "itself");
    assert_eq!(turn("nobody", false), refused(ErrorCode::NotFound));
    assert_eq!(asked_by_the_guest(), status::DENIED);
    let off = turn("guest", false);
    assert_eq!(off, (vec![Ok(())], vec![ChangeResult::Off]));
    assert_eq!(EARLY.load(Ordering::Relaxed), 0);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
