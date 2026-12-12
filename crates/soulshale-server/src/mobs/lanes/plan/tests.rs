//! Every link of a tick puts both of its ends into one component.

use soulshale_base::Vec3;
use soulshale_game::level::Level;
use soulshale_game::mob::fam::SpawnReason;
use soulshale_game::mob::{Kind, MobData, MobSettings};
use soulshale_world::entity::EntityId;

use super::plan;

/// Places two cows this many blocks apart on X: their reach never meets.
const APART: f64 = 512.0;

/// A level with a pair of cows for every row `z`; returns their ids.
fn pairs(level: &mut Level, rows: usize) -> Vec<(EntityId, EntityId)> {
    (0..rows)
        .map(|row| {
            let z = row as f64 * APART + 0.5;
            let mut add = |x: f64| {
                let id = soulshale_game::mob::spawn::add_mob(
                    level,
                    MobData::new(Kind::Cow, 1),
                    Vec3::new(x, -60.0, z),
                    0.0,
                    SpawnReason::Command,
                );
                // The walk ticks the entities of entity ticking chunks.
                let (cx, cz) = (x.floor() as i32 >> 4, z.floor() as i32 >> 4);
                level.entities.store.set_chunk_ticking(cx, cz, true);
                id
            };
            (add(0.5), add(APART + 0.5))
        })
        .collect()
}

/// The component of every unit of the plan.
fn components(level: &mut Level) -> Vec<(EntityId, u32)> {
    level.tick_entity_manager();
    let plan = plan(level, MobSettings::default(), 1).unwrap_or_else(|| panic!("no plan"));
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
