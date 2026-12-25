//! Persistence operations while the global owner holds every world between ticks.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, PoisonError};

use soulshale_abi::{Status, WorldHandle, status};
use soulshale_base::hash::FxHashMap;

use soulshale_command_exec::NotSaved;
use soulshale_plugin_host::api::{Error, Result as ApiResult};

use super::{LentWorlds, WorldId, Worlds};
use crate::server::{Route, Routes};

fn denied(why: &'static str) -> Error {
    Error::new(status::DENIED, why)
}

fn not_loaded() -> Error {
    Error::not_found("the world is not loaded")
}

/// Detach the route without holding the routing lock over callbacks or I/O.
/// Unwinding or refusing the unload restores it.
struct Closing {
    routes: Routes,
    id: WorldId,
    route: Option<Arc<Route>>,
}

impl Closing {
    fn begin(routes: &Routes, id: WorldId) -> ApiResult<Self> {
        let mut slots = routes.write().unwrap_or_else(PoisonError::into_inner);
        let slot = slots.get_mut(id.index()).ok_or_else(not_loaded)?;
        if slot.as_ref().is_none_or(|r| Arc::strong_count(r) != 1) {
            return Err(denied("another thread is just using the world"));
        }
        Ok(Self {
            routes: Arc::clone(routes),
            id,
            route: slot.take(),
        })
    }
}

impl Drop for Closing {
    fn drop(&mut self) {
        if let Some(route) = self.route.take() {
            let mut slots = self.routes.write().unwrap_or_else(PoisonError::into_inner);
            if let Some(slot) = slots.get_mut(self.id.index()) {
                *slot = Some(route);
            }
        }
    }
}

impl LentWorlds<'_> {
    /// Unloads the entities of the hidden chunks of `ids` before the first of these worlds is
    /// captured ([`soulshale_game::level::Level::unload_hidden`]): every world answers the
    /// listeners' calls meanwhile.
    fn unload_hidden(&mut self, ids: impl IntoIterator<Item = WorldId>) {
        if !self.lent_all || !self.server.crashed.is_empty() {
            return;
        }
        for id in ids {
            self.visit_world(id.index(), |w| w.level_mut().unload_hidden());
        }
    }

    /// The loaded worlds if a joint cut is possible now.
    fn group_worlds(&mut self) -> Result<Vec<WorldId>, NotSaved> {
        if !self.lent_all || !self.server.crashed.is_empty() {
            return Err(NotSaved::Failed);
        }
        if self
            .global
            .world
            .level
            .writer()
            .journal()
            .is_some_and(|j| j.in_transit())
        {
            return Err(NotSaved::Travelling);
        }
        let ids = self.server.loaded_worlds();
        if ids
            .iter()
            .any(|id| self.world(id.index()).is_none_or(|w| w.in_transit()))
        {
            return Err(NotSaved::Travelling);
        }
        Ok(ids)
    }

    pub(crate) fn capture_group(&mut self) -> bool {
        self.capture_group_of(|_| true)
    }

    /// The joint cut without the unsaved changes of `closing`.
    fn capture_others(&mut self, closing: WorldId) -> bool {
        self.capture_group_of(|id| id != closing)
    }

    fn capture_group_of(&mut self, include: impl Fn(WorldId) -> bool) -> bool {
        let loaded = self.server.loaded_worlds();
        self.unload_hidden(loaded.into_iter().filter(|id| include(*id)));
        let Ok(ids) = self.group_worlds() else {
            return false;
        };
        let global = Arc::clone(&self.global);
        let mut ok = true;
        for id in ids.into_iter().filter(|id| include(*id)) {
            ok &= self
                .world(id.index())
                .is_some_and(|w| w.capture_group(&global));
        }
        ok
    }

    /// [`LentWorlds::capture_group`] without waiting for the chunk encoding: returns the worlds
    /// whose rounds [`LentWorlds::finish_group`] must commit and why the cut is not complete.
    pub(crate) fn begin_group(&mut self) -> (Vec<WorldId>, Result<(), NotSaved>) {
        let loaded = self.server.loaded_worlds();
        self.unload_hidden(loaded);
        let ids = match self.group_worlds() {
            Ok(ids) => ids,
            Err(why) => return (Vec::new(), Err(why)),
        };
        let global = Arc::clone(&self.global);
        let compute = self.server.compute.clone();
        let mut ready = Ok(());
        let mut begun = Vec::with_capacity(ids.len());
        for id in ids {
            if self
                .world(id.index())
                .is_some_and(|w| w.begin_group(&global, &compute))
            {
                begun.push(id);
            } else {
                ready = Err(NotSaved::LoadingEntities);
            }
        }
        (begun, ready)
    }

    /// Commits the rounds of [`LentWorlds::begin_group`] (behind the cut's publication).
    pub(crate) fn finish_group(&mut self, begun: &[WorldId]) {
        for id in begun {
            if let Some(world) = self.world(id.index()) {
                world.level_mut().chunks.finish_group();
            }
        }
    }

    /// Waits until the previous cut's records are taken (see [`LentWorlds::begin_group`]).
    pub(crate) fn wait_for_fence(&mut self) {
        for id in self.server.loaded_worlds() {
            if let Some(world) = self.world(id.index()) {
                world.level_mut().chunks.wait_for_fence();
            }
        }
    }

    fn current(&mut self, handle: WorldHandle) -> ApiResult<WorldId> {
        let id = WorldId(u16::try_from(handle.index).map_err(|_| not_loaded())?);
        let dims = &self.global.world.dimensions;
        if !self.lent_all
            || !dims.is_loaded(id)
            || dims.generation(id) != Some(handle.generation)
            || self.world(id.index()).is_none()
        {
            return Err(not_loaded());
        }
        Ok(id)
    }

    /// Whether nothing uses the world, else what does. Its unfinished writes are no reason to
    /// refuse: [`LentWorlds::settle_writes`] ends them.
    fn removable(&mut self, handle: WorldHandle) -> ApiResult<WorldId> {
        let id = self.current(handle)?;
        let index = handle.index;
        let mut menus = self.server.remote_menus.iter();
        let why = if self.global.world.dimensions.folder(id).is_none() {
            "the default world's dimensions stay loaded"
        } else if self.server.backup_running() {
            "a backup is running"
        } else if self.server.frame.operator.pregen.of(id).is_some() {
            "its chunks are being pregenerated"
        } else if menus.any(|m| m.home.index == index || m.target.index == index) {
            "a player in one world has a container of another one open"
        } else if self
            .global
            .roster
            .players
            .presences()
            .iter()
            .any(|(_, w, _)| *w == id)
        {
            "players are in the world"
        } else if self.world(id.index()).is_none_or(|w| w.occupied()) {
            "players or entities are about to arrive in it, or a plugin waits for its chunks"
        } else if self.worlds_here().iter().any(|w| w.may_send_back_to(id)) {
            "an entity that left it has not arrived in its new world"
        } else {
            return Ok(id);
        };
        Err(denied(why))
    }

    /// Ends every write of the closing world `id`, so that nothing touches its folder once it
    /// is unloaded: its owner may delete the folder at once. Writes under way are finished,
    /// with a save a plugin asked for before; changes no save took yet are dropped. A write
    /// that fails refuses the unload.
    fn settle_writes(&mut self, id: WorldId) -> ApiResult<()> {
        let global = Arc::clone(&self.global);
        let writer = global.world.level.writer();
        let asked = self.server.pending_world_saves.contains_key(&id);
        let world = self.world(id.index()).ok_or_else(not_loaded)?;
        // Also waits for the writer's cut under way: behind it the writer waits for no encode
        // job, so it never waits for this thread.
        world.level_mut().chunks.settle_saves(asked);
        let name = world.dimension().to_owned();
        let mut settled = writer.settle_world(id.0, name.clone());
        if settled
            .as_ref()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
        {
            // Its records belong to one cut with those of the world a player went to.
            if !self.capture_others(id) {
                return Err(denied(
                    "the other worlds cannot be saved with it now: players or entities are \
                     changing worlds, or a world crashed",
                ));
            }
            // Whether this world's records are in their files is asked below.
            writer.publish_now();
            settled = writer.settle_world(id.0, name.clone());
        }
        if let Err(e) = settled {
            log::error!("Cannot unload {name}, its last writes failed: {e}");
            return Err(Error::new(
                status::DENIED,
                format!("its last writes failed: {e}"),
            ));
        }
        let world = self.world(id.index()).ok_or_else(not_loaded)?;
        if world.data.writes.pending() || world.level().chunks.outstanding_writes() {
            log::error!(
                "Cannot unload {name}, it has unsaved chunks or data:{}",
                writer.health().unsaved()
            );
            return Err(denied("some of its chunks or data could not be written"));
        }
        self.server.pending_world_saves.remove(&id);
        Ok(())
    }

    fn check_independent(&mut self, id: WorldId) -> ApiResult<()> {
        if let Some(j) = self.global.world.level.writer().journal()
            && (!self.server.crashed.is_empty()
                || j.independent(id.0).is_err()
                || self.world(id.index()).is_none_or(|w| w.in_transit()))
        {
            return Err(denied(
                "it cannot be saved alone now: players or entities are changing worlds, or a \
                 world crashed",
            ));
        }
        Ok(())
    }

    /// The post-tick owner captures the selected generation before releasing it.
    /// A transfer since acceptance requires a joint cut instead.
    pub(crate) fn publish_pending(&mut self) {
        let global = Arc::clone(&self.global);
        let writer = global.world.level.writer();
        let Some(j) = writer.journal() else { return };
        for (id, generation) in std::mem::take(&mut self.server.pending_world_saves) {
            if global.world.dimensions.generation(id) != Some(generation) {
                continue;
            }
            self.unload_hidden([id]);
            if self.check_independent(id).is_err()
                || !self.world(id.index()).is_some_and(|world| {
                    world.capture_group(&global)
                        && writer
                            .publish_world(id.0, world.dimension().to_owned(), false)
                            .is_ok()
                })
            {
                j.request_explicit();
            }
        }
    }

    /// Whether a joint save written ahead helps the unload of the world `handle`: it can go now
    /// and its save uses the journal.
    pub(crate) fn can_write_ahead(&mut self, handle: WorldHandle) -> bool {
        self.global.world.level.writer().journal().is_some() && self.removable(handle).is_ok()
    }

    pub(super) fn save_checked(
        &mut self,
        handle: WorldHandle,
        flush: bool,
        unloading: bool,
    ) -> ApiResult<()> {
        let id = self.current(handle)?;
        if flush && !unloading {
            self.check_independent(id)?;
        }
        // The other worlds answer the listeners' reads meanwhile.
        self.visit_world(id.index(), crate::world::ServerWorld::fire_save)
            .ok_or_else(not_loaded)?;
        self.unload_hidden([id]);
        if unloading {
            self.removable(handle)?;
        } else {
            self.current(handle)?;
        }
        let global = Arc::clone(&self.global);
        let level = &global.world.level;
        if flush && !unloading {
            self.check_independent(id)?;
        }
        let world = self.world(id.index()).ok_or_else(not_loaded)?;
        let data_errors = world.data.writes.failures();
        let level_errors = level.level_writes.failures();
        let result = catch_unwind(AssertUnwindSafe(|| {
            world.save_world(flush);
            level.save_level_dat();
        }));
        let mut ok = result.is_ok();
        if flush {
            ok &= level.writer().barrier();
            ok &= !world.data.writes.pending() && !level.level_writes.pending();
            if let Some(round) = world.level().chunks.unconfirmed_commit() {
                log::error!("Unconfirmed chunk commit {round} in {}", world.dimension());
                ok = false;
            }
            ok &= world.level().chunks.left_out().is_empty();
        }
        ok &= data_errors == world.data.writes.failures();
        let name = world.dimension().to_owned();
        if ok && level.writer().journal().is_some() {
            if flush {
                // An unload always saves every world with it: an item can come from another world
                // on ways the journal knows nothing of (a command, block entity data).
                let captured = if unloading {
                    self.capture_group()
                } else {
                    self.check_independent(id).is_ok()
                        && self
                            .world(id.index())
                            .is_some_and(|world| world.capture_group(&global))
                };
                ok = captured
                    && self.world(id.index()).is_some_and(|world| {
                        world.level_mut().chunks.wait_for_commit();
                        world.level().chunks.unconfirmed_commit().is_none()
                    })
                    && if unloading {
                        level.writer().publish_now()
                    } else {
                        level
                            .writer()
                            .publish_world(id.0, name.clone(), true)
                            .is_ok()
                    };
                if ok {
                    self.server.pending_world_saves.remove(&id);
                }
            } else {
                self.server
                    .pending_world_saves
                    .insert(id, handle.generation);
            }
        }
        if !ok || level_errors != level.level_writes.failures() {
            log::error!(
                "Partial save of {name} (chunks, saved data or level.dat); retained writes will retry"
            );
            return Err(Error::new(
                status::ERROR,
                "not all of its changes could be saved; the log has the cause",
            ));
        }
        Ok(())
    }

    pub(super) fn unload_checked(&mut self, handle: WorldHandle, save: bool) -> ApiResult<()> {
        let id = self.removable(handle)?;
        let queue = self.global.plugin.plugins.close_world_queue(handle.index);
        let _queue = queue.map_err(|_| denied("tasks of plugins wait for the world"))?;
        let mut closing = Closing::begin(&self.server.routes, id)?;
        let dims = &self.global.world.dimensions;
        let key = dims.name_or_overworld(id).to_owned();
        let name = dims
            .folder(id)
            .ok_or_else(|| denied("the default world's dimensions stay loaded"))?
            .to_owned();
        let mut ev = soulshale_game::hooks::Event {
            key: key.clone(),
            text: name.clone(),
            flags: u32::from(save),
            ..soulshale_game::hooks::Event::new(soulshale_game::hooks::EventKind::WorldUnload)
        };
        let global = Arc::clone(&self.global);
        let hooks = crate::plugins::hooks_of_world(&global, id);
        // Every world here answers the listeners' calls meanwhile, the closing one too.
        soulshale_plugin_host::GlobalWorlds::hold(self, &mut || hooks.event(&mut ev));
        if ev.cancelled {
            return Err(denied("a plugin cancelled it"));
        }
        self.removable(handle)?;
        if save {
            self.save_checked(handle, true, true)?;
        }
        self.settle_writes(id)?;
        self.removable(handle)?;
        // The world goes: the worlds this callback opened are its alone from now on.
        soulshale_handover::withdraw();
        let (world, thread) = match &mut self.server.worlds {
            Worlds::Sequential(worlds) => {
                let world = worlds
                    .get_mut(id.index())
                    .and_then(Option::take)
                    .ok_or_else(not_loaded)?;
                (Box::new(world), None)
            }
            Worlds::Parallel(threads) => {
                let slot = threads
                    .get_mut(id.index())
                    .filter(|s| s.is_some())
                    .ok_or_else(not_loaded)?;
                let mut lent = self
                    .lent
                    .get_mut(id.index())
                    .and_then(Option::take)
                    .ok_or_else(not_loaded)?;
                let world = lent.world.take().ok_or_else(not_loaded)?;
                drop(lent);
                (world, slot.take())
            }
        };
        closing.route = None;
        self.server.frame.operator.trim.close(id);
        self.global.world.dimensions.set_loaded(id, false);
        let cleaned = catch_unwind(AssertUnwindSafe(|| {
            let joined = thread.is_none_or(|t| t.handle.join().is_ok());
            drop(world);
            self.server
                .factory
                .extra_gens
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&key);
            self.server
                .factory
                .terrains
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&key);
            joined
        }));
        if matches!(cleaned, Ok(true)) {
            self.server.extra_locks.remove(&key);
            log::info!("Unloaded world {name} ({key})");
        } else {
            log::error!("World {name} unloaded but cleanup failed, keeping the folder locked");
        }
        Ok(())
    }

    pub(super) fn save_sessions(&mut self) -> Result<(), Status> {
        if !self.lent_all {
            return Err(status::WRONG_OWNER);
        }
        let global = Arc::clone(&self.global);
        let mut online = FxHashMap::default();
        for (uuid, world, session) in global.roster.players.presences() {
            if !self.server.player_store.writable(uuid.0)
                || online.insert(uuid.0, (world, session)).is_some()
            {
                return Err(status::DENIED);
            }
        }
        // No callbacks or ticks can move a player between this pass and the writes.
        for id in global.world.dimensions.worlds() {
            let world = self.world(id.index()).ok_or(status::WRONG_OWNER)?;
            let entities = &world.level().entities;
            for (entity, player) in entities.all_players() {
                let uuid = entities.store.get(entity).ok_or(status::NOT_FOUND)?.uuid();
                let (owner, session) = online.remove(&uuid).ok_or(status::DENIED)?;
                if owner != id
                    || !Arc::ptr_eq(&session, &player.connection.presence)
                    || player.connection.sink.is_closed()
                {
                    return Err(status::DENIED);
                }
            }
        }
        if !online.is_empty() {
            return Err(status::DENIED);
        }
        if global.world.level.writer().journal().is_some() {
            if !self.capture_group() {
                return Err(status::ERROR);
            }
            for id in global.world.dimensions.worlds() {
                let world = self.world(id.index()).ok_or(status::WRONG_OWNER)?;
                world.players.save_all(world.level());
            }
            let saved = global.world.level.writer().publish_now();
            return (saved && !self.server.player_store.any_waits())
                .then_some(())
                .ok_or(status::ERROR);
        }
        let mut ok = true;
        for id in global.world.dimensions.worlds() {
            let world = self.world(id.index()).ok_or(status::WRONG_OWNER)?;
            ok &= world.players.save_all_now(world.level(), &global);
        }
        ok.then_some(()).ok_or(status::ERROR)
    }
}
