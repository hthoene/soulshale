use crate::state::MobData;
use soulshale_base::Vec3;
use soulshale_item::effect::attribute::{Attribute, Modifier, Modifiers};
use soulshale_nbt::{Compound, Tag};
use soulshale_world::entity::Rotation;

/// The `attributes` a mob was given (by NBT or a base value change), which its save keeps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NbtAttributes(pub Vec<NbtAttribute>);

/// One `AttributeInstance.Packed`: the base value and the permanent modifiers.
#[derive(Clone, Debug, PartialEq)]
pub struct NbtAttribute {
    pub attribute: Attribute,
    pub base: f64,
    pub modifiers: Vec<Modifier>,
}

impl NbtAttribute {
    /// The base value to keep: as it was saved, also beyond the attribute's range (only the
    /// value computed from it is clamped); one that is not finite is put into the range of
    /// `own`.
    pub fn finite_base(&self, own: &Modifiers) -> f64 {
        if self.base.is_finite() {
            self.base
        } else {
            own.sanitize(self.attribute, self.base)
        }
    }
}

/// The common part of an entity loaded from NBT.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoadedEntity {
    pub pos: Vec3,
    pub velocity: Vec3,
    pub rot: Rotation,
    pub uuid: u128,
    pub on_ground: bool,
}

/// A mob loaded from entity NBT: what its entity starts with and its kind data.
#[derive(Debug)]
pub struct LoadedMob {
    pub pos: Vec3,
    pub velocity: Vec3,
    pub rot: Rotation,
    pub uuid: u128,
    pub on_ground: bool,
    pub data: MobData,
}

/// What a spawner already made of the entity it adds with `Level::add_spawned`.
#[derive(Debug)]
pub enum SpawnedRoot {
    /// A mob read from the data, checked and equipped.
    Mob(Box<LoadedMob>),
    /// Nothing but the seed its constructor took from the entity seed stream.
    Other(i64),
}

/// The entity data of the `Passengers` of `nbt`.
pub(crate) fn passengers(nbt: &Compound) -> impl Iterator<Item = &Compound> {
    let list = match nbt.get("Passengers") {
        Some(Tag::List(list)) => list.0.as_slice(),
        _ => &[],
    };
    list.iter().filter_map(Tag::as_compound)
}
