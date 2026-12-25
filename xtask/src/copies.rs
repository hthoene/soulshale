//! The check for code compiled many times, part of `cargo xtask size`: a generic function of ours
//! is compiled once for every closure or type it is called with. A long body in one that hundreds
//! of places call (a host function's way to its world) adds more to the program than a feature.
//!
//! Reads the symbols of the unstripped program (`nm`, one to two seconds) and adds up the copies of
//! each function. One with [`MIN_COPIES`] copies or more that together are larger than
//! [`MAX_BYTES`] has to stand in `size-baseline.toml` (`[copies]`), and may not grow more than
//! [`MAX_GROWTH_PERCENT`] above its entry. The way out is a thin generic function that hands its
//! closure as `&mut dyn FnMut` to a body compiled once; a hot loop that is faster with its own
//! copies stays and is recorded.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use crate::Result;

/// Fewer copies are the few types a function is meant for.
const MIN_COPIES: usize = 16;
/// What the copies of one function may take together without an entry.
const MAX_BYTES: u64 = 80_000;
/// Growth of a recorded function that fails.
const MAX_GROWTH_PERCENT: u64 = 25;

/// The bytes of every function of ours that is compiled often and is larger than [`MAX_BYTES`].
pub(crate) fn large(binary: &Path) -> Result<BTreeMap<String, u64>> {
    let out = Command::new("nm")
        .args(["-C", "-S"])
        .arg(binary)
        .output()
        .map_err(|e| format!("nm (binutils): {e}"))?;
    if !out.status.success() {
        return Err(format!("nm failed ({})", out.status));
    }
    Ok(add_up(&String::from_utf8_lossy(&out.stdout)))
}

fn add_up(symbols: &str) -> BTreeMap<String, u64> {
    let mut all: BTreeMap<String, (usize, u64)> = BTreeMap::new();
    for line in symbols.lines() {
        // `<address> <size> <kind> <name>`
        let mut parts = line.splitn(4, ' ');
        let (Some(_), Some(size), Some("t" | "T"), Some(name)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Ok(size) = u64::from_str_radix(size, 16) else {
            continue;
        };
        let name = without_arguments(name);
        if name.trim_start_matches(['<', '&']).starts_with("soulshale") {
            let sum = all.entry(name).or_default();
            sum.0 += 1;
            sum.1 += size;
        }
    }
    all.into_iter()
        .filter(|(_, (copies, bytes))| *copies >= MIN_COPIES && *bytes > MAX_BYTES)
        .map(|(name, (_, bytes))| (name, bytes))
        .collect()
}

/// `a::f::<b::C<D>>::{closure#0}` → `a::f::{closure#0}`; the `<T as Trait>` a name starts with
/// stays, without the arguments in it.
fn without_arguments(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    // For every open bracket whether it stays.
    let mut open: Vec<bool> = Vec::new();
    let mut before = ' ';
    for c in name.chars() {
        let hidden = open.contains(&false);
        match c {
            '<' => {
                let stays = !hidden && matches!(before, ' ' | '&' | '<' | '(');
                open.push(stays);
                if stays {
                    out.push(c);
                }
            }
            '>' if before != '-' => {
                if open.pop() == Some(true) {
                    out.push(c);
                }
            }
            _ if hidden => {}
            _ => out.push(c),
        }
        before = c;
    }
    out.replace("::::", "::").trim_end_matches("::").to_owned()
}

/// What of `now` is new or grew against `recorded`, one line each.
pub(crate) fn compare(
    now: &BTreeMap<String, u64>,
    recorded: &BTreeMap<String, u64>,
) -> Vec<String> {
    now.iter()
        .filter_map(|(name, &bytes)| match recorded.get(name) {
            None => Some(format!(
                "{name}: {} KB in all its copies, new",
                bytes / 1000
            )),
            Some(&base) if bytes * 100 > base * (100 + MAX_GROWTH_PERCENT) => Some(format!(
                "{name}: {} KB in all its copies, recorded {} KB",
                bytes / 1000,
                base / 1000
            )),
            Some(_) => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;

    #[test]
    fn copies_of_one_function_add_up() {
        let mut symbols = String::from(
            "0000000000001000 T no_size\n\
             0000000000001000 0000000000100000 t core::ptr::drop_glue::<soulshale_a::B>\n\
             0000000000001000 0000000000100000 t soulshale_a::called_once::<u8>\n",
        );
        for i in 0..MIN_COPIES {
            let _ = writeln!(
                symbols,
                "0000000000001000 0000000000002000 t <soulshale_a::Store<u8>>::each::<soulshale_b::f<fn(u8) -> u{i}>::{{closure#0}}>::{{closure#1}}"
            );
        }
        let now = add_up(&symbols);
        let name = "<soulshale_a::Store>::each::{closure#1}";
        assert_eq!(now, BTreeMap::from([(name.to_owned(), 0x2000 * 16)]));

        let recorded = |bytes| BTreeMap::from([(name.to_owned(), bytes)]);
        assert_eq!(compare(&now, &BTreeMap::new()).len(), 1);
        assert_eq!(compare(&now, &recorded(100_000)).len(), 1);
        assert_eq!(compare(&now, &recorded(110_000)), Vec::<String>::new());
    }
}
