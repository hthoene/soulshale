//! `add_entity_motion` down to every older version: at once and exactly once, unseen and
//! unheard, and apart from the `explode` that may follow.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "tests may unwrap and index the values they build"
)]

use serde_json::Value;
use soulshale_multiversion::{Accepted, ClientboundHalf, State};
use soulshale_protocol::codec::{Reader, write_str, write_varint};

const PLAYER: i32 = 5;
const VERSIONS: [&str; 15] = [
    "26.3", "26.2", "26.1.2", "1.21.11", "1.21.10", "1.21.8", "1.21.6", "1.21.5", "1.21.4",
    "1.21.3", "1.21.1", "1.20.6", "1.20.4", "1.20.2", "1.20.1",
];

fn json(path: &str) -> Value {
    let p = soulshale_multiversion::data_paths::file(path);
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn index(list: &Value, name: &str) -> i32 {
    let name = format!("minecraft:{name}");
    let at = list.as_array().unwrap().iter().position(|e| *e == *name);
    i32::try_from(at.unwrap_or_else(|| panic!("no {name}"))).unwrap()
}

/// A client in the world, and the ids of both sides.
struct Client {
    protocol: i32,
    half: ClientboundHalf,
    old_packets: Value,
    old: Value,
    new_packets: Value,
    new: Value,
}

impl Client {
    fn join(dir: &str) -> Self {
        let version = std::fs::read_to_string(soulshale_multiversion::data_paths::file(&format!(
            "data/multiversion/{dir}/version.toml"
        )))
        .unwrap();
        let protocol = version
            .lines()
            .find_map(|l| l.strip_prefix("protocol = "))
            .unwrap()
            .parse()
            .unwrap();
        let mut client = Self {
            protocol,
            half: Accepted::all()
                .adapter(protocol, State::Play)
                .expect("supported")
                .split()
                .1,
            old_packets: json(&format!("data/multiversion/{dir}/packets.json")),
            old: json(&format!("data/multiversion/{dir}/registries.json")),
            new_packets: json("data/vanilla/packets.json"),
            new: json("data/vanilla/registries.json"),
        };
        let mut login = PLAYER.to_be_bytes().to_vec();
        login.extend([0, 1]);
        write_str(&mut login, "minecraft:overworld");
        login.extend([20, 2, 2, 0, 1, 0, 0]);
        write_str(&mut login, "minecraft:overworld");
        login.extend([1, 0, 0, 0, 0, 63, 1, 0]);
        client.send("login", &login).expect("login");
        client
    }

    fn send(&mut self, name: &str, fields: &[u8]) -> Option<Vec<u8>> {
        let mut body = Vec::new();
        write_varint(
            &mut body,
            index(&self.new_packets["play"]["clientbound"], name),
        );
        body.extend_from_slice(fields);
        self.half
            .translate(&body)
            .expect("translates")
            .map(<[u8]>::to_vec)
    }

    fn spawn(&mut self, entity: i32, kind: &str) {
        let mut add = Vec::new();
        write_varint(&mut add, entity);
        add.extend([0x11; 16]);
        write_varint(
            &mut add,
            index(&self.new["minecraft:entity_type"]["entries"], kind),
        );
        add.extend([0; 24 + 5]);
        self.send("add_entity", &add).expect("sent");
    }

    /// Pushes `entity` by about (1, -0.5, 0).
    fn push(&mut self, entity: i32) -> Option<Vec<u8>> {
        // 15 bits per component, low ones first after three bits of scale 1.
        let packed: u64 = 1 | (32766 << 3) | (8192 << 18) | (16383 << 33);
        let b = packed.to_le_bytes();
        let mut fields = Vec::new();
        write_varint(&mut fields, entity);
        fields.extend([b[0], b[1], b[5], b[4], b[3], b[2]]);
        self.send("add_entity_motion", &fields)
    }

    /// Reads an `explode` of this version: its centre and knockback. Asserts that one with
    /// `silent` has neither particle nor sound.
    fn explode(&self, body: &[u8], silent: bool) -> ([f64; 3], [f64; 3]) {
        let mut r = Reader::new(body);
        let id = index(&self.old_packets["play"]["clientbound"], "explode");
        assert_eq!(r.varint().unwrap(), id);
        let center = [(); 3].map(|()| r.f64().unwrap());
        let mut knockback = [0.0; 3];
        if self.protocol >= 768 {
            if self.protocol >= 773 {
                r.skip(8).unwrap();
            }
            if r.u8().unwrap() != 0 {
                knockback = [(); 3].map(|()| r.f64().unwrap());
            }
        } else {
            let power = r.f32().unwrap();
            assert!((power < 2.0) == silent, "the emitter only for explosions");
            assert_eq!(r.varint().unwrap(), 0, "blocks");
            knockback = [(); 3].map(|()| f64::from(r.f32().unwrap()));
            if self.protocol >= 765 {
                r.varint().unwrap();
            }
        }
        if silent && self.protocol >= 765 {
            let entries = |registry: &str| &self.old[registry]["entries"];
            let mut end = Vec::new();
            let particles = if self.protocol >= 768 { 1 } else { 2 };
            for _ in 0..particles {
                write_varint(&mut end, index(entries("minecraft:particle_type"), "block"));
                end.push(0); // air
            }
            if self.protocol >= 766 {
                let empty = index(entries("minecraft:sound_event"), "intentionally_empty");
                write_varint(&mut end, empty.saturating_add(1));
            } else {
                write_str(&mut end, "minecraft:intentionally_empty");
                end.push(0);
            }
            if self.protocol >= 773 {
                end.push(0); // block particles
            }
            if self.protocol >= 777 {
                end.push(0); // the sound does not play
            }
            assert_eq!(r.rest(), end);
        }
        (center, knockback)
    }
}

fn assert_push(got: [f64; 3]) {
    for (a, b) in got.into_iter().zip([1.0, -0.5, 0.0]) {
        assert!((a - b).abs() < 1.0e-3, "{got:?}");
    }
}

/// Each push of the client's own player arrives by itself, silent and far from any player, and
/// a following explosion does not repeat it.
#[test]
fn pushes_of_the_own_player_arrive_at_once() {
    for dir in VERSIONS {
        println!("{dir}");
        let mut client = Client::join(dir);
        for _ in 0..2 {
            let sent = client.push(PLAYER).expect("sent at once");
            let (center, push) = client.explode(&sent, true);
            assert!(center[1] < -2.0e7, "{center:?}");
            assert_push(push);
        }
        let mut explosion: Vec<u8> = [1.0f64, 2.0, 3.0]
            .iter()
            .flat_map(|c| c.to_be_bytes())
            .collect();
        explosion.extend(4.0f32.to_be_bytes());
        // Block count, no particle, no sound, no block particles.
        explosion.extend([0, 0, 0, 0, 0, 0, 0]);
        let sent = client.send("explode", &explosion).expect("sent");
        let (center, push) = client.explode(&sent, false);
        assert_eq!((center, push), ([1.0, 2.0, 3.0], [0.0; 3]));
    }
}

/// A steered boat is pushed where the client can add to its motion, everything else never.
#[test]
fn pushes_of_a_boat() {
    for dir in VERSIONS {
        println!("{dir}");
        let mut client = Client::join(dir);
        client.spawn(8, "oak_boat");
        client.spawn(9, "bamboo_chest_raft");
        client.spawn(10, "horse");
        assert_eq!(client.push(10), None);
        assert_eq!(client.push(11), None);
        for entity in [8, 9] {
            let sent = client.push(entity);
            assert_eq!(sent.is_some(), client.protocol >= 771);
            let Some(sent) = sent else { continue };
            let mut r = Reader::new(&sent);
            let id = index(
                &client.old_packets["play"]["clientbound"],
                "teleport_entity",
            );
            assert_eq!(r.varint().unwrap(), id);
            assert_eq!(r.varint().unwrap(), entity);
            assert_eq!(r.take(24).unwrap(), [0; 24]);
            assert_push([(); 3].map(|()| r.f64().unwrap()));
            assert_eq!(r.rest(), [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0]);
        }
    }
}
