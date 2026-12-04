//! The projectiles a dispenser (or a trial spawner) shoots from a projectile item
//! (`ProjectileItem`).

use soulshale_base::{Direction, Vec3};
use soulshale_data::item::ids as items;

use super::projectile_config;
use crate::item::{self, ItemStack};
use crate::level::Level;

/// The dispense configuration of a projectile item (`ProjectileItem.createDispenseConfig`):
/// uncertainty, power and the level event that replaces the dispense sound (if any).
pub fn projectile_item_config(stack: &ItemStack) -> Option<(f32, f32, Option<i32>)> {
    let id = item::item_id(stack);
    let projectile = [
        items::ARROW,
        items::TIPPED_ARROW,
        items::SPECTRAL_ARROW,
        items::EGG,
        items::BLUE_EGG,
        items::BROWN_EGG,
        items::SNOWBALL,
        items::EXPERIENCE_BOTTLE,
        items::SPLASH_POTION,
        items::LINGERING_POTION,
        items::FIREWORK_ROCKET,
        items::FIRE_CHARGE,
        items::WIND_CHARGE,
    ]
    .contains(&id);
    if !projectile {
        return None;
    }
    let (_, _, uncertainty, power, event) = projectile_config(stack);
    let event = (id == items::WIND_CHARGE || id == items::FIRE_CHARGE).then_some(event);
    Some((uncertainty, power, event))
}

/// `ProjectileItem.asProjectile(level, at, stack, direction)` and
/// `Projectile.spawnProjectileUsingShoot(projectile, level, stack, step, power, uncertainty)`:
/// the projectile of `stack` at `at`, shot along `direction`. Returns the new entity.
pub fn spawn_projectile_item(
    level: &mut Level,
    at: Vec3,
    direction: Direction,
    stack: &ItemStack,
    power: f32,
    uncertainty: f32,
) -> Option<soulshale_world::entity::EntityId> {
    use crate::mob::missile::{self, MissileData, MissileKind};
    use soulshale_base::random::{LegacyRandom, RandomSource};
    let [sx, sy, sz] = direction.normal();
    let (sx, sy, sz) = (f64::from(sx), f64::from(sy), f64::from(sz));
    let dir = Vec3::new(sx, sy, sz);
    let network_ids = std::sync::Arc::clone(level.network_ids_arc());
    let id = item::item_id(stack);
    if [items::ARROW, items::TIPPED_ARROW, items::SPECTRAL_ARROW].contains(&id) {
        // `new Arrow(level, x, y, z, stack, null)` with `pickup = ALLOWED`.
        return Some(level.with_spawn_world(|entities, level, network_ids| {
            crate::mob::projectile::shoot_arrow(
                entities,
                level,
                network_ids,
                at,
                dir,
                power,
                uncertainty,
                None,
                None,
                &stack.with_count(1),
                false,
                1,
            )
        }));
    }
    if id == items::FIREWORK_ROCKET {
        // `new FireworkRocketEntity(level, stack, x, y, z, true)`, then `shoot`.
        let rocket = crate::firework::spawn_rocket(
            &mut level.entities,
            &network_ids,
            None,
            at,
            &stack.with_count(1),
            None,
            Some(Vec3::ZERO),
        );
        shoot_missile(level, rocket, dir, power, uncertainty);
        return Some(rocket);
    }
    if id == items::SPLASH_POTION || id == items::LINGERING_POTION {
        // `ThrowablePotionItem.createPotion` at the position, then `shoot`.
        return level.with_spawn_world(|entities, level, network_ids| {
            crate::effect::thrown::spawn_shot(
                entities,
                level,
                network_ids,
                at,
                stack,
                dir,
                power,
                uncertainty,
            )
        });
    }
    let data = if id == items::WIND_CHARGE || id == items::FIRE_CHARGE {
        // `WindChargeItem` / `FireChargeItem.asProjectile`: a direction around the facing from
        // the level random (the following `shoot` replaces the movement).
        let r = level.random();
        let _ = (
            r.triangle(sx, 0.114_850_000_000_000_01),
            r.triangle(sy, 0.114_850_000_000_000_01),
            r.triangle(sz, 0.114_850_000_000_000_01),
        );
        if id == items::WIND_CHARGE {
            crate::mob::fam::mount::wind::new_charge(MissileKind::WindCharge)
        } else {
            let mut d = MissileData::new(MissileKind::SmallFireball);
            d.item = stack.with_count(1);
            d
        }
    } else {
        let kind = crate::mob::fam::wildlife::snowball::thrown_kind(stack)?;
        let mut d = MissileData::new(kind);
        d.item = stack.with_count(1);
        d
    };
    let mut own = LegacyRandom::new(crate::mob::new_entity_seed());
    let (velocity, rot) = crate::mob::projectile::shoot(&mut own, dir, power, uncertainty);
    let mut data = data;
    data.random_state = own.state();
    Some(missile::spawn(
        &mut level.entities,
        &network_ids,
        crate::mob::new_uuid(),
        at,
        velocity,
        rot,
        data,
    ))
}

/// `Projectile.shoot` of a spawned missile with its own random.
fn shoot_missile(
    level: &mut Level,
    id: soulshale_world::entity::EntityId,
    dir: Vec3,
    power: f32,
    uncertainty: f32,
) {
    use soulshale_base::random::LegacyRandom;
    let Some(state) = level.entities.missile(id).map(|d| d.random_state) else {
        return;
    };
    let mut own = LegacyRandom::from_state(state);
    let (velocity, rot) = crate::mob::projectile::shoot(&mut own, dir, power, uncertainty);
    if let Some(d) = level.entities.missile_mut(id) {
        d.random_state = own.state();
    }
    if let Some(mut e) = level.entities.store.get_mut(id) {
        e.set_velocity(velocity);
        e.set_rot(rot);
    }
}
