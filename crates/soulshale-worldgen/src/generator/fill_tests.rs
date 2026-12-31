//! The noise step by cells against the same step block by block, on noise settings no pack has:
//! random final densities over random cells, with structures' density in the way.

use std::sync::Arc;

use serde_json::{Value, json};
use soulshale_base::ChunkPos;
use soulshale_chunk::HeightmapKind;

use super::scratch::TerrainScratch;
use super::{DimensionSpec, NeighbourBiomes, ProtoChunk, TerrainGenerator};
use crate::density::ContextSampler;
use crate::noise_columns::NoiseColumns;
use crate::parts::SharedParts;
use crate::settings::NoiseGeneratorSettings;
use crate::template::StructureTemplateManager;
use crate::test_support::packs;
use crate::volume::DensityVolume;

/// A small random generator: the settings are the same in every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = (self.0)
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(self.0 >> 33).expect("31 bits") % sides
    }

    fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.roll(of.len())]
    }

    /// A value in -2..2, often a round one.
    fn value(&mut self) -> f64 {
        f64::from(u32::try_from(self.roll(65)).expect("small")) / 16.0 - 2.0
    }
}

/// An interpolation over cells of `cell` (XZ, Y) blocks: a noise around a slope along Y.
fn interpolated(dice: &mut Dice, cell: (i32, i32)) -> Value {
    let noise = dice.pick(&[
        "minecraft:cave_layer",
        "minecraft:cave_cheese",
        "minecraft:noodle",
        "minecraft:spaghetti_roughness",
    ]);
    let (scale, strength) = (dice.pick(&[0.5, 1.0, 4.0]), dice.pick(&[0.3, 1.0, 3.0]));
    let middle = dice.pick(&[-40, 30, 64, 100]);
    let slope = json!({"type": "gradient", "axis": "y", "from_coordinate": middle - 80,
        "to_coordinate": middle + 80, "from_value": dice.value(), "to_value": dice.value()});
    let noise = json!({"type": "noise", "noise": noise, "xz_scale": scale, "y_scale": scale});
    let noise = json!({"type": "mul", "left": noise, "right": strength});
    let axis = |size: i32| json!({"cell_size": size, "mode": "interpolate_linear"});
    json!({"type": "upscale", "x": axis(cell.0), "y": axis(cell.1), "z": axis(cell.0),
        "input": {"type": "add", "left": slope, "right": noise}})
}

/// A function of interpolations computed per block.
fn density(dice: &mut Dice, cell: (i32, i32), depth: usize) -> Value {
    if depth == 0 {
        return match dice.roll(8) {
            0 => json!(dice.value()),
            1 => json!({"type": "gradient", "axis": "y", "from_coordinate": -30,
                "to_coordinate": 200, "from_value": dice.value(), "to_value": dice.value()}),
            2 => json!({"type": "beardifier"}),
            _ => interpolated(dice, cell),
        };
    }
    let (a, b) = (
        density(dice, cell, depth - 1),
        density(dice, cell, depth - 1),
    );
    match dice.roll(12) {
        0..=2 => json!({"type": dice.pick(&["add", "sub", "mul"]), "left": a, "right": b}),
        3..=6 => json!({"type": dice.pick(&["min", "max"]), "left": a, "right": b}),
        7 => json!({"type": "range_choice", "input": interpolated(dice, cell),
            "min_inclusive": -0.5, "max_exclusive": 0.25, "when_in_range": a,
            "when_out_of_range": b}),
        8 => json!({"type": "lerp", "alpha": {"type": "clamp", "min": 0.0, "max": 1.0,
            "input": interpolated(dice, cell)}, "first": a, "second": b}),
        9 => json!({"type": "clamp", "input": a, "min": -0.75, "max": 0.5}),
        _ => {
            let kinds = [
                "squeeze",
                "abs",
                "cube",
                "square",
                "negate",
                "half_negative",
            ];
            json!({"type": dice.pick(&kinds), "input": a})
        }
    }
}

/// Adds `value` in a box and nothing outside, as a structure's beard does.
#[derive(Debug)]
struct Beard {
    low: [i32; 3],
    high: [i32; 3],
    value: f32,
}

impl ContextSampler for Beard {
    fn sample_value(&self, x: i32, y: i32, z: i32) -> f32 {
        let mut inside = [x, y, z].into_iter().zip(self.low.iter().zip(&self.high));
        if inside.all(|(c, (low, high))| (*low..=*high).contains(&c)) {
            self.value
        } else {
            0.0
        }
    }

    fn sample_volume(&self, out: &mut [f32], v: &DensityVolume) {
        for z in 0..v.size_z {
            for x in 0..v.size_x {
                for y in 0..v.size_y {
                    out[v.index(x, y, z)] =
                        self.sample_value(v.block_x(x), v.block_y(y), v.block_z(z));
                }
            }
        }
    }

    fn is_zero_in(&self, v: &DensityVolume) -> bool {
        let volume = [
            (v.min_x, v.max_x()),
            (v.min_y, v.max_y()),
            (v.min_z, v.max_z()),
        ];
        let mut axes = volume.iter().zip(self.low.iter().zip(&self.high));
        axes.any(|(&(min, max), (&low, &high))| max < low || min > high)
    }
}

/// The terrain of a chunk and its columns after the noise step.
fn terrain(
    generator: &TerrainGenerator,
    pos: ChunkPos,
    beard: Option<Arc<dyn ContextSampler>>,
    by_blocks: bool,
) -> (ProtoChunk, NoiseColumns) {
    let mut area: Vec<_> = (0..9)
        .map(|i| generator.new_chunk(ChunkPos::new(pos.x + i % 3 - 1, pos.z + i / 3 - 1)))
        .collect();
    generator.generate_biomes(&mut area);
    let neighbours = NeighbourBiomes::collect(|dx, dz| {
        &area[usize::try_from((dz + 1) * 3 + dx + 1).expect("in the area")]
    });
    let mut chunk = area.swap_remove(4);
    let mut scratch = TerrainScratch {
        by_blocks,
        ..TerrainScratch::default()
    };
    scratch.ctx.set_beardifier(beard);
    let pool = &generator.dense_pool;
    generator.build_terrain(&mut chunk, &neighbours, &mut scratch, (None, None), pool);
    (chunk, scratch.columns)
}

#[test]
fn cells_give_the_blocks_of_the_whole_volume() {
    let packs = packs();
    let source = json!({"type": "minecraft:fixed", "biome": "minecraft:plains"});
    let vanilla = ["minecraft:overworld", "minecraft:end"].map(|id| -> Value {
        let settings = packs.registry("minecraft:worldgen/noise_settings");
        let entry = settings.and_then(|settings| settings.get(id));
        serde_json::from_str(entry.expect("settings").json.get()).expect("JSON")
    });
    let parts = SharedParts::new(Arc::new(StructureTemplateManager::new(packs)));
    let mut dice = Dice(2855);
    let (mut by_cell, mut shaped) = (0, 0);
    for round in 0..40 {
        // (All interpolations of the end's settings are the ones made here, of any height.)
        let end = dice.roll(3) == 0;
        let mut settings = vanilla[usize::from(end)].clone();
        let cell = if end {
            dice.pick(&[(8, 4), (4, 4), (2, 64), (16, 2)])
        } else {
            dice.pick(&[(4, 8), (4, 8), (2, 8), (16, 16), (8, 16)])
        };
        let depth = 1 + dice.roll(3);
        settings["noise_router"]["final_density"] = json!({"type": "add",
            "left": density(&mut dice, cell, depth), "right": {"type": "beardifier"}});
        settings["sea_level"] = json!(dice.pick(&[-70, 0, 63, 90]));
        settings["default_fluid"] = json!(dice.pick(&["minecraft:water", "minecraft:lava"]));
        if end && dice.roll(2) == 0 {
            settings["aquifers"] = vanilla[0]["aquifers"].clone();
        } else if dice.roll(3) == 0 {
            settings.as_object_mut().expect("object").remove("aquifers");
        }
        if dice.roll(3) == 0 {
            settings["noise"] = json!({"min_y": -32, "height": 256});
        }
        let settings = NoiseGeneratorSettings::from_holder(packs, &settings).expect("settings");
        let spec = DimensionSpec {
            noise_settings: "minecraft:overworld",
            biome_source: &source,
            min_y: -64,
            height: 384,
            has_sky_light: true,
        };
        let generator = TerrainGenerator::with_settings(packs, spec, settings, round, &parts)
            .expect("generator");
        by_cell += u32::from(generator.program.samples_by_cell());
        for x in 0..2 {
            let pos = ChunkPos::new(x * 7, i32::try_from(round).expect("small") - 20);
            let low = [
                (pos.x << 4) + 3,
                dice.pick(&[-50, 20, 60]),
                (pos.z << 4) - 5,
            ];
            let beard = Beard {
                low,
                high: [low[0] + 9, low[1] + 30, low[2] + 12],
                value: dice.pick(&[-0.75, 0.4]),
            };
            let beard = (x == 0).then(|| Arc::new(beard) as Arc<dyn ContextSampler>);
            let (mut a, a_columns) = terrain(&generator, pos, beard.clone(), false);
            let (mut b, mut b_columns) = terrain(&generator, pos, beard, true);
            // (Filled by blocks, it is not known.)
            assert_eq!(b_columns.solid_block, None);
            b_columns.solid_block = a_columns.solid_block;
            assert!(
                a_columns == b_columns,
                "round {round}, chunk {pos:?}: columns"
            );
            for y in -64..320 {
                for (z, x) in (0..16).flat_map(|z| (0..16).map(move |x| (z, x))) {
                    assert_eq!(
                        a.block(x, y, z),
                        b.block(x, y, z),
                        "round {round} {x} {y} {z}"
                    );
                }
            }
            let solid = (0..256).flat_map(|column| a_columns.solid(column));
            let (mut some, mut all) = (false, true);
            solid.for_each(|&word| {
                some |= word != 0;
                all &= word == u64::MAX;
            });
            shaped += u32::from(some && !all && generator.program.samples_by_cell());
            for kind in [HeightmapKind::WorldSurfaceWg, HeightmapKind::OceanFloorWg] {
                assert_eq!(
                    a.heights(kind),
                    b.heights(kind),
                    "round {round}, chunk {pos:?}"
                );
            }
            assert_eq!(a.take_post_processing(), b.take_post_processing());
        }
    }
    assert!(by_cell >= 30, "{by_cell} of 40 settings went by cells");
    assert!(shaped >= 40, "{shaped} of 80 chunks have a shape");
}
