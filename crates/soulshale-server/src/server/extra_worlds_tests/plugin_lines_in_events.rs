//! Lines and direct writes of a plugin on a player of the world its event is of, where the event's
//! place does not let go of the whole level: they work in the order the plugin makes them.

use soulshale_data::registry::qualify;
use soulshale_game::item::ItemStack;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Concurrent, ConcurrentPlugin, ItemStack as Stack, Sender, event};
use soulshale_plugin_host::Switched;

use super::super::super::own_process;
use super::*;

#[derive(Clone, Copy, Debug)]
enum Step {
    /// A line of the console.
    Line(&'static str),
    /// `give` of the item.
    Give(&'static str, u32),
    /// As Bukkit's `addItem`: reads the slots, then writes the first one with room.
    Add(&'static str, u32),
    Effect(&'static str),
}
use Step::{Add, Effect, Give, Line};

/// What the plugin does to the player, who has 1 diamond, 5 oak logs and 7 dirt, and what there is
/// of it then: what the player has, its effects, what lies around and the chest.
const CASES: [(&str, &[Step], &[&str]); 11] = [
    (
        "clear, add",
        &[Line("clear Visitor"), Add("diamond", 4)],
        &["4 diamond"],
    ),
    (
        "clear, give",
        &[Line("clear Visitor"), Give("apple", 4)],
        &["4 apple"],
    ),
    (
        "add, clear",
        &[Add("diamond", 4), Line("clear Visitor")],
        &[],
    ),
    (
        "give, clear",
        &[Give("apple", 4), Line("clear Visitor")],
        &[],
    ),
    (
        "lines and writes",
        &[
            Line("give Visitor apple 2"),
            Add("apple", 3),
            Line("clear Visitor dirt"),
            Line("say hi"),
            Line("clear Visitor apple 1"),
            Add("apple", 1),
        ],
        &["1 diamond", "5 apple", "5 oak_log"],
    ),
    (
        "clear, give more than fits",
        &[Line("clear Visitor"), Line("give Visitor cobblestone 2368")],
        &["2304 cobblestone", "lies: 64 cobblestone"],
    ),
    (
        "replace, clear",
        &[
            Line("item replace entity Visitor hotbar.1 with emerald 2"),
            Line("clear Visitor"),
        ],
        &[],
    ),
    (
        "copy, clear",
        &[
            Line("item replace block 0 101 0 container.0 from entity Visitor hotbar.0"),
            Line("clear Visitor"),
        ],
        &["chest: 1 diamond"],
    ),
    (
        "game mode, clear, add",
        &[
            Line("gamemode survival Visitor"),
            Line("clear Visitor"),
            Add("dirt", 4),
        ],
        &["4 dirt"],
    ),
    (
        "effect clear, effect",
        &[
            Line("effect give Visitor speed 100"),
            Line("effect clear Visitor"),
            Effect("haste"),
            Line("clear Visitor"),
        ],
        &["haste"],
    ),
    (
        "effect, effect clear",
        &[
            Effect("haste"),
            Line("effect clear Visitor"),
            Line("clear Visitor"),
        ],
        &[],
    ),
];
/// Cases whose first step waits for the end of the event, so the `/clear` behind it does too.
const AT_THE_END: [&str; 3] = ["give, clear", "replace, clear", "copy, clear"];
/// The events, and what makes each happen: in the tick of a mob, of the player, of a block.
const EVENTS: [(&str, &[&str]); 5] = [
    (
        "spawn",
        &[
            r#"setblock 9 101 9 command_block{auto:1b,Command:"summon pig 9 110 9 {NoAI:1b,NoGravity:1b}"}"#,
        ],
    ),
    ("damage", &["summon pig 9 110 9 {NoAI:1b,Fire:200s}"]),
    (
        "pickup",
        &[
            r#"execute at Visitor run summon item ~ ~ ~ {Item:{id:"stick",count:1},NoGravity:1b,PickupDelay:0s}"#,
        ],
    ),
    (
        "redstone by the plugin",
        &["setblock 9 100 9 stone", "setblock 9 101 9 redstone_wire"],
    ),
    (
        "redstone",
        &[
            "setblock 9 100 9 stone",
            "setblock 9 101 9 redstone_wire",
            "setblock 10 101 9 redstone_block",
        ],
    ),
];
const HOME_HANDLE: WorldHandle = WorldHandle {
    index: 0,
    generation: 0,
};
/// The case the next event of the kind runs.
static NEXT: Mutex<Option<(&str, &[Step])>> = Mutex::new(None);

struct Kits;

fn run(ctx: &Ctx<'_>, event: &str) -> Result<()> {
    let mut next = NEXT.lock().unwrap();
    let Some((_, steps)) = next.take_if(|(on, _)| *on == event) else {
        return Ok(());
    };
    drop(next);
    let player = ctx.player(Uuid::from_u128(VISITOR));
    for &step in steps {
        match step {
            Line(line) => {
                let ran = ctx.world(HOME_HANDLE).run_command(Sender::Console, line)?;
                assert!(ran.known != 0 && ran.parsed != 0, "{line}");
            }
            Give(item, count) => player.give(&Stack::of(&qualify(item), count)?)?,
            Effect(name) => player.add_effect(Key::of(&qualify(name))?, 9999, 0, 0)?,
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
        load.on::<event::EntityDamage>()
            .nested()
            .handle(|_, ctx, _| run(ctx, "damage"))?;
        load.on::<event::EntityPickupItem>()
            .nested()
            .handle(|_, ctx, _| run(ctx, "pickup"))?;
        load.on::<event::BlockRedstone>()
            .nested()
            .handle(|_, ctx, _| {
                run(ctx, "redstone")?;
                run(ctx, "redstone by the plugin")
            })?;
        // As a scheduler task does: the event comes inside the plugin's own command.
        load.on::<event::TickEnd>().handle(|_, ctx, _| {
            let next = *NEXT.lock().unwrap();
            if next.is_some_and(|(event, _)| event == "redstone by the plugin") {
                let line = "setblock 10 101 9 redstone_block";
                ctx.world(HOME_HANDLE).run_command(Sender::Console, line)?;
            }
            Ok(())
        })?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Kits>>()
}

/// What there is, as the cases tell it; stacks of one item count together.
fn found(server: &mut Server) -> Vec<String> {
    on(server, HOME, |w| {
        let level = w.level_mut();
        let id = level.entities.player_by_uuid(VISITOR).unwrap();
        let player = level.entities.player(id).unwrap();
        let mut counts = std::collections::BTreeMap::new();
        let mut count = |at: &'static str, stack: &ItemStack| {
            if !stack.is_empty() {
                *counts.entry((at, name_of(stack.item))).or_insert(0) += stack.count;
            }
        };
        for slot in 0..=soulshale_game::inventory::SADDLE {
            count("", player.inventory.get(slot));
        }
        for (_, item) in level.entities.all_items() {
            count("lies: ", &item.stack);
        }
        if let Some(BlockEntity::Container(chest)) = level.block_entity(CHEST) {
            for stack in &chest.items {
                count("chest: ", stack);
            }
        }
        let mut all: Vec<String> = (counts.into_iter())
            .map(|((at, item), count)| format!("{at}{count} {item}"))
            .collect();
        for name in ["speed", "haste"] {
            let effect = soulshale_data::registry::MOB_EFFECT.id(&qualify(name));
            let effect =
                effect.and_then(|id| soulshale_game::effect::MobEffect::from_id(i32::from(id)));
            if player.survival.effects.has(effect.unwrap()) {
                all.push(name.to_owned());
            }
        }
        all.sort();
        all
    })
}

#[test]
fn a_plugins_lines_and_writes_keep_their_order_in_events() {
    let name = "a_plugins_lines_and_writes_keep_their_order_in_events";
    if !own_process::is_own(module_path!(), name) {
        return;
    }
    let (dir, mut started, _visitor) = start_across("plugin-lines-in-events", true, &[]);
    let server = &mut started;
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"kits\"\nname = \"kits\"\nversion = \"1.0.0\"\napi = \"1.0\"\n\
                    library = \"kits\"\nthreading = \"concurrent\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    let enabled = host.enable_linked("kits", &mut lent::LentWorlds::new(server));
    assert_eq!(enabled, Switched::On { pack: false });
    drop(std::panic::take_hook());
    console(server, "setblock 12 119 12 stone");
    console(server, "tp Visitor 12 120 12");
    let mut wrong = Vec::new();
    for (event, starts) in EVENTS {
        for (case, steps, right) in CASES {
            console(server, "effect clear Visitor");
            console(server, "gamemode survival Visitor");
            reset(server);
            console(server, "data remove block 0 101 0 Items");
            console(server, "data remove block 4 101 0 Items");
            *NEXT.lock().unwrap() = Some((event, steps));
            for line in starts {
                console(server, line);
            }
            let deadline = Instant::now() + Duration::from_secs(10);
            while NEXT.lock().unwrap().is_some() {
                assert!(Instant::now() < deadline, "{case}, {event}: it runs");
                server.step_once();
            }
            settle(server);
            let mut now = found(server);
            if event == "pickup" {
                // Taken after the event, or left there when nothing fits.
                let sticks = now.extract_if(.., |s| s.ends_with(" stick")).count();
                let right = usize::from(!AT_THE_END.contains(&case));
                assert_eq!(sticks, right, "{case}: the item picked up");
            }
            if now != right {
                wrong.push(format!("{case}, {event}: {now:?}, not {right:?}"));
            }
            console(server, "kill @e[type=pig]");
            console(server, "fill 9 101 9 10 101 9 air");
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    started.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
