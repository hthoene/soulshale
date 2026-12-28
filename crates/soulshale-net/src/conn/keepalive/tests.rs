use std::net::TcpStream;
use std::time::Duration;

use soulshale_protocol::client::TestClient;
use soulshale_protocol::packets::configuration::clientbound::UpdateTags;
use soulshale_protocol::packets::handshake::Intent;
use soulshale_protocol::packets::play::{clientbound::PongResponse, serverbound as psb};
use soulshale_protocol::sets::ClientboundPlay;

use super::Late;
use crate::{ConfigurationData, NetConfig, Network};

#[test]
fn the_log_tells_silence_from_a_missing_answer() {
    assert_eq!(
        Late::Silent(Duration::from_millis(22_900)).to_string(),
        "timed out: nothing received for 22 s"
    );
    assert_eq!(
        Late::Unanswered(Duration::from_secs(15)).to_string(),
        "timed out: still sending, but no answer to the keepalive for 15 s"
    );
}

/// The network threads get no CPU time until the wait for the keepalive is over: clients whose
/// answers wait in the sockets stay, as do those that answer right after it.
#[test]
fn a_stall_of_the_server_drops_nobody() {
    let interval = Duration::from_secs(1);
    let config = NetConfig {
        bind: ([127, 0, 0, 1], 0).into(),
        online_mode: false,
        io_threads: 1,
        keepalive_interval: interval,
        ..NetConfig::default()
    };
    let tags = UpdateTags {
        registries: Vec::new(),
    };
    let configuration = ConfigurationData::new(Vec::new(), Vec::new(), &[], &[], &tags);
    let (network, arrivals) =
        Network::start(config, &crate::StatusInfo::default(), configuration, None).expect("start");
    let mut players: Vec<_> = (0..8)
        .map(|i| {
            let stream = TcpStream::connect(network.local_addr()).expect("connect");
            let mut client = TestClient::new(stream);
            client
                .handshake("localhost", 25565, Intent::Login)
                .expect("handshake");
            std::thread::scope(|scope| {
                let login = scope.spawn(|| client.login(&format!("Player{i}"), None));
                arrivals.logins.recv().expect("login").admit(false);
                login.join().expect("thread").expect("login");
            });
            client.configure().expect("configured");
            (client, arrivals.joins.recv().expect("joined"))
        })
        .collect();
    // The keepalives start with the game's first packet.
    for (_, joined) in &players {
        joined.outbound.send(&PongResponse { time: 1 });
    }
    let asked: Vec<i64> = players
        .iter_mut()
        .map(|(client, _)| {
            loop {
                let body = client.recv_raw().expect("packet");
                if let ClientboundPlay::KeepAlive(k) =
                    ClientboundPlay::decode(&body).expect("decoded")
                {
                    return k.id;
                }
            }
        })
        .collect();
    let (stalls, stalled) = std::sync::mpsc::channel();
    network.runtime.spawn(async move {
        stalls.send(()).expect("the test waits");
        std::thread::sleep(interval * 3);
    });
    stalled.recv().expect("stalled");
    for (i, ((client, _), id)) in players.iter_mut().zip(asked).enumerate() {
        if i == 4 {
            std::thread::sleep(interval * 3 + interval / 5);
        }
        // To a dropped client this fails; the check below names it.
        let _ = client.send(&psb::KeepAlive { id });
    }
    std::thread::sleep(interval / 4);
    for (_, joined) in &players {
        assert!(
            !joined.outbound.is_closed(),
            "dropped for the server's stall"
        );
    }
    network.shutdown();
}
