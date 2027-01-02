//! What plugins read of the fluids around an entity.

use soulshale_base::Vec3;
use soulshale_data::entity::ids;
use soulshale_world::entity::EntityId;

use crate::entities::Entities;
use crate::level::Level;
use crate::mob::boss::special::SpecialData;
use crate::survival::FluidTouch;
use crate::survival::blocks::{BlockFacts, fluid_contact};

/// What the last fluid update of an entity that is no player found (`Entity.fluidInteraction`);
/// nothing for the kinds that never look for fluids. `level` is asked for the kinds whose
/// fluids the game does not follow.
pub fn fluid_touch(ents: &Entities, level: Option<&Level>, id: EntityId) -> FluidTouch {
    if let Some(m) = ents.mob(id) {
        return (&m.fluids).into();
    }
    if let Some(d) = ents.item(id) {
        return d.fluid_touch;
    }
    if let Some(d) = ents.missile(id) {
        return d.fluids.touch;
    }
    if let Some(d) = ents.experience_orb(id) {
        return d.fluid_touch;
    }
    if let Some(b) = ents.boat(id) {
        // `AbstractBoat.isUnderWater` goes by its status instead of its eyes.
        return b.fluid_touch.with_eyes_in_water(b.is_under_water());
    }
    if let Some(m) = ents.minecart(id) {
        return m.fluid_touch;
    }
    if let Some(d) = ents.primed_tnt(id) {
        return d.fluid_touch;
    }
    match ents.special(id) {
        Some(SpecialData::WitherSkull(s)) => return s.fluids.touch,
        Some(SpecialData::DragonFireball(f)) => return f.fluids.touch,
        Some(SpecialData::ThrownPotion(p)) => return p.fluids.touch,
        _ => {}
    }
    // These update their fluids in `baseTick` like all others, but nothing in the game asks.
    let (Some(e), Some(level)) = (ents.store.get(id), level) else {
        return FluidTouch::default();
    };
    if ![
        ids::AREA_EFFECT_CLOUD,
        ids::LIGHTNING_BOLT,
        ids::OMINOUS_ITEM_SPAWNER,
    ]
    .contains(&e.kind())
    {
        return FluidTouch::default();
    }
    let eye = e.pos() + Vec3::new(0.0, f64::from(e.kind().info().eye_height), 0.0);
    (&fluid_contact(&level.view(), BlockFacts::fluids_only(), e.aabb(), eye)).into()
}
