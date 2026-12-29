//! `player_info_update` with a display name for the clients that read it as JSON (before 1.20.3).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "tests may unwrap and index the values they build"
)]

use serde_json::Value;
use soulshale_multiversion::{Accepted, State};
use soulshale_protocol::codec::{write_str, write_varint};

/// The packet up to the name: the display name of one player.
fn start(dir: &str) -> Vec<u8> {
    let p = soulshale_multiversion::data_paths::file(&format!("{dir}/packets.json"));
    let json: Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
    let mut packets = json["play"]["clientbound"].as_array().unwrap().iter();
    let id = packets.position(|e| e.as_str() == Some("minecraft:player_info_update"));
    let mut out = Vec::new();
    write_varint(&mut out, i32::try_from(id.unwrap()).unwrap());
    out.extend([1 << 5, 1]);
    out.extend([7; 16]);
    out.push(1);
    out
}

#[test]
fn display_names_reach_clients_with_json_texts() {
    let mut sent = start("data/vanilla");
    sent.extend([8, 0, 4]);
    sent.extend(b"Name");
    for (dir, protocol) in [("1.20.1", 763), ("1.20.2", 764)] {
        let mut want = start(&format!("data/multiversion/{dir}"));
        write_str(&mut want, r#""Name""#);
        let (_, mut c) = Accepted::all()
            .adapter(protocol, State::Play)
            .expect("supported")
            .split();
        let got = c.translate(&sent).expect("translates").map(<[u8]>::to_vec);
        assert_eq!(got, Some(want), "{dir}");
    }
}
