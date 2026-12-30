//! The translation keys the server's texts may name and older clients do not know, with what to
//! send instead. Only keys are generated: Mojang's texts never become part of a program.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use serde_json::Value;

use super::{Facts, HEADER};
use crate::Result;

/// The texts of a version ([`crate::keep::language`]).
pub(super) struct Texts {
    texts: BTreeMap<String, String>,
    /// New key → the key it was before.
    renamed: HashMap<String, String>,
}

impl Texts {
    pub(super) fn parse(json: &Value) -> Result<Self> {
        let strings = |field: &str| {
            json[field]
                .as_object()
                .ok_or_else(|| format!("language.json: no {field}"))
                .map(|o| {
                    o.iter()
                        .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                        .collect::<Vec<_>>()
                })
        };
        Ok(Self {
            texts: strings("texts")?.into_iter().collect(),
            renamed: strings("renamed")?
                .into_iter()
                .map(|(old, new)| (new, old))
                .collect(),
        })
    }

    /// The first key of each text and group (the part of a key before its first dot).
    fn by_text(&self) -> HashMap<(&str, &str), &str> {
        let mut out = HashMap::new();
        for (key, text) in &self.texts {
            out.entry((group(key), text.as_str())).or_insert(&**key);
        }
        out
    }
}

fn group(key: &str) -> &str {
    key.split('.').next().unwrap_or_default()
}

/// What a client of `old` gets instead of `key` (`text` in `new`): `None` if it knows the key,
/// `""` if only the text itself helps.
fn instead<'a>(
    (old, by_text): (&Texts, &HashMap<(&str, &str), &'a str>),
    new: &'a Texts,
    key: &str,
    text: &str,
) -> Option<&'a str> {
    let before = new.renamed.get(key).map(String::as_str);
    match old.texts.get(key) {
        // Mojang renames a key when its arguments change (`….success.new` → `….success`): the
        // client knows the key with the older arguments. The other name is unknown to it.
        Some(known) if known != text && !old.renamed.contains_key(key) => {
            before.filter(|b| !old.texts.contains_key(*b))
        }
        Some(_) => None,
        // The same text under another key has the same arguments, and is in the client's language.
        None => Some(
            before
                .filter(|b| old.texts.get(*b).is_some_and(|t| t == text))
                .or_else(|| by_text.get(&(group(key), text)).copied())
                .unwrap_or_default(),
        ),
    }
}

/// The generated module: the protocols by bit, all keys as one text, and per key and
/// replacement where they are in it with the versions they are for, sorted by key.
pub(super) fn table(kept: &[Facts], current: &Facts) -> Result<String> {
    let new = &current.language;
    let olds: Vec<_> = kept
        .iter()
        .map(|f| (&f.language, f.language.by_text()))
        .collect();
    let mut keys = String::new();
    let mut entries = String::new();
    for (key, text) in &new.texts {
        let mut rows: BTreeMap<&str, u32> = BTreeMap::new();
        for (i, (old, by_text)) in olds.iter().enumerate() {
            let bit = u32::try_from(i)
                .ok()
                .and_then(|i| 1u32.checked_shl(i))
                .ok_or("more than 32 kept versions")?;
            if let Some(other) = instead((old, by_text), new, key, text) {
                *rows.entry(other).or_default() |= bit;
            }
        }
        for (other, versions) in rows {
            let _ = writeln!(
                entries,
                "    ({}, {}, {}, {versions:#x}),",
                keys.len(),
                key.len(),
                other.len()
            );
            keys.push_str(key);
            keys.push_str(other);
        }
    }
    let protocols: Vec<i64> = kept.iter().map(|f| f.protocol).collect();
    Ok(format!(
        "{HEADER}/// The versions by bit of an entry's version mask.\n\
         pub static PROTOCOLS: &[i32] = &{protocols:?};\n\n\
         /// The keys, each followed by its replacement.\n\
         pub static KEYS: &str = {keys:?};\n\n\
         /// Where a key starts, its length, the length of its replacement (0: none), the versions.\n\
         pub static ENTRIES: &[(u32, u16, u16, u32)] = &[\n{entries}];\n"
    ))
}
