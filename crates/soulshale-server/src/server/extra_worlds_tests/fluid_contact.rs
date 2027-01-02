//! `FLUID_CONTACT`: the fluids an entity touches with its whole body.

use soulshale_abi::entities::fluid_contact::{EYES_IN_WATER, LAVA, WATER};
use soulshale_abi::entities::prop::{FLUID_CONTACT, IN_POWDER_SNOW};
use soulshale_plugin_host::GlobalWorlds as _;
use soulshale_plugin_host::api::EntitiesRead as _;

use super::*;

const SWIMMER: u128 = 0xf1;

fn contact(server: &mut Server, id: u128) -> i64 {
    read(server, id, FLUID_CONTACT)
}

fn read(server: &mut Server, id: u128, prop: u32) -> i64 {
    let frame = Arc::clone(&server.frame);
    let mut worlds = lent::LentWorlds::new(server);
    worlds.lend();
    let world = crate::plugins::PluginWorld(worlds.world(0).unwrap(), &*frame);
    let id = soulshale_abi::Uuid::from_u128(id);
    world.get(id, prop).unwrap().i
}

/// The body counts, not the block at the feet; a boat keeps the water off its passenger; what
/// just came into the world and what never looks for fluids touches nothing.
#[test]
fn the_whole_body_touches_fluids() {
    let (dir, mut server) = start("fluid-contact", "");
    let _inbound = server.join_unread("Swimmer", SWIMMER, None, 2);
    server.step_until_held(WorldId(0), SWIMMER);
    let still = "NoAI:1b,NoGravity:1b";
    for line in [
        "fill 0 96 0 15 99 15 stone",
        // A pool four deep, and a dry slab, a wet slab and lava beside it.
        "fill 0 97 0 4 100 4 water",
        "setblock 5 100 2 smooth_stone_slab",
        "setblock 8 100 2 smooth_stone_slab[waterlogged=true]",
        "setblock 12 100 2 lava",
        "setblock 13 100 2 smooth_stone_slab",
        &format!("summon pig 5.3 100.5 2.5 {{{still},UUID:[I;0,0,0,1]}}"),
        &format!("summon pig 5.5 100.5 2.5 {{{still},UUID:[I;0,0,0,2]}}"),
        &format!("summon pig 8.5 100.5 2.5 {{{still},UUID:[I;0,0,0,3]}}"),
        &format!("summon strider 13.3 100.5 2.5 {{{still},UUID:[I;0,0,0,4]}}"),
        "summon item_display 2.5 98 2.5 {UUID:[I;0,0,0,5]}",
        "summon area_effect_cloud 2.5 98 2.5 {Duration:200,UUID:[I;0,0,0,6]}",
        "summon oak_boat 2.5 100.5 2.5 {NoGravity:1b,UUID:[I;0,0,0,7]}",
        "tp Swimmer 2.5 98 1.5",
    ] {
        server.run_console_command(line);
    }
    assert_eq!(contact(&mut server, 1), 0, "before its first tick");
    // What a command summons ticks from the second tick on.
    server.step_once();
    server.step_once();
    let [water, lava, eyes] = [WATER, LAVA, EYES_IN_WATER].map(i64::from);
    for (id, touches, what) in [
        (1, water, "on a dry slab beside water"),
        (2, 0, "in the middle of that slab"),
        (3, water, "on a slab with water"),
        (4, lava, "on a dry slab beside lava"),
        (5, 0, "a display in water"),
        (7, water, "a boat on the water"),
        (SWIMMER, water | eyes, "a player under water"),
    ] {
        assert_eq!(contact(&mut server, id), touches, "{what}");
    }
    assert_ne!(contact(&mut server, 6) & water, 0, "a cloud in water");

    server.run_console_command("ride Swimmer mount @e[type=oak_boat,limit=1]");
    server.step_once();
    assert_eq!(contact(&mut server, SWIMMER), 0, "a player in a boat");
    server.run_console_command("ride Swimmer dismount");
    server.run_console_command("tp Swimmer 10.5 110 10.5");
    assert_eq!(contact(&mut server, SWIMMER), 0, "until its next tick");
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

/// The whole body counts for powder snow too, and it lasts one tick longer than the touch.
#[test]
fn the_whole_body_is_in_powder_snow() {
    let (dir, mut server) = start("in-powder-snow", "");
    let _inbound = server.join_unread("Walker", SWIMMER, None, 2);
    server.step_until_held(WorldId(0), SWIMMER);
    for line in [
        "fill 0 96 0 15 99 15 stone",
        "setblock 5 100 2 powder_snow",
        "setblock 9 100 9 powder_snow",
        "summon pig 4.7 100 2.5 {NoAI:1b,UUID:[I;0,0,0,1]}",
        "summon pig 3.5 100 2.5 {NoAI:1b,UUID:[I;0,0,0,2]}",
        "summon item_display 5.5 100 2.5 {UUID:[I;0,0,0,3]}",
        "summon oak_boat 8.5 100 9.5 {NoGravity:1b,UUID:[I;0,0,0,4]}",
        "tp Walker 4.8 100 2.5",
    ] {
        server.run_console_command(line);
    }
    let inside = |server: &mut Server, id| read(server, id, IN_POWDER_SNOW) != 0;
    assert!(!inside(&mut server, 1), "before its first tick");
    for _ in 0..3 {
        server.step_once();
    }
    for (id, is, what) in [
        (1, true, "a pig beside it"),
        (2, false, "a pig one block away"),
        (3, false, "a display in it"),
        (4, true, "a boat that reaches into it"),
        (SWIMMER, true, "a player beside it"),
    ] {
        assert_eq!(inside(&mut server, id), is, "{what}");
    }
    server.run_console_command("setblock 5 100 2 air");
    server.step_once();
    for id in [1, SWIMMER] {
        assert!(inside(&mut server, id), "one tick longer: {id:x}");
    }
    server.step_once();
    server.step_once();
    for id in [1, SWIMMER] {
        assert!(!inside(&mut server, id), "gone: {id:x}");
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
