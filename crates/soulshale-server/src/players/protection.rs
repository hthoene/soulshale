//! Spawn protection of a world's players (`isUnderSpawnProtection`): the radius a plugin may
//! change at run time (`set_spawn_protection`).

use soulshale_data::names;
use std::sync::atomic::Ordering;

use soulshale_game::level::Level;

use super::{SpawnProtection, WorldPlayers};
use crate::global::Global;

impl WorldPlayers {
    /// Spawn protection of this world for this tick (`isUnderSpawnProtection`).
    pub(super) fn spawn_protection(&self, global: &Global, level: &Level) -> SpawnProtection {
        SpawnProtection::of(
            global,
            level,
            self.level.dimension.as_str(),
            self.level.spawn,
        )
    }
}

impl SpawnProtection {
    /// The protection around `spawn` of the world `dimension`.
    pub(super) fn of(
        global: &Global,
        level: &Level,
        dimension: &str,
        spawn: (soulshale_base::Vec3, f32),
    ) -> SpawnProtection {
        let spawn = crate::world::effective_spawn(level, spawn).0;
        let radius = global.world.spawn_protection.load(Ordering::Relaxed);
        SpawnProtection {
            active: dimension == names::dimension::OVERWORLD
                && radius > 0
                && !global.roster.access.ops().is_empty(),
            x: soulshale_base::math::floor(spawn.x),
            z: soulshale_base::math::floor(spawn.z),
            radius,
        }
    }
}
