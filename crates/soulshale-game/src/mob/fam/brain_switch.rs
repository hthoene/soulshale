//! The switch plugins have for the behaviours of a mob's brain (`clear_goals` with
//! `goal_clear::BRAIN`, `restore_brain`). While they are off the brain only forgets old memories
//! and ticks its sensors; navigation, physics and saving go on.

use soulshale_world::entity::Pose;

use crate::mob::brain::{self, MemoryType as M};
use crate::mob::{Kind, MobData, Tick};

/// Stops the behaviours of the ticking mob's brain and leaves the mob in no state that only they
/// would end: a pose, a rolled up shell, a bed. Nothing for a mob without a brain.
pub fn switch_off(t: &mut Tick<'_, '_>) {
    if t.mob_ref().brain.is_none() || t.mob_ref().brain_off {
        return;
    }
    // Set first: a warden's digging that stops now does not take it away.
    t.mob().brain_off = true;
    brain::stop_all(t);
    if !t.exists() {
        return;
    }
    let kind = t.mob_ref().kind;
    match kind {
        Kind::Armadillo => super::brainy::armadillo::roll_out(t),
        Kind::Sniffer => super::brainy::sniffer::reset_sniffing(t),
        // The client raises the head it lowered to ram.
        Kind::Goat => super::brainy::entity_event(t, 59),
        Kind::Camel | Kind::CamelHusk => {
            let id = t.id;
            if super::mount::camel::is_sitting(t.mob_ref()) {
                super::mount::camel::stand_up_instantly(t.ents, t.env, id);
            }
        }
        Kind::Villager => super::village::villager::stop_sleeping(t),
        _ => {}
    }
    if matches!(
        t.core().pose(),
        Pose::LongJumping
            | Pose::Croaking
            | Pose::UsingTongue
            | Pose::Roaring
            | Pose::Sniffing
            | Pose::Emerging
            | Pose::Digging
            | Pose::Sliding
            | Pose::Shooting
            | Pose::Inhaling
    ) {
        if kind == Kind::Warden {
            crate::mob::boss::warden::ai::set_pose(t, Pose::Standing);
        } else {
            t.core_mut().set_pose(Pose::Standing);
        }
    }
    t.mob().discard_friction = false;
    let b = brain::brain(t);
    for memory in [
        M::WalkTarget,
        M::LookTarget,
        M::AttackTarget,
        M::RamTarget,
        M::PlayDeadTicks,
    ] {
        b.erase(memory);
    }
    b.use_default_activity();
}

/// Lets the behaviours start again.
pub fn switch_on(m: &mut MobData) {
    m.brain_off = false;
}

#[cfg(test)]
mod tests {
    use soulshale_base::{BlockPos, Vec3};

    use super::*;
    use crate::hooks::codes::goal_clear;
    use crate::level::Level;
    use crate::mob::brain::tests::{level_with, with_tick};
    use crate::mob::{plugin_goals, steer_to_pos};

    /// Ticks the mob over `times`; how far it went from where it stood.
    fn run(
        level: &mut Level,
        id: soulshale_world::entity::EntityId,
        times: std::ops::Range<i64>,
    ) -> f64 {
        let pos = |l: &Level| l.entities.store.get(id).expect("the mob").pos();
        let from = pos(level);
        let mut most: f64 = 0.0;
        for time in times {
            with_tick(level, id, time, |t| {
                crate::mob::tick(t.level, t.ents, t.env, t.cx, id);
            });
            most = most.max((pos(level) - from).length_sqr().sqrt());
        }
        most
    }

    /// Removing the goals does not reach the brain; with `BRAIN` the mob only does what the
    /// plugin says, and `restore_brain` gives it back.
    #[test]
    fn a_mob_without_its_brain_goes_only_where_the_plugin_sends_it() {
        for kind in [
            Kind::Sniffer,
            Kind::Goat,
            Kind::Camel,
            Kind::Villager,
            Kind::Armadillo,
        ] {
            let (mut level, id) = level_with(kind, 5);
            plugin_goals::clear_vanilla(
                &mut level.entities,
                id,
                goal_clear::GOALS | goal_clear::TARGETS,
            );
            assert!(run(&mut level, id, 0..1500) > 1.0, "{kind:?} goes on");
            with_tick(&mut level, id, 1500, switch_off);
            // It may still slide or fall.
            run(&mut level, id, 1500..1560);
            let way = run(&mut level, id, 1560..2500);
            assert!(way < 0.1, "{kind:?} went {way} blocks without its brain");
            let from = level.entities.store.get(id).expect("the mob").pos();
            let to = from + Vec3::new(8.0, 0.0, 0.0);
            // No grass on the way: a camel stops now and then to eat it, with or without a brain.
            let at = BlockPos::containing(from.x, from.y - 1.0, from.z);
            for (dx, dz) in (-1..=9).flat_map(|dx| (-2..=2).map(move |dz| (dx, dz))) {
                let stone = soulshale_data::block::ids::STONE.default_state();
                level.set_block_and_update(BlockPos::new(at.x + dx, at.y, at.z + dz), stone);
            }
            with_tick(&mut level, id, 2500, |t| {
                assert!(steer_to_pos(t, to, 1.0), "{kind:?}");
            });
            // It stops up to a block and half its width short.
            let way = run(&mut level, id, 2500..2900);
            assert!(way > 5.0, "{kind:?} followed the plugin for {way} blocks");
            assert!(
                level
                    .save_entity(id)
                    .is_some_and(|tag| tag.get("Brain").is_some())
            );
            switch_on(level.entities.mob_mut(id).expect("the mob"));
            assert!(run(&mut level, id, 2900..5000) > 1.0, "{kind:?} is back");
        }
    }

    #[test]
    fn a_digging_warden_stays_and_stands_up() {
        let (mut level, id) = level_with(Kind::Warden, 5);
        let digs =
            |level: &Level| level.entities.store.get(id).map(|e| e.pose()) == Some(Pose::Digging);
        let dug = (0..6000).any(|time| {
            with_tick(&mut level, id, time, |t| {
                crate::mob::tick(t.level, t.ents, t.env, t.cx, id);
            });
            digs(&level)
        });
        assert!(dug, "it digs after a while without anybody");
        with_tick(&mut level, id, 6000, switch_off);
        run(&mut level, id, 6000..6200);
        let m = level.entities.mob(id).expect("the warden");
        assert!(!m.removed && m.is_alive());
        assert_eq!(
            level.entities.store.get(id).map(|e| e.pose()),
            Some(Pose::Standing)
        );
    }
}
