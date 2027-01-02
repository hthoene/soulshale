//! A handler of a player's teleport event loads the chunk the player goes to and reads it, as
//! on Paper: in the player's world and in another one.

use std::sync::Mutex;

use soulshale_plugin::prelude::*;
use soulshale_plugin::{abi, event};

use super::player_commands::with_plugin;
use super::travel::on;
use super::*;

/// Whether the chunk was loaded before the handler's load, whether it is after it, and the
/// blocks of [`HEIGHTS`] there.
type Look = (bool, bool, Vec<u32>);

/// What the handler got for each teleport.
static SEEN: Mutex<Vec<Result<Look>>> = Mutex::new(Vec::new());

/// The blocks it reads: a part of every world that has some.
const HEIGHTS: std::ops::Range<i32> = -64..128;

struct Looker;

impl Plugin for Looker {
    fn load(load: &mut Load<Self>) -> Result<Self> {
        load.on::<event::PlayerTeleport>().handle(|_, ctx, e| {
            let to = e.to();
            let world = ctx.world(to.world);
            let at = soulshale_base::BlockPos::containing(to.pos.x, to.pos.y, to.pos.z);
            let chunk = at.chunk();
            let look = || {
                let before = world.is_chunk_loaded(chunk.x, chunk.z)?;
                world.load_chunk(chunk.x, chunk.z)?;
                let after = world.is_chunk_loaded(chunk.x, chunk.z)?;
                let column = HEIGHTS.map(|y| {
                    let pos = BlockPos {
                        x: at.x,
                        y,
                        z: at.z,
                    };
                    world.block(pos).map(|b| b.0)
                });
                Ok((before, after, column.collect::<Result<_>>()?))
            };
            SEEN.lock().expect("seen").push(look());
            Ok(())
        })?;
        Ok(Self)
    }
}

extern "C" fn entry() -> *const abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Looker>>()
}

#[test]
fn a_teleport_handler_loads_the_destination() {
    let (dir, mut server, _inbound) = with_plugin("chunks-in-events", "looker", entry);
    for (world, x, command) in [
        (0, 3000, "tp Customer 3000 100 8"),
        (
            1,
            2000,
            "execute in minecraft:the_nether run tp Customer 2000 100 8",
        ),
    ] {
        server.run_console_command(command);
        let seen = std::mem::take(&mut *SEEN.lock().expect("seen"));
        let seen: Vec<_> = seen.into_iter().map(|s| s.expect(command)).collect();
        let column: Vec<_> = on(&mut server, WorldId(world), |w| {
            let at = |y| soulshale_base::BlockPos::new(x, y, 8);
            let level = w.level_mut();
            HEIGHTS
                .map(|y| u32::from(level.block_loading(at(y)).0))
                .collect()
        });
        assert!(column.iter().any(|&b| b != 0), "{command}: blocks to read");
        assert_eq!(seen, [(false, true, column)], "{command}");
    }
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
