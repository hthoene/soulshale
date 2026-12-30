//! The removal of an entity that is destroyed (`Entity.setRemoved` with a `KILLED` or
//! `DISCARDED` reason): what plugins see of it, then the entity goes.

use soulshale_data::entity::ids;
use soulshale_world::entity::{EntityId, EntityStore, Removed};

use crate::actions::{
    EffectActions, FishingActions, Game, MinecartActions, MobActions, RidingActions,
};
use crate::mob_kind::is_mob_kind;
use crate::state::entities::RemovedMob;
use crate::state::survival::player::Survival;
use crate::state::{Entities, PlayerData};

/// How long [`Entities::departed_uuid`] knows a player that left: longer than the slowest
/// boss bar player update (once a second).
const DEPARTED_TICKS: i64 = 100;

impl Entities {
    /// Removes an entity of any kind together with its kind data: it is destroyed (killed or
    /// discarded, [`Entities::take_destroyed`]).
    pub fn despawn(&mut self, id: EntityId) -> Option<Removed> {
        self.despawn_for(id, crate::gameplay_actions::remove_cause::DISCARD)
    }

    /// [`Entities::despawn`] for `cause` (`remove_cause`: picked up, died), as plugins see it.
    pub fn despawn_for(&mut self, id: EntityId, cause: u32) -> Option<Removed> {
        self.despawn_in(None, id, cause)
    }

    fn record_removal(&mut self, level: Option<&crate::state::Level>, id: EntityId, cause: u32) {
        self.note_gone(id);
        if let Some(e) = self.store.get(id)
            && e.kind() != ids::PLAYER
        {
            self.destroyed.push(e.uuid());
        }
        crate::gameplay_actions::removed_from_world(level, self, id, cause);
    }

    /// Holds the entity `id` for a plugin event about it (the item a player picks up): a
    /// handler that removes it takes it out of the world, but its row and data stay readable
    /// until [`Self::release_held`], as Paper's removed entity keeps its fields.
    pub fn hold(&mut self, id: EntityId) {
        self.ticking_mob = Some(id);
    }

    /// Ends [`Self::hold`] of `id`: whether a handler removed it; then it is taken out now.
    pub fn release_held(&mut self, id: EntityId) -> bool {
        self.ticking_mob = None;
        let removed = self.store.detached(id);
        if removed {
            self.take_out(id);
        }
        removed
    }

    pub(crate) fn with_ticking_mob(&mut self, id: EntityId, tick: impl FnOnce(&mut Self)) {
        self.ticking_mob = Some(id);
        tick(self);
        self.ticking_mob = None;
        if self.store.detached(id) {
            self.take_out(id);
        }
    }

    /// [`Entities::despawn`] of an entity whose spawn a plugin cancelled: it never was in the
    /// world, so plugins see no removal (as on Paper).
    pub fn despawn_unspawned(&mut self, id: EntityId) -> Option<Removed> {
        if let Some(e) = self.store.get(id)
            && e.kind() != ids::PLAYER
        {
            self.destroyed.push(e.uuid());
        }
        self.leaving(id, false);
        self.take_out(id)
    }

    /// [`Entities::despawn`] of a mob marked removed after its tick: killed (after the death
    /// animation) at no health, else for what removed it ([`crate::state::MobData::remove_for`]).
    pub fn despawn_removed_mob(
        &mut self,
        level: Option<&crate::state::Level>,
        id: EntityId,
    ) -> Option<Removed> {
        let dead = self.mob(id).is_some_and(|m| m.health <= 0.0 || m.killed);
        let cause = if dead {
            crate::gameplay_actions::remove_cause::DEATH
        } else {
            self.mob(id)
                .map_or(crate::gameplay_actions::remove_cause::DISCARD, |m| {
                    u32::from(m.removed_for)
                })
        };
        self.despawn_in(level, id, cause)
    }

    /// [`Entities::despawn`] of an entity that unloads into its chunk: it keeps its scores.
    pub fn despawn_kept(
        &mut self,
        level: Option<&crate::state::Level>,
        id: EntityId,
    ) -> Option<Removed> {
        self.note_gone(id);
        crate::gameplay_actions::removed_from_world(
            level,
            self,
            id,
            crate::gameplay_actions::remove_cause::UNLOAD,
        );
        self.take_out(id)
    }

    /// [`Entities::despawn_kept`] of an entity that moves to another world.
    pub fn despawn_moved(
        &mut self,
        level: Option<&crate::state::Level>,
        id: EntityId,
    ) -> Option<Removed> {
        self.note_gone(id);
        crate::gameplay_actions::moved_from_world(level, self, id);
        self.take_out(id)
    }

    /// Keeps where a player or mob was for the brains and goals that remember it. A player that
    /// goes on in another world (`elsewhere`) is no longer in this one, as `Entity.level` tells.
    fn remember_removed(&mut self, id: EntityId, elsewhere: bool) {
        let Some(e) = self.store.get(id) else {
            return;
        };
        let (kind, pos) = (e.kind(), e.pos());
        if kind != ids::PLAYER && !is_mob_kind(kind) {
            return;
        }
        let (dead, eye) = match self.mob(id) {
            Some(m) => (m.health <= 0.0 || m.killed, Game::eye_height(m)),
            None => (
                self.player(id).is_none_or(|p| p.survival.health <= 0.0),
                crate::player_size::player_eye_height(self, id),
            ),
        };
        let gone = RemovedMob {
            kind,
            pos,
            eye_y: pos.y + eye,
            alive: !dead && !elsewhere,
            at: self.game_time,
        };
        self.removed_mobs.insert(id, gone);
    }

    fn take_out(&mut self, id: EntityId) -> Option<Removed> {
        if !self.npcs.is_empty()
            && let Some(npc) = self.npcs.remove(&id)
            && npc.player.is_some()
            && let Some(e) = self.store.get(id)
        {
            self.npcs_gone.push(e.uuid());
        }
        self.unlink(id);
        self.wanted_item_leaves(id);
        self.remember_removed(id, false);
        let removed = self.store.despawn(id)?;
        self.leaving(id, true);
        self.kinds.forget(id);
        if !self.plugin_goals.is_empty() {
            // Dropping them frees the plugins' data.
            self.plugin_goals.remove_mob(id);
        }
        if self.by_network_id.get(&removed.network_id.0) == Some(&id) {
            self.by_network_id.remove(&removed.network_id.0);
            if removed.kind == ids::ENDER_DRAGON {
                for i in 1..=8 {
                    self.by_network_id
                        .remove(&removed.network_id.0.wrapping_add(i));
                }
            }
        }
        let moved = self.kinds.remove_kind_row(removed.kind, removed.kind_row);
        if let Some(moved) = moved {
            self.store.set_kind_row(moved, removed.kind_row);
        }
        Some(removed)
    }

    /// Removes a player entity and returns its player data (respawn moves it to a new entity).
    pub fn despawn_player(&mut self, id: EntityId) -> Option<(Removed, PlayerData)> {
        let entity = self.store.get(id)?;
        if entity.kind() != ids::PLAYER {
            return None;
        }
        let uuid = entity.uuid();
        // A quick return can resolve the old hook's owner by UUID before its next tick.
        Game::drop_player_bobber(self, id);
        self.unlink(id);
        self.remember_removed(id, true);
        let removed = self.store.despawn(id)?;
        self.leaving(id, true);
        self.kinds.forget_player(id);
        if self.by_network_id.get(&removed.network_id.0) == Some(&id) {
            self.by_network_id.remove(&removed.network_id.0);
        }
        if self.players_by_uuid.get(&uuid) == Some(&id) {
            self.players_by_uuid.remove(&uuid);
        }
        let now = self.game_time;
        self.departed
            .retain(|_, &mut (_, left)| now.wrapping_sub(left) < DEPARTED_TICKS);
        self.departed.insert(id, (uuid, now));
        let (mut data, moved) = self.kinds.players.swap_remove(removed.kind_row)?;
        if let Some(moved) = moved {
            self.store.set_kind_row(moved, removed.kind_row);
        }
        forget_world(&mut data.survival, &self.store);
        Some((removed, data))
    }

    /// Drops the riding and leash links of a removed entity (`ejectPassengers`,
    /// `removeVehicle`, `dropLeash`); clients learn it from the removal itself.
    fn unlink(&mut self, id: EntityId) {
        self.set_shown_passengers(id, &[]);
        if self.riding_is_empty() && !self.any_leashes() {
            return;
        }
        self.remove_passenger(id);
        let passengers: Vec<EntityId> = self.passengers_of(id).to_vec();
        for p in passengers {
            self.remove_passenger(p);
            Game::passenger_removed(self, p);
        }
        self.remove_leash(id);
    }

    /// The brains that remember the item entity `item` keep its position now that it leaves.
    fn wanted_item_leaves(&mut self, item: EntityId) {
        if self.kinds.wanted_items.is_empty() {
            return;
        }
        let Some(mobs) = self.kinds.wanted_items.remove(&item) else {
            return;
        };
        let Some(pos) = self.store.get(item).map(|e| e.pos()) else {
            return;
        };
        for mob in mobs {
            if let Some(brain) = self.mob_mut(mob).and_then(|m| m.brain.as_deref_mut()) {
                Game::item_left(brain, item, pos);
            }
        }
    }

    /// [`Entities::despawn_for`] where the `level` these entities are lent out of is at hand:
    /// the exit events of the entity and its passengers read its blocks.
    pub fn despawn_in(
        &mut self,
        level: Option<&crate::state::Level>,
        id: EntityId,
        cause: u32,
    ) -> Option<Removed> {
        if self.store.detached(id) {
            return None;
        }
        self.set_removed(level, id, cause);
        self.take_out(id)
    }

    /// `Entity.setRemoved` up to the removal itself: the removal event, then the exit events of
    /// the entity and its passengers. A handler of those that removes the entity again takes it
    /// out at once; that second removal is recorded no second time.
    fn set_removed(&mut self, level: Option<&crate::state::Level>, id: EntityId, cause: u32) {
        self.end_effects(level, id);
        if self.store.detached(id) || !self.store.contains(id) {
            return;
        }
        if self.removing.contains(&id) {
            if let Some(e) = self.store.get(id) {
                let (uuid, kind) = (e.uuid(), e.kind().name());
                crate::gameplay_actions::removed_again(level, self, uuid, kind, cause);
            }
            Game::leave_removed(self, level, id);
            return;
        }
        self.record_removal(level, id, cause);
        self.note_remains(id, !self.leaves_nothing(id, cause));
        if self.vehicle_of(id).is_none() && self.passengers_of(id).is_empty() {
            return;
        }
        self.removing.push(id);
        Game::leave_removed(self, level, id);
        self.removing.retain(|&r| r != id);
    }

    /// `triggerOnDeathMobEffects` of a mob that is removed alive: its effects end first, each
    /// with Bukkit's `EntityPotionEffectEvent` (`CLEARED`, `DEATH`) where a plugin listens; one
    /// whose event is cancelled ends too. A handler may remove the mob.
    fn end_effects(&mut self, level: Option<&crate::state::Level>, id: EntityId) {
        if self.mob(id).is_none_or(|m| m.effects.is_empty()) || self.ending_effects.contains(&id) {
            return;
        }
        if self
            .hooks_for(crate::hooks::EventKind::EntityPotionEffect)
            .is_some()
        {
            self.ending_effects.push(id);
            Game::clear_removed(level, self, id);
            self.ending_effects.retain(|&e| e != id);
        }
        if let Some(mob) = self.mob_mut(id) {
            mob.effects.take_all();
        }
    }

    /// Whether nothing of an entity removed for `cause` goes anywhere: it hit something or exploded,
    /// or a plugin removed it. A projectile becomes an item only when it is picked up
    /// (`PICKUP`); one that drops itself notes it before ([`Entities::note_remains`]).
    fn leaves_nothing(&self, id: EntityId, cause: u32) -> bool {
        use crate::gameplay_actions::remove_cause::{
            DESPAWN, DISCARD, EXPLODE, HIT, OUT_OF_WORLD, PLUGIN,
        };
        matches!(cause, HIT | EXPLODE | PLUGIN)
            || matches!(cause, DISCARD | DESPAWN | OUT_OF_WORLD) && self.is_projectile(id)
    }

    /// `setRemoved(UNLOADED_WITH_PLAYER)` of the vehicle `stack` saved with its player, what rides
    /// an entity before it: each one's removal event, then the exit events of its passengers.
    pub(crate) fn unload_with_player(&mut self, level: &crate::state::Level, stack: &[EntityId]) {
        for &id in stack {
            // A handler may have removed it.
            if !self.store.contains(id) || self.store.detached(id) {
                continue;
            }
            self.note_gone(id);
            let cause = crate::gameplay_actions::remove_cause::PLAYER_QUIT;
            crate::gameplay_actions::removed_from_world(level, self, id, cause);
            self.removing.push(id);
            Game::eject_from_removed(self, Some(level), id, false);
        }
        for &id in stack {
            self.removing.retain(|&r| r != id);
            self.take_out(id);
        }
    }

    /// Discard a non-player immediately. The ticking mob's (or held entity's, [`Self::hold`])
    /// accessors require its row until the current call unwinds, even after it has left the
    /// world.
    pub fn remove_by_plugin(&mut self, id: EntityId) -> bool {
        self.remove_by_plugin_in(None, id)
    }

    /// [`Entities::remove_by_plugin`] where the `level` these entities are lent out of is at
    /// hand, as in an event that lends them ([`Entities::despawn_in`]).
    pub fn remove_by_plugin_in(
        &mut self,
        level: Option<&crate::state::Level>,
        id: EntityId,
    ) -> bool {
        if self.store.detached(id) || self.store.loc(id).is_none_or(|loc| loc.kind == ids::PLAYER) {
            return false;
        }
        let cause = crate::gameplay_actions::remove_cause::PLUGIN;
        Game::spill_contents(self, id);
        if self.ticking_mob != Some(id) {
            self.despawn_in(level, id, cause);
            return true;
        }
        if let Some(mob) = self.mob_mut(id) {
            mob.removed = true;
        }
        self.set_removed(level, id, cause);
        if self.store.detached(id) {
            return true;
        }
        self.unlink(id);
        self.store.detach_ticking_mob(id);
        true
    }
}

/// The player leaves its world ([`crate::state::Entities::despawn_player`]): the ids of the
/// entities it remembers there may belong to others in the next world. Its attackers stay
/// remembered by UUID (`EntityReference`) and are found again where the player is
/// (`survival::player::forget_last_hurt_by_mob`). `lastHurtMob` and the spear's hits only matter to entities
/// that see the player (pets, the spear's targets), so they are forgotten.
fn forget_world(s: &mut Survival, store: &EntityStore) {
    let uuid_of = |by: Option<EntityId>| by.and_then(|by| store.get(by)).map(|e| e.uuid());
    if let Some((by, _)) = &mut s.last_hurt_by_mob {
        if s.last_hurt_by_mob_uuid == 0 {
            s.last_hurt_by_mob_uuid = uuid_of(*by).unwrap_or(0);
        }
        *by = None;
    }
    if let Some((by, _)) = &mut s.last_hurt_by_player {
        if s.last_hurt_by_player_uuid == 0 {
            s.last_hurt_by_player_uuid = uuid_of(*by).unwrap_or(0);
        }
        *by = None;
    }
    s.last_hurt_mob = None;
    s.stabbed.clear();
}
