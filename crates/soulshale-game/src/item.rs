//! Items: the item crate's stacks, components and tool rules ([`soulshale_item::item`]) and the
//! rules that also read the game data's enchantment effects.

pub use soulshale_item::item::*;

use soulshale_protocol::components::ids;

/// The `attribute_modifiers` of a stack for `attribute` while worn in `slot`, as
/// `(operation, amount)`, followed by those of its enchantments (`minecraft:attributes`).
pub fn attribute_modifiers(
    game_data: Option<&soulshale_gamedata::GameData>,
    stack: &ItemStack,
    slot: EquipmentSlot,
    attribute: &str,
    out: &mut Vec<(u8, f64)>,
) {
    if stack.is_empty() {
        return;
    }
    if let Some(id) = attribute_id(attribute) {
        match patched(stack, ids::ATTRIBUTE_MODIFIERS) {
            Patched::Value(v) => {
                for m in read_attribute_modifiers(v).unwrap_or_default() {
                    if m.attribute == id && slot_group_matches(m.slot_group, slot) {
                        out.push((m.operation, m.amount));
                    }
                }
            }
            Patched::Removed => {}
            Patched::Default => {
                for m in item_id(stack).info().modifiers {
                    if m.attribute == id && slot_group_matches(m.slot, slot) {
                        out.push((m.operation, m.amount));
                    }
                }
            }
        }
    }
    if let Some(data) = game_data {
        data.enchants
            .attribute_modifiers(stack, slot, attribute, out);
    }
}

/// [`attribute_modifiers`] with the modifiers' ids, as `(id, operation, amount)`.
pub fn attribute_modifier_ids(
    game_data: Option<&soulshale_gamedata::GameData>,
    stack: &ItemStack,
    slot: EquipmentSlot,
    attribute: &str,
    out: &mut Vec<(String, u8, f64)>,
) {
    if stack.is_empty() {
        return;
    }
    if let Some(id) = attribute_id(attribute) {
        match patched(stack, ids::ATTRIBUTE_MODIFIERS) {
            Patched::Value(v) => {
                for m in read_attribute_modifiers(v).unwrap_or_default() {
                    if m.attribute == id && slot_group_matches(m.slot_group, slot) {
                        out.push((m.id, m.operation, m.amount));
                    }
                }
            }
            Patched::Removed => {}
            Patched::Default => {
                for m in item_id(stack).info().modifiers {
                    if m.attribute == id && slot_group_matches(m.slot, slot) {
                        out.push((m.id.to_owned(), m.operation, m.amount));
                    }
                }
            }
        }
    }
    if let Some(data) = game_data {
        data.enchants
            .attribute_modifier_ids(stack, slot, attribute, out);
    }
}

/// An attribute modifier of an item: the attribute, the modifier's id, operation and amount.
pub type ItemModifier = (u8, String, u8, f64);

/// [`attribute_modifier_ids`] of every attribute at once, in the order of the attributes: the
/// stack's components are read once instead of once per attribute.
pub fn all_attribute_modifiers(
    game_data: Option<&soulshale_gamedata::GameData>,
    stack: &ItemStack,
    slot: EquipmentSlot,
) -> Vec<ItemModifier> {
    let mut out: Vec<ItemModifier> = Vec::new();
    if stack.is_empty() {
        return out;
    }
    let known = |attribute: u16| {
        let attribute = u8::try_from(attribute).ok()?;
        (usize::from(attribute) < soulshale_data::entity::ATTRIBUTES.len()).then_some(attribute)
    };
    match patched(stack, ids::ATTRIBUTE_MODIFIERS) {
        Patched::Value(v) => {
            for m in read_attribute_modifiers(v).unwrap_or_default() {
                if slot_group_matches(m.slot_group, slot)
                    && let Some(attribute) = known(m.attribute)
                {
                    out.push((attribute, m.id, m.operation, m.amount));
                }
            }
        }
        Patched::Removed => {}
        Patched::Default => {
            for m in item_id(stack).info().modifiers {
                if slot_group_matches(m.slot, slot)
                    && let Some(attribute) = known(m.attribute)
                {
                    out.push((attribute, m.id.to_owned(), m.operation, m.amount));
                }
            }
        }
    }
    if let Some(data) = game_data {
        data.enchants
            .all_attribute_modifiers(stack, slot, |attribute, id, operation, amount| {
                if let Some(attribute) = attribute_id(attribute).and_then(known) {
                    out.push((attribute, id, operation, amount));
                }
            });
    }
    // Stable: the item's own ones stay before those of its enchantments.
    out.sort_by_key(|&(attribute, ..)| attribute);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read at once, the modifiers and their order are those read per attribute.
    #[test]
    fn all_modifiers_are_those_of_each_attribute() {
        for item in 0..u16::try_from(soulshale_data::item::ITEMS.len()).unwrap_or(0) {
            let stack = ItemStack::new(item, 1);
            for slot in crate::entity_data::EQUIPMENT_SLOTS {
                let mut each = Vec::new();
                for (i, a) in soulshale_data::entity::ATTRIBUTES.iter().enumerate() {
                    let mut list = Vec::new();
                    attribute_modifier_ids(None, &stack, slot, a.name, &mut list);
                    let attribute = u8::try_from(i).unwrap_or(u8::MAX);
                    each.extend(list.into_iter().map(|(id, op, n)| (attribute, id, op, n)));
                }
                assert_eq!(all_attribute_modifiers(None, &stack, slot), each);
            }
        }
    }

    #[test]
    fn sword_attack_damage_and_speed() {
        let game_data: Option<&soulshale_gamedata::GameData> = None;
        let sword = ItemStack::new(soulshale_data::item::ids::DIAMOND_SWORD.0, 1);
        let mut damage = Vec::new();
        attribute_modifiers(
            game_data,
            &sword,
            EquipmentSlot::MainHand,
            "minecraft:attack_damage",
            &mut damage,
        );
        assert!((attribute_value(1.0, &damage, 0.0, 2048.0) - 7.0).abs() < 1e-9);
        let mut speed = Vec::new();
        attribute_modifiers(
            game_data,
            &sword,
            EquipmentSlot::MainHand,
            "minecraft:attack_speed",
            &mut speed,
        );
        assert!((attribute_value(4.0, &speed, 0.0, 1024.0) - 1.6).abs() < 1e-6);
        // In the off hand it does nothing.
        let mut off = Vec::new();
        attribute_modifiers(
            game_data,
            &sword,
            EquipmentSlot::OffHand,
            "minecraft:attack_damage",
            &mut off,
        );
        assert!(off.is_empty(), "{off:?}");
    }

    #[test]
    fn patched_modifiers_weapon_and_damage() {
        use soulshale_data::item::ids as items;
        let data: Option<&soulshale_gamedata::GameData> = None;
        let mut stick = ItemStack::new(items::STICK.0, 1);
        let attack = attribute_id("minecraft:attack_damage").unwrap();
        // One modifier: attribute, id, amount, add_value, mainhand, default display.
        let mut wire = vec![1u8, u8::try_from(attack).unwrap()];
        wire.push(14);
        wire.extend_from_slice(b"minecraft:test");
        wire.extend(3.0f64.to_be_bytes());
        wire.extend([0, 1, 0]);
        stick.set_component(ids::ATTRIBUTE_MODIFIERS, wire.into_boxed_slice());
        let mut damage = Vec::new();
        attribute_modifiers(
            data,
            &stick,
            EquipmentSlot::MainHand,
            "minecraft:attack_damage",
            &mut damage,
        );
        assert_eq!(damage, vec![(0, 3.0)]);
        // A sword whose modifiers are removed has none.
        let mut sword = ItemStack::new(items::DIAMOND_SWORD.0, 1);
        sword.remove_component(ids::ATTRIBUTE_MODIFIERS);
        let mut none = Vec::new();
        attribute_modifiers(
            data,
            &sword,
            EquipmentSlot::MainHand,
            "minecraft:attack_damage",
            &mut none,
        );
        assert!(none.is_empty(), "{none:?}");
        // `weapon` from the patch.
        assert!(weapon(&stick).is_none());
        stick.set_component(ids::WEAPON, vec![2, 0, 0, 0, 0].into_boxed_slice());
        assert_eq!(weapon(&stick).map(|w| w.item_damage_per_attack), Some(2));
        // `!damage` makes a sword unbreakable in effect.
        let mut sword = ItemStack::new(items::DIAMOND_SWORD.0, 1);
        assert!(is_damageable(&sword));
        sword.remove_component(ids::DAMAGE);
        assert!(!is_damageable(&sword));
    }
}
