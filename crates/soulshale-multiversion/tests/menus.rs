//! Menus and signs of older clients. The data values of menus (`container_set_data`): 26.3 gave the
//! brewing stand two more and 1.21.2 the smithing table its first, and a client disconnects or
//! reports an error at an index its menu does not have.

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

/// The menu packets of one version.
struct Menus {
    menus: Value,
    packets: Value,
}

impl Menus {
    fn load(dir: &str) -> Self {
        Self {
            menus: json(&format!("{dir}/registries.json"))["minecraft:menu"]["entries"].take(),
            packets: json(&format!("{dir}/packets.json"))["play"]["clientbound"].take(),
        }
    }

    fn id(list: &Value, name: &str) -> Vec<u8> {
        let mut entries = list.as_array().unwrap().iter();
        let id = entries.position(|e| e.as_str() == Some(name)).expect(name);
        let mut out = Vec::new();
        write_varint(&mut out, i32::try_from(id).unwrap());
        out
    }

    /// Opens `menu` as container 5, without the title.
    fn open(&self, menu: &str) -> Vec<u8> {
        let mut out = Self::id(&self.packets, "minecraft:open_screen");
        out.push(5);
        out.extend(Self::id(&self.menus, menu));
        out
    }

    /// Value `index` of data slot `index` of container 5.
    fn data(&self, index: u8) -> Vec<u8> {
        let mut out = Self::id(&self.packets, "minecraft:container_set_data");
        out.extend([5, 0, index, 0, index]);
        out
    }
}

#[test]
fn a_client_gets_only_the_data_values_its_menu_has() {
    // An empty text component in network NBT.
    let title = [8, 0, 0];
    let new = Menus::load("data/vanilla");
    for (dir, protocol, brewing) in [
        ("1.20.1", 763, 2),
        ("1.20.2", 764, 2),
        ("1.20.4", 765, 2),
        ("1.20.6", 766, 2),
        ("1.21.1", 767, 2),
        ("1.21.8", 772, 2),
        ("26.1.2", 775, 2),
        ("26.2", 776, 2),
        ("26.3", 777, 4),
        ("26.4", 778, 4),
    ] {
        let old = Menus::load(&format!("data/multiversion/{dir}"));
        let (_, mut c) = Accepted::all()
            .adapter(protocol, State::Play)
            .expect("supported")
            .split();
        let mut cb = |b: &[u8]| c.translate(b).expect("translates").map(<[u8]>::to_vec);
        let smithing = u8::from(protocol >= 768);
        // The furnace at the end has the same container id: all four pass again.
        for (menu, values) in [
            ("minecraft:brewing_stand", brewing),
            ("minecraft:smithing", smithing),
            ("minecraft:furnace", 4),
        ] {
            let opened = cb(&[new.open(menu), title.to_vec()].concat()).expect("opens");
            assert!(opened.starts_with(&old.open(menu)), "{dir} {menu}");
            for index in 0..if menu == "minecraft:smithing" { 1 } else { 4 } {
                let want = (index < values).then(|| old.data(index));
                assert_eq!(cb(&new.data(index)), want, "{dir} {menu} {index}");
            }
        }
    }
}

#[test]
fn horse_screens_count_all_slots_before_1_21() {
    let new = Menus::load("data/vanilla");
    let sent = [
        Menus::id(&new.packets, "minecraft:mount_screen_open"),
        vec![5, 5, 0, 0, 0, 9],
    ]
    .concat();
    for (dir, protocol, size) in [("1.20.1", 763, 17), ("1.20.6", 766, 17), ("1.21.1", 767, 5)] {
        let old = Menus::load(&format!("data/multiversion/{dir}"));
        let want = [
            Menus::id(&old.packets, "minecraft:horse_screen_open"),
            vec![5, size, 0, 0, 0, 9],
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

#[test]
fn sign_lines_are_json_before_1_21_5() {
    use soulshale_nbt::{Compound, List, Tag};
    let sign = |lines: [Tag; 4]| {
        let mut text = Compound::new();
        text.insert("messages", Tag::List(List(lines.into())));
        text.insert("color", Tag::String("red".to_owned()));
        let mut root = Compound::new();
        root.insert("front_text", Tag::Compound(text));
        let mut out = Vec::new();
        soulshale_nbt::write::write_network_compound(&root, &mut out).unwrap();
        out
    };
    let string = |s: &str| Tag::String(s.to_owned());
    let mut bold = Compound::new();
    bold.insert("text", string("two"));
    bold.insert("bold", Tag::Byte(1));
    let new_text = sign([
        string("one line"),
        Tag::Compound(bold),
        string(""),
        string("a \"b\""),
    ]);
    let old_text = sign([
        string("\"one line\""),
        string(r#"{"text":"two","bold":true}"#),
        string("\"\""),
        string(r#""a \"b\"""#),
    ]);
    let packet = |dir: &str, nbt: &[u8]| {
        let kinds = json(&format!("{dir}/registries.json"));
        [
            Menus::id(&Menus::load(dir).packets, "minecraft:block_entity_data"),
            vec![0; 8],
            Menus::id(
                &kinds["minecraft:block_entity_type"]["entries"],
                "minecraft:sign",
            ),
            nbt.to_vec(),
        ]
        .concat()
    };
    for (dir, protocol, json) in [
        ("1.20.2", 764, true),
        ("1.21.4", 769, true),
        ("1.21.5", 770, false),
    ] {
        let (_, mut c) = Accepted::all()
            .adapter(protocol, State::Play)
            .expect("supported")
            .split();
        let got = c
            .translate(&packet("data/vanilla", &new_text))
            .expect("translates")
            .map(<[u8]>::to_vec);
        let text = if json { &old_text } else { &new_text };
        let want = packet(&format!("data/multiversion/{dir}"), text);
        assert_eq!(got, Some(want), "{dir}");
    }
}
