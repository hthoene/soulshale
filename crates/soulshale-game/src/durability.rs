//! `ItemStack.hurtAndBreak`: durability loss through the enchantments' `item_damage` effects
//! (`EnchantmentHelper.processDurabilityChange`, Unbreaking's `remove_binomial` from the level
//! random), the damage, and the break feedback (`LivingEntity.onEquippedItemBroken`: an entity
//! event per slot that makes clients play the stack's `break_sound` with item particles).

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "Vanilla's numeric casts: `as` truncates, saturates and rounds like Java's primitive conversions"
)]

use soulshale_protocol::SharedPacket;
use soulshale_protocol::packets::play::clientbound::EntityEvent;

use crate::item::{self, EquipmentSlot, ItemStack};
use soulshale_gamedata::enchant::{EffectWorld, FloatRandom};

/// `ItemStack.processDurabilityChange(amount, level, player)`: nothing for items that take no
/// damage or for players with infinite materials; a positive amount through the
/// enchantments' `item_damage` effects, whose conditions ask the `world`
/// ([`EffectLevel::item`](crate::loot::EffectLevel::item)).
pub fn change(
    data: Option<&soulshale_gamedata::GameData>,
    stack: &ItemStack,
    amount: i32,
    infinite: bool,
    world: &dyn EffectWorld,
    random: &mut dyn FloatRandom,
) -> i32 {
    if stack.is_empty() || !item::is_damageable(stack) || infinite {
        return 0;
    }
    if amount <= 0 {
        return amount;
    }
    match data {
        Some(d) => d
            .enchants
            .durability_change(data, stack, world, random, amount),
        None => amount,
    }
}

/// [`change`] with the plugins' item damage event of `owner` (`None`: no plugin listens).
pub fn change_by(
    data: Option<&soulshale_gamedata::GameData>,
    stack: &ItemStack,
    amount: i32,
    infinite: bool,
    world: &dyn EffectWorld,
    random: &mut dyn FloatRandom,
    owner: Option<crate::gameplay_events::ItemOwner<'_>>,
) -> i32 {
    let n = change(data, stack, amount, infinite, world, random);
    if owner.is_none() || !fires_damage_event(stack, amount, infinite) {
        return n;
    }
    crate::gameplay_events::item_damage(owner, stack, n, amount)
}

/// [`change_by`] for an item in the inventory of the player `player` in `ents`, whose handlers may
/// hurt or kill it at once: 0 then once it is dead. A site that holds a copy of the stack over this
/// must not put it back into a dead player's slot.
pub(crate) fn change_of_player(
    ents: &mut crate::state::Entities,
    env: &mut crate::survival::Env<'_>,
    player: soulshale_world::entity::EntityId,
    stack: &ItemStack,
    amount: i32,
    infinite: bool,
) -> i32 {
    let world = crate::loot::EffectLevel::item(env.level);
    let n = change(env.data, stack, amount, infinite, &world, env.random);
    if !fires_damage_event(stack, amount, infinite)
        || !env.hooks.wants(crate::hooks::EventKind::ItemDamage)
    {
        return n;
    }
    let Some(uuid) = ents.store.get(player).map(|e| e.uuid()) else {
        return n;
    };
    let world = crate::hooks::DamageWorld::Split(env.hook_world.level, ents);
    let n = crate::gameplay_events::player_item_damage(env.hooks, world, uuid, stack, (n, amount));
    let data = ents.player(player);
    if data.is_none_or(|p| p.survival.is_dead_or_dying()) {
        return 0;
    }
    n
}

/// Whether a durability change of `amount` of `stack` ([`change`]) goes to the plugins' item
/// damage event.
pub fn fires_damage_event(stack: &ItemStack, amount: i32, infinite: bool) -> bool {
    amount > 0 && !infinite && !stack.is_empty() && item::is_damageable(stack)
}

/// `ItemStack.applyDamage` without the owner's part: sets the damage and shrinks a stack that
/// reaches its maximum. Returns whether it broke.
pub fn apply(stack: &mut ItemStack, new_damage: i32) -> bool {
    item::set_damage(stack, new_damage);
    if new_damage >= item::max_damage(stack) {
        stack.shrink(1);
        true
    } else {
        false
    }
}

/// `LivingEntity.entityEventForEquipmentBreak`.
pub fn break_event(slot: EquipmentSlot) -> i8 {
    match slot {
        EquipmentSlot::MainHand => 47,
        EquipmentSlot::OffHand => 48,
        EquipmentSlot::Head => 49,
        EquipmentSlot::Chest => 50,
        EquipmentSlot::Legs => 51,
        EquipmentSlot::Feet => 52,
        EquipmentSlot::Body => 65,
        EquipmentSlot::Saddle => 68,
    }
}

/// The entity event packet of [`break_event`] for the entity with `network_id`.
pub fn break_packet(network_id: i32, slot: EquipmentSlot) -> std::sync::Arc<SharedPacket> {
    SharedPacket::of(&EntityEvent {
        entity_id: network_id,
        event: break_event(slot),
    })
}

/// `onEquippedItemBroken` on a level: the break event to the entity's trackers and itself.
pub fn broken_on_level(
    level: &mut crate::state::Level,
    owner: soulshale_world::entity::EntityId,
    slot: EquipmentSlot,
) {
    level.broadcast_entity_event(owner, break_event(slot));
}

/// `onEquippedItemBroken` from a survival environment: the break event to the entity's
/// trackers and itself.
pub fn broken_in_env(
    ents: &crate::state::Entities,
    env: &mut crate::state::context::Env<'_>,
    owner: soulshale_world::entity::EntityId,
    slot: EquipmentSlot,
) {
    if let Some(e) = ents.store.get(owner) {
        env.out.push(crate::output::Effect::Tracking {
            entity: owner,
            with_self: true,
            packet: break_packet(e.network_id().0, slot),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use soulshale_base::random::LegacyRandom;

    /// `RemoveBinomial.process` against Vanilla 26.3 values: Unbreaking III on a tool
    /// (chance 3/4) removes the points whose draw is below it; above 128 points one Gaussian
    /// draw decides.
    #[test]
    fn remove_binomial_like_vanilla() {
        use crate::enchant::remove_binomial;
        let mut r = LegacyRandom::new(42);
        let draws: Vec<f32> = (0..4)
            .map(|_| soulshale_base::random::RandomSource::next_float(&mut r))
            .collect();
        let kept = draws.iter().filter(|&&f| f >= 0.75).count();
        let mut r = LegacyRandom::new(42);
        let expected = kept as f32;
        assert_eq!(remove_binomial(0.75, &mut r, 4.0), expected);
        // 200 points at 1/2: floor(100) + gaussian * sqrt(50), rounded.
        let mut g = LegacyRandom::new(7);
        let gauss = soulshale_base::random::RandomSource::next_gaussian(&mut g);
        let drop = (100.0 + gauss * 50f64.sqrt() + 0.5).floor() as i32;
        let mut r = LegacyRandom::new(7);
        let want = 200.0 - drop.clamp(0, 200) as f32;
        assert_eq!(remove_binomial(0.5, &mut r, 200.0), want);
        assert_eq!(break_event(EquipmentSlot::Body), 65);
    }
}
