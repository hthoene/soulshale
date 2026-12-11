//! Compares the light engine with the light a Vanilla server stored in a world (ignored by
//! default; it needs that world).
//!
//! Every compared chunk is lit from scratch from the Vanilla world's own blocks (its 3 × 3 area,
//! which holds every source that reaches it) and compared with the light Vanilla saved, in the
//! sections Vanilla keeps light data for. `SOULSHALE_LIGHT_WORLD=<world>/dimensions/minecraft/overworld`,
//! `SOULSHALE_LIGHT_AREA=x0,z0,x1,z1` (chunks, inclusive; one ring around must exist too),
//! `SOULSHALE_LIGHT_AGREE=<the same dimension of further Vanilla worlds, a PATH-like list>`
//! (compare only cells whose stored light all Vanilla worlds agree on: Vanilla lights chunks
//! while their neighbours still decorate, and a block placed into a chunk whose light was being
//! initialised on another thread can keep the light from before it, differently in every run),
//! `SOULSHALE_LIGHT_VERBOSE=<n>` (print the first n differing cells). Fails if any compared cell
//! differs (`scripts/reference-worlds.sh` makes the worlds). Run with
//! `cargo test --release -p soulshale-light --test vanilla_world_light -- --ignored --nocapture`.

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;

use soulshale_base::ChunkPos;

#[test]
#[ignore = "needs a Vanilla world (SOULSHALE_LIGHT_WORLD, scripts/reference-worlds.sh)"]
fn compare_with_vanilla_world() {
    let dir = std::env::var_os("SOULSHALE_LIGHT_WORLD")
        .map(PathBuf::from)
        .expect("SOULSHALE_LIGHT_WORLD: make a world with scripts/reference-worlds.sh");
    let area: Vec<i32> = std::env::var("SOULSHALE_LIGHT_AREA")
        .unwrap_or_else(|_| "-8,-8,7,7".to_owned())
        .split(',')
        .map(|v| v.trim().parse().unwrap())
        .collect();
    let verbose: usize = std::env::var("SOULSHALE_LIGHT_VERBOSE")
        .ok()
        .map_or(0, |v| v.parse().unwrap());
    let world = common::World::open(&dir);
    let agree: Vec<common::World> = std::env::var_os("SOULSHALE_LIGHT_AGREE")
        .iter()
        .flat_map(std::env::split_paths)
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| common::World::open(&dir))
        .collect();
    let mut run_dependent = 0u64;
    let mut skipped = [0u64; 2];
    let mut totals = common::Stats::default();
    let mut pairs: BTreeMap<(char, u8, u8), u64> = BTreeMap::new();
    let mut worst = Vec::new();
    let mut printed = 0;
    for z in area[1]..=area[3] {
        for x in area[0]..=area[2] {
            let pos = ChunkPos::new(x, z);
            let others: Vec<_> = agree
                .iter()
                .map(|w| w.chunk(pos).expect("chunk in further Vanilla world"))
                .collect();
            let mut stats = world.compare(pos, common::Mode::Relight, |diff| {
                if others
                    .iter()
                    .any(|c| common::stored_light(c, diff.kind, diff.pos) != diff.vanilla)
                {
                    skipped[usize::from(diff.kind == 'b')] += 1;
                    return;
                }
                *pairs
                    .entry((diff.kind, diff.ours, diff.vanilla))
                    .or_default() += 1;
                if printed < verbose {
                    printed += 1;
                    println!("{diff}");
                }
            });
            let [sky, block] = std::mem::take(&mut skipped);
            run_dependent += sky + block;
            stats.sky -= sky;
            stats.sky_differ -= sky;
            stats.block -= block;
            stats.block_differ -= block;
            stats.identical = u64::from(stats.differ() == 0);
            if stats.differ() > 0 {
                worst.push((stats.differ(), pos));
            }
            totals.add(&stats);
        }
    }
    worst.sort_by(|a, b| b.cmp(a));
    println!("{totals}");
    println!("not compared: {run_dependent} cells the Vanilla worlds disagree on");
    println!("most different chunks: {:?}", &worst[..worst.len().min(20)]);
    let mut pairs: Vec<_> = pairs.into_iter().collect();
    pairs.sort_by_key(|p| std::cmp::Reverse(p.1));
    for ((kind, ours, vanilla), n) in pairs.iter().take(30) {
        println!("{n:10}  {kind} ours {ours:2} vanilla {vanilla:2}");
    }
    assert_eq!(totals.differ(), 0, "light differs from the Vanilla world");
}
