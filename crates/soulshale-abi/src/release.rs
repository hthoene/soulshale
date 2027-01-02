//! Which Soulshale release a plugin needs for the interfaces it was built against.
//!
//! `released.txt` names the newest recorded release in its first line, then for each interface the
//! minor version of that release and the first release that had it. A newer minor comes with the
//! next release, so nothing has to be recorded when an interface grows, only when the version of
//! the workspace changes: `SOULSHALE_BLESS=1 cargo test -p soulshale-abi`.

extern crate alloc;

use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::String;

const RELEASED: &str = include_str!("released.txt");

/// The first Soulshale version that has all of these interfaces, each a name
/// (`soulshale.players`) and a minor version. An interface or a minor that no recorded release has
/// counts for the release after the newest one.
///
/// Meant for the versions this crate declares: an older minor gives the release of the recorded one.
pub fn needed_server(interfaces: &[(&str, u16)]) -> String {
    needed(RELEASED, interfaces)
}

fn needed(released: &str, interfaces: &[(&str, u16)]) -> String {
    let (newest, recorded) = released.split_once('\n').unwrap_or((released, ""));
    let mut last: Option<&str> = None;
    for &(name, minor) in interfaces {
        let release = recorded.lines().filter_map(entry).find(|e| e.0 == name);
        match release {
            Some((_, had, release)) if minor <= had => {
                if last.is_none_or(|last| order(release) > order(last)) {
                    last = Some(release);
                }
            }
            _ => return next(newest),
        }
    }
    last.unwrap_or(newest).to_owned()
}

/// The interface, its minor version and the release of a line.
fn entry(line: &str) -> Option<(&str, u16, &str)> {
    let (name, rest) = line.split_once(" 1.")?;
    let (minor, release) = rest.split_once(' ')?;
    Some((name, minor.parse().ok()?, release))
}

/// The version after this one: its last number plus one.
fn next(version: &str) -> String {
    let (before, last) = version.rsplit_once('.').unwrap_or(("0", version));
    format!("{before}.{}", last.parse::<u32>().unwrap_or_default() + 1)
}

/// What orders versions: the three numbers, then the number of the beta (a version without one is
/// newer than its betas).
fn order(version: &str) -> ([u32; 3], u32) {
    let (core, beta) = version.split_once("-beta.").unwrap_or((version, ""));
    let mut numbers = [0; 3];
    for (number, text) in numbers.iter_mut().zip(core.split('.')) {
        *number = text.parse().unwrap_or_default();
    }
    (numbers, beta.parse().unwrap_or(u32::MAX))
}

#[cfg(test)]
mod tests {
    extern crate std;

    use core::fmt::Write as _;

    use super::*;

    /// `released.txt` for the release `version` with the interfaces as they are now.
    fn record(version: &str) -> String {
        let mut text = format!("{version}\n");
        for i in crate::UNITS.iter().flat_map(|(_, unit)| unit.interfaces) {
            assert_eq!(i.major, 1, "{}", i.name);
            let old = RELEASED.lines().skip(1).filter_map(entry);
            let release = (old.into_iter())
                .find(|(name, minor, _)| *name == i.name && *minor == i.minor)
                .map_or(version, |(_, _, release)| release);
            let _ = writeln!(text, "{} 1.{} {release}", i.name, i.minor);
        }
        text
    }

    /// Without the record of a release, its interfaces would count for the one after it.
    #[test]
    fn the_newest_release_is_recorded() {
        let version = env!("CARGO_PKG_VERSION");
        if RELEASED.lines().next() == Some(version) {
            return;
        }
        assert!(
            std::env::var_os("SOULSHALE_BLESS").is_some(),
            "src/released.txt does not know version {version} yet; record it with \
             SOULSHALE_BLESS=1 cargo test -p soulshale-abi"
        );
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/released.txt");
        std::fs::write(path, record(version)).expect("write released.txt");
    }

    #[test]
    fn the_newest_interface_decides_which_server_is_needed() {
        let released = "0.1.0-beta.45\na 1.3 0.1.0-beta.9\nb 1.21 0.1.0-beta.42\n";
        assert_eq!(needed(released, &[("a", 3)]), "0.1.0-beta.9");
        assert_eq!(needed(released, &[("b", 21), ("a", 3)]), "0.1.0-beta.42");
        assert_eq!(needed(released, &[("a", 4), ("b", 21)]), "0.1.0-beta.46");
        assert_eq!(needed(released, &[("c", 0)]), "0.1.0-beta.46");
        assert!(order("0.1.0") > order("0.1.0-beta.46") && order("0.1.1") > order("0.1.0"));
        for line in RELEASED.lines().skip(1) {
            assert!(entry(line).is_some(), "{line}");
        }
    }
}
