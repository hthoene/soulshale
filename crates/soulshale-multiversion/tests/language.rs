//! Texts whose translation key an older client does not know, or knows with other arguments.

#![allow(clippy::unwrap_used, reason = "tests may unwrap the values they build")]

use std::sync::Arc;

use soulshale_multiversion::{Accepted, State};
use soulshale_nbt::{Budget, Compound, List, Tag, read::read_network};
use soulshale_protocol::codec::{Reader, write_varint};
use soulshale_protocol::ids::play::clientbound as cb;
use soulshale_protocol::text::Language;

/// The key and fallback of `key` as a client of `protocol` gets it inside another text.
fn seen(protocol: i32, key: &str) -> (String, Option<String>) {
    let english = r#"{"commands.item.entity.replace.success.single.known_item": "Replaced %s on %s with %s",
        "commands.spawnpoint.success.single": "Set %s", "attribute.name.armor": "Armor"}"#;
    let inner = Compound::new()
        .with("translate", key)
        .with("with", List(vec![Tag::from("a")]));
    let text = Compound::new()
        .with("text", "")
        .with("extra", List(vec![Tag::Compound(inner)]));
    let mut body = Vec::new();
    write_varint(&mut body, cb::SET_TITLE_TEXT);
    soulshale_nbt::write::write_network(&Tag::Compound(text), &mut body).unwrap();
    let accepted = Accepted::all().with_language(Arc::new(Language::from_json(english).unwrap()));
    let (_, mut half) = accepted.adapter(protocol, State::Play).unwrap().split();
    let out = half.translate(&body).unwrap().unwrap().to_vec();
    let mut r = Reader::new(&out);
    r.varint().unwrap();
    let read = read_network(&mut r.rest(), &mut Budget::network());
    let read = read.unwrap().unwrap();
    let extra = read.as_compound().unwrap().get("extra");
    let Some(Tag::List(extra)) = extra else {
        unreachable!("the texts inside stay a list");
    };
    let inner = extra.0.first().and_then(Tag::as_compound).unwrap();
    assert!(inner.get("with").is_some());
    let field = |name: &str| inner.get(name).and_then(Tag::as_str).map(str::to_owned);
    (field("translate").unwrap(), field("fallback"))
}

#[test]
fn an_unknown_key_becomes_readable() {
    let protocol = |name: &str| {
        let accepted = Accepted::parse(name).unwrap();
        accepted.versions().first().unwrap().protocol
    };
    // No older key: the English text.
    let replaced = "commands.item.entity.replace.success.single.known_item";
    for version in ["1.20.4", "26.2"] {
        let (key, fallback) = seen(protocol(version), replaced);
        assert_eq!(key, replaced, "{version}");
        assert_eq!(fallback.as_deref(), Some("Replaced %s on %s with %s"));
    }
    assert_eq!(
        seen(protocol("26.3"), replaced),
        (replaced.to_owned(), None)
    );
    // An older key with the same text.
    let (key, _) = seen(protocol("1.21.1"), "attribute.name.armor");
    assert_eq!(key, "attribute.name.generic.armor");
    // Known with other arguments: a key the client does not know, with the text.
    let (key, fallback) = seen(protocol("1.21.8"), "commands.spawnpoint.success.single");
    assert_eq!(key, "commands.spawnpoint.success.single.new");
    assert_eq!(fallback.as_deref(), Some("Set %s"));
}
