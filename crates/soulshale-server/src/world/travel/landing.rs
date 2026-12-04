//! Where a traveller lands ([`Landing`]) and the plugins' say on it (`ENTITY_PORTAL_EXIT`).

use soulshale_base::{BlockPos, Vec3};
use soulshale_nbt::Compound;

use super::placement::containing;
use crate::world::ServerWorld;

/// Where a player lands and what the teleport keeps (`TeleportTransition`).
pub(super) struct Landing {
    pub(super) pos: Vec3,
    pub(super) y_rot: f32,
    pub(super) x_rot: f32,
    /// [`relative`](super::relative) bits of the teleport.
    pub(super) relatives: i32,
    /// `PLAY_PORTAL_SOUND`.
    pub(super) sound: bool,
    /// `placePortalTicket` at this position.
    pub(super) ticket: Option<BlockPos>,
    /// `missingRespawnBlock`: the bed or anchor is gone (the respawn point is cleared).
    pub(super) missing: bool,
}

impl ServerWorld {
    /// `ENTITY_PORTAL_EXIT` (Bukkit's `EntityPortalExitEvent`) of the entity saved as `nbt`
    /// coming out of a portal: plugins may move the landing within this world.
    pub(super) fn portal_exit(&self, nbt: &Compound, landing: &mut Landing) {
        let slot = soulshale_abi::host_slot::ENTITY_PORTAL_EXIT;
        let Some(hooks) = self.level.hooks_for(slot) else {
            return;
        };
        let mut ev = soulshale_game::hooks::Event {
            entity: soulshale_game::mob::nbt::uuid_of(nbt).unwrap_or(0),
            to: soulshale_game::hooks::Place::looking(landing.pos, landing.y_rot, landing.x_rot),
            ..soulshale_game::hooks::Event::new(slot)
        };
        hooks.event(soulshale_game::hooks::HookWorld::of(&self.level), &mut ev);
        if ev.to.world.is_none() && ev.to.vec() != landing.pos {
            landing.pos = ev.to.vec();
            landing.ticket = Some(containing(landing.pos));
        }
    }
}
