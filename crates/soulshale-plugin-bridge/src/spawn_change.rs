//! `PLAYER_SPAWN_CHANGE`: the plugins about a player's respawn point.

use soulshale_base::BlockPos;
use soulshale_base::math::{floor, wrap_degrees_f};
use soulshale_game::hooks::{HookWorld, SpawnChange};
use soulshale_plugin_host::{Location, SpawnPoint};
use soulshale_server_state::WorldId;

use crate::Hooks;

impl Hooks<'_> {
    /// Asks the plugins about the respawn point `change` of `player` and takes over what they
    /// set; they read `world`, the world of these hooks. A place that does not exist is ignored.
    /// `false` when a plugin cancelled it. Without a listening plugin one check.
    pub(crate) fn ask_spawn_change(
        &self,
        world: HookWorld<'_>,
        player: u128,
        change: &mut SpawnChange,
    ) -> bool {
        if !self
            .host
            .wants(soulshale_abi::events::event::PLAYER_SPAWN_CHANGE)
        {
            return true;
        }
        let asked = Location {
            world: self
                .dimensions
                .world(&change.dimension)
                .map_or(self.world, |w| u32::from(w.0)),
            pos: [change.pos.x, change.pos.y, change.pos.z].map(f64::from),
            yaw: change.yaw,
            pitch: change.pitch,
        };
        let mut point = SpawnPoint {
            cause: change.cause,
            state: change.state.map(|s| s.0),
            location: asked,
            forced: change.forced,
            notify: change.notify,
            message: None,
            cleared: change.cleared,
        };
        if !self
            .host
            .spawn_change(&mut self.view(world), player, &mut point)
        {
            return false;
        }
        change.cleared = point.cleared;
        if change.cleared {
            return true;
        }
        change.forced = point.forced;
        change.notify = point.notify;
        change.message = point
            .message
            .as_ref()
            .map(crate::player_events::new_component);
        let to = point.location;
        if to == asked {
            return true;
        }
        let world = u16::try_from(to.world)
            .ok()
            .and_then(|w| self.dimensions.name(WorldId(w)));
        let [x, y, z] = to.pos;
        match world {
            Some(name)
                if to.pos.iter().all(|v| v.abs() < 30_000_000.0)
                    && to.yaw.is_finite()
                    && to.pitch.is_finite() =>
            {
                name.clone_into(&mut change.dimension);
                change.pos = BlockPos::new(floor(x), floor(y), floor(z));
                change.yaw = wrap_degrees_f(to.yaw);
                change.pitch = to.pitch.clamp(-90.0, 90.0);
            }
            _ => log::warn!(
                "A plugin set a respawn point at a place that does not exist ({:?} in world {}): \
                 it stays where it was to be set",
                to.pos,
                to.world
            ),
        }
        true
    }
}
