//! Every link of a tick puts both of its ends into one component.

use soulshale_base::{BlockPos, Vec3};
use soulshale_game::level::Level;
use soulshale_game::mob::fam::SpawnReason;
use soulshale_game::mob::{Kind, MobData, MobSettings};
use soulshale_game::poi::PoiType;
use soulshale_game::raid::Raid;
use soulshale_game::survival::rules::Difficulty;
use soulshale_world::entity::EntityId;

use super::plan;

/// Places two cows this many blocks apart on X: their reach never meets.
const APART: f64 = 512.0;

/// Adds a mob of `kind` at `x`, `z` in an entity ticking chunk.
fn add(level: &mut Level, kind: Kind, x: f64, z: f64) -> EntityId {
    let id = soulshale_game::mob::spawn::add_mob(
        level,
        MobData::new(kind, 1),
        Vec3::new(x, -60.0, z),
        0.0,
        SpawnReason::Command,
    );
    // The walk ticks the entities of entity ticking chunks.
    let (cx, cz) = (x.floor() as i32 >> 4, z.floor() as i32 >> 4);
    level.entities.store.set_chunk_ticking(cx, cz, true);
    id
}

/// A level with a pair of cows for every row `z`; returns their ids.
fn pairs(level: &mut Level, rows: usize) -> Vec<(EntityId, EntityId)> {
    (0..rows)
        .map(|row| {
            let z = row as f64 * APART + 0.5;
            (
                add(level, Kind::Cow, 0.5, z),
                add(level, Kind::Cow, APART + 0.5, z),
            )
        })
        .collect()
}

/// The plan of the level's walk.
fn planned(level: &mut Level) -> super::Plan {
    level.tick_entity_manager();
    plan(level, MobSettings::default(), 1).unwrap_or_else(|| panic!("no plan"))
}

/// The component of every unit of the plan.
fn components(level: &mut Level) -> Vec<(EntityId, u32)> {
    let plan = planned(level);
    plan.units.iter().map(|(u, c)| (u.root, *c)).collect()
}

fn mob(ents: &mut soulshale_game::entities::Entities, id: EntityId) -> &mut MobData {
    ents.mob_mut(id).unwrap_or_else(|| panic!("no mob"))
}

fn component(of: &[(EntityId, u32)], id: EntityId) -> u32 {
    of.iter()
        .find(|(e, _)| *e == id)
        .map_or_else(|| panic!("{id:?} is no unit"), |(_, c)| *c)
}

#[test]
fn mob_links_join_both_ends() {
    let mut level = crate::test_level::flat_level();
    let p = pairs(&mut level, 6);
    let ents = &mut level.entities;
    let uuid = |ents: &soulshale_game::entities::Entities, id| {
        ents.store.get(id).map(|e| e.uuid()).unwrap_or_default()
    };
    let owner = uuid(ents, p[0].1);
    let love = uuid(ents, p[1].1);
    let anger = uuid(ents, p[2].1);
    mob(ents, p[0].0).owner = Some(owner);
    mob(ents, p[1].0).love_cause = Some(love);
    mob(ents, p[2].0).anger_target = Some(anger);
    let hurt = mob(ents, p[3].0);
    hurt.last_hurt_by_player = Some(p[3].1);
    hurt.last_hurt_by_player_time = 40;
    // Forgotten: no link.
    let forgot = mob(ents, p[4].0);
    forgot.last_hurt_by_player = Some(p[4].1);
    forgot.last_hurt_by_player_time = 0;
    // A UUID of nobody: no link either.
    mob(ents, p[5].0).owner = Some(0x1234);
    let of = components(&mut level);
    for (i, &(a, b)) in p.iter().enumerate() {
        let (ca, cb) = (component(&of, a), component(&of, b));
        assert!(ca != 0 && cb != 0, "pair {i} went to the main lane");
        assert_eq!(ca == cb, i < 4, "pair {i}");
    }
}

/// Whether the component of `id` holds the cell of `pos`.
fn holds(plan: &super::Plan, id: EntityId, pos: BlockPos) -> bool {
    let c = plan
        .units
        .iter()
        .find(|(u, _)| u.root == id)
        .map_or_else(|| panic!("{id:?} is no unit"), |(_, c)| *c);
    let cell = super::cell_at(f64::from(pos.x), f64::from(pos.z));
    c != 0 && plan.components[c as usize - 1].cells.contains(&cell)
}

#[test]
fn poi_readers_join_the_poi_near_them() {
    let mut level = crate::test_level::flat_level();
    let bed = BlockPos::new(8, -60, 8);
    let poi = &mut level.entities.poi;
    poi.load_chunk(bed.chunk(), None, &mut std::iter::empty());
    assert!(poi.add(bed, PoiType::Home));
    let near = add(&mut level, Kind::Zombie, 120.5, 8.5);
    let far = add(&mut level, Kind::Zombie, 600.5, 8.5);
    let cow = add(&mut level, Kind::Cow, -400.5, 8.5);
    let plan = planned(&mut level);
    assert!(holds(&plan, near, bed));
    assert!(!holds(&plan, far, bed));
    assert!(!holds(&plan, cow, bed));
}

#[test]
fn cells_near_a_raid_tick_in_the_main_lane() {
    let mut level = crate::test_level::flat_level();
    let center = BlockPos::new(0, -60, 0);
    level
        .entities
        .raids
        .raids
        .push((1, Raid::new(center, Difficulty::Normal)));
    let near = add(&mut level, Kind::Cow, 90.5, 0.5);
    let far = add(&mut level, Kind::Cow, 400.5, 0.5);
    let of = components(&mut level);
    assert_eq!(component(&of, near), 0);
    assert_ne!(component(&of, far), 0);
}

#[test]
fn lodestone_compasses_join_their_lodestone() {
    use soulshale_game::item::EquipmentSlot::MainHand;
    let mut level = crate::test_level::flat_level();
    let lodestone = BlockPos::new(600, -60, 8);
    let compass = |dimension: &str| {
        let mut stack =
            soulshale_game::item::ItemStack::new(soulshale_data::item::ids::COMPASS.0, 1);
        assert!(
            soulshale_game::carried::bind_lodestone(&mut stack, dimension, lodestone, false)
                .is_none()
        );
        stack
    };
    let here = add(&mut level, Kind::Zombie, 0.5, 8.5);
    let elsewhere = add(&mut level, Kind::Zombie, 0.5, 600.5);
    let ents = &mut level.entities;
    mob(ents, here)
        .equipment
        .set(MainHand, compass("minecraft:overworld"));
    mob(ents, elsewhere)
        .equipment
        .set(MainHand, compass("minecraft:the_nether"));
    let plan = planned(&mut level);
    assert!(holds(&plan, here, lodestone));
    assert!(!holds(&plan, elsewhere, lodestone));
}
