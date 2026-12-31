//! A teleport into another world and a block broken for a player happen after the plugin's call:
//! their events are the plugin's own all the same (`skip_own`).

use std::sync::atomic::{AtomicU32, Ordering};

use soulshale_abi::events::teleport_cause;
use soulshale_plugin::prelude::*;
use soulshale_plugin::{Action, abi, event};

use super::player_commands::{PLAYER, types, with_plugin};
use super::refused_portals::step_until;
use super::travel::on;
use super::*;

const NETHER: WorldId = WorldId(1);
const HOME: WorldId = WorldId(0);

/// The events the handlers got: the one with `skip_own`, the one without.
static SKIPS: AtomicU32 = AtomicU32::new(0);
static HEARS: AtomicU32 = AtomicU32::new(0);

struct Mover;

fn place(world: &str) -> Result<Location> {
    let world = soulshale_plugin::World::find(world)?.0;
    let pos = Vec3 {
        x: 8.5,
        y: 100.0,
        z: 8.5,
    };
    Ok(Location {
        world,
        pos,
        yaw: 0.0,
        pitch: 0.0,
    })
}

impl Plugin for Mover {
    fn load(load: &mut Load<Self>) -> Result<Self> {
        for (skip, count) in [(true, &SKIPS), (false, &HEARS)] {
            let on = load.on::<event::PlayerTeleport>();
            let on = if skip { on.skip_own() } else { on };
            on.handle(move |_, _, e| {
                if e.cause() == teleport_cause::PLUGIN {
                    count.fetch_add(1, Ordering::Relaxed);
                }
                Ok(())
            })?;
            let on = load.on::<event::BlockBreak>();
            let on = if skip { on.skip_own() } else { on };
            on.handle(move |_, _, _| {
                count.fetch_add(1, Ordering::Relaxed);
                Ok(())
            })?;
        }
        let player = Uuid::from_u128(PLAYER);
        load.command(Command::literal("away").executes(move |_, _, _| {
            Player::new(player).move_to(&place("minecraft:the_nether")?)?;
            Ok(1)
        }))?;
        load.command(Command::literal("sendpig").executes(move |_, ctx, _| {
            let vehicle = ctx.entity(player).vehicle()?.expect("a pig");
            let to = place("minecraft:overworld")?;
            ctx.entity(vehicle).move_to_world(&to, 0)?;
            Ok(1)
        }))?;
        load.command(Command::literal("dig").executes(move |_, ctx, _| {
            let pos = abi::BlockPos { x: 8, y: 99, z: 10 };
            let queued = ctx.entity(player).act(&Action::break_block().pos(pos))?;
            assert!(
                matches!(queued, soulshale_plugin::Value::Bool(true)),
                "a block to break"
            );
            Ok(1)
        }))?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Mover>>()
}

#[test]
fn events_that_come_later_are_the_plugins_own() {
    let (dir, mut server, inbound) = with_plugin("own-later-events", "mover", entry);
    let counts = || [&SKIPS, &HEARS].map(|c| c.swap(0, Ordering::Relaxed));
    let own = [0, 1];

    types(&mut server, &inbound, "away");
    server.step_until_held(NETHER, PLAYER);
    assert_eq!(counts(), own, "players.move_to");

    server.run_console_command("execute at Customer run summon pig ~ ~ ~ {NoAI:1b,NoGravity:1b}");
    server.run_console_command("ride Customer mount @e[type=pig,limit=1]");
    types(&mut server, &inbound, "sendpig");
    server.step_until_held(HOME, PLAYER);
    assert_eq!(counts(), own, "entities.move_to");

    let stone = |s: &mut Server| {
        s.run_console_command("setblock 8 99 10 stone");
        let pos = soulshale_base::BlockPos::new(8, 99, 10);
        on(s, HOME, |w| {
            (w.level().loaded_block(pos)).is_some_and(|block| !block.is_air())
        })
    };
    assert!(step_until(&mut server, stone), "a block to break");
    types(&mut server, &inbound, "dig");
    let heard = |_: &mut Server| HEARS.load(Ordering::Relaxed) > 0;
    assert!(step_until(&mut server, heard), "the block breaks");
    assert_eq!(counts(), own, "break_block");

    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
