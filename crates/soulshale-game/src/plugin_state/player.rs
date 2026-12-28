//! What plugins set on a player that belongs to its entity in a world: it goes along when the
//! player changes worlds or respawns, as on Paper, whose player stays the same object. What Paper
//! saves of it is saved with the player's data, and only that comes back from a reconfiguration
//! or another login, which make a new player on Paper too.

use soulshale_nbt::{Compound, Tag};
use soulshale_world::entity::{EntityFlags, EntityId};

use super::entity::PaperState;
use crate::state::Entities;

/// The flags only plugins set on a player, and their saved keys (Vanilla's and Paper's).
const FLAGS: [(Option<&str>, EntityFlags); 6] = [
    (Some("NoGravity"), EntityFlags::NO_GRAVITY),
    (Some("Glowing"), EntityFlags::GLOWING_TAG),
    (Some("CustomNameVisible"), EntityFlags::NAME_VISIBLE),
    (Some("HasVisualFire"), EntityFlags::VISUAL_FIRE),
    (Some("Paper.FreezeLock"), EntityFlags::FREEZE_LOCKED),
    (None, EntityFlags::POSE_FIXED),
];

/// What clients see of the marks, the effects and the game mode together.
const SHOWN: [EntityFlags; 2] = [EntityFlags::GLOWING, EntityFlags::INVISIBLE];

const VISIBLE_KEY: &str = "Bukkit.visibleByDefault";
const INVISIBLE_KEY: &str = "Bukkit.invisible";
const FRICTION_KEY: &str = "Paper.FrictionState";

/// The keys [`Entities::save_plugin_marks`] writes only when they say something.
pub const MARK_KEYS: [&str; 8] = [
    "NoGravity",
    "Glowing",
    "CustomNameVisible",
    "HasVisualFire",
    "Paper.FreezeLock",
    VISIBLE_KEY,
    INVISIBLE_KEY,
    FRICTION_KEY,
];

/// What plugins set on a player, on its way from one world into the next, with what its effects
/// show.
#[derive(Clone, Debug)]
pub struct PluginMarks {
    paper: Option<PaperState>,
    flags: EntityFlags,
}

impl PluginMarks {
    /// Whether a plugin locked the ticks the player froze (Paper's `lockFreezeTicks`).
    pub fn freeze_locked(&self) -> bool {
        self.flags.contains(EntityFlags::FREEZE_LOCKED)
    }

    /// Without what the player's effects and game mode show: they start over.
    #[must_use]
    pub fn without_effects(mut self) -> PluginMarks {
        let glowing = self.flags.contains(EntityFlags::GLOWING_TAG);
        let invisible = self.paper.as_ref().is_some_and(|p| p.invisible);
        self.flags.set(EntityFlags::GLOWING, glowing);
        self.flags.set(EntityFlags::INVISIBLE, invisible);
        self
    }
}

/// Whether the player of this data is hidden by default (`Entity.setVisibleByDefault(false)`).
pub fn saved_hidden(data: &Compound) -> bool {
    !data.get_bool_or(VISIBLE_KEY, true)
}

impl Entities {
    /// What plugins set on the player `id`.
    pub fn plugin_marks(&self, id: EntityId) -> PluginMarks {
        let set = (self.store.get(id)).map_or(EntityFlags::EMPTY, |e| e.flags());
        let mut flags = EntityFlags::EMPTY;
        for flag in FLAGS.iter().map(|f| f.1).chain(SHOWN) {
            flags.set(flag, set.contains(flag));
        }
        PluginMarks {
            paper: self.paper(id).cloned(),
            flags,
        }
    }

    /// Gives the player `id` what plugins had set on it.
    pub fn set_plugin_marks(&mut self, id: EntityId, marks: PluginMarks) {
        if marks.paper.is_some() || self.paper(id).is_some() {
            self.change_paper(id, |p| *p = marks.paper.unwrap_or_default());
        }
        let Some(mut e) = self.store.get_mut(id) else {
            return;
        };
        for flag in FLAGS.iter().map(|f| f.1).chain(SHOWN) {
            e.set_flags(flag, marks.flags.contains(flag));
        }
        e.mark_data_dirty();
    }

    /// Writes what Paper saves of the player `id` with its data.
    pub fn save_plugin_marks(&self, id: EntityId, out: &mut Compound) {
        let Some(flags) = self.store.get(id).map(|e| e.flags()) else {
            return;
        };
        for (key, flag) in FLAGS {
            if let Some(key) = key.filter(|_| flags.contains(flag)) {
                out.insert(key, true);
            }
        }
        if flags.contains(EntityFlags::HIDDEN_BY_DEFAULT) {
            out.insert(VISIBLE_KEY, false);
        }
        let Some(paper) = self.paper(id) else {
            return;
        };
        if paper.invisible {
            out.insert(INVISIBLE_KEY, true);
        }
        if let Some(friction) = paper.friction {
            let name = if friction { "TRUE" } else { "FALSE" };
            out.insert(FRICTION_KEY, Tag::String(name.to_owned()));
        }
    }

    /// Takes what [`Self::save_plugin_marks`] wrote over to the player `id`; what Paper does not
    /// save stays as it is. The default visibility is the connection's ([`saved_hidden`]).
    pub fn load_plugin_marks(&mut self, id: EntityId, data: &Compound) {
        let mut marks = self.plugin_marks(id);
        for (key, flag) in FLAGS {
            if let Some(key) = key {
                marks.flags.set(flag, data.get_bool_or(key, false));
            }
        }
        let mut paper = marks.paper.take().unwrap_or_default();
        paper.invisible = data.get_bool_or(INVISIBLE_KEY, false);
        paper.friction = match data.get(FRICTION_KEY).and_then(Tag::as_str) {
            Some("TRUE") => Some(true),
            Some("FALSE") => Some(false),
            _ => None,
        };
        marks.paper = Some(paper).filter(|p| *p != PaperState::default());
        // The loaded effects add theirs when they are looked at next.
        self.set_plugin_marks(id, marks.without_effects());
    }
}
