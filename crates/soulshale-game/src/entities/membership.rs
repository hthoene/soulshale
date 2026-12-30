//! The seam where an entity enters or leaves the level (Vanilla's `ServerLevel.EntityCallbacks`
//! `onTrackingStart` / `onTrackingEnd`), run by every spawn ([`Entities::spawn_with`]) and
//! every removal ([`Entities::despawn`] and the like).
//!
//! What it does on entry:
//! - The entity's dynamic game event listeners (wardens, allays) register at once, so it
//!   hears the events of its own spawn ([`Entities::take_entered_listeners`]).
//! - `ChunkMap.addEntity` pairs it with the players that see it at once. The tracker pairs
//!   at fixed points of the tick, so the world's [`EntityCallbacks`] work out those players
//!   and the spawn packets right away (the state at entry, like Vanilla's). They go out the
//!   moment something is sent about the entity to its trackers before the tracker paired it
//!   ([`Entities::pair_now`]), or when it leaves before that: the world then sends its spawn
//!   and removal with its next delivery ([`Level::send_ghosts`]). The tracker takes over
//!   what was sent ([`Entities::take_pending`]); what was not sent it pairs itself from the
//!   entity's state then.

use std::sync::atomic::{AtomicBool, Ordering};

use soulshale_world::entity::EntityId;

use crate::actions::{Game, MobBoss, MobMount};
use crate::mob_kind::Kind;
use crate::state::entities::membership::{Pairing, Pending};
use crate::state::{Entities, Level};

impl Level {
    /// Sends the ghosts' spawns (where not sent yet) and removals and forgets them: they
    /// entered and left between two pairings of the tracker. The world calls it after it
    /// delivered what was sent about them ([`Entities::pair_now`]), and before the tracker
    /// pairs.
    pub fn send_ghosts(&mut self) {
        if !self.entities.has_ghosts() {
            return;
        }
        let ghosts = std::mem::take(&mut self.entities.membership.ghosts);
        for (id, ghost) in &ghosts {
            let pairing = &ghost.pairing;
            // Players that left meanwhile get neither.
            if !ghost.sent.swap(true, Ordering::Relaxed) {
                self.entities.send_spawn_packets(Some(self), *id, pairing);
            }
            self.untrack_ghost(*id, pairing);
            self.entities
                .send_to(&pairing.viewers, std::slice::from_ref(&pairing.remove));
        }
    }

    /// Paper's `PlayerUntrackEntityEvent` of the viewers of a ghost `id` (an entity paired at
    /// entry that left before the tracker took it over), with its last place from the store's
    /// change log.
    fn untrack_ghost(&mut self, id: EntityId, pairing: &Pairing) {
        let Some(hooks) = self.hooks_for(crate::hooks::EventKind::PlayerUntrackEntity) else {
            return;
        };
        let left = self.entities.left(id);
        let Some(mut entity) = tracked_of(&pairing.spawn, self.entities.network_id_of(id)) else {
            return;
        };
        if let Some(r) = left {
            entity.pos = r.pos;
            entity.rot = (r.rot.y_rot, r.rot.x_rot);
        }
        for &viewer in &pairing.viewers {
            if let Some(player) = self.entities.store.get(viewer).map(|p| p.uuid()) {
                crate::hook_events::untrack_entity(
                    &*hooks,
                    (&mut *self).into(),
                    player,
                    entity,
                    true,
                );
            }
        }
    }
}

impl Entities {
    /// `onTrackingStart` of the entity `id` that just entered.
    pub(super) fn entered(&mut self, id: EntityId) {
        let Some(pos) = self.store.get(id).map(|e| e.pos()) else {
            return;
        };
        if let Some(m) = self.mob_mut(id) {
            match m.kind {
                Kind::Warden => {
                    let moved = Game::warden_move_listener(m, id, pos);
                    self.membership.listeners.extend(moved);
                }
                Kind::Allay => {
                    let moved = Game::allay_move_listeners(m, id, pos);
                    self.membership
                        .listeners
                        .extend(moved.into_iter().flatten());
                }
                _ => {}
            }
        }
        let Some(callbacks) = self.membership.callbacks.clone() else {
            return;
        };
        if self.membership.paused {
            return;
        }
        if let Some(pairing) = callbacks.entered(self, id) {
            self.membership.pending.insert(
                id,
                Pending {
                    pairing,
                    sent: AtomicBool::new(false),
                },
            );
        }
    }

    /// `addFreshEntity` of `id`, built and kept by the spawn event with `reason`: Paper's
    /// spawn record, and the pairing at once (`ChunkMap.addEntity`) with its state now. Whether it
    /// paired: [`Self::pair_now`] then sends it, unless a player it pairs with is out of reach (in
    /// its own tick).
    #[must_use]
    pub(crate) fn added_fresh(&mut self, id: EntityId, reason: u32) -> bool {
        self.record_spawn(id, reason);
        self.pair_added(id)
    }

    /// The pairing at once of `id`, just added ([`Self::added_fresh`]).
    #[must_use]
    pub(crate) fn pair_added(&mut self, id: EntityId) -> bool {
        let Some(callbacks) = self.membership.callbacks.clone() else {
            return false;
        };
        if self.membership.paused {
            return false;
        }
        if self
            .membership
            .pending
            .get(&id)
            .is_some_and(|p| p.sent.load(Ordering::Relaxed))
        {
            return false;
        }
        if let Some(pairing) = callbacks.entered(self, id) {
            self.membership.pending.insert(
                id,
                Pending {
                    pairing,
                    sent: AtomicBool::new(false),
                },
            );
            true
        } else {
            self.membership.pending.remove(&id);
            false
        }
    }

    /// `onTrackingEnd` of the entity `id` about to leave: paired at entry but not taken over
    /// by the tracker, it becomes a ghost ([`Level::send_ghosts`]). `sent_ever` is false for a spawn a plugin
    /// cancelled: nobody ever gets it.
    pub(super) fn leaving(&mut self, id: EntityId, sent_ever: bool) {
        if self.membership.pending.is_empty() {
            return;
        }
        let Some(pending) = self.membership.pending.remove(&id) else {
            return;
        };
        if sent_ever {
            self.membership.ghosts.push((id, pending));
        }
    }

    /// The players paired at entry with `id`, an entity the tracker has not taken over yet,
    /// after sending them its spawn packets if they do not have them: a packet to its
    /// trackers goes to them (`sendToTrackingPlayers` right after `addEntity`). `None` for
    /// other entities. `level`: the level these entities are of, which the handlers of the
    /// players' `PlayerTrackEntityEvent` read.
    pub fn pair_now(&self, level: Option<&Level>, id: EntityId) -> Option<&[EntityId]> {
        if self.membership.pending.is_empty() && self.membership.ghosts.is_empty() {
            return None;
        }
        let ghost = || {
            let ghosts = &self.membership.ghosts;
            ghosts
                .iter()
                .find(|(ghost, _)| *ghost == id)
                .map(|(_, p)| p)
        };
        let pending = self.membership.pending.get(&id).or_else(ghost)?;
        self.send_spawn(level, id, pending)
            .then_some(pending.pairing.viewers.as_slice())
    }

    /// Sends the spawn packets of `pending` to its viewers unless they have them; whether
    /// they have them. Nothing goes out while one of them is out of reach (its data lent to
    /// its own tick): all of them get it, or the tracker pairs it later.
    fn send_spawn(&self, level: Option<&Level>, id: EntityId, pending: &Pending) -> bool {
        if pending.sent.load(Ordering::Relaxed) {
            return true;
        }
        let viewers = &pending.pairing.viewers;
        if viewers.iter().any(|&v| self.player(v).is_none()) {
            return false;
        }
        if !pending.sent.swap(true, Ordering::Relaxed) {
            self.send_spawn_packets(level, id, &pending.pairing);
        }
        true
    }

    /// Sends the spawn packets of `pairing` to its viewers but to those whose
    /// `PlayerTrackEntityEvent` a plugin cancelled; the tracker still counts them as viewers,
    /// as Paper keeps them in `seenBy`.
    fn send_spawn_packets(&self, level: Option<&Level>, id: EntityId, pairing: &Pairing) {
        let hooks = self.hooks_for(crate::hooks::EventKind::PlayerTrackEntity);
        let entity = hooks
            .as_ref()
            .and_then(|_| tracked_of(&pairing.spawn, self.network_id_of(id)));
        let (Some(hooks), Some(entity)) = (hooks, entity) else {
            self.send_to(&pairing.viewers, &pairing.packets);
            return;
        };
        // The packets are on their way to the viewers: a hit waits until they have them.
        let world = crate::hooks::HookWorld::split(level, self);
        for &viewer in &pairing.viewers {
            let shown = self.store.get(viewer).is_none_or(|p| {
                crate::hook_events::track_entity(&*hooks, world.into(), p.uuid(), entity)
            });
            if shown {
                self.send_to(std::slice::from_ref(&viewer), &pairing.packets);
            }
        }
    }
}

/// The entity of a spawn update with its network id, for the track events.
fn tracked_of(
    spawn: &soulshale_world::tracking::EntityUpdate,
    network_id: i32,
) -> Option<crate::hook_events::Tracked> {
    let soulshale_world::tracking::EntityUpdate::Spawn {
        kind,
        uuid,
        pos,
        y_rot,
        x_rot,
        ..
    } = *spawn
    else {
        return None;
    };
    let unpack = |packed: i8| f32::from(packed) * 360.0 / 256.0;
    Some(crate::hook_events::Tracked {
        uuid,
        network_id,
        kind,
        pos,
        rot: (unpack(y_rot), unpack(x_rot)),
    })
}
