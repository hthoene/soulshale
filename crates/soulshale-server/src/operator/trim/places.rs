//! The areas a trim leaves alone (`trim.places`, `begin_places`), filtered while the player files are
//! read: what a plugin did not ask for takes no memory.

use std::ops::ControlFlow;

use soulshale_abi::status;
use soulshale_abi::trim::{TrimArea, trim_keep};
use soulshale_base::hash::FxHashSet;
use soulshale_plugin_bridge::PlacesRect;
use soulshale_plugin_host::TrimPlaces;
use soulshale_plugin_host::api::{Error, Result};
use soulshale_storage::trim;

use super::work;
use crate::frame::Frame;
use crate::world::WorldId;

/// The chunks within `radius` of the block `pos`.
pub(super) fn area(pos: [i32; 3], radius: i32, keep: u32) -> TrimArea {
    TrimArea {
        size: soulshale_abi::size_of::<TrimArea>(),
        x: pos[0] >> 4,
        z: pos[2] >> 4,
        radius: radius.clamp(0, 64),
        keep,
    }
}

/// The areas that touch a rectangle, each once.
struct Areas {
    rect: PlacesRect,
    /// The most there may be.
    limit: usize,
    seen: FxHashSet<(i32, i32, i32, u32)>,
    list: Vec<TrimArea>,
}

impl Areas {
    fn new(rect: PlacesRect, limit: usize) -> Self {
        Self {
            rect,
            limit,
            seen: FxHashSet::default(),
            list: Vec::new(),
        }
    }

    /// Takes `area` if it is asked for; breaks when it is one too many.
    fn add(&mut self, area: TrimArea) -> ControlFlow<()> {
        if self.rect.touches(&area) && self.seen.insert((area.x, area.z, area.radius, area.keep)) {
            if self.list.len() >= self.limit {
                return ControlFlow::Break(());
            }
            self.list.push(area);
        }
        ControlFlow::Continue(())
    }
}

impl Frame {
    /// The areas around places of players, the spawns and the players in `world` that touch `rect`;
    /// `LIMIT` when they are more than `limit`. The log names the player files that cannot be read and
    /// are not in `told`.
    pub(super) fn places_in(
        &self,
        world: WorldId,
        rect: PlacesRect,
        protect_radius: i32,
        spawn_radius: i32,
        limit: usize,
        told: &trim::Told,
    ) -> Result<TrimPlaces> {
        let (target, _) = self.trim_target(world)?;
        let distances = self.global.world.dimensions.distances(world);
        let on_owner = work::players_and_spawn(self, world);
        let (Some((players, own_spawn)), Some((view_distance, _))) = (on_owner, distances) else {
            return Err(Error::not_found("the world is not loaded"));
        };
        let mut areas = Areas::new(rect, limit);
        let of_players = match self.operator.trim.level_dir.get() {
            Some(level_dir) => trim::player_places(level_dir, &target.name, told, |place| {
                areas.add(area(place, protect_radius, trim_keep::PROTECTED))
            })
            .map_err(|e| {
                let why = format!("the folder of the player files cannot be read: {e}");
                Error::new(status::ERROR, why)
            })?,
            None => ControlFlow::Continue(0),
        };
        let add_all = || {
            let unread_players = of_players?;
            for spawn in self.spawns(&target.name, own_spawn) {
                areas.add(area(spawn, spawn_radius, trim_keep::SPAWN))?;
            }
            for pos in players {
                areas.add(TrimArea {
                    size: soulshale_abi::size_of::<TrimArea>(),
                    x: pos.x,
                    z: pos.z,
                    radius: (i32::from(view_distance) + 2).clamp(0, 64),
                    keep: trim_keep::PLAYER,
                })?;
            }
            ControlFlow::Continue(unread_players)
        };
        let ControlFlow::Continue(unread_players) = add_all() else {
            return Err(Error::new(
                status::LIMIT,
                "more than 65536 places to protect touch the rectangle; ask for a smaller one",
            ));
        };
        Ok(TrimPlaces {
            areas: areas.list,
            unread_players,
        })
    }
}

#[cfg(test)]
mod tests {
    use soulshale_base::ChunkPos;

    use super::super::jobs::MAX_AREAS;
    use super::*;

    /// The places of a world with more than the limit, `None` when they are too many.
    fn places(rect: PlacesRect) -> Option<Vec<(i32, i32)>> {
        let mut areas = Areas::new(rect, MAX_AREAS);
        for n in 0..70_000 {
            let bed = area(
                [(n % 300) * 160, 64, (n / 300) * 160],
                4,
                trim_keep::PROTECTED,
            );
            // The same place twice counts once.
            if areas.add(bed).is_break() || areas.add(bed).is_break() {
                return None;
            }
        }
        Some(areas.list.iter().map(|a| (a.x, a.z)).collect())
    }

    /// `docs/plugins-worlds.md` names 32x32 chunks as a size that never gets `LIMIT`: equal areas
    /// count once, and all of one kind have the same radius of at most 64 chunks.
    #[test]
    fn a_rectangle_of_32_chunks_never_has_too_many_places() {
        let rect = PlacesRect {
            min: ChunkPos::new(0, 0),
            max: ChunkPos::new(31, 31),
        };
        let mut areas = Areas::new(rect, MAX_AREAS);
        for x in -100..132 {
            for z in -100..132 {
                for keep in [trim_keep::PROTECTED, trim_keep::PLAYER, trim_keep::SPAWN] {
                    // A world has at most four spawns.
                    if keep != trim_keep::SPAWN || (x, z) == (0, 0) {
                        let place = area([x * 16, 64, z * 16], i32::MAX, keep);
                        assert!(areas.add(place).is_continue());
                    }
                }
            }
        }
        assert_eq!(areas.list.len(), 2 * 160 * 160 + 1);
    }

    #[test]
    fn a_rectangle_answers_in_a_world_with_too_many_places() {
        assert_eq!(places(PlacesRect::WORLD), None);
        let rect = |min: (i32, i32), max: (i32, i32)| PlacesRect {
            min: ChunkPos::new(min.0, min.1),
            max: ChunkPos::new(max.0, max.1),
        };
        // Beds are 10 chunks apart and keep 4 chunks around them.
        let near = places(rect((104, 206), (116, 206)));
        assert_eq!(near.unwrap(), [(100, 210), (110, 210), (120, 210)]);
        let between = places(rect((105, 200), (105, 200)));
        assert_eq!(between.unwrap(), []);
    }
}
