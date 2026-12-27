//! Profile lookups of a plugin while Mojang's services hang: the server and the plugin go on, and
//! only the build that asked hears the end.

use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use soulshale_net::profiles::{Fetched, ProfileSource};
use soulshale_plugin::prelude::*;
use soulshale_plugin::{ErrorCode, OfflinePlayer, abi};
use soulshale_protocol::types::GameProfile;

use super::*;

static HANGS: AtomicBool = AtomicBool::new(true);
static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Knows every name, once it answers.
struct Hanging;

impl ProfileSource for Hanging {
    fn by_name(&self, name: &str) -> Fetched<(u128, String)> {
        let deadline = Instant::now() + WAIT;
        while HANGS.load(Ordering::Relaxed) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        Fetched::Found((77, name.to_owned()))
    }

    fn by_id(&self, _: u128) -> Fetched<GameProfile> {
        Fetched::Unavailable
    }
}

struct Heads;

impl Plugin for Heads {
    fn load(load: &mut Load<Self>) -> Result<Self> {
        load.on::<event::PlayerLeave>().handle(|_, _, _| {
            LOG.lock().unwrap().push("leave".to_owned());
            Ok(())
        })?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Heads>>()
}

fn begin(name: &str, data: &Arc<()>) -> Result<()> {
    let data = Arc::clone(data);
    OfflinePlayer::begin_lookup(name, 0, move |_, found| {
        let profile: serde_json::Value = serde_json::from_str(&found?).unwrap();
        let name = profile["name"].as_str().unwrap().to_owned();
        LOG.lock().unwrap().push(name);
        drop(data);
        Ok(())
    })
}

/// Ticks until `done`, then what the plugin heard.
fn heard(server: &mut Server, done: impl Fn() -> bool) -> Vec<String> {
    let deadline = Instant::now() + WAIT;
    while !done() && Instant::now() < deadline {
        server.step_once();
    }
    assert!(done(), "in time");
    std::mem::take(&mut *LOG.lock().unwrap())
}

fn said() -> bool {
    !LOG.lock().unwrap().is_empty()
}

#[test]
fn nobody_waits_for_a_profile_lookup() {
    if !own_process::is_own(module_path!(), "nobody_waits_for_a_profile_lookup") {
        return;
    }
    let (dir, mut server) = start("profile-lookups", "");
    server
        .global
        .plugin
        .profiles
        .lookup
        .use_source(Box::new(Hanging));
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"heads\"\nname = \"heads\"\nversion = \"1.0.0\"\napi = \"1.0\"\n\
                    library = \"heads\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    let runs = host.reload_linked("heads", entry, &mut lent::LentWorlds::new(&mut server));
    drop(std::panic::take_hook());
    runs.expect("the plugin runs");
    let inbound = server.join_unread("Alex", 5, None, 2);
    server.step_until_held(WorldId(0), 5);

    // Known already: later all the same.
    let data = Arc::new(());
    begin("Alex", &data).unwrap();
    assert!(!said());
    assert_eq!(heard(&mut server, said), ["Alex"]);
    let mistake = begin("no name", &data).unwrap_err();
    assert_eq!(mistake.code(), ErrorCode::InvalidArgument);

    // A player leaves while the services hang.
    for n in 0..32 {
        begin(&format!("old{n}"), &data).unwrap();
    }
    assert_eq!(begin("more", &data).unwrap_err().code(), ErrorCode::Limit);
    drop(inbound);
    assert_eq!(heard(&mut server, said), ["leave"]);

    // The next build has room of its own and hears only its own lookup.
    let runs = host.reload_linked("heads", entry, &mut lent::LentWorlds::new(&mut server));
    drop(std::panic::take_hook());
    runs.expect("the plugin runs again");
    begin("new", &data).unwrap();
    server.step_once();
    assert!(!said());
    HANGS.store(false, Ordering::Relaxed);
    let all_freed = || Arc::strong_count(&data) == 1;
    assert_eq!(heard(&mut server, all_freed), ["new"]);

    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
