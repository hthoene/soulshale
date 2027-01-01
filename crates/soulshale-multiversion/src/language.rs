//! Texts an older client lacks: a translation key it does not know shows as the raw key, one
//! whose arguments changed as nonsense. Such a key becomes the client's own one with the same
//! text where there is one; the others get the server's English text as their `fallback`. Texts
//! are network NBT wherever a packet has one, so the keys are found like hover events
//! ([`crate::hover`]): one pass before the steps, only for versions that lack a key.

use std::sync::{Arc, LazyLock};

use memchr::memmem::Finder;
use soulshale_protocol::text::Language;

use crate::generated::language::{ENTRIES, KEYS, PROTOCOLS};

/// A string entry `translate` in NBT: tag type, name length, name. Its length and text follow.
const KEY: &[u8] = b"\x08\x00\x09translate";

/// Finds [`KEY`]: each packet is searched.
static FINDER: LazyLock<Finder<'static>> = LazyLock::new(|| Finder::new(KEY));
/// A string entry `fallback`.
const FALLBACK: &[u8] = b"\x08\x00\x08fallback";

/// The keys a connection's client lacks, and the server's English texts (none on a proxy).
#[derive(Debug, Default)]
pub(crate) struct Texts {
    version: u32,
    english: Option<Arc<Language>>,
}

impl Texts {
    pub(crate) fn new(protocol: i32, english: Option<Arc<Language>>) -> Self {
        let version = PROTOCOLS
            .iter()
            .position(|p| *p == protocol)
            .and_then(|i| 1u32.checked_shl(u32::try_from(i).ok()?))
            .filter(|bit| ENTRIES.iter().any(|e| e.3 & bit != 0))
            .unwrap_or(0);
        Self { version, english }
    }

    /// `body` (a packet of the newest version) with the keys its client knows; `None` when
    /// nothing changes.
    pub(crate) fn to_old(&self, body: &[u8]) -> Option<Vec<u8>> {
        if self.version == 0 {
            return None;
        }
        let mut out: Option<Vec<u8>> = None;
        let mut copied = 0usize;
        for at in FINDER.find_iter(body) {
            let start = at.saturating_add(KEY.len());
            let Some((key, end)) = string(body, start) else {
                continue;
            };
            let Some(instead) = instead(key, self.version) else {
                continue;
            };
            let out = out.get_or_insert_default();
            out.extend_from_slice(body.get(copied..start).unwrap_or_default());
            write(out, if instead.is_empty() { key } else { instead });
            copied = end;
            // A fallback of the sender's own (it follows the key) stays.
            let own = body.get(end..).is_some_and(|r| r.starts_with(FALLBACK));
            if !own && let Some(text) = self.english.as_ref().and_then(|l| l.get(key)) {
                out.extend_from_slice(FALLBACK);
                write(out, text);
            }
        }
        let mut out = out?;
        out.extend_from_slice(body.get(copied..).unwrap_or_default());
        Some(out)
    }
}

/// The string at `at` and where it ends.
fn string(body: &[u8], at: usize) -> Option<(&str, usize)> {
    let text = at.checked_add(2)?;
    let len = u16::from_be_bytes(body.get(at..text)?.try_into().ok()?);
    let end = text.checked_add(usize::from(len))?;
    Some((std::str::from_utf8(body.get(text..end)?).ok()?, end))
}

/// Writes a key or text as an NBT string.
fn write(out: &mut Vec<u8>, text: &str) {
    let tag = soulshale_nbt::Tag::String(text.to_owned());
    let mut bytes = Vec::new();
    // The network form of a string: its type, then the string.
    if soulshale_nbt::write::write_network(&tag, &mut bytes).is_ok() {
        out.extend_from_slice(bytes.get(1..).unwrap_or_default());
    } else {
        out.extend_from_slice(&[0, 0]);
    }
}

/// What replaces `key` for the version of bit `version`: `None` if its client knows the key, an
/// empty string if it has none with that text.
fn instead(key: &str, version: u32) -> Option<&'static str> {
    let name = |&(start, len, _, _): &(u32, u16, u16, u32)| {
        let start = usize::try_from(start).unwrap_or(usize::MAX);
        KEYS.get(start..start.saturating_add(usize::from(len)))
            .unwrap_or_default()
    };
    let first = ENTRIES.partition_point(|e| name(e) < key);
    let entry = ENTRIES
        .get(first..)?
        .iter()
        .take_while(|e| name(e) == key)
        .find(|e| e.3 & version != 0)?;
    let start = usize::try_from(entry.0)
        .ok()?
        .checked_add(usize::from(entry.1))?;
    KEYS.get(start..start.checked_add(usize::from(entry.2))?)
}
