//! `play_entity_sound`: a sound that follows an entity reaches the right players with its id.

use soulshale_abi::Uuid as AbiUuid;
use soulshale_abi::players::{SoundSpec, sound_source};
use soulshale_abi::worlds::Broadcast;
use soulshale_protocol::packets::play::clientbound::{SoundEntityDirect, SoundSource};
use soulshale_protocol::{Decode as _, Packet as _};

use super::*;

const NEAR: u128 = 0x2955;
const FAR: u128 = 0x2956;
const MOB: i32 = 4711;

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
    /// The plugin's entity sounds since the last call.
    fn sounds(&self) -> Vec<SoundEntityDirect> {
        let packets = std::mem::take(&mut *self.0.lock().unwrap());
        (packets.iter())
            .filter_map(|body| {
                let mut r = soulshale_protocol::codec::Reader::new(body);
                (r.varint().ok()? == SoundEntityDirect::ID)
                    .then(|| SoundEntityDirect::decode(&mut r).ok())?
            })
            .filter(|s| s.sound.as_str() == "myplugin:voice")
            .collect()
    }
}

#[test]
fn a_sound_of_an_entity_reaches_the_player_or_those_in_range() {
    let (dir, mut server) = start("entity-sounds", "");
    let (near, far) = (Arc::new(Client::default()), Arc::new(Client::default()));
    let _near = server.join_unread("Near", NEAR, Some(Arc::clone(&near) as _), 2);
    let _far = server.join_unread("Far", FAR, Some(Arc::clone(&far) as _), 2);
    server.step_until_held(WorldId(0), NEAR);
    server.step_until_held(WorldId(0), FAR);
    server.run_console_command("tp Near 0.5 100 0.5");
    server.run_console_command("tp Far 40.5 100 0.5");
    server.step_once();
    server.step_once();

    let services = server.services();
    let caller = Caller::server();
    let world = handle(&services, WorldId(0));
    let spec = |volume| SoundSpec {
        size: soulshale_abi::size_of::<SoundSpec>(),
        sound: Str::new("myplugin:voice"),
        source: sound_source::VOICE,
        pos: Vec3 {
            x: 0.5,
            y: 100.0,
            z: 0.5,
        },
        volume,
        pitch: 1.5,
        seed: 7,
    };
    let to = |except| Broadcast {
        size: soulshale_abi::size_of::<Broadcast>(),
        range: 0.0,
        except,
    };
    let everyone = to(AbiUuid::NIL);
    near.sounds();
    far.sounds();

    WorldsGlobal::play_entity_sound(&services, &caller, world, MOB, &spec(1.0), &everyone).unwrap();
    let heard = near.sounds();
    assert_eq!(heard.len(), 1);
    assert_eq!((heard[0].entity_id, heard[0].seed), (MOB, 7));
    assert_eq!(heard[0].source, SoundSource::Voice);
    assert_eq!((heard[0].volume, heard[0].pitch), (1.0, 1.5));
    assert_eq!(far.sounds(), [], "40 blocks away at volume 1");

    let except = to(AbiUuid::from_u128(NEAR));
    WorldsGlobal::play_entity_sound(&services, &caller, world, MOB, &spec(3.0), &except).unwrap();
    assert_eq!(near.sounds(), [], "the excepted player");
    assert_eq!(far.sounds().len(), 1, "volume 3 carries 48 blocks");

    let one = AbiUuid::from_u128(FAR);
    PlayersGlobal::play_entity_sound(&services, &caller, one, MOB, &spec(1.0)).unwrap();
    assert_eq!(near.sounds(), []);
    let heard = far.sounds();
    assert_eq!(heard.len(), 1, "one player, wherever it is");
    assert_eq!(heard[0].entity_id, MOB);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
