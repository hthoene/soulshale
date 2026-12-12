//! The despawn boundary of the lane planner.
//!
//! `Mob.checkDespawn` compares the distance to the nearest player with a few ranges
//! ([`despawn_ranges`]). A runner sees a player another runner holds where it was at the start
//! of the round, so its despawn answer is the serial walk's only if the player cannot cross
//! one of the mob's ranges during the walk. A mob for which some player might cross a range
//! joins that player's component instead.
//!
//! In the walk a player moves only with its vehicle (and where it gets off) and to where one
//! of its ender pearls lands. The places it may be at during the walk are spheres
//! ([`Presence`]): one around itself (its root vehicle's speed plus a margin) and one around
//! each of its pearls (the pearl's speed plus a margin).

use soulshale_base::Vec3;
use soulshale_base::hash::FxHashMap;
use soulshale_data::entity::{EntityTypeId, ids};
use soulshale_game::entities::Entities;
use soulshale_game::mob::MobSettings;
use soulshale_game::mob::living::despawn_ranges;
use soulshale_world::entity::EntityId;

use super::plan::cell_at;

/// How far a player may end up from its vehicle's path: its seat's offset on either side and
/// where it gets off.
const RIDE_MARGIN: f64 = 8.0;

/// The margin of every sphere (rounding, a step).
const MARGIN: f64 = 1.0;

/// Where a player may be during the walk.
#[derive(Clone, Copy, Debug)]
struct Presence {
    /// Where the round's runners see it.
    at: Vec3,
    /// The middle of a place it may be at and how far from it.
    center: Vec3,
    radius: f64,
    /// The player's cell.
    cell: (i32, i32),
}

/// The players' presences by the cells of the mobs whose ranges they may cross.
#[derive(Debug, Default)]
pub(super) struct Boundary {
    presences: Vec<Presence>,
    by_cell: FxHashMap<(i32, i32), Vec<u32>>,
    settings: MobSettings,
}

impl Boundary {
    /// The presences of the world's players: around each and around each of its `pearls`.
    pub(super) fn new(ents: &Entities, settings: MobSettings, pearls: &[EntityId]) -> Boundary {
        let mut boundary = Boundary {
            settings,
            ..Boundary::default()
        };
        let reach = boundary.farthest();
        for (id, _) in ents.all_players() {
            let Some(e) = ents.store.get(id) else {
                continue;
            };
            let at = e.pos();
            let radius = root_vehicle(ents, id)
                .and_then(|v| ents.store.get(v))
                .map_or(MARGIN, |v| super::plan::speed(v.velocity()) + RIDE_MARGIN);
            boundary.add(at, at, radius, reach);
        }
        for &pearl in pearls {
            let Some(owner) = ents.missile(pearl).and_then(|d| d.owner) else {
                continue;
            };
            let (Some(e), Some(p)) = (ents.store.get(pearl), ents.store.get(owner)) else {
                continue;
            };
            if ents.player(owner).is_none() {
                continue;
            }
            let radius = super::plan::speed(e.velocity()) + MARGIN;
            boundary.add(p.pos(), e.pos(), radius, reach);
        }
        boundary
    }

    /// The largest despawn range of any mob.
    fn farthest(&self) -> f64 {
        let [soft, hard, patrol] = despawn_ranges(&self.settings, ids::ZOMBIE);
        soft.max(hard).max(patrol).max(128.0)
    }

    /// Adds a presence of the player at `at`: around `center`, `radius` far. It reaches the
    /// mobs within `reach` of either place.
    fn add(&mut self, at: Vec3, center: Vec3, radius: f64, reach: f64) {
        let index = u32::try_from(self.presences.len()).unwrap_or(u32::MAX);
        self.presences.push(Presence {
            at,
            center,
            radius,
            cell: cell_at(at.x, at.z),
        });
        let around = reach + radius;
        let (x0, z0) = cell_at(at.x.min(center.x) - around, at.z.min(center.z) - around);
        let (x1, z1) = cell_at(at.x.max(center.x) + around, at.z.max(center.z) + around);
        for x in x0..=x1 {
            for z in z0..=z1 {
                self.by_cell.entry((x, z)).or_default().push(index);
            }
        }
    }

    /// Calls `join` with the cell of every player that might cross one of the despawn ranges
    /// of a mob of `kind` at `pos` in `cell` during the walk.
    pub(super) fn crossing(
        &self,
        kind: EntityTypeId,
        pos: Vec3,
        cell: (i32, i32),
        mut join: impl FnMut((i32, i32)),
    ) {
        let Some(near) = self.by_cell.get(&cell) else {
            return;
        };
        let ranges = despawn_ranges(&self.settings, kind);
        for &index in near {
            let p = self.presences[index as usize];
            // The distance the runners see, and the distances it may have meanwhile.
            let seen = p.at.distance_to_sqr(pos).sqrt();
            let around = p.center.distance_to_sqr(pos).sqrt();
            let low = seen.min(around - p.radius);
            let high = seen.max(around + p.radius);
            if ranges.iter().any(|&range| low <= range && range <= high) {
                join(p.cell);
            }
        }
    }
}

/// The vehicle at the bottom of what `id` rides.
fn root_vehicle(ents: &Entities, id: EntityId) -> Option<EntityId> {
    let mut root = ents.vehicle_of(id)?;
    while let Some(next) = ents.vehicle_of(root) {
        root = next;
    }
    Some(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cells joined for a cow at `x` blocks from a player standing at the origin (and
    /// one of its pearls at `pearl`).
    fn joined(x: f64, pearl: Option<Vec3>) -> bool {
        let mut b = Boundary::default();
        let reach = b.farthest();
        let at = Vec3::new(0.5, -60.0, 0.5);
        b.add(at, at, MARGIN, reach);
        if let Some(pearl) = pearl {
            b.add(at, pearl, 2.0, reach);
        }
        let pos = Vec3::new(0.5 + x, -60.0, 0.5);
        let mut found = false;
        b.crossing(ids::COW, pos, cell_at(pos.x, pos.z), |cell| {
            found |= cell == cell_at(at.x, at.z);
        });
        found
    }

    #[test]
    fn mobs_near_a_despawn_range_join_the_player() {
        assert!(joined(32.5, None));
        assert!(joined(127.5, None));
        assert!(!joined(80.0, None));
        assert!(!joined(20.0, None));
        assert!(!joined(400.0, None));
        // A pearl landing near the cow brings the player within 32 blocks.
        assert!(joined(300.0, Some(Vec3::new(290.5, -60.0, 0.5))));
        assert!(joined(80.0, Some(Vec3::new(70.5, -60.0, 0.5))));
        assert!(!joined(80.0, Some(Vec3::new(140.5, -60.0, 0.5))));
    }
}
