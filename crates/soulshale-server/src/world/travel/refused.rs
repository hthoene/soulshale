//! Entities whose portal has no landing on the other side (`getPortalDestination` is `null`: no
//! exit portal, and none may be built): they stay in their world. Where the target is at hand
//! the landing is known before the entity leaves ([`ServerWorld::send_entity`]); one that left
//! already, because the worlds tick in parallel or the target's chunks were not loaded, goes
//! back to where it was. So does one whose chunks do not come, because a plugin's generator hangs:
//! no save point is made while it is on its way. It then waits at home, as what travels with riders
//! does ([`super::step`]), and leaves once the chunks are there.

use std::sync::{Arc, Mutex, PoisonError};

use super::{EntityTraveller, EntityWaiting, Route, arrival_area};
use crate::global::Global;
use crate::player_list::Uuid;
use crate::world::{ServerWorld, TickContext, WorldId};

/// The entities on their way back to their world, by UUID: they are in no world and wait in
/// none, only in the queue of their own. Changed only by the way's own guard ([`OnItsWay`]).
#[derive(Default)]
pub(crate) struct Returning {
    ways: Ways,
    /// At the end of a server whose worlds run no tasks any more: those who wait here for their
    /// world instead.
    kept: Mutex<Option<Vec<(WorldId, EntityTraveller)>>>,
}

/// The UUIDs of [`Returning`].
#[derive(Debug, Default, Clone)]
struct Ways(Arc<Mutex<Vec<u128>>>);

impl std::fmt::Debug for Returning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Returning").field(&self.ways).finish()
    }
}

impl Returning {
    /// Whether the entity `uuid` is on its way back.
    pub(crate) fn contains(&self, uuid: u128) -> bool {
        self.ways.lock().contains(&uuid)
    }

    /// From now on entities wait here for their world ([`Self::take_kept`]).
    pub(crate) fn keep(&self) {
        self.kept().get_or_insert_default();
    }

    /// Whether any waits here.
    pub(crate) fn any_kept(&self) -> bool {
        self.kept().as_ref().is_some_and(|kept| !kept.is_empty())
    }

    /// Those who wait here for `world`.
    pub(super) fn take_kept(&self, world: WorldId) -> Vec<EntityTraveller> {
        let mut kept = self.kept();
        let Some(kept) = kept.as_mut() else {
            return Vec::new();
        };
        kept.extract_if(.., |(home, _)| *home == world)
            .map(|(_, traveller)| traveller)
            .collect()
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, Option<Vec<(WorldId, EntityTraveller)>>> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn start(&self, uuid: u128) -> OnItsWay {
        self.ways.lock().push(uuid);
        OnItsWay(self.ways.clone(), uuid)
    }
}

impl Ways {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<u128>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Names one entity in [`Returning`] while it lives.
struct OnItsWay(Ways, u128);

impl Drop for OnItsWay {
    fn drop(&mut self) {
        let mut all = self.0.lock();
        if let Some(i) = all.iter().position(|&uuid| uuid == self.1) {
            all.swap_remove(i);
        }
    }
}

impl EntityWaiting {
    /// Whether no save point is made while it waits.
    pub(in crate::world) fn counts(&self) -> bool {
        !self.left_out
    }
}

impl ServerWorld {
    /// Sends the entities back to their world whose chunks here do not come
    /// ([`soulshale_world::chunks::Chunks::held_up`]), or, while no world `ticks`, that wait for
    /// long. One without a way back is a second one of what landed there already: it waits on, and
    /// the save points are made without it.
    pub(crate) fn return_held_arrivals(&mut self, global: &Global, ticks: bool) {
        if !self.entity_arrivals.is_empty() {
            for mut wait in std::mem::take(&mut self.entity_arrivals) {
                let chunks = &mut self.level.chunks;
                let waited = wait.since.elapsed();
                let held = wait.area.as_ref().is_some_and(|&(center, radius, _)| {
                    if ticks {
                        chunks.held_up(center, radius, waited)
                    } else {
                        waited >= chunks.longest_wait()
                    }
                });
                if !held {
                    self.entity_arrivals.push(wait);
                } else if wait.traveller.home.is_none() {
                    wait.traveller.transit = None;
                    wait.left_out = true;
                    self.entity_arrivals.push(wait);
                } else {
                    if let Some((_, _, ticket)) = wait.area {
                        chunks.remove_ticket(ticket);
                    }
                    wait.traveller.again = Some(self.id);
                    self.send_back(global, wait.traveller);
                }
            }
        }
        if let Some(chunk) = self.level.chunks.take_held_up() {
            self.tell_held_up(chunk);
        }
    }

    /// Tells the owner once which chunk does not come, and whose generator it is.
    fn tell_held_up(&self, chunk: soulshale_base::ChunkPos) {
        let dimension = self.dimension();
        let world = format!("for world {dimension}");
        let running = soulshale_plugin_host::crash::active_generators();
        let here = |what: &str| what.split(" (").next().is_some_and(|w| w.ends_with(&world));
        let who = (running.iter().find(|(_, _, what)| here(what)))
            .or(running.first())
            .map_or_else(
                || format!("The chunks of world {dimension}"),
                |(_, plugin, what)| format!("The {what} of plugin {plugin}"),
            );
        log::warn!(
            "{who} did not finish chunk {}, {} within {} seconds. Entities on their way there wait \
             in the world they came from, and the worlds are saved without the chunks that are not \
             finished",
            chunk.x,
            chunk.z,
            self.level.chunks.longest_wait().as_secs()
        );
    }

    /// Whether an entity could land in `target` by `route` right now: that world is at hand and
    /// has the chunks.
    pub(super) fn lands_at_once(
        &self,
        ctx: &TickContext<'_>,
        target: WorldId,
        route: &Route,
    ) -> bool {
        if target == self.id {
            return self.has_area_of(route);
        }
        ctx.others
            .and_then(|others| others.with(target.index(), |w| w.has_area_of(route)))
            .unwrap_or(false)
    }

    fn has_area_of(&self, route: &Route) -> bool {
        let area = match route {
            Route::NetherPortal { scaled, search, .. } => {
                let approx = self
                    .level
                    .border
                    .clamp_to_bounds(scaled.x, scaled.y, scaled.z);
                Some((approx.chunk(), search.chunk_radius()))
            }
            route => arrival_area(route),
        };
        area.is_none_or(|(center, radius)| self.area_loaded(center, radius))
    }

    /// Sends an entity that found no landing here back to its world. Its journal transit goes
    /// with it, so no save point is made until it is there, and its world is not unloaded
    /// meanwhile ([`Self::may_send_back_to`], then the queued task).
    pub(super) fn send_back(&mut self, global: &Global, traveller: EntityTraveller) {
        let Some(home) = traveller.home else {
            return;
        };
        if home == self.id {
            self.take_back(global, traveller);
            return;
        }
        if let Some(kept) = global.returning.kept().as_mut() {
            kept.push((home, traveller));
            return;
        }
        let uuid = soulshale_game::mob::uuid_of(&traveller.nbt).unwrap_or(0);
        let way = global.returning.start(uuid);
        let sent = self.frame.run_in_world(home, move |world| {
            let global = Arc::clone(&world.frame.global);
            world.take_back(&global, traveller);
            drop(way);
        });
        if !sent {
            log::error!("Entity {uuid:032x} found no way back to its world");
        }
    }

    /// Whether an entity that waits here for its destination would go back to `world`.
    pub(crate) fn may_send_back_to(&self, world: WorldId) -> bool {
        let home = Some(world);
        self.entity_arrivals
            .iter()
            .any(|w| w.traveller.home == home)
    }

    /// The entity is back where it was, as it was, on portal cooldown (Vanilla sets it before
    /// it looks for the destination). It leaves `again` once the chunks there are loaded.
    pub(super) fn take_back(&mut self, global: &Global, traveller: EntityTraveller) {
        let EntityTraveller {
            transit: _transit,
            again,
            route,
            nbt,
            cooldown,
            ..
        } = traveller;
        let uuid = soulshale_game::mob::uuid_of(&nbt).unwrap_or(0);
        let Some(id) = self.level.load_travelled_entity(nbt) else {
            log::error!("Entity {uuid:032x} is lost on its way back: its UUID is in use here too");
            return;
        };
        self.level.travelled(id);
        soulshale_game::mob::ender_pearl_arrived(&mut self.level.entities, id, |uuid| {
            global.roster.players.contains(Uuid(uuid))
        });
        self.set_portal_cooldown(id, cooldown);
        if let Some(target) = again {
            let departure = self.vehicle_departure(id, target, route);
            self.add_departure(departure);
        }
    }
}
