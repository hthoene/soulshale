//! The permanent attribute modifiers a mob gets for the way it spawned (`Mob.finalizeSpawn`,
//! `Zombie.handleAttributes`, reinforcements). They live in the mob's modifiers like any other and
//! are saved with its attributes.

use super::entity_nbt::NbtAttributes;
use super::{Kind, MobData};
use crate::effect::Operation;
use crate::effect::attribute::{Attribute, Modifier};

const RANDOM_SPAWN_BONUS: &str = "minecraft:random_spawn_bonus";
const ZOMBIE_RANDOM_SPAWN_BONUS: &str = "minecraft:zombie_random_spawn_bonus";
const LEADER_ZOMBIE_BONUS: &str = "minecraft:leader_zombie_bonus";
const CALLER_CHARGE: &str = "minecraft:reinforcement_caller_charge";
const CALLEE_CHARGE: &str = "minecraft:reinforcement_callee_charge";

/// The spread of the follow range's `random_spawn_bonus` (`triangle(0.0, ...)`).
pub const FOLLOW_RANGE_SPREAD: f64 = 0.114_850_000_000_000_01;

/// The attributes with a spawn modifier and its id.
const SPAWN_MODIFIERS: [(Attribute, &str); 7] = [
    (Attribute::FOLLOW_RANGE, RANDOM_SPAWN_BONUS),
    (Attribute::FOLLOW_RANGE, ZOMBIE_RANDOM_SPAWN_BONUS),
    (Attribute::KNOCKBACK_RESISTANCE, RANDOM_SPAWN_BONUS),
    (Attribute::MAX_HEALTH, LEADER_ZOMBIE_BONUS),
    (Attribute::SPAWN_REINFORCEMENTS, LEADER_ZOMBIE_BONUS),
    (Attribute::SPAWN_REINFORCEMENTS, CALLER_CHARGE),
    (Attribute::SPAWN_REINFORCEMENTS, CALLEE_CHARGE),
];

/// Whether `x` is a spawn modifier: the mob's own one is the current one.
pub fn is_spawn_modifier(x: &Modifier) -> bool {
    SPAWN_MODIFIERS.contains(&(x.attribute, &*x.id))
}

fn of(m: &MobData, attribute: Attribute, id: &str) -> Option<f64> {
    let mut all = m.effects.modifiers.of(attribute);
    all.find(|x| &*x.id == id).map(|x| x.amount)
}

/// `addOrReplacePermanentModifier`; the mob's value follows at once. Its health is held to the
/// maximum with the next tick (`refreshDirtyAttributes`): a horse starts with that of its type.
fn set(m: &mut MobData, attribute: Attribute, id: &str, amount: f64, operation: Operation) {
    m.effects.modifiers.set(attribute, id, amount, operation);
    let (health, absorption) = (m.health, m.absorption);
    crate::effect::living::apply_mob_modifiers(m, &[attribute]);
    (m.health, m.absorption) = (health, absorption);
}

/// Whether the mob has the follow range's `random_spawn_bonus` (`Mob.finalizeSpawn` draws none
/// then).
pub fn has_follow_bonus(m: &MobData) -> bool {
    of(m, Attribute::FOLLOW_RANGE, RANDOM_SPAWN_BONUS).is_some()
}

/// The follow range's `random_spawn_bonus` of `Mob.finalizeSpawn`.
pub fn follow_bonus(m: &mut MobData, bonus: f64) {
    let (attribute, operation) = (Attribute::FOLLOW_RANGE, Operation::AddMultipliedBase);
    set(m, attribute, RANDOM_SPAWN_BONUS, bonus, operation);
}

/// `Zombie.handleAttributes`: the knockback resistance bonus.
pub fn knockback_bonus(m: &mut MobData, bonus: f64) {
    let (attribute, operation) = (Attribute::KNOCKBACK_RESISTANCE, Operation::AddValue);
    set(m, attribute, RANDOM_SPAWN_BONUS, bonus, operation);
}

/// `Zombie.handleAttributes`: the second follow range bonus.
pub fn zombie_follow_bonus(m: &mut MobData, bonus: f64) {
    let (attribute, operation) = (Attribute::FOLLOW_RANGE, Operation::AddMultipliedTotal);
    set(m, attribute, ZOMBIE_RANDOM_SPAWN_BONUS, bonus, operation);
}

/// `Zombie.handleAttributes`: a leader's reinforcement chance and maximum health.
pub fn leader_bonus(m: &mut MobData, reinforcements: f64, health: f64) {
    let (chance, id) = (Attribute::SPAWN_REINFORCEMENTS, LEADER_ZOMBIE_BONUS);
    set(m, chance, id, reinforcements, Operation::AddValue);
    let total = Operation::AddMultipliedTotal;
    set(m, Attribute::MAX_HEALTH, id, health, total);
}

/// `Zombie.randomizeReinforcementsChance`: the base chance.
pub fn set_reinforcement_base(m: &mut MobData, base: f64) {
    let attribute = Attribute::SPAWN_REINFORCEMENTS;
    m.effects.modifiers.set_base(attribute, base);
}

/// `getAttributeValue(SPAWN_REINFORCEMENTS_CHANCE)`.
pub fn reinforcement_chance(m: &MobData) -> f64 {
    let attribute = Attribute::SPAWN_REINFORCEMENTS;
    let base = attribute.base_of(m.kind.type_id());
    m.effects.modifiers.value(attribute, base)
}

/// A zombie that called a reinforcement: its chance drops with each one.
pub fn charge_caller(m: &mut MobData) {
    let attribute = Attribute::SPAWN_REINFORCEMENTS;
    let amount = of(m, attribute, CALLER_CHARGE).unwrap_or(0.0) - 0.05;
    set(m, attribute, CALLER_CHARGE, amount, Operation::AddValue);
}

/// The reinforcement a zombie called.
pub fn charge_callee(m: &mut MobData) {
    let (attribute, amount) = (Attribute::SPAWN_REINFORCEMENTS, -f64::from(0.05_f32));
    set(m, attribute, CALLEE_CHARGE, amount, Operation::AddValue);
}

/// Adds the spawn modifiers to the `attributes` list of `out`.
pub fn save(m: &MobData, out: &mut soulshale_nbt::Compound) {
    let mut own = NbtAttributes::default();
    for (attribute, _) in SPAWN_MODIFIERS {
        if own.get_mut(attribute).is_some() {
            continue;
        }
        let mut all = m
            .effects
            .modifiers
            .of(attribute)
            .filter(|x| is_spawn_modifier(x));
        if let Some(first) = all.next() {
            let base = current_base(m, attribute);
            let entry = own.entry(attribute, base);
            entry.modifiers.push(first.clone());
            entry.modifiers.extend(all.cloned());
        }
    }
    own.save(out);
}

/// `getAttributeBaseValue`.
pub fn current_base(m: &MobData, attribute: Attribute) -> f64 {
    crate::effect::living::mob_attribute_base(m, attribute)
        .or_else(|| m.effects.modifiers.base(attribute))
        .unwrap_or_else(|| attribute.base_of(m.kind.type_id()))
}

/// The follow range base of a saved mob. Betas up to 42 saved a zombie villager made from a
/// villager with both follow range bonuses in the base and the second one as a modifier too: the
/// base loses that one. The missing `random_spawn_bonus` tells it from every other zombie.
pub fn loaded_follow_base(kind: Kind, base: f64, modifiers: &[Modifier]) -> f64 {
    let bonus = |id: &str| modifiers.iter().find(|x| &*x.id == id).map(|x| x.amount);
    if kind == Kind::ZombieVillager
        && bonus(RANDOM_SPAWN_BONUS).is_none()
        && let Some(second) = bonus(ZOMBIE_RANDOM_SPAWN_BONUS)
    {
        let first = base / (1.0 + second);
        let own = Attribute::FOLLOW_RANGE.base_of(kind.type_id());
        if (first / own - 1.0).abs() <= FOLLOW_RANGE_SPREAD {
            return first;
        }
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mob::entity_nbt::{load_attributes, modifier_tag};
    use crate::mob::fam::undead::zombies::save_attributes;
    use soulshale_nbt::{Compound, List, Tag};

    fn saved(m: &MobData) -> Compound {
        let mut out = Compound::new();
        if m.kind == Kind::Wolf {
            crate::mob::fam::companion::save_attributes(m, &mut out);
        } else {
            save_attributes(m, &mut out);
        }
        save(m, &mut out);
        out
    }

    /// The spawn bonuses are modifiers on the type's base values. Saved and loaded they stay the
    /// same and count once, also with the mob's kept instances; what an older version saved with
    /// a bonus in the base loses that one.
    #[test]
    fn spawn_bonuses_are_modifiers_and_survive_a_save_once() {
        for kind in [Kind::Zombie, Kind::Wolf] {
            let mut m = MobData::new(kind, 1);
            let own = m.attrs;
            follow_bonus(&mut m, 0.1);
            let mut follow = own.follow_range + own.follow_range * 0.1;
            if kind == Kind::Zombie {
                set_reinforcement_base(&mut m, 0.08);
                knockback_bonus(&mut m, 0.03);
                zombie_follow_bonus(&mut m, 1.2);
                leader_bonus(&mut m, 0.6, 2.0);
                charge_caller(&mut m);
                charge_caller(&mut m);
                charge_callee(&mut m);
                follow *= 1.0 + 1.2;
                assert!((m.attrs.max_health - own.max_health * 3.0).abs() < 1e-9);
                assert!((m.attrs.knockback_resistance - 0.03).abs() < 1e-12);
                let chance = 0.08 + 0.6 - 0.1 - f64::from(0.05_f32);
                assert!((reinforcement_chance(&m) - chance).abs() < 1e-12);
            }
            assert!((m.attrs.follow_range - follow).abs() < 1e-9);
            let base = current_base(&m, Attribute::FOLLOW_RANGE);
            assert_eq!(base.to_bits(), own.follow_range.to_bits());

            let first = saved(&m);
            let mut n = MobData::new(kind, 2);
            load_attributes(&mut n, first.get("attributes"));
            assert!(has_follow_bonus(&n));
            assert_eq!(n.attrs, m.attrs);
            assert_eq!(
                reinforcement_chance(&n).to_bits(),
                reinforcement_chance(&m).to_bits()
            );
            let mut kept = NbtAttributes::default();
            kept.read(kind, first.get("attributes"));
            let mut second = saved(&n);
            kept.save(&mut second);
            assert_eq!(first, second);
        }

        // A zombie villager with both bonuses in the base and the second one as a modifier.
        let own = Attribute::FOLLOW_RANGE.base_of(Kind::ZombieVillager.type_id());
        let old = |kind: Kind, base: f64| {
            let mut c = Compound::new();
            c.insert("id", Attribute::FOLLOW_RANGE.name());
            c.insert("base", base);
            let second = Modifier {
                attribute: Attribute::FOLLOW_RANGE,
                id: ZOMBIE_RANDOM_SPAWN_BONUS.into(),
                amount: 1.2,
                operation: Operation::AddMultipliedTotal,
            };
            c.insert("modifiers", List(vec![modifier_tag(&second)]));
            let mut m = MobData::new(kind, 3);
            load_attributes(&mut m, Some(&Tag::List(List(vec![Tag::Compound(c)]))));
            m.attrs.follow_range
        };
        let once = own * 1.05 * 2.2;
        assert!((old(Kind::ZombieVillager, once) - once).abs() < 1e-9);
        assert!((old(Kind::ZombieVillager, own) - own * 2.2).abs() < 1e-9);
        assert!((old(Kind::Zombie, once) - once * 2.2).abs() < 1e-9);
    }
}
