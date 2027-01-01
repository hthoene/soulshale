//! Generated from the ABI's definition of the events by `tests/generated.rs`: do not edit.

//! `cancel` of the events that cannot be cancelled: it warns.

#![allow(clippy::wildcard_imports, reason = "records of all areas")]

use super::*;
use crate::event::Event;

impl PlayerJoinEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::PlayerLogin` instead")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::PlayerLogin` instead")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl PlayersMovedEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::PlayerMove` instead")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::PlayerMove` instead")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl ResourcePackEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl ExpChangeEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_amount`")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_amount`")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl PlayerWorldEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl AdvancementEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::PlayerAdvancementCriterion` instead")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::PlayerAdvancementCriterion` instead")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl PluginMessageEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl CustomClickEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl LocaleChangeEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl EggThrowEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_hatching`, `set_hatches`, `set_hatch_type`")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_hatching`, `set_hatches`, `set_hatch_type`")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl ClientOptionsEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl ClientLoadedEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl InputEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::PlayerMove` instead")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::PlayerMove` instead")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl UnknownEntityEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl RecipeBookSettingsEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl ConnectionCloseEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl SpawnLocationEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_location`")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_location`")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl UnknownCommandEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_message`")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_message`")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl PlayerConfigureEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl RespawnLocationEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_location`")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_location`")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl CookieEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl PermissionsEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl PlayersCarriedEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::VehicleSteer` instead")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::VehicleSteer` instead")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl EntityDeathEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::EntityDying` instead")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::EntityDying` instead")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl EntityDropsEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_drops`, `set_experience`")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_drops`, `set_experience`")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl EquipmentChangeEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl EntityItemEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::ItemDamage` instead")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::ItemDamage` instead")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl LevelChangeEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl EntitiesMovedEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl VehicleMoveEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::VehicleSteer` instead")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::VehicleSteer` instead")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl VehicleBlockEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl CanBuildEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_buildable`")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_buildable`")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl RedstoneEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_new_power`")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_new_power`")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl BlockBreakBlockEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_drops`")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_drops`")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl BreakProgressEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::BlockBreak` instead")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::BlockBreak` instead")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl PhysicsBatchEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::BlockPhysics` instead")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::BlockPhysics` instead")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl BlocksEditedEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl CraftPrepareEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::CraftItem` instead")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; cancel `event::CraftItem` instead")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl AnvilPrepareEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_cost`")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_cost`")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl FurnaceExtractEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_experience`")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_experience`")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl ResultPrepareEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl CookStartEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_ticks`")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_ticks`")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl HopperSearchEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_search`, `set_flags`")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_search`, `set_flags`")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl SlotChangeEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_advancements`")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_advancements`")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl BundleSelectEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_selected`")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_selected`")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl MenuLockEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_allowed`, `set_notify`")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_allowed`, `set_notify`")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl BlockExpEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_experience`")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled; change it with `set_experience`")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl ChunkEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl WorldEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl OverloadEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl SpawnChangeEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl DifficultyEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl ChunksSavedEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl WorldFailedEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl WorldSnapshotEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl ChunkEntitiesEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl FormResponseEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl TickEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl PluginStateEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl ReloadEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl PluginApiEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl HandlersEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl WhitelistToggleEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl ServerLogEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl PlayersSavedEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl BanChangeEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl ReportEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl ReloadFinishEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl PaymentsSavedEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl OperatorChangeEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}

impl WhitelistSwitchEvent<'_> {
    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn cancel(&mut self) {
        Event::cancel(self);
    }

    /// Has no effect: this event cannot be cancelled.
    #[deprecated(since = "2.4.0", note = "no effect: this event cannot be cancelled")]
    pub fn set_cancelled(&mut self, cancelled: bool) {
        Event::set_cancelled(self, cancelled);
    }
}
