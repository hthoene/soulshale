//! Two handlers decide about the blocks of one explosion: what they keep stays with everything in
//! it, and every other block goes and drops once. One of them reads all the blocks in one call.

use std::sync::Mutex;

use soulshale_plugin::{
    BlockPos, BlockState, Concurrent, ConcurrentPlugin, Ctx, ErrorCode, Load, Owner, abi, event,
};
use soulshale_plugin_host::GlobalWorlds as _;

use super::super::travel::on;
use super::super::*;

/// The blocks of the explosion and whether the second handler left them to it.
static SEEN: Mutex<Vec<(BlockPos, bool)>> = Mutex::new(Vec::new());
/// What the first handler decided, as the second one found it.
static FOUND: Mutex<Vec<bool>> = Mutex::new(Vec::new());

/// The first handler keeps the lower blocks.
fn first(pos: BlockPos) -> bool {
    pos.y.rem_euclid(8) >= 4
}

/// The second one keeps a half too and gives some of the first one's back.
fn second(pos: BlockPos, first: bool) -> bool {
    match pos.x.rem_euclid(4) {
        0 => false,
        1 => true,
        _ => first,
    }
}

struct Keeper;

impl ConcurrentPlugin for Keeper {
    fn load(load: &mut Load<Self, Concurrent>) -> soulshale_plugin::Result<Self> {
        let on = load
            .on::<event::EntityExplode>()
            .priority(abi::priority::LOW);
        on.handle(|_, _, e| {
            let blocks = e.blocks();
            for (pos, destroy) in blocks.iter().zip(e.destroy()) {
                *destroy = u8::from(first(*pos));
            }
            Ok(())
        })?;
        let on = load.on::<event::EntityExplode>();
        on.handle(|_, ctx, e| {
            let blocks = e.blocks();
            same_reads(ctx, blocks)?;
            let mut seen = SEEN.lock().unwrap();
            for (pos, destroy) in blocks.iter().zip(e.destroy()) {
                FOUND.lock().unwrap().push(*destroy != 0);
                let goes = second(*pos, *destroy != 0);
                *destroy = u8::from(goes);
                seen.push((*pos, goes));
            }
            Ok(())
        })?;
        Ok(Self)
    }
}

/// `blocks_at` answers as `block` for each of `blocks`, one twice, and places outside.
fn same_reads(ctx: &Ctx<'_>, blocks: &[BlockPos]) -> soulshale_plugin::Result<()> {
    let Owner::World(world) = ctx.owner()? else {
        panic!("an explosion outside a world");
    };
    let world = ctx.world(world);
    let near = blocks[0];
    let mut asked = blocks.to_vec();
    asked.extend([
        near,
        BlockPos { y: 5000, ..near },
        BlockPos { y: -900, ..near },
    ]);
    asked.extend([1_000_000, i32::MIN, i32::MAX].map(|x| BlockPos { x, ..near }));
    let states = world.blocks_at(&asked)?;
    assert_eq!(states.len(), asked.len());
    let mut missing = 0;
    for (pos, state) in asked.iter().zip(states) {
        match world.block(*pos) {
            Ok(single) => assert_eq!(state, single, "{pos:?}"),
            Err(e) => {
                assert_eq!(e.code(), ErrorCode::NotLoaded);
                assert_eq!(state, BlockState::NONE, "{pos:?}");
                missing += 1;
            }
        }
    }
    assert_eq!(missing, 3);
    let limit = abi::worlds::query_limits::MAX_STATES_AT as usize;
    assert!(world.blocks_at(&vec![near; limit]).is_ok());
    let error = world.blocks_at(&vec![near; limit + 1]).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Limit);
    Ok(())
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Keeper>>()
}

#[test]
fn blocks_two_handlers_keep_stay_and_the_others_drop_once() {
    if !own_process::is_own(
        module_path!(),
        "blocks_two_handlers_keep_stay_and_the_others_drop_once",
    ) {
        return;
    }
    let (dir, mut server) = start("kept-explosion-blocks", "");
    // The test server has no loot tables of its own.
    let pack = dir.join("drops");
    let tables = pack.join("data/minecraft/loot_table/blocks");
    fs::create_dir_all(&tables).unwrap();
    let table = r#"{"type":"minecraft:block","pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:dirt"}]}]}"#;
    fs::write(tables.join("dirt.json"), table).unwrap();
    let loot = soulshale_gamedata::loot::LootTables::load(&[pack]);
    let game = soulshale_gamedata::GameData {
        loot: Arc::new(loot),
        ..Default::default()
    };
    let player = 0x53;
    let _inbound = server.join_unread("Watcher", player, None, 2);
    server.step_until_held(WorldId(0), player);
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"keeper\"\nname = \"keeper\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"keeper\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    let enabled = host.enable_linked("keeper", &mut lent::LentWorlds::new(&mut server));
    assert_eq!(enabled, soulshale_plugin_host::Switched::On { pack: false });
    drop(std::panic::take_hook());
    let mut worlds = lent::LentWorlds::new(&mut server);
    worlds.lend();
    let level = worlds.world(0).unwrap().level_mut();
    let id = level.entities.player_by_uuid(player).unwrap();
    let at = level.entities.store.get(id).unwrap().pos();
    // In the air, across the corner of four chunks.
    let corner = |v: f64| soulshale_base::math::floor(v / 16.0) * 16;
    let [x, y, z] = [corner(at.x), corner(at.y + 40.0) + 4, corner(at.z)];
    // Chests where the handlers keep one and leave the other, each with as many diamonds as a
    // power of two, so the sum tells which dropped and how often.
    let chests = [(x + 1, 1), (x + 4, 2), (x + 2, 4), (x - 3, 8), (x - 4, 16)];
    let dirt = soulshale_data::block::ids::DIRT.default_state();
    let update = soulshale_game::level::update::CLIENTS;
    for bx in x - 4..x + 5 {
        for (by, bz) in (y - 4..y + 5).flat_map(|by| (z - 4..z + 5).map(move |bz| (by, bz))) {
            level.set_block(soulshale_base::BlockPos::new(bx, by, bz), dirt, update);
        }
    }
    drop(worlds);
    for (bx, count) in chests {
        let items = format!("{{Items:[{{Slot:0b,id:\"minecraft:diamond\",count:{count}}}]}}");
        let by = y - 1;
        server.run_console_command(&format!("setblock {bx} {by} {z} minecraft:chest{items}"));
    }
    server.step_once();
    let mut worlds = lent::LentWorlds::new(&mut server);
    worlds.lend();
    let level = worlds.world(0).unwrap().level_mut();
    let center = soulshale_base::Vec3::new(f64::from(x), f64::from(y), f64::from(z));
    let destroy = soulshale_gamedata::explosion::BlockInteraction::Destroy;
    level.set_game_data(Some(Arc::new(game)));
    level.explode(None, None, center, 7.0, destroy);
    level.finish_explosion();
    drop(worlds);
    let seen = std::mem::take(&mut *SEEN.lock().unwrap());
    let found = std::mem::take(&mut *FOUND.lock().unwrap());
    let firsts: Vec<bool> = seen.iter().map(|(pos, _)| first(*pos)).collect();
    assert_eq!(
        found, firsts,
        "the second handler sees what the first decided"
    );
    assert!(seen.len() > 300, "{}", seen.len());
    on(&mut server, WorldId(0), |w| {
        use soulshale_data::{block::ids, item::ids as items};
        let level = w.level_mut();
        let (mut dirt, mut diamonds) = (0, 0);
        for &(pos, goes) in &seen {
            let state = level.block(soulshale_base::BlockPos::new(pos.x, pos.y, pos.z));
            assert_eq!(state.is_air(), goes, "{pos:?}");
            let chest = chests
                .iter()
                .find(|c| (c.0, y - 1, z) == (pos.x, pos.y, pos.z));
            match chest {
                Some((_, count)) if goes => diamonds += count,
                None if goes => dirt += 1,
                Some(_) => assert_eq!(state.block(), ids::CHEST),
                None => assert_eq!(state.block(), ids::DIRT),
            }
        }
        assert!(dirt > 100, "{dirt}");
        assert_eq!(diamonds, 1 + 8);
        let dropped = |item: soulshale_data::item::ItemId| -> i32 {
            let entities = &level.entities;
            let items = entities.store.ids().filter_map(|id| entities.item(id));
            items
                .filter(|d| d.stack.item == item.0)
                .map(|d| d.stack.count)
                .sum()
        };
        let drops = [items::DIRT, items::DIAMOND].map(dropped);
        assert_eq!(drops, [dirt, diamonds]);
    });
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
