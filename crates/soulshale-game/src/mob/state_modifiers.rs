//! The transient attribute modifiers mobs give themselves for a while (a target, anger, their
//! age): none is saved, as the state that gives it adds it again.

use super::{Attrs, Kind, MobData, Tick};
use crate::effect::Operation;
use crate::effect::attribute::Attribute;

/// A modifier a mob's state adds and removes.
#[derive(Clone, Copy, Debug)]
pub struct StateModifier {
    attribute: Attribute,
    id: &'static str,
    amount: f64,
    operation: Operation,
}

const fn speed(id: &'static str, amount: f64, operation: Operation) -> StateModifier {
    StateModifier {
        attribute: Attribute::MOVEMENT_SPEED,
        id,
        amount,
        operation,
    }
}

/// `Enderman.SPEED_MODIFIER_ATTACKING`: while it has a target.
pub const ENDERMAN_ATTACKING: StateModifier =
    speed("minecraft:attacking", 0.15_f32 as f64, Operation::AddValue);
/// `ZombifiedPiglin.SPEED_MODIFIER_ATTACKING`: while an adult is angry.
pub const ZOMBIFIED_PIGLIN_ATTACKING: StateModifier =
    speed("minecraft:attacking", 0.05, Operation::AddValue);
/// `Zombie.SPEED_MODIFIER_BABY`.
pub const ZOMBIE_BABY: StateModifier = speed("minecraft:baby", 0.5, Operation::AddMultipliedBase);
/// `Piglin.SPEED_MODIFIER_BABY`.
pub const PIGLIN_BABY: StateModifier = speed(
    "minecraft:baby",
    0.2_f32 as f64,
    Operation::AddMultipliedBase,
);
/// `Strider.SUFFOCATING_MODIFIER`: away from lava.
pub const STRIDER_SUFFOCATING: StateModifier = speed(
    "minecraft:suffocating",
    -0.34_f32 as f64,
    Operation::AddMultipliedBase,
);
/// `Witch.SPEED_MODIFIER_DRINKING`: a drinking witch stands still, also with Speed.
pub const WITCH_DRINKING: StateModifier = speed("minecraft:drinking", -0.25, Operation::AddValue);
/// `LivingEntity.SPEED_MODIFIER_SPRINTING`: cats and ocelots, others where a plugin sets it.
pub const SPRINTING: StateModifier = speed(
    "minecraft:sprinting",
    0.3_f32 as f64,
    Operation::AddMultipliedTotal,
);
/// `Rabbit.EVIL_ATTACK_POWER_MODIFIER` of the killer bunny.
pub const RABBIT_EVIL: StateModifier = StateModifier {
    attribute: Attribute::ATTACK_DAMAGE,
    id: "minecraft:evil",
    amount: 5.0,
    operation: Operation::AddValue,
};

impl StateModifier {
    /// Adds the modifier or takes it away; returns whether that changed anything. The value
    /// follows with the mob's next effect sync, at the start of its tick.
    pub fn set(self, m: &mut MobData, on: bool) -> bool {
        let modifiers = &mut m.effects.modifiers;
        if !on {
            return modifiers.remove(self.attribute, self.id);
        }
        let there = modifiers
            .of(self.attribute)
            .any(|x| &*x.id == self.id && x.operation == self.operation);
        if !there {
            modifiers.set(self.attribute, self.id, self.amount, self.operation);
        }
        !there
    }

    /// [`Self::set`] in the mob's tick: the value and the trackers follow at once.
    pub fn set_now(self, t: &mut Tick<'_, '_>, on: bool) {
        if self.set(t.mob(), on) {
            let id = t.id;
            crate::effect::living::sync_mob(&t.level.seeds, t.ents, t.env.out, id);
        }
    }
}

/// The movement speed base of a saved mob of `kind`. Betas up to 42 added the modifiers above to
/// the base itself and saved it so, also more than once for a mob saved with a target again and
/// again: such a base is the kind's own.
pub fn loaded_speed_base(kind: Kind, base: f64) -> f64 {
    let own = Attrs::of(kind.type_id()).movement_speed;
    let extra = base - own;
    // The kinds' speeds are `float`s: a rounder number a command gave is farther away than this.
    let is = |sum: f64| (extra - sum).abs() < 1e-10;
    let times = |boost: f64| is((extra / boost).round() * boost);
    let added = match kind {
        Kind::Enderman => times(0.15),
        Kind::ZombifiedPiglin => times(0.05),
        Kind::Piglin => is(own * 0.2),
        Kind::Strider => is(-own * 0.34),
        _ => false,
    };
    if added { own } else { base }
}

#[cfg(test)]
mod tests {
    use super::*;
    use soulshale_nbt::{Compound, List, Tag};

    /// A boost counts once with Speed (as `AttributeInstance.calculateValue`) and is not saved; a
    /// mob an older version saved with the boost in its base gets its own speed back.
    #[test]
    fn a_boost_is_a_modifier_and_never_saved() {
        let load = |kind: Kind, base: f64| {
            let mut c = Compound::new();
            c.insert("id", Attribute::MOVEMENT_SPEED.name());
            c.insert("base", base);
            let list = Tag::List(List(vec![Tag::Compound(c)]));
            let mut m = MobData::new(kind, 2);
            crate::mob::entity_nbt::load_attributes(&mut m, Some(&list));
            m.attrs.movement_speed
        };
        for (kind, boost, old) in [
            (Kind::Enderman, ENDERMAN_ATTACKING, 0.15),
            (Kind::Enderman, ENDERMAN_ATTACKING, 0.15 + 0.15),
            (Kind::ZombifiedPiglin, ZOMBIFIED_PIGLIN_ATTACKING, 0.05),
            (Kind::Piglin, PIGLIN_BABY, f64::from(0.35_f32) * 0.2),
            (
                Kind::Strider,
                STRIDER_SUFFOCATING,
                -(f64::from(0.175_f32) * 0.34),
            ),
            (Kind::Husk, ZOMBIE_BABY, 0.0),
        ] {
            let own = Attrs::of(kind.type_id()).movement_speed;
            let mut m = MobData::new(kind, 1);
            m.tick_count = 1;
            assert!(boost.set(&mut m, true) && !boost.set(&mut m, true));
            let (id, total) = ("minecraft:effect.speed", Operation::AddMultipliedTotal);
            let modifiers = &mut m.effects.modifiers;
            modifiers.set(Attribute::MOVEMENT_SPEED, id, 0.2, total);
            let dirty = modifiers.take_dirty();
            crate::effect::living::apply_mob_modifiers(&mut m, &dirty);
            let boosted = match boost.operation {
                Operation::AddValue => own + boost.amount,
                _ => own + own * boost.amount,
            };
            assert!(
                (m.attrs.movement_speed - boosted * 1.2).abs() < 1e-12,
                "{kind:?}"
            );

            let mut saved = Compound::new();
            if kind == Kind::Husk {
                crate::mob::fam::undead::zombies::save_attributes(&m, &mut saved);
            } else {
                saved.insert("attributes", List(crate::mob::nbt::created_attributes(&m)));
            }
            let text = format!("{:?}", saved.get("attributes"));
            assert!(!text.contains(boost.id), "{text}");
            let mut n = MobData::new(kind, 2);
            crate::mob::entity_nbt::load_attributes(&mut n, saved.get("attributes"));
            assert_eq!(n.attrs.movement_speed.to_bits(), own.to_bits(), "{text}");

            assert_eq!(load(kind, own + old).to_bits(), own.to_bits(), "{kind:?}");
            assert_eq!(load(kind, 0.45).to_bits(), 0.45_f64.to_bits(), "{kind:?}");
        }
    }
}
