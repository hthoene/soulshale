//! `set_shown_passengers`: an entity only clients know rides a player for everyone who sees it.

use soulshale_abi::Uuid as AbiUuid;
use soulshale_plugin_host::GlobalWorlds as _;
use soulshale_plugin_host::api::{EntitiesRead as _, EntitiesWrite as _};
use soulshale_protocol::packets::play::clientbound::SetPassengers;
use soulshale_protocol::{Decode as _, Packet as _};

use super::*;

const CARRIER: u128 = 0x2882;
const VIEWER: u128 = 0x2883;
const NETHER: WorldId = WorldId(1);
const BUBBLE: i32 = 1_000_007;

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
    /// The passengers of each `set_passengers` of `vehicle` since the last call.
    fn riders(&self, vehicle: i32) -> Vec<Vec<i32>> {
        let packets = std::mem::take(&mut *self.0.lock().unwrap());
        (packets.iter())
            .filter_map(|body| {
                let mut r = soulshale_protocol::codec::Reader::new(body);
                (r.varint().ok()? == SetPassengers::ID).then(|| SetPassengers::decode(&mut r))
            })
            .map(Result::unwrap)
            .filter(|p| p.vehicle == vehicle)
            .map(|p| p.passengers.0)
            .collect()
    }
}

fn with<R>(
    server: &mut Server,
    world: WorldId,
    f: impl FnOnce(&mut crate::plugins::PluginWorld<'_>) -> R,
) -> R {
    let frame = Arc::clone(&server.frame);
    let mut worlds = lent::LentWorlds::new(server);
    worlds.lend();
    let world = worlds.world(world.index()).unwrap();
    f(&mut crate::plugins::PluginWorld(world, &*frame))
}

fn show(server: &mut Server, world: WorldId, ids: &[i32]) {
    let carrier = AbiUuid::from_u128(CARRIER);
    with(server, world, |w| w.set_shown_passengers(carrier, ids)).unwrap();
}

fn shown(server: &mut Server, world: WorldId) -> u32 {
    let carrier = AbiUuid::from_u128(CARRIER);
    with(server, world, |w| w.shown_passengers(carrier)).unwrap()
}

fn network_id(server: &mut Server, uuid: u128) -> i32 {
    with(server, WorldId(0), |w| {
        let entities = w.0.entities();
        let id = entities.store.by_uuid(uuid).unwrap();
        entities.store.get(id).unwrap().network_id().0
    })
}

#[test]
fn a_packet_entity_rides_a_player_until_it_leaves() {
    let (dir, mut server) = start("shown-passengers", "");
    let own = Arc::new(Client::default());
    let _carrier = server.join_unread("Carrier", CARRIER, Some(Arc::clone(&own) as _), 2);
    server.step_until_held(WorldId(0), CARRIER);
    let carrier = network_id(&mut server, CARRIER);
    show(&mut server, WorldId(0), &[BUBBLE]);
    show(&mut server, WorldId(0), &[BUBBLE]);
    server.step_once();
    assert_eq!(own.riders(carrier), [[BUBBLE]], "the player itself, once");

    // Who sees the player later gets it with the player.
    let client = Arc::new(Client::default());
    let _viewer = server.join_unread("Viewer", VIEWER, Some(Arc::clone(&client) as _), 2);
    server.step_until_held(WorldId(0), VIEWER);
    let deadline = Instant::now() + WAIT;
    let mut seen = Vec::new();
    while seen.is_empty() {
        assert!(Instant::now() < deadline, "never seen");
        with(&mut server, WorldId(0), |w| {
            let entities = w.0.entities_mut();
            let viewer = entities.player_by_uuid(VIEWER).unwrap();
            let viewer = entities.player_mut(viewer).unwrap();
            viewer.connection.movement.chunk_move = true;
        });
        server.step_once();
        seen = client.riders(carrier);
    }
    assert_eq!(seen, [[BUBBLE]]);

    // A real passenger comes and goes beside it.
    let friend = AbiUuid::from_u128(VIEWER);
    let vehicle = AbiUuid::from_u128(CARRIER);
    let friend_id = network_id(&mut server, VIEWER);
    own.riders(carrier);
    with(&mut server, WorldId(0), |w| w.mount(friend, vehicle)).unwrap();
    server.step_once();
    assert_eq!(own.riders(carrier).last().unwrap(), &[friend_id, BUBBLE]);
    let riders = with(&mut server, WorldId(0), |w| {
        let mut all = Vec::new();
        w.passengers(vehicle, &mut |p| all.push(*p)).unwrap();
        all
    });
    assert_eq!(riders, [friend]);
    with(&mut server, WorldId(0), |w| w.dismount(friend)).unwrap();
    server.step_once();
    assert_eq!(own.riders(carrier).last().unwrap(), &[BUBBLE]);
    client.riders(carrier);
    show(&mut server, WorldId(0), &[]);
    server.step_once();
    let none: [[i32; 0]; 1] = [[]];
    assert_eq!(client.riders(carrier), none);

    // Another world and a respawn end it.
    show(&mut server, WorldId(0), &[BUBBLE]);
    server.run_console_command("execute in minecraft:the_nether run tp Carrier 0 100 0");
    server.step_until_held(NETHER, CARRIER);
    assert_eq!(shown(&mut server, NETHER), 0, "another world");
    show(&mut server, NETHER, &[BUBBLE]);
    assert_eq!(shown(&mut server, NETHER), 1);
    travel::on(&mut server, NETHER, |w| {
        let id = w.entities().player_by_uuid(CARRIER).unwrap();
        w.entities_mut().player_mut(id).unwrap().survival.health = 0.0;
        w.players.request_respawn(id, true);
    });
    server.step_until_held(WorldId(0), CARRIER);
    assert_eq!(shown(&mut server, WorldId(0)), 0, "a respawn");
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
