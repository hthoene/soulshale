//! The entities paired with players at entry and the tracker's `seenBy`; [`crate::entities`]
//! fills them when an entity enters or leaves.

use crate::state::entities::kinds::KindData;
use crate::state::game_event::Listener;
use crate::state::{Entities, PlayerData};
use soulshale_base::hash::FxHashMap;
use soulshale_protocol::{SharedGroup, SharedPacket};
use soulshale_world::entity::{EntityFlags, EntityId, EntityStore};
use soulshale_world::tracking::{EntityUpdate, SeenBy};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The world's side of the seam, installed with [`Entities::set_entity_callbacks`].
pub trait EntityCallbacks: Send + Sync {
    /// `ChunkMap.addEntity` for the entity `id` that just entered `entities`: the players it
    /// is paired with at once and its spawn packets; `None` if no player sees it.
    fn entered(&self, entities: &Entities, id: EntityId) -> Option<Pairing>;
}

/// The players an entity is paired with when it enters, and what they get.
#[derive(Clone, Debug)]
pub struct Pairing {
    /// The players.
    pub viewers: Vec<EntityId>,
    /// The tracker's spawn update the packets were made of (its later updates start there).
    pub spawn: EntityUpdate,
    /// The spawn packets (`add_entity` and the pairing data).
    pub packets: Vec<Arc<SharedPacket>>,
    /// Its `remove_entities`.
    pub remove: Arc<SharedPacket>,
}

/// An entity paired at entry that the tracker has not taken over yet.
#[derive(Debug)]
pub(crate) struct Pending {
    pub(crate) pairing: Pairing,
    /// Whether its viewers got the spawn packets.
    pub(crate) sent: AtomicBool,
}

/// What [`Entities`] keeps for the seam.
#[derive(Default)]
pub(crate) struct Membership {
    pub(crate) callbacks: Option<Arc<dyn EntityCallbacks>>,
    pub(crate) pending: FxHashMap<EntityId, Pending>,
    /// Entities paired at entry that left before the tracker took them over, in the order
    /// they left: their viewers get the spawn (unless they have it) and the removal with the
    /// world's next delivery.
    pub(crate) ghosts: Vec<(EntityId, Pending)>,
    /// While the entity phase walks ([`Entities::pause_pairing`]): nothing pairs at entry.
    pub(crate) paused: bool,
    /// The entities that entered since [`Entities::note_entered`] began, `None` outside of it.
    pub(crate) noted: Option<Vec<EntityId>>,
    /// Game event listener registrations of entered entities: (registration to drop, one
    /// to add).
    pub(crate) listeners: Vec<(Option<Listener>, Listener)>,
}

impl std::fmt::Debug for Membership {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Membership")
            .field("callbacks", &self.callbacks.is_some())
            .field("pending", &self.pending.len())
            .field("ghosts", &self.ghosts.len())
            .field("paused", &self.paused)
            .field("noted", &self.noted)
            .field("listeners", &self.listeners.len())
            .finish()
    }
}

impl Entities {
    /// Installs the world's [`EntityCallbacks`] (`None`: entities pair at the tracker's next
    /// pairing only).
    pub fn set_entity_callbacks(&mut self, callbacks: Option<Arc<dyn EntityCallbacks>>) {
        self.membership.callbacks = callbacks;
        if self.membership.callbacks.is_none() {
            self.membership.pending.clear();
        }
    }

    /// Pauses the pairing at entry (`true`) while the entity phase walks: the effects a unit
    /// of the walk queues (sounds, particles) reach the players after the walk, and a spawn
    /// sent at entry would overtake them. What such an effect adds pairs at its place among them
    /// ([`crate::output::Effect::Entered`]), the rest at the tracker's next pairing. Listeners
    /// still register at entry. Whether it was paused before.
    pub fn pause_pairing(&mut self, paused: bool) -> bool {
        std::mem::replace(&mut self.membership.paused, paused)
    }

    /// The players `id` is shown to now (`ServerEntity.seenBy`), without sending anything:
    /// those of the tracker's last update for an entity it tracks, else those it was paired
    /// with at entry ([`Entities::pair_now`]), else none.
    pub fn viewers(&self, id: EntityId) -> &[EntityId] {
        if self.seen_by.tracks(id) {
            return self.seen_by.get(id);
        }
        if self.membership.pending.is_empty() && self.membership.ghosts.is_empty() {
            return &[];
        }
        let ghosts = &self.membership.ghosts;
        self.membership
            .pending
            .get(&id)
            .or_else(|| ghosts.iter().find(|(g, _)| *g == id).map(|(_, p)| p))
            .map_or(&[], |p| p.pairing.viewers.as_slice())
    }

    /// Whether the player `viewer` may see `entity`, both in this world (`Player.canSee`;
    /// [`soulshale_world::tracking::may_see`]). Two flag checks while no plugin hides anything.
    pub fn may_see(&self, viewer: EntityId, entity: EntityId) -> bool {
        let Some(e) = self.store.get(entity) else {
            return true;
        };
        let told = (self.player(viewer)).and_then(|p| p.connection.presence.told(e.uuid()));
        viewer == entity
            || soulshale_world::tracking::may_see(
                told,
                e.flags().contains(EntityFlags::HIDDEN_BY_DEFAULT),
            )
    }

    /// Takes `viewer` off the players paired at entry with `id`; its network id when that
    /// player already has the spawn, for the removal the caller sends.
    pub fn unpair_at_entry(
        &mut self,
        id: EntityId,
        viewer: EntityId,
    ) -> Option<soulshale_world::entity::NetworkId> {
        let pending = self.membership.pending.get_mut(&id)?;
        let at = pending.pairing.viewers.iter().position(|&v| v == viewer)?;
        pending.pairing.viewers.remove(at);
        let sent = pending.sent.load(Ordering::Relaxed);
        self.store.get(id).filter(|_| sent).map(|e| e.network_id())
    }

    /// The players each tracked entity is shown to (`seenBy` of the tracker's last update).
    #[inline]
    pub fn seen_by(&self) -> &SeenBy {
        &self.seen_by
    }

    /// What the world's entity tracker reads of the entities, and their `seenBy`, which only
    /// it changes.
    pub fn tracking_parts(&mut self) -> (TrackerView<'_>, &mut SeenBy) {
        let view = TrackerView {
            store: &self.store,
            kinds: &self.kinds,
        };
        (view, &mut self.seen_by)
    }

    /// The network id of `id`, in the store or left it this step ([`Self::left`]).
    pub(crate) fn network_id_of(&self, id: EntityId) -> i32 {
        self.known_network_id(id).unwrap_or(0)
    }

    /// The network id of `id`, in the store, left it this step or the source of the explosion
    /// that waits: a damage source names what exploded, also when it is gone.
    pub(crate) fn known_network_id(&self, id: EntityId) -> Option<i32> {
        let here = self.store.get(id).map(|e| e.network_id().0);
        here.or_else(|| self.exploded.filter(|e| e.0 == id).map(|e| e.3))
            .or_else(|| self.left(id).map(|r| r.network_id.0))
    }

    /// The removal of `id` in the store's change log, when it left the store this step.
    pub(crate) fn left(&self, id: EntityId) -> Option<&soulshale_world::entity::Removed> {
        self.store.changes().iter().rev().find_map(|c| match c {
            soulshale_world::entity::LevelChange::Left(r) if r.id == id => Some(r),
            _ => None,
        })
    }

    /// Whether `id` was paired at entry and the tracker has not taken it over yet (it is
    /// pending, or left as a ghost): [`Entities::pair_now`] knows its viewers.
    #[inline]
    pub fn paired_at_entry(&self, id: EntityId) -> bool {
        (!self.membership.pending.is_empty() && self.membership.pending.contains_key(&id))
            || self.is_ghost(id)
    }

    /// Whether entities paired at entry left before the tracker took them over.
    #[inline]
    pub fn has_ghosts(&self) -> bool {
        !self.membership.ghosts.is_empty()
    }

    /// Whether `id` left as a ghost that has not gone out yet ([`Level::send_ghosts`]).
    pub fn is_ghost(&self, id: EntityId) -> bool {
        self.membership.ghosts.iter().any(|(ghost, _)| *ghost == id)
    }

    /// The entities paired at entry that the tracker takes over now, with whether their
    /// viewers got the spawn: those that did are adopted with these viewers, the others the
    /// tracker pairs from their current state. Entities that left meanwhile without
    /// [`Entities::leaving`] become ghosts.
    pub fn take_pending(&mut self) -> Vec<(EntityId, Pairing, bool)> {
        if self.membership.pending.is_empty() {
            return Vec::new();
        }
        let pending = std::mem::take(&mut self.membership.pending);
        let mut out = Vec::with_capacity(self.membership.pending.len());
        for (id, pending) in pending {
            if self.store.contains(id) {
                out.push((id, pending.pairing, pending.sent.into_inner()));
            } else {
                self.membership.ghosts.push((id, pending));
            }
        }
        out
    }

    /// The game event listener registrations of the entities that entered since the last
    /// call (the level applies them before any game event goes out).
    pub fn take_entered_listeners(&mut self) -> Vec<(Option<Listener>, Listener)> {
        std::mem::take(&mut self.membership.listeners)
    }

    /// Whether listener registrations wait ([`Entities::take_entered_listeners`]).
    #[inline]
    pub fn has_entered_listeners(&self) -> bool {
        !self.membership.listeners.is_empty()
    }

    /// Sends `packets` to the players `viewers` that are still here.
    pub(crate) fn send_to(&self, viewers: &[EntityId], packets: &[Arc<SharedPacket>]) {
        // One queue entry per viewer for what belongs together.
        let group = (viewers.len() > 1 && packets.len() > 1).then(|| SharedGroup::new(packets));
        for player in viewers.iter().filter_map(|&v| self.player(v)) {
            let sink = &player.connection.sink;
            if let Some(group) = &group {
                sink.send_group(group);
                continue;
            }
            for packet in packets {
                sink.send_shared(packet);
            }
        }
    }
}

/// What the world's entity tracker reads of the entities while it changes their `seenBy`
/// ([`Entities::tracking_parts`]): the store and the players.
#[derive(Clone, Copy, Debug)]
pub struct TrackerView<'a> {
    /// The core store.
    pub store: &'a EntityStore,
    kinds: &'a KindData,
}

impl<'a> TrackerView<'a> {
    /// The player data of an entity, `None` if it is no (live) player ([`Entities::player`]).
    #[inline]
    pub fn player(self, id: EntityId) -> Option<&'a PlayerData> {
        super::access::player_in(self.store, self.kinds, id)
    }
}
