//! The attributes the items of changed equipment slots touch.

use super::Attribute;
use crate::state::PlayerData;

/// Adds to `changed` every attribute a modifier of the item in one of `slots` (ordinals)
/// names: `handleEquipmentChanges` removes and adds those modifiers again.
pub(super) fn touched_attributes(
    data: Option<&soulshale_gamedata::GameData>,
    player: &PlayerData,
    slots: &[u8],
    changed: &mut Vec<Attribute>,
) {
    for slot in crate::entity_data::EQUIPMENT_SLOTS {
        let stack = player.inventory.equipment(slot);
        if !slots.contains(&slot.ordinal()) || stack.is_empty() {
            continue;
        }
        for (attribute, ..) in crate::item::all_attribute_modifiers(data, stack, slot) {
            if !changed.contains(&Attribute(attribute)) {
                changed.push(Attribute(attribute));
            }
        }
    }
}
