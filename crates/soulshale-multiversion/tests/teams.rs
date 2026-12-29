//! `set_player_team` for the clients that read its texts as JSON (before 1.20.3).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "tests may unwrap and index the values they build"
)]

use serde_json::Value;
use soulshale_multiversion::{Accepted, State};
use soulshale_protocol::codec::{write_str, write_varint};

/// The id of `set_player_team` and the team name.
fn start(dir: &str) -> Vec<u8> {
    let p = soulshale_multiversion::data_paths::file(&format!("{dir}/packets.json"));
    let json: Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
    let mut packets = json["play"]["clientbound"].as_array().unwrap().iter();
    let id = packets.position(|e| e.as_str() == Some("minecraft:set_player_team"));
    let mut out = Vec::new();
    write_varint(&mut out, i32::try_from(id.unwrap()).unwrap());
    write_str(&mut out, "red");
    out
}

#[test]
fn teams_reach_clients_with_json_texts() {
    let nbt = |s: &str| [&[8, 0, u8::try_from(s.len()).unwrap()], s.as_bytes()].concat();
    let mut sent = start("data/vanilla");
    sent.push(0); // create
    for text in ["Red", "[", "]"] {
        sent.extend(nbt(text));
    }
    sent.extend([1, 2]); // never, push other teams
    sent.extend([1, 12]); // colour red
    sent.extend([3, 0]); // options, no players
    for (dir, protocol) in [("1.20.1", 763), ("1.20.2", 764)] {
        let mut want = start(&format!("data/multiversion/{dir}"));
        want.push(0);
        write_str(&mut want, r#""Red""#);
        want.push(3);
        write_str(&mut want, "never");
        write_str(&mut want, "pushOtherTeams");
        want.push(12);
        write_str(&mut want, r#""[""#);
        write_str(&mut want, r#""]""#);
        want.push(0);
        let (_, mut c) = Accepted::all()
            .adapter(protocol, State::Play)
            .expect("supported")
            .split();
        let got = c.translate(&sent).expect("translates").map(<[u8]>::to_vec);
        assert_eq!(got, Some(want), "{dir}");
    }
}
