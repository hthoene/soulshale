//! Entities a plugin holds whose chunk is no longer loaded. As on Paper, where they are objects
//! until the chunk leaves memory, a plugin still removes them: a hologram it takes away shortly
//! after the last player left must not be back when the chunk loads again. One that is loaded
//! again before the chunk left memory is still the same entity.
//!
//! Only entities whose removal a plugin watches (`entities.watch_removal`) are noted. Chunks with
//! such an entity that a plugin made stay in memory as long as on Paper; the others, for example
//! those with a natural mob a listener has seen, unload as usual.

use soulshale_base::ChunkPos;
use soulshale_nbt::{Budget, Compound, Tag};
use soulshale_world::entity::EntityId;

use super::Level;
use crate::hooks::codes::spawn_reason;
use crate::state::level::unloaded::Noted;

/// Ticks a chunk with an entity a plugin made and holds stays in memory after it was hidden.
/// Paper unloads the chunks of a player who left after 10 seconds.
const HELD_TICKS: u64 = 200;

/// How far around a loaded chunk Paper has chunks in memory (`ChunkLevel.RADIUS_AROUND_FULL_CHUNK`):
/// within it, a chunk with such an entity stays longer.
const NEAR_LOADED: i32 = 11;

/// Ticks between two looks at the chunks to hold near loaded ones.
const HOLD_EVERY: u64 = 40;

impl Level {
    /// Notes the watched ones of `ids`, about to leave the level with `chunk`, whose stored
    /// entities hold them.
    pub(super) fn note_unloaded(&mut self, chunk: ChunkPos, ids: &[EntityId]) {
        let hooks = &self.entities.hooks.0;
        let known = &mut self.unloaded_watched.entities;
        if hooks.is_none() && known.is_empty() {
            return;
        }
        let mut hold = false;
        for &id in ids {
            let Some(uuid) = self.entities.store.get(id).map(|e| e.uuid()) else {
                continue;
            };
            let same = known
                .get(&uuid)
                .is_some_and(|n| n.back.map_or(n.chunk == chunk, |back| back == id));
            if !same && !hooks.as_ref().is_some_and(|h| h.watches_removal(uuid)) {
                known.remove(&uuid);
                continue;
            }
            let info = self.entities.spawn_info(id);
            let held = info.is_some_and(|i| u32::from(i.reason) == spawn_reason::PLUGIN);
            hold |= held;
            let back = None;
            known.insert(uuid, Noted { chunk, held, back });
        }
        if hold {
            self.chunks.hold_unload(chunk, HELD_TICKS);
        }
    }

    /// The entities of `chunk` are in the level again.
    pub(super) fn note_returned(&mut self, chunk: ChunkPos) {
        let store = &self.entities.store;
        self.unloaded_watched.entities.retain(|&uuid, noted| {
            if noted.chunk == chunk && noted.back.is_none() {
                noted.back = store.by_uuid(uuid);
                return noted.back.is_some();
            }
            true
        });
    }

    /// Holds the chunks of noted entities a plugin made while Paper has them in memory, and
    /// forgets the entities that are gone.
    pub(super) fn hold_unloaded(&mut self) {
        if self.unloaded_watched.entities.is_empty()
            || !self.chunks.ticks().is_multiple_of(HOLD_EVERY)
        {
            return;
        }
        let (chunks, store) = (&self.chunks, &self.entities.store);
        let mut held = Vec::new();
        self.unloaded_watched.entities.retain(|&uuid, noted| {
            if let Some(back) = noted.back {
                return store.by_uuid(uuid) == Some(back);
            }
            let stored = chunks.is_loaded_full(noted.chunk);
            if stored && noted.held {
                held.push(noted.chunk);
            }
            stored
        });
        held.sort_unstable_by_key(|c| (c.x, c.z));
        held.dedup();
        for chunk in held {
            if self.chunks.is_near_loaded(chunk, NEAR_LOADED) {
                self.chunks.hold_unload(chunk, 2 * HOLD_EVERY);
            }
        }
    }

    /// The chunk whose stored entities hold the entity `uuid`, which a plugin watched and which
    /// left the level with it: only until the chunk leaves memory or its entities load again.
    pub fn unloaded_in(&self, uuid: u128) -> Option<ChunkPos> {
        let noted = self.unloaded_watched.entities.get(&uuid)?;
        let stored = noted.back.is_none()
            && self.chunks.is_loaded_full(noted.chunk)
            && !self.chunks.entities_loaded(noted.chunk)
            && self.entities.store.by_uuid(uuid).is_none();
        stored.then_some(noted.chunk)
    }

    /// Whether the entity `uuid`, which a plugin watched, is in the level again after it left
    /// with its chunk, and the chunk never left memory meanwhile: it is the same entity.
    pub fn is_back(&self, uuid: u128) -> bool {
        let noted = self.unloaded_watched.entities.get(&uuid);
        noted.is_some_and(|n| n.back.is_some() && n.back == self.entities.store.by_uuid(uuid))
    }

    /// Whether the entity is still the same one, stored in its chunk or in the level again.
    pub fn still_unloaded(&self, uuid: u128) -> bool {
        self.unloaded_in(uuid).is_some() || self.is_back(uuid)
    }

    /// `Entity.discard` by a plugin of an entity of [`Level::unloaded_in`]: it leaves its chunk's
    /// stored entities. Its passengers stay there on their own and what it held drops, as when a
    /// loaded one is removed. The plugins were told that it left the world when it unloaded; no
    /// event follows here. Whether it was there.
    pub fn remove_unloaded(&mut self, uuid: u128) -> bool {
        let Some(chunk) = self.unloaded_in(uuid) else {
            return false;
        };
        let mut rest = self.chunks.stored_entities(chunk).to_vec();
        let found = rest.iter().enumerate().find_map(|(i, record)| {
            // The UUID as an int array, wherever the record names it.
            let bytes = uuid.to_be_bytes();
            if !record.windows(bytes.len()).any(|w| w == bytes) {
                return None;
            }
            let mut input = &record[..];
            let budget = &mut Budget::record(record.len());
            match soulshale_nbt::read::read_network(&mut input, budget) {
                Ok(Some(Tag::Compound(nbt))) if holds(&nbt, uuid) => Some((i, nbt)),
                _ => None,
            }
        });
        let Some((i, nbt)) = found else {
            return false;
        };
        rest.remove(i);
        // Only this record goes through the level, the others wait as they are.
        let hooks = std::mem::take(&mut self.entities.hooks);
        let level_hooks = self.hooks.take();
        let mut loaded = Vec::new();
        let created = self.load_with_passengers(nbt, &mut loaded, true, false);
        let id = self.entities.store.by_uuid(uuid);
        let removed = match id {
            Some(id) if created.is_some() => {
                self.discard_duplicate_uuids(&loaded);
                self.entities.cut_loaded(chunk, &loaded);
                self.parked_entities.insert(chunk, rest);
                self.remove_by_plugin(id);
                self.write_entities(chunk);
                self.remove_entities(chunk);
                true
            }
            _ => {
                self.discard_loaded(&loaded);
                false
            }
        };
        self.entities.hooks = hooks;
        self.hooks = level_hooks;
        self.unloaded_watched.entities.remove(&uuid);
        removed
    }
}

/// Whether the stored entity or one of its passengers is `uuid`.
fn holds(nbt: &Compound, uuid: u128) -> bool {
    nbt.get_uuid("UUID") == Some(uuid)
        || matches!(nbt.get("Passengers"), Some(Tag::List(list))
            if list.0.iter().any(|p| matches!(p, Tag::Compound(p) if holds(p, uuid))))
}
