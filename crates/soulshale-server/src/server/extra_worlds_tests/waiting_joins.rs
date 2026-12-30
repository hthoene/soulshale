//! A join waits for a plugin that is busy with work of its own; the world goes on meanwhile, and
//! nothing of the player is there yet to be heard of or saved.

use std::sync::atomic::AtomicU32;

use soulshale_abi::hosting::{ChildPlugin, JoinGate};
use soulshale_abi::{Bool, Str, size_of};
use soulshale_command_exec::NoOtherLevels;
use soulshale_plugin::raw;
use soulshale_plugin_host::GlobalWorlds as _;

use super::*;

static BUSY: AtomicBool = AtomicBool::new(false);
/// How often the server asked the gate.
static ASKED: AtomicU32 = AtomicU32::new(0);
/// The join handler works longer than the joins of a tick may take.
static SLOW: AtomicBool = AtomicBool::new(false);
static JOINED: Mutex<Vec<u128>> = Mutex::new(Vec::new());
static LOG: Mutex<Vec<&str>> = Mutex::new(Vec::new());

extern "C" fn ready(_: *mut std::ffi::c_void) -> Bool {
    ASKED.fetch_add(1, Ordering::Relaxed);
    Bool::from(!BUSY.load(Ordering::Relaxed))
}

/// Runs another plugin that can be busy, and hears joins and leaves.
struct Layer;

impl Plugin for Layer {
    fn load(load: &mut Load<Self>) -> Result<Self> {
        load.on::<event::PlayerJoin>().handle(|_, _, e| {
            LOG.lock().unwrap().push("join");
            JOINED.lock().unwrap().push(e.player().to_u128());
            if SLOW.load(Ordering::Relaxed) {
                soulshale_platform::thread::sleep(std::time::Duration::from_millis(30));
            }
            Ok(())
        })?;
        load.on::<event::PlayerLeave>().handle(|_, _, _| {
            LOG.lock().unwrap().push("leave");
            Ok(())
        })?;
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
        let gate = JoinGate {
            size: size_of::<JoinGate>(),
            ready,
            drop: None,
            user: std::ptr::null_mut(),
        };
        // SAFETY: the records and their strings live during the calls; the gate has no data.
        unsafe {
            let guest = raw::hosting::add_child(&guest)?;
            raw::hosting::set_join_gate(guest, Some(&gate))?;
        }
        Ok(Self)
    }
}

extern "C" fn entry() -> *const abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Layer>>()
}

/// A player joins while the plugin is busy.
fn joins_with(server: &mut Server, player: u128) -> InboundSender {
    BUSY.store(true, Ordering::Relaxed);
    let line = Some(Arc::new(Line::default()) as Arc<dyn soulshale_game::player::PacketSink>);
    server.join_saved(&format!("Waiter{player}"), player, line, 2, None, None)
}

/// A player joins while the plugin is busy, up to the first "no" and some ticks more.
fn joins_busy(server: &mut Server, player: u128) -> InboundSender {
    let saved = server.player_store.load(player).unwrap();
    BUSY.store(true, Ordering::Relaxed);
    ASKED.store(0, Ordering::Relaxed);
    let line = Some(Arc::new(Line::default()) as Arc<dyn soulshale_game::player::PacketSink>);
    let inbound = server.join_saved("Waiter", player, line, 2, saved, None);
    let deadline = Instant::now() + WAIT;
    while ASKED.load(Ordering::Relaxed) == 0 && Instant::now() < deadline {
        server.step_once();
    }
    let (asked, time) = (
        ASKED.load(Ordering::Relaxed),
        server.global.world.level.game_time(),
    );
    assert!(asked > 0, "the server asks before it places the player");
    steps(server, 5);
    assert_eq!(server.global.world.level.game_time(), time + 5);
    assert_eq!(ASKED.load(Ordering::Relaxed), asked + 5);
    assert!(!server.holds_player(WorldId(0), player));
    // Taken for logins, but not online yet: nobody finds it.
    let players = &server.global.roster.players;
    assert_eq!((players.taken(), players.count()), (1, 0));
    assert_eq!(events(), [""; 0]);
    inbound
}

fn steps(server: &mut Server, ticks: usize) {
    for _ in 0..ticks {
        server.step_once();
    }
}

fn events() -> Vec<&'static str> {
    std::mem::take(&mut *LOG.lock().unwrap())
}

/// A server with the plugin that can be busy.
fn start_layer(test: &str) -> (PathBuf, Server) {
    let (dir, mut server) = start(test, "");
    let host = server.global.plugin.plugins.clone();
    let manifest =
        "id = \"layer\"\nname = \"layer\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"l\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    let on = host.enable_linked("layer", &mut lent::LentWorlds::new(&mut server));
    assert_eq!(on, soulshale_plugin_host::Switched::On { pack: false });
    drop(std::panic::take_hook());
    (dir, server)
}

#[test]
fn a_join_waits_for_a_busy_plugin_and_the_world_does_not() {
    if !own_process::is_own(
        module_path!(),
        "a_join_waits_for_a_busy_plugin_and_the_world_does_not",
    ) {
        return;
    }
    let (dir, mut server) = start_layer("waiting-joins");

    // Placed once the plugin is free.
    let inbound = joins_busy(&mut server, 1);
    BUSY.store(false, Ordering::Relaxed);
    steps(&mut server, 2);
    assert_eq!(events(), ["join"]);
    assert!(server.holds_player(WorldId(0), 1));
    drop(inbound);
    steps(&mut server, 3);
    assert_eq!(events(), ["leave"]);

    // The client leaves meanwhile: nobody hears of it, and nothing is saved.
    drop(joins_busy(&mut server, 2));
    steps(&mut server, 2);
    assert_eq!(server.global.roster.players.taken(), 0);
    BUSY.store(false, Ordering::Relaxed);
    steps(&mut server, 3);
    assert_eq!(events(), [""; 0]);
    assert!(server.player_store.load(2).unwrap().is_none());

    // The same player logs in again meanwhile: the first one goes at once, the second joins.
    let first = joins_busy(&mut server, 3);
    let sink = (server.global.roster.players)
        .taken_sink(crate::player_list::Uuid(3))
        .expect("it is listed");
    sink.kick(soulshale_protocol::text::Component::text("again"));
    steps(&mut server, 1);
    assert_eq!(server.global.roster.players.taken(), 0);
    let second = joins_busy(&mut server, 3);
    BUSY.store(false, Ordering::Relaxed);
    steps(&mut server, 3);
    assert_eq!(events(), ["join"]);
    drop((first, second));
    steps(&mut server, 3);
    assert_eq!(events(), ["leave"]);

    // A plugin that stays busy keeps nobody out.
    let inbound = joins_busy(&mut server, 4);
    server.run_in_world(WorldId(0), Box::new(ServerWorld::end_join_waits));
    steps(&mut server, 2);
    assert_eq!(events(), ["join"]);
    drop(inbound);
    steps(&mut server, 3);
    assert_eq!(events(), ["leave"]);

    // The server stops meanwhile: no events, and no file of a player that was in no world.
    let _inbound = joins_busy(&mut server, 5);
    server.shutdown();
    assert_eq!(events(), [""; 0]);
    let saved = |player: u128| {
        let name = format!(
            "world/players/data/{}.dat",
            soulshale_storage::player_data::uuid_string(player)
        );
        dir.join(name).exists()
    };
    assert!(saved(4) && !saved(5));
    let _ = fs::remove_dir_all(&dir);
}

/// Many players come at once to a plugin with a slow join handler: one after the other, in the order
/// they came, and one who leaves before its turn was never there.
#[test]
fn slow_joins_share_the_ticks_in_their_order() {
    if !own_process::is_own(module_path!(), "slow_joins_share_the_ticks_in_their_order") {
        return;
    }
    let (dir, mut server) = start_layer("slow-joins");
    let joined = || JOINED.lock().unwrap().clone();
    let mut all: Vec<_> = (1..=5)
        .map(|player| joins_with(&mut server, player))
        .collect();
    let deadline = Instant::now() + WAIT;
    while ASKED.load(Ordering::Relaxed) == 0 && Instant::now() < deadline {
        server.step_once();
    }
    steps(&mut server, 2);
    assert_eq!(joined(), [0; 0]);
    SLOW.store(true, Ordering::Relaxed);
    BUSY.store(false, Ordering::Relaxed);
    steps(&mut server, 1);
    assert_eq!(joined(), [1]);
    steps(&mut server, 1);
    assert_eq!(joined(), [1, 2]);
    drop(all.remove(2));
    steps(&mut server, 1);
    assert_eq!(joined(), [1, 2, 4]);
    // Fast ones share a tick.
    SLOW.store(false, Ordering::Relaxed);
    all.push(joins_with(&mut server, 6));
    BUSY.store(false, Ordering::Relaxed);
    steps(&mut server, 4);
    assert_eq!(joined(), [1, 2, 4, 5, 6]);
    assert_eq!(events(), ["join"; 5]);
    assert_eq!(server.global.roster.players.taken(), 5);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// The player's stacks of the main inventory and its level.
fn holds(server: &Server, player: u128) -> (Vec<(u16, i32)>, i32) {
    let Worlds::Sequential(worlds) = &server.worlds else {
        unreachable!("sequential test server")
    };
    let entities = worlds[0].as_ref().unwrap().entities();
    let id = entities.player_by_uuid(player).expect("it is in the world");
    let player = entities.player(id).unwrap();
    let stacks = player.inventory.items.iter().filter(|s| !s.is_empty());
    (
        stacks.map(|s| (s.item, s.count)).collect(),
        player.survival.xp.level,
    )
}

/// What a command gives to or takes from a player whose join waits would be lost, or undone by the
/// loaded data (a second copy of what it took): it does not find the player before it is in its
/// world, as in Vanilla, and says so.
#[test]
fn commands_do_not_find_a_player_before_its_world_has_it() {
    use soulshale_data::item::ids as items;

    if !own_process::is_own(
        module_path!(),
        "commands_do_not_find_a_player_before_its_world_has_it",
    ) {
        return;
    }
    let (dir, mut server) = start_layer("commands-while-joining");
    let player = 7;
    let changes = [
        "give Waiter stone 5",
        "give @a stone 5",
        "item replace entity Waiter hotbar.4 with iron_helmet",
        "item replace entity Waiter hotbar.0 with air",
        "clear Waiter",
        "clear @a",
        "xp add Waiter 3 levels",
    ];
    // A new player, then the same one with saved items.
    for has in [vec![], vec![(items::STONE.0, 5)]] {
        let inbound = joins_busy(&mut server, player);
        for line in changes {
            let feedback = Arc::new(Mutex::new(Vec::new()));
            {
                let global = Arc::clone(&server.global);
                let mut worlds = lent::LentWorlds::new(&mut server);
                worlds.lend();
                crate::commands::run_console_command_at(
                    worlds.world(0).unwrap(),
                    &NoOtherLevels,
                    &global.parts(),
                    line,
                    soulshale_base::Vec3::new(0.0, 101.0, 0.0),
                    Arc::clone(&feedback),
                );
            }
            let said = feedback.lock().unwrap().join(" ");
            assert!(said.contains("argument.entity.notfound."), "{line}: {said}");
        }
        let id = Uuid::from_u128(player);
        let services = server.services();
        let mut online = 0;
        PlayersGlobal::online(&services, &Caller::server(), &mut |_| online += 1).unwrap();
        assert_eq!(online, 0, "plugins do not find it either");
        assert!(PlayersGlobal::name(&services, &Caller::server(), id).is_err());
        BUSY.store(false, Ordering::Relaxed);
        steps(&mut server, 2);
        assert_eq!(holds(&server, player), (has.clone(), 0));
        if has.is_empty() {
            server.run_console_command("give Waiter stone 5");
            steps(&mut server, 1);
        }
        assert_eq!(holds(&server, player), (vec![(items::STONE.0, 5)], 0));
        drop(inbound);
        steps(&mut server, 3);
        assert_eq!(events(), ["join", "leave"]);
    }

    // A ban reaches it all the same: it passed the login check before.
    let _inbound = joins_busy(&mut server, player);
    server.run_console_command("ban Waiter");
    steps(&mut server, 2);
    assert_eq!(server.global.roster.players.taken(), 0);
    BUSY.store(false, Ordering::Relaxed);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// A plugin moves a player that quits before its world's turn: it is saved where it was moved to.
#[test]
fn a_moved_player_that_leaves_is_saved_where_it_went() {
    const PLAYER: u128 = 0x2916;
    let (dir, mut server) = start("moved-and-left", "");
    let inbound = server.join_unread("Mover", PLAYER, None, 2);
    server.step_until_held(WorldId(0), PLAYER);
    let services = server.services();
    let mut there = to(&services, WorldId(0));
    (there.pos.x, there.pos.y) = (7.5, 120.0);
    (services.move_to(&Caller::server(), Uuid::from_u128(PLAYER), &there)).unwrap();
    assert!(server.global.held_commands.waiting());
    {
        let mut worlds = lent::LentWorlds::new(&mut server);
        soulshale_plugin_host::GlobalWorlds::lend(&mut worlds);
        drop(inbound);
        worlds.input_part(0, &mut Vec::new(), ServerWorld::input_ahead);
    }
    steps(&mut server, 3);
    assert_eq!(server.global.roster.players.taken(), 0);
    server.global.world.level.writer().flush();
    let saved = server.player_store.load(PLAYER).unwrap().unwrap();
    assert!((saved.pos[0] - 7.5).abs() < 0.01, "{:?}", saved.pos);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// Records a plugin writes for a player whose join waits would come on top of the state the server
/// has loaded and saves again: items twice, or gone. They are refused, as for an online player.
#[test]
fn records_of_a_player_are_not_replaced_before_its_world_has_it() {
    use soulshale_abi::slots::player_record;
    use soulshale_data::item::ids as items;
    use soulshale_nbt::{Compound, List, Tag};

    const PLAYER: u128 = 0x2903;
    if !own_process::is_own(
        module_path!(),
        "records_of_a_player_are_not_replaced_before_its_world_has_it",
    ) {
        return;
    }
    let (dir, mut server) = start_layer("records-while-joining");
    let comes = |server: &mut Server| {
        let saved = server.player_store.load(PLAYER).unwrap();
        let inbound = server.join_saved("Waiter", PLAYER, None, 2, saved, None);
        server.step_until_held(WorldId(0), PLAYER);
        inbound
    };
    // What it owns, from an earlier visit.
    let inbound = comes(&mut server);
    server.run_console_command("give Waiter stone 5");
    steps(&mut server, 1);
    let own = (vec![(items::STONE.0, 5)], 0);
    assert_eq!(holds(&server, PLAYER), own);
    drop(inbound);
    steps(&mut server, 3);
    assert_eq!(events(), ["join", "leave"]);

    let diamonds = Compound::new()
        .with("Slot", 1i8)
        .with("id", "minecraft:diamond")
        .with("count", 64);
    let root = Compound::new()
        .with("DataVersion", soulshale_data::version::DATA_VERSION)
        .with("Pos", List([1.0, 70.0, 2.0].map(Tag::Double).to_vec()))
        .with("Inventory", List(vec![Tag::Compound(diamonds)]))
        .with("XpLevel", 9);
    let mut other = Vec::new();
    soulshale_nbt::write::write_named("", &root, &mut other).unwrap();
    let stats = "{\"stats\":{},\"DataVersion\":4000}";

    let inbound = joins_busy(&mut server, PLAYER);
    let services = server.services();
    let (caller, id) = (Caller::server(), Uuid::from_u128(PLAYER));
    let before = services.saved_data(&caller, id).unwrap();
    let refused = [
        services.save_data(&caller, id, &other),
        services.replace_record(&caller, id, player_record::DATA, &other),
        services.replace_record(&caller, id, player_record::STATS, stats.as_bytes()),
        services.replace_record(
            &caller,
            id,
            player_record::ADVANCEMENTS,
            b"{\"DataVersion\":4000}",
        ),
    ];
    assert_eq!(
        refused.map(|r| r.err().map(|e| e.code)),
        [Some(status::WRONG_PHASE); 4]
    );
    assert_eq!(services.saved_data(&caller, id).unwrap(), before);

    // Neither its live state nor what is saved of it has any of that.
    BUSY.store(false, Ordering::Relaxed);
    steps(&mut server, 2);
    assert_eq!(holds(&server, PLAYER), own);
    drop(inbound);
    steps(&mut server, 3);
    let inbound = comes(&mut server);
    assert_eq!(holds(&server, PLAYER), own);
    drop(inbound);
    steps(&mut server, 3);

    // Once it is gone, the same record is taken.
    (services.replace_record(&caller, id, player_record::DATA, &other)).unwrap();
    let _inbound = comes(&mut server);
    let theirs = (vec![(items::DIAMOND.0, 64)], 9);
    assert_eq!(holds(&server, PLAYER), theirs);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// A change a command sends to the world a player was in reaches it in the world it went to.
#[test]
fn a_change_follows_a_player_to_its_next_world() {
    const PLAYER: u128 = 0x2879;
    let (dir, mut server) = start("change-follows", "");
    let _inbound = server.join_unread("Mover", PLAYER, None, 2);
    server.step_until_held(WorldId(0), PLAYER);
    let services = server.services();
    let there = to(&services, WorldId(1));
    (services.move_to(&Caller::server(), Uuid::from_u128(PLAYER), &there)).unwrap();
    server.step_until_held(WorldId(1), PLAYER);
    let ran_in = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&ran_in);
    let commands: &dyn soulshale_command_exec::CommandFrame = &*server.frame;
    assert!(commands.change_in_world(WorldId(0), PLAYER, move |w| {
        let world = w.id();
        let (level, _) = w.level_and_frame();
        let here = level.entities.player_by_uuid(PLAYER).is_some();
        seen.lock().unwrap().push((world, here));
    }));
    steps(&mut server, 3);
    assert_eq!(*ran_in.lock().unwrap(), [(WorldId(1), true)]);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
