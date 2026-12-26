//! A plugin takes or replaces all slots of a player in one call (`holder::PLAYER`): whatever else
//! names or shows one of them, each item is there once afterwards, with the plugin or in the world.

use std::sync::Mutex;

use soulshale_abi::item_stack;
use soulshale_data::item::ids;
use soulshale_game::item::ItemStack as Item;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Ctx, MenuTarget, Recipe, abi, event};
use soulshale_protocol::packets::play::serverbound::{
    ContainerClick, ContainerClose, ContainerInput, HashedStack,
};
use soulshale_protocol::sets::ServerboundPlay;
use soulshale_protocol::{Inbound, InboundSender};

use super::player_commands::{PLAYER, types, with_plugin};
use super::travel::on;
use super::used_items::{Use, arrives, use_item};
use super::*;

/// The first slot of the crafting grid and of the ender chest in the holder `PLAYER`.
const GRID: u32 = 42;
const ENDER: usize = 46;
/// Another player.
const OTHER: u128 = 0x540a;

/// What the plugin does in the next event of a name, once.
#[derive(Clone, Copy, Debug, PartialEq)]
enum How {
    /// It clears slots by their `/item` names, then takes all slots.
    NamesThenAll,
    /// It takes all slots, then what the `/item` names give.
    AllThenNames,
    /// It clears the cursor through the open menu, then takes all slots.
    CursorThenAll,
    /// It takes all slots.
    All,
    /// It takes the ender chest.
    Ender,
}

static ACT: Mutex<Option<(&'static str, How)>> = Mutex::new(None);
/// The diamonds the plugin took.
static TOOK: Mutex<u32> = Mutex::new(0);
/// The types of the open menu the plugin was told.
static MENUS: Mutex<Vec<Option<String>>> = Mutex::new(Vec::new());

const NAMES: [&str; 6] = [
    "enderchest.3",
    "player.cursor",
    "player.crafting.1",
    "hotbar.5",
    "armor.head",
    "weapon.offhand",
];

fn empty() -> ItemStack {
    ItemStack::from_handle(item_stack::EMPTY)
}

/// The diamonds of `stacks`, which stay with the plugin.
fn keep(stacks: &[ItemStack]) -> Result<()> {
    for stack in stacks.iter().filter(|s| !s.is_empty()) {
        if stack.kind()? == Key::of("minecraft:diamond")? {
            *TOOK.lock().unwrap() += stack.count()?;
        }
    }
    Ok(())
}

fn take_all(ctx: &Ctx<'_>, first: usize) -> Result<()> {
    let player = ctx.player(Uuid::from_u128(PLAYER));
    let mut all = player.all_slots()?.split_off(first);
    assert_eq!(all.len(), 73 - first);
    let mut left = Vec::new();
    for stack in &mut all {
        let diamond = !stack.is_empty() && stack.kind()? == Key::of("minecraft:diamond")?;
        left.push(if diamond { empty() } else { stack.try_clone()? });
    }
    player.set_all_slots(u32::try_from(first).unwrap(), &left)?;
    keep(&all)
}

fn take_names(ctx: &Ctx<'_>) -> Result<()> {
    let player = ctx.entity(Uuid::from_u128(PLAYER));
    for name in NAMES {
        keep(&[player.slot(name)?])?;
        player.set_slot(name, &empty())?;
    }
    Ok(())
}

fn act(name: &'static str, ctx: &Ctx<'_>) -> Result<()> {
    let planned = ACT.lock().unwrap().take_if(|(event, _)| *event == name);
    let Some((_, how)) = planned else {
        return Ok(());
    };
    let player = ctx.player(Uuid::from_u128(PLAYER));
    MENUS.lock().unwrap().push(player.open_menu_type()?);
    match how {
        How::NamesThenAll => {
            take_names(ctx)?;
            take_all(ctx, 0)
        }
        How::AllThenNames => {
            take_all(ctx, 0)?;
            take_names(ctx)
        }
        How::CursorThenAll => {
            keep(&[player.menu().cursor()?])?;
            player.menu().set_cursor(&empty())?;
            take_all(ctx, 0)
        }
        How::All => take_all(ctx, 0),
        How::Ender => take_all(ctx, ENDER),
    }
}

/// Plans what the plugin does in the next event of a name.
fn plan(event: &'static str, how: How) {
    *ACT.lock().unwrap() = Some((event, how));
}

struct Keeper;

impl Plugin for Keeper {
    fn load(load: &mut Load<Self>) -> Result<Self> {
        load.on::<event::PlayerItemConsume>()
            .handle(|_, ctx, _| act("consume", ctx))?;
        // With it the input runs where a click's handler reaches every player.
        load.on::<event::PlayerJoin>().handle(|_, _, _| Ok(()))?;
        load.on::<event::InventoryClick>()
            .handle(|_, ctx, _| act("click", ctx))?;
        load.on::<event::InventoryClose>()
            .handle(|_, ctx, _| act("close", ctx))?;
        load.command(Command::literal("take").executes(|_, ctx, _| {
            act("command", ctx)?;
            Ok(1)
        }))?;
        load.command(Command::literal("recipe").executes(|_, _, _| {
            Recipe::shapeless(
                "minecraft:planks",
                ItemStack::of("minecraft:oak_planks", 4)?,
            )
            .ingredient("minecraft:oak_log")
            .add()?;
            Ok(1)
        }))?;
        load.command(Command::literal("grid").executes(|_, ctx, _| {
            let log = ItemStack::of("minecraft:oak_log", 1)?;
            ctx.player(Uuid::from_u128(PLAYER))
                .set_all_slots(GRID, [&empty(), &log])?;
            Ok(1)
        }))?;
        load.command(Command::literal("chest").executes(|_, ctx, _| {
            let menu = Menu::chest(1, Text::plain("Chest"));
            ctx.player(Uuid::from_u128(PLAYER)).open(&menu)?;
            Ok(1)
        }))?;
        load.command(Command::literal("ender").executes(|_, ctx, _| {
            let owner = Uuid::from_u128(PLAYER);
            let world = ctx.entity(owner).location()?.world;
            let title = Text::plain("Ender");
            for viewer in [PLAYER, OTHER] {
                let target = MenuTarget::ender_chest(world, owner);
                target.open(ctx, Uuid::from_u128(viewer), &title)?;
            }
            Ok(1)
        }))?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Keeper>>()
}

struct Test {
    dir: PathBuf,
    server: Server,
    player: InboundSender,
    other: InboundSender,
}

impl Test {
    fn new(name: &str) -> Test {
        let (dir, mut server, player) = with_plugin(name, "keeper", entry);
        arrives(&mut server, &player);
        let other = server.join_unread("Other", OTHER, None, 2);
        server.step_until_held(WorldId(0), OTHER);
        Test {
            dir,
            server,
            player,
            other,
        }
    }

    /// Runs `f` with the inventory of a player.
    fn inventory<R>(
        &mut self,
        player: u128,
        f: impl FnOnce(&mut soulshale_game::inventory::PlayerInventory) -> R,
    ) -> R {
        on(&mut self.server, WorldId(0), |w| {
            let entities = w.entities_mut();
            let id = entities.player_by_uuid(player).unwrap();
            f(&mut entities.player_mut(id).unwrap().inventory)
        })
    }

    /// Puts a diamond into some slots of every kind, one of them on the cursor.
    fn fill(&mut self) {
        *TOOK.lock().unwrap() = 0;
        self.inventory(PLAYER, |inventory| {
            let diamond = || Item::new(ids::DIAMOND.0, 1);
            for slot in [5, 20, 39, 40] {
                *inventory.get_mut(slot).unwrap() = diamond();
            }
            *inventory.carried_mut() = diamond();
            inventory.craft[1] = diamond();
            inventory.ender_chest[3] = diamond();
            inventory.ender_chest[26] = diamond();
        });
        assert_eq!(self.count(ids::DIAMOND.0), 8);
    }

    /// How many of an item are in the world: with both players and lying around.
    fn count(&mut self, item: u16) -> i32 {
        let of = move |s: &Item| if s.item == item { s.count } else { 0 };
        let mut all = 0;
        for player in [PLAYER, OTHER] {
            all += self.inventory(player, |inventory| {
                let own = (0..=40).map(|i| of(inventory.get(i))).sum::<i32>();
                let more = inventory.craft.iter().chain(&inventory.ender_chest);
                own + more.map(of).sum::<i32>() + of(inventory.carried())
            });
        }
        let lying = on(&mut self.server, WorldId(0), |w| {
            let items = w.entities().all_items();
            items.map(|(_, i)| of(&i.stack)).sum::<i32>()
        });
        all + lying
    }

    fn result(&mut self) -> i32 {
        self.inventory(PLAYER, |i| {
            soulshale_game::menu::MenuSlots::item(i, 0).count
        })
    }

    fn sends(&mut self, other: bool, packet: ServerboundPlay) {
        let line = if other { &self.other } else { &self.player };
        assert!(line.try_send(Inbound { seq: 0, packet }));
        self.server.step_once();
    }

    /// A player clicks a slot of its open menu.
    fn clicks(&mut self, other: bool, slot: i16) {
        let player = if other { OTHER } else { PLAYER };
        let container_id = self.inventory(player, |i| {
            i.container.as_ref().map_or(0, |m| m.state.container_id)
        });
        let click = ContainerClick {
            container_id,
            state_id: 0,
            slot,
            button: 0,
            input: ContainerInput::Pickup,
            changed: Vec::new(),
            carried: HashedStack { item: None },
        };
        self.sends(other, ServerboundPlay::ContainerClick(Box::new(click)));
    }

    fn closes(&mut self) {
        let container_id = self.inventory(PLAYER, |i| {
            i.container.as_ref().map_or(0, |m| m.state.container_id)
        });
        let close = ContainerClose { container_id };
        self.sends(false, ServerboundPlay::ContainerClose(close));
    }

    fn command(&mut self, line: &str) {
        types(&mut self.server, &self.player, line);
    }

    /// The plugin acted and took `took` of the 8 diamonds; the others are in the world, once.
    fn took(&mut self, took: u32) {
        self.server.step_once();
        assert_eq!(*ACT.lock().unwrap(), None, "the event came");
        assert_eq!(*TOOK.lock().unwrap(), took);
        assert_eq!(self.count(ids::DIAMOND.0), 8 - i32::try_from(took).unwrap());
    }

    fn ends(self) {
        self.server.shutdown();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The writes of a handler wait for the end of the step: what one takes under a name of a slot
/// (`enderchest.3`, `player.cursor`) is gone under every other.
#[test]
fn a_waiting_write_counts_under_every_name_of_its_slot() {
    if !own_process::is_own(
        module_path!(),
        "a_waiting_write_counts_under_every_name_of_its_slot",
    ) {
        return;
    }
    let mut test = Test::new("whole-player-names");
    for how in [How::NamesThenAll, How::AllThenNames, How::CursorThenAll] {
        test.fill();
        test.inventory(PLAYER, |inventory| {
            let bread = Item::new(ids::BREAD.0, 8);
            *inventory.get_mut(0).unwrap() = bread;
        });
        plan("consume", how);
        use_item(&mut test.server, &test.player, Use::Finish);
        test.took(8);
    }
    test.ends();
}

/// Two players look into the ender chest: a click on a slot the plugin empties in its event finds
/// nothing, whoever clicks.
#[test]
fn an_open_ender_chest_shows_what_a_plugin_takes() {
    if !own_process::is_own(
        module_path!(),
        "an_open_ender_chest_shows_what_a_plugin_takes",
    ) {
        return;
    }
    let mut test = Test::new("whole-player-ender-chest");
    for (other, event, how, took) in [
        (false, "click", How::NamesThenAll, 8),
        (false, "click", How::AllThenNames, 8),
        (true, "click", How::Ender, 2),
        (false, "command", How::All, 8),
    ] {
        test.command("ender");
        test.fill();
        // The click puts the cursor's diamond down where the plugin leaves one.
        plan(event, how);
        if event == "command" {
            test.command("take");
        }
        test.clicks(other, 3);
        test.took(took);
        let menu = MENUS.lock().unwrap().pop().unwrap();
        assert_eq!(menu.as_deref(), Some("minecraft:generic_9x3"));
    }
    test.ends();
}

/// The cursor is the open menu's while another menu is open, and the grid the player's own: both
/// go with the other slots, and closing the menu gives back neither.
#[test]
fn another_open_menu_gives_nothing_back() {
    if !own_process::is_own(module_path!(), "another_open_menu_gives_nothing_back") {
        return;
    }
    let mut test = Test::new("whole-player-menu");
    for (event, how) in [
        ("command", How::All),
        ("click", How::All),
        ("click", How::NamesThenAll),
        ("click", How::AllThenNames),
        ("close", How::All),
        ("close", How::NamesThenAll),
        ("close", How::AllThenNames),
    ] {
        test.command("chest");
        test.fill();
        plan(event, how);
        match event {
            "command" => test.command("take"),
            "click" => test.clicks(false, 0),
            _ => {}
        }
        test.closes();
        test.took(8);
        let menu = MENUS.lock().unwrap().pop().unwrap();
        assert_eq!(menu.as_deref(), Some("minecraft:generic_9x1"), "{event}");
    }
    // Its own inventory is no open menu.
    test.fill();
    plan("command", How::All);
    test.command("take");
    test.took(8);
    assert_eq!(MENUS.lock().unwrap().pop(), Some(None));
    test.ends();
}

/// A write to the grid makes the crafting result anew: the old one would hand out what is no
/// longer in the grid.
#[test]
fn the_crafting_result_goes_with_its_grid() {
    if !own_process::is_own(module_path!(), "the_crafting_result_goes_with_its_grid") {
        return;
    }
    let mut test = Test::new("whole-player-grid");
    test.command("recipe");
    test.command("grid");
    assert_eq!((test.count(ids::OAK_LOG.0), test.result()), (1, 4));
    // Taken at the result, the grid is used up.
    test.clicks(false, 0);
    let planks = (test.count(ids::OAK_LOG.0), test.count(ids::OAK_PLANKS.0));
    assert_eq!((planks, test.result()), ((0, 4), 0));
    test.inventory(PLAYER, |inventory| {
        *inventory.carried_mut() = Item::EMPTY;
    });
    // A diamond beside the log is no recipe. The plugin takes it in the event of a click on the
    // empty result, which then finds what the log alone makes.
    test.fill();
    test.inventory(PLAYER, |inventory| {
        let log = Item::new(ids::OAK_LOG.0, 1);
        *inventory.carried_mut() = Item::EMPTY;
        inventory.ender_chest[4] = Item::new(ids::DIAMOND.0, 1);
        inventory.craft[0] = log;
    });
    plan("click", How::All);
    test.clicks(false, 0);
    test.took(8);
    assert_eq!(
        (test.count(ids::OAK_LOG.0), test.count(ids::OAK_PLANKS.0)),
        (0, 4)
    );
    test.ends();
}
