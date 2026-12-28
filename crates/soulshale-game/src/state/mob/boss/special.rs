use crate::state::mob::boss::{dragon, wither};
use soulshale_data::entity::{EntityTypeId, ids};

/// The kind data of a special entity.
#[derive(Clone, Debug, PartialEq, soulshale_macros::CutTracked)]
pub enum SpecialData {
    WitherSkull(Box<wither::Skull>),
    EndCrystal(Box<dragon::Crystal>),
    DragonFireball(Box<dragon::Fireball>),
    ThrownPotion(Box<crate::state::effect::thrown::ThrownPotion>),
    OminousItemSpawner(Box<crate::state::block::trial_spawner::ominous::OminousItemSpawner>),
}

/// Whether entities of `kind` carry [`SpecialData`].
pub fn is_special_kind(kind: EntityTypeId) -> bool {
    kind == ids::WITHER_SKULL
        || kind == ids::END_CRYSTAL
        || kind == ids::DRAGON_FIREBALL
        || crate::state::effect::thrown::is_thrown_potion(kind)
        || kind == ids::OMINOUS_ITEM_SPAWNER
}
