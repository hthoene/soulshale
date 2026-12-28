//! Requirements of data pack enchantments that read the level, the scores, the surroundings and
//! the pack's own damage tags.

use serde_json::json;
use soulshale_base::Vec3;
use soulshale_item::damage::{DamageKind, DamageTypes};
use soulshale_item::item::ItemStack;

use super::*;
use crate::GameData;
use crate::advancements::predicate as full;
use crate::environment::{EnvironmentAttributes, Sample};
use crate::loot::{LootCondition, LootContext, LootEval, LootTables, LootWorld, ReadEnvironment};
use crate::predicate::{EntityFacts, SourceFacts};

/// A level at a time of day, where every entity has a score of 3 in `health`.
#[derive(Debug)]
struct Level {
    ticks: i64,
    environment: EnvironmentAttributes,
}

impl LootWorld for Level {
    fn entity_matches(&self, _: EntityId, _: &full::EntityPredicate, _: Option<Vec3>) -> bool {
        false
    }
    fn location_matches(&self, _: &full::LocationPredicate, _: Vec3) -> bool {
        false
    }
    fn item_matches(&self, _: &full::ItemPredicate, _: &ItemStack) -> bool {
        false
    }
    fn clock_ticks(&self, clock: &str) -> Option<i64> {
        (clock == "minecraft:overworld").then_some(self.ticks)
    }
    fn profile(&self, _: EntityId) -> Option<soulshale_nbt::Tag> {
        None
    }
    fn score(&self, _: EntityId, objective: &str) -> Option<i32> {
        (objective == "health").then_some(3)
    }
    fn environment(&self, _: Option<Vec3>, read: ReadEnvironment<'_>) {
        let sample = Sample {
            dimension_type: "minecraft:overworld",
            biome: None,
            clock_ticks: &|_| self.ticks,
            weather: None,
        };
        read(&self.environment, &sample);
    }
}

impl ContextWorld for Level {
    fn entity_matches(&self, _: EntityId, _: &full::EntityPredicate, _: Option<Vec3>) -> bool {
        false
    }
    fn loot_matches(
        &self,
        data: Option<&GameData>,
        condition: &LootCondition,
        eval: &mut LootEval<'_>,
    ) -> bool {
        condition.test(
            data,
            &mut LootEval {
                tables: eval.tables,
                ctx: &LootContext {
                    world: Some(self),
                    ..*eval.ctx
                },
                rng: &mut *eval.rng,
                additional_cost_allowed: false,
            },
        )
    }
    fn enchantment_level(&self, _: &GameData, _: EntityId, name: &str) -> i32 {
        i32::from(name == "minecraft:looting") * 3
    }
}

/// An effect of an item on the level; with a holder in `entityContext`.
struct Around<'a> {
    level: &'a Level,
    holder: bool,
    asked: std::cell::Cell<u32>,
}

impl EffectWorld for Around<'_> {
    fn with_context(&self, f: &mut dyn FnMut(&EnchantContext<'_>)) {
        self.asked.set(self.asked.get() + 1);
        let id = soulshale_base::slot_map::RawKey::from_bits(1 << 32)
            .map(soulshale_base::slot_map::SlotKey::from_raw);
        f(&EnchantContext {
            types: &DamageTypes::built_in(),
            tags: &GameData::default(),
            this: self.holder.then(|| EntityFacts {
                on_fire: true,
                ..EntityFacts::default()
            }),
            attacker: None,
            direct_attacker: None,
            attacking_player: None,
            source: None,
            raining: false,
            thundering: false,
            location: self.holder.then_some((Vec3::ZERO, self.level)),
            entities: ContextEntities {
                this: id.filter(|_| self.holder),
                world: Some(self.level),
                ..ContextEntities::default()
            },
            enchantment_active: None,
            block_state: None,
        });
    }
}

impl LocationWorld for Level {
    fn location_matches(&self, _: &full::LocationPredicate, _: Vec3) -> bool {
        false
    }
    fn on_pos(
        &self,
        _: Vec3,
        _: Option<soulshale_base::BlockPos>,
        _: f32,
    ) -> soulshale_base::BlockPos {
        soulshale_base::BlockPos::new(0, 0, 0)
    }
}

fn level(ticks: i64) -> Level {
    let overworld = json!({"attributes": {"minecraft:visual/cloud_color": "#ccffffff",
        "minecraft:gameplay/fast_lava": true}});
    Level {
        ticks,
        environment: EnvironmentAttributes::load(
            [("minecraft:overworld", &overworld)],
            [],
            [],
            &|_| Vec::new(),
        ),
    }
}

fn data() -> GameData {
    let night = json!({"type": "minecraft:time_check", "clock": "minecraft:overworld",
        "period": 24000, "value": {"min": 12000}});
    GameData {
        loot: LootTables::from_files(
            Vec::new(),
            vec![("test:night".to_owned(), Ok(night))],
            Vec::new(),
        )
        .into(),
        ..GameData::default()
    }
}

/// `#test:own` holds falling only.
fn damage_types(types: &DamageTypes) -> impl Fn(&str) -> Vec<DamageKind> {
    let fall = types.fall;
    move |entry| match entry {
        "#test:own" | "minecraft:fall" => vec![fall],
        _ => Vec::new(),
    }
}

fn enchantment(data: &GameData, component: &str, requirements: &Value) -> Enchantment {
    let types = DamageTypes::built_in();
    let effects = json!({component: [{"requirements": requirements,
        "effect": {"type": "minecraft:add", "value": -1}}]});
    Enchantment::parse_in(
        "test:it",
        &json!({"slots": ["any"], "effects": effects}),
        EnchantmentSources {
            loot: &data.loot,
            damage_types: &damage_types(&types),
        },
    )
}

/// Whether `requirements` hold for damage of `kind` at a time of day.
fn holds(requirements: &Value, ticks: i64, kind: impl Fn(&DamageTypes) -> DamageKind) -> bool {
    let data = data();
    let types = DamageTypes::built_in();
    let level = level(ticks);
    let e = enchantment(&data, "minecraft:damage", requirements);
    let r = e.damage[0].requirements.as_ref().expect("requirements");
    assert!(!format!("{r:?}").contains("Unsupported"), "{r:?}");
    let id = soulshale_base::slot_map::RawKey::from_bits(1 << 32)
        .map(soulshale_base::slot_map::SlotKey::from_raw);
    let cx = EnchantContext {
        types: &types,
        tags: &data,
        this: Some(EntityFacts::default()),
        attacker: None,
        direct_attacker: None,
        attacking_player: None,
        source: Some(SourceFacts {
            kind: kind(&types),
            is_direct: true,
            direct: None,
            cause: None,
        }),
        raining: false,
        thundering: false,
        location: Some((Vec3::ZERO, &level)),
        entities: ContextEntities {
            this: id,
            attacker: id,
            direct_attacker: None,
            world: Some(&level),
        },
        enchantment_active: None,
        block_state: None,
    };
    let mut random = soulshale_base::random::LegacyRandom::new(1);
    r.test(Some(&data), &cx, 2, &mut random)
}

#[test]
fn requirements_read_time_scores_and_surroundings() {
    let fall = |t: &DamageTypes| t.fall;
    let day = json!({"type": "minecraft:time_check", "clock": "minecraft:overworld",
        "period": 24000, "value": {"min": 0, "max": 12000}});
    assert!(holds(&day, 30000, fall));
    assert!(!holds(&day, 42000, fall));
    assert!(holds(
        &json!({"type": "inverted", "term": day}),
        42000,
        fall
    ));
    let night = json!({"type": "any_of", "terms": "test:night"});
    assert!(holds(&night, 42000, fall));
    assert!(!holds(&night, 30000, fall));
    let scores = |objective: &str, max: i32| {
        json!({"type": "minecraft:entity_scores", "entity": "attacker",
            "scores": {objective: {"min": 0, "max": max}}})
    };
    assert!(holds(&scores("health", 5), 0, fall));
    assert!(!holds(&scores("health", 2), 0, fall));
    assert!(!holds(&scores("other", 5), 0, fall));
    let clouds = |value: Value| {
        json!({"type": "minecraft:environment_attribute_check",
            "attribute": "minecraft:visual/cloud_color", "value": value})
    };
    assert!(!holds(&clouds(json!(0)), 0, fall));
    assert!(holds(&clouds(json!("#ccffffff")), 0, fall));
    let enchanted = json!({"type": "minecraft:float_value_check", "test": 6.0,
        "value": {"type": "minecraft:enchantment_level",
            "amount": {"type": "minecraft:linear", "base": 3.0, "per_level_above_first": 3.0}}});
    assert!(holds(&enchanted, 0, fall));
}

#[test]
fn requirements_know_own_damage_tags_and_types() {
    let of = |id: Value, expected: bool| {
        json!({"type": "minecraft:damage_source_properties", "predicate": {"tags": [
            {"id": id, "expected": expected},
            {"id": "#minecraft:bypasses_invulnerability", "expected": false}]}})
    };
    for id in [
        json!("#test:own"),
        json!("minecraft:fall"),
        json!(["minecraft:fall"]),
    ] {
        assert!(holds(&of(id.clone(), true), 0, |t| t.fall), "{id}");
        assert!(!holds(&of(id.clone(), true), 0, |t| t.magic), "{id}");
        assert!(holds(&of(id.clone(), false), 0, |t| t.magic), "{id}");
        assert!(
            !holds(&of(id.clone(), false), 0, |t| t.generic_kill),
            "{id}"
        );
    }
}

/// An item effect tests the whole item predicate; without a level one that asks for it fails.
#[test]
fn item_effects_test_the_whole_tool() {
    let data = data();
    let component = "minecraft:item_damage";
    let worn = json!({"type": "minecraft:match_tool",
        "predicate": {"predicates": {"minecraft:damage": {"damage": {"max": 428}}}}});
    let mut random = soulshale_base::random::LegacyRandom::new(1);
    let mut test = |requirements: &Value, damage: i32| {
        let e = enchantment(&data, component, requirements);
        let mut elytra = ItemStack::new(soulshale_data::item::ids::ELYTRA.0, 1);
        soulshale_item::item::set_damage(&mut elytra, damage);
        let r = e.item_damage[0]
            .requirements
            .as_ref()
            .expect("requirements");
        r.test_item(Some(&data), Some(&elytra), &NoWorld, 1, &mut random)
    };
    assert!(test(&worn, 428));
    assert!(!test(&worn, 429));
    let time = json!({"type": "minecraft:time_check", "clock": "minecraft:overworld", "value": 0});
    assert!(!test(&time, 0));
}

/// Runs an effect of the item in a [`Around`] and tells its value from 10.
type Run = fn(&Enchantments, &GameData, &ItemStack, &Around<'_>) -> f32;

const EFFECTS: [(&str, bool, Run); 9] = [
    ("item_damage", false, |e, d, s, w| {
        e.durability_change(Some(d), s, w, &mut MetChances, 10) as f32
    }),
    ("ammo_use", false, |e, d, s, w| {
        e.ammo_use(Some(d), s, s, w, &mut MetChances, 10) as f32
    }),
    ("projectile_piercing", false, |e, d, s, w| {
        10.0 + e.piercing_count(Some(d), s, s, w, &mut MetChances) as f32
    }),
    ("block_experience", false, |e, d, s, w| {
        e.block_experience(Some(d), s, w, &mut MetChances, 10) as f32
    }),
    ("projectile_count", true, |e, d, s, w| {
        e.projectile_count(Some(d), s, w, &mut MetChances, 10) as f32
    }),
    ("projectile_spread", true, |e, d, s, w| {
        e.projectile_spread(Some(d), s, w, &mut MetChances, 10.0)
    }),
    ("trident_return_acceleration", true, |e, d, s, w| {
        10.0 + e.trident_return_acceleration(Some(d), s, w, &mut MetChances) as f32
    }),
    ("fishing_time_reduction", true, |e, d, s, w| {
        10.0 + e.fishing_time_reduction(Some(d), s, w, &mut MetChances)
    }),
    ("fishing_luck_bonus", true, |e, d, s, w| {
        10.0 + e.fishing_luck_bonus(Some(d), s, w, &mut MetChances) as f32
    }),
];

/// Every effect on an item follows conditions on the level, and those with a holder on it, and
/// asks the level for no other condition.
#[test]
fn effects_on_items_ask_the_level_and_the_holder() {
    let data = data();
    let attribute = |name: &str, value: Value| {
        json!({"type": "minecraft:environment_attribute_check",
            "attribute": format!("minecraft:{name}"), "value": value})
    };
    // Read at a position, which only a holder has.
    let clouds = attribute("visual/cloud_color", json!("#ccffffff"));
    let score = json!({"type": "minecraft:entity_scores", "entity": "this",
        "scores": {"health": 3}});
    let burning = json!({"type": "minecraft:entity_properties", "entity": "this",
        "predicate": {"minecraft:flags": {"is_on_fire": true}}});
    let inverted = |term: Value| json!({"type": "minecraft:inverted", "term": term});
    let dry = json!({"type": "minecraft:weather_check", "raining": false});
    let chance = json!({"type": "minecraft:random_chance", "chance": 0.5});
    // The requirement, whether it holds, and whether it asks the level.
    let of_level = [
        (json!("test:night"), true, true),
        (inverted(json!("test:night")), false, true),
        (dry.clone(), true, true),
        (inverted(dry), false, true),
        (attribute("gameplay/fast_lava", json!(true)), true, true),
        (attribute("gameplay/fast_lava", json!(false)), false, true),
        (chance, true, false),
    ];
    let of_holder = [
        (score, true, true),
        (burning, true, true),
        (clouds, true, true),
    ];
    let level = level(42000);
    let mut item = ItemStack::new(soulshale_data::item::ids::TRIDENT.0, 1);
    crate::enchant::set_crafting_enchantments(&mut item, &[(0, 1)]);
    for (name, holder, run) in EFFECTS {
        let held = of_holder.iter().filter(|_| holder);
        for (requirement, holds, asks) in of_level.iter().chain(held) {
            let effects = json!({format!("minecraft:{name}"): [{"requirements": requirement,
                "effect": {"type": "minecraft:add", "value": 2}}]});
            let types = DamageTypes::built_in();
            let enchantment = Enchantment::parse_in(
                "test:it",
                &json!({"slots": ["any"], "effects": effects}),
                EnchantmentSources {
                    loot: &data.loot,
                    damage_types: &damage_types(&types),
                },
            );
            let around = Around {
                level: &level,
                holder,
                asked: std::cell::Cell::new(0),
            };
            let value = run(&Enchantments::new(vec![enchantment]), &data, &item, &around);
            let expected = if *holds { 12.0 } else { 10.0 };
            assert!((value - expected).abs() < 1e-6, "{name}: {requirement}");
            assert_eq!(
                around.asked.get(),
                u32::from(*asks),
                "{name}: {requirement}"
            );
        }
    }
}

/// `random_chance_with_enchanted_bonus` counts the attacker's level of the enchantment.
#[test]
fn chances_grow_with_the_attackers_enchantment() {
    let fall = |t: &DamageTypes| t.fall;
    let of = |enchantment: &str| {
        json!({"type": "minecraft:random_chance_with_enchanted_bonus",
            "enchantment": enchantment, "unenchanted_chance": 0.0,
            "enchanted_chance": {"type": "minecraft:linear", "base": 0.0,
                "per_level_above_first": 0.5}})
    };
    assert!(holds(&of("minecraft:looting"), 0, fall));
    assert!(!holds(&of("minecraft:sharpness"), 0, fall));
}

/// Advancements read the same `id` holder sets: a single type or a list, not only tags.
#[test]
fn advancements_know_damage_types_in_damage_tags() {
    let data = data();
    let view = |kind: &str| full::DamageView {
        kind: kind.to_owned(),
        tags: 0,
        direct: None,
        cause: None,
        is_direct: true,
        position: None,
    };
    for id in [json!("minecraft:fall"), json!(["minecraft:fall"])] {
        let v = json!({"tags": [{"id": id, "expected": true}]});
        let p = full::DamageSourcePredicate::parse(&v).expect("predicate");
        let world = loot_test::ItemWorld(&data);
        assert!(p.matches(Some(&data), &view("minecraft:fall"), &world, Vec3::ZERO));
        assert!(!p.matches(Some(&data), &view("minecraft:magic"), &world, Vec3::ZERO));
    }
}
