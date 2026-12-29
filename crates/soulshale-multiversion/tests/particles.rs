//! `level_particles` of the particles whose options changed: those 26.4 added (a client before it
//! has none and refuses a packet with bytes left over), and the kind of target a vibration flies to.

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

#[test]
fn vibration_targets_are_ids_from_1_20_3_on() {
    let particle = "minecraft:vibration";
    // To the block at the origin, 10 ticks.
    let target = [vec![0; 8], vec![10]].concat();
    let sent = [
        start("data/vanilla", particle),
        vec![0],
        target.clone(),
        vec![0; 2 + 3 * 8 + 6 * 4],
        vec![3, 0],
    ]
    .concat();
    let name = [&[15], b"minecraft:block".as_slice()].concat();
    for (dir, protocol, kind) in [
        ("1.20.1", 763, name.clone()),
        ("1.20.2", 764, name),
        ("1.20.4", 765, vec![0]),
    ] {
        let want = [
            start(&format!("data/multiversion/{dir}"), particle),
            // Flag, position, spread, speed; the count as an int.
            vec![0; 1 + 3 * 8 + 4 * 4],
            vec![0, 0, 0, 3],
            kind,
            target.clone(),
        ]
        .concat();
        let (_, mut c) = Accepted::all()
            .adapter(protocol, State::Play)
            .expect("supported")
            .split();
        let got = c.translate(&sent).expect("translates").map(<[u8]>::to_vec);
        assert_eq!(got, Some(want), "{dir}");
    }
}
