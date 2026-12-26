//! [`InventoryCriteria`]: the `inventory_changed` criteria a changed stack can meet.

use soulshale_data::names;
use soulshale_data::registry::ITEM;

use super::predicate::World;
use super::trigger::TriggerKind;
use crate::item::ItemStack;
use crate::state::advancements::Advancements;
use crate::state::advancements::progress::InventoryCriteria;
use crate::state::advancements::trigger::Data;

impl Advancements {
    /// The `inventory_changed` criteria of the set by the item they ask for.
    pub(crate) fn inventory_criteria(&self) -> &InventoryCriteria {
        self.inventory_criteria.get_or_init(|| {
            let mut all = InventoryCriteria::default();
            for (index, a) in self.iter() {
                for (c, criterion) in (0u16..).zip(&a.criteria) {
                    if criterion.trigger == TriggerKind::INVENTORY_CHANGED {
                        all.add((index, c), &criterion.conditions.data);
                    }
                }
            }
            all.by_item.sort_unstable();
            all.by_item.dedup();
            all
        })
    }
}

impl InventoryCriteria {
    /// Only a single item predicate tests the changed stack; several look at the whole
    /// inventory, none at the slot counts alone.
    fn add(&mut self, entry: (u32, u16), data: &Data) {
        let items = match data {
            Data::Inventory { items, .. } => match items.as_slice() {
                [single] => single.items(),
                _ => None,
            },
            _ => None,
        };
        match items {
            None => self.any.push(entry),
            Some(Ok(ids)) => self.by_item.extend(ids.iter().map(|&id| (id, entry))),
            Some(Err(tag)) => match self.by_tag.iter_mut().find(|(t, _)| t == tag) {
                Some((_, entries)) => entries.push(entry),
                None => self.by_tag.push((tag.to_owned(), vec![entry])),
            },
        }
    }

    /// The criteria the changed `stack` can meet, in order; the others it does not.
    pub(crate) fn possible(&self, stack: &ItemStack, world: &dyn World) -> Vec<(u32, u16)> {
        let mut out = self.any.clone();
        if stack.is_empty() {
            return out;
        }
        let from = self.by_item.partition_point(|(id, _)| *id < stack.item);
        out.extend(
            self.by_item
                .iter()
                .skip(from)
                .take_while(|(id, _)| *id == stack.item)
                .map(|(_, entry)| *entry),
        );
        if let Some(name) = ITEM.name(stack.item) {
            for (tag, entries) in &self.by_tag {
                if world.in_tag(names::registry::ITEM, tag, name) {
                    out.extend_from_slice(entries);
                }
            }
        }
        out.sort_unstable();
        out
    }
}
