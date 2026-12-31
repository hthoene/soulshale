//! Two revisions of the server with the same input, compared tick by tick (`cargo xtask same`):
//! the proof that an optimisation changes nothing.
//!
//! Each revision builds its own recorder (the binary `same`). It runs a scenario
//! ([`crate::scenario`]: one of the large [`scenes`] or any file of `scenarios/`) and writes one
//! line per tick: the tick and a hash per [`PARTS`] entry of everything [`state`] observes, in
//! every dimension and every loaded chunk. `cargo xtask same` reads the lines of both recorders
//! side by side and stops at the first difference. Then both run again up to that tick and write
//! its state in full ([`Options::full`]), one `part`, `key` and `value` per line.
//!
//! The recorder stops the clocks ([`soulshale_platform::time::stepped`]) and moves them by 50 ms
//! per tick. Without that a run does not repeat itself: seeds are taken from the time, the
//! `balanced` profile limits item uses and movement by the time between packets, and work with a
//! time budget (chunks, saving) stops where the machine is slow. Chunks load in the tick that
//! asks for them ([`crate::server_world`]).

pub mod scenes;
mod state;

use std::fmt::Write as _;
use std::time::Duration;

pub use state::PARTS;

use soulshale_platform::time::stepped;

use crate::runner;
use crate::scenario::Scenario;
use crate::server_world::ServerWorld;
use crate::stream_identity::PhaseThreads;
use crate::world::{Execution, ScenarioWorld};

/// The version of what a recorder writes: `cargo xtask same` compares only equal ones. Raise it
/// when [`state`] observes more, less or in another way.
pub const FORMAT: u32 = 1;

/// How far the clocks move per tick.
const TICK: Duration = Duration::from_millis(50);

/// How a recorder runs.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Threads of the tick phases (1: all on the tick thread, nothing worked out ahead).
    pub threads: usize,
    /// The tick to write in full, after which the run ends.
    pub full: Option<u32>,
}

/// Runs `scenario` and gives `out` a line per tick: the tick and the hashes of [`PARTS`]; with
/// [`Options::full`] also that tick's state. The run ends when `out` returns `false`.
pub fn record(
    scenario: &Scenario,
    options: Options,
    out: &mut dyn FnMut(&str) -> bool,
) -> Result<(), String> {
    stepped::start();
    let mut spec = scenario.world.clone();
    let mut world: Box<dyn ScenarioWorld> = if spec.dimensions {
        // The players' clients take their packets, and the tick count starts at 0.
        (spec.client_view, spec.client_packets) = (true, true);
        Box::new(if options.threads > 1 {
            ServerWorld::with_scheduler(&spec, Box::new(PhaseThreads::new(options.threads - 1)))?
        } else {
            ServerWorld::new(&spec)?
        })
    } else {
        crate::game_world::GameWorld::factory(&spec, Execution::Serial)
    };
    let mut observer = state::Observer::default();
    runner::drive(world.as_mut(), scenario, &mut |world, tick, feedback| {
        let last = options.full == Some(tick);
        let mut text = last.then(String::new);
        let hashes = observer.observe(world, &feedback, text.as_mut())?;
        let mut line = tick.to_string();
        for hash in hashes {
            let _ = write!(line, " {hash:x}");
        }
        let more = out(&line);
        if let Some(text) = text {
            text.lines().all(&mut *out);
        }
        stepped::advance(TICK);
        Ok(more && !last)
    })
}
