//! A command of a hosted plugin that answers `BUSY`: its sender reads why nothing happened, once,
//! instead of Vanilla's general error.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, Ordering};

use soulshale_abi::commands::{
    CommandInvocation, CommandNode, CommandSpec, Commands, arg, node, node_index,
};
use soulshale_abi::hosting::ChildPlugin;
use soulshale_abi::interop::interop_status;
use soulshale_abi::{self as abi, HostRoot, Items, PluginId, Status, Str, size_of, status};
use soulshale_plugin::{Load, Plugin, raw};
use soulshale_plugin_host::Switched;

use super::*;

/// The server's functions.
static ROOT: OnceLock<&HostRoot> = OnceLock::new();
/// What the guest's command answers.
static ANSWER: AtomicI32 = AtomicI32::new(0);

struct Layer;

unsafe extern "C" fn run(
    _: *mut c_void,
    _: abi::Ctx,
    _: *const CommandInvocation,
    _: *mut i32,
) -> Status {
    ANSWER.load(Ordering::Relaxed)
}

impl Plugin for Layer {
    fn load(_: &mut Load<Self>) -> soulshale_plugin::Result<Self> {
        let guest = ChildPlugin {
            size: size_of::<ChildPlugin>(),
            id: Str::new("guard"),
            name: Str::new("guard"),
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
        let nodes = [CommandNode {
            parent: node_index::ROOT,
            kind: node::LITERAL,
            name: Str::new("regions"),
            arg_type: arg::BOOL,
            has_min: 0,
            min: 0.0,
            has_max: 0,
            max: 0.0,
            level: 0,
            permission: Str::EMPTY,
            executes: 1,
            suggests: 0,
        }];
        let spec = CommandSpec {
            size: size_of::<CommandSpec>(),
            nodes: Items::new(&nodes),
            execute: run,
            suggest: None,
            user: std::ptr::null_mut(),
            flags: 0,
            registries: Items::EMPTY,
        };
        let root = ROOT.get().expect("noted before");
        let mut minor = 0;
        // SAFETY: the server's functions; the records live for the calls.
        let added = unsafe {
            let name = Str::new(Commands::NAME);
            let table = (root.interface)(guest, name, Commands::MAJOR, 20, &raw mut minor);
            ((*table.cast::<Commands>()).add)(guest, &raw const spec)
        };
        assert_eq!(added, status::OK);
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

fn rcon(server: &mut Server, line: &str) -> String {
    let out = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&out);
    server.run_remote_command(
        line.to_owned(),
        crate::commands::RconOutput::new("127.0.0.1:25575".to_owned(), 0),
        Box::new(move |text| *sink.lock().unwrap() = Some(text)),
    );
    let text = out.lock().unwrap().take();
    text.unwrap_or_else(|| panic!("`{line}` answered at once"))
}

#[test]
fn the_sender_of_a_busy_plugins_command_is_told_to_try_again() {
    let name = "the_sender_of_a_busy_plugins_command_is_told_to_try_again";
    if !own_process::is_own(module_path!(), name) {
        return;
    }
    let (dir, mut server) = start("busy-command", "");
    let host = server.global.plugin.plugins.clone();
    let manifest =
        "id = \"layer\"\nname = \"layer\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"l\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    let on = host.enable_linked("layer", &mut lent::LentWorlds::new(&mut server));
    assert_eq!(on, Switched::On { pack: false });
    drop(std::panic::take_hook());
    server.step_once();

    ANSWER.store(interop_status::BUSY, Ordering::Relaxed);
    let busy = rcon(&mut server, "regions");
    let text = "Soulshale » guard is busy right now. Try again in a moment.";
    assert_eq!(busy.trim_end(), text);
    let stored = "execute store success storage trial:done ok byte 1 run regions";
    assert_eq!(rcon(&mut server, stored).trim_end(), text);

    ANSWER.store(status::ERROR, Ordering::Relaxed);
    let failed = rcon(&mut server, "regions");
    assert!(failed.contains("command.failed"), "{failed}");
    ANSWER.store(status::OK, Ordering::Relaxed);
    assert_eq!(rcon(&mut server, "regions"), "");
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
