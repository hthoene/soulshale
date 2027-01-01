use std::net::TcpStream;
use std::time::{Duration, Instant};

use soulshale_protocol::client::TestClient;
use soulshale_protocol::packets::configuration::clientbound::UpdateTags;
use soulshale_protocol::packets::handshake::Intent;
use soulshale_protocol::packets::play::{clientbound::PongResponse, serverbound as psb};
use soulshale_protocol::sets::ClientboundPlay;

use super::Late;
use crate::{Arrivals, ConfigurationData, Cut, Joined, NetConfig, Network};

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

pub(in crate::conn) fn start(config: NetConfig) -> (Network, Arrivals) {
    let tags = UpdateTags {
        registries: Vec::new(),
    };
    let configuration = ConfigurationData::new(Vec::new(), Vec::new(), &[], &[], &tags);
    Network::start(config, &crate::StatusInfo::default(), configuration, None).expect("start")
}

/// A client in play that already got the game's first packet, so its keepalives run.
pub(in crate::conn) fn join(
    network: &Network,
    arrivals: &Arrivals,
    name: &str,
) -> (TestClient<TcpStream>, Joined) {
    let stream = TcpStream::connect(network.local_addr()).expect("connect");
    let mut client = TestClient::new(stream);
    client
        .handshake("localhost", 25565, Intent::Login)
        .expect("handshake");
    std::thread::scope(|scope| {
        let login = scope.spawn(|| client.login(name, None));
        arrivals.logins.recv().expect("login").admit(false);
        login.join().expect("thread").expect("login");
    });
    client.configure().expect("configured");
    let joined = arrivals.joins.recv().expect("joined");
    joined.outbound.send(&PongResponse { time: 1 });
    (client, joined)
}

pub(in crate::conn) fn next_keepalive(client: &mut TestClient<TcpStream>) -> i64 {
    loop {
        let body = client.recv_raw().expect("packet");
        if let ClientboundPlay::KeepAlive(k) = ClientboundPlay::decode(&body).expect("decoded") {
            return k.id;
        }
    }
}

/// With the wait of Vanilla (one interval) and the longer one of Paper (two): a client that is
/// silent and one that sends but does not answer stay that long and no longer; one that answers
/// late, but within the wait, stays, and gets the next keepalive meanwhile.
#[test]
fn the_wait_for_an_answer_can_be_longer_than_the_interval() {
    let interval = Duration::from_millis(500);
    for timeout in [interval, interval * 2] {
        let (network, arrivals) = start(NetConfig {
            bind: ([127, 0, 0, 1], 0).into(),
            online_mode: false,
            keepalive_interval: interval,
            keepalive_timeout: timeout,
            read_timeout: interval * 2,
            ..NetConfig::default()
        });
        let ends = |client: &mut TestClient<TcpStream>, joined: &Joined, sends: bool| {
            let start = Instant::now();
            while !joined.outbound.is_closed() && start.elapsed() < Duration::from_secs(10) {
                if sends {
                    let _ = client.send(&psb::ClientTickEnd);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            (start.elapsed(), joined.outbound.cut())
        };
        let early = Duration::from_millis(100);

        let (mut client, joined) = join(&network, &arrivals, "Silent");
        client.send(&psb::ClientTickEnd).expect("send");
        let (after, cut) = ends(&mut client, &joined, false);
        assert_eq!(cut, Some(Cut::Silent));
        assert!(after + early >= interval * 2, "dropped after {after:?}");

        let (mut client, joined) = join(&network, &arrivals, "Mute");
        next_keepalive(&mut client);
        let (after, cut) = ends(&mut client, &joined, true);
        assert_eq!(cut, Some(Cut::Unanswered));
        assert!(after + early >= timeout, "dropped after {after:?}");
        assert!(after < timeout + interval, "dropped after {after:?}");

        if timeout > interval {
            let (mut client, joined) = join(&network, &arrivals, "Late");
            for _ in 0..2 {
                let first = next_keepalive(&mut client);
                client.send(&psb::ClientTickEnd).expect("send");
                let second = next_keepalive(&mut client);
                client.send(&psb::KeepAlive { id: first }).expect("send");
                client.send(&psb::KeepAlive { id: second }).expect("send");
            }
            next_keepalive(&mut client);
            assert!(!joined.outbound.is_closed(), "dropped for a late answer");
        }
        network.shutdown();
    }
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
        keepalive_timeout: interval,
        ..NetConfig::default()
    };
    let (network, arrivals) = start(config);
    let mut players: Vec<_> = (0..8)
        .map(|i| join(&network, &arrivals, &format!("Player{i}")))
        .collect();
    let asked: Vec<i64> = players
        .iter_mut()
        .map(|(client, _)| next_keepalive(client))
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
