//! A plugin kills a player in the damage event of another entity's tick: as on Paper the player is
//! dead when the call returns, so its items are dropped once and what the plugin reads, takes or
//! writes afterwards is the inventory after the death.

use std::sync::Mutex;

use soulshale_abi::BlockPos;
use soulshale_data::item::ids::{DIAMOND, EMERALD};
use soulshale_plugin::{
    BlockState, Concurrent, ConcurrentPlugin, Ctx, Damage, ItemStack, Load, Owner, event, raw,
    scheduler,
};

use super::*;
use soulshale_game::level::BlockEntity;

const PLAYER: u128 = 0x2925;
const PIG: u128 = 0x2926;
const CHEST: BlockPos = BlockPos { x: 8, y: 80, z: 8 };
const SLOT: &str = "container.1";

type Handler = fn(&Ctx<'_>, WorldHandle) -> soulshale_plugin::Result<()>;

/// What the pig's next damage event does.
static HANDLER: Mutex<Option<Handler>> = Mutex::new(None);

struct Killer;

impl ConcurrentPlugin for Killer {
    fn load(load: &mut Load<Self, Concurrent>) -> soulshale_plugin::Result<Self> {
        load.on::<event::EntityDamage>()
            .nested()
            .handle(|_, ctx, event| {
                if event.entity().to_u128() != PIG {
                    return Ok(());
                }
                let handler = HANDLER.lock().unwrap().take();
                match (handler, ctx.owner()?) {
                    (Some(handler), Owner::World(world)) => handler(ctx, world),
                    _ => Ok(()),
                }
            })?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Killer>>()
}

fn die(ctx: &Ctx<'_>) -> soulshale_plugin::Result<()> {
    ctx.entity(Uuid::from_u128(PLAYER)).set_health(0.0)
}

fn hurt(ctx: &Ctx<'_>) -> soulshale_plugin::Result<()> {
    let player = ctx.entity(Uuid::from_u128(PLAYER));
    assert!(player.damage(1000.0, &Damage::generic())?);
    Ok(())
}

fn write(ctx: &Ctx<'_>, item: &str, count: u32) -> soulshale_plugin::Result<()> {
    let stack = match item {
        "" => ItemStack::from_handle(soulshale_abi::item_stack::EMPTY),
        item => ItemStack::of(item, count)?,
    };
    let player = ctx.entity(Uuid::from_u128(PLAYER));
    player.set_slot(SLOT, &stack)
}

/// Puts a copy of what the plugin finds in the player's slot into the chest.
fn copy(ctx: &Ctx<'_>, world: WorldHandle) -> soulshale_plugin::Result<()> {
    let stack = ctx.entity(Uuid::from_u128(PLAYER)).slot(SLOT)?;
    let chest = ctx.world(world).block_entity_at(CHEST);
    chest.set_contents(0, &[stack])
}

/// The diamonds and emeralds on the ground, in the chest and on the player.
fn count(level: &soulshale_game::level::Level) -> [[i32; 3]; 2] {
    let ents = &level.entities;
    let player = ents.player_by_uuid(PLAYER).and_then(|id| ents.player(id));
    let pos = soulshale_base::BlockPos::new(CHEST.x, CHEST.y, CHEST.z);
    let Some(BlockEntity::Container(chest)) = level.block_entity(pos) else {
        panic!("the chest stays");
    };
    [DIAMOND, EMERALD].map(|kind| {
        let of = |s: &soulshale_game::item::ItemStack| if s.item == kind.0 { s.count } else { 0 };
        let ground = ents.store.ids().filter_map(|id| ents.item(id));
        [
            ground.map(|d| of(&d.stack)).sum(),
            chest.items.iter().map(of).sum(),
            player.map_or(0, |p| p.inventory.items.iter().map(of).sum()),
        ]
    })
}

/// The handler, then where the ten diamonds and the emeralds are after the step.
const CASES: [(&str, Handler, [[i32; 3]; 2]); 6] = [
    (
        "copied",
        |ctx, world| {
            die(ctx)?;
            copy(ctx, world)
        },
        [[10, 0, 0], [0; 3]],
    ),
    (
        "cleared",
        |ctx, _| {
            die(ctx)?;
            write(ctx, "", 0)
        },
        [[10, 0, 0], [0; 3]],
    ),
    (
        "replaced",
        |ctx, _| {
            die(ctx)?;
            write(ctx, "minecraft:emerald", 5)
        },
        [[10, 0, 0], [0, 0, 5]],
    ),
    (
        "moved before the death",
        |ctx, world| {
            copy(ctx, world)?;
            write(ctx, "", 0)?;
            die(ctx)
        },
        [[0, 10, 0], [0; 3]],
    ),
    (
        "copied after damage",
        |ctx, world| {
            hurt(ctx)?;
            copy(ctx, world)
        },
        [[10, 0, 0], [0; 3]],
    ),
    (
        "cleared after damage",
        |ctx, _| {
            hurt(ctx)?;
            write(ctx, "", 0)
        },
        [[10, 0, 0], [0; 3]],
    ),
];

#[test]
fn a_player_killed_in_another_entitys_damage_drops_its_items_once() {
    if !own_process::is_own(
        module_path!(),
        "a_player_killed_in_another_entitys_damage_drops_its_items_once",
    ) {
        return;
    }
    let (dir, mut server) = start("deaths-in-events", "");
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"killer\"\nname = \"killer\"\nversion = \"1.0.0\"\napi = \"1.0\"\nlibrary = \"killer\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    let on = host.enable_linked("killer", &mut lent::LentWorlds::new(&mut server));
    assert_eq!(on, soulshale_plugin_host::Switched::On { pack: false });
    drop(std::panic::take_hook());
    let world = handle(&server.services(), WorldId(0));
    let _inbound = server.join_unread("Victim", PLAYER, None, 2);
    server.step_until_held(WorldId(0), PLAYER);
    for (case, handler, want) in CASES {
        scheduler::run_on(Owner::World(world), 0, move |ctx| {
            raw::chunks::set_ticket(ctx, world, 0, 0, true)?;
            raw::chunks::load(ctx, world, 0, 0)?;
            let chest = u32::from(soulshale_data::block::ids::CHEST.default_state().0);
            let here = ctx.world(world);
            here.set_block_quietly(CHEST, BlockState(chest))?;
            write(ctx, "minecraft:diamond", 10)
        })
        .unwrap();
        server.step_once();
        travel::on(&mut server, WorldId(0), |w| {
            let level = w.level_mut();
            let id = level.entities.player_by_uuid(PLAYER).unwrap();
            let at = level.entities.store.get(id).unwrap().pos();
            let player = level.entities.player_mut(id).unwrap();
            player.connection.movement.start_changing_dimension(false);
            player.connection.movement.clear_changing_dimension();
            player.connection.movement.mark_client_loaded();
            player.survival.health = 20.0;
            player.survival.damage_cooldown = 0;
            player.survival.abilities.invulnerable = false;
            let pig = format!(
                "{{id:\"minecraft:pig\",NoAI:1b,NoGravity:1b,Fire:200s,Pos:[{}d,{}d,{}d]}}",
                at.x,
                at.y + 20.0,
                at.z
            );
            let pig = soulshale_nbt::snbt::parse_compound(&pig).unwrap();
            assert!(level.load_entity(pig.with("UUID", soulshale_nbt::Tag::uuid(PIG))));
        });
        *HANDLER.lock().unwrap() = Some(handler);
        let deadline = Instant::now() + WAIT;
        while HANDLER.lock().unwrap().is_some() {
            assert!(Instant::now() < deadline, "{case}: the pig burns");
            server.step_once();
        }
        server.step_once();
        travel::on(&mut server, WorldId(0), |w| {
            let level = w.level_mut();
            let id = level.entities.player_by_uuid(PLAYER).unwrap();
            let player = level.entities.player(id).unwrap();
            assert!(player.survival.is_dead_or_dying(), "{case}");
            assert_eq!(count(level), want, "{case}");
            let player = level.entities.player_mut(id).unwrap();
            player
                .inventory
                .items
                .fill(soulshale_game::item::ItemStack::EMPTY);
            // What a case left in the chest falls out here, not in the next case.
            let chest = soulshale_base::BlockPos::new(CHEST.x, CHEST.y, CHEST.z);
            level.set_block_and_update(chest, soulshale_data::block::BlockState::AIR);
            let ids: Vec<_> = level.entities.store.ids().collect();
            for id in ids {
                if level.entities.item(id).is_some() || level.entities.mob(id).is_some() {
                    level.entities.remove_by_plugin(id);
                }
            }
        });
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
