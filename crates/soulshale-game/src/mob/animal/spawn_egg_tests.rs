use super::*;
use crate::hooks::{Event, EventKind, GameHooks, HookWorld};
use crate::level::tests::flat_level;
use crate::mob::fam::{SpawnContext, SpawnReason};
use soulshale_base::random::LegacyRandom;
use std::sync::Arc;

/// Cancels the spawns of one kind of reason: the egg's own mob or those that come with it.
struct Cancel {
    jockeys: bool,
}

impl GameHooks for Cancel {
    fn wants(&self, kind: EventKind) -> bool {
        kind == EventKind::EntitySpawn
    }

    fn event(&self, _: HookWorld<'_>, event: &mut Event) {
        event.cancelled = (event.cause == spawn_reason::JOCKEY) == self.jockeys;
    }
}

/// A strider egg from a dispenser with the level random at `seed`: what the call returned and
/// how many mobs and riders the level has then.
fn strider_egg(seed: i64, cancel: Option<bool>) -> (bool, usize, usize) {
    let mut level = flat_level();
    if let Some(jockeys) = cancel {
        level.set_hooks(Arc::new(Cancel { jockeys }));
    }
    *level.random() = LegacyRandom::new(seed);
    let egg = soulshale_data::registry::ITEM
        .id("minecraft:strider_spawn_egg")
        .expect("the egg");
    let id = spawn_from_item(
        &mut level,
        Kind::Strider,
        &ItemStack::new(egg, 1),
        BlockPos::new(8, -60, 8),
        SpawnReason::Dispenser,
        true,
        false,
        0,
    );
    let ents = &level.entities;
    let riders = id.map_or(0, |id| ents.passengers_of(id).len());
    (id.is_some(), ents.all_mobs().count(), riders)
}

/// The mobs rolled in `finalizeSpawn` come with the egg's mob, once each; a cancelled rider
/// leaves the mount alone, a cancelled mount brings no rider.
#[test]
fn egg_mobs_bring_their_riders_once() {
    let seed = (0..200)
        .find(|&s| strider_egg(s, None) == (true, 2, 1))
        .expect("a strider with a rider");
    assert_eq!(strider_egg(seed, Some(true)), (true, 1, 0));
    assert_eq!(strider_egg(seed, Some(false)), (false, 0, 0));
}

/// A baby zombie may mount a free chicken near where it stands, also while the entities are
/// taken out of the level (reinforcements, eggs used by hand); a ridden one stays as it is.
#[test]
fn baby_zombies_mount_a_free_chicken_of_lent_entities() {
    let mut level = flat_level();
    let at = Vec3::new(8.0, -60.0, 8.0);
    let add = |level: &mut Level, kind, pos| {
        let mob = MobData::new(kind, 1);
        crate::mob::spawn::add_mob(level, mob, pos, 0.0, SpawnReason::Command)
    };
    let chicken = add(&mut level, Kind::Chicken, at + Vec3::new(4.0, 0.0, 0.0));
    let mut ents = std::mem::take(&mut level.entities);
    let roll = |ents: &Entities, seed| {
        let mut zombie = MobData::new(Kind::Zombie, 1);
        let mut ctx = SpawnContext {
            near: Some((ents, at)),
            ..SpawnContext::at(&level, BlockPos::new(8, -60, 8), SpawnReason::Reinforcement)
        };
        let mut random = LegacyRandom::new(seed);
        kinds::finalize_spawn(None, &mut zombie, &mut ctx, &mut random);
        let rides = ctx.ride;
        (zombie, rides, ctx.take_extra())
    };
    let seed = (0..20_000)
        .find(|&s| roll(&ents, s).1.is_some())
        .expect("a baby on a chicken");
    let (zombie, rides, extra) = roll(&ents, seed);
    assert!(zombie.baby);
    assert_eq!(rides, Some(chicken));
    let id = super::super::super::spawn(
        &level,
        &mut ents,
        level.network_ids(),
        7,
        at,
        Rotation::default(),
        zombie,
    );
    let reason = SpawnReason::Reinforcement;
    crate::mob::fam::undead::spawn_extras(&mut ents, &level, id, at, extra, reason);
    assert_eq!(ents.vehicle_of(id), Some(chicken));
    assert_eq!(ents.all_mobs().count(), 2);
    let ridden = ents.mob_mut(chicken).expect("the chicken");
    assert!(crate::mob::fam::classic::chicken_mut(ridden).jockey);
    assert_eq!(roll(&ents, seed).1, None);
}
