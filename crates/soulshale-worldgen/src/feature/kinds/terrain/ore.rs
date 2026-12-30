//! `OreFeature` and `ScatteredOreFeature` with their shared `AbstractOreFeature` configuration.

use std::ops::RangeInclusive;

use serde_json::Value;
use soulshale_base::math::{ceil_f, floor, length, lerp, sin, square};
use soulshale_base::random::RandomSource;
use soulshale_base::{BlockPos, Direction};
use soulshale_chunk::HeightmapKind;
use soulshale_data::block::{BLOCK_COUNT, BlockId, BlockState};
use wide::f64x2;

use super::rule_test::BlockReplacement;
use crate::Error;
use crate::feature::region::{WorldGenRegion, flags};
use crate::feature::{FeatureContext, FeatureParser, FeatureType, float_field, int_field};
use crate::mth::round_f;

/// The configuration of `AbstractOreFeature`: replacement targets, vein size and the chance to
/// discard a block that touches air.
#[derive(Debug)]
struct OreConfig {
    targets: Vec<BlockReplacement>,
    size: i32,
    discard_chance_on_air_exposure: f32,
    /// The block Ys where a target test's height condition changes, ascending: they split the
    /// world into the Y intervals of `by_block`.
    height_breaks: Vec<i32>,
    /// Per Y interval (before the first break, between two, from the last on) and block id,
    /// when the block and its Y decide the test of every target (at most eight): bit `i` is set
    /// where the test of `targets[i]` passes. `None` for an interval where they don't.
    by_block: Vec<Option<Box<[u8]>>>,
}

impl OreConfig {
    /// `AbstractOreFeature.makeCodec`.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "block ids are below BLOCK_COUNT, which fits u16"
    )]
    fn parse(json: &Value, parser: &FeatureParser<'_>) -> Result<Self, Error> {
        let size = int_field(json, "size")?;
        if !(0..=64).contains(&size) {
            return Err(Error::new(format!("ore size {size} outside of [0, 64]")));
        }
        let discard = float_field(json, "discard_chance_on_air_exposure")?;
        if !(0.0..=1.0).contains(&discard) {
            return Err(Error::new(format!(
                "discard_chance_on_air_exposure {discard} outside of [0, 1]"
            )));
        }
        let targets = BlockReplacement::parse_list(json, parser)?;
        let mut height_breaks = Vec::new();
        for target in &targets {
            target.target.height_breaks(&mut height_breaks);
        }
        height_breaks.sort_unstable();
        height_breaks.dedup();
        let interval_ys = std::iter::once(i32::MIN).chain(height_breaks.iter().copied());
        let by_block = interval_ys
            .map(|y| {
                (targets.len() <= 8)
                    .then(|| {
                        (0..BLOCK_COUNT)
                            .map(|block| {
                                let block = BlockId(block as u16);
                                targets.iter().enumerate().try_fold(0, |mask, (i, target)| {
                                    let passes = target.target.test_block_at(block, y)?;
                                    Some(mask | (u8::from(passes) << i))
                                })
                            })
                            .collect()
                    })
                    .flatten()
            })
            .collect::<Vec<Option<Box<[u8]>>>>();
        Ok(Self {
            targets,
            size,
            discard_chance_on_air_exposure: discard,
            height_breaks,
            by_block,
        })
    }

    /// Per block id, bit `i` where the test of `targets[i]` passes, if that alone decides what
    /// replaces a block anywhere between the heights `lowest` and `highest`: no block is
    /// discarded on air exposure, so a replacement draws no random value.
    fn plain_table(&self, lowest: i32, highest: i32) -> Option<&[u8]> {
        if self.discard_chance_on_air_exposure > 0.0 {
            return None;
        }
        let interval = self.height_breaks.partition_point(|&y| y <= lowest);
        if (self.height_breaks.get(interval)).is_some_and(|&next| next <= highest) {
            return None;
        }
        self.by_block[interval].as_deref()
    }

    /// The replacement for `state` at `pos`: the first target whose test passes, kept when
    /// `checkAirExposure` agrees (later targets are not tried).
    fn target_for<R: RandomSource>(
        &self,
        state: BlockState,
        block_getter: impl Fn(BlockPos) -> BlockState + Copy,
        random: &mut R,
        pos: BlockPos,
    ) -> Option<&BlockReplacement> {
        let interval = self.height_breaks.partition_point(|&y| y <= pos.y);
        let first = match &self.by_block[interval] {
            Some(by_block) => {
                let passing = by_block
                    .get(usize::from(state.block().0))
                    .copied()
                    .unwrap_or(0);
                (passing != 0).then(|| passing.trailing_zeros() as usize)
            }
            None => self
                .targets
                .iter()
                .position(|target| target.target.test(state, pos, random)),
        };
        let target = &self.targets[first?];
        // `checkAirExposure`.
        (should_skip_air_check(random, self.discard_chance_on_air_exposure)
            || !is_adjacent_to_air(block_getter, pos))
        .then_some(target)
    }
}

/// `AbstractOreFeature.isAdjacentToAir`.
fn is_adjacent_to_air(block_getter: impl Fn(BlockPos) -> BlockState, pos: BlockPos) -> bool {
    Direction::ALL
        .iter()
        .any(|&d| block_getter(pos.relative(d)).is_air())
}

/// `AbstractOreFeature.shouldSkipAirCheck`.
fn should_skip_air_check<R: RandomSource>(random: &mut R, discard_chance: f32) -> bool {
    if discard_chance <= 0.0 {
        true
    } else if discard_chance >= 1.0 {
        false
    } else {
        random.next_float() >= discard_chance
    }
}

/// `ore`: a blob of ore along a random line through the origin, written straight into the
/// chunk sections (`BulkSectionAccess`: no heightmap updates, no block entities, no
/// post-processing marks).
#[derive(Debug)]
pub struct OreFeature {
    config: OreConfig,
}

impl FeatureType for OreFeature {
    fn parse(json: &Value, parser: &mut FeatureParser<'_>) -> Result<Self, Error> {
        Ok(Self {
            config: OreConfig::parse(json, parser)?,
        })
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "ore sizes are in 0..=64 and point indices below them: exact as f32 and f64"
    )]
    fn place(&self, ctx: &mut FeatureContext<'_, '_>, origin: BlockPos) -> bool {
        let size = self.config.size;
        let dir = ctx.random.next_float() * std::f32::consts::PI;
        let spread_xy = size as f32 / 8.0;
        let max_radius = ceil_f((size as f32 / 16.0 * 2.0 + 1.0) / 2.0);
        let (sin_dir, cos_dir) = soulshale_base::jmath::sin_cos(f64::from(dir));
        let spread = f64::from(spread_xy);
        let x0 = f64::from(origin.x) + sin_dir * spread;
        let x1 = f64::from(origin.x) - sin_dir * spread;
        let z0 = f64::from(origin.z) + cos_dir * spread;
        let z1 = f64::from(origin.z) - cos_dir * spread;
        let y0 = f64::from(
            origin
                .y
                .wrapping_add(ctx.random.next_int_bounded(3))
                .wrapping_sub(2),
        );
        let y1 = f64::from(
            origin
                .y
                .wrapping_add(ctx.random.next_int_bounded(3))
                .wrapping_sub(2),
        );
        let spread_ceil = ceil_f(spread_xy);
        let start = BlockPos::new(
            origin.x - spread_ceil - max_radius,
            origin.y - 2 - max_radius,
            origin.z - spread_ceil - max_radius,
        );
        let size_xz = 2 * (spread_ceil + max_radius);
        // `anyHeightMatches(OCEAN_FLOOR_WG, ..., yStart, MAX)` over the box's columns.
        let max = (start.x + size_xz - 1, start.z + size_xz - 1);
        if ctx.level.any_height_at_least(
            HeightmapKind::OceanFloorWg,
            (start.x, start.z),
            max,
            start.y,
        ) {
            let line = [x0, x1, y0, y1, z0, z1];
            return self.do_place(ctx, line, (start.x, start.z), size_xz);
        }
        false
    }
}

impl OreFeature {
    /// `doPlace`: `line` is `[x0, x1, y0, y1, z0, z1]`, `start` the grid's minimum X and Z.
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_sign_loss,
        reason = "ore sizes are in 0..=64 and point indices below them: exact as f32 and f64; \
                  grid indices and sections inside the build height are not negative"
    )]
    fn do_place(
        &self,
        ctx: &mut FeatureContext<'_, '_>,
        line: [f64; 6],
        start: (i32, i32),
        size_xz: i32,
    ) -> bool {
        let [x0, x1, y0, y1, z0, z1] = line;
        let size = self.config.size as usize;
        // `data`: x, y, z, radius per point.
        let mut data = [[0.0f64; 4]; 64];
        let mut max_radius = 0.0f64;
        for (i, point) in data.iter_mut().enumerate().take(size) {
            let step = i as f32 / size as f32;
            let xx = lerp(f64::from(step), x0, x1);
            let yy = lerp(f64::from(step), y0, y1);
            let zz = lerp(f64::from(step), z0, z1);
            let ss = ctx.random.next_double() * size as f64 / 16.0;
            let r = (f64::from(sin(f64::from(std::f32::consts::PI * step)) + 1.0) * ss + 1.0) / 2.0;
            *point = [xx, yy, zz, r];
            max_radius = max_radius.max(r);
        }
        prune_contained(
            &mut data[..size],
            length(x1 - x0, y1 - y0, z1 - z0) / size as f64,
            max_radius,
        );

        let FeatureContext { level, random, .. } = ctx;
        let columns = OreColumns::new(
            &data[..size],
            start,
            size_xz,
            (level.min_y(), level.max_y()),
        );
        // `/place` and plugins: every block goes to the live world or a record.
        let reported = level.reports_writes();
        let (lowest, highest) = columns.heights;
        let table = (!reported)
            .then(|| self.config.plain_table(lowest, highest))
            .flatten();
        let placed = match table {
            Some(table) => self.replace_plain(level, &mut **random, table, &columns),
            None => self.replace_tested(level, &mut **random, &columns),
        };
        placed > 0
    }

    /// Replaces the blocks of `columns` where [`OreConfig::plain_table`] decides alone: no
    /// random value is drawn, so the order of the blocks does not matter and they go chunk by
    /// chunk.
    fn replace_plain<R: RandomSource>(
        &self,
        level: &mut WorldGenRegion<'_>,
        random: &mut R,
        table: &[u8],
        columns: &OreColumns,
    ) -> i32 {
        let write_heights = level.write_heights();
        let (xs, zs) = (&columns.touched_x, &columns.touched_z);
        let mut placed = 0;
        // Column (`x + z * 16`), lowest and highest Y.
        let mut spans = [(0u8, 0i32, 0i32); 256];
        for chunk_x in xs.start() >> 4..=xs.end() >> 4 {
            for chunk_z in zs.start() >> 4..=zs.end() >> 4 {
                // `ensureCanWrite(pos)`: per chunk (the heights are clipped below).
                let Some(slot) = level.writable_chunk(chunk_x, chunk_z) else {
                    continue;
                };
                let within = |range: &RangeInclusive<i32>, chunk: i32| {
                    (*range.start()).max(chunk << 4)..=(*range.end()).min((chunk << 4) | 15)
                };
                let (xs, zs) = (within(xs, chunk_x), within(zs, chunk_z));
                if level.is_read_only_slot(slot) {
                    for x in xs {
                        for z in zs.clone() {
                            if let Some(span) = columns.span(x, z, write_heights) {
                                placed += self.replace_column(level, random, slot, (x, z), span);
                            }
                        }
                    }
                    continue;
                }
                let mut count = 0;
                for x in xs {
                    for z in zs.clone() {
                        if let Some((y_min, y_max)) = columns.span(x, z, write_heights) {
                            #[allow(
                                clippy::cast_sign_loss,
                                clippy::cast_possible_truncation,
                                reason = "two values of 0..16"
                            )]
                            let column = (((z & 15) << 4) | (x & 15)) as u8;
                            spans[count] = (column, y_min, y_max);
                            count += 1;
                        }
                    }
                }
                placed += level.chunk_at_mut(slot).replace_in_columns(
                    &spans[..count],
                    // The first passing target replaces the block.
                    |state| {
                        let passing = table
                            .get(usize::from(state.block().0))
                            .copied()
                            .unwrap_or(0);
                        (passing != 0)
                            .then(|| self.config.targets[passing.trailing_zeros() as usize].state)
                    },
                );
            }
        }
        placed
    }

    /// Replaces the blocks of `columns` in Vanilla's order: X, then Z, bottom up.
    fn replace_tested<R: RandomSource>(
        &self,
        level: &mut WorldGenRegion<'_>,
        random: &mut R,
        columns: &OreColumns,
    ) -> i32 {
        let write_heights = level.write_heights();
        let mut placed = 0;
        // The chunk of the last column as `(x, z, slot if writable)`: a blob touches few chunks.
        let mut chunk = (i32::MIN, i32::MIN, None);
        for x in columns.touched_x.clone() {
            for z in columns.touched_z.clone() {
                let Some(span) = columns.span(x, z, write_heights) else {
                    continue;
                };
                if (chunk.0, chunk.1) != (x >> 4, z >> 4) {
                    // `ensureCanWrite(pos)`: per chunk (the heights are clipped).
                    chunk = (x >> 4, z >> 4, level.writable_chunk(x >> 4, z >> 4));
                }
                if let Some(slot) = chunk.2 {
                    placed += self.replace_column(level, random, slot, (x, z), span);
                }
            }
        }
        placed
    }

    /// The blocks of column `(x, z)` in the chunk in `slot` from `y_min` to `y_max`: the targets
    /// against each, the first matching replacement goes straight into the section.
    fn replace_column<R: RandomSource>(
        &self,
        level: &mut WorldGenRegion<'_>,
        random: &mut R,
        slot: usize,
        (x, z): (i32, i32),
        (y_min, y_max): (i32, i32),
    ) -> i32 {
        let reported = level.reports_writes();
        let min_section = level.min_y() >> 4;
        let mut placed = 0;
        for y in y_min..=y_max {
            #[allow(clippy::cast_sign_loss, reason = "sections inside the build height")]
            let section = ((y >> 4) - min_section) as usize;
            let pos = BlockPos::new(x, y, z);
            let state = level.chunk_at(slot).section_block(section, x, y, z);
            let shared = &*level;
            // `BulkSectionAccess.getBlockState`: air outside the build height.
            let block_getter = |p: BlockPos| shared.chunk(p).block(p.x, p.y, p.z);
            let target = self.config.target_for(state, block_getter, random, pos);
            let Some(replacement) = target.map(|target| target.state) else {
                continue;
            };
            if reported {
                level.set_reported_section_block(pos, replacement);
            } else {
                level
                    .chunk_at_mut(slot)
                    .set_section_block(section, x, y, z, replacement);
                // `getSection` of a read-only chunk is its own: the ore lands in it.
                if level.is_read_only_slot(slot) {
                    level.note_read_only_write(pos, replacement);
                }
            }
            placed += 1;
        }
        placed
    }
}

/// `doPlace`'s pruning: drops each point whose sphere another one along the line contains.
/// `data` rows are x, y, z, radius; `step_dist` is the distance between neighbouring points.
#[allow(
    clippy::cast_precision_loss,
    reason = "ore sizes are in 0..=64 and point indices below them: exact as f32 and f64"
)]
fn prune_contained(data: &mut [[f64; 4]], step_dist: f64, max_radius: f64) {
    // Radii are at least a half: beyond this distance no sphere contains another.
    let reach = max_radius - 0.5;
    for i in 0..data.len().saturating_sub(1) {
        let radius = data[i][3];
        if radius <= 0.0 {
            continue;
        }
        for j in i + 1..data.len() {
            let dist = (j - i) as f64 * step_dist;
            if dist > reach {
                break;
            }
            let other = data[j][3];
            if other <= 0.0 {
                continue;
            }
            let dr = radius - other;
            if dr * dr > dist * dist {
                if dr <= 0.0 {
                    data[i][3] = -1.0;
                    break;
                }
                data[j][3] = -1.0;
            }
        }
    }
}

/// The Y range of ore per grid column (`columnMinY`/`columnMaxY`, empty where no
/// sphere reaches) and the blocks the spheres touch.
///
/// The Ys are whole numbers as `f64`; a row along Z has [`Self::stride`] columns, those beyond the
/// grid are not part of it.
struct OreColumns {
    min_y: Vec<f64>,
    max_y: Vec<f64>,
    /// The grid's lowest X and Z and the columns per row.
    start: (i32, i32),
    stride: i32,
    touched_x: RangeInclusive<i32>,
    touched_z: RangeInclusive<i32>,
    /// The lowest and highest Y of all columns.
    heights: (i32, i32),
}

impl OreColumns {
    #[allow(
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        reason = "grid cells and indices are not negative (sizes clamped at 0), Ys whole numbers \
                  in the build height"
    )]
    fn new(data: &[[f64; 4]], start: (i32, i32), size_xz: i32, build: (i32, i32)) -> Self {
        let size_xz = size_xz.max(0);
        // Two columns at a time may end one beyond the grid.
        let stride = size_xz + 1;
        let cells = (size_xz * stride) as usize;
        let (mut min_y, mut max_y) = (vec![f64::MAX; cells], vec![f64::MIN; cells]);
        let grid_max = (start.0 + size_xz - 1, start.1 + size_xz - 1);
        let mut heights = (i32::MAX, i32::MIN);
        let (mut touched_min_x, mut touched_max_x) = (size_xz, -1);
        let (mut touched_min_z, mut touched_max_z) = (size_xz, -1);
        let build = [build.0, build.1].map(|y| f64x2::splat(f64::from(y)));
        let one = f64x2::splat(1.0);
        for &[xx, yy, zz, r] in data {
            if r < 0.0 {
                continue;
            }
            let r_sq = square(r);
            let x_min = floor(xx - r).max(start.0);
            let z_min = floor(zz - r).max(start.1);
            let x_max = floor(xx + r).min(grid_max.0).max(x_min);
            let z_max = floor(zz + r).min(grid_max.1).max(z_min);
            touched_min_x = touched_min_x.min(x_min - start.0);
            touched_max_x = touched_max_x.max(x_max - start.0);
            touched_min_z = touched_min_z.min(z_min - start.1);
            touched_max_z = touched_max_z.max(z_max - start.1);
            let middle = f64x2::splat(yy - 0.5);
            // The lowest and highest Y the sphere gives a column with this half span.
            let span = |half: f64x2| {
                let low = floor_near(middle - half) + one;
                let high = -floor_near(-(middle + half)) - one;
                (low.fast_max(build[0]), high.fast_min(build[1]))
            };
            // The widest Y range the sphere gives any column: `remaining` is at most `r_sq`, so
            // no span is longer. A column that already holds it gains nothing from the sphere.
            let widest = span(f64x2::splat(r_sq.sqrt()));
            heights.0 = heights.0.min(widest.0.to_array()[0] as i32);
            heights.1 = heights.1.max(widest.1.to_array()[0] as i32);
            let from = (z_min - start.1) as usize;
            let pairs = ((z_max - z_min + 2) / 2) as usize;
            let first_z = f64::from(z_min) + 0.5;
            for x in x_min..=x_max {
                let dx = f64::from(x) + 0.5 - xx;
                let remaining_after_x = r_sq - dx * dx;
                if remaining_after_x <= 0.0 {
                    continue;
                }
                let remaining_after_x = f64x2::splat(remaining_after_x);
                let row = ((x - start.0) * stride) as usize + from;
                let (lows, _) = min_y[row..row + 2 * pairs].as_chunks_mut::<2>();
                let (highs, _) = max_y[row..row + 2 * pairs].as_chunks_mut::<2>();
                let mut z = f64x2::new([first_z, first_z + 1.0]);
                for (lows, highs) in lows.iter_mut().zip(highs) {
                    let dz = z - f64x2::splat(zz);
                    z += f64x2::splat(2.0);
                    let (low, high) = (f64x2::new(*lows), f64x2::new(*highs));
                    if (low.simd_le(widest.0) & high.simd_ge(widest.1)).all() {
                        continue;
                    }
                    let remaining = remaining_after_x - dz * dz;
                    let inside = remaining.simd_gt(f64x2::ZERO);
                    if !inside.any() {
                        continue;
                    }
                    let (y_low, y_high) = span((remaining & inside).sqrt());
                    let reached = inside & y_low.simd_le(y_high);
                    *lows = reached.bitselect(low.fast_min(y_low), low).to_array();
                    *highs = reached.bitselect(high.fast_max(y_high), high).to_array();
                }
            }
        }
        Self {
            min_y,
            max_y,
            start,
            stride,
            touched_x: start.0 + touched_min_x..=start.0 + touched_max_x,
            touched_z: start.1 + touched_min_z..=start.1 + touched_max_z,
            heights,
        }
    }

    /// The Y range of ore of the touched column `(x, z)` inside the heights `lowest` to
    /// `highest`, if there is any.
    #[inline]
    #[allow(
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        reason = "touched columns lie in the grid, their Ys in the build height"
    )]
    fn span(&self, x: i32, z: i32, (lowest, highest): (i32, i32)) -> Option<(i32, i32)> {
        let index = ((x - self.start.0) * self.stride + (z - self.start.1)) as usize;
        let (min_y, max_y) = (self.min_y[index], self.max_y[index]);
        if min_y > max_y {
            return None;
        }
        let span = ((min_y as i32).max(lowest), (max_y as i32).min(highest));
        (span.0 <= span.1).then_some(span)
    }
}

/// `Math.floor` of numbers far inside the range of `i32` (block coordinates): adding 1.5 × 2^52
/// and taking it away rounds to a whole number, which is then at most one too high.
#[inline]
fn floor_near(d: f64x2) -> f64x2 {
    let shift = f64x2::splat(6_755_399_441_055_744.0);
    let rounded = (d + shift) - shift;
    rounded - (rounded.simd_gt(d) & f64x2::splat(1.0))
}

/// `scattered_ore`: single ore blocks scattered around the origin, set through the level.
#[derive(Debug)]
pub struct ScatteredOreFeature {
    config: OreConfig,
}

impl FeatureType for ScatteredOreFeature {
    fn parse(json: &Value, parser: &mut FeatureParser<'_>) -> Result<Self, Error> {
        Ok(Self {
            config: OreConfig::parse(json, parser)?,
        })
    }

    fn place(&self, ctx: &mut FeatureContext<'_, '_>, origin: BlockPos) -> bool {
        let tries = ctx.random.next_int_bounded(self.config.size + 1);
        for i in 0..tries {
            let max_dist = i.min(7);
            let xd = axis_offset(ctx.random, max_dist);
            let yd = axis_offset(ctx.random, max_dist);
            let zd = axis_offset(ctx.random, max_dist);
            let pos = origin.offset(xd, yd, zd);
            let state = ctx.level.block(pos);
            let level = &*ctx.level;
            let target = self
                .config
                .target_for(state, |p| level.block(p), ctx.random, pos);
            if let Some(replacement) = target.map(|target| target.state) {
                ctx.level.set_block(pos, replacement, flags::CLIENTS);
            }
        }
        true
    }
}

/// `getRandomPlacementInOneAxisRelativeToOrigin`.
#[allow(
    clippy::cast_precision_loss,
    reason = "placement distances are small: exact as f32"
)]
fn axis_offset<R: RandomSource>(random: &mut R, max_distance: i32) -> i32 {
    round_f((random.next_float() - random.next_float()) * max_distance as f32)
}

#[cfg(test)]
mod tests {
    use wide::f64x2;

    use super::floor_near;

    #[test]
    fn floor_near_floors() {
        for whole in [-30_000_000, -65, -1, 0, 1, 2, 319, 30_000_000] {
            for part in [0.0, 1e-7, 0.25, 0.5, 0.75, 1.0 - 1e-7] {
                let d = f64::from(whole) + part;
                let floors = floor_near(f64x2::new([d, d])).to_array();
                assert_eq!(floors, [d.floor(); 2], "{d}");
            }
        }
    }
}
