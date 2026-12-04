//! A world's bosses: the dragon fight's saved state and the boss bars plugins read and
//! change (`Boss.getBossBar`).

use soulshale_game::boss_bar::BossBar;
use soulshale_game::mob::boss::wither;
use soulshale_world::entity::EntityId;

use super::WorldMobs;

impl WorldMobs {
    /// Hands the fight's changed state to its saved data.
    pub(super) fn store_fight(&mut self) {
        if let (Some(fight), Some(data)) = (&mut self.fight, &self.fight_data)
            && fight.take_dirty()
        {
            *data
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(fight.save());
        }
    }

    /// The boss bar an entity has now: the fight's for its dragon, else a wither's once it
    /// ticked.
    pub(crate) fn boss_bar(&self, id: EntityId, uuid: u128) -> Option<&BossBar> {
        if let Some(fight) = &self.fight
            && fight.dragon_uuid == Some(uuid)
        {
            return Some(fight.bar());
        }
        self.cx.boss_bars.get(&id)
    }

    /// The boss bar of an entity for plugins: the fight's for its dragon, else a wither's
    /// (`seed` from `wither::bar_seed`, made as its first tick makes it).
    pub(crate) fn boss_bar_mut(
        &mut self,
        id: EntityId,
        uuid: u128,
        seed: Option<(u128, i32)>,
    ) -> Option<&mut BossBar> {
        if let Some(fight) = &mut self.fight
            && fight.dragon_uuid == Some(uuid)
        {
            return Some(fight.bar_mut());
        }
        seed.map(|seed| wither::plugin_bar(&mut self.cx, id, seed))
    }
}
