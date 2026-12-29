//! Entity state Paper and Bukkit add to Vanilla's, which plugins set: whether a living entity
//! collides (`LivingEntity.setCollidable` and its exemptions), whether a mob is aware
//! (`Mob.setAware`: no AI), whether a fireball or primed TNT sets fire (`Explosive.setIsIncendiary`)
//! and a living entity's maximum air (`LivingEntity.setMaximumAir`), a horse's maximum temper
//! (`setMaxDomestication`), whether mobs pick an item up (`Item.setCanMobPickup`), whether an
//! armor stand ticks and moves (`setCanTick`, `setCanMove`) and a minecart's speed and motion
//! factors (`setMaxSpeed`, `setSlowWhenEmpty`, the derailed and flying velocity modifiers) and
//! whether an entity is saved with its chunk (`Entity.setPersistent`), a mob's despawning in
//! peaceful and burning in the sun (`setDespawnInPeacefulOverride`, `setShouldBurnInDay`) and
//! whether a player counts for spawning (`Player.setAffectsSpawning`).
//! Only entities a plugin changed have an entry ([`Entities::paper`]); every check is a no-op
//! in a world without any. What Paper saves is saved under its keys (`Bukkit.Aware`,
//! `Bukkit.MaxAirSupply`, `Bukkit.MaxDomestication`, `Paper.CanTickOverride`) with the other
//! keys of another server ([`Entities::foreign_data`]), so worlds go between Paper and
//! Soulshale with them; Paper keeps the rest only while the entity is loaded, and so does
//! Soulshale.

use soulshale_base::Vec3;
use soulshale_nbt::Tag;
use soulshale_world::entity::EntityId;

use crate::mob::Kind;
use crate::mob_kind::default_max_air;
use crate::plugin_state::more;
use crate::presence::{Presence, PushSide};
use crate::state::Entities;

/// Paper's saved key of [`PaperState::aware`].
pub const AWARE_KEY: &str = "Bukkit.Aware";
use crate::state::plugin_state::MAX_AIR_KEY;
/// Paper's saved key of [`PaperState::max_domestication`].
pub const MAX_DOMESTICATION_KEY: &str = "Bukkit.MaxDomestication";
/// Paper's saved key of [`PaperState::ticks`] (only once a plugin set it).
pub const CAN_TICK_KEY: &str = "Paper.CanTickOverride";

/// Paper's saved keys whose value among the foreign keys of an entity is always the live one. The
/// others are what the entity was loaded with, which may be out of date.
const LIVE_KEYS: [&str; 10] = [
    AWARE_KEY,
    MAX_AIR_KEY,
    MAX_DOMESTICATION_KEY,
    CAN_TICK_KEY,
    more::DRINK_MILK_KEY,
    more::DRINK_POTION_KEY,
    more::WANDER_KEY,
    more::SPAWNING_ENTITY_KEY,
    more::BARTER_KEY,
    more::INTEREST_KEY,
];

pub use crate::state::plugin_state::entity::{CartMods, PaperState};

/// `AbstractMinecart.getAirDrag`.
pub const CART_AIR_DRAG: f64 = 0.95_f32 as f64;

impl Default for CartMods {
    fn default() -> Self {
        CartMods {
            max_speed: None,
            slow_when_empty: true,
            derailed: Vec3::new(0.5, 0.5, 0.5),
            flying: Vec3::new(CART_AIR_DRAG, CART_AIR_DRAG, CART_AIR_DRAG),
        }
    }
}

impl Default for PaperState {
    fn default() -> Self {
        PaperState {
            collidable: true,
            unpushed: false,
            exemptions: Vec::new(),
            aware: true,
            incendiary: None,
            max_air: None,
            max_domestication: None,
            mob_pickup: true,
            ticks: true,
            moves: true,
            cart: CartMods::default(),
            no_physics: false,
            invisible: false,
            riptide: false,
            hook: crate::plugin_state::extra::HookMods::default(),
            saved: true,
            peaceful_despawn: None,
            burns_in_day: true,
            affects_spawning: true,
            friction: None,
            more: crate::plugin_state::more::PaperMore::default(),
        }
    }
}

impl Entities {
    /// Whether a player counts for spawning (Paper's `affectsSpawning`).
    #[inline]
    pub fn affects_spawning(&self, id: EntityId) -> bool {
        self.paper(id).is_none_or(|s| s.affects_spawning)
    }

    /// Paper's `frictionState` of an entity (`None`: Vanilla's friction).
    #[inline]
    pub fn friction(&self, id: EntityId) -> Option<bool> {
        self.paper(id).and_then(|s| s.friction)
    }

    /// Whether no entity has a plugin's Paper state.
    #[inline]
    pub(crate) fn paper_empty(&self) -> bool {
        self.kinds.paper.is_empty()
    }

    /// The Paper state of an entity a plugin changed.
    #[inline]
    pub fn paper(&self, id: EntityId) -> Option<&PaperState> {
        if self.paper_empty() {
            return None;
        }
        self.kinds_of(id)?.paper.get(&id)
    }

    /// `Mob.aware` (true without a plugin's change).
    #[inline]
    pub fn aware(&self, id: EntityId) -> bool {
        self.paper(id).is_none_or(|p| p.aware)
    }

    /// `getMaxAirSupply`: the plugin's maximum or `default`, the type's.
    #[inline]
    pub fn max_air(&self, id: EntityId, default: i32) -> i32 {
        self.paper(id).and_then(|p| p.max_air).unwrap_or(default)
    }

    /// A plugin's `isIncendiary` of a fireball, primed TNT or TNT minecart, `None`: Vanilla's choice.
    #[inline]
    pub fn incendiary(&self, id: EntityId) -> Option<bool> {
        self.paper(id).and_then(|p| p.incendiary)
    }

    /// `getMaxTemper` of a horse or llama of `kind`: the plugin's maximum or the type's.
    #[inline]
    pub fn max_temper(&self, id: EntityId, kind: Kind) -> i32 {
        self.paper(id)
            .and_then(|p| p.max_domestication)
            .unwrap_or_else(|| crate::mob::fam::companion::horse::max_temper(kind))
    }

    /// Whether a plugin keeps mobs from picking the item up (`canMobPickup` false).
    #[inline]
    pub fn mob_pickup_blocked(&self, id: EntityId) -> bool {
        self.paper(id).is_some_and(|p| !p.mob_pickup)
    }

    /// `Entity.persist`: whether the entity is saved with its chunk (true unless a plugin
    /// cleared it).
    #[inline]
    pub fn saved(&self, id: EntityId) -> bool {
        self.paper(id).is_none_or(|p| p.saved)
    }

    /// Whether moves change the entity's position (an armor stand's `canMove`).
    #[inline]
    pub fn moves(&self, id: EntityId) -> bool {
        self.paper(id).is_none_or(|p| p.moves)
    }

    /// A minecart's speed and motion factors a plugin changed.
    #[inline]
    pub fn cart_mods(&self, id: EntityId) -> Option<&CartMods> {
        self.paper(id).map(|p| &p.cart)
    }

    /// Keeps the entities of `ids` `id` may push and be pushed by as far as the plugins'
    /// collidable state goes (`canCollideWithBukkit` both ways).
    pub fn retain_collidable(&self, id: EntityId, ids: &mut Vec<EntityId>) {
        if self.kinds.paper.is_empty() {
            return;
        }
        let uuid = |e: EntityId| self.store.get(e).map_or(0, |e| e.uuid());
        let own = self.paper(id);
        if own.is_some_and(|p| !p.collidable || p.unpushed) {
            ids.clear();
            return;
        }
        let me = uuid(id);
        ids.retain(|&o| {
            let other = self.paper(o);
            !(other.is_some_and(|p| !p.collidable || p.unpushed || p.exemptions.contains(&me))
                || own.is_some_and(|p| p.exemptions.contains(&uuid(o))))
        });
    }

    /// Takes over what plugins said last about pushing the player `id`, whose `presence` it is.
    pub fn read_pushing(&mut self, id: EntityId, presence: &Presence) {
        let unpushed = !presence.pushed(PushSide::Server);
        if unpushed != self.paper(id).is_some_and(|p| p.unpushed) {
            self.change_paper(id, |p| p.unpushed = unpushed);
        }
    }

    /// Changes the Paper state of a living entity, fireball or TNT (`false` when it is gone);
    /// an entry back at the defaults goes.
    pub fn change_paper(&mut self, id: EntityId, change: impl FnOnce(&mut PaperState)) -> bool {
        let Some(kinds) = self.kinds_of_mut(id) else {
            return false;
        };
        let state = kinds.paper.get_or_insert_with(id, PaperState::default);
        change(state);
        if *state == PaperState::default() {
            kinds.paper.remove(&id);
        }
        true
    }

    /// Sets `Mob.aware` and Paper's saved key of it.
    pub fn set_aware(&mut self, id: EntityId, aware: bool) -> bool {
        if !self.change_paper(id, |p| p.aware = aware) {
            return false;
        }
        self.set_foreign_key(id, AWARE_KEY, Some(Tag::Byte(i8::from(aware))));
        true
    }

    /// Sets the maximum air (the type's maximum: none of its own) and Paper's saved key of it,
    /// which Paper writes only when it differs from the type's.
    pub fn set_max_air(&mut self, id: EntityId, max: i32) -> bool {
        let Some(kind) = self.store.get(id).map(|e| e.kind()) else {
            return false;
        };
        let own = (max != default_max_air(kind)).then_some(max);
        self.change_paper(id, |p| p.max_air = own);
        self.set_foreign_key(id, MAX_AIR_KEY, own.map(Tag::Int));
        true
    }

    /// Sets a horse's maximum temper (the type's: none of its own) and Paper's saved key.
    pub fn set_max_domestication(&mut self, id: EntityId, max: i32) -> bool {
        let Some(kind) = self.mob(id).map(|m| m.kind) else {
            return false;
        };
        let own = (max != crate::mob::fam::companion::horse::max_temper(kind)).then_some(max);
        self.change_paper(id, |p| p.max_domestication = own);
        self.set_foreign_key(id, MAX_DOMESTICATION_KEY, own.map(Tag::Int));
        true
    }

    /// Sets whether an armor stand ticks and Paper's saved key of it.
    pub fn set_stand_ticks(&mut self, id: EntityId, ticks: bool) -> bool {
        if !self.change_paper(id, |p| p.ticks = ticks) {
            return false;
        }
        self.set_foreign_key(id, CAN_TICK_KEY, Some(Tag::Byte(i8::from(ticks))));
        true
    }

    /// Sets one of the keys of another server an entity keeps ([`Self::foreign_data`]).
    pub fn set_foreign_key(&mut self, id: EntityId, key: &str, value: Option<Tag>) {
        let mut foreign = self.foreign_data(id).cloned().unwrap_or_default();
        match value {
            Some(v) => foreign.insert(key, v),
            None => {
                foreign.remove(key);
            }
        }
        self.set_foreign_data(id, foreign);
    }

    /// Adds Paper's saved keys of the live state of an entity to its data
    /// (`Entity.saveWithoutId`). Paper writes `Bukkit.Aware` for every mob and
    /// `Bukkit.MaxDomestication` for every horse; without plugins the data stays Vanilla's.
    pub(crate) fn save_live_keys(&self, id: EntityId, out: &mut soulshale_nbt::Compound) {
        if self.has_hooks()
            && let Some(m) = self.mob(id)
        {
            out.insert(AWARE_KEY, self.aware(id));
            if m.kind.is_abstract_horse() {
                out.insert(MAX_DOMESTICATION_KEY, self.max_temper(id, m.kind));
            }
        }
        if let Some(foreign) = self.foreign_data(id) {
            out.insert_all(&foreign.filtered(|key, _| LIVE_KEYS.contains(&key)));
        }
    }

    /// Takes the keys of [`Self::save_live_keys`] from data loaded onto a live entity
    /// (`/data`, `/summon`): one that is not given goes back to its default, as on Paper.
    pub fn load_live_keys(&mut self, id: EntityId, data: &soulshale_nbt::Compound) {
        for (key, list) in [
            (more::BARTER_KEY, more::PiglinItems::Barter),
            (more::INTEREST_KEY, more::PiglinItems::Interest),
        ] {
            if data.get(key).is_none() {
                self.set_piglin_items(id, list, Vec::new());
            }
        }
        let given = data.filtered(|key, _| LIVE_KEYS.contains(&key));
        let old = self.foreign_data(id);
        if old.map_or(given.is_empty(), |old| {
            LIVE_KEYS.iter().all(|key| old.get(key) == given.get(key))
        }) {
            return;
        }
        let mut foreign = old.map_or_else(soulshale_nbt::Compound::new, |old| {
            old.filtered(|key, _| !LIVE_KEYS.contains(&key))
        });
        foreign.insert_all(&given);
        // Also when no key is left, which loads nothing by itself.
        self.load_paper(id, &foreign);
        self.set_foreign_data(id, foreign);
    }

    /// Takes Paper's saved state from the keys of another server an entity was loaded with.
    pub(crate) fn load_paper(&mut self, id: EntityId, foreign: &soulshale_nbt::Compound) {
        let aware = foreign.get_bool_or(AWARE_KEY, true);
        let max_air = match foreign.get(MAX_AIR_KEY) {
            Some(Tag::Int(v)) => Some(*v),
            _ => None,
        };
        let kind = self.mob(id).map(|m| m.kind);
        let max_domestication = match (foreign.get(MAX_DOMESTICATION_KEY), kind) {
            (Some(Tag::Int(v)), Some(k))
                if *v != crate::mob::fam::companion::horse::max_temper(k) =>
            {
                Some(*v)
            }
            _ => None,
        };
        let ticks = foreign.get_bool_or(CAN_TICK_KEY, true);
        self.load_piglin_items(id, foreign);
        let more = crate::plugin_state::more::PaperMore::load(foreign);
        if aware
            && max_air.is_none()
            && max_domestication.is_none()
            && ticks
            && self.paper(id).is_none()
            && more == crate::plugin_state::more::PaperMore::default()
        {
            return;
        }
        self.change_paper(id, |p| {
            p.aware = aware;
            p.max_air = max_air;
            p.max_domestication = max_domestication;
            p.ticks = ticks;
            // The rest is not saved.
            p.more = crate::plugin_state::more::PaperMore {
                wither_portals: p.more.wither_portals,
                bee_rolling: p.more.bee_rolling,
                falling_expire: p.more.falling_expire,
                ..more
            };
        });
    }
}

#[cfg(test)]
mod tests;
