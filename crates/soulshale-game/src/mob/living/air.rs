//! Moved out of the parent module to keep it within the file size limit.

#[allow(clippy::wildcard_imports, reason = "moved out of the parent module")]
use super::*;

pub(super) fn m_air(t: &Tick<'_, '_>) -> i32 {
    t.mob_ref().air
}

/// `setAirSupply` with Bukkit's `EntityAirChangeEvent`.
pub(super) fn set_air(t: &mut Tick<'_, '_>, new: i32) {
    let old = t.mob_ref().air;
    let air = crate::gameplay_actions::air(t.ents, t.id, old, new);
    t.mob().air = air;
}
