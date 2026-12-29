//! `explode` down every step from 1.21.2 on: 1.21.9 added the radius, the block count and the list
//! of block particles. An older client refuses a packet with bytes left over, a newer one reads the
//! list with its own particle ids.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "tests may unwrap and index the values they build"
)]

use serde_json::Value;
use soulshale_multiversion::{Accepted, State};
use soulshale_protocol::codec::write_varint;

fn json(path: &str) -> Value {
    let p = soulshale_multiversion::data_paths::file(path);
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

/// The ids of one version, as VarInts.
struct Ids {
    registries: Value,
    packets: Value,
}

impl Ids {
    fn load(dir: &str) -> Self {
        Self {
            registries: json(&format!("{dir}/registries.json")),
            packets: json(&format!("{dir}/packets.json")),
        }
    }

    fn id(list: &Value, name: &str, add: i32) -> Vec<u8> {
        let mut entries = list.as_array().unwrap().iter();
        let id = entries.position(|e| e.as_str() == Some(name)).expect(name);
        let mut out = Vec::new();
        write_varint(&mut out, i32::try_from(id).unwrap().saturating_add(add));
        out
    }

    fn packet(&self) -> Vec<u8> {
        Self::id(&self.packets["play"]["clientbound"], "minecraft:explode", 0)
    }

    fn particle(&self, name: &str) -> Vec<u8> {
        let list = &self.registries["minecraft:particle_type"]["entries"];
        Self::id(list, name, 0)
    }

    /// The sound as a holder: the id + 1.
    fn sound(&self) -> Vec<u8> {
        let list = &self.registries["minecraft:sound_event"]["entries"];
        Self::id(list, "minecraft:entity.generic.explode", 1)
    }

    /// Two block particles: particle, scaling, speed, weight.
    fn block_particles(&self) -> Vec<u8> {
        let mut out = vec![2];
        for name in ["minecraft:poof", "minecraft:smoke"] {
            out.extend(self.particle(name));
            out.extend(0.5f32.to_be_bytes());
            out.extend(1.0f32.to_be_bytes());
            out.push(1);
        }
        out
    }
}

#[test]
fn block_particles_from_1_21_9_on_with_the_ids_of_the_version() {
    let mut center = Vec::new();
    for c in [1.0f64, 2.0, 3.0] {
        center.extend(c.to_be_bytes());
    }
    let mut size = 4.0f32.to_be_bytes().to_vec();
    size.extend(9i32.to_be_bytes());
    let new = Ids::load("data/vanilla");
    let sent = [
        new.packet(),
        center.clone(),
        size.clone(),
        vec![1],
        new.particle("minecraft:explosion"),
        vec![1],
        new.sound(),
        new.block_particles(),
    ]
    .concat();
    for (dir, protocol, list) in [
        ("1.21.3", 768, false),
        ("1.21.4", 769, false),
        ("1.21.5", 770, false),
        ("1.21.6", 771, false),
        ("1.21.8", 772, false),
        ("1.21.10", 773, true),
        ("1.21.11", 774, true),
        ("26.1.2", 775, true),
    ] {
        let old = Ids::load(&format!("data/multiversion/{dir}"));
        let mut want = [old.packet(), center.clone()].concat();
        if list {
            want.extend(&size);
        }
        want.push(0); // no knockback
        want.extend(old.particle("minecraft:explosion"));
        want.extend(old.sound());
        if list {
            want.extend(old.block_particles());
        }
        let (_, mut c) = Accepted::all()
            .adapter(protocol, State::Play)
            .expect("supported")
            .split();
        let got = c.translate(&sent).expect("translates").map(<[u8]>::to_vec);
        assert_eq!(got, Some(want), "{dir}");
    }
}
