//! The thread-local check, part of `cargo xtask lints`: the game and world code may keep no
//! state per thread besides the listed places.
//!
//! A world's entity phase can tick its entities on several threads at once (lane rounds,
//! `soulshale_base::order`). State a tick reads or writes through a `thread_local!` is then per
//! runner thread instead of per world, and a result depends on which thread ran a unit. So a
//! thread-local in these crates must be a pure cache or scratch buffer, a guard against deep
//! recursion, or a world stream that lane runners hand over in walk order. Every allowed one is
//! listed in [`ALLOWED`] with its reason; any other fails.

use std::path::Path;
use std::process::Command;

use crate::Result;

/// The crates whose code ticks in lane rounds.
const CRATES: [&str; 2] = ["crates/soulshale-game/src/", "crates/soulshale-world/src/"];

/// Files that may hold `thread_local!` blocks: their number and why they are safe in lane rounds.
const ALLOWED: &[(&str, usize, &str)] = &[
    (
        "crates/soulshale-game/src/advancements/predicate.rs",
        1,
        "recursion depth guard",
    ),
    (
        "crates/soulshale-game/src/block/falling.rs",
        1,
        "collision scratch buffer",
    ),
    (
        "crates/soulshale-game/src/block/piston/moving.rs",
        1,
        "set only while a piston moves entities, inside one block event",
    ),
    (
        "crates/soulshale-game/src/block/piston/shape.rs",
        1,
        "cache of pure shape unions",
    ),
    (
        "crates/soulshale-game/src/block/redstone/alternate_current.rs",
        1,
        "scratch network of one wire update",
    ),
    (
        "crates/soulshale-game/src/block/tnt.rs",
        1,
        "the random of insecure UUIDs, a stream lane runners hand over in walk order",
    ),
    (
        "crates/soulshale-game/src/enchant/effects/requirement.rs",
        1,
        "recursion depth guard",
    ),
    (
        "crates/soulshale-game/src/experience_orb.rs",
        2,
        "the entity random, a stream lane runners hand over in walk order; a collision scratch \
         buffer",
    ),
    (
        "crates/soulshale-game/src/item_entity.rs",
        1,
        "collision scratch buffer",
    ),
    (
        "crates/soulshale-game/src/level/neighbors.rs",
        1,
        "update step counter for measurements",
    ),
    (
        "crates/soulshale-game/src/mob/seeds.rs",
        2,
        "the entity seeds, a state lane runners hand over in walk order; the parity shuffle \
         seed, copied to every runner",
    ),
    (
        "crates/soulshale-game/src/player/data_sync.rs",
        1,
        "encoding scratch",
    ),
    (
        "crates/soulshale-game/src/player/encode.rs",
        1,
        "encoding record of tests",
    ),
    (
        "crates/soulshale-game/src/player/play/game_data.rs",
        1,
        "binding of the read-only game data, bound on every runner",
    ),
    (
        "crates/soulshale-game/src/survival/mod.rs",
        1,
        "the random of sound seeds outside the level's, a stream lane runners hand over in \
         walk order",
    ),
    (
        "crates/soulshale-world/src/chunks/holders.rs",
        2,
        "block read caches keyed by table and epoch",
    ),
];

/// Compares the `thread_local!` blocks of the game and world code with [`ALLOWED`].
pub fn check(root: &Path) -> Result<()> {
    let out = Command::new("git")
        .current_dir(root)
        .args(["ls-files", "-z", "--"])
        .args(CRATES.map(|c| format!("{c}*.rs")))
        .output()
        .map_err(|e| format!("git ls-files: {e}"))?;
    if !out.status.success() {
        return Err(format!("git ls-files: {}", out.status));
    }
    let mut problems = Vec::new();
    for file in out.stdout.split(|b| *b == 0).filter(|f| !f.is_empty()) {
        let file = String::from_utf8_lossy(file).into_owned();
        let Ok(text) = std::fs::read_to_string(root.join(&file)) else {
            continue;
        };
        let n = text.matches("thread_local!").count();
        let allowed = ALLOWED
            .iter()
            .find(|(f, _, _)| *f == file)
            .map_or(0, |&(_, n, _)| n);
        if n > allowed {
            problems.push(format!(
                "{file}: {n} × thread_local!, at most {allowed}: state per thread breaks lane \
                 rounds; keep it in the world, or list a pure cache in xtask/src/thread_locals.rs \
                 with its reason"
            ));
        } else if n < allowed {
            problems.push(format!(
                "{file}: {n} × thread_local!, xtask/src/thread_locals.rs still allows {allowed}: \
                 lower it to {n}"
            ));
        }
    }
    for (file, _, _) in ALLOWED {
        if !root.join(file).exists() {
            problems.push(format!(
                "{file}: gone, remove it from xtask/src/thread_locals.rs"
            ));
        }
    }
    if problems.is_empty() {
        println!("lints: thread-locals as listed");
        return Ok(());
    }
    Err(format!(
        "lints: thread-locals changed:\n  {}",
        problems.join("\n  ")
    ))
}
