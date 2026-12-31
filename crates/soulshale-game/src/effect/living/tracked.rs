//! A mob's changed attributes on their way to its trackers (`AttributeMap.attributesToSync`,
//! `ServerEntity.sendDirtyEntityData`).

use soulshale_base::hash::FxHashMap;
use soulshale_protocol::packets::play::clientbound::UpdateAttributes;
use soulshale_world::entity::{EntityFlags, EntityId, EntityMut};

use super::mob_attributes_update;
use crate::state::Entities;
use crate::status::attribute::Attribute;

/// Attributes of the mob `id` changed outside its tick (a command, a plugin): the trackers get
/// them also while it does not tick (`/tick freeze`). `onAttributeUpdated` follows in its next
/// tick ([`super::sync_mob`]).
pub fn note_changed_attributes(ents: &mut Entities, id: EntityId) {
    // Rows count per kind: another entity's would name a mob it is not.
    if ents.mob(id).is_none() {
        return;
    }
    let Entities {
        store,
        kinds,
        mob_attributes,
        ..
    } = ents;
    let Some(mut entity) = store.get_mut(id) else {
        return;
    };
    let Some(m) = kinds.mobs.get_mut(entity.as_ref().kind_row()) else {
        return;
    };
    let unsynced = m.effects.modifiers.take_unsynced();
    note_attributes(mob_attributes, &mut entity, &unsynced);
}

/// `AttributeMap.attributesToSync` of a mob: the syncable attributes in `dirty` go out with
/// the tracker's next update of it ([`take_mob_attributes`]).
pub(crate) fn note_attributes(
    waiting: &mut FxHashMap<EntityId, Vec<Attribute>>,
    mob: &mut EntityMut<'_>,
    dirty: &[Attribute],
) {
    for &a in dirty.iter().filter(|a| a.syncable()) {
        let list = waiting.entry(mob.as_ref().id()).or_default();
        if !list.contains(&a) {
            list.push(a);
        }
        mob.set_flags(EntityFlags::ATTRIBUTES_DIRTY, true);
    }
}

/// `ServerEntity.sendDirtyEntityData` of the mobs the tracker updated now (`due`): their
/// changed attributes with the values of this moment. The other mobs' changes wait; those of
/// removed mobs are dropped.
pub fn take_mob_attributes(
    ents: &mut Entities,
    due: &[EntityId],
) -> Vec<(EntityId, UpdateAttributes)> {
    if ents.mob_attributes.is_empty() {
        return Vec::new();
    }
    let mut sent = Vec::new();
    for &id in due {
        let Some(mut attributes) = ents.mob_attributes.remove(&id) else {
            continue;
        };
        attributes.sort_unstable();
        let Some(mut entity) = ents.store.get_mut(id) else {
            continue;
        };
        entity.set_flags(EntityFlags::ATTRIBUTES_DIRTY, false);
        let network_id = entity.as_ref().network_id().0;
        if let Some(update) =
            (ents.mob(id)).and_then(|m| mob_attributes_update(network_id, m, &attributes))
        {
            sent.push((id, update));
        }
    }
    let Entities {
        store,
        mob_attributes,
        ..
    } = ents;
    mob_attributes.retain(|&id, _| store.get(id).is_some());
    sent
}
