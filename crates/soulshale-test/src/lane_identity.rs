//! Differential check of the entity lanes (`performance.region-threading.entity-lanes`): the
//! same world ticks once serially and once in lane rounds on 2, 4 and 8 threads, with and
//! without shaking the runners' timing, and every run must end in the serial run's state with
//! no escape.

use std::fmt::Write as _;

use soulshale_base::BlockPos;
use soulshale_server::{Job, Scheduler};

use crate::scenario::Scenario;
use crate::server_world::ServerWorld;
use crate::world::ScenarioWorld as _;

/// Groups of mobs on a grid this far apart: far enough that their reach never meets.
const SPACING: i32 = 256;
/// Groups per side.
const GROUPS: i32 = 3;
const SIDE: i32 = GROUPS * SPACING;

/// A run of the check: helper threads besides the world's and whether runners are shaken.
#[derive(Clone, Copy, Debug)]
pub struct Run {
    pub helpers: usize,
    pub shake: bool,
}

/// Runs the world serially and as `runs` for `ticks` ticks; the summary on success.
pub fn check(runs: &[Run], ticks: u32) -> Result<String, String> {
    let serial = run(
        Run {
            helpers: 0,
            shake: false,
        },
        ticks,
    )?;
    if serial.rounds != 0 {
        return Err(format!("the serial run ran {} lane rounds", serial.rounds));
    }
    let mut summary = format!("{} entities after {ticks} ticks", serial.entities.len());
    for &lanes in runs {
        let outcome = run(lanes, ticks)?;
        if outcome.escapes > 0 {
            return Err(format!("{lanes:?}: {} escapes", outcome.escapes));
        }
        if outcome.rounds < u64::from(ticks) / 2 {
            return Err(format!(
                "{lanes:?}: only {} lane rounds in {ticks} ticks",
                outcome.rounds
            ));
        }
        if outcome.entities != serial.entities {
            let first = serial
                .entities
                .iter()
                .zip(&outcome.entities)
                .position(|(a, b)| a != b)
                .unwrap_or(serial.entities.len().min(outcome.entities.len()));
            return Err(format!(
                "{lanes:?} differs from the serial run: {} vs {} entities, first difference \
                 at {first}:\n{:?}\n{:?}",
                serial.entities.len(),
                outcome.entities.len(),
                serial.entities.get(first),
                outcome.entities.get(first)
            ));
        }
        let _ = write!(
            summary,
            "; identical with {lanes:?} ({} rounds)",
            outcome.rounds
        );
    }
    Ok(summary)
}

/// The observed entities, one line each, and the lane rounds and escapes.
struct Outcome {
    entities: Vec<String>,
    rounds: u64,
    escapes: u64,
}

fn run(lanes: Run, ticks: u32) -> Result<Outcome, String> {
    let kinds = [
        "zombie", "cow", "sheep", "chicken", "pig", "skeleton", "rabbit", "wolf", "fox", "slime",
        "spider", "creeper",
    ];
    let mut entities = Vec::new();
    for gx in 0..GROUPS {
        for gz in 0..GROUPS {
            for i in 0..24 {
                let x = gx * SPACING + 112 + (i % 6) * 5;
                let z = gz * SPACING + 112 + (i / 6) * 5;
                let kind = kinds[usize::try_from(i + gx + gz).unwrap_or(0) % kinds.len()];
                entities.push(serde_json::json!({
                    "name": format!("m{gx}{gz}{i}"),
                    "type": format!("minecraft:{kind}"),
                    "pos": [f64::from(x) + 0.5, -60.0, f64::from(z) + 0.5],
                    "seed": i + 100 * (gx * GROUPS + gz),
                }));
            }
        }
    }
    let text = serde_json::json!({
        "description": "lane identity",
        "time": 18000,
        "difficulty": "normal",
        "dimensions": true,
        "profile": "vanilla",
        "config": "\n[performance.region-threading]\nentity-lanes = true\n",
        "region": [[0, -64, 0], [SIDE - 1, -50, SIDE - 1]],
        "ticks": ticks,
        "entities": entities,
    });
    let scenario = Scenario::parse("lane_identity", &text.to_string())?;
    let scheduler = Box::new(GangThreads {
        helpers: lanes.helpers,
        shake: lanes.shake,
    });
    let mut world = ServerWorld::with_scheduler(&scenario.world, scheduler)?;
    world.settle_light();
    world.add_entities(&scenario.entities, 0)?;
    world.settle_light();
    // Entity seeds from a stream, so that every run creates the same entities.
    soulshale_game::mob::set_entity_seed_stream(Some(1));
    soulshale_base::order::set_shake(lanes.shake.then_some(7));
    for _ in 0..ticks {
        world.step();
    }
    soulshale_base::order::set_shake(None);
    let mut obs = Vec::new();
    world.entities(
        BlockPos::new(-64, -64, -64),
        BlockPos::new(SIDE + 64, 0, SIDE + 64),
        &mut obs,
    );
    let (rounds, escapes) = world.lane_rounds();
    Ok(Outcome {
        entities: obs.iter().map(|e| format!("{e:?}")).collect(),
        rounds,
        escapes,
    })
}

/// Phase helpers for lane rounds in tests: urgent jobs run at once on the calling thread, and
/// every job of a gang (a lane runner) on a thread of its own, shaken if asked.
#[derive(Debug)]
pub struct GangThreads {
    pub helpers: usize,
    pub shake: bool,
}

impl Scheduler for GangThreads {
    fn workers(&self) -> usize {
        0
    }
    fn phase_helpers(&self) -> usize {
        self.helpers
    }
    fn spawn_urgent(&self, job: Job) {
        job();
    }
    fn spawn_background(&self, _priority: u32, job: Job) {
        job();
    }
    fn reserve_gang(&self, want: usize) -> usize {
        want.min(self.helpers)
    }
    fn spawn_gang(&self, jobs: Vec<Job>, _reserved: usize) {
        for (i, job) in jobs.into_iter().enumerate() {
            let shake = self.shake.then_some(i as u64 + 11);
            std::thread::spawn(move || {
                soulshale_base::order::set_shake(shake);
                job();
            });
        }
    }
    fn help(&self) -> bool {
        false
    }
    fn spawn_thread(
        &self,
        name: String,
        body: Job,
    ) -> std::io::Result<std::thread::JoinHandle<()>> {
        std::thread::Builder::new().name(name).spawn(body)
    }
    fn shutdown(&self) {}
}
