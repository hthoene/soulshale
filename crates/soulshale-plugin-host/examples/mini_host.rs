//! A minimal server that hosts Soulshale plugins: one world, one player, no game.
//!
//! It shows what a server implements to run plugins through `soulshale-plugin-host`: the
//! `[global]` functions of the plugin API on a server type ([`api::Server`], here players and
//! broadcasts), the owner-bound ones on a world type ([`api::World`], here none), the few
//! services the host needs ([`ServerHost`]) and the calls of the host at its hook points (load,
//! enable, ticks, events, disable). Every function it leaves out answers `UNSUPPORTED`.
//!
//! ```text
//! cargo run -p soulshale-plugin-host --example mini_host -- <folder with plugins>
//! ```

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use soulshale_abi::{Status, Uuid, WorldHandle, status};
use soulshale_plugin_host::api::{self, Caller, Owned, Result, Subject};
use soulshale_plugin_host::{
    GlobalWorlds, PluginHost, ServerHost, Settings, Text, WorldCreator, WorldTask,
};

/// The one player.
const PLAYER: u128 = 0x0123_4567_89ab_cdef_0123_4567_89ab_cdef;
const NAME: &str = "Alex";

/// The server: the `[global]` functions and the host's services.
#[derive(Default)]
struct MiniServer {
    /// Work plugins queued for the world's owner.
    world_tasks: Mutex<Vec<WorldTask>>,
}

impl api::PlayersGlobal for MiniServer {
    fn online(&self, _: &Caller<'_>, out: &mut dyn FnMut(&Uuid)) -> Result<()> {
        out(&Uuid::from_u128(PLAYER));
        Ok(())
    }

    fn find(&self, _: &Caller<'_>, name: &str) -> Result<Uuid> {
        if name.eq_ignore_ascii_case(NAME) {
            Ok(Uuid::from_u128(PLAYER))
        } else {
            Err(api::Error::not_found("no such player"))
        }
    }

    fn name(&self, _: &Caller<'_>, player: Uuid) -> Result<String> {
        if player.to_u128() == PLAYER {
            Ok(NAME.to_owned())
        } else {
            Err(api::Error::not_found("not online"))
        }
    }

    fn send_message(&self, caller: &Caller<'_>, _: Uuid, message: Text<'_>) -> Result<()> {
        println!("[to {NAME} from {}] {}", caller.id(), message.as_str());
        Ok(())
    }
}

impl api::ServerGlobal for MiniServer {
    fn broadcast(&self, caller: &Caller<'_>, message: Text<'_>) -> Result<()> {
        println!("[broadcast from {}] {}", caller.id(), message.as_str());
        Ok(())
    }
}

impl api::WorldsGlobal for MiniServer {
    fn list(&self, _: &Caller<'_>, out: &mut dyn FnMut(&WorldHandle)) -> Result<()> {
        out(&MiniWorld::HANDLE);
        Ok(())
    }
}

impl api::WorldHandles for MiniServer {
    fn current_handle(&self, index: u32) -> Option<WorldHandle> {
        (index == MiniWorld::HANDLE.index).then_some(MiniWorld::HANDLE)
    }
}

// The areas this server does not offer: every function answers `UNSUPPORTED`.
impl api::AdvancementsGlobal for MiniServer {}
impl api::BedrockGlobal for MiniServer {}
impl api::BlocksGlobal for MiniServer {}
impl api::BossBarsGlobal for MiniServer {}
impl api::ChunksGlobal for MiniServer {}
impl api::CommandsGlobal for MiniServer {}
impl api::DataGlobal for MiniServer {}
impl api::HostingGlobal for MiniServer {}
impl api::InventoriesGlobal for MiniServer {}
impl api::ItemsGlobal for MiniServer {}
impl api::MapsGlobal for MiniServer {}
impl api::NetworkGlobal for MiniServer {}
impl api::RecipesGlobal for MiniServer {}
impl api::SchedulerGlobal for MiniServer {}
impl api::ScoreboardGlobal for MiniServer {}

impl ServerHost for MiniServer {
    fn spawn_background(&self, job: Box<dyn FnOnce() + Send>) {
        std::thread::spawn(job);
    }

    fn shutdown(&self, reason: &str) {
        println!("shutdown: {reason}");
    }

    fn run_on_world(&self, world: u32, task: WorldTask) -> bool {
        if world != MiniWorld::HANDLE.index {
            return false;
        }
        self.world_tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(task);
        true
    }

    fn plugin_disabled(&self, _plugin: &str) {}

    fn is_operator(&self, _player: u128) -> bool {
        false
    }

    fn player_world(&self, player: u128) -> Option<u32> {
        (player == PLAYER).then_some(MiniWorld::HANDLE.index)
    }
}

/// The world: owns everything (one thread runs the whole server).
struct MiniWorld;

impl MiniWorld {
    const HANDLE: WorldHandle = WorldHandle {
        index: 0,
        generation: 1,
    };
}

impl Owned for MiniWorld {
    fn handle(&self) -> WorldHandle {
        Self::HANDLE
    }

    fn owns(&self, _subject: &Subject) -> bool {
        true
    }
}

impl api::AdvancementsRead for MiniWorld {}
impl api::AiRead for MiniWorld {}
impl api::AiWrite for MiniWorld {}
impl api::BlocksRead for MiniWorld {}
impl api::BlocksWrite for MiniWorld {}
impl api::BossBarsRead for MiniWorld {}
impl api::BossBarsWrite for MiniWorld {}
impl api::ChunksRead for MiniWorld {}
impl api::ChunksWrite for MiniWorld {}
impl api::CommandsWrite for MiniWorld {}
impl api::EntitiesRead for MiniWorld {}
impl api::EntitiesWrite for MiniWorld {}
impl api::InventoriesRead for MiniWorld {}
impl api::InventoriesWrite for MiniWorld {}
impl api::LootRead for MiniWorld {}
impl api::PlayersRead for MiniWorld {}
impl api::PlayersWrite for MiniWorld {}
impl api::RaidsRead for MiniWorld {}
impl api::RaidsWrite for MiniWorld {}
impl api::RecipesRead for MiniWorld {}
impl api::RecipesWrite for MiniWorld {}
impl api::WorldsRead for MiniWorld {}
impl api::WorldsWrite for MiniWorld {}

/// The worlds for callbacks of the global owner.
struct Worlds<'a>(&'a mut MiniWorld);

impl GlobalWorlds for Worlds<'_> {
    fn lend(&mut self) {}

    fn with_world(
        &mut self,
        world: u32,
        f: &mut dyn FnMut(&mut dyn api::World) -> Status,
    ) -> Status {
        if world == MiniWorld::HANDLE.index {
            f(self.0)
        } else {
            status::NOT_FOUND
        }
    }

    fn open_world(&mut self, _: &WorldCreator<'_>, _: bool) -> std::result::Result<u32, Status> {
        Err(status::UNSUPPORTED)
    }

    fn entity_world(&mut self, entity: u128) -> Option<u32> {
        (entity == PLAYER).then_some(MiniWorld::HANDLE.index)
    }
}

fn main() {
    let dir = std::env::args_os()
        .nth(1)
        .map_or_else(|| PathBuf::from("plugins"), PathBuf::from);
    let server = Arc::new(MiniServer::default());
    let host = PluginHost::load(
        &dir,
        Settings {
            enabled: true,
            ..Settings::default()
        },
    );
    host.set_server(Arc::clone(&server) as Arc<dyn ServerHost>);
    println!("plugins: {:?}", host.plugins());
    for tree in host.command_trees() {
        println!("command /{} of {}", tree.root.name, tree.plugin);
    }

    let mut world = MiniWorld;
    host.enable_all(&mut Worlds(&mut world));
    if let Some(text) = host.player_join(&mut world, PLAYER, NAME, r#"{"text":"Alex joined"}"#) {
        println!("join message: {text:?}");
    }
    for tick in 1..=40 {
        host.run_global_tasks(tick, &mut Worlds(&mut world));
        host.run_world_tasks(&mut world, tick);
        let tasks: Vec<WorldTask> = std::mem::take(
            &mut *server
                .world_tasks
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for task in tasks {
            task(&mut world);
        }
    }
    let chat = host.player_chat(Some(&mut world), PLAYER, NAME, "hello");
    println!("chat: {chat:?}");
    host.disable_all();
}
