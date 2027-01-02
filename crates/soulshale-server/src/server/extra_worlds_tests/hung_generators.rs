//! A stop while an entity waits for the chunks behind its portal and the generator of that world
//! never returns: the server ends, and the entity is saved once, where it came from.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

use soulshale_base::ChunkPos;
use soulshale_chunk::slots::{
    ChunkGenerator, ChunkGeneratorProvider, ChunkStatus, FlatGenerator, Neighbours, ProtoChunk,
    WorldInfo,
};
use soulshale_data::entity::ids::CHEST_MINECART;
use soulshale_plugin_host::GlobalWorlds as _;

use super::held_stops::{copied, manifest, stuck};
use super::refused_portals::{diamonds, found, portal, step_until};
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

/// The server's own generator, but for the Nether.
struct Hung(Box<dyn ChunkGeneratorProvider>);

impl ChunkGeneratorProvider for Hung {
    fn create(&self, world: &WorldInfo) -> Result<Arc<dyn ChunkGenerator>, String> {
        if world.dimension == "minecraft:the_nether" {
            return Ok(Arc::new(Never(FlatGenerator::classic(world))));
        }
        self.0.create(world)
    }
}

/// No step ends once [`HANGS`]: the start searches the spawn before.
struct Never(FlatGenerator);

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
        while HANGS.load(Ordering::Relaxed) {
            std::thread::park();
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
