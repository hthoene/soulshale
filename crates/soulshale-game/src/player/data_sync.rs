//! `SynchedEntityData.packDirty`: a `set_entity_data` after a change carries only the values
//! that changed since the entity's last one, the first one those that differ from their
//! defaults (an entity's values are dirty from the moment it is created until they are sent).
//!
//! The values sent last are kept per entity as their encoding (every value, with the start of
//! each item); an entity gets an entry only once its data changed, and entries of entities
//! that are gone are dropped when the table has grown to twice the live entities.

use std::cell::RefCell;
use std::sync::Arc;

use soulshale_base::hash::FxHashMap;
use soulshale_protocol::SharedPacket;
use soulshale_protocol::packets::play::clientbound::SetEntityData;
use soulshale_protocol::types::RawBytes;
use soulshale_world::entity::EntityId;

use super::encode::entity_data;
use crate::entities::Entities;

thread_local! {
    /// The start of each item while [`all_items`] encodes on this thread.
    static STARTS: RefCell<Option<Vec<u32>>> = const { RefCell::new(None) };
}

/// Notes the start of an item at the end of `out` while [`all_items`] collects them.
#[inline]
pub(crate) fn mark_item(out: &[u8]) {
    STARTS.with_borrow_mut(|starts| {
        if let Some(starts) = starts {
            starts.push(u32::try_from(out.len()).unwrap_or(u32::MAX));
        }
    });
}

/// The values of an entity as last sent: every item's encoding and where each one starts.
#[derive(Debug)]
struct Sent {
    items: Box<[u8]>,
    starts: Box<[u32]>,
}

impl Sent {
    /// The items as `(index, encoding)`.
    fn iter(&self) -> impl Iterator<Item = (u8, &[u8])> {
        let ends = self.starts.iter().skip(1).copied().chain(std::iter::once(
            u32::try_from(self.items.len()).unwrap_or(u32::MAX),
        ));
        self.starts.iter().zip(ends).filter_map(|(&start, end)| {
            let item = self
                .items
                .get(usize::try_from(start).ok()?..usize::try_from(end).ok()?)?;
            Some((*item.first()?, item))
        })
    }
}

/// Every value of an entity (without the terminator) and the start of each item.
fn all_items(entities: &Entities, id: EntityId) -> Option<Sent> {
    let entity = entities.store.get(id)?;
    STARTS.with_borrow_mut(|s| *s = Some(Vec::new()));
    let mut items = entity_data(&entity, entities, true).unwrap_or_default();
    let starts = STARTS.with_borrow_mut(Option::take).unwrap_or_default();
    items.pop();
    Some(Sent {
        items: items.into_boxed_slice(),
        starts: starts.into_boxed_slice(),
    })
}

/// What was sent of one entity's synched data, while it travels between worlds.
#[derive(Debug)]
pub struct SentData(Sent);

/// What was sent of the entities' synched data ([module docs](self)).
#[derive(Debug, Default)]
pub struct DataSync {
    sent: FxHashMap<EntityId, Sent>,
}

impl DataSync {
    /// Takes what was sent of the entity's values (a player that leaves for another world).
    pub fn take(&mut self, id: EntityId) -> Option<SentData> {
        self.sent.remove(&id).map(SentData)
    }

    /// Gives the entity what was sent of its values elsewhere: a player that came from another
    /// world stays the same `ServerPlayer`, its values dirty only if they were not sent there.
    pub fn restore(&mut self, id: EntityId, sent: SentData) {
        self.sent.insert(id, sent.0);
    }

    /// The `set_entity_data` of an entity whose data changed: the values that differ from
    /// those sent last (from their defaults the first time); `None` when none does.
    pub fn changes(
        &mut self,
        entities: &Entities,
        id: EntityId,
        network_id: i32,
    ) -> Option<Arc<SharedPacket>> {
        let now = all_items(entities, id)?;
        let items = match self.sent.get(&id) {
            None => {
                let entity = entities.store.get(id)?;
                entity_data(&entity, entities, false)
            }
            Some(before) => {
                let mut out = Vec::new();
                for (index, item) in now.iter() {
                    if !before.iter().any(|(i, old)| i == index && old == item) {
                        out.extend_from_slice(item);
                    }
                }
                (!out.is_empty()).then(|| {
                    out.push(0xFF);
                    out
                })
            }
        };
        if self.sent.len() >= entities.store.len().saturating_mul(2).saturating_add(64) {
            self.sent.retain(|&id, _| entities.store.get(id).is_some());
        }
        self.sent.insert(id, now);
        Some(SharedPacket::of(&SetEntityData {
            entity_id: network_id,
            items: RawBytes(items?),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sent_items_split_at_their_starts() {
        let sent = Sent {
            items: vec![0, 0, 7, 9, 3, 1, 2, 3, 4].into_boxed_slice(),
            starts: vec![0, 3, 4].into_boxed_slice(),
        };
        let items: Vec<_> = sent.iter().collect();
        assert_eq!(
            items,
            vec![
                (0, &[0u8, 0, 7][..]),
                (9, &[9][..]),
                (3, &[3, 1, 2, 3, 4][..])
            ]
        );
    }
}
