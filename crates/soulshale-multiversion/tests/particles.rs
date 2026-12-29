//! `level_particles` of the particles whose options 26.4 added: a client before it has none and
//! refuses a packet with bytes left over.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "tests may unwrap and index the values they build"
)]

use serde_json::Value;
use soulshale_multiversion::{Accepted, State};
use soulshale_protocol::codec::write_varint;

fn id(file: &str, list: &[&str], name: &str) -> Vec<u8> {
    let p = soulshale_multiversion::data_paths::file(file);
    let json: Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
    let list = list.iter().fold(&json, |v, k| &v[*k]);
    let mut entries = list.as_array().unwrap().iter();
    let id = entries.position(|e| e.as_str() == Some(name)).expect(name);
    let mut out = Vec::new();
    write_varint(&mut out, i32::try_from(id).unwrap());
    out
}

fn start(dir: &str, particle: &str) -> Vec<u8> {
    let packet = id(
        &format!("{dir}/packets.json"),
        &["play", "clientbound"],
        "minecraft:level_particles",
    );
    let types = ["minecraft:particle_type", "entries"];
    let kind = id(&format!("{dir}/registries.json"), &types, particle);
    [packet, kind].concat()
}

#[test]
fn bubble_column_options_only_from_26_4_on() {
    // Two flags, position, spread, speed per axis, count, randomization.
    let rest = [vec![0; 2 + 3 * 8 + 6 * 4], vec![3, 0]].concat();
    for particle in ["minecraft:current_down", "minecraft:bubble_column_up"] {
        let radius = 0.5f32.to_be_bytes();
        let sent = [
            start("data/vanilla", particle),
            radius.to_vec(),
            rest.clone(),
        ]
        .concat();
        for (dir, protocol, options) in [("26.3", 777, false), ("26.4", 778, true)] {
            let mut want = start(&format!("data/multiversion/{dir}"), particle);
            if options {
                want.extend(radius);
            }
            want.extend(&rest);
            let (_, mut c) = Accepted::all()
                .adapter(protocol, State::Play)
                .expect("supported")
                .split();
            let got = c.translate(&sent).expect("translates").map(<[u8]>::to_vec);
            assert_eq!(got, Some(want), "{dir} {particle}");
        }
    }
}
