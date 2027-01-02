//! Chunk jobs that may never end: a plugin's generator may hang. What waits for such a chunk while
//! the server runs (an arriving entity, the light a save waits for) goes on without it after
//! [`Limits::steps`](super::limits::Limits), so that the worlds are saved all the same.

use soulshale_base::ChunkPos;
use soulshale_platform::time::{Duration, Instant, now};

use super::levels::{FULL_LEVEL, MAX_LEVEL};
use super::{Chunks, system::ChunkSystem};

/// How often the running steps are looked through while something waits.
const LOOK: Duration = Duration::from_secs(1);

/// The shortest time between two reports of one world.
const TELL: Duration = Duration::from_mins(10);

/// What is known of the jobs that do not end. Looked at only while something waits.
#[derive(Debug, Default)]
pub(super) struct Held {
    /// The chunks whose step runs for too long, and when they were looked for.
    overdue: Vec<ChunkPos>,
    looked: Option<Instant>,
    /// How many jobs had ended ([`ChunkSystem::ended`]), and since when none has.
    quiet: Option<(u64, Instant)>,
    /// That number when something gave up because none ended: until one does, nothing waits again.
    gave_up: Option<u64>,
    /// Since when the save round waits for light.
    light_since: Option<Instant>,
    /// The chunk reported last, and when.
    told: Option<(ChunkPos, Instant)>,
    /// The chunk to report ([`Chunks::take_held_up`]).
    to_tell: Option<ChunkPos>,
}

impl Held {
    /// The save round waits for light from now on.
    pub(super) fn light_awaited(&mut self) {
        self.light_since = Some(now());
    }

    /// Updates what is known of the jobs; whether none has ended for `limit`.
    fn look(&mut self, system: &ChunkSystem, limit: Duration) -> bool {
        let now = now();
        if (self.looked).is_none_or(|last| now.saturating_duration_since(last) >= LOOK) {
            self.looked = Some(now);
            self.overdue = system.overdue_steps(limit);
        }
        let running = system.in_flight > 0 || !system.relighting.is_empty();
        let quiet = (self.quiet)
            .filter(|&(ended, _)| ended == system.ended && running)
            .unwrap_or((system.ended, now));
        self.quiet = Some(quiet);
        now.saturating_duration_since(quiet.1) >= limit
    }

    /// Something goes on without `chunk`.
    fn tell(&mut self, chunk: ChunkPos) {
        let known = (self.told).is_some_and(|(told, at)| {
            self.overdue.contains(&told) || told == chunk || at.elapsed() < TELL
        });
        if !known {
            self.told = Some((chunk, now()));
            self.to_tell = Some(chunk);
        }
    }
}

impl Chunks {
    /// Whether what has waited for the chunks within `radius` of `center` since `waited` must not
    /// wait on: a step there, or one they need, runs for too long, or no job has ended for as long.
    /// A generator that is only slow may still bring them later.
    pub fn held_up(&mut self, center: ChunkPos, radius: i32, waited: Duration) -> bool {
        let limit = self.limits.steps;
        let Some(system) = &self.system else {
            return false;
        };
        let quiet = self.held.look(system, limit);
        let reach = radius + i32::from(MAX_LEVEL - FULL_LEVEL);
        let near = |pos: &&ChunkPos| {
            (pos.x - center.x).abs() <= reach && (pos.z - center.z).abs() <= reach
        };
        let held = &mut self.held;
        if let Some(&chunk) = held.overdue.iter().find(near) {
            held.tell(chunk);
            return true;
        }
        let gave_up = held.gave_up == Some(system.ended);
        if system.in_flight == 0 || !(gave_up || quiet && waited >= limit) {
            return false;
        }
        held.gave_up = Some(system.ended);
        held.tell(held.overdue.first().copied().unwrap_or(center));
        true
    }

    /// How long something waits at most for a chunk whose jobs do not end.
    pub fn longest_wait(&self) -> Duration {
        self.limits.steps
    }

    /// The chunk that [`Self::held_up`] or a save did not wait for, once for each that hangs.
    pub fn take_held_up(&mut self) -> Option<ChunkPos> {
        self.held.to_tell.take()
    }

    /// The encoding of a save found no thread: reports the step that may keep one.
    pub(super) fn tell_starved(&mut self, system: &ChunkSystem) {
        self.held.look(system, self.limits.steps);
        if let Some(&chunk) = self.held.overdue.first() {
            self.held.tell(chunk);
        }
    }

    /// Whether the save round must not wait for its light any longer: a job that does not end may
    /// keep the chunks it is for, or those of another world every thread.
    pub(super) fn light_held_up(&mut self, system: &ChunkSystem) -> bool {
        let limit = self.limits.steps;
        let held = &mut self.held;
        let quiet = held.look(system, limit);
        let waited = held.light_since.is_some_and(|at| at.elapsed() >= limit);
        if !waited || !(quiet || !held.overdue.is_empty()) {
            return false;
        }
        if let Some(&chunk) = held.overdue.first() {
            held.tell(chunk);
        }
        true
    }
}
