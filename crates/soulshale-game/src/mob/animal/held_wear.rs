//! Durability of the items in players' hands used on animals.

#[allow(clippy::wildcard_imports, reason = "moved out of the parent module")]
use super::*;

/// `hurtAndBreak(amount, player, hand)` of the stack in a hand: the `item_damage` effects
/// (Unbreaking) from the level random, and the break event of the hand when it breaks.
pub fn hurt_held(
    ents: &mut Entities,
    env: &mut Env<'_>,
    player: EntityId,
    hand: Hand,
    amount: i32,
) {
    let stack = held(ents, player, hand).clone();
    let infinite = infinite(ents, player);
    let i = hand_index(ents, player, hand);
    let n =
        crate::survival::player::change_of_player(ents, env, player, (i, &stack), amount, infinite);
    if n == 0 {
        return;
    }
    let Some(p) = ents.player_mut(player) else {
        return;
    };
    let crate::state::PlayerData {
        inventory,
        advancements,
        stats,
        ..
    } = p;
    let Some(s) = inventory.get_mut(i) else {
        return;
    };
    let damage = item::damage(s) + n;
    let before = crate::gameplay_events::before_break(env.hooks, s);
    let broke = crate::advancements::view::apply_damage(Some(advancements), Some(stats), s, damage);
    crate::gameplay_events::broke_in(ents, env.hooks, env.hook_world, player, before, broke);
    if broke {
        let slot = match hand {
            Hand::MainHand => item::EquipmentSlot::MainHand,
            Hand::OffHand => item::EquipmentSlot::OffHand,
        };
        crate::durability::broken_in_env(ents, env, player, slot);
    }
}
