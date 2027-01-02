//! What plugins read of the fluids and the powder snow around an entity.

use soulshale_base::{BlockPos, Vec3};
use soulshale_data::block::ids::POWDER_SNOW;
use soulshale_data::entity::ids;
use soulshale_world::entity::EntityId;

use crate::entities::Entities;
use crate::level::Level;
use crate::mob::boss::special::SpecialData;
use crate::survival::FluidTouch;
use crate::survival::blocks::{BlockAccess as _, BlockFacts, fluid_contact};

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

/// Whether an entity that is no player was in powder snow in its last tick or the one before
/// (`isInPowderSnow || wasInPowderSnow`). Only mobs keep that; the other kinds powder snow
/// acts on are in it while their box touches some.
pub fn in_powder_snow(ents: &Entities, level: Option<&Level>, id: EntityId) -> bool {
    if let Some(m) = ents.mob(id) {
        return m.in_powder_snow || m.was_in_powder_snow;
    }
    let (Some(e), Some(level)) = (ents.store.get(id), level) else {
        return false;
    };
    let acted_on = ents.item(id).is_some()
        || ents.missile(id).is_some()
        || ents.experience_orb(id).is_some()
        || ents.boat(id).is_some()
        || ents.minecart(id).is_some()
        || ents.primed_tnt(id).is_some()
        || [ids::FALLING_BLOCK, ids::END_CRYSTAL].contains(&e.kind());
    if !acted_on {
        return false;
    }
    // `checkInsideBlocks` shrinks the box by this much.
    let b = e.aabb().inflate(-1.0e-5, -1.0e-5, -1.0e-5);
    let min = BlockPos::containing(b.min_x, b.min_y, b.min_z);
    let max = BlockPos::containing(b.max_x, b.max_y, b.max_z);
    let view = level.view();
    (min.y..=max.y).any(|y| {
        (min.z..=max.z).any(|z| {
            (min.x..=max.x).any(|x| {
                view.block_state(BlockPos::new(x, y, z))
                    .is_some_and(|s| s.block() == POWDER_SNOW)
            })
        })
    })
}
