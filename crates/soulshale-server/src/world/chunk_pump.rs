//! The world's chunk work between ticks.

use std::sync::Arc;

use super::ServerWorld;

impl ServerWorld {
    /// Applies finished chunk jobs and starts the next generation steps between ticks
    /// ([`soulshale_world::chunks::Chunks::pump`]). Chunks a player waits for that are ready
    /// to go live then go live and are sent at once instead of with the next tick, while the
    /// time before the next tick allows.
    pub(crate) fn pump_chunks(&mut self) {
        let started =
            (self.profiling && self.profile.is_some()).then(soulshale_platform::time::now);
        while self.pump_and_send() {}
        self.save_between_ticks();
        if let Some(started) = started
            && let Some(profile) = self.profile.as_deref_mut()
        {
            profile.add(
                crate::profiler::Phase::ChunksBetweenTicks,
                started.elapsed(),
            );
        }
    }

    /// One pass of [`ServerWorld::pump_chunks`]. Whether another one follows at once: with plugins'
    /// chunk requests open, chunks took new levels, which let the next steps start or chunks go
    /// live.
    fn pump_and_send(&mut self) -> bool {
        self.level.chunks.pump();
        self.level.chunks.take_due(&mut self.due_between);
        let pregen = self.pregen.is_some();
        let requests = !self.plugin_tickets.requests.is_empty();
        if self.due_between.is_empty() && !pregen && !requests {
            return false;
        }
        if self
            .between_until
            .is_none_or(|until| soulshale_platform::time::now() >= until)
        {
            // The next tick takes them.
            self.due_between.clear();
            return false;
        }
        let entities = &self.level.entities;
        let waiting = &mut self.waiting_players;
        let run = self.pregen.as_deref();
        let plugin_requests = &self.plugin_tickets.requests;
        self.due_between.retain(|&pos| {
            // A pregeneration's or plugin request's chunk goes live now, so its ticket goes to
            // the next chunk.
            let mut wanted = run.is_some_and(|run| run.wants(pos)) || plugin_requests.wants(pos);
            for (id, player) in entities.all_players() {
                if player.connection.chunks.is_pending(pos) {
                    wanted = true;
                    if !waiting.contains(&id) {
                        waiting.push(id);
                    }
                }
            }
            wanted
        });
        if !self.due_between.is_empty() && self.level.promote_between_ticks(&self.due_between) {
            // Every player hears of the chunks that may have become ready, not only those
            // sent to now: the changes are taken once.
            self.level
                .chunks
                .take_ready_changes(&mut self.ready_changes);
            for (_, player) in self.level.entities.all_players_mut() {
                player.connection.chunks.note_ready(&self.ready_changes);
            }
            let source = self
                .packets
                .source(&self.level.chunks, &self.level.block_entities);
            for &id in &self.waiting_players {
                if let Some(player) = self.level.entities.player_mut(id) {
                    let connection = &mut player.connection;
                    connection
                        .chunks
                        .send_ready_chunks(&source, connection.sink.as_ref());
                    connection.sink.flush();
                }
            }
            self.packets.mark_sent(&mut self.level.chunks);
        }
        let mut again = false;
        if pregen || requests {
            let promoted = std::mem::take(&mut self.due_between);
            let mut changed = pregen && crate::operator::pregen::between_ticks(self, &promoted);
            if requests {
                let frame = Arc::clone(&self.frame);
                changed |= crate::plugins::between_ticks(self, &*frame, &promoted);
            }
            // The generation of a requested chunk needs the levels of the chunks around it, too.
            again = requests && (changed || self.level.chunks.levels_wait());
            if changed || again {
                // The moved tickets take effect and their first steps start now.
                self.level.apply_tickets_between_ticks();
                if !again {
                    self.level.chunks.pump();
                }
            }
            self.due_between = promoted;
        }
        self.due_between.clear();
        self.waiting_players.clear();
        again
    }
}
