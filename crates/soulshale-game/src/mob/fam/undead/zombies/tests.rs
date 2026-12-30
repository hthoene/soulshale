use super::*;
use crate::mob::fam::{GroupData, SpawnContext};
use crate::mob::kinds;
use crate::player::encode::DataWriter;
use crate::player::encode::serializer;
use soulshale_nbt::Compound;

#[test]
fn variants_construct_with_goals() {
    for kind in [
        Kind::Husk,
        Kind::Drowned,
        Kind::ZombieVillager,
        Kind::ZombifiedPiglin,
    ] {
        let m = MobData::new(kind, 7);
        assert!(!m.goals.slots.is_empty(), "{kind:?}");
        assert!(!m.targets.slots.is_empty(), "{kind:?}");
    }
    assert!(MobData::new(Kind::Giant, 1).goals.slots.is_empty());
}

#[test]
fn finalize_is_deterministic() {
    let data: Option<&soulshale_gamedata::GameData> = None;
    let run = || {
        let mut m = MobData::new(Kind::Husk, 42);
        let mut ctx = SpawnContext::simple(Difficulty::Hard, SpawnReason::Command);
        kinds::finalize_spawn(
            data,
            &mut m,
            &mut ctx,
            &mut soulshale_base::random::LegacyRandom::new(1),
        );
        (
            m.baby,
            m.equipment.clone(),
            m.attrs.follow_range,
            crate::mob::spawn_modifiers::reinforcement_chance(&m),
        )
    };
    assert_eq!(run(), run());
}

#[test]
fn spawn_group_shares_baby_status() {
    let data: Option<&soulshale_gamedata::GameData> = None;
    // `ZombieGroupData`: the first member rolls, the others take it over.
    for seed in 0..40 {
        let mut ctx = SpawnContext::simple(Difficulty::Normal, SpawnReason::Natural);
        let mut random = soulshale_base::random::LegacyRandom::new(seed);
        let mut first = MobData::new(Kind::Zombie, seed);
        kinds::finalize_spawn(data, &mut first, &mut ctx, &mut random);
        assert_eq!(ctx.group, GroupData::Zombie(first.baby));
        for i in 1..4 {
            let mut m = MobData::new(Kind::Zombie, seed * 10 + i);
            kinds::finalize_spawn(data, &mut m, &mut ctx, &mut random);
            assert_eq!(m.baby, first.baby);
        }
    }
}

#[test]
fn zombified_piglins_hold_gold() {
    let data: Option<&soulshale_gamedata::GameData> = None;
    let mut m = MobData::new(Kind::ZombifiedPiglin, 3);
    let mut ctx = SpawnContext::simple(Difficulty::Normal, SpawnReason::Command);
    kinds::finalize_spawn(
        data,
        &mut m,
        &mut ctx,
        &mut soulshale_base::random::LegacyRandom::new(1),
    );
    let name = crate::item::item_id(m.equipment.get(EquipmentSlot::MainHand)).name();
    assert!(name.starts_with("minecraft:golden_"), "{name}");
    assert_eq!(crate::mob::spawn_modifiers::reinforcement_chance(&m), 0.0);
}

#[test]
fn nbt_round_trip() {
    let data: Option<&soulshale_gamedata::GameData> = None;
    let mut m = MobData::new(Kind::ZombieVillager, 9);
    set_curing(&mut m, Some(5), 4000);
    super::super::set_baby(&mut m, true);
    let mut out = Compound::new();
    save(data, &m, &mut out);
    let mut n = MobData::new(Kind::ZombieVillager, 10);
    load(&mut n, &out);
    let (a, b) = (zs(&m).cloned().unwrap(), zs(&n).cloned().unwrap());
    assert_eq!(
        (a.curing, a.cure_time, a.cure_starter),
        (b.curing, b.cure_time, b.cure_starter)
    );
    assert_eq!(
        (a.villager_type, a.profession),
        (b.villager_type, b.profession)
    );
    assert!(n.baby);
}

/// The movement speed from the mob's first tick on.
fn speed_now(m: &mut MobData) -> f64 {
    let dirty = m.effects.modifiers.take_dirty();
    crate::effect::living::apply_mob_modifiers(m, &dirty);
    m.attrs.movement_speed
}

#[test]
fn babies_are_faster_and_small() {
    let mut m = MobData::new(Kind::Husk, 1);
    let speed = m.attrs.movement_speed;
    super::super::set_baby(&mut m, true);
    assert!((speed_now(&mut m) - speed * 1.5).abs() < 1e-9);
    assert_eq!(crate::mob::kinds::mob_dimensions(&m).height, 0.98);
}

#[test]
fn villager_types_by_biome() {
    assert_eq!(
        villager_type_of_biome("minecraft:desert"),
        "minecraft:desert"
    );
    assert_eq!(villager_type_of_biome("minecraft:grove"), "minecraft:snow");
    assert_eq!(
        villager_type_of_biome("minecraft:forest"),
        "minecraft:plains"
    );
}

/// What a prepared mob tells a plugin: the part it gives before the spawn leaves the biome's type.
#[test]
fn a_part_of_the_villager_data_leaves_the_rest() {
    use soulshale_data::registry::{VILLAGER_PROFESSION, VILLAGER_TYPE};
    let desert = VILLAGER_TYPE.id("minecraft:desert").unwrap();
    let farmer = VILLAGER_PROFESSION.id("minecraft:farmer").unwrap();
    let mut zombie = MobData::new(Kind::ZombieVillager, 1);
    set_villager_data(&mut zombie, desert, farmer, 1, true);
    let mut villager = MobData::new(Kind::Villager, 1);
    let v = crate::mob::villager_vs_mut(&mut villager);
    (v.villager_type, v.profession) = (desert, farmer);
    for m in [zombie, villager] {
        let mut data =
            Compound::new().with("VillagerData", crate::mob::villager_data_of(&m).unwrap());
        data.merge(&Compound::new().with("VillagerData", Compound::new().with("level", 3)));
        let whole = Compound::new()
            .with("type", "minecraft:desert")
            .with("profession", "minecraft:farmer")
            .with("level", 3);
        assert_eq!(
            data,
            Compound::new().with("VillagerData", whole),
            "{:?}",
            m.kind
        );
    }
    assert!(crate::mob::villager_data_of(&MobData::new(Kind::Husk, 1)).is_none());
}

/// The ids of the synched data items written.
fn data_ids(m: &MobData) -> Vec<u8> {
    let mut out = Vec::new();
    encode_data(&mut DataWriter::new(&mut out, true), m);
    let mut ids = Vec::new();
    let mut i = 0;
    while i < out.len() {
        ids.push(out[i]);
        let serializer = out[i + 1];
        i += 2;
        i += match i32::from(serializer) {
            serializer::BOOLEAN => 1,
            serializer::INT => 1,
            serializer::VILLAGER_DATA => 3,
            _ => unreachable!("unexpected serializer"),
        };
    }
    ids
}

#[test]
fn synched_data_ids() {
    let husk = MobData::new(Kind::Husk, 1);
    assert_eq!(data_ids(&husk), vec![16, 17, 18, 19]);
    let zv = MobData::new(Kind::ZombieVillager, 1);
    assert_eq!(data_ids(&zv), vec![16, 17, 18, 19, 20, 21, 22]);
}

#[test]
fn drowning_conversion_round_trip() {
    let data: Option<&soulshale_gamedata::GameData> = None;
    let mut m = MobData::new(Kind::Zombie, 1);
    let z = zs_mut(&mut m);
    z.drowning.converting = true;
    z.drowning.time = 123;
    let mut out = Compound::new();
    save_conversion(data, &m, &mut out);
    let mut n = MobData::new(Kind::Zombie, 2);
    load_conversion(&mut n, &out);
    assert!(zs(&n).is_some_and(|z| z.drowning.converting && z.drowning.time == 123));
}

#[test]
fn attributes_round_trip() {
    let mut m = MobData::new(Kind::Zombie, 1);
    m.attrs.max_health = 50.0;
    m.attrs.follow_range = 70.0;
    m.attrs.knockback_resistance = 0.03;
    crate::mob::spawn_modifiers::set_reinforcement_base(&mut m, 0.6);
    let mut out = Compound::new();
    save_attributes(&m, &mut out);
    let mut n = MobData::new(Kind::Zombie, 2);
    crate::mob::entity_nbt::load_attributes(&mut n, out.get("attributes"));
    let same = |a: f64, b: f64| (a - b).abs() < 1e-12;
    assert!(same(n.attrs.max_health, 50.0));
    assert!(same(n.attrs.follow_range, 70.0));
    assert!(same(n.attrs.knockback_resistance, 0.03));
    let chance = crate::mob::spawn_modifiers::reinforcement_chance(&n);
    assert!(same(chance, 0.6));
}

#[test]
fn the_saved_baby_bonus_of_an_old_world_does_not_count_twice() {
    let modifiers = [("minecraft:baby", 0.5, "add_multiplied_base")];
    let base = crate::mob::Attrs::of(Kind::Zombie.type_id()).movement_speed;
    let speed = attribute_tag(names::attribute::MOVEMENT_SPEED, base, &modifiers);
    let mut saved = Compound::new();
    saved.insert("IsBaby", true);
    saved.insert("attributes", soulshale_nbt::List(vec![speed]));
    let mut m = MobData::new(Kind::Zombie, 1);
    crate::mob::entity_nbt::load_attributes(&mut m, saved.get("attributes"));
    load(&mut m, &saved);
    assert!((speed_now(&mut m) - base * 1.5).abs() < 1e-12);
}
