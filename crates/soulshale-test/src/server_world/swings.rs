//! The arm swings the recorder leaves out: it calls `useItemOn`, `useItem` and `interactOn`
//! itself, and only the packet handlers around them swing the player's arm.

use soulshale_protocol::sets::ServerboundPlay;

use super::ServerWorld;

impl ServerWorld {
    /// Sends the packet of an action. The swing of a use ends with this tick, before it turns the
    /// body (`LivingEntity.tick`); a swing the player had before goes on.
    pub(super) fn send_use(&mut self, name: &str, packet: ServerboundPlay) -> Result<(), String> {
        if matches!(
            packet,
            ServerboundPlay::UseItemOn(_)
                | ServerboundPlay::UseItem(_)
                | ServerboundPlay::Interact(_)
        ) {
            let id = self.player(name)?;
            let level = self.server.world(self.selected_player).level_mut();
            if (level.entities.player(id)).is_some_and(|p| p.survival.swing.is_none()) {
                self.unswung.push(name.to_owned());
            }
        }
        self.send(name, packet)
    }

    /// After a tick: ends the swings its uses began.
    pub(super) fn drop_use_swings(&mut self) {
        for name in std::mem::take(&mut self.unswung) {
            // A player may have left in the tick.
            let Ok(id) = self.player(&name) else {
                continue;
            };
            let level = self.server.world(self.selected_player).level_mut();
            if let Some(p) = level.entities.player_mut(id) {
                p.survival.swing = None;
            }
        }
    }
}
