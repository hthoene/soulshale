use super::*;

#[test]
fn attribute_indices_match_the_registry() {
    let d = |i: u16| DISCRETE_ATTRIBUTES[usize::from(i)].name;
    let f = |i: u16| FLOAT_ATTRIBUTES[usize::from(i)].name;
    assert_eq!(d(attr::CAN_START_RAID), "minecraft:gameplay/can_start_raid");
    assert_eq!(d(attr::BED_RULE), "minecraft:gameplay/bed_rule");
    assert_eq!(d(attr::STRAW_BED_RULE), "minecraft:gameplay/straw_bed_rule");
    assert_eq!(
        d(attr::RESPAWN_ANCHOR_WORKS),
        "minecraft:gameplay/respawn_anchor_works"
    );
    assert_eq!(
        d(attr::NETHER_PORTAL_SPAWNS_PIGLIN),
        "minecraft:gameplay/nether_portal_spawns_piglin"
    );
    assert_eq!(
        d(attr::EYEBLOSSOM_OPEN),
        "minecraft:gameplay/eyeblossom_open"
    );
    assert_eq!(
        d(attr::CREAKING_ACTIVE),
        "minecraft:gameplay/creaking_active"
    );
    assert_eq!(
        d(attr::BEES_STAY_IN_HIVE),
        "minecraft:gameplay/bees_stay_in_hive"
    );
    assert_eq!(d(attr::MONSTERS_BURN), "minecraft:gameplay/monsters_burn");
    assert_eq!(
        d(attr::CAN_PILLAGER_PATROL_SPAWN),
        "minecraft:gameplay/can_pillager_patrol_spawn"
    );
    assert_eq!(d(attr::FAST_LAVA), "minecraft:gameplay/fast_lava");
    assert_eq!(
        d(attr::INCREASED_FIRE_BURNOUT),
        "minecraft:gameplay/increased_fire_burnout"
    );
    assert_eq!(
        d(attr::PIGLINS_ZOMBIFY),
        "minecraft:gameplay/piglins_zombify"
    );
    assert_eq!(
        d(attr::SNOW_GOLEM_MELTS),
        "minecraft:gameplay/snow_golem_melts"
    );
    assert_eq!(
        d(attr::VILLAGER_ACTIVITY),
        "minecraft:gameplay/villager_activity"
    );
    assert_eq!(
        d(attr::BABY_VILLAGER_ACTIVITY),
        "minecraft:gameplay/baby_villager_activity"
    );
    assert_eq!(
        f(attr::CREATURE_WORLD_GEN_SPAWN_PROBABILITY),
        "minecraft:gameplay/creature_world_gen_spawn_probability"
    );
    assert_eq!(f(attr::SUN_ANGLE), "minecraft:visual/sun_angle");
    assert_eq!(
        f(attr::SKY_LIGHT_LEVEL),
        "minecraft:gameplay/sky_light_level"
    );
    assert_eq!(
        f(attr::TURTLE_EGG_HATCH_CHANCE),
        "minecraft:gameplay/turtle_egg_hatch_chance"
    );
    assert_eq!(
        f(attr::SURFACE_SLIME_SPAWN_CHANCE),
        "minecraft:gameplay/surface_slime_spawn_chance"
    );
    assert_eq!(
        f(attr::CAT_WAKING_UP_GIFT_CHANCE),
        "minecraft:gameplay/cat_waking_up_gift_chance"
    );
}

/// The `day` and `early_game` timelines as Vanilla 26.3 ships them (trimmed to the tracks
/// the simulation reads), a biome that wakes creakings and a rain layer.
#[test]
fn timeline_biome_and_weather_layers() {
    let day: Value = serde_json::from_str(
        r#"{"clock":"minecraft:overworld","period_ticks":24000,"tracks":{
        "minecraft:gameplay/monsters_burn":{"keyframes":[{"ticks":12542,"value":false},{"ticks":23460,"value":true}],"modifier":"or"},
        "minecraft:gameplay/bees_stay_in_hive":{"keyframes":[{"ticks":12542,"value":true},{"ticks":23460,"value":false}],"modifier":"or"},
        "minecraft:gameplay/eyeblossom_open":{"keyframes":[{"ticks":12600,"value":true},{"ticks":23401,"value":false}]},
        "minecraft:gameplay/sky_light_level":{"keyframes":[{"ticks":133,"value":1.0},{"ticks":11867,"value":1.0},{"ticks":13670,"value":0.26666668},{"ticks":22330,"value":0.26666668}],"modifier":"multiply"}}}"#,
    )
    .unwrap_or_default();
    let early: Value = serde_json::from_str(
        r#"{"clock":"minecraft:overworld","tracks":{"minecraft:gameplay/can_pillager_patrol_spawn":{"keyframes":[{"ticks":0,"value":false},{"ticks":120000,"value":true}],"modifier":"and"}}}"#,
    )
    .unwrap_or_default();
    let overworld: Value =
        serde_json::from_str(r##"{"timelines":"#minecraft:in_overworld"}"##).unwrap_or_default();
    let biome: Value = serde_json::from_str(
        r#"{"attributes":{"minecraft:gameplay/creaking_active":{"modifier":"or","argument":true}}}"#,
    )
    .unwrap_or_default();
    let env = EnvironmentAttributes::load(
        [("minecraft:overworld", &overworld)],
        [("test:shade", &biome)],
        [
            ("minecraft:day", &day, 0),
            ("minecraft:early_game", &early, 0),
        ],
        &|tag| {
            if tag == "minecraft:in_overworld" {
                vec![
                    "minecraft:day".to_owned(),
                    "minecraft:early_game".to_owned(),
                ]
            } else {
                Vec::new()
            }
        },
    );
    assert_eq!(env.positional(), discrete_bit(attr::CREAKING_ACTIVE));
    let at = |ticks: i64, biome: Option<&'static str>, weather: Option<(f32, f32)>| {
        let clock = move |_: usize| ticks;
        let sample = Sample {
            dimension_type: "minecraft:overworld",
            biome,
            clock_ticks: &clock,
            weather,
        };
        (
            env.bool_value(attr::MONSTERS_BURN, &sample),
            env.bool_value(attr::BEES_STAY_IN_HIVE, &sample),
            env.tri_state_value(attr::EYEBLOSSOM_OPEN, &sample),
            env.bool_value(attr::CAN_PILLAGER_PATROL_SPAWN, &sample),
            env.float_value(attr::SKY_LIGHT_LEVEL, &sample),
            env.bool_value(attr::CREAKING_ACTIVE, &sample),
        )
    };
    assert_eq!(
        at(6000, None, None),
        (true, false, Some(false), false, 15.0, false)
    );
    assert_eq!(
        at(18000, None, None),
        (false, true, Some(true), false, 4.0, false)
    );
    assert!(at(126_000, None, None).3);
    // The biome layer comes before the timelines: the day still makes monsters burn.
    assert!(at(6000, Some("test:shade"), None).5);
    assert!(at(6000, Some("test:shade"), None).0);
    assert!(at(6000, None, Some((1.0, 0.0))).1);
    assert!(at(6000, None, Some((1.0, 0.0))).4 < 15.0);
}

/// Modifiers of a dimension type and a biome build on the value below them; activities
/// come from the biome's or the timeline's value.
#[test]
fn constant_layers_and_activities() {
    let json = |s: &str| -> Value { serde_json::from_str(s).unwrap_or_default() };
    let dimension = json(
        r#"{"gameplay/creature_world_gen_spawn_probability":0.5,"gameplay/piglins_zombify":{"modifier":"xor","argument":true}}"#,
    );
    let biome = json(
        r#"{"minecraft:gameplay/creature_world_gen_spawn_probability":{"modifier":"multiply","argument":4},"gameplay/piglins_zombify":{"modifier":"nor","argument":false}}"#,
    );
    let layers = [Some(&dimension), Some(&biome)];
    let probability = attr::CREATURE_WORLD_GEN_SPAWN_PROBABILITY;
    assert_eq!(constant_float(probability, &layers), 0.999_999_9);
    assert_eq!(constant_float(probability, &layers[..1]), 0.5);
    assert_eq!(constant_float(probability, &[None]), 0.1);
    let zombify = |layers| constant_discrete(attr::PIGLINS_ZOMBIFY, layers);
    assert_eq!(zombify(&layers[..1]), Discrete::Bool(false));
    assert_eq!(zombify(&layers), Discrete::Bool(true));

    let schedule = json(
        r#"{"period_ticks":24000,"tracks":{"gameplay/villager_activity":{"keyframes":[{"ticks":10,"value":"work"},{"ticks":12000,"value":"minecraft:rest"}]}}}"#,
    );
    let kind = json(r#"{"timelines":"test:schedule"}"#);
    let shade = json(
        r#"{"attributes":{"gameplay/villager_activity":"meet","gameplay/baby_villager_activity":"play"}}"#,
    );
    let env = EnvironmentAttributes::load(
        [("test:kind", &kind)],
        [("test:shade", &shade)],
        [("test:schedule", &schedule, 0)],
        &|_| Vec::new(),
    );
    let at = |attribute, ticks: i64, biome| {
        let clock = move |_: usize| ticks;
        env.name_value(
            attribute,
            &Sample {
                dimension_type: "test:kind",
                biome,
                clock_ticks: &clock,
                weather: None,
            },
        )
        .map(str::to_owned)
    };
    let named = |name: &str| Some(format!("minecraft:{name}"));
    let shade = Some("test:shade");
    assert_eq!(at(attr::VILLAGER_ACTIVITY, 100, None), named("work"));
    // The timeline lies above the biome.
    assert_eq!(at(attr::VILLAGER_ACTIVITY, 13000, shade), named("rest"));
    assert_eq!(at(attr::BABY_VILLAGER_ACTIVITY, 100, shade), named("play"));
    assert_eq!(at(attr::BABY_VILLAGER_ACTIVITY, 100, None), named("idle"));
}
