use super::*;
use soulshale_data::block::ids;
use soulshale_data::block::property::LEVEL;

/// A water source at the origin flowing east into a level 1 block, on stone.
struct Stream;
impl Blocks for Stream {
    fn state(&self, pos: BlockPos) -> BlockState {
        if pos.y < 64 {
            return ids::STONE.default_state();
        }
        if pos.y == 64 && pos.z == 0 {
            let water = ids::WATER.default_state();
            match pos.x {
                0 => return water,
                1 => return water.with(LEVEL, 1).unwrap_or(water),
                _ => {}
            }
        }
        BlockState::AIR
    }
}

fn facts() -> crate::survival::blocks::BlockFacts {
    use crate::block::fluid::{LAVA, WATER};
    crate::survival::blocks::BlockFacts::new(&[], &[], &[], WATER, LAVA)
}

#[test]
fn water_flows_down_its_slope() {
    let facts = facts();
    let pos = BlockPos::new(0, 64, 0);
    let fluid = Stream.state(pos).fluid_state();
    let flow = fluid_flow(&Stream, &facts, pos, fluid, true);
    assert!((flow.x - 1.0).abs() < 1.0e-9, "{flow:?}");
    assert!(flow.y.abs() < 1.0e-9 && flow.z.abs() < 1.0e-9);
    // The flowing block pushes on to the east too (its east neighbour is lower).
    let next = BlockPos::new(1, 64, 0);
    let flow = fluid_flow(
        &Stream,
        &facts,
        next,
        Stream.state(next).fluid_state(),
        true,
    );
    assert!(flow.x > 0.0, "{flow:?}");
}

/// `aiStep` goes on after a goal discarded its mob (`SilverfishMergeWithStoneGoal`): it still
/// pushes the mobs around it in that tick.
#[test]
fn a_silverfish_going_into_stone_still_pushes_its_neighbour() {
    use crate::mob::{Kind, MobData};
    let mut w = crate::mob::boss::dragon::sim_tests::World::new();
    let feet = BlockPos::new(0, -60, 0);
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let stone = ids::STONE.default_state();
        w.level.set_block(feet.offset(dx, 0, dz), stone, 3);
    }
    let network_ids = std::sync::Arc::clone(w.level.network_ids_arc());
    let mut spawn = |uuid, x| {
        crate::mob::spawn(
            None,
            &mut w.level.entities,
            &network_ids,
            uuid,
            Vec3::new(x, -60.0, 0.5),
            soulshale_world::entity::Rotation::default(),
            MobData::new(Kind::Silverfish, 7),
        )
    };
    let (silverfish, neighbour) = (spawn(1, 0.4), spawn(2, 0.6));
    for _ in 0..2000 {
        // Both stay where they are; only this tick's push counts.
        for (id, x) in [(silverfish, 0.4), (neighbour, 0.6)] {
            let mut e = w.level.entities.store.get_mut(id).unwrap();
            e.set_pos(Vec3::new(x, -60.0, 0.5));
            e.set_velocity(Vec3::ZERO);
        }
        w.tick_mob(silverfish);
        if w.level.entities.mob(silverfish).is_none_or(|m| m.removed) {
            let pushed = w.level.entities.store.get(neighbour).unwrap().velocity();
            assert!(pushed.x > 0.0, "{pushed:?}");
            return;
        }
    }
    panic!("the silverfish never went into the stone");
}

/// `Entity.inBlockState` is cached until the entity's next `baseTick`: a mob whose climbable
/// block was just removed is not pushed before its own tick.
#[test]
fn a_mob_climbs_a_removed_block_until_its_next_tick() {
    use crate::mob::{Kind, MobData};
    use soulshale_data::block::property::OPEN;
    let mut w = crate::mob::boss::dragon::sim_tests::World::new();
    let feet = BlockPos::new(0, -59, 0);
    // An open trapdoor above a ladder with the same facing, both by default to the north.
    let ladder = ids::LADDER.default_state();
    let trapdoor = ids::OAK_TRAPDOOR.default_state().with(OPEN, true).unwrap();
    w.level.set_block(feet.offset(0, -1, 0), ladder, 2 | 16);
    w.level.set_block(feet, trapdoor, 2 | 16);
    let network_ids = std::sync::Arc::clone(w.level.network_ids_arc());
    let mut spawn = |uuid, x| {
        crate::mob::spawn(
            None,
            &mut w.level.entities,
            &network_ids,
            uuid,
            Vec3::new(x, -59.0, 0.5),
            soulshale_world::entity::Rotation::default(),
            MobData::new(Kind::Zombie, 7),
        )
    };
    let (pusher, climber) = (spawn(1, -0.1), spawn(2, 0.3));
    let pushed = |w: &mut crate::mob::boss::dragon::sim_tests::World| {
        for (id, x) in [(pusher, -0.1), (climber, 0.3)] {
            let mut e = w.level.entities.store.get_mut(id).unwrap();
            e.set_pos(Vec3::new(x, -59.0, 0.5));
            e.set_velocity(Vec3::ZERO);
        }
        w.tick_mob(pusher);
        w.level.entities.store.get(climber).unwrap().velocity().x > 0.0
    };
    assert!(!pushed(&mut w), "climbs");
    w.level.set_block(feet, BlockState::AIR, 2 | 16);
    assert!(!pushed(&mut w), "has not looked at the block again");
    w.tick_mob(climber);
    assert!(pushed(&mut w), "looked at the block again");
}

/// `SwellGoal` asks its target only whether it is dead, how far it is and whether it is in sight:
/// a player that left the game keeps the fuse burning, one that died or went to another world
/// does not.
#[test]
fn a_creeper_explodes_after_its_target_left_the_game() {
    use crate::mob::{Kind, MobData};
    let explodes = |leave: fn(&mut crate::state::Entities, soulshale_world::entity::EntityId)| {
        let mut w = crate::mob::boss::dragon::sim_tests::World::new();
        let network_ids = std::sync::Arc::clone(w.level.network_ids_arc());
        let creeper = crate::mob::spawn(
            None,
            &mut w.level.entities,
            &network_ids,
            1,
            Vec3::new(0.5, -60.0, 0.5),
            soulshale_world::entity::Rotation::default(),
            MobData::new(Kind::Creeper, 7),
        );
        let player = crate::block::spawner_tests::add_player(
            &mut w.level,
            Vec3::new(2.5, -60.0, 0.5),
            soulshale_config::GameMode::Survival,
        );
        w.level.entities.mob_mut(creeper).unwrap().target = Some(player);
        let swell = |w: &crate::mob::boss::dragon::sim_tests::World| {
            let mob = w.level.entities.mob(creeper).filter(|m| !m.removed);
            mob.map(|m| crate::mob::fam::classic::creeper(m).swell)
        };
        for _ in 0..20 {
            w.tick_mob(creeper);
            if swell(&w) == Some(5) {
                break;
            }
        }
        assert_eq!(swell(&w), Some(5), "swells at the player");
        leave(&mut w.level.entities, player);
        assert!(w.level.entities.player(player).is_none());
        for _ in 0..40 {
            w.tick_mob(creeper);
            if swell(&w).is_none() {
                return true;
            }
        }
        false
    };
    assert!(explodes(|ents, player| {
        ents.despawn(player);
    }));
    assert!(!explodes(|ents, player| {
        ents.player_mut(player).unwrap().survival.health = 0.0;
        ents.despawn(player);
    }));
    assert!(!explodes(|ents, player| {
        ents.despawn_player(player);
    }));
}
