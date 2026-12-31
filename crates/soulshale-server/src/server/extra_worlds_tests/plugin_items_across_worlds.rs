//! Lines and direct writes of a plugin on a player in another world: they work in the order the
//! plugin makes them, so `/clear` leaves what the plugin gives after it.

use soulshale_data::names::dimension::OVERWORLD;
use soulshale_data::registry::qualify;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, ConcurrentPlugin, ItemStack as Stack, Sender, event};
use soulshale_plugin_host::Switched;
use soulshale_protocol::Inbound;
use soulshale_protocol::packets::play::serverbound::{
    AcceptTeleportation, ClientTickEnd, MoveFlags, MovePlayerPos,
};
use soulshale_protocol::sets::ServerboundPlay;

use super::super::super::own_process;
use super::*;

const ALICE: u128 = 1;

#[derive(Clone, Copy, Debug)]
enum Step {
    /// A line of the console.
    Line(&'static str),
    /// `give` of the item.
    Give(&'static str, u32),
    /// As Bukkit's `addItem`: reads the slots, then writes the first one with room.
    Add(&'static str, u32),
}
use Step::{Add, Give, Line};

/// What the plugin does to the player in the Nether, who has 1 diamond, 5 oak logs and 7 dirt, from
/// an event of the overworld, and what the player has then.
const CASES: [(&str, &[Step], &[&str]); 10] = [
    (
        "clear, give",
        &[Line("clear Visitor"), Give("apple", 4)],
        &["4 apple"],
    ),
    (
        "clear, add",
        &[Line("clear Visitor"), Add("diamond", 4)],
        &["4 diamond"],
    ),
    (
        "give, clear",
        &[Give("apple", 4), Line("clear Visitor")],
        &[],
    ),
    (
        "add, clear",
        &[Add("diamond", 4), Line("clear Visitor")],
        &[],
    ),
    (
        "clear @a, add",
        &[Line("clear @a"), Add("diamond", 4)],
        &["4 diamond"],
    ),
    (
        "mixed",
        &[
            Line("give Visitor apple 2"),
            Add("apple", 3),
            Line("clear Visitor dirt"),
            Line("item replace entity Visitor hotbar.0 with emerald 2"),
            Add("emerald", 1),
            Line("clear Visitor apple 1"),
        ],
        &["3 emerald", "4 apple", "5 oak_log"],
    ),
    (
        "say, clear, add",
        &[Line("say hi"), Line("clear Visitor"), Add("diamond", 4)],
        &["4 diamond"],
    ),
    (
        "say, execute clear, add",
        &[
            Line("say hi"),
            Line("execute as Visitor at @s run clear @s"),
            Add("diamond", 4),
        ],
        &["4 diamond"],
    ),
    (
        "copy, clear, add",
        &[
            Line("item replace block 0 101 0 container.0 from entity Visitor hotbar.0"),
            Line("clear Visitor"),
            Add("dirt", 4),
        ],
        &["4 dirt", "chest: 1 diamond"],
    ),
    (
        "give, clear, add in a row",
        &[
            Line("give Visitor diamond 2"),
            Line("clear Visitor"),
            Add("diamond", 4),
            Line("give Visitor diamond 1"),
        ],
        &["5 diamond"],
    ),
];
/// Cases for an event whose view runs the lines at once: in the spawn of a mob they wait in the
/// overworld for the end of its step, and so does what they do in the Nether.
const AT_ONCE: [&str; 2] = ["clear @a, add", "copy, clear, add"];
/// The case the next event of the kind runs.
static NEXT: Mutex<Option<(&str, &[Step])>> = Mutex::new(None);

struct Kits;

fn run(ctx: &Ctx<'_>, event: &str) -> Result<()> {
    let mut next = NEXT.lock().unwrap();
    let Some((_, steps)) = next.take_if(|(on, _)| *on == event) else {
        return Ok(());
    };
    drop(next);
    let home = WorldHandle {
        index: 0,
        generation: 0,
    };
    let player = ctx.player(Uuid::from_u128(VISITOR));
    for &step in steps {
        match step {
            Line(line) => {
                let ran = ctx.world(home).run_command(Sender::Console, line)?;
                assert!(ran.known != 0 && ran.parsed != 0, "{line}");
            }
            Give(item, count) => player.give(&Stack::of(&qualify(item), count)?)?,
            Add(item, count) => {
                let item = qualify(item);
                for slot in 0..9 {
                    let slot = format!("hotbar.{slot}");
                    let there = player.slot(&slot)?;
                    let has = there.count()?;
                    if has == 0 || there.kind()?.name()? == item {
                        player.set_slot(&slot, &Stack::of(&item, has + count)?)?;
                        break;
                    }
                }
            }
        }
    }
    Ok(())
}

impl ConcurrentPlugin for Kits {
    fn load(load: &mut Load<Self, Concurrent>) -> Result<Self> {
        load.on::<event::EntitySpawn>()
            .nested()
            .handle(|_, ctx, _| run(ctx, "spawn"))?;
        load.on::<event::PlayerMove>()
            .handle(|_, ctx, _| run(ctx, "move"))?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Kits>>()
}

/// What the player in the Nether has, and the chest of the overworld beside its emeralds.
fn held(server: &mut Server) -> Vec<String> {
    let all = state(server);
    let mut held: Vec<String> = (all.iter())
        .filter_map(|s| match s.strip_prefix("far player: ") {
            Some(s) => Some(s.to_owned()),
            None => (s == "home chest: 1 diamond").then(|| "chest: 1 diamond".to_owned()),
        })
        .collect();
    held.sort();
    held
}

fn items_stay(name: &str, parallel: bool) {
    let (dir, mut started, _visitor) = start_across(name, parallel, &[]);
    let server = &mut started;
    let alice = server.join_new_at(
        "Alice",
        ALICE,
        None,
        2,
        (OVERWORLD, [12.5, 120.0, 12.5], [0.0, 0.0]),
    );
    let deadline = Instant::now() + WAIT;
    while on(server, HOME, |w| {
        w.entities().player_by_uuid(ALICE).is_none()
    }) {
        assert!(Instant::now() < deadline, "Alice joins");
        server.step_once();
    }
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"kits\"\nname = \"kits\"\nversion = \"1.0.0\"\napi = \"1.0\"\n\
                    library = \"kits\"\nthreading = \"concurrent\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    let enabled = host.enable_linked("kits", &mut lent::LentWorlds::new(server));
    assert_eq!(enabled, Switched::On { pack: false });
    drop(std::panic::take_hook());
    console(server, "gamemode creative @a");
    // Alice stands on it: a hovering player is kicked.
    console(server, "setblock 12 119 12 minecraft:stone");
    let pending = on(server, HOME, |w| {
        let entities = w.entities_mut();
        let id = entities.player_by_uuid(ALICE).unwrap();
        let movement = &mut entities.player_mut(id).unwrap().connection.movement;
        movement.mark_client_loaded();
        movement.pending_teleport()
    });
    let mut arrived = pending.map(|(id, to)| {
        ServerboundPlay::AcceptTeleportation(AcceptTeleportation {
            id,
            x: to.x,
            y: to.y,
            z: to.z,
            y_rot: 0.0,
            x_rot: 0.0,
        })
    });
    console(
        server,
        "execute in minecraft:the_nether run tp Visitor 0 110 0",
    );
    step_until_there(server, FAR);
    let mut wrong = Vec::new();
    let mut x = 12.5;
    for (case, steps, right) in CASES {
        for event in ["spawn", "move"] {
            if event == "spawn" && AT_ONCE.contains(&case) {
                continue;
            }
            reset(server);
            *NEXT.lock().unwrap() = Some((event, steps));
            if event == "spawn" {
                let pig = "summon minecraft:pig 9 110 9 {NoAI:1b,NoGravity:1b}";
                server.run_console_command(&format!(
                    r#"setblock 9 101 9 minecraft:command_block{{auto:1b,Command:"{pig}"}}"#
                ));
            }
            let deadline = Instant::now() + WAIT;
            while NEXT.lock().unwrap().is_some() {
                assert!(
                    Instant::now() < deadline,
                    "{name}: {case}, {event}: it runs"
                );
                if event == "move" {
                    x = if x > 12.6 { 12.5 } else { 12.7 };
                    let packet = ServerboundPlay::MovePlayerPos(MovePlayerPos {
                        x,
                        y: 120.0,
                        z: 12.5,
                        flags: MoveFlags {
                            on_ground: true,
                            horizontal_collision: false,
                        },
                    });
                    let end = ServerboundPlay::ClientTickEnd(ClientTickEnd {});
                    for packet in arrived.take().into_iter().chain([packet, end]) {
                        assert!(alice.try_send(Inbound { seq: 0, packet }));
                    }
                }
                server.step_once();
            }
            settle(server);
            let now = held(server);
            if now != right {
                wrong.push(format!("{case}, {event}: {now:?}, not {right:?}"));
            }
            console(server, "kill @e[type=minecraft:pig]");
            console(server, "setblock 9 101 9 minecraft:air");
        }
    }
    assert!(wrong.is_empty(), "{name}:\n{}", wrong.join("\n"));
    started.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn items_after_a_plugins_clear_stay_with_worlds_in_turn() {
    let name = "items_after_a_plugins_clear_stay_with_worlds_in_turn";
    if own_process::is_own(module_path!(), name) {
        items_stay("plugin-items-sequential", false);
    }
}

#[test]
fn items_after_a_plugins_clear_stay_with_worlds_side_by_side() {
    let name = "items_after_a_plugins_clear_stay_with_worlds_side_by_side";
    if own_process::is_own(module_path!(), name) {
        items_stay("plugin-items-parallel", true);
    }
}
