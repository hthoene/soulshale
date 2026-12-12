//! A player's `LivingEntity.onEquipItem` after `setItemSlot` (commands, loot, armour put on
//! by use or by a menu click): the equip sound of an item made for the slot, seeded by the
//! player's own random, and the `equip` / `unequip` game event.

use soulshale_base::Vec3;
use soulshale_base::random::RandomSource;
use soulshale_world::entity::EntityId;

use crate::item::{self, EquipmentSlot, ItemStack};
use crate::level::Level;
use crate::level::game_event::{GameEventContext, events};

/// `onEquipItem` of a player in the level after `setItemSlot` (commands, loot): nothing for
/// a spectator or in the player's first tick (`firstTick`).
pub fn player_on_equip(
    level: &mut Level,
    id: EntityId,
    slot: EquipmentSlot,
    old: &ItemStack,
    new: &ItemStack,
) {
    if old.same_item_same_components(new) {
        return;
    }
    let Some(at) = level.entities.store.get(id).map(|e| e.pos()) else {
        return;
    };
    let Some(p) = level.entities.player_mut(id) else {
        return;
    };
    if p.game_mode == soulshale_config::GameMode::Spectator || p.survival.first_tick() {
        return;
    }
    let seed = equip_sound(slot, new).map(|_| p.survival.random.next_long());
    player_equip_effects(level, Some(id), at, slot, new, seed);
}

/// The equip sound of `new` put into `slot`: an item made for the slot that has one.
pub(crate) fn equip_sound(slot: EquipmentSlot, new: &ItemStack) -> Option<u16> {
    let equippable = item::equippable(new)?;
    if equippable.slot != slot {
        return None;
    }
    let sound = equippable.equip_sound.as_deref()?;
    Some(soulshale_data::registry::SOUND_EVENT.id(sound).unwrap_or(0))
}

/// The effects of a player's `onEquipItem` once the checks passed: the equip sound (`seed`
/// from the player's random, drawn only when there is a sound; `None` in tests without one
/// plays it with the level's seed) and, for the armour slots (`Player.doesEmitEquipEvent`),
/// `equip` or `unequip`.
pub(crate) fn player_equip_effects(
    level: &mut Level,
    player: Option<EntityId>,
    at: Vec3,
    slot: EquipmentSlot,
    new: &ItemStack,
    seed: Option<i64>,
) {
    if let Some(sound) = equip_sound(slot, new) {
        let players = crate::level::SOUND_PLAYERS;
        match seed {
            Some(seed) => {
                level.play_seeded_sound(None, at.x, at.y, at.z, sound, players, 1.0, 1.0, seed);
            }
            None => level.play_sound(None, at.x, at.y, at.z, sound, players, 1.0, 1.0),
        }
    }
    if matches!(
        slot,
        EquipmentSlot::Feet | EquipmentSlot::Legs | EquipmentSlot::Chest | EquipmentSlot::Head
    ) {
        let event = if item::equippable(new).is_some() {
            events().equip
        } else {
            events().unequip
        };
        level.game_event(event, at, GameEventContext::of(player));
    }
}
