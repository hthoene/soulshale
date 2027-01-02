use std::time::{Duration, Instant};

use soulshale_protocol::packets::common::ClientInfo;
use soulshale_protocol::packets::play::serverbound as psb;
use soulshale_protocol::sets::ServerboundPlay;
use soulshale_protocol::{Backpressure, Inbound};

use crate::conn::keepalive::tests::{join, next_keepalive, start};
use crate::{Joined, NetConfig};

const INTERVAL: Duration = Duration::from_millis(300);
const SENT: usize = 200;
const LIMIT: usize = 8;

fn config() -> NetConfig {
    NetConfig {
        bind: ([127, 0, 0, 1], 0).into(),
        online_mode: false,
        keepalive_interval: INTERVAL,
        keepalive_timeout: INTERVAL,
        read_timeout: INTERVAL.saturating_mul(2),
        inbound_backpressure: Backpressure {
            packets: LIMIT,
            bytes: 0,
        },
        ..NetConfig::default()
    }
}

/// Takes `n` packets like a world that ticks.
fn take(joined: &Joined, n: usize) -> Vec<Inbound> {
    let mut all = Vec::new();
    let start = Instant::now();
    while all.len() < n && start.elapsed() < Duration::from_secs(20) {
        let mut taken = Vec::new();
        let _ = joined.inbound.take(usize::MAX, &mut taken);
        assert!(taken.len() <= LIMIT, "more waited than the limit");
        all.append(&mut taken);
        std::thread::sleep(Duration::from_millis(5));
    }
    all
}

fn slots(packets: &[Inbound]) -> Vec<usize> {
    packets
        .iter()
        .map(|i| match &i.packet {
            ServerboundPlay::SetCarriedItem(p) => usize::try_from(p.slot).expect("slot"),
            other => panic!("{other:?}"),
        })
        .collect()
}

/// A playing client sends its tick end, its move and the answer to an anti-cheat's ping in each
/// tick: on a server that stands still for half a minute it is read on, as on Paper. What waits
/// stays bounded, with room for what a held client sent before it left.
#[test]
fn a_stall_of_the_server_holds_no_playing_client() {
    let config = NetConfig::default();
    let Backpressure { packets, bytes } = config.inbound_backpressure;
    assert!(packets >= 3 * 20 * 30, "{packets}");
    assert!(packets <= config.max_inbound_packets / 2);
    assert!((1..=256 << 10).contains(&bytes));
}

/// A world that stands still for several times the timeouts: the client gets its keepalives, its
/// answers behind the waiting packets count, and every packet arrives once and in order.
#[test]
fn a_held_client_loses_nothing_and_stays() {
    let (network, arrivals) = start(config());
    let (mut client, joined) = join(&network, &arrivals, "Held");
    for slot in 0..SENT {
        let slot = i16::try_from(slot).expect("slot");
        client.send(&psb::SetCarriedItem { slot }).expect("sent");
    }
    for _ in 0..4 {
        let id = next_keepalive(&mut client);
        client.send(&psb::KeepAlive { id }).expect("answered");
    }
    assert!(!joined.outbound.is_closed());
    let packets = take(&joined, SENT);
    assert_eq!(slots(&packets), (0..SENT).collect::<Vec<_>>());
    // The timeouts hold again: a client that answers stays, a silent one is dropped.
    let id = next_keepalive(&mut client);
    client.send(&psb::KeepAlive { id }).expect("answered");
    assert!(!joined.outbound.is_closed());
    std::thread::sleep(INTERVAL * 5);
    assert!(joined.outbound.is_closed(), "a silent client stays");
    network.shutdown();
}

/// A client that leaves while it is held: the world still gets what it sent, then its end.
#[test]
fn a_held_client_that_leaves_is_noticed() {
    let (network, arrivals) = start(config());
    let (mut client, joined) = join(&network, &arrivals, "Gone");
    for slot in 0..SENT {
        let slot = i16::try_from(slot).expect("slot");
        client.send(&psb::SetCarriedItem { slot }).expect("sent");
    }
    std::thread::sleep(Duration::from_millis(100));
    assert!(!joined.outbound.is_closed());
    drop(client);
    let end = Instant::now() + Duration::from_secs(5);
    while !joined.outbound.is_closed() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(joined.outbound.is_closed(), "the world took nothing");
    let mut packets = Vec::new();
    assert!(joined.inbound.take(usize::MAX, &mut packets).is_err());
    assert_eq!(slots(&packets), (0..SENT).collect::<Vec<_>>());
    network.shutdown();
}

/// A restart that keeps the players takes a held one along at once, unread packets included.
#[test]
fn a_held_client_is_handed_over() {
    let (network, arrivals) = start(config());
    let (mut client, joined) = join(&network, &arrivals, "Moved");
    for slot in 0..SENT {
        let slot = i16::try_from(slot).expect("slot");
        client.send(&psb::SetCarriedItem { slot }).expect("sent");
    }
    std::thread::sleep(Duration::from_millis(100));
    let began = Instant::now();
    let package = network.hand_over(soulshale_protocol::text::Component::text("restart"));
    assert_eq!(package.players(), 1);
    assert!(began.elapsed() < Duration::from_secs(3));
    let mut packets = Vec::new();
    assert!(joined.inbound.take(usize::MAX, &mut packets).is_err());
    assert_eq!(slots(&packets), (0..LIMIT).collect::<Vec<_>>());
    network.shutdown();
}

/// A client that left: writing to it fails before the server read what it sent last. All of it
/// reaches the world, then the player's end, also while its side of the stream stays open.
#[test]
fn what_a_lost_client_sent_before_is_still_handled() {
    use soulshale_protocol::frame::encode_body;
    use soulshale_protocol::packets::{configuration, handshake, login, play};
    use soulshale_protocol::types::{GameProfile, Uuid};
    let (network, arrivals) = start(config());
    let (id, name) = (Uuid::offline("Lost"), "Lost".to_owned());
    let profile = GameProfile {
        id,
        name: name.clone(),
        properties: Vec::new(),
    };
    let crate::VirtualConnection {
        to_server,
        from_server,
    } = network.open_virtual(profile, ([127, 0, 0, 1], 0).into());
    let client = configuration::serverbound::ClientInformation(ClientInfo::default());
    let mut sent = vec![
        encode_body(&handshake::Intention {
            protocol_version: soulshale_protocol::PROTOCOL_VERSION,
            host: "localhost".to_owned(),
            port: 25565,
            intent: handshake::Intent::Login,
        }),
        encode_body(&login::Hello {
            name,
            profile_id: id,
        }),
        encode_body(&login::LoginAcknowledged),
        encode_body(&client),
        encode_body(&configuration::serverbound::SelectKnownPacks { packs: Vec::new() }),
        encode_body(&configuration::serverbound::FinishConfiguration),
    ];
    for slot in 0..SENT {
        let slot = i16::try_from(slot).expect("slot");
        sent.push(encode_body(&psb::SetCarriedItem { slot }));
    }
    for body in sent {
        to_server.blocking_send(body).expect("sent");
    }
    arrivals.logins.recv().expect("login").admit(false);
    let joined = arrivals.joins.recv().expect("joined");
    drop(from_server);
    while !joined.outbound.is_closed() {
        let time = 1;
        joined
            .outbound
            .send(&play::clientbound::PongResponse { time });
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut packets = Vec::new();
    let end = Instant::now() + Duration::from_secs(20);
    while joined.inbound.take(usize::MAX, &mut packets).is_ok() {
        assert!(Instant::now() < end, "the player never leaves");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(slots(&packets), (0..SENT).collect::<Vec<_>>());
    drop(to_server);
    network.shutdown();
}
