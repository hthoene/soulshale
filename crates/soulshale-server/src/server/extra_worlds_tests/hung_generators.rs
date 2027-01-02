//! An entity waits for the chunks behind its portal and the generator of that world never returns:
//! a stop ends, save points go on, and the entity is saved once, where it came from. The other
//! worlds go on loading chunks.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use soulshale_base::ChunkPos;
use soulshale_block::StateExt;
use soulshale_chunk::slots::{
    ChunkGenerator, ChunkGeneratorProvider, ChunkStatus, FlatGenerator, Neighbours, ProtoChunk,
    WorldInfo,
};
use soulshale_data::block::ids::GLASS;
use soulshale_data::entity::ids::CHEST_MINECART;
use soulshale_plugin_host::GlobalWorlds as _;
use soulshale_world::chunks::FULL_LEVEL;

use super::held_stops::{
    GLASS_AT, PLAYER, copied, manifest, on_overworld, play, saved_diamonds, saved_level, stuck,
};
use super::refused_portals::{diamonds, found, portal, step_until};
use super::travel::on;
use super::unload_transfers::killed;
use super::*;
use crate::server::builder::GeneratorWrap;

const NETHER: WorldId = WorldId(1);
const LOBBY: &str = "[performance.tick]\nparallel-dimensions = true\n\
                     [extra-worlds.lobby]\ngenerator = \"void\"\n";
const CART: u128 = 0x3125;
/// How long the stop may take, below the time a test may take.
const SOON: Duration = Duration::from_secs(60);
/// Far from the spawn chunks.
const FAR: i32 = 4008;

static HANGS: AtomicBool = AtomicBool::new(false);
/// The End's generator works although [`HANGS`].
static END_WORKS: AtomicBool = AtomicBool::new(false);

/// The server's own generator, but for the Nether and the End.
struct Hung(Box<dyn ChunkGeneratorProvider>);

impl ChunkGeneratorProvider for Hung {
    fn create(&self, world: &WorldInfo) -> Result<Arc<dyn ChunkGenerator>, String> {
        if ["minecraft:the_nether", "minecraft:the_end"].contains(&&*world.dimension) {
            let end = world.dimension == *"minecraft:the_end";
            return Ok(Arc::new(Never(FlatGenerator::classic(world), end)));
        }
        self.0.create(world)
    }
}

/// No step ends once [`HANGS`]: the start searches the spawn before.
struct Never(FlatGenerator, bool);

impl ChunkGenerator for Never {
    fn new_chunk(&self, pos: ChunkPos) -> ProtoChunk {
        self.0.new_chunk(pos)
    }

    fn generate(
        &self,
        status: ChunkStatus,
        targets: &mut [ProtoChunk],
        neighbours: &mut Neighbours<'_>,
    ) {
        while HANGS.load(Ordering::Relaxed) && !(self.1 && END_WORKS.load(Ordering::Relaxed)) {
            soulshale_platform::thread::sleep(Duration::from_millis(5));
        }
        self.0.generate(status, targets, neighbours);
    }

    fn runs_plugin_code(&self) -> bool {
        true
    }
}

/// `stuck_plugin`: a plugin whose `disable` never returns holds up the stop, too, so another
/// thread saves the worlds and ends the process.
fn stops(name: &str, stuck_plugin: bool) {
    let dir = new_dir(name);
    let (end, ended) = mpsc::channel();
    let folder = dir.clone();
    // Stays in the stop until the test's process ends, if that hangs.
    let thread = soulshale_platform::thread::named("Server thread".to_owned());
    thread
        .spawn(move || {
            write_config(&folder, LOBBY);
            let mut server = start_with(&folder, false, |b| {
                b.wrap_generator = Some(GeneratorWrap(Box::new(|slot| Box::new(Hung(slot)))));
            })
            .expect("the server starts");
            server.set_pause_when_empty(0);
            if stuck_plugin {
                let host = server.global.plugin.plugins.clone();
                host.load_linked(&manifest("stuck"), stuck::<false>)
                    .expect("the plugin loads");
                host.enable_linked("stuck", &mut lent::LentWorlds::new(&mut server));
                drop(std::panic::take_hook());
            }
            let dims = server.global.world.dimensions.clone();
            portal(&mut server, dims.world("minecraft:lobby").unwrap(), FAR);
            server.run_console_command(&format!(
                "execute in minecraft:lobby run summon chest_minecart {FAR} 200 8.5 \
                 {{UUID:[I;0,0,0,{CART}],NoGravity:1b,\
                 Items:[{{Slot:3b,id:\"minecraft:diamond\",count:9}}]}}"
            ));
            HANGS.store(true, Ordering::Relaxed);
            let waits = step_until(&mut server, |server| {
                let mut worlds = lent::LentWorlds::new(server);
                worlds.lend();
                worlds.travelling(CART)
            });
            assert!(waits, "the cart waits for the Nether");
            let exit = end.clone();
            server.end_with(move |code| exit.send(code == 0).unwrap());
            end.send(server.shutdown_keeping(false).1).unwrap();
        })
        .expect("the server's thread starts");
    let saved = ended.recv_timeout(SOON).expect("the stop ends");
    assert!(saved, "everything is saved");

    let again = copied(&dir);
    let mut server = start_in(&again, LOBBY);
    let lobby = server.global.world.dimensions.world("minecraft:lobby");
    let lobby = lobby.unwrap();
    let back = step_until(&mut server, |server| {
        !found(server, lobby, CHEST_MINECART).is_empty()
    });
    assert!(back, "the cart is saved where it came from");
    assert!(diamonds(&mut server, lobby, CHEST_MINECART, "Items", 9));
    assert_eq!(found(&mut server, NETHER, CHEST_MINECART).len(), 0);
    server.shutdown();
    let _ = fs::remove_dir_all(&again);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_stop_sends_an_entity_back_when_the_generator_of_its_destination_hangs() {
    let name = "a_stop_sends_an_entity_back_when_the_generator_of_its_destination_hangs";
    if own_process::is_own(module_path!(), name) {
        stops("hung-generator", false);
    }
}

#[test]
fn a_stop_held_up_by_a_plugin_sends_the_entity_back_too() {
    let name = "a_stop_held_up_by_a_plugin_sends_the_entity_back_too";
    if own_process::is_own(module_path!(), name) {
        stops("hung-generator-held", true);
    }
}

/// `save-all flush` and an autosave end while the cart waits for the End; after a kill the worlds
/// are as they were at the save. The cart arrives once the generator goes on. `many`: steps that
/// do not return hold every thread for chunk work, too.
fn saves(name: &str, many: bool) {
    let dir = new_dir(name);
    write_config(&dir, LOBBY);
    let mut server = start_with(&dir, false, |b| {
        b.wrap_generator = Some(GeneratorWrap(Box::new(|slot| Box::new(Hung(slot)))));
    })
    .expect("the server starts");
    server.set_pause_when_empty(0);
    let dims = server.global.world.dimensions.clone();
    let lobby = dims.world("minecraft:lobby").unwrap();
    let end = dims.world("minecraft:the_end").unwrap();
    play(&mut server);
    HANGS.store(true, Ordering::Relaxed);
    if many {
        // Not by a command, which would wait for the chunks.
        on(&mut server, NETHER, |w| {
            (w.level_mut().chunks).add_ticket(ChunkPos::new(8, 8), FULL_LEVEL - 8);
        });
    }
    server.run_console_command("execute in minecraft:lobby run forceload add 8 8");
    for _ in 0..40 {
        server.step_once();
        soulshale_platform::thread::sleep(Duration::from_millis(20));
    }
    for line in [
        "fill 7 200 7 9 200 9 end_portal".to_owned(),
        format!(
            "summon chest_minecart 8 200 8 {{UUID:[I;0,0,0,{CART}],NoGravity:1b,\
             Items:[{{Slot:3b,id:\"minecraft:diamond\",count:9}}]}}"
        ),
    ] {
        server.run_console_command(&format!("execute in minecraft:lobby run {line}"));
    }
    let waits = step_until(&mut server, |server| {
        let mut worlds = lent::LentWorlds::new(server);
        worlds.lend();
        worlds.travelling(CART)
    });
    assert!(waits, "the cart waits for the End");
    for flush in [true, false] {
        on_overworld(&mut server, |world| {
            let at = GLASS_AT.offset(i32::from(flush), 0, 0);
            world.level_mut().set_block(at, GLASS.default_state(), 2);
        });
        let (tell, told) = mpsc::channel();
        let then = Box::new(move |saved: Result<(), _>| tell.send(saved.is_ok()).unwrap());
        server.save_everything(flush, flush, Some(then));
        let mut saved = None;
        step_until(&mut server, |_| {
            soulshale_platform::thread::sleep(Duration::from_millis(5));
            saved = told.try_recv().ok();
            saved.is_some()
        });
        assert_eq!(saved, Some(true), "flush {flush}: saved in time");
    }
    let image = killed(&dir, "image");

    // The generator was only slow: the cart leaves its world now, once.
    HANGS.store(false, Ordering::Relaxed);
    let arrived = step_until(&mut server, |server| {
        !found(server, end, CHEST_MINECART).is_empty()
    });
    assert!(arrived, "the cart goes on to the End");
    assert!(diamonds(&mut server, end, CHEST_MINECART, "Items", 9));
    assert_eq!(found(&mut server, lobby, CHEST_MINECART).len(), 0);
    server.shutdown();

    assert_eq!(saved_level(&image.join("world")), Some(7));
    assert!(saved_diamonds(&image.join("world")), "the player's items");
    let mut server = start_in(&image, LOBBY);
    let back = step_until(&mut server, |server| {
        !found(server, lobby, CHEST_MINECART).is_empty()
    });
    assert!(back, "the cart is saved where it came from");
    assert!(diamonds(&mut server, lobby, CHEST_MINECART, "Items", 9));
    assert_eq!(found(&mut server, end, CHEST_MINECART).len(), 0);
    let glass = on_overworld(&mut server, |world| {
        [0, 1].map(|x| world.level().block(GLASS_AT.offset(x, 0, 0)).is(GLASS))
    });
    assert_eq!(glass, [true; 2], "the other world's changes are saved");
    server.shutdown();
    let _ = fs::remove_dir_all(&image);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn save_points_go_on_while_an_entity_waits_for_a_generator_that_hangs() {
    let name = "save_points_go_on_while_an_entity_waits_for_a_generator_that_hangs";
    if own_process::is_own(module_path!(), name) {
        saves("hung-generator-saves", false);
    }
}

#[test]
fn save_points_go_on_while_every_worker_hangs_in_a_generator() {
    let name = "save_points_go_on_while_every_worker_hangs_in_a_generator";
    if own_process::is_own(module_path!(), name) {
        saves("hung-generator-workers", true);
    }
}

/// Steps that never return hold every thread for plugin code: a player still joins the overworld and
/// teleports into a world of the server's own generator and into one of a plugin's that works.
#[test]
fn other_worlds_load_chunks_while_every_worker_hangs_in_a_generator() {
    let name = "other_worlds_load_chunks_while_every_worker_hangs_in_a_generator";
    if !own_process::is_own(module_path!(), name) {
        return;
    }
    let dir = new_dir("hung-generator-others");
    write_config(&dir, LOBBY);
    let mut server = start_with(&dir, false, |b| {
        b.wrap_generator = Some(GeneratorWrap(Box::new(|slot| Box::new(Hung(slot)))));
    })
    .expect("the server starts");
    server.set_pause_when_empty(0);
    END_WORKS.store(true, Ordering::Relaxed);
    HANGS.store(true, Ordering::Relaxed);
    on(&mut server, NETHER, |w| {
        (w.level_mut().chunks).add_ticket(ChunkPos::new(8, 8), FULL_LEVEL - 8);
    });
    for _ in 0..40 {
        server.step_once();
        soulshale_platform::thread::sleep(Duration::from_millis(20));
    }
    play(&mut server);
    let dims = server.global.world.dimensions.clone();
    let arrived = ["minecraft:lobby", "minecraft:the_end"].map(|name| {
        let world = dims.world(name).unwrap();
        server.run_console_command(&format!("execute in {name} run tp Player {FAR} 200 {FAR}"));
        let deadline = Instant::now() + SOON / 2;
        loop {
            server.step_once();
            let there = on(&mut server, world, |w| {
                w.entities().player_by_uuid(PLAYER).is_some()
                    && w.level()
                        .chunks
                        .is_accessible(ChunkPos::new(FAR >> 4, FAR >> 4))
            });
            if there || Instant::now() > deadline {
                return there;
            }
        }
    });
    assert_eq!(arrived, [true; 2], "the player arrives");
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
