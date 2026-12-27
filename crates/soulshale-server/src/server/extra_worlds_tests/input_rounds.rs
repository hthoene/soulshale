//! Chat and commands between the ticks (`server/input_rounds.rs`): each runs exactly once, where
//! its player is then, and the other packets wait for the tick.

use std::sync::atomic::{AtomicU32, Ordering};

use soulshale_data::item::ids::DIAMOND;
use soulshale_plugin::{Load, Plugin, event};
use soulshale_plugin_host::GlobalWorlds as _;
use soulshale_protocol::chat::LastSeenUpdate;
use soulshale_protocol::packets::play::serverbound::{Chat, ChatCommand, SetCarriedItem};
use soulshale_protocol::sets::ServerboundPlay;
use soulshale_protocol::{Inbound, InboundSender};

use super::travel::on;
use super::*;

const PLAYER: u128 = 0x2736;
/// How long a wait for the next tick lasts in these tests, in nanoseconds.
const FREE: u64 = 200_000_000;

/// The commands and messages a plugin heard, and in how many its handler read another world.
static HEARD: AtomicU32 = AtomicU32::new(0);
static READ: AtomicU32 = AtomicU32::new(0);

struct Listener;

impl Plugin for Listener {
    fn load(load: &mut Load<Self>) -> soulshale_plugin::Result<Self> {
        load.on::<event::PlayerCommand>().handle(|_, ctx, _| {
            HEARD.fetch_add(1, Ordering::Relaxed);
            let nether = soulshale_plugin::World::find("minecraft:the_nether")?;
            let at = soulshale_abi::Vec3 {
                x: 0.0,
                y: 64.0,
                z: 0.0,
            };
            let any = soulshale_plugin::Key::NONE;
            if ctx.world(nether.0).entities_near(at, 4.0, any).is_ok() {
                READ.fetch_add(1, Ordering::Relaxed);
            }
            Ok(())
        })?;
        load.on::<event::PlayerChat>().handle(|_, _, _| {
            HEARD.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Listener>>()
}

fn send(inbound: &InboundSender, packet: ServerboundPlay) {
    assert!(inbound.try_send(Inbound { seq: 0, packet }));
}

fn command(inbound: &InboundSender, line: &str) {
    let command = line.to_owned();
    send(
        inbound,
        ServerboundPlay::ChatCommand(ChatCommand { command }),
    );
}

fn slot(inbound: &InboundSender, slot: i16) {
    send(
        inbound,
        ServerboundPlay::SetCarriedItem(SetCarriedItem { slot }),
    );
}

/// A tick without the wait after it. Its worlds take the next one for far away, however slow this
/// machine is.
fn tick(server: &mut Server) {
    server.next_tick = server.global.ticking.clock.now() + 60_000_000_000;
    server.tick_server();
}

/// The wait for the next tick.
fn wait(server: &mut Server) {
    wait_for(server, FREE);
}

fn wait_for(server: &mut Server, nanos: u64) {
    server.next_tick = server.global.ticking.clock.now() + nanos;
    server.wait_until_next_tick(FREE, false);
}

/// The world the player is in, its diamonds and its selected slot; `None` between two worlds.
fn state(server: &mut Server) -> Option<(usize, i32, usize)> {
    (0..3).find_map(|index| {
        on(server, WorldId(index), |w| {
            let id = w.entities().player_by_uuid(PLAYER)?;
            let inventory = &w.entities().player(id)?.inventory;
            let stacks = inventory.items.iter().filter(|s| s.item == DIAMOND.0);
            let diamonds = stacks.map(|s| s.count).sum();
            Some((usize::from(index), diamonds, inventory.selected))
        })
    })
}

fn toml(parallel: bool) -> String {
    format!(
        "[performance.tick]\nparallel-dimensions = {parallel}\n\n\
         [extra-worlds.gone]\ngenerator = \"void\"\n"
    )
}

/// A server with an operator in the overworld, and a plugin that listens if `heard`.
fn ready(parallel: bool, heard: bool) -> (PathBuf, Server, InboundSender) {
    let toml = toml(parallel);
    let (dir, mut server) = start(&format!("rounds-{heard}"), &toml);
    if heard {
        let host = server.global.plugin.plugins.clone();
        let manifest = "id = \"listener\"\nname = \"listener\"\nversion = \"1.0.0\"\n\
                        api = \"1.0\"\nlibrary = \"l\"\n";
        host.load_linked(manifest, entry).expect("the plugin loads");
        host.enable_linked("listener", &mut lent::LentWorlds::new(&mut server));
        drop(std::panic::take_hook());
    }
    let inbound = server.join_unread("Typist", PLAYER, None, 2);
    let deadline = Instant::now() + WAIT;
    while state(&mut server).is_none() {
        assert!(Instant::now() < deadline, "the player joins");
        server.step_once();
    }
    server.global.roster.access.op(PLAYER, "Typist");
    tick(&mut server);
    (dir, server, inbound)
}

/// Runs `case` without and with a listener. A process links one plugin, so the worlds side by
/// side are a test of their own.
fn each(name: &str, parallel: bool, case: impl Fn(&mut Server, &InboundSender, bool)) {
    if !own_process::is_own(module_path!(), name) {
        return;
    }
    for heard in [false, true] {
        HEARD.store(0, Ordering::Relaxed);
        READ.store(0, Ordering::Relaxed);
        let (dir, mut server, inbound) = ready(parallel, heard);
        case(&mut server, &inbound, heard);
        server.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_command_runs_once_before_the_tick_and_the_clicks_around_it_wait() {
    each(
        "a_command_runs_once_before_the_tick_and_the_clicks_around_it_wait",
        false,
        clicks_around,
    );
}

#[test]
fn a_command_runs_once_before_the_tick_and_the_clicks_around_it_wait_with_world_threads() {
    each(
        "a_command_runs_once_before_the_tick_and_the_clicks_around_it_wait_with_world_threads",
        true,
        clicks_around,
    );
}

fn clicks_around(server: &mut Server, inbound: &InboundSender, heard: bool) {
    slot(inbound, 3);
    command(inbound, "give @s diamond 5");
    command(inbound, "clear @s diamond 2");
    slot(inbound, 4);
    wait(server);
    assert_eq!(state(server), Some((0, 3, 0)), "heard: {heard}");
    tick(server);
    assert_eq!(state(server), Some((0, 3, 4)), "heard: {heard}");
    let calls = if heard { 2 } else { 0 };
    assert_eq!(HEARD.load(Ordering::Relaxed), calls);
    assert_eq!(READ.load(Ordering::Relaxed), calls, "it reads other worlds");

    // It came during the tick: the wait after it takes it.
    command(inbound, "give @s diamond 1");
    wait(server);
    assert_eq!(state(server), Some((0, 4, 4)));
    tick(server);
    assert_eq!(state(server), Some((0, 4, 4)));

    // Neither while the server is paused or stops nor right before a tick.
    command(inbound, "give @s diamond 1");
    let paused = Arc::clone(&server.global);
    paused.plugin.paused.store(true, Ordering::Relaxed);
    wait(server);
    paused.plugin.paused.store(false, Ordering::Relaxed);
    assert_eq!(state(server), Some((0, 4, 4)));
    tick(server);
    assert_eq!(state(server), Some((0, 5, 4)));
    command(inbound, "give @s diamond 1");
    wait_for(server, 1_500_000);
    assert_eq!(state(server), Some((0, 5, 4)));
    server.running = false;
    wait(server);
    assert_eq!(state(server), Some((0, 5, 4)));
    server.running = true;
    tick(server);
    assert_eq!(state(server), Some((0, 6, 4)));
}

/// A command that waits while its player changes worlds runs once, in one of them, and nothing
/// of the player is lost or there twice.
#[test]
fn a_command_waiting_while_its_player_changes_worlds_runs_once() {
    each(
        "a_command_waiting_while_its_player_changes_worlds_runs_once",
        false,
        changes_worlds,
    );
}

#[test]
fn a_command_waiting_while_its_player_changes_worlds_runs_once_with_world_threads() {
    each(
        "a_command_waiting_while_its_player_changes_worlds_runs_once_with_world_threads",
        true,
        changes_worlds,
    );
}

fn changes_worlds(server: &mut Server, inbound: &InboundSender, _: bool) {
    // The network told of the command, then a plugin moved the player.
    command(inbound, "give @s diamond 3");
    let mut nether = to(&server.services(), WorldId(1));
    nether.pos.y = 90.0;
    let mut worlds = lent::LentWorlds::new(server);
    worlds.lend();
    worlds.move_player_now(PLAYER, &nether).unwrap();
    drop(worlds);
    // A world at rest has not told how long it may take: then the tick runs the command.
    wait(server);
    for _ in 0..2 {
        tick(server);
        assert_eq!(state(server), Some((1, 3, 0)));
    }

    // A command starts the change, the next one waits in the queue.
    command(
        inbound,
        "execute in minecraft:the_end run tp @s 100.5 60 0.5",
    );
    wait(server);
    command(inbound, "give @s diamond 4");
    let deadline = Instant::now() + WAIT;
    loop {
        tick(server);
        wait_for(server, 20_000_000);
        if let Some((2, diamonds, _)) = state(server)
            && diamonds == 7
        {
            break;
        }
        assert!(Instant::now() < deadline, "{:?}", state(server));
    }
    for _ in 0..3 {
        tick(server);
    }
    assert_eq!(state(server), Some((2, 7, 0)));
}

/// The spam limit counts over the rounds, and the player leaves once.
#[test]
fn chat_spam_between_the_ticks_kicks() {
    each("chat_spam_between_the_ticks_kicks", false, spams);
}

#[test]
fn chat_spam_between_the_ticks_kicks_with_world_threads() {
    each(
        "chat_spam_between_the_ticks_kicks_with_world_threads",
        true,
        spams,
    );
}

fn spams(server: &mut Server, inbound: &InboundSender, heard: bool) {
    server.global.roster.access.deop(PLAYER);
    for _ in 0..4 {
        for _ in 0..3 {
            send(
                inbound,
                ServerboundPlay::Chat(Box::new(Chat {
                    message: "hello".to_owned(),
                    timestamp: 0,
                    salt: 0,
                    signature: None,
                    last_seen: LastSeenUpdate::default(),
                })),
            );
        }
        wait_for(server, 50_000_000);
    }
    tick(server);
    assert_eq!(state(server), None, "heard: {heard}");
    assert_eq!(server.world_of(PLAYER), None);
    let messages = HEARD.load(Ordering::Relaxed);
    assert!(!heard || messages == 10, "{messages}");
}

/// A plugin's command between the ticks opens a menu again while an item is on the cursor: the
/// item goes back to the player, once, and the click behind the command hits the new menu.
#[test]
fn a_menu_opened_between_the_ticks_gives_the_cursor_back_once() {
    use super::player_commands::{at_player, shop_menu, window, with_plugin};
    let name = "a_menu_opened_between_the_ticks_gives_the_cursor_back_once";
    if !own_process::is_own(module_path!(), name) {
        return;
    }
    let entry = shop_menu::soulshale_plugin_abi;
    let (dir, mut server, inbound) = with_plugin("rounds-menu", "shop-menu", entry);
    tick(&mut server);
    command(&inbound, "shop");
    wait(&mut server);
    let first = window(&mut server).expect("the command opened the menu");
    let logs = soulshale_game::item::ItemStack::new(soulshale_data::item::ids::OAK_LOG.0, 7);
    at_player(&mut server, |level, id| {
        soulshale_game::menu::set_cursor(level, id, logs.clone()).unwrap();
    });
    tick(&mut server);
    command(&inbound, "shop");
    slot(&inbound, 2);
    for ticks in 0..3 {
        if ticks == 0 {
            wait(&mut server);
        } else {
            tick(&mut server);
        }
        assert!(window(&mut server).is_some_and(|second| second != first));
        at_player(&mut server, |level, id| {
            let player = level.entities.player(id).unwrap();
            let items = player.inventory.items.iter().filter(|s| !s.is_empty());
            assert_eq!(
                items.cloned().collect::<Vec<_>>(),
                std::slice::from_ref(&logs)
            );
            assert!(
                soulshale_game::menu::cursor(&level.entities, id)
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(level.entities.all_items().count(), 0);
        });
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// Commands that come around the unload of a world, a save and the stop: each runs at most
/// once, and the saved player has what the player had.
#[test]
fn commands_around_an_unload_a_save_and_the_stop_run_once() {
    let name = "commands_around_an_unload_a_save_and_the_stop_run_once";
    if !own_process::is_own(module_path!(), name) {
        return;
    }
    for parallel in [false, true] {
        let (dir, mut server, inbound) = ready(parallel, false);
        let dimensions = server.global.world.dimensions.clone();
        let gone = dimensions.world("minecraft:gone").unwrap();
        tick(&mut server);
        let mut there = to(&server.services(), gone);
        there.pos.y = 90.0;
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        worlds.move_player_now(PLAYER, &there).unwrap();
        drop(worlds);
        tick(&mut server);
        command(&inbound, "give @s diamond 1");
        // The way out and the unload come before the server looks at the command.
        let mut nether = to(&server.services(), WorldId(1));
        nether.pos.y = 90.0;
        let mut worlds = lent::LentWorlds::new(&mut server);
        worlds.lend();
        worlds.move_player_now(PLAYER, &nether).unwrap();
        drop(worlds);
        server.unload_world(gone, true).unwrap();
        wait(&mut server);
        tick(&mut server);
        assert_eq!(state(&mut server), Some((1, 1, 0)));

        let (done, saved) = std::sync::mpsc::channel();
        let then = Box::new(move |ok: std::result::Result<_, _>| done.send(ok.is_ok()).unwrap());
        server.save_everything(true, true, Some(then));
        let deadline = Instant::now() + WAIT;
        let mut given = 1;
        loop {
            command(&inbound, "give @s diamond 1");
            given += 1;
            wait_for(&mut server, 20_000_000);
            if let Ok(ok) = saved.try_recv() {
                assert!(ok, "the save works");
                break;
            }
            assert!(Instant::now() < deadline, "the save goes on");
            tick(&mut server);
        }
        tick(&mut server);
        assert_eq!(state(&mut server), Some((1, given, 0)));

        command(&inbound, "give @s diamond 1");
        wait(&mut server);
        command(&inbound, "give @s diamond 1");
        server.shutdown();
        let mut server = start_in(&dir, &toml(parallel));
        let saved = server.player_store.load(PLAYER).unwrap();
        assert!(saved.is_some(), "the player is saved");
        let _inbound = server.join_saved("Typist", PLAYER, None, 2, saved, None);
        let deadline = Instant::now() + WAIT;
        let found = loop {
            server.step_once();
            if let Some((_, diamonds, _)) = state(&mut server) {
                break diamonds;
            }
            assert!(Instant::now() < deadline, "the player joins again");
        };
        assert_eq!(found, given + 1, "the last command came after the stop");
        server.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}
