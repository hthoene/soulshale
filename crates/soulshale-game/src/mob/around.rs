//! The memory of the blocks around a mob. Every tick asks the same few blocks for fluids, walls
//! around the eyes, effects of touched blocks, portals and collisions, and nearly always they
//! are air or grass over flat ground: [`Around`] keeps that answer until the mob leaves the box
//! or a block in it changes ([`Chunks::unchanged_since`]). Only answers that nothing is there are
//! kept: every other case asks the blocks as ever.

use soulshale_base::math::floor;
use soulshale_base::{Aabb, BlockPos, Vec3};
use soulshale_data::block::{BlockState, ids};
use soulshale_world::chunks::Chunks;

use super::{MobData, Tick, physics};
use crate::state::Level;
use crate::state::around::Around;

/// How far the box asked reaches over the mob's on X and Z, so that a walking mob asks again
/// only every few ticks.
const MARGIN: f64 = 0.25;

/// The largest box remembered, in blocks: the big mobs are few.
const MAX_BLOCKS: i64 = 256;

/// `Shapes.EPSILON`.
const EPSILON: f64 = 1.0e-7;

/// The blocks `b` touches, from corner to corner.
fn cells(b: &Aabb) -> (BlockPos, BlockPos) {
    (
        BlockPos::new(floor(b.min_x), floor(b.min_y), floor(b.min_z)),
        BlockPos::new(floor(b.max_x), floor(b.max_y), floor(b.max_z)),
    )
}

/// Whether the box from `min` to `max` holds the blocks from `a` to `b`.
fn holds(min: BlockPos, max: BlockPos, a: BlockPos, b: BlockPos) -> bool {
    (a.x >= min.x && b.x <= max.x)
        && (a.z >= min.z && b.z <= max.z)
        && (a.y >= min.y && b.y <= max.y)
}

impl Around {
    /// Whether the inner blocks hold all from `min` to `max` and nothing changed since.
    fn knows(&self, chunks: &Chunks, min: BlockPos, max: BlockPos) -> bool {
        let last = self.max();
        let inner = (
            BlockPos::new(self.min.x + 1, self.min.y + 1, self.min.z + 1),
            BlockPos::new(last.x - 1, last.y - 1, last.z - 1),
        );
        holds(inner.0, inner.1, min, max) && chunks.unchanged_since(self.mark, self.min, last)
    }

    /// Asks the blocks around the box `b`.
    fn ask(level: &Level, b: &Aabb) -> Around {
        let (min, max) = cells(&b.inflate(MARGIN, 0.0, MARGIN));
        let side = |a: i32, b: i32, ring: i64| i64::from(b) - i64::from(a) + ring;
        if side(min.x, max.x, 3) * side(min.y, max.y, 4) * side(min.z, max.z, 3) > MAX_BLOCKS {
            return Around::default();
        }
        let min = BlockPos::new(min.x - 1, min.y - 1, min.z - 1);
        let max = BlockPos::new(max.x + 1, max.y + 2, max.z + 1);
        // At most `MAX_BLOCKS` blocks: every side fits.
        let reach = |a: i32, b: i32| u8::try_from(b - a).unwrap_or(0);
        let mut out = Around {
            min,
            reach: [
                reach(min.x, max.x),
                reach(min.y, max.y),
                reach(min.z, max.z),
            ],
            mark: level.chunks.change_mark(),
            quiet: true,
            open: true,
            flat: true,
            still: false,
        };
        let mut next = min;
        level.chunks.view().blocks_in(min, max, |state| {
            let pos = next;
            // X, then Z, then Y, the fastest.
            next.y += 1;
            if next.y > max.y {
                next.y = min.y;
                next.z += 1;
                if next.z > max.z {
                    next.z = min.z;
                    next.x += 1;
                }
            }
            let ground = pos.y == min.y;
            let state = state.map(BlockState);
            if state.is_some_and(BlockState::is_air) {
                out.flat &= !ground;
                return;
            }
            // Outside full chunks and the build height nothing is known.
            out.flat &= state.is_some_and(|s| {
                if ground {
                    physics::is_cube(s)
                } else {
                    physics::never_collides(s)
                }
            });
            let inner = !ground
                && (pos.x > min.x && pos.x < max.x)
                && (pos.z > min.z && pos.z < max.z)
                && pos.y < max.y;
            if inner {
                out.quiet &= state.is_some_and(|s| is_quiet(level, s));
                out.open &= state.is_some_and(|s| s.collision_shape().is_empty());
            }
        });
        out
    }
}

/// Whether nothing happens to an entity inside the block.
fn is_quiet(level: &Level, state: BlockState) -> bool {
    let block = state.block();
    state.fluid_state().is_empty()
        && !crate::contact_blocks::acts_inside(state)
        && !level.may_react_inside(state)
        && !matches!(
            block,
            ids::NETHER_PORTAL | ids::END_PORTAL | ids::END_GATEWAY
        )
}

/// The memory of the ticking mob for the blocks `b` touches, asked again if it does not hold
/// them.
fn known(t: &mut Tick<'_, '_>, b: &Aabb) -> Option<Around> {
    let (min, max) = cells(b);
    let level = t.level;
    let m = t.mob();
    if !m.around.knows(&level.chunks, min, max) {
        m.around = Around::ask(level, b);
        if !m.around.knows(&level.chunks, min, max) {
            return None;
        }
    }
    let around = m.around;
    // What reading the blocks would do to the tickets of their chunks.
    level.chunks.note_box_reads(min, max, true);
    Some(around)
}

/// Whether the blocks `b` touches have no fluid, no effect on an entity inside them and no
/// portal; `false` also where that is not known.
pub(crate) fn quiet(t: &mut Tick<'_, '_>, b: &Aabb) -> bool {
    known(t, b).is_some_and(|a| a.quiet)
}

/// Whether the blocks `b` touches have no collision shape; `false` also where that is not
/// known.
pub(crate) fn open(t: &mut Tick<'_, '_>, b: &Aabb) -> bool {
    known(t, b).is_some_and(|a| a.open)
}

/// The movement left of `delta` for the mob's box `b` ([`physics::collide_with_entities`]) when
/// only flat ground is around; `None` where that is not known and the blocks have to be asked.
pub(crate) fn flat_move(level: &Level, known: &Around, b: &Aabb, delta: Vec3) -> Option<Vec3> {
    if !known.flat {
        return None;
    }
    let ground = f64::from(known.min.y + 1);
    let area = b.expand_towards(delta.x, delta.y, delta.z);
    // The blocks a collision looks at, but for those in and below the ground.
    let (min, max) = cells(&area.inflate(EPSILON, EPSILON, EPSILON));
    let [west, north] = [min.x, min.z].map(|v| v.saturating_sub(1));
    let [east, top, south] = [max.x, max.y, max.z].map(|v| v.saturating_add(1));
    let first = BlockPos::new(west, known.min.y, north);
    let end = known.max();
    if !holds(known.min, end, first, BlockPos::new(east, top, south))
        || !level.chunks.unchanged_since(known.mark, known.min, end)
    {
        return None;
    }
    let mut near = Vec::new();
    physics::border_boxes(level.view().border(), b, &area, &mut near);
    if !near.is_empty() {
        return None;
    }
    physics::move_on_ground(b, delta, ground)
}

/// [`quiet`] for the mob `m` after its tick, without asking again.
pub(crate) fn still_quiet(level: &Level, m: &MobData, b: &Aabb) -> bool {
    let (min, max) = cells(b);
    m.around.quiet && m.around.knows(&level.chunks, min, max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contact_inside::Movement;
    use crate::state::survival::blocks::{Inside, InsidePortals};
    use crate::survival::blocks::{BlockFacts, inside_blocks, inside_portals, is_in_wall};
    use soulshale_base::random::{LegacyRandom, RandomSource};
    use soulshale_world::entity::Dimensions;

    /// What is remembered of the blocks agrees with asking them, for boxes of all sizes on
    /// their way through ground that changes all the time.
    #[test]
    fn remembers_what_the_blocks_say() {
        let mut w = crate::mob::boss::dragon::sim_tests::World::new();
        let level = &mut w.level;
        let facts = BlockFacts::new(
            &[u32::from(ids::STONE.0)],
            &[],
            &[],
            crate::block::fluid::WATER,
            crate::block::fluid::LAVA,
        );
        let blocks = [
            ids::AIR,
            ids::AIR,
            ids::AIR,
            ids::STONE,
            ids::SHORT_GRASS,
            ids::WATER,
            ids::LAVA,
            ids::NETHER_PORTAL,
            ids::COBWEB,
            ids::POWDER_SNOW,
            ids::OAK_FENCE,
            ids::STONE_SLAB,
            ids::SCAFFOLDING,
            ids::FIRE,
            ids::SHULKER_BOX,
        ];
        let mut r = LegacyRandom::new(3001);
        // The feet of a mob on the flat ground.
        let ground = -60;
        let mut pos = Vec3::new(8.0, f64::from(ground), 8.0);
        let mut around = Around::default();
        let mut answers = [0; 4];
        for _ in 0..40_000 {
            if r.next_int_bounded(12) == 0 {
                let kind = usize::try_from(r.next_int_bounded(15)).unwrap();
                let at = BlockPos::new(
                    floor(pos.x) + r.next_int_bounded(7) - 3,
                    ground - 1 + r.next_int_bounded(4),
                    floor(pos.z) + r.next_int_bounded(7) - 3,
                );
                let state = if at.y < ground && r.next_int_bounded(3) > 0 {
                    ids::STONE
                } else {
                    blocks[kind]
                };
                level.chunks.set_block(at, state.default_state().0);
            }
            if r.next_int_bounded(40) == 0 {
                // The place gets flat and empty again.
                for x in -4..=4 {
                    for z in -4..=4 {
                        for y in -1..4 {
                            let at = BlockPos::new(floor(pos.x) + x, ground + y, floor(pos.z) + z);
                            let state = if y < 0 { ids::STONE } else { ids::AIR };
                            level.chunks.set_block(at, state.default_state().0);
                        }
                    }
                }
            }
            let mut near = |v: f64| (v + (r.next_double() - 0.5) * 0.3).clamp(5.0, 27.0);
            let from = pos;
            pos = Vec3::new(near(pos.x), pos.y, near(pos.z));
            pos.y = f64::from(ground)
                + [0.0, 0.0, 0.0, 0.42, 1.3, 5.0e-8]
                    [usize::try_from(r.next_int_bounded(6)).unwrap()];
            let dims = Dimensions {
                width: 0.3 + r.next_float() * 1.2,
                height: 0.4 + r.next_float() * 1.6,
            };
            let b = dims.bounding_box(pos);
            let (min, max) = cells(&b);
            if !around.knows(&level.chunks, min, max) {
                around = Around::ask(level, &b);
                answers[3] += 1;
            }
            let read = crate::portal::LevelBlocks(level);
            let eye = Vec3::new(pos.x, pos.y + f64::from(dims.height) * 0.85, pos.z);
            if around.quiet && around.knows(&level.chunks, min, max) {
                answers[0] += 1;
                let (contact, _) = crate::mob::living::fluid_currents(level, &facts, b, eye);
                assert_eq!(contact, crate::state::motion::FluidContact::default());
                assert_eq!(inside_portals(&read, b), InsidePortals::default());
            }
            let ((a, z), (c, d)) = (cells(&b), cells(&dims.bounding_box(from)));
            let first = BlockPos::new(a.x.min(c.x), a.y.min(c.y), a.z.min(c.z));
            let last = BlockPos::new(z.x.max(d.x), z.y.max(d.y), z.z.max(d.z));
            if around.quiet && around.knows(&level.chunks, first, last) {
                let path = [Movement::plain(from, pos)];
                let inside = inside_blocks(&read, &facts, dims, true, &path, |_| {});
                assert_eq!(inside, Inside::default());
            }
            if around.open && around.knows(&level.chunks, min, max) {
                answers[1] += 1;
                assert!(!is_in_wall(&read, &facts, eye, dims.width));
            }
            let mut speed = || match r.next_int_bounded(4) {
                0 => 0.0,
                1 => -0.0,
                2 => (r.next_double() - 0.5) * 3.0e-7,
                _ => (r.next_double() - 0.5) * 0.8,
            };
            let delta = Vec3::new(speed(), speed() - 0.0784, speed());
            if let Some(moved) = flat_move(level, &around, &b, delta) {
                answers[2] += 1;
                let bits = |v: Vec3| [v.x.to_bits(), v.y.to_bits(), v.z.to_bits()];
                let asked = physics::collide_with_entities(
                    &level.view(),
                    b,
                    delta,
                    0.6,
                    true,
                    &mut Vec::new(),
                    false,
                    physics::SnowCollision::None,
                    true,
                    &[],
                );
                assert_eq!(bits(moved), bits(asked), "{b:?} by {delta:?}");
            }
        }
        // Every kind of answer was given often, and mostly without asking again.
        assert!(answers[..3].iter().all(|&n| n > 4000), "{answers:?}");
        assert!(answers[3] < 20_000, "{answers:?}");
    }
}
