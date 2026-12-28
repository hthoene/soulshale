//! What keeps chunks of a world loaded (`chunks.holds`), as a plugin reads it.

use std::sync::Mutex;

use soulshale_game::level::{PortalTicket, SavedTickets};
use soulshale_plugin::abi::chunks::chunk_hold;
use soulshale_plugin::area::{Area, AreaChunks, AreaCopy};
use soulshale_plugin::chunk::{ChunkRead, ChunkSections};
use soulshale_plugin::{
    Concurrent, ConcurrentPlugin, ErrorCode, HeldChunks, Load, Owner, World, raw, scheduler,
};

use super::super::travel::on;
use super::super::*;
use super::step_until;

struct Holder;

impl ConcurrentPlugin for Holder {
    fn load(_: &mut Load<Self, Concurrent>) -> soulshale_plugin::Result<Self> {
        Ok(Self)
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsConcurrent<Holder>>()
}

static HOLDS: Mutex<Option<Vec<HeldChunks>>> = Mutex::new(None);

/// Runs `f` in a task of the plugin on `world`, then reads what holds chunks of it: kind, plugin
/// and count.
fn holds_after(
    server: &mut Server,
    world: World,
    f: impl FnOnce(&soulshale_plugin::Ctx<'_>) + Send + 'static,
) -> Vec<(u32, Option<String>, u64)> {
    let read = move |ctx: &soulshale_plugin::Ctx<'_>| {
        f(ctx);
        *HOLDS.lock().unwrap() = Some(ctx.world(world.0).chunk_holds()?);
        Ok(())
    };
    scheduler::run_on(Owner::World(world.0), 0, read).unwrap();
    let mut held = None;
    step_until(server, "the task runs", |_| {
        held = HOLDS.lock().unwrap().take();
        held.is_some()
    });
    let held = held.into_iter().flatten();
    held.map(|h| (h.kind, h.plugin, h.chunks)).collect()
}

/// What `load_area` gave: the block at 0, 64, 0 of each chunk, or the error.
type Copied = Result<Vec<u32>, ErrorCode>;

/// Loads the chunks as an area: what its function got, and how many chunks the plugin held then.
fn load_area(server: &mut Server, world: World, chunks: AreaChunks, generate: bool) -> Copied {
    let (out, got) = std::sync::mpsc::channel();
    let copied = world.load_area(chunks, AreaCopy::new(), generate, move |area| {
        let read = |area: Area| {
            let mut buf = ChunkSections::new();
            let mut block = |(x, z)| {
                area.read_chunk(x, z, [4], ChunkRead::new(), &mut buf)?;
                let state = buf.get(4).and_then(|section| section.block(0));
                Ok(state.expect("a block").0)
            };
            let blocks: soulshale_plugin::Result<Vec<u32>> =
                chunks.iter().map(&mut block).collect();
            blocks
        };
        out.send(area.and_then(read).map_err(|e| e.code())).unwrap();
        Ok(())
    });
    copied.map_err(|e| e.code())?;
    let mut answer = None;
    step_until(server, "the chunks are copied", |_| {
        answer = got.try_recv().ok();
        answer.is_some()
    });
    answer.unwrap()
}

/// `World::load_area` with chunks that are not loaded: all of them in one copy, and no hold is
/// left, whatever becomes of it. The plugin has one hold before.
fn copies_of_held_chunks(server: &mut Server, world: World) {
    let held = |server: &mut Server| {
        let holds = holds_after(server, world, |_| ());
        let own = holds.iter().find(|(kind, ..)| *kind == chunk_hold::PLUGIN);
        own.map(|(.., chunks)| *chunks)
    };
    let chunks = AreaChunks {
        x: 100,
        z: -3,
        width: 5,
        depth: 4,
    };
    let missing = load_area(server, world, chunks, false);
    assert_eq!(missing, Err(ErrorCode::NotLoaded), "never generated");
    assert_eq!(held(server), Some(1));

    // Each of the chunks gets a block of its own before they unload.
    assert_eq!(load_area(server, world, chunks, true), Ok(vec![0; 20]));
    let states: Vec<u32> = (0..20).map(|i| 1 + i).collect();
    let write: Vec<_> = chunks.iter().zip(states.clone()).collect();
    holds_after(server, world, move |ctx| {
        for ((x, z), state) in write {
            let pos = soulshale_plugin::BlockPos {
                x: x * 16,
                y: 64,
                z: z * 16,
            };
            ctx.world(world.0).load_chunk(x, z).unwrap();
            raw::blocks::set(ctx, world.0, pos, state, 0).unwrap();
        }
    });
    let id = WorldId(u16::try_from(world.0.index).unwrap());
    step_until(server, "they unload", |server| {
        on(server, id, move |w| {
            let gone = |(x, z)| {
                w.level()
                    .chunks
                    .chunk(soulshale_base::ChunkPos::new(x, z))
                    .is_none()
            };
            chunks.iter().all(gone)
        })
    });
    assert_eq!(load_area(server, world, chunks, false), Ok(states));
    assert_eq!(held(server), Some(1));

    let large = AreaChunks {
        width: 21,
        depth: 20,
        ..chunks
    };
    assert_eq!(
        load_area(server, world, large, false),
        Err(ErrorCode::Limit)
    );
    // One of the last chunks is outside the world: the holds before it end.
    let outside = AreaChunks {
        x: 1_874_998,
        ..chunks
    };
    assert_eq!(
        load_area(server, world, outside, false),
        Err(ErrorCode::InvalidArgument)
    );
    // Requests that were open are counted until they end, by then without their hold.
    for _ in 0..200 {
        if held(server) == Some(1) {
            return;
        }
        soulshale_platform::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("holds are left: {:?}", held(server));
}

/// `WorldMut::relight_chunks`: refused lists change nothing, and wrong light of a loaded chunk is
/// computed anew. The plugin holds the chunk 0, 0.
fn relit_chunks(server: &mut Server, world: World) {
    let id = WorldId(u16::try_from(world.0.index).unwrap());
    let pos = soulshale_base::ChunkPos::new(0, 0);
    let light = move |server: &mut Server| {
        on(server, id, move |w| {
            let chunk = w.level().chunks.chunk(pos).unwrap();
            chunk.chunk.light().clone()
        })
    };
    let before = light(server);
    on(server, id, move |w| {
        let spoiled = w.level_mut().chunks.modify_chunk(pos, |chunk| {
            let dark = soulshale_chunk::light::LightNibbles::Uniform(3);
            chunk.chunk.light_mut().sky_mut().fill(dark.clone());
            chunk.chunk.light_mut().block_mut().fill(dark);
        });
        assert!(spoiled.is_some());
    });
    let ask = |server: &mut Server, chunks: Vec<(i32, i32)>| {
        let (out, answer) = std::sync::mpsc::channel();
        holds_after(server, world, move |ctx| {
            let answer = ctx.world(world.0).relight_chunks(&chunks);
            out.send(answer.map_err(|e| e.code())).unwrap();
        });
        answer.try_recv().unwrap()
    };
    let unloaded = ask(server, vec![(0, 0), (999, 999)]);
    assert_eq!(unloaded, Err(ErrorCode::NotLoaded));
    let outside = ask(server, vec![(1_875_000, 0)]);
    assert_eq!(outside, Err(ErrorCode::InvalidArgument));
    let many = ask(server, (0..1025).map(|x| (x, 0)).collect());
    assert_eq!(many, Err(ErrorCode::Limit));
    assert_ne!(light(server), before);
    assert_eq!(ask(server, vec![(0, 0)]), Ok(()));
    step_until(server, "the light is right again", |server| {
        light(server) == before
    });
}

#[test]
fn plugins_read_what_keeps_a_world_loaded() {
    let name = "plugins_read_what_keeps_a_world_loaded";
    if !own_process::is_own(module_path!(), name) {
        return;
    }
    let toml = "[performance.chunks]\nunload-delay = 1\n\n\
                [extra-worlds.held]\ngenerator = \"void\"\n";
    let (dir, mut server) = start("chunk-holds", toml);
    server.set_pause_when_empty(0);
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"holder\"\nname = \"holder\"\nversion = \"1.0.0\"\napi = \"1.0\"\n\
                    library = \"holder\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    host.enable_linked("holder", &mut lent::LentWorlds::new(&mut server));
    drop(std::panic::take_hook());
    server.step_once();
    let world = World::find("minecraft:held").unwrap();
    let id = WorldId(u16::try_from(world.0.index).unwrap());
    let loaded = |server: &mut Server| {
        on(server, id, |w| {
            (w.level().chunks.full(), w.level().chunks.sync_loads())
        })
    };
    step_until(&mut server, "empty at first", |server| {
        loaded(server).0 == 0
    });
    let before = loaded(&mut server);
    assert_eq!(holds_after(&mut server, world, |_| ()), []);
    assert_eq!(loaded(&mut server), before, "the question loads nothing");

    // Two tickets, and a hold on one of the same chunks: each chunk once.
    let hold = world.hold_chunk(0, 0, true, |_| Ok(())).unwrap();
    let plugin = |chunks| (chunk_hold::PLUGIN, Some("holder".to_owned()), chunks);
    let ticket = move |x, held| {
        move |ctx: &soulshale_plugin::Ctx<'_>| {
            raw::chunks::set_ticket(ctx, world.0, x, 0, held).unwrap();
        }
    };
    holds_after(&mut server, world, ticket(0, true));
    assert_eq!(
        holds_after(&mut server, world, ticket(9, true)),
        [plugin(2)]
    );
    holds_after(&mut server, world, ticket(0, false));
    assert_eq!(
        holds_after(&mut server, world, ticket(9, false)),
        [plugin(1)],
        "the hold is left"
    );
    relit_chunks(&mut server, world);

    // Forced, kept and a portal, in the order of the kinds.
    on(&mut server, id, |w| {
        w.restore_tickets(SavedTickets {
            portal: vec![PortalTicket {
                pos: soulshale_base::ChunkPos::new(30, 0),
                level: 30,
                ticks_left: 1_000_000,
            }],
            kept: Vec::new(),
        });
    });
    let all = holds_after(&mut server, world, move |ctx| {
        let world = ctx.world(world.0);
        for x in 40..43 {
            world.set_force_loaded(x, 0, true).unwrap();
        }
        world.keep_chunk_loaded(50, 0, 1_000_000).unwrap();
    });
    let others = [
        (chunk_hold::FORCED, None, 3),
        plugin(1),
        (chunk_hold::KEPT, None, 1),
        (chunk_hold::TRAVEL, None, 1),
    ];
    assert_eq!(all, others);

    copies_of_held_chunks(&mut server, world);

    drop(hold);
    let left = holds_after(&mut server, world, move |ctx| {
        let world = ctx.world(world.0);
        for x in 40..43 {
            world.set_force_loaded(x, 0, false).unwrap();
        }
        world.keep_chunk_loaded(50, 0, 0).unwrap();
    });
    assert_eq!(left, [(chunk_hold::TRAVEL, None, 1)]);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
