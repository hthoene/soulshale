//! [`InventoryCriteria`]: the `inventory_changed` criteria a changed stack can meet, and
//! [`RecipeCriteria`]: the `recipe_unlocked` criteria a recipe can meet.

use std::sync::{Arc, PoisonError};

use soulshale_base::math::java_string_hash;
use soulshale_data::names;
use soulshale_data::registry::ITEM;
use soulshale_datapack::Tags;

use super::predicate::{IdSet, World};
use super::trigger::TriggerKind;
use crate::item::ItemStack;
use crate::state::advancements::Advancements;
use crate::state::advancements::progress::{InventoryCriteria, RecipeCriteria, Tagged};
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

    /// The `recipe_unlocked` criteria of the set by the recipe they ask for.
    pub(crate) fn recipe_criteria(&self) -> &RecipeCriteria {
        self.recipe_criteria.get_or_init(|| {
            let mut all = RecipeCriteria::default();
            for (index, a) in self.iter() {
                for (c, criterion) in (0u16..).zip(&a.criteria) {
                    if criterion.trigger != TriggerKind::RECIPE_UNLOCKED {
                        continue;
                    }
                    let entry = (index, c);
                    match &criterion.conditions.data {
                        Data::Recipes {
                            recipes: IdSet::Ids(ids),
                            ..
                        } => {
                            let ids = ids.iter().map(|id| (java_string_hash(id), entry));
                            all.by_id.extend(ids);
                        }
                        _ => all.any.push(entry),
                    }
                }
            }
            all.by_id.sort_unstable();
            all.by_id.dedup();
            all.by_id.shrink_to_fit();
            all
        })
    }
}

impl RecipeCriteria {
    /// The criteria the unlocked `recipe` can meet, in order; the others it does not.
    pub(crate) fn possible(&self, recipe: &str) -> Vec<(u32, u16)> {
        let hash = java_string_hash(recipe);
        let from = self.by_id.partition_point(|(id, _)| *id < hash);
        let named = self.by_id.iter().skip(from);
        let mut out = self.any.clone();
        out.extend(
            named
                .take_while(|(id, _)| *id == hash)
                .map(|(_, entry)| *entry),
        );
        out.sort_unstable();
        out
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

    /// Calls `f` with the criteria that name a tag by the items in it, worked out once for `tags`.
    fn with_tagged(&self, tags: &Arc<Tags>, f: impl FnOnce(&[(u16, (u32, u16))])) {
        let current = |t: &Tagged| std::ptr::eq(t.tags.as_ptr(), Arc::as_ptr(tags));
        {
            let tagged = self.tagged.read().unwrap_or_else(PoisonError::into_inner);
            if current(&tagged) {
                return f(&tagged.by_item);
            }
        }
        let items = tags.get(names::registry::ITEM);
        let mut by_item = Vec::new();
        for (tag, entries) in &self.by_tag {
            let items = items.and_then(|t| t.get(tag)).into_iter().flatten();
            for item in items.filter_map(|name| ITEM.id(name)) {
                by_item.extend(entries.iter().map(|&entry| (item, entry)));
            }
        }
        by_item.sort_unstable();
        by_item.dedup();
        by_item.shrink_to_fit();
        f(&by_item);
        let mut tagged = self.tagged.write().unwrap_or_else(PoisonError::into_inner);
        *tagged = Tagged {
            tags: Arc::downgrade(tags),
            by_item,
        };
    }

    /// The criteria the changed `stack` can meet, in order; the others it does not.
    pub(crate) fn possible(&self, stack: &ItemStack, world: &dyn World) -> Vec<(u32, u16)> {
        let mut out = self.any.clone();
        if stack.is_empty() {
            return out;
        }
        out.extend(named(&self.by_item, stack.item));
        if let Some(tags) = world.tags() {
            self.with_tagged(tags, |tagged| out.extend(named(tagged, stack.item)));
        } else if let Some(name) = ITEM.name(stack.item) {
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

/// The criteria of `item` in a list sorted by item.
fn named(by_item: &[(u16, (u32, u16))], item: u16) -> impl Iterator<Item = (u32, u16)> + '_ {
    let from = by_item.partition_point(|(id, _)| *id < item);
    let rest = by_item.iter().skip(from);
    rest.take_while(move |(id, _)| *id == item)
        .map(|(_, entry)| *entry)
}
