//! The state only few entities have, in side tables: tags, plugins' data, the keys of another
//! server, rare NBT state, and why and where an entity was added.

use soulshale_nbt::{Compound, Tag};
use soulshale_world::entity::EntityId;

use super::{Entities, EntityExtra, java_hash_set_order};
use crate::state::plugin_state::extra::SpawnInfo;
use crate::state::plugin_state::{ORIGIN_KEY, load_origin, save_origin};

/// Paper's saved key of [`SpawnInfo::reason`] (a Bukkit `SpawnReason` name).
pub const SPAWN_REASON_KEY: &str = "Paper.SpawnReason";

/// The Bukkit names of the spawn reasons, by `spawn_reason` id (as the Bukkit layer maps them).
const REASON_NAMES: [&str; 21] = [
    "DEFAULT",
    "NATURAL",
    "CHUNK_GEN",
    "SPAWNER",
    "DEFAULT",
    "BREEDING",
    "DEFAULT",
    "JOCKEY",
    "RAID",
    "DEFAULT",
    "REINFORCEMENTS",
    "TRAP",
    "BUCKET",
    "SPAWNER_EGG",
    "COMMAND",
    "DISPENSE_EGG",
    "PATROL",
    "TRIAL_SPAWNER",
    "DEFAULT",
    "CUSTOM",
    "SHOULDER_ENTITY",
];

/// The Bukkit name of a spawn reason.
pub fn reason_name(reason: u8) -> &'static str {
    REASON_NAMES
        .get(usize::from(reason))
        .copied()
        .unwrap_or("DEFAULT")
}

/// The spawn reason of a Bukkit name that maps back to one id (`None` for the others, which
/// stay with the entity's foreign keys as they are).
fn reason_of(name: &str) -> Option<u8> {
    let i = REASON_NAMES.iter().position(|n| *n == name)?;
    let unique = REASON_NAMES.iter().filter(|n| **n == name).count() == 1;
    (unique || name == "DEFAULT")
        .then(|| u8::try_from(i).ok())
        .flatten()
}

impl Entities {
    /// The tags of an entity (`entityTags`).
    pub fn tags_of(&self, id: EntityId) -> &[String] {
        self.kinds_of(id)
            .and_then(|p| p.tags.get(&id))
            .map_or(&[], Vec::as_slice)
    }

    /// The `Tags` list of an entity's data (`List.copyOf(tags)` of Vanilla's `HashSet`):
    /// `None` without tags.
    pub fn tags_nbt(&self, id: EntityId) -> Option<Tag> {
        let tags = self.tags_of(id);
        if tags.is_empty() {
            return None;
        }
        Some(Tag::List(soulshale_nbt::List(
            java_hash_set_order(tags)
                .into_iter()
                .map(|t| Tag::String(t.clone()))
                .collect(),
        )))
    }

    /// Replaces the tags of an entity.
    pub fn set_tags(&mut self, id: EntityId, tags: Vec<String>) {
        let Some(kinds) = self.kinds_of_mut(id) else {
            return;
        };
        if tags.is_empty() {
            kinds.tags.remove(&id);
        } else {
            kinds.tags.insert(id, tags);
        }
        self.tags_changed(id);
    }

    /// The commands of the other worlds see a player's tags in its presence.
    fn tags_changed(&self, id: EntityId) {
        if let Some(player) = self.player(id) {
            player.connection.presence.set_tags(self.tags_of(id));
        }
    }

    /// The plugins' persistent data of an entity (`BukkitValues`), if it has any.
    #[inline]
    pub fn persistent_data(&self, id: EntityId) -> Option<&Compound> {
        self.kinds_of(id)?
            .persistent
            .get(&id)
            .filter(|d| !d.is_empty())
    }

    /// The plugins' persistent data of a live entity, for changing (created empty).
    #[inline]
    pub fn persistent_data_mut(&mut self, id: EntityId) -> Option<&mut Compound> {
        Some(
            self.kinds_of_mut(id)?
                .persistent
                .get_or_insert_with(id, Default::default),
        )
    }

    /// `Entity.customData` of an entity (NBT `data`), if it has any.
    #[inline]
    pub fn custom_data(&self, id: EntityId) -> Option<&Compound> {
        self.extra(id).and_then(|x| x.data.as_ref())
    }

    /// Replaces `Entity.customData` of an entity (loading, `custom_data` of the item it was
    /// made from).
    pub fn set_custom_data(&mut self, id: EntityId, data: Option<Compound>) {
        let mut extra = self.extra(id).cloned().unwrap_or_default();
        extra.data = data.filter(|d| !d.is_empty());
        self.set_extra(id, extra);
    }

    /// Replaces the plugins' persistent data of an entity (loading, travelling).
    pub fn set_persistent_data(&mut self, id: EntityId, data: Option<Compound>) {
        let Some(kinds) = self.kinds_of_mut(id) else {
            return;
        };
        match data.filter(|d| !d.is_empty()) {
            Some(data) => {
                kinds.persistent.insert(id, data);
            }
            None => {
                kinds.persistent.remove(&id);
            }
        }
    }

    /// Lend only this entity's plugin data while handlers read the rest of the world.
    pub(crate) fn take_spawn_data(&mut self, id: EntityId) -> Compound {
        self.kinds.persistent.remove(&id).unwrap_or_default()
    }

    /// The keys of another server ([`foreign_entity_key`]) an entity was loaded with.
    #[inline]
    pub fn foreign_data(&self, id: EntityId) -> Option<&Compound> {
        self.kinds_of(id)?.foreign.get(&id)
    }

    /// The rare NBT state of an entity.
    #[inline]
    pub fn extra(&self, id: EntityId) -> Option<&EntityExtra> {
        self.kinds_of(id)?.extras.get(&id)
    }

    /// The rare NBT state of an entity, mutably.
    #[inline]
    pub fn extra_mut(&mut self, id: EntityId) -> Option<&mut EntityExtra> {
        self.kinds_of_mut(id)?.extras.get_mut(&id)
    }

    /// Replaces the rare NBT state of an entity.
    pub fn set_extra(&mut self, id: EntityId, extra: EntityExtra) {
        let Some(kinds) = self.kinds_of_mut(id) else {
            return;
        };
        if extra == EntityExtra::default() {
            kinds.extras.remove(&id);
        } else {
            kinds.extras.insert(id, extra);
        }
    }

    /// `addTag`: false when the entity has it or already has 1024 tags.
    pub fn add_tag(&mut self, id: EntityId, tag: &str) -> bool {
        let Some(kinds) = self.kinds_of_mut(id) else {
            return false;
        };
        let tags = kinds.tags.get_or_insert_with(id, Vec::new);
        if tags.len() >= 1024 || tags.iter().any(|t| t == tag) {
            return false;
        }
        tags.push(tag.to_owned());
        self.tags_changed(id);
        true
    }

    /// `removeTag`.
    pub fn remove_tag(&mut self, id: EntityId, tag: &str) -> bool {
        let Some(kinds) = self.kinds_of_mut(id) else {
            return false;
        };
        let Some(tags) = kinds.tags.get_mut(&id) else {
            return false;
        };
        let before = tags.len();
        tags.retain(|t| t != tag);
        let removed = tags.len() != before;
        if tags.is_empty() {
            kinds.tags.remove(&id);
        }
        if removed {
            self.tags_changed(id);
        }
        removed
    }

    /// Why and where an entity was added, when known.
    pub fn spawn_info(&self, id: EntityId) -> Option<SpawnInfo> {
        if self.kinds.spawn_info.is_empty() {
            return None;
        }
        self.kinds_of(id)?.spawn_info.get(&id).copied()
    }

    /// A mob's `invulnerableDuration`: Vanilla's 20 unless a plugin changed it.
    pub fn max_damage_cooldown_of(&self, id: EntityId) -> i32 {
        self.kinds_of(id)
            .filter(|p| !p.max_damage_cooldown.is_empty())
            .and_then(|p| p.max_damage_cooldown.get(&id).copied())
            .unwrap_or(20)
    }

    /// Records why and where `id` was added while plugins are loaded (Paper's spawn reason and
    /// origin); no-op without plugins.
    pub(crate) fn record_spawn(&mut self, id: EntityId, reason: u32) {
        if !self.has_hooks() {
            return;
        }
        let Some(e) = self.store.get(id) else {
            return;
        };
        if e.kind() == soulshale_data::entity::ids::PLAYER {
            return;
        }
        let origin = Some(e.pos());
        let reason = u8::try_from(reason).unwrap_or(0);
        if let Some(kinds) = self.kinds_of_mut(id) {
            kinds.spawn_info.insert(id, SpawnInfo { reason, origin });
        }
    }

    /// Writes Paper's keys of the spawn info of `id` to its saved data.
    pub(crate) fn save_spawn_info(&self, id: EntityId, out: &mut Compound) {
        let Some(info) = self.spawn_info(id) else {
            return;
        };
        out.insert(
            SPAWN_REASON_KEY,
            Tag::String(reason_name(info.reason).into()),
        );
        save_origin(info.origin, out);
    }

    /// Takes Paper's spawn keys out of the foreign keys an entity was loaded with (those whose
    /// reason maps to one of ours; the others stay as they are).
    pub(crate) fn load_spawn_info(&mut self, id: EntityId, foreign: &mut Compound) {
        let reason = match foreign.get(SPAWN_REASON_KEY) {
            Some(Tag::String(name)) => reason_of(name),
            _ => None,
        };
        let Some(reason) = reason else {
            return;
        };
        let origin = load_origin(foreign);
        foreign.remove(SPAWN_REASON_KEY);
        if origin.is_some() {
            foreign.remove(ORIGIN_KEY);
        }
        if let Some(kinds) = self.kinds_of_mut(id) {
            kinds.spawn_info.insert(id, SpawnInfo { reason, origin });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_names_round_trip() {
        for id in 0..20u8 {
            let name = reason_name(id);
            match reason_of(name) {
                Some(back) if name != "DEFAULT" => assert_eq!(back, id),
                Some(back) => assert_eq!(back, 0),
                None => panic!("{name} does not map back"),
            }
        }
        assert_eq!(reason_of("INFECTION"), None);
    }
}
