//! An item a click puts into the inventory completes its advancement within the click's input,
//! before the plugins' tasks, as the comparison of the menu at the end of a click does in Vanilla.

use std::sync::Mutex;

use soulshale_data::item::ids;
use soulshale_game::item::ItemStack as Item;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{abi, event, scheduler};
use soulshale_protocol::packets::play::serverbound::{ContainerClick, ContainerInput, HashedStack};
use soulshale_protocol::sets::ServerboundPlay;
use soulshale_protocol::{Inbound, InboundSender};

use super::player_commands::{PLAYER, types};
use super::travel::on;
use super::used_items::arrives;
use super::*;

static ORDER: Mutex<Vec<&str>> = Mutex::new(Vec::new());

const ANY_ITEM: &str = r#"{"criteria": {"x": {"trigger": "minecraft:inventory_changed"}}}"#;

struct Watcher;

impl Plugin for Watcher {
    fn load(load: &mut Load<Self>) -> Result<Self> {
        load.on::<event::InventoryClick>().handle(|_, ctx, _| {
            let player = ctx.entity(Uuid::from_u128(PLAYER));
            let world = player.location()?.world;
            scheduler::run_on(Owner::World(world), 0, |_| {
                ORDER.lock().unwrap().push("task");
                Ok(())
            })?;
            Ok(())
        })?;
        load.on::<event::PlayerAdvancementDone>()
            .handle(|_, _, _| {
                ORDER.lock().unwrap().push("advancement");
                Ok(())
            })?;
        load.command(Command::literal("chest").executes(|_, ctx, _| {
            let menu = Menu::chest(1, Text::plain("Chest"));
            ctx.player(Uuid::from_u128(PLAYER)).open(&menu)?;
            Ok(1)
        }))?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Watcher>>()
}

/// The player puts a diamond from its cursor into a slot of its open menu.
fn clicks(server: &mut Server, player: &InboundSender, slot: i16) {
    let container_id = on(server, WorldId(0), |w| {
        let entities = w.entities_mut();
        let id = entities.player_by_uuid(PLAYER).unwrap();
        let inventory = &mut entities.player_mut(id).unwrap().inventory;
        *inventory.carried_mut() = Item::new(ids::DIAMOND.0, 1);
        let open = inventory.container.as_ref();
        open.map_or(0, |m| m.state.container_id)
    });
    assert_eq!(container_id != 0, slot == 10, "the menu is open");
    let click = ContainerClick {
        container_id,
        state_id: 0,
        slot,
        button: 0,
        input: ContainerInput::Pickup,
        changed: Vec::new(),
        carried: HashedStack { item: None },
    };
    let packet = ServerboundPlay::ContainerClick(Box::new(click));
    assert!(player.try_send(Inbound { seq: 0, packet }));
    for _ in 0..3 {
        server.step_once();
    }
}

#[test]
fn a_clicked_item_completes_its_advancement_before_the_tasks() {
    if !own_process::is_own(
        module_path!(),
        "a_clicked_item_completes_its_advancement_before_the_tasks",
    ) {
        return;
    }
    let dir = new_dir("click-advancements");
    let pack = dir.join("world/datapacks/trial");
    let advancements = pack.join("data/trial/advancement");
    fs::create_dir_all(&advancements).unwrap();
    let meta = r#"{"pack": {"description": "T", "min_format": 100, "max_format": 9999}}"#;
    fs::write(pack.join("pack.mcmeta"), meta).unwrap();
    fs::write(advancements.join("any.json"), ANY_ITEM).unwrap();
    let mut server = start_in(&dir, "");
    let player = server.join_unread("Customer", PLAYER, None, 2);
    server.step_until_held(WorldId(0), PLAYER);
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"watcher\"\nname = \"watcher\"\nversion = \"1.0.0\"\napi = \"1.0\"\n\
                    library = \"watcher\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    host.enable_linked("watcher", &mut lent::LentWorlds::new(&mut server));
    drop(std::panic::take_hook());
    arrives(&mut server, &player);
    clicks(&mut server, &player, 9);
    assert_eq!(*ORDER.lock().unwrap(), ["advancement", "task"], "own menu");

    // A plugin's container: its click waits for the server's thread.
    types(&mut server, &player, "chest");
    server
        .handle()
        .console("advancement revoke Customer everything".to_owned());
    server.step_once();
    ORDER.lock().unwrap().clear();
    clicks(&mut server, &player, 10);
    assert_eq!(
        *ORDER.lock().unwrap(),
        ["advancement", "task"],
        "plugin menu"
    );
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
