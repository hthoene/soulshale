//! The events of a tick reach a player whose connection takes small packets together and one
//! that needs them one by one alike: the same ones in the same order.

use soulshale_protocol::frame::for_each_body;
use soulshale_protocol::ids::play::clientbound::LEVEL_EVENT;

use super::*;

#[derive(Default)]
struct Client {
    /// Takes small packets together.
    together: bool,
    got: Mutex<Vec<Vec<u8>>>,
    /// Packets that came together.
    merged: std::sync::atomic::AtomicUsize,
}

impl soulshale_game::player::PacketSink for Client {
    fn send_body(&self, body: Vec<u8>) -> bool {
        self.got.lock().unwrap().push(body);
        true
    }
    fn send_shared(&self, packet: &Arc<soulshale_protocol::SharedPacket>) -> bool {
        self.send_body(packet.body().to_vec())
    }
    fn send_small_frames(&self, frames: &[u8], packets: u32, threshold: Option<usize>) -> bool {
        if !self.together {
            return false;
        }
        let mut found = 0;
        for_each_body(frames, threshold, |body| {
            found += 1;
            Ok(self.send_body(body.to_vec()))
        })
        .unwrap();
        assert_eq!(found, packets);
        let packets = usize::try_from(packets).unwrap();
        self.merged.fetch_add(packets, Ordering::Relaxed);
        true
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
    fn events(&self) -> Vec<Vec<u8>> {
        let mut got = std::mem::take(&mut *self.got.lock().unwrap());
        got.retain(|body| soulshale_protocol::tap::packet_id(body) == Some(LEVEL_EVENT));
        got
    }
}

#[test]
fn gathered_events_are_the_same_packets_in_order() {
    let (dir, mut server) = start("gathered-events", "");
    let together = Arc::new(Client {
        together: true,
        ..Client::default()
    });
    let single = Arc::new(Client::default());
    let _a = server.join_unread("Together", 0x3058, Some(Arc::clone(&together) as _), 2);
    let _b = server.join_unread("Single", 0x3059, Some(Arc::clone(&single) as _), 2);
    server.step_until_held(WorldId(0), 0x3058);
    server.step_until_held(WorldId(0), 0x3059);
    for name in ["Together", "Single"] {
        server.run_console_command(&format!("tp {name} 0.5 100 0.5"));
    }
    server.run_console_command("fill 0 90 0 9 99 0 stone");
    server.step_once();
    server.step_once();
    together.events();
    single.events();
    // 100 broken blocks: more than go together at once.
    for y in 90..100 {
        for x in 0..10 {
            server.run_console_command(&format!("setblock {x} {y} 0 air destroy"));
        }
    }
    server.step_once();
    server.step_once();
    let (a, b) = (together.events(), single.events());
    assert_eq!(a.len(), 100);
    assert_eq!(a, b);
    assert!(together.merged.load(Ordering::Relaxed) >= 100);
    server.shutdown();
    let _ = fs::remove_dir_all(&dir);
}
