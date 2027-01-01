use std::time::{Duration, Instant};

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
