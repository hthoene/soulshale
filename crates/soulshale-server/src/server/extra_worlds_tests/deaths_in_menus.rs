//! A plugin kills or hurts a player in an event of its own menu, its drops, its items or its blocks, while
//! the server holds a stack of it: each item exists once afterwards, the plugin finds nothing on
//! the dead player, and one that lives on keeps all it has.

#[allow(
    clippy::wildcard_imports,
    reason = "the handlers and types of the parent module"
)]
use super::*;
use std::collections::BTreeMap;

use soulshale_base::random::{LegacyRandom, RandomSource as _};
use soulshale_data::item::ids;
use soulshale_game::inventory::PlayerInventory;
use soulshale_protocol::packets::play::serverbound::{
    ContainerButtonClick, ContainerClick, ContainerClose, ContainerInput, HashedStack, Interact,
    SelectBundleItem, SelectTrade, SetCreativeModeSlot,
};
use soulshale_protocol::types::LpVec3;

use ContainerInput::{Pickup, QuickMove, Swap, Throw};
use Place::{Block, Own, Villager};
use Step::{
    Break, Bundle, Button, Click, Close, Command, Creative, Cursor, Drag, Drop, InHand, Open,
    Throws, Trade, Unlucky, Wait,
};

/// What the plugin does in the event.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Blow {
    /// The event does not come at all.
    Idle,
    /// It only listens.
    Nothing,
    /// `setHealth(0)`.
    Zero,
    /// A hit that kills.
    Damage,
    /// `setHealth(0)`, and it cancels the event too.
    Cancels,
    /// `setHealth(0)` of a death it cancels.
    Spared,
    /// A hit that a totem averts.
    Totem,
}

/// The next blow, in which event.
static NEXT: Mutex<Option<(&str, Blow)>> = Mutex::new(None);

/// The menu's own slots that hold what the player put there.
static INPUTS: Mutex<std::ops::Range<u32>> = Mutex::new(0..0);

/// What the plugin found on the player after the blow.
#[derive(Clone, Copy, Debug)]
struct After {
    /// The items of its inventory.
    items: u32,
    /// Those of its cursor, its own grid and the open menu.
    menu: u32,
    dead: bool,
}

static AFTER: Mutex<Option<After>> = Mutex::new(None);

/// Whether the plugin listens to menus that close.
static HEARS_CLOSE: AtomicBool = AtomicBool::new(true);

/// How many players there were: each round has its own.
static ROUND: AtomicU32 = AtomicU32::new(0);

/// The player of this round.
fn victim() -> u128 {
    0x6000 + u128::from(ROUND.load(Ordering::Relaxed))
}

/// Whether the event is cancelled.
fn strike(name: &str, ctx: &Ctx<'_>) -> soulshale_plugin::Result<bool> {
    let next = NEXT.lock().unwrap().take_if(|(at, _)| *at == name);
    let Some((_, blow)) = next else {
        return Ok(false);
    };
    let uuid = Uuid::from_u128(victim());
    let player = ctx.entity(uuid);
    match blow {
        Blow::Idle | Blow::Nothing => return Ok(false),
        Blow::Damage | Blow::Totem => {
            player.damage(1000.0, &Damage::generic())?;
        }
        Blow::Spared => {
            *REVIVED.lock().unwrap() = Some(uuid);
            player.set_health(0.0)?;
        }
        Blow::Zero | Blow::Cancels => player.set_health(0.0)?,
    }
    let count = |stacks: &[ItemStack]| -> soulshale_plugin::Result<u32> {
        let mut found = 0;
        for stack in stacks.iter().filter(|s| !s.is_empty()) {
            found += stack.count()?;
        }
        Ok(found)
    };
    // The inventory, the cursor and the grid of its own menu.
    let mut stacks = [soulshale_abi::item_stack::EMPTY; 46];
    raw::inventories::slots(ctx, &all_of(uuid), 0, &mut stacks)?;
    let mut stacks: Vec<_> = stacks.into_iter().map(ItemStack::from_handle).collect();
    let mut in_menu = stacks.split_off(41);
    let menu = ctx.player(uuid).menu();
    for slot in INPUTS.lock().unwrap().clone() {
        // The menu may be closed.
        in_menu.extend(menu.slot(slot));
    }
    let health = player.get(prop::HEALTH)?.as_f64().unwrap_or(-1.0);
    *AFTER.lock().unwrap() = Some(After {
        items: count(&stacks)?,
        menu: count(&in_menu)?,
        dead: health <= 0.0,
    });
    Ok(blow == Blow::Cancels)
}

struct Striker;

macro_rules! hears {
    ($load:ident: $($event:ident),*; cancels: $($can:ident),*) => {
        $($load.on::<event::$event>()
            .handle(|_, ctx, _| strike(stringify!($event), ctx).map(|_| ()))?;)*
        $($load.on::<event::$can>().handle(|_, ctx, e| {
            if strike(stringify!($can), ctx)? {
                e.cancel();
            }
            Ok(())
        })?;)*
    };
}

impl ConcurrentPlugin for Striker {
    fn load(load: &mut Load<Self, Concurrent>) -> soulshale_plugin::Result<Self> {
        hears!(load:
            CraftPrepare, AnvilPrepare, PrepareResult, FurnaceExtract, ItemCrafted,
            TradeResultUpdate, InventorySlotChange, BundleSelect, MenuLock;
            cancels:
            InventoryOpen, InventoryClick, InventoryDrag, CraftItem, EnchantItem, EnchantPrepare,
            InventoryCreative, TradeSelect, PlayerTrade, RecipeDiscover, MenuSelect, LecternTake,
            LecternPage, LecternInsert, PlayerDropItem, BlockDrop, LootGenerate, PlayerStatistic,
            AnvilDamage, EntityPickupItem, PlayerItemMend, ProjectileLaunch,
            PlayerLaunchProjectile, EntityDrops,
            EntityPotionEffect
        );
        if HEARS_CLOSE.load(Ordering::Relaxed) {
            hears!(load: InventoryClose; cancels:);
        }
        let (eye, stronghold) = (
            load.key("minecraft:eye_of_ender")?.raw(),
            load.key("minecraft:stronghold")?.raw(),
        );
        load.on::<event::EntityWorldChange>()
            .handle(move |_, ctx, e| {
                if e.kind() == eye
                    && e.action() == soulshale_abi::events::gameplay_action::ADD_TO_WORLD
                {
                    strike("EntityWorldChange", ctx)?;
                }
                Ok(())
            })?;
        load.on::<event::StructuresLocate>()
            .handle(move |_, _, e| {
                e.set_result_structure(stronghold);
                e.set_result(soulshale_abi::BlockPos {
                    x: 900,
                    y: 30,
                    z: 900,
                });
                e.set_found(true);
                Ok(())
            })?;
        load.on::<event::PlayerDeath>()
            .nested()
            .handle(|_, _, event| {
                let revived = (REVIVED.lock().unwrap()).take_if(|p| *p == event.player());
                if revived.is_some() {
                    event.cancel();
                }
                Ok(())
            })?;
        Ok(Self)
    }
}

extern "C" fn striker() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Striker>>()
}

/// A block or entity whose menu the player opens with a click.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    /// Its own inventory.
    Own,
    /// The block of this command text.
    Block(&'static str),
    /// A villager that sells a diamond for an emerald.
    Villager,
}

/// One packet or change of the player.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// The player opens the menu.
    Open,
    /// This stack is on the cursor.
    Cursor(soulshale_data::item::ItemId, i32),
    /// This stack is in the hand.
    InHand(soulshale_data::item::ItemId, i32),
    /// A click on a slot.
    Click(i16, i8, ContainerInput),
    /// The cursor's stack over these slots.
    Drag(i16, i16),
    /// It closes the menu.
    Close,
    /// A button of the menu.
    Button(i32),
    /// It selects the trade.
    Trade,
    /// It selects the first item of the bundle in the slot.
    Bundle(i32),
    /// It puts a diamond into a slot in creative mode, or drops it.
    Creative(i16),
    /// It drops the stack in its hand.
    Drop,
    /// It breaks the block at once.
    Break,
    /// The anvil is about to wear.
    Unlucky,
    /// The console runs it.
    Command(&'static str),
    /// Ten ticks pass.
    Wait,
    /// It throws the item in its hand.
    Throws,
}

struct Case {
    event: &'static str,
    place: Place,
    /// The menu's slots the player puts something into.
    inputs: std::ops::Range<u32>,
    before: &'static [Step],
    step: Step,
}

const AT: soulshale_base::BlockPos = soulshale_base::BlockPos {
    x: 8,
    y: 100,
    z: 10,
};

fn case(
    event: &'static str,
    place: Place,
    inputs: std::ops::Range<u32>,
    before: &'static [Step],
    step: Step,
) -> Case {
    Case {
        event,
        place,
        inputs,
        before,
        step,
    }
}

const CHEST: Place = Block("chest{Items:[{Slot:0b,id:gold_ingot,count:5}]}");
const LOOT: Place = Block("chest{LootTable:\"minecraft:chests/simple_dungeon\",LootTableSeed:7L}");
const LECTERN: Place = Block(
    "lectern[has_book=true]{Book:{id:writable_book,count:1,components:{writable_book_content:{pages:[\"a\",\"b\",\"c\"]}}}}",
);
const FURNACE: Place = Block(
    "furnace{Items:[{Slot:2b,id:iron_ingot,count:3}],RecipesUsed:{\"minecraft:iron_ingot_from_smelting_raw_iron\":3}}",
);
const TABLE: Place = Block("crafting_table");
const IN_GRID: &[Step] = &[Open, Cursor(ids::DIAMOND, 9), Drag(1, 9)];
const IN_OWN: &[Step] = &[Cursor(ids::OAK_PLANKS, 4), Drag(1, 4)];
const LOG: &[Step] = &[Cursor(ids::OAK_LOG, 1), Click(1, 0, Pickup)];
const REPAIR: &[Step] = &[
    Open,
    Cursor(ids::DIAMOND_SWORD, 1),
    Click(0, 0, Pickup),
    Cursor(ids::DIAMOND, 1),
];
const REPAIRED: &[Step] = &[
    Open,
    Cursor(ids::DIAMOND_SWORD, 1),
    Click(0, 0, Pickup),
    Cursor(ids::DIAMOND, 1),
    Click(1, 0, Pickup),
    Unlucky,
];
const GROUND: &[Step] = &[
    Open,
    Cursor(ids::DIAMOND_SWORD, 1),
    Click(0, 0, Pickup),
    Cursor(ids::DIAMOND_SWORD, 1),
];
const OFFERED: &[Step] = &[
    Open,
    Cursor(ids::DIAMOND_SWORD, 1),
    Click(0, 0, Pickup),
    Cursor(ids::LAPIS_LAZULI, 3),
    Click(1, 0, Pickup),
];
const PAID: &[Step] = &[Open, Cursor(ids::EMERALD, 2), Click(0, 0, Pickup)];
const HELD: &[Step] = &[Open, Cursor(ids::EMERALD, 6)];

fn cases() -> Vec<Case> {
    [clicks(), crafts(), stations(), other(), items()]
        .into_iter()
        .flatten()
        .collect()
}

/// Clicks, drags and menus that open and close.
fn clicks() -> Vec<Case> {
    vec![
        case("InventoryOpen", CHEST, 0..0, &[], Open),
        case("MenuLock", CHEST, 0..0, &[], Open),
        case("LootGenerate", LOOT, 0..0, &[], Open),
        case("LootGenerate", LOOT, 0..0, &[], Break),
        case("InventoryClick", CHEST, 0..0, HELD, Click(1, 0, Pickup)),
        case("InventoryClick", CHEST, 0..0, HELD, Click(0, 0, QuickMove)),
        case("InventoryClick", CHEST, 0..0, &[Open], Click(0, 0, Throw)),
        case("InventoryClick", CHEST, 0..0, &[Open], Click(0, 1, Swap)),
        case("InventoryDrag", CHEST, 0..0, HELD, Drag(3, 5)),
        case("InventoryClose", CHEST, 0..0, HELD, Close),
        case("InventoryClose", TABLE, 1..10, IN_GRID, Close),
        case(
            "InventoryClick",
            Own,
            0..0,
            &[Cursor(ids::EMERALD, 6)],
            Click(20, 0, Pickup),
        ),
        case(
            "InventoryDrag",
            Own,
            0..0,
            &[Cursor(ids::EMERALD, 6)],
            Drag(20, 22),
        ),
        case("InventoryClose", Own, 0..0, IN_OWN, Close),
    ]
}

/// Crafts in the own grid and at a table.
fn crafts() -> Vec<Case> {
    vec![
        case(
            "CraftPrepare",
            Own,
            0..0,
            &[Cursor(ids::OAK_PLANKS, 4)],
            Drag(1, 4),
        ),
        case("CraftItem", Own, 0..0, IN_OWN, Click(0, 0, Pickup)),
        case("ItemCrafted", Own, 0..0, IN_OWN, Click(0, 0, Pickup)),
        case("ItemCrafted", Own, 0..0, IN_OWN, Click(0, 0, QuickMove)),
        case("PlayerStatistic", Own, 0..0, IN_OWN, Click(0, 0, Pickup)),
        case("RecipeDiscover", Own, 0..0, LOG, Click(0, 0, Pickup)),
        case(
            "CraftPrepare",
            TABLE,
            1..10,
            &[Open, Cursor(ids::DIAMOND, 9)],
            Drag(1, 9),
        ),
        case("CraftPrepare", TABLE, 1..10, IN_GRID, Click(0, 0, Pickup)),
        case(
            "CraftPrepare",
            TABLE,
            1..10,
            IN_GRID,
            Click(0, 0, QuickMove),
        ),
        case("CraftItem", TABLE, 1..10, IN_GRID, Click(0, 0, Pickup)),
        case("ItemCrafted", TABLE, 1..10, IN_GRID, Click(0, 0, Pickup)),
        case("ItemCrafted", TABLE, 1..10, IN_GRID, Click(0, 0, QuickMove)),
        case("ItemCrafted", TABLE, 1..10, IN_GRID, Click(0, 1, Swap)),
        case(
            "PlayerStatistic",
            TABLE,
            1..10,
            IN_GRID,
            Click(0, 0, Pickup),
        ),
        case("RecipeDiscover", TABLE, 1..10, IN_GRID, Click(0, 0, Pickup)),
        case(
            "RecipeDiscover",
            TABLE,
            1..10,
            IN_GRID,
            Click(0, 0, QuickMove),
        ),
    ]
}

/// The other blocks with a menu, and a villager.
fn stations() -> Vec<Case> {
    vec![
        case(
            "AnvilPrepare",
            Block("anvil"),
            0..2,
            REPAIR,
            Click(1, 0, Pickup),
        ),
        case(
            "AnvilDamage",
            Block("anvil"),
            0..2,
            REPAIRED,
            Click(2, 0, Pickup),
        ),
        case(
            "AnvilDamage",
            Block("anvil"),
            0..2,
            REPAIRED,
            Click(2, 0, QuickMove),
        ),
        case(
            "PrepareResult",
            Block("grindstone"),
            0..2,
            GROUND,
            Click(1, 0, Pickup),
        ),
        case(
            "MenuSelect",
            Block("stonecutter"),
            0..1,
            &[Open, Cursor(ids::STONE, 2), Click(0, 0, Pickup)],
            Button(0),
        ),
        case(
            "PlayerStatistic",
            Block("stonecutter"),
            0..1,
            &[Open, Cursor(ids::STONE, 2), Click(0, 0, Pickup), Button(0)],
            Click(1, 0, Pickup),
        ),
        case(
            "FurnaceExtract",
            FURNACE,
            0..0,
            &[Open],
            Click(2, 0, Pickup),
        ),
        case(
            "FurnaceExtract",
            FURNACE,
            0..0,
            &[Open],
            Click(2, 0, QuickMove),
        ),
        case(
            "EnchantPrepare",
            Block("enchanting_table"),
            0..2,
            &[Open, Cursor(ids::DIAMOND_SWORD, 1)],
            Click(0, 0, Pickup),
        ),
        case(
            "EnchantItem",
            Block("enchanting_table"),
            0..2,
            OFFERED,
            Button(0),
        ),
        case(
            "TradeResultUpdate",
            Villager,
            0..2,
            &[Open, Cursor(ids::EMERALD, 2)],
            Click(0, 0, Pickup),
        ),
        case("TradeSelect", Villager, 0..2, PAID, Trade),
        case("PlayerTrade", Villager, 0..2, PAID, Click(2, 0, Pickup)),
        case("PlayerTrade", Villager, 0..2, PAID, Click(2, 0, QuickMove)),
    ]
}

/// What has no menu of its own.
fn other() -> Vec<Case> {
    vec![
        case("LecternPage", LECTERN, 0..0, &[Open], Button(2)),
        case("LecternTake", LECTERN, 0..0, &[Open], Button(3)),
        case(
            "LecternInsert",
            Block("lectern"),
            0..0,
            &[InHand(ids::WRITABLE_BOOK, 1)],
            Open,
        ),
        case(
            "BundleSelect",
            Own,
            0..0,
            &[InHand(ids::BUNDLE, 1)],
            Bundle(36),
        ),
        case("InventoryCreative", Own, 0..0, &[], Creative(20)),
        case("InventoryCreative", Own, 0..0, &[], Creative(-1)),
        case(
            "PlayerDropItem",
            Own,
            0..0,
            &[InHand(ids::EMERALD, 6)],
            Drop,
        ),
        case(
            "PlayerDropItem",
            Own,
            0..0,
            &[Cursor(ids::EMERALD, 6)],
            Click(-999, 0, Pickup),
        ),
        case("PlayerDropItem", CHEST, 0..0, HELD, Click(-999, 0, Pickup)),
        case("PlayerDropItem", CHEST, 0..0, &[Open], Click(0, 1, Throw)),
        case("PlayerDropItem", TABLE, 1..10, IN_GRID, Click(0, 1, Throw)),
        case(
            "PlayerStatistic",
            Own,
            0..0,
            &[InHand(ids::EMERALD, 6)],
            Drop,
        ),
        case(
            "BlockDrop",
            Block("torch"),
            0..0,
            &[InHand(ids::DIAMOND_SWORD, 1)],
            Break,
        ),
        case(
            "PlayerStatistic",
            Block("torch"),
            0..0,
            &[InHand(ids::DIAMOND_SWORD, 1)],
            Break,
        ),
        case(
            "InventorySlotChange",
            CHEST,
            0..0,
            HELD,
            Click(30, 0, Pickup),
        ),
        case(
            "InventorySlotChange",
            Own,
            0..0,
            &[Cursor(ids::EMERALD, 6)],
            Click(20, 0, Pickup),
        ),
    ]
}

const DROPPED: &[Step] = &[Command(
    "summon item 8.5 100 8.5 {Item:{id:emerald,count:3},PickupDelay:6s}",
)];
const WORN: &[Step] = &[Command(
    "item replace entity @a weapon.mainhand with diamond_sword[damage=100,enchantments={mending:1}]",
)];
const ORB: Step = Command("summon experience_orb 8.5 100 8.5 {Value:5s}");

/// What it picks up, mends and throws, and what happens near it.
fn items() -> Vec<Case> {
    let own = |event, before, step| case(event, Own, 0..0, before, step);
    vec![
        own("EntityPickupItem", DROPPED, Wait),
        own("PlayerStatistic", DROPPED, Wait),
        own("InventorySlotChange", DROPPED, Wait),
        own("PlayerItemMend", WORN, ORB),
        own(
            "PlayerLaunchProjectile",
            &[InHand(ids::ENDER_EYE, 6)],
            Throws,
        ),
        own(
            "PlayerLaunchProjectile",
            &[InHand(ids::ENDER_EYE, 1)],
            Throws,
        ),
        own("EntityWorldChange", &[InHand(ids::ENDER_EYE, 6)], Throws),
        own("EntityWorldChange", &[InHand(ids::ENDER_EYE, 1)], Throws),
        own("ProjectileLaunch", &[InHand(ids::TRIDENT, 1)], Throws),
        own("PlayerLaunchProjectile", &[InHand(ids::TRIDENT, 1)], Throws),
        own(
            "EntityDrops",
            &[Command("summon bat 6.5 100 6.5 {NoAI:1b}")],
            Command("kill @e[type=bat]"),
        ),
        own(
            "EntityPotionEffect",
            &[],
            Command("effect give @a speed 10"),
        ),
    ]
}

fn with_inventory<R>(server: &mut Server, f: impl FnOnce(&mut PlayerInventory) -> R) -> R {
    on(server, WorldId(0), |w| {
        let entities = w.entities_mut();
        let id = entities.player_by_uuid(victim()).unwrap();
        f(&mut entities.player_mut(id).unwrap().inventory)
    })
}

/// The player uses the item in its hand and lets go after a while.
fn throw(server: &mut Server, line: &InboundSender) {
    send(line, ServerboundPlay::UseItem(use_held(1)));
    for _ in 0..12 {
        server.step_once();
    }
    let packet = PlayerActionPacket {
        action: DigAction::ReleaseUseItem,
        pos: AT,
        direction: 0,
        sequence: 0,
    };
    send(line, ServerboundPlay::PlayerAction(packet));
}

/// The player does `step`, which the server handles in its next tick.
fn act(server: &mut Server, line: &InboundSender, place: Place, step: Step) {
    let container_id = with_inventory(server, |i| {
        i.container.as_ref().map_or(0, |m| m.state.container_id)
    });
    let click = |slot, button, input| {
        let click = ContainerClick {
            container_id,
            state_id: 0,
            slot,
            button,
            input,
            changed: Vec::new(),
            carried: HashedStack { item: None },
        };
        send(line, ServerboundPlay::ContainerClick(Box::new(click)));
    };
    match step {
        Step::Open if place == Place::Villager => {
            let kind = soulshale_data::entity::ids::VILLAGER;
            let entity_id = on(server, WorldId(0), |w| {
                let store = &w.entities().store;
                let mut all = store.ids().filter_map(|id| store.get(id));
                all.find(|e| e.kind() == kind).unwrap().network_id().0
            });
            let zero = soulshale_protocol::types::Vec3 {
                x: 0.0,
                y: 0.0,
                z: 0.0,
            };
            let packet = Interact {
                entity_id,
                hand: Hand::MainHand,
                location: LpVec3(zero),
                using_secondary_action: false,
            };
            send(line, ServerboundPlay::Interact(packet));
        }
        Step::Open => {
            let packet = UseItemOn {
                hand: Hand::MainHand,
                pos: AT,
                face: 1,
                cursor_x: 0.5,
                cursor_y: 0.9,
                cursor_z: 0.5,
                inside: false,
                world_border_hit: false,
                sequence: 1,
            };
            send(line, ServerboundPlay::UseItemOn(packet));
        }
        Step::Cursor(item, count) => with_inventory(server, |i| {
            assert!(i.carried().is_empty(), "the cursor is free");
            let mut stack = Item::new(item.0, count);
            if item == ids::DIAMOND_SWORD {
                soulshale_game::item::set_damage(&mut stack, 1000);
            }
            *i.carried_mut() = stack;
        }),
        Step::InHand(item, count) => with_inventory(server, |i| {
            i.items[0] = Item::new(item.0, count);
        }),
        Step::Click(slot, button, input) => click(slot, button, input),
        Step::Drag(from, to) => {
            click(-999, 0, ContainerInput::QuickCraft);
            for slot in from..=to {
                click(slot, 1, ContainerInput::QuickCraft);
            }
            click(-999, 2, ContainerInput::QuickCraft);
        }
        Step::Close => send(
            line,
            ServerboundPlay::ContainerClose(ContainerClose { container_id }),
        ),
        Step::Button(button_id) => {
            let packet = ContainerButtonClick {
                container_id,
                button_id,
            };
            send(line, ServerboundPlay::ContainerButtonClick(packet));
        }
        Step::Trade => send(line, ServerboundPlay::SelectTrade(SelectTrade { item: 0 })),
        Step::Bundle(slot_id) => {
            let packet = SelectBundleItem {
                slot_id,
                selected_item_index: 0,
            };
            send(line, ServerboundPlay::SelectBundleItem(packet));
        }
        Step::Creative(slot) => {
            on(server, WorldId(0), |w| {
                let entities = w.entities_mut();
                let id = entities.player_by_uuid(victim()).unwrap();
                entities.player_mut(id).unwrap().game_mode = soulshale_config::GameMode::Creative;
            });
            let item = Item::new(ids::NETHERITE_INGOT.0, 1);
            let packet = SetCreativeModeSlot { slot, item };
            send(line, ServerboundPlay::SetCreativeModeSlot(packet));
        }
        Step::Drop | Step::Break => {
            let (action, pos) = match step {
                Step::Drop => (
                    DigAction::DropAllItems,
                    soulshale_base::BlockPos::new(0, 0, 0),
                ),
                _ => (DigAction::StartDestroyBlock, AT),
            };
            if place != Place::Own && place != Place::Block("torch") {
                // A chest takes longer than a click.
                on(server, WorldId(0), |w| {
                    let entities = w.entities_mut();
                    let id = entities.player_by_uuid(victim()).unwrap();
                    let p = entities.player_mut(id).unwrap();
                    p.game_mode = soulshale_config::GameMode::Creative;
                });
            }
            let packet = PlayerActionPacket {
                action,
                pos,
                direction: 1,
                sequence: 1,
            };
            send(line, ServerboundPlay::PlayerAction(packet));
        }
        Step::Unlucky => on(server, WorldId(0), |w| {
            let entities = w.entities_mut();
            let id = entities.player_by_uuid(victim()).unwrap();
            let survival = &mut entities.player_mut(id).unwrap().survival;
            let wears = |seed: &i64| LegacyRandom::new(*seed).next_float() < 0.12;
            // The first number of small seeds is about the same.
            let mut seeds = (1..1000).map(|i: i64| i * 0x1234_5678_9ABC);
            let seed = seeds.find(wears).unwrap();
            survival.random = LegacyRandom::new(seed);
        }),
        Step::Command(command) => server.run_console_command(command),
        Step::Wait => (0..10).for_each(|_| server.step_once()),
        Step::Throws => throw(server, line),
    }
    if !matches!(
        step,
        Step::Cursor(..) | Step::InHand(..) | Step::Unlucky | Step::Command(_)
    ) {
        server.step_once();
    }
}

/// How many of each item there are: with the player, on the ground and in the block.
fn all_items(server: &mut Server) -> BTreeMap<&'static str, i32> {
    on(server, WorldId(0), |w| {
        let level = w.level();
        let mut all = BTreeMap::new();
        let mut add = |s: &Item| {
            if !s.is_empty() && s.item != TOTEM_OF_UNDYING.0 {
                *all.entry(soulshale_game::item::item_id(s).name())
                    .or_insert(0) += s.count;
            }
        };
        level.entities.all_items().for_each(|(_, i)| add(&i.stack));
        // An eye is an item again later, a trident unless nobody can pick it up.
        let eye = soulshale_game::mob::MissileKind::EyeOfEnder;
        let flying = level.entities.all_missiles();
        (flying.filter(|(_, m)| m.kind == eye || m.pickup != 0)).for_each(|(_, m)| add(&m.item));
        for (_, p) in level.entities.all_players() {
            assert!(p.inventory.container.is_none(), "no menu is open");
            // What a dead player has is gone when it respawns.
            if !p.survival.is_dead_or_dying() {
                (0..=40).for_each(|i| add(p.inventory.get(i)));
            }
            p.inventory.craft.iter().for_each(&mut add);
            add(p.inventory.carried());
        }
        if let Some(BlockEntity::Lectern(lectern)) = level.block_entity(AT) {
            add(&lectern.book);
        } else if let Some(items) = soulshale_game::block::container_items(level, AT) {
            items.iter().for_each(&mut add);
        }
        all
    })
}

type Found = (BTreeMap<&'static str, i32>, bool, Option<After>);

/// What is there after `blow` in the event of `case`, whether that came and what the plugin found.
fn round(server: &mut Server, case: &Case, blow: Blow) -> Found {
    ROUND.fetch_add(1, Ordering::Relaxed);
    match case.place {
        Place::Own => {}
        Place::Block(block) => {
            server.run_console_command(&format!("setblock 8 100 10 {block}"));
        }
        Place::Villager => server.run_console_command(
            "summon villager 8.5 100 10.5 {NoAI:1b,VillagerData:{profession:\"minecraft:farmer\",level:2,type:\"minecraft:plains\"},Offers:{Recipes:[{buy:{id:\"minecraft:emerald\",count:1},sell:{id:\"minecraft:diamond\",count:1},maxUses:99}]}}",
        ),
    }
    let line = join(server, victim(), [8.5, 100.0, 8.5]);
    on(server, WorldId(0), |w| {
        let entities = w.entities_mut();
        let id = entities.player_by_uuid(victim()).unwrap();
        let p = entities.player_mut(id).unwrap();
        p.inventory.items[8] = Item::new(ids::COAL.0, 10);
        if blow == Blow::Totem {
            p.inventory.set(
                soulshale_game::inventory::OFFHAND,
                Item::new(TOTEM_OF_UNDYING.0, 1),
            );
        }
        p.survival.xp.level = 30;
        p.survival.damage_cooldown = 0;
        p.survival.abilities.invulnerable = false;
        p.connection.movement.mark_client_loaded();
    });
    for &step in case.before {
        act(server, &line, case.place, step);
    }
    server.step_once();
    *INPUTS.lock().unwrap() = case.inputs.clone();
    *AFTER.lock().unwrap() = None;
    if blow != Blow::Idle {
        *NEXT.lock().unwrap() = Some((case.event, blow));
        act(server, &line, case.place, case.step);
    }
    server.step_once();
    let came = NEXT.lock().unwrap().take().is_none();
    *REVIVED.lock().unwrap() = None;
    for _ in 0..3 {
        server.step_once();
    }
    drop(line);
    let deadline = Instant::now() + WAIT;
    while server.global.roster.players.count() > 0 && Instant::now() < deadline {
        server.step_once();
    }
    let saved = (server.player_store.load(victim())).expect("its data reads");
    let line = server.join_saved(&format!("P{}", victim()), victim(), None, 2, saved, None);
    server.step_until_held(WorldId(0), victim());
    let all = all_items(server);
    drop(line);
    while server.global.roster.players.count() > 0 && Instant::now() < deadline {
        server.step_once();
    }
    server.run_console_command("setblock 8 100 10 air");
    clear(server);
    server.step_once();
    (all, came, AFTER.lock().unwrap().take())
}

/// What is wrong with the blows in the event of `case`.
fn check(server: &mut Server, case: &Case, closes: bool) -> Vec<String> {
    let mut wrong = Vec::new();
    let name = format!(
        "{} {:?} {:?} (close heard: {closes})",
        case.event, case.place, case.step
    );
    let (idle, ..) = round(server, case, Blow::Idle);
    let (done, came, _) = round(server, case, Blow::Nothing);
    if !came {
        return vec![format!("{name}: the event does not come")];
    }
    for blow in [
        Blow::Zero,
        Blow::Damage,
        Blow::Cancels,
        Blow::Spared,
        Blow::Totem,
    ] {
        let (all, came, after) = round(server, case, blow);
        let mut say = |text: String| wrong.push(format!("{name} {blow:?}: {text}"));
        if !came {
            say("the event does not come".to_owned());
        }
        if all != idle && all != done {
            say(format!("{all:?}, neither {idle:?} nor {done:?}"));
        }
        let lives = matches!(blow, Blow::Spared | Blow::Totem);
        // As on Paper the menu of a block closes with the death, unless a stack of it is in
        // the hand of its click; the cursor of the own inventory stays with the player.
        let closes = case.event == "InventoryClick" && case.place != Place::Own;
        match after {
            Some(After {
                items: 0,
                menu,
                dead: true,
            }) if !lives && !(closes && menu > 0) => {}
            Some(After {
                items: 10..,
                dead: false,
                ..
            }) if lives => {}
            after => say(format!("the plugin finds {after:?}")),
        }
    }
    wrong
}

fn run(name: &str, closes: bool) {
    HEARS_CLOSE.store(closes, Ordering::Relaxed);
    let (dir, mut server) = start_server_with(name, striker);
    let mut wrong = Vec::new();
    for case in cases() {
        if closes || case.event != "InventoryClose" {
            wrong.extend(check(&mut server, &case, closes));
        }
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_player_killed_in_an_event_of_its_menu_drops_its_items_once() {
    if own_process::is_own(
        module_path!(),
        "a_player_killed_in_an_event_of_its_menu_drops_its_items_once",
    ) {
        run("killed-in-menus", true);
    }
}

/// Without a listener the menu of a dead player stays open until it respawns, as in Vanilla.
#[test]
fn a_player_killed_in_a_menu_that_stays_open_drops_its_items_once() {
    if own_process::is_own(
        module_path!(),
        "a_player_killed_in_a_menu_that_stays_open_drops_its_items_once",
    ) {
        run("killed-in-open-menus", false);
    }
}
