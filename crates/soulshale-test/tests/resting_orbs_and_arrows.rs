//! Orbs and arrows at rest skip the work whose result is known (`experience_orb::tick_resting`,
//! `mob::tick_resting_arrow`): two worlds get the same random changes around them, one of them
//! runs every tick whole. Every entity and the blocks are the same in both after every tick.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "tests may unwrap, index and do unchecked arithmetic on the values they build"
)]

use soulshale_base::BlockPos;
use soulshale_base::random::{LegacyRandom, RandomSource};
use soulshale_game::experience_orb::Rest;
use soulshale_test::game_world::GameWorld;
use soulshale_test::scenario::Scenario;
use soulshale_test::world::ScenarioWorld;
use soulshale_world::entity::EntityId;

/// The side of the changed area; it crosses chunk borders.
const SIDE: i32 = 20;
const FLOOR: i32 = -61;

fn world() -> GameWorld {
    let scenario = Scenario::parse(
        "resting_orbs_and_arrows",
        r#"{"region": [[0, -64, 0], [31, -50, 31]], "block_entities": true, "ticks": 1}"#,
    )
    .unwrap();
    GameWorld::new(&scenario.world).unwrap()
}

/// The rest of every orb and arrow.
fn rests(world: &mut GameWorld) -> Vec<(EntityId, Rest)> {
    let entities = &world.level().entities;
    let rest = |id| {
        let orb = entities.experience_orb(id).map(|d| d.rest);
        orb.or_else(|| entities.arrow(id).map(|a| a.rest))
    };
    let ids = entities.store.ids();
    ids.filter_map(|id| Some((id, rest(id)?))).collect()
}

/// What there is to compare: every orb and arrow with its motion, flags and data, then the
/// blocks.
fn state(world: &mut GameWorld) -> (Vec<String>, Vec<u16>) {
    let ids = rests(world);
    let level = world.level();
    let entities = ids
        .into_iter()
        .map(|(id, _)| {
            let e = level.entities.store.get(id).unwrap();
            let orb = level.entities.experience_orb(id).map(|d| {
                let mut d = *d;
                d.rest = Rest::default();
                d
            });
            let arrow = level.entities.arrow(id).map(|a| {
                let mut a = a.clone();
                a.rest = Rest::default();
                a
            });
            let (pos, velocity, rot) = (e.pos(), e.velocity(), e.rot());
            format!(
                "{} {pos:?} {velocity:?} {rot:?} {:?} {orb:?} {arrow:?}",
                e.network_id().0,
                e.flags()
            )
        })
        .collect();
    let mut blocks = Vec::new();
    for y in FLOOR - 1..FLOOR + 5 {
        for z in 0..SIDE {
            for x in 0..SIDE {
                blocks.push(level.block(BlockPos::new(x, y, z)).0);
            }
        }
    }
    (entities, blocks)
}

/// A random change near them.
fn change(random: &mut LegacyRandom) -> String {
    const BLOCKS: [&str; 26] = [
        "air",
        "air",
        "air",
        "stone",
        "water",
        "lava",
        "fire",
        "cactus",
        "slime_block",
        "honey_block",
        "powder_snow",
        "cobweb",
        "soul_sand",
        "oak_fence",
        "stone_slab",
        "scaffolding",
        "heavy_weighted_pressure_plate",
        "nether_portal",
        "ice",
        "oak_button[face=floor]",
        "redstone_block",
        "sticky_piston[facing=up]",
        "piston[facing=east]",
        "shulker_box[facing=east]",
        "white_bed",
        "sand",
    ];
    let mut at = |bound: i32| random.next_int_bounded(bound);
    let (x, y, z) = (at(SIDE), FLOOR + at(4), at(SIDE));
    let (fx, fz) = (at(100), at(100));
    let kind = ["experience_orb", "arrow"][usize::try_from(at(2)).unwrap()];
    match at(22) {
        0..=8 => format!(
            "setblock {x} {y} {z} minecraft:{}",
            BLOCKS[usize::try_from(at(26)).unwrap()]
        ),
        9..=12 => format!(
            "summon minecraft:experience_orb {x}.{fx:02} {}.0 {z}.{fz:02} \
             {{Value:{},Age:{},Motion:[{}d,0.0d,0.05d]}}",
            y + 1,
            1 + at(3),
            at(5900),
            f64::from(at(9)) / 20.0 - 0.2,
        ),
        13..=16 => {
            let extra = [
                "",
                "life:900s",
                "Fire:60s",
                "item:{id:\"minecraft:tipped_arrow\",count:1,\
                 components:{\"minecraft:potion_contents\":{potion:\"minecraft:swiftness\"}}}",
            ][usize::try_from(at(4)).unwrap()];
            format!(
                "summon minecraft:arrow {x}.{fx:02} {}.5 {z}.{fz:02} \
                 {{Motion:[{}d,-1.0d,0.1d],{extra}}}",
                y + 1,
                f64::from(at(9)) / 10.0 - 0.4,
            )
        }
        17 => format!(
            "tp @e[type=minecraft:{kind},limit=1,sort=arbitrary] {x}.{fx:02} {} {z}.{fz:02}",
            y + 1
        ),
        18 => format!("summon minecraft:tnt {x}.5 {} {z}.5 {{fuse:3}}", y + 1),
        19 => format!(
            "summon minecraft:oak_boat {x}.5 {} {z}.5",
            FLOOR + 1 + at(3)
        ),
        20 => format!(
            "data merge entity @e[type=minecraft:{kind},limit=1,sort=arbitrary] {}",
            [
                "{Motion:[0.0d,0.3d,0.1d]}",
                "{Fire:40s}",
                "{NoGravity:1b}",
                "{Age:5990s,life:1190s}"
            ][usize::try_from(at(4)).unwrap()]
        ),
        _ => format!(
            "fill 0 {} 0 {SIDE} {FLOOR} {SIDE} minecraft:stone",
            FLOOR - 1
        ),
    }
}

/// Lets the next tick of every orb and arrow run whole.
fn wake(world: &mut GameWorld) {
    for (id, _) in rests(world) {
        let entities = &mut world.level().entities;
        if let Some(d) = entities.experience_orb_mut(id) {
            d.rest = Rest::default();
        }
        if let Some(a) = entities.arrow_mut(id) {
            a.rest = Rest::default();
        }
    }
}

#[test]
fn resting_orbs_and_arrows_stay_the_same_as_ticked_whole() {
    // Ticks at rest and all ticks: of orbs, of arrows.
    let mut counts = [[0u32; 2]; 2];
    for seed in 0..6 {
        let mut random = LegacyRandom::new(seed);
        let (mut quick, mut whole) = (world(), world());
        for tick in 0..1500u32 {
            // Quiet spells let them come to rest; every other world changes rarely.
            if tick % 60 < if seed % 2 == 0 { 12 } else { 1 } {
                for _ in 0..random.next_int_bounded(4) {
                    let line = change(&mut random);
                    let results = [&mut quick, &mut whole].map(|w| w.command(&line));
                    assert_eq!(results[0], results[1], "{line}");
                }
            }
            wake(&mut whole);
            quick.step();
            whole.step();
            for (id, rest) in rests(&mut quick) {
                let arrow = usize::from(quick.level().entities.arrow(id).is_some());
                counts[arrow][0] += u32::from(rest.mark != 0);
                counts[arrow][1] += 1;
            }
            assert_eq!(
                state(&mut quick),
                state(&mut whole),
                "seed {seed}, tick {tick}"
            );
        }
    }
    eprintln!("at rest and all, orbs and arrows: {counts:?}");
    for [skipped, all] in counts {
        assert!(skipped * 20 > all, "{skipped} of {all} ticks at rest");
    }
}
