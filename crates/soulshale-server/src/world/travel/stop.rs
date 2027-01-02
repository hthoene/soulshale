//! What a world finishes before it stops (`MinecraftServer.stopServer`), so nothing that is on
//! its way is lost with the stop.

use soulshale_base::ChunkPos;

use crate::global::Global;
use crate::world::ServerWorld;

impl ServerWorld {
    /// Stops the world and saves it: the entities still waiting for the chunks of their
    /// destination are placed first (Vanilla teleports them in the tick they enter the portal),
    /// players waiting to leave stay, then the players leave like at a disconnect
    /// (`PlayerList.removeAll`: their crafting grid and cursor drop, they and their vehicle are
    /// saved) before the world saves.
    pub(crate) fn stop(&mut self, global: &Global, frame: &std::sync::Arc<crate::frame::Frame>) {
        self.leave_all(global, frame);
        self.stop_generator(global);
        self.save(true, false, true);
        if let Some(j) = global.world.level.writer().journal()
            && self.in_transit()
        {
            j.abort();
        }
    }

    /// Saves the world and its players as they are, without an event, while a plugin holds up the
    /// server's thread. `last`: the entities that still wait for their chunks are placed first, as
    /// in [`ServerWorld::stop`], and the plugins' waiting writes are applied: what one takes from
    /// a player is gone at once, the chest it goes to may wait. Whether everything of the world is in the save.
    pub(crate) fn save_held(&mut self, last: bool) -> bool {
        if last {
            let global = std::sync::Arc::clone(&self.frame.global);
            for traveller in global.returning.take_kept(self.id()) {
                self.take_back(&global, traveller);
            }
            self.place_waiting_arrivals(&global);
            self.apply_waiting_writes(&global);
        }
        self.players.save_all(&self.level);
        self.save_world_with(true, true);
        !self.in_transit() && !self.level.chunks.saves_under_way()
    }

    /// Stops the world without saving anything of it, its players included: after a crash it may
    /// be half a tick, with its entities or players missing. With the journal every world and
    /// player keeps the last common save then.
    pub(crate) fn abandon(&mut self, global: &Global) {
        self.stop_generator(global);
        if let Some(j) = global.world.level.writer().journal() {
            j.abort();
        }
    }

    /// Stops the generator once the plugins' areas, which work with it, have ended.
    fn stop_generator(&self, global: &Global) {
        global.plugin.plugins.close_areas(u32::from(self.id().0));
        self.level.chunks.stop_generator();
    }

    /// The first half of a saving stop (`PlayerList.removeAll`): the waiting entities are
    /// placed and the waiting departures dropped (their players are still here), then every
    /// player of this world leaves like at a disconnect. A leave asks the other worlds to add
    /// the player's ender pearls there to its data
    /// ([`crate::players::WorldPlayers::add_pearls`]), so the server runs this in every world and
    /// lets those requests run before any world stops; a world that had already stopped would
    /// save the pearls in its chunks, apart from their owner. Leaves nobody to a later call.
    pub(crate) fn leave_all(
        &mut self,
        global: &Global,
        frame: &std::sync::Arc<crate::frame::Frame>,
    ) {
        self.place_waiting_arrivals(global);
        self.drop_travel();
        let players: Vec<_> = self
            .level
            .entities
            .all_players()
            .map(|(id, _)| id)
            .collect();
        for id in players {
            self.players.leave(&mut self.level, global, frame, id, None);
        }
    }

    /// Loads the chunks the waiting entities need now, all in one wait, and places them. Where
    /// they do not load, because a plugin's generator never returns, the entity goes back to its
    /// world: it left with everything it has, and until it is there or here no save point is made.
    /// No player is among them: those leave their world only to a landing that is there.
    /// One without a way back ([`super::EntityTraveller`]) landed or broke there already, so it ends.
    fn place_waiting_arrivals(&mut self, global: &Global) {
        let mut needed: Vec<ChunkPos> = Vec::new();
        for (center, radius, _) in self.entity_arrivals.iter().filter_map(|wait| wait.area) {
            needed.extend((center.x - radius..=center.x + radius).flat_map(|x| {
                (center.z - radius..=center.z + radius).map(move |z| ChunkPos::new(x, z))
            }));
        }
        needed.sort_unstable();
        needed.dedup();
        self.level.load_chunks(&needed);
        self.place_arrivals(global, &std::sync::Arc::clone(&self.frame));
        let left = std::mem::take(&mut self.entity_arrivals);
        if left.is_empty() {
            return;
        }
        log::warn!(
            "The chunks that {} entities on their way into {} need do not load: they go back to \
             where they came from",
            left.len(),
            self.dimension()
        );
        for wait in left {
            if let Some((_, _, ticket)) = wait.area {
                self.level.chunks.remove_ticket(ticket);
            }
            self.send_back(global, wait.traveller);
        }
    }
}
