//! `PUSHED_ON_CLIENT`: only the client of the player concerned gets another collision rule.

use soulshale_abi::entities::prop::{
    COLLIDABLE, PUSHED_ON_CLIENT, PUSHED_ON_CLIENT_NOW, PUSHED_ON_SERVER, PUSHED_ON_SERVER_NOW,
};
use soulshale_plugin::scoreboard::{Board, TeamOptions};
use soulshale_plugin::{Command, Ctx, Load, Plugin};
use soulshale_plugin_host::GlobalWorlds as _;
use soulshale_plugin_host::api::{EntitiesRead as _, EntitiesWrite as _, NetworkGlobal as _};
use soulshale_protocol::packets::play::clientbound::{SetPlayerTeam, TeamAction};

use super::*;

const ALEX: u128 = 0x2480;
const BEA: u128 = 0x2481;
const NETHER: WorldId = WorldId(1);

/// Shows Alex a scoreboard of its own with a team for Alex.
struct Boards;

impl Plugin for Boards {
    fn load(_: &mut Load<Self>) -> soulshale_plugin::Result<Self> {
        Ok(Self)
    }

    fn enable(&mut self, _: &Ctx<'_>) -> soulshale_plugin::Result<()> {
        let board = Board::new()?;
        board.team("crew", &TeamOptions::default())?;
        board.join_team("crew", &["Alex"])?;
        board.show(soulshale_abi::Uuid::from_u128(ALEX))?;
        std::mem::forget(board);
        Ok(())
    }
}

extern "C" fn entry() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Boards>>()
}

/// What a client gets.
#[derive(Default)]
struct Client(Mutex<Vec<Vec<u8>>>);

impl soulshale_game::player::PacketSink for Client {
    fn send_body(&self, body: Vec<u8>) -> bool {
        self.0.lock().unwrap().push(body);
        true
    }
    fn send_shared(&self, packet: &Arc<soulshale_protocol::SharedPacket>) -> bool {
        self.send_body(packet.body().to_vec())
    }
    fn close(&self) {}
    fn is_closed(&self) -> bool {
        false
    }
    fn latency_ms(&self) -> u32 {
        0
    }
}

impl Client {
    /// The team packets since the last call: what, the team, its collision rule.
    fn teams(&self) -> Vec<String> {
        let packets = std::mem::take(&mut *self.0.lock().unwrap());
        (packets.iter())
            .filter_map(|body| soulshale_command_exec::pushed::team_packet(body))
            .map(|SetPlayerTeam { name, action }| match action {
                TeamAction::Add(s, who) => format!("add {name}:{} {who:?}", s.collision_rule),
                TeamAction::Remove => format!("remove {name}:"),
                TeamAction::Change(s) => format!("change {name}:{}", s.collision_rule),
                TeamAction::Join(who) => format!("join {name}: {who:?}"),
                TeamAction::Leave(who) => format!("leave {name}: {who:?}"),
            })
            .collect()
    }
}

fn set(server: &mut Server, player: u128, pushed: bool) {
    set_prop(server, player, PUSHED_ON_CLIENT, pushed);
}

fn set_prop(server: &mut Server, player: u128, prop: u32, pushed: bool) {
    let frame = Arc::clone(&server.frame);
    let mut worlds = lent::LentWorlds::new(server);
    worlds.lend();
    let mut world = crate::plugins::PluginWorld(worlds.world(0).unwrap(), &*frame);
    let id = soulshale_abi::Uuid::from_u128(player);
    let value = world.get(id, prop).unwrap();
    assert_eq!(value.tag, soulshale_abi::value_tag::BOOL);
    let value = soulshale_abi::Value {
        i: i64::from(pushed),
        ..value
    };
    world.set(id, prop, &value).unwrap();
    assert_eq!(world.get(id, prop).unwrap().i, value.i);
}

/// What the server itself reads of Alex.
fn get(server: &mut Server, prop: u32) -> bool {
    let frame = Arc::clone(&server.frame);
    let mut worlds = lent::LentWorlds::new(server);
    worlds.lend();
    let world = crate::plugins::PluginWorld(worlds.world(0).unwrap(), &*frame);
    let id = soulshale_abi::Uuid::from_u128(ALEX);
    world.get(id, prop).unwrap().i != 0
}

/// Its commands say that Alex is not pushed, on both sides, and take that back.
struct Region;

impl Plugin for Region {
    fn load(load: &mut Load<Self>) -> soulshale_plugin::Result<Self> {
        for (command, pushed) in [("calm", false), ("rough", true)] {
            load.command(Command::literal(command).executes(move |_, ctx, _| {
                let alex = ctx.entity(soulshale_abi::Uuid::from_u128(ALEX));
                alex.set_pushed_on_server(pushed)?;
                alex.set_pushed_on_client(pushed)?;
                Ok(1)
            }))?;
        }
        Ok(Self)
    }
}

extern "C" fn region() -> *const soulshale_plugin::abi::PluginInfo {
    soulshale_plugin::__private::info::<soulshale_plugin::__private::AsSerialized<Region>>()
}

/// Two plugins (one is the server's own call) keep a player from being pushed: neither takes back
/// the other's say, one that is turned off takes back its own, and `COLLIDABLE` stays apart.
#[test]
fn each_plugin_has_its_own_say() {
    if !own_process::is_own(module_path!(), "each_plugin_has_its_own_say") {
        return;
    }
    let (dir, mut server) = start("pushed-says", "");
    let alex = Arc::new(Client::default());
    let _alex = server.join_unread("Alex", ALEX, Some(alex.clone()), 2);
    server.step_until_held(WorldId(0), ALEX);
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"region\"\nname = \"region\"\nversion = \"1.0.0\"\napi = \"1.0\"\n\
                    library = \"l\"\n";
    host.load_linked(manifest, region)
        .expect("the plugin loads");
    host.enable_linked("region", &mut lent::LentWorlds::new(&mut server));
    drop(std::panic::take_hook());
    // Its commands are there from the next tick on.
    server.step_once();
    let run = |server: &mut Server, command: &str| {
        server.run_console_command(command);
        server.step_once();
        server.step_once();
    };
    let both = |server: &mut Server, pushed| {
        set_prop(server, ALEX, PUSHED_ON_SERVER, pushed);
        set(server, ALEX, pushed);
    };
    let now = |server: &mut Server| {
        [PUSHED_ON_SERVER_NOW, PUSHED_ON_CLIENT_NOW].map(|prop| get(server, prop))
    };
    let none: [&str; 0] = [];
    alex.teams();

    // The other takes back first, then the plugin.
    run(&mut server, "calm");
    assert!(get(&mut server, PUSHED_ON_SERVER) && get(&mut server, PUSHED_ON_CLIENT));
    assert!(get(&mut server, COLLIDABLE));
    both(&mut server, false);
    both(&mut server, true);
    assert_eq!(now(&mut server), [false; 2]);
    assert_eq!(alex.teams(), ["add :1 [\"Alex\"]"]);
    run(&mut server, "rough");
    assert_eq!(now(&mut server), [true; 2]);
    assert_eq!(alex.teams(), ["remove :"]);

    // The plugin first, then the other; also through another world.
    run(&mut server, "calm");
    both(&mut server, false);
    run(&mut server, "rough");
    server.run_console_command("execute in minecraft:the_nether run tp Alex 0 100 0");
    server.step_until_held(NETHER, ALEX);
    server.run_console_command("execute in minecraft:overworld run tp Alex 0 100 0");
    server.step_until_held(WorldId(0), ALEX);
    assert_eq!(now(&mut server), [false; 2]);
    let unpushed = |server: &mut Server| {
        travel::on(server, WorldId(0), |w| {
            let entities = &w.level().entities;
            let id = entities.player_by_uuid(ALEX).unwrap();
            entities.paper(id).is_some_and(|p| p.unpushed)
        })
    };
    assert!(unpushed(&mut server));
    both(&mut server, true);
    assert_eq!(now(&mut server), [true; 2]);
    assert!(!unpushed(&mut server));

    // Turned off: only its own say ends. `COLLIDABLE` forbids it on its own.
    run(&mut server, "calm");
    set(&mut server, ALEX, false);
    alex.teams();
    host.turn_off(
        "region",
        &mut lent::LentWorlds::new(&mut server),
        Box::new(|_| ()),
    )
    .expect("the plugin stops");
    server.step_once();
    server.step_once();
    assert_eq!(now(&mut server), [true, false]);
    assert!(!unpushed(&mut server));
    assert_eq!(alex.teams(), none);
    set_prop(&mut server, ALEX, COLLIDABLE, false);
    assert_eq!(now(&mut server), [false; 2]);
    assert!(get(&mut server, PUSHED_ON_SERVER));
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn only_the_own_client_gets_the_rule() {
    if !own_process::is_own(module_path!(), "only_the_own_client_gets_the_rule") {
        return;
    }
    let (dir, mut server) = start("pushed-on-client", "");
    let [alex, bea] = [(ALEX, "Alex"), (BEA, "Bea")].map(|(uuid, name)| {
        let client = Arc::new(Client::default());
        server.join_unread(name, uuid, Some(client.clone()), 2);
        server.step_until_held(WorldId(0), uuid);
        client
    });
    let none: [&str; 0] = [];
    assert_eq!((alex.teams(), bea.teams()), (vec![], vec![]));

    // In no team, then in one of the scoreboard, which others see as it is.
    set(&mut server, ALEX, false);
    assert_eq!(alex.teams(), ["add :1 [\"Alex\"]"]);
    server.run_console_command("team add red");
    server.run_console_command("team join red Alex");
    let joined = ["add red:0 []", "change red:0", "join red: [\"Alex\"]"];
    assert_eq!(bea.teams(), joined);
    assert_eq!(
        alex.teams(),
        [&joined[..], &["change red:1", "remove :"]].concat()
    );
    server.run_console_command("team modify red collisionRule pushOwnTeam");
    assert_eq!(bea.teams(), ["change red:3"]);
    assert_eq!(alex.teams(), ["change red:3", "change red:1"]);

    // A plugin's scoreboard, until the plugin is disabled; the property stays.
    let host = server.global.plugin.plugins.clone();
    let manifest = "id = \"boards\"\nname = \"boards\"\nversion = \"1.0.0\"\napi = \"1.0\"\n\
                    library = \"l\"\n";
    host.load_linked(manifest, entry).expect("the plugin loads");
    host.enable_linked("boards", &mut lent::LentWorlds::new(&mut server));
    let shown = ["remove red:", "add crew:0 [\"Alex\"]", "change crew:1"];
    assert_eq!(alex.teams(), shown);
    // Another plugin's team packet decides for itself; without it the board's team is gone too.
    let services = server.services();
    let send = |action| {
        let packet = SetPlayerTeam {
            name: "tab".to_owned(),
            action,
        };
        let body = soulshale_protocol::SharedPacket::of(&packet);
        let player = soulshale_abi::Uuid::from_u128(ALEX);
        (services.send(&Caller::server(), player, body.body(), 0)).unwrap();
    };
    let settings =
        soulshale_command_exec::teams::parameters(&soulshale_game::scoreboard::Team::new("tab"));
    send(TeamAction::Add(settings, vec!["Alex".to_owned()]));
    assert_eq!(alex.teams(), ["add tab:0 [\"Alex\"]", "change crew:0"]);
    send(TeamAction::Remove);
    assert_eq!(alex.teams(), ["remove tab:", "add :1 [\"Alex\"]"]);
    host.disable_all(&mut lent::LentWorlds::new(&mut server));
    drop(std::panic::take_hook());
    // As when only this plugin is switched off.
    crate::client_views::plugin_disabled(&*server.frame, "boards");
    let main = [
        "remove crew:",
        "add red:3 [\"Alex\"]",
        "change red:1",
        "remove :",
    ];
    assert_eq!(alex.teams(), main);
    assert_eq!(bea.teams(), none);

    // Through a death, and back to 1.
    server.run_console_command("kill Alex");
    server.run_console_command("team leave Alex");
    let left = "leave red: [\"Alex\"]";
    assert_eq!(alex.teams(), [left, "change red:3", "add :1 [\"Alex\"]"]);
    assert_eq!(bea.teams(), [left]);
    set(&mut server, ALEX, true);
    assert_eq!(alex.teams(), ["remove :"]);
    server.run_console_command("team join red Alex");
    assert_eq!(alex.teams(), bea.teams());
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
