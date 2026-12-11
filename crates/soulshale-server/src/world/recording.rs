//! Session recordings of the world (`debug.session-recording`).

#[allow(clippy::wildcard_imports, reason = "moved out of the parent module")]
use super::*;
use soulshale_base::jcast;

impl ServerWorld {
    /// Starts a session recording (`debug.session-recording`): saves the world and waits until
    /// it is written, then the recording copies it.
    pub(super) fn start_session_recording(&mut self, global: &Global) {
        self.save(true, false);
        let start = self.session_start(global);
        self.players
            .recording
            .start(self.level.chunks.info(), &start);
    }

    /// A checkpoint of the running session recording (#392): the chunks within the view
    /// distance of the recorded `players`, taken now and written in the background.
    pub(super) fn checkpoint_session_recording(&mut self, global: &Global, players: &[EntityId]) {
        let started = Instant::now();
        let radius = self.players.view_distance();
        let mut chunks = Vec::new();
        for &id in players {
            let Some(entity) = self.level.entities.store.get(id) else {
                continue;
            };
            let pos = entity.pos();
            let (cx, cz) = (
                jcast::d2i(pos.x.floor()) >> 4,
                jcast::d2i(pos.z.floor()) >> 4,
            );
            for x in cx - radius..=cx + radius {
                for z in cz - radius..=cz + radius {
                    chunks.push(ChunkPos::new(x, z));
                }
            }
        }
        chunks.sort_unstable_by_key(|c| (c.x, c.z));
        chunks.dedup();
        let chunks = self.level.checkpoint(&chunks);
        let start = self.session_start(global);
        let capture = started.elapsed();
        self.players.recording.checkpoint(
            self.level.chunks.info(),
            &start,
            chunks,
            &self.level.entities,
            capture,
        );
    }

    /// The state of the world a session recording keeps besides its chunks.
    pub(super) fn session_start(&self, global: &Global) -> crate::session_recording::SessionStart {
        let day_time = global
            .level
            .clocks()
            .clocks
            .iter()
            .find(|c| c.id == "minecraft:overworld")
            .map_or(0, |c| c.total_ticks);
        let weather = &self.survival.weather;
        crate::session_recording::SessionStart {
            seed: self.level.chunks.info().seed,
            day_time,
            game_time: self.level.game_time(),
            weather: if weather.thunder_level > 0.0 {
                "thunder"
            } else if weather.rain_level > 0.0 {
                "rain"
            } else {
                "clear"
            },
            difficulty: match global.level.difficulty() {
                soulshale_game::survival::rules::Difficulty::Peaceful => "peaceful",
                soulshale_game::survival::rules::Difficulty::Easy => "easy",
                soulshale_game::survival::rules::Difficulty::Normal => "normal",
                soulshale_game::survival::rules::Difficulty::Hard => "hard",
            },
            packs: global.packs.selected_sources(),
            packs_applied: global.packs.applied(),
        }
    }
}
