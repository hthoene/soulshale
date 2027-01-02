//! Entity state that plugins set through the Paper and Bukkit API and Vanilla does not have.
//! Only entities that have any keep an entry, so a world without plugins pays nothing. The mob
//! states plugins write through Vanilla's own fields are [`crate::mob::fam::plugin_state`].

pub(crate) mod entity;
pub(crate) mod extra;
pub(crate) mod fluids;
pub(crate) mod more;
pub(crate) mod player;

pub use crate::mob_kind::default_max_air;
pub use crate::state::plugin_state::extra::{PendingBreak, RunAs};
pub use entity::CartMods;
pub use extra::{default_air_drag, default_gravity, living_air_drag};
pub use fluids::{fluid_touch, in_powder_snow};
pub use more::{OrbCause, PiglinItems};
pub use player::{MARK_KEYS, PluginMarks, saved_hidden};
