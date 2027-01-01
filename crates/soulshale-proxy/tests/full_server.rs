//! A server that does not read its connection for a while: the proxy reads only the client no
//! further. The servers are the real network side with a world that takes nothing.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    reason = "tests may unwrap, index and do unchecked arithmetic on the values they build"
)]

use std::io::Write;
use std::net::TcpStream;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use soulshale_net::{Arrivals, ConfigurationData, Joined, NetConfig, Network, StatusInfo};
use soulshale_protocol::client::TestClient;
use soulshale_protocol::codec::write_varint;
use soulshale_protocol::packets::configuration::clientbound::UpdateTags;
use soulshale_protocol::packets::handshake::Intent;
use soulshale_protocol::packets::play::clientbound::{PongResponse, StartConfiguration};
use soulshale_protocol::packets::play::serverbound::{ConfigurationAcknowledged, CustomPayload};
use soulshale_protocol::sets::{ClientboundPlay, ServerboundPlay};
use soulshale_protocol::types::{Identifier, RawBytes};
use soulshale_protocol::{Backpressure, Packet};
use soulshale_proxy::{Proxy, ProxyConfig};

const TIMEOUT: Duration = Duration::from_secs(20);
/// The proxy's read and write timeout.
const LIMIT: Duration = Duration::from_secs(1);
/// More packets than all socket buffers between client and server take.
const SENT: u32 = 1000;
const SIZE: usize = 30_000;

fn server() -> (Network, Arrivals) {
    let config = NetConfig {
        bind: ([127, 0, 0, 1], 0).into(),
        online_mode: false,
        compression_threshold: -1,
        keepalive_interval: LIMIT / 4,
        keepalive_timeout: TIMEOUT,
        max_inbound_bytes_per_second: 0,
        rate_limits: [soulshale_net::RateLimit {
            rate: 1e6,
            burst: 1e6,
        }; soulshale_protocol::Bucket::COUNT],
        inbound_backpressure: Backpressure {
            packets: 8,
            bytes: 0,
        },
        ..NetConfig::default()
    };
    let tags = UpdateTags {
        registries: Vec::new(),
    };
    let data = ConfigurationData::new(Vec::new(), Vec::new(), &[], &[], &tags);
    Network::start(config, &StatusInfo::default(), data, None).unwrap()
}

fn proxy(servers: [&Network; 2]) -> Proxy {
    let mut config = ProxyConfig::parse(&format!(
        "bind = \"127.0.0.1:0\"\nonline-mode = false\ncompression-threshold = -1\n\
         player-info-forwarding = \"none\"\ntry = [\"a\"]\n[servers]\na = \"{}\"\nb = \"{}\"\n",
        servers[0].local_addr(),
        servers[1].local_addr()
    ))
    .unwrap();
    config.limits.read_timeout = LIMIT;
    Proxy::start(config).unwrap()
}

/// The player's arrival in play on a server.
fn arrive(arrivals: &Arrivals) -> Joined {
    let joined = arrivals.joins.recv_timeout(TIMEOUT).unwrap();
    // Keepalives run from the game's first packet on.
    joined.outbound.send(&PongResponse { time: 1 });
    joined
}

fn join(proxy: &Proxy, arrivals: &Arrivals) -> (TestClient<TcpStream>, Joined) {
    let stream = TcpStream::connect(proxy.local_addr()).unwrap();
    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
    let mut client = TestClient::new(stream);
    client
        .handshake("localhost", proxy.local_addr().port(), Intent::Login)
        .unwrap();
    client.login("Alice", None).unwrap();
    arrivals.logins.recv_timeout(TIMEOUT).unwrap().admit(false);
    client.configure().unwrap();
    (client, arrive(arrivals))
}

/// Sends the numbered packets from a thread of its own, which the full connection blocks.
fn flood(client: &mut TestClient<TcpStream>) -> JoinHandle<()> {
    let mut stream = client.stream_mut().try_clone().unwrap();
    std::thread::spawn(move || {
        for n in 0..SENT {
            let mut data = vec![0; SIZE];
            data[..4].copy_from_slice(&n.to_be_bytes());
            let body = soulshale_protocol::frame::encode_body(&CustomPayload {
                channel: Identifier::new("test:numbered").unwrap(),
                data: RawBytes(data),
            });
            let mut frame = Vec::new();
            write_varint(&mut frame, i32::try_from(body.len()).unwrap());
            frame.extend_from_slice(&body);
            stream.write_all(&frame).unwrap();
        }
    })
}

/// Reads until `count` keepalives came; `false` at a `start_configuration`.
fn keepalives(client: &mut TestClient<TcpStream>, count: usize) -> bool {
    let mut seen = 0;
    while seen < count {
        let raw = client.recv_raw().expect("still connected");
        if raw.len() == 1 && i32::from(raw[0]) == StartConfiguration::ID {
            return false;
        }
        match ClientboundPlay::decode(&raw).unwrap() {
            ClientboundPlay::KeepAlive(_) => seen += 1,
            ClientboundPlay::Disconnect(d) => panic!("kicked: {}", d.reason.plain()),
            _ => {}
        }
    }
    true
}

/// The world goes on: every numbered packet arrives once and in order.
fn assert_all_arrive(joined: &Joined) {
    let mut next = 0;
    let deadline = Instant::now() + TIMEOUT;
    while next < SENT {
        assert!(Instant::now() < deadline, "only {next} arrived");
        let mut taken = Vec::new();
        let open = joined.inbound.take(usize::MAX, &mut taken).is_ok();
        for packet in taken {
            if let ServerboundPlay::CustomPayload(p) = packet.packet
                && p.channel.as_str() == "test:numbered"
            {
                assert_eq!(p.data.0[..4], next.to_be_bytes());
                next += 1;
            }
        }
        assert!(open || next == SENT, "closed after {next}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Longer than the proxy's limit: the server's packets go on to the client, which stays.
#[test]
fn a_full_server_holds_only_the_client() {
    let ((a, at_a), (b, _at_b)) = (server(), server());
    let proxy = proxy([&a, &b]);
    let (mut client, joined) = join(&proxy, &at_a);
    let writer = flood(&mut client);
    let start = Instant::now();
    assert!(keepalives(&mut client, 12));
    assert!(start.elapsed() > LIMIT * 2);
    assert!(!writer.is_finished(), "the connection never filled up");
    assert_all_arrive(&joined);
    writer.join().unwrap();
    assert!(!joined.outbound.is_closed());
    proxy.shutdown();
}

/// The player is moved to another server while held: the old one gets everything sent before,
/// the new one nothing of it.
#[test]
fn a_held_client_switches_the_server() {
    let ((a, at_a), (b, at_b)) = (server(), server());
    let proxy = proxy([&a, &b]);
    let (mut client, joined) = join(&proxy, &at_a);
    let writer = flood(&mut client);
    assert!(keepalives(&mut client, 8));
    assert!(!writer.is_finished(), "the connection never filled up");
    proxy.console("send Alice b");
    at_b.logins.recv_timeout(TIMEOUT).unwrap().admit(false);
    assert!(!keepalives(&mut client, usize::MAX));
    std::thread::scope(|scope| {
        scope.spawn(|| assert_all_arrive(&joined));
        writer.join().unwrap();
        client.send(&ConfigurationAcknowledged).unwrap();
        client.configure().unwrap();
        let moved = arrive(&at_b);
        assert!(keepalives(&mut client, 1));
        let mut taken = Vec::new();
        moved.inbound.take(usize::MAX, &mut taken).unwrap();
        assert!(taken.is_empty(), "{} for the old server", taken.len());
    });
    proxy.shutdown();
}

/// A client that leaves while held: the server still gets everything, then the end.
#[test]
fn a_held_client_leaves() {
    let ((a, at_a), (b, _at_b)) = (server(), server());
    let proxy = proxy([&a, &b]);
    let (mut client, joined) = join(&proxy, &at_a);
    let writer = flood(&mut client);
    assert!(keepalives(&mut client, 8));
    assert!(!writer.is_finished(), "the connection never filled up");
    // The world goes on until the client got rid of everything, then stands still again.
    let mut early = Vec::new();
    while !writer.is_finished() {
        let _ = joined.inbound.take(usize::MAX, &mut early);
        std::thread::sleep(Duration::from_millis(1));
    }
    writer.join().unwrap();
    client
        .stream_mut()
        .shutdown(std::net::Shutdown::Write)
        .unwrap();
    std::thread::sleep(LIMIT / 2);
    let deadline = Instant::now() + TIMEOUT;
    while joined.inbound.take(usize::MAX, &mut early).is_ok() {
        assert!(Instant::now() < deadline, "the leave was not noticed");
        std::thread::sleep(Duration::from_millis(1));
    }
    let numbers: Vec<u32> = early
        .iter()
        .filter_map(|i| match &i.packet {
            ServerboundPlay::CustomPayload(p) if p.channel.as_str() == "test:numbered" => {
                Some(u32::from_be_bytes(p.data.0[..4].try_into().unwrap()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(numbers.len(), (0..SENT).len());
    assert!(numbers.is_sorted());
    assert!(joined.outbound.is_closed());
    proxy.shutdown();
}
