//! The rules answer for a run of solid blocks what they answer block by block, for any rules a
//! data pack may bring.

use serde_json::{Value, json};
use soulshale_base::random::{RandomSource, XoroshiroRandom};
use soulshale_base::{ChunkPos, jcast};
use soulshale_chunk::biome_zoom::ChunkBiomeZoom;
use soulshale_data::names;

use super::MaterialSystem;
use super::context::{ChunkBiomes, MaterialRuleContext};
use super::rule::{FoldedRules, YBoundsInput};
use crate::RandomState;
use crate::biome::BiomeRegistry;
use crate::blocks::default_state;
use crate::density::{DensityCompiler, SamplerContext};
use crate::proto::ProtoChunk;
use crate::settings::NoiseGeneratorSettings;
use crate::test_support::packs;
use crate::volume::DensityVolume;

const BIOMES: [&str; 4] = ["plains", "sulfur_caves", "frozen_ocean", "badlands"];

/// `min..=max`.
fn int(random: &mut XoroshiroRandom, min: i32, max: i32) -> i32 {
    random.next_int_between_inclusive(min, max)
}

fn anchor(random: &mut XoroshiroRandom) -> Value {
    match int(random, 0, 3) {
        0 => json!({"above_bottom": int(random, 0, 40)}),
        1 => json!({"below_top": int(random, 200, 330)}),
        2 => json!({"relative_to_sea_level": int(random, -80, 20)}),
        _ => json!({"absolute": int(random, -70, 100)}),
    }
}

fn condition(random: &mut XoroshiroRandom) -> Value {
    let multiplier = int(random, -3, 3);
    let (add, add_surface) = (random.next_boolean(), random.next_boolean());
    match int(random, 0, 13) {
        0 | 1 => json!({"type": "biome", "biome_is": BIOMES[jcast::index(int(random, 0, 3))]}),
        2 | 3 => {
            let noises = ["surface", "sulfur_cave_gradient", "calcite", "packed_ice"];
            let min = f64::from(int(random, -5, 2)) / 10.0;
            json!({"type": "noise_threshold", "noise": noises[jcast::index(int(random, 0, 3))],
                "is_3d": add, "min_threshold": min, "max_threshold": min + 0.3})
        }
        4 | 5 => json!({"type": "vertical_gradient", "random_name": format!("r{multiplier}"),
            "true_at_and_below": anchor(random), "false_at_and_above": anchor(random)}),
        6 => json!({"type": "y_above", "anchor": anchor(random),
            "surface_depth_multiplier": multiplier, "add_stone_depth": add}),
        7 => json!({"type": "water", "offset": int(random, -9, 3),
            "surface_depth_multiplier": multiplier, "add_stone_depth": add}),
        8 => json!({"type": "temperature"}),
        9 => json!({"type": (["steep", "hole"][usize::from(add)])}),
        10 => json!({"type": "not", "invert": condition(random)}),
        11 => json!({"type": "above_preliminary_surface"}),
        _ => json!({"type": "stone_depth", "offset": int(random, -2, 12),
            "add_surface_depth": add_surface, "secondary_depth_range": int(random, 0, 1) * 9,
            "surface_type": (["floor", "ceiling"][usize::from(add)])}),
    }
}

fn rule(random: &mut XoroshiroRandom, depth: i32) -> Value {
    let blocks = ["stone", "dirt", "gravel", "tuff", "calcite", "sand"];
    match int(random, 0, 9) {
        0..=3 if depth > 0 => {
            let rules = (0..int(random, 2, 5)).map(|_| rule(random, depth - 1));
            json!({"type": "sequence", "sequence": rules.collect::<Vec<_>>()})
        }
        9 if depth < 3 => json!({"type": "bandlands"}),
        8 if depth < 3 => {
            let vein = ["copper_ore_vein", "iron_ore_vein"][usize::from(random.next_boolean())];
            json!(format!("minecraft:overworld/{vein}"))
        }
        0..=6 => json!({"type": "condition", "if_true": condition(random),
            "then_run": rule(random, depth - 1)}),
        _ => json!({"type": "block",
            "result_state": format!("minecraft:{}", blocks[jcast::index(int(random, 0, 5))])}),
    }
}

/// Places `block` along a vertical gradient.
fn gradient_rule(random: &mut XoroshiroRandom, block: &str) -> Value {
    let from = int(random, -64, 80);
    json!({
        "type": "condition",
        "if_true": {
            "type": "vertical_gradient",
            "random_name": format!("minecraft:{block}"),
            "true_at_and_below": {"absolute": from},
            "false_at_and_above": {"absolute": from + int(random, -2, 12)},
        },
        "then_run": {"type": "block", "result_state": format!("minecraft:{block}")},
    })
}

#[test]
fn runs_get_what_their_blocks_get() {
    let packs = packs();
    let biomes = BiomeRegistry::load(packs).unwrap();
    let ids = BIOMES.map(|name| biomes.id_of(&format!("minecraft:{name}")).unwrap());
    let mut settings = NoiseGeneratorSettings::load(packs, "minecraft:overworld").unwrap();
    settings.default_block = Some(default_state(names::block::STONE));
    let random_state = RandomState::new(packs, 2860, settings.legacy_random_source).unwrap();
    let mut random = XoroshiroRandom::new(2860);
    let (mut blocks, mut evaluations, mut placed) = (0, 0, 0);
    for case in 0..150 {
        let pos = ChunkPos::new(int(&mut random, -400, 400), int(&mut random, -400, 400));
        // The trees start and end as Vanilla's do, some without the gradients or the last rule.
        let mut rules: Vec<Value> = (0..4).map(|_| rule(&mut random, 4)).collect();
        if random.next_boolean() {
            rules.insert(0, gradient_rule(&mut random, "bedrock"));
        }
        if random.next_boolean() {
            rules.push(gradient_rule(&mut random, "deepslate"));
        }
        if case % 8 != 0 {
            rules.push(json!({"type": "block", "result_state": "stone"}));
        }
        settings.material_rule = json!({"type": "sequence", "sequence": rules});
        let mut compiler = DensityCompiler::new(&random_state);
        let system =
            MaterialSystem::new(packs, &settings, &random_state, &biomes, &mut compiler).unwrap();
        let program = compiler.finish();

        let mut chunk = ProtoChunk::new(pos, -64, 384, ids[0]);
        let kinds = int(&mut random, 1, 4);
        let zoom = ChunkBiomeZoom::new((pos.x, pos.z), -4, 24, 7, |x, y, z| {
            let patch = (x >> 1) ^ (y >> 2) ^ (z >> 1);
            ids[jcast::index(patch.rem_euclid(kinds))]
        });
        chunk.fill_block_biomes(&zoom);
        let chunk_biomes = ChunkBiomes::new(&chunk, &system.rules.biome_sets);
        let generation = system.generation_context(&chunk);
        let folds = system.rules.biome_folds(Some(&ids[..jcast::index(kinds)]));
        let bounds = YBoundsInput {
            generation: &generation,
            ore_veins: &system.ore_vein_fns,
        };
        let folded = FoldedRules::new(&system.rules, &folds, Some(&bounds));
        let mut samplers = [SamplerContext::new(true), SamplerContext::new(true)];
        let volume = DensityVolume::new(16, 164, 16, pos.x << 4, -64, pos.z << 4);
        let [mut by_run, mut by_block] = samplers.each_mut().map(|samplers| {
            let (generation, folds) = (generation, folds.clone());
            MaterialRuleContext::compile(
                &system,
                &program,
                samplers,
                &biomes,
                &chunk_biomes,
                generation,
                volume,
                &folded,
                folds,
            )
        });
        for _ in 0..24 {
            let (x, z) = (int(&mut random, 0, 15), int(&mut random, 0, 15));
            let (x, z) = ((pos.x << 4) + x, (pos.z << 4) + z);
            let gradients = (int(&mut random, -5, 5), int(&mut random, -5, 5));
            by_run.update_xz(x, z, gradients.0, gradients.1);
            let mut top = int(&mut random, 60, 99);
            while top >= -64 {
                let bottom = (top - int(&mut random, 0, 60)).max(-64);
                let above = int(&mut random, 0, 1) * 7;
                let ceiling = if bottom == -64 { -32512 } else { bottom };
                let water = [i32::MIN, top + int(&mut random, 1, 12)];
                let water = water[usize::from(random.next_boolean())];
                let mut y = top;
                while y >= bottom {
                    by_run.update_y(above + top - y + 1, y - ceiling + 1, water, y);
                    let mut states = [None; 164];
                    let row = |y: i32| jcast::index(y + 64);
                    let to = by_run.apply_run((x, y, z), bottom, |bottom, top, state| {
                        states[row(bottom)..=row(top)].fill(Some(state));
                    });
                    evaluations += 1;
                    for y in (to..=y).rev() {
                        // (A new column: nothing is kept from the block before.)
                        by_block.update_xz(x, z, gradients.0, gradients.1);
                        by_block.update_y(above + top - y + 1, y - ceiling + 1, water, y);
                        let alone = by_block.try_apply(x, y, z);
                        let state = states[row(y)];
                        assert_eq!(
                            state, alone,
                            "case {case}, {x} {y} {z}, run {bottom}..={top}: {}",
                            settings.material_rule
                        );
                        blocks += 1;
                        placed +=
                            i32::from(state.is_some_and(|s| s.block().name() != "minecraft:stone"));
                    }
                    y = to - 1;
                }
                top = bottom - int(&mut random, 2, 12);
            }
        }
    }
    // The trees do something, and the runs save evaluations.
    assert!(placed > blocks / 10, "{placed} of {blocks} blocks placed");
    assert!(
        evaluations < blocks / 2,
        "{evaluations} for {blocks} blocks"
    );
}
