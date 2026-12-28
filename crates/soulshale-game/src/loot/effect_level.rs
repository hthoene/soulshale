//! The level and the holder behind the effects of an enchanted item
//! (`Enchantment.itemContext` and `Enchantment.entityContext`).

use std::sync::OnceLock;

use soulshale_base::Vec3;
use soulshale_data::entity::EntityTypeId;
use soulshale_gamedata::enchant::{ContextEntities, EffectWorld, EnchantContext};
use soulshale_gamedata::predicate::EntityFacts;
use soulshale_item::damage::DamageTypes;
use soulshale_world::entity::EntityId;

use super::EnchantWorld;
use crate::actions::{Game, MobActions};
use crate::item::ItemStack;
use crate::state::{Entities, Level};

/// What the effects of an item may ask of its surroundings. Making one costs nothing: the
/// context is built when a condition asks for it.
#[derive(Clone, Copy, Debug)]
pub struct EffectLevel<'a> {
    level: Option<&'a Level>,
    holder: Holder<'a>,
}

#[derive(Clone, Copy, Debug)]
enum Holder<'a> {
    /// `itemContext`: the effect has none.
    None,
    Entity(&'a Entities, EntityId),
    /// An entity in its constructor, at its first position.
    New(EntityTypeId, Vec3),
}

impl<'a> EffectLevel<'a> {
    /// `itemContext`; without a level its conditions do not hold.
    pub fn item(level: Option<&'a Level>) -> Self {
        EffectLevel {
            level,
            holder: Holder::None,
        }
    }

    /// `entityContext` of the entity `id` among `ents`.
    pub fn held(level: Option<&'a Level>, ents: &'a Entities, id: EntityId) -> Self {
        EffectLevel {
            level,
            holder: Holder::Entity(ents, id),
        }
    }

    /// `entityContext` of an entity of `kind` that is being made at `pos`.
    pub fn new_entity(level: Option<&'a Level>, kind: EntityTypeId, pos: Vec3) -> Self {
        EffectLevel {
            level,
            holder: Holder::New(kind, pos),
        }
    }
}

/// The damage types of a context without damage: nothing reads them.
fn no_damage() -> &'static DamageTypes {
    static TYPES: OnceLock<DamageTypes> = OnceLock::new();
    TYPES.get_or_init(DamageTypes::built_in)
}

impl EffectWorld for EffectLevel<'_> {
    fn with_context(&self, f: &mut dyn FnMut(&EnchantContext<'_>)) {
        let Some(level) = self.level else {
            return;
        };
        let Some(data) = level.game_data() else {
            return;
        };
        if let Holder::Entity(ents, id) = self.holder {
            let world = EnchantWorld::new(Some(level), ents);
            let types = no_damage();
            f(&Game::entity_context(&world, Some(data), types, data, id));
            return;
        }
        let world = EnchantWorld::new(Some(level), &level.entities);
        let new = match self.holder {
            Holder::New(kind, pos) => Some((kind, pos)),
            _ => None,
        };
        f(&EnchantContext {
            types: no_damage(),
            tags: data,
            this: new.map(|(kind, pos)| EntityFacts {
                kind: Some(kind),
                pos: Some(pos),
                ..EntityFacts::default()
            }),
            attacker: None,
            direct_attacker: None,
            attacking_player: None,
            source: None,
            raining: level.is_raining(),
            thundering: level.is_thundering(),
            location: new.map(|(_, pos)| {
                let level: &dyn soulshale_gamedata::enchant::LocationWorld = level;
                (pos, level)
            }),
            entities: ContextEntities {
                world: Some(&world),
                ..ContextEntities::default()
            },
            enchantment_active: None,
            block_state: None,
        });
    }
}

/// [`crate::durability::change`] on a level whose own random it draws from.
pub fn durability_change(level: &mut Level, stack: &ItemStack, amount: i32, infinite: bool) -> i32 {
    let mut random = level.lend_random();
    let (data, world) = (level.game_data(), EffectLevel::item(Some(level)));
    let n = crate::durability::change(data, stack, amount, infinite, &world, &mut random);
    level.restore_random(random);
    n
}

/// `hurtAndBreak(amount, level, null, ...)` without an owner: [`durability_change`] and
/// [`crate::durability::apply`]. Returns whether it broke.
pub fn hurt_and_break(level: &mut Level, stack: &mut ItemStack, amount: i32) -> bool {
    let change = durability_change(level, stack, amount, false);
    let damage = crate::item::damage(stack).saturating_add(change);
    change != 0 && crate::durability::apply(stack, damage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::survival::weather::LevelWeather;
    use serde_json::json;
    use soulshale_gamedata::GameData;
    use soulshale_gamedata::enchant::{Enchantment, Enchantments, set_crafting_enchantments};
    use std::sync::Arc;

    /// Conditions on the weather and the holder follow the level, for Unbreaking's effect with
    /// the level's own random, which goes on where it was.
    #[test]
    fn conditions_follow_the_level_and_the_holder() {
        let zombie = soulshale_data::entity::ids::ZOMBIE;
        let effect = json!({"type": "minecraft:add", "value": 5});
        let json = json!({"slots": ["any"], "effects": {
            "minecraft:item_damage": [{"effect": {"type": "minecraft:set", "value": 0},
                "requirements": {"type": "minecraft:weather_check", "raining": true}}],
            "minecraft:projectile_count": [{"effect": effect,
                "requirements": {"type": "minecraft:entity_properties", "entity": "this",
                    "predicate": {"minecraft:entity_type": "minecraft:zombie"}}}],
            "minecraft:trident_return_acceleration": [{"effect": effect,
                "requirements": {"type": "minecraft:location_check", "predicate": {
                    "position": {"y": {"min": 60}}}}}]}});
        let enchants = Enchantments::new(vec![Enchantment::parse("test:it", &json, &|_| None)]);
        let (mut level, mob) =
            crate::mob::brain::tests::level_with(crate::mob_kind::Kind::Zombie, 1);
        level.set_game_data(Some(Arc::new(GameData {
            enchants,
            ..GameData::default()
        })));
        let mut pick = ItemStack::new(soulshale_data::item::ids::IRON_PICKAXE.0, 1);
        set_crafting_enchantments(&mut pick, &[(0, 1)]);

        let before = level.random_ref().state();
        assert_eq!(durability_change(&mut level, &pick, 3, false), 3);
        level.set_weather(LevelWeather {
            rain_level: 1.0,
            ..LevelWeather::default()
        });
        assert_eq!(durability_change(&mut level, &pick, 3, false), 0);
        assert_eq!(level.random_ref().state(), before);

        let data = level.game_data();
        let enchants = &data.expect("data").enchants;
        let mut random = soulshale_base::random::LegacyRandom::new(1);
        let shooter = EffectLevel::held(Some(&level), &level.entities, mob);
        let mut count =
            |world: &EffectLevel<'_>| enchants.projectile_count(data, &pick, world, &mut random, 1);
        assert_eq!(count(&shooter), 6);
        assert_eq!(count(&EffectLevel::item(Some(&level))), 1);
        let mut returns = |y: f64| {
            let new = EffectLevel::new_entity(Some(&level), zombie, Vec3::new(0.0, y, 0.0));
            enchants.trident_return_acceleration(data, &pick, &new, &mut random)
        };
        assert!(enchants.trident_return_reads_level(&pick));
        assert_eq!(returns(64.0), 5);
        assert_eq!(returns(10.0), 0);
    }
}
