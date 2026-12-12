//! Differential check of the entity lanes (`performance.region-threading.entity-lanes`): the
//! same world ticks once serially and once in lane rounds on 2, 4 and 8 threads, with and
//! without shaking the runners' timing, and every run must end in the serial run's state with
//! no escape.
//!
//! [`check`] runs groups of mobs; [`check_players`] adds a player to every group (with a
//! chest it opens, mobs it fights, pearls it throws, a boat it rides, villagers it trades with
//! in the villages, beehives elsewhere; some players die or are kicked) and also compares
//! every player's state and the bytes each player's connection got, with what differs between
//! runs by itself normalised as in [`crate::stream_identity`] (criteria times, sound seeds) and
//! joins at the world spawn without its random offset.
//!
//! Every run listens to every event kind ([`crate::walk_events::EveryKind`]): a round that asks
//! for a kind whose flag says it cannot fire in the walk fails the check.

use std::fmt::Write as _;

use serde_json::{Value, json};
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

/// Runs the mob world serially and as `runs` for `ticks` ticks; the summary on success.
pub fn check(runs: &[Run], ticks: u32) -> Result<String, String> {
    compare(&mob_world(ticks, false), runs, ticks)
}

/// Runs the world with players serially and as `runs` for `ticks` ticks; the summary on
/// success.
pub fn check_players(runs: &[Run], ticks: u32) -> Result<String, String> {
    compare(&mob_world(ticks, true), runs, ticks)
}

/// The serial run of `scenario` against each of `runs`.
fn compare(scenario: &Value, runs: &[Run], ticks: u32) -> Result<String, String> {
    let serial = run(
        scenario,
        Run {
            helpers: 0,
            shake: false,
        },
    )?;
    if serial.rounds != soulshale_server::LaneStats::default() {
        return Err(format!(
            "the serial run ran lane rounds: {:?}",
            serial.rounds
        ));
    }
    let mut summary = format!(
        "{} entities, {} connections after {ticks} ticks",
        serial.entities.len(),
        serial.streams.len()
    );
    for &lanes in runs {
        let outcome = run(scenario, lanes)?;
        if outcome.escapes > 0 {
            return Err(format!("{lanes:?}: {} escapes", outcome.escapes));
        }
        // The players' ticks run in rounds too when there are players (connections).
        let has_players = !serial.streams.is_empty();
        let rounds = outcome.rounds;
        if rounds.walk_rounds < u64::from(ticks) / 2
            || (has_players && rounds.player_rounds < u64::from(ticks) / 2)
        {
            return Err(format!(
                "{lanes:?}: too few lane rounds in {ticks} ticks: {rounds:?}"
            ));
        }
        first_difference(
            &format!("{lanes:?} entities"),
            &serial.entities,
            &outcome.entities,
        )?;
        for ((name, serial), (_, lane)) in serial.streams.iter().zip(&outcome.streams) {
            first_difference(&format!("{lanes:?} packets to {name}"), serial, lane)?;
        }
        if serial.streams.len() != outcome.streams.len() {
            return Err(format!("{lanes:?}: other connections"));
        }
        let _ = write!(
            summary,
            "; identical with {lanes:?} ({} walk and {} player rounds)",
            outcome.rounds.walk_rounds, outcome.rounds.player_rounds
        );
    }
    Ok(summary)
}

/// `Err` with the first difference of two lists.
fn first_difference<T: PartialEq + std::fmt::Debug>(
    what: &str,
    serial: &[T],
    lanes: &[T],
) -> Result<(), String> {
    if serial == lanes {
        return Ok(());
    }
    let first = serial
        .iter()
        .zip(lanes)
        .position(|(a, b)| a != b)
        .unwrap_or(serial.len().min(lanes.len()));
    Err(format!(
        "{what} differ from the serial run: {} vs {} entries, first difference at {first}:\n\
         {:?}\n{:?}",
        serial.len(),
        lanes.len(),
        serial.get(first),
        lanes.get(first)
    ))
}

/// What a run ends in, and its lane rounds and escapes.
struct Outcome {
    /// The observed entities (players with their state), one line each.
    entities: Vec<String>,
    /// Per player connection: every packet body it got.
    streams: Vec<(String, Vec<Vec<u8>>)>,
    rounds: soulshale_server::LaneStats,
    escapes: u64,
}

/// The scenario: groups of mobs on a grid; with `players` a player in every group and what
/// it does, villages and beehives.
fn mob_world(ticks: u32, players: bool) -> Value {
    let kinds = [
        "zombie", "cow", "sheep", "chicken", "pig", "skeleton", "rabbit", "wolf", "fox", "slime",
        "spider", "creeper",
    ];
    let mut entities = Vec::new();
    let mut actions = Vec::new();
    for gx in 0..GROUPS {
        for gz in 0..GROUPS {
            for i in 0..24 {
                let x = gx * SPACING + 112 + (i % 6) * 5;
                let z = gz * SPACING + 112 + (i / 6) * 5;
                let kind = kinds[usize::try_from(i + gx + gz).unwrap_or(0) % kinds.len()];
                entities.push(json!({
                    "name": format!("m{gx}{gz}{i}"),
                    "type": format!("minecraft:{kind}"),
                    "pos": [f64::from(x) + 0.5, -60.0, f64::from(z) + 0.5],
                    "seed": i + 100 * (gx * GROUPS + gz),
                }));
            }
            if players {
                player_group(gx, gz, &mut entities, &mut actions);
            }
        }
    }
    let mut scenario = json!({
        "description": "lane identity",
        "time": 18000,
        "difficulty": "normal",
        "dimensions": true,
        "profile": "vanilla",
        "config": "\n[performance.region-threading]\nentity-lanes = true\n",
        "region": [[0, -64, 0], [SIDE - 1, -50, SIDE - 1]],
        "ticks": ticks,
        "entities": entities,
        "actions": actions,
    });
    if players {
        scenario["client_view"] = json!(true);
        scenario["player_state"] = json!(true);
        scenario["progress_state"] = json!(true);
        scenario["rules"] = json!({"respawn_radius": "0"});
    }
    scenario
}

/// The player of group `gx`, `gz` and what it does: it opens a chest, hits a mob, throws a
/// pearl, trades in a village (every third group; the others with a beehive have bees), walks
/// away, gets into a boat; some die, some are kicked.
fn player_group(gx: i32, gz: i32, entities: &mut Vec<Value>, actions: &mut Vec<Value>) {
    let (bx, bz) = (gx * SPACING + 112, gz * SPACING + 112);
    let group = gx * GROUPS + gz;
    let name = format!("p{gx}{gz}");
    let o = u32::try_from(group).unwrap_or(0);
    entities.push(json!({
        "name": name,
        "type": "minecraft:player",
        "pos": [f64::from(bx + 12) + 0.5, -60.0, f64::from(bz + 12) + 0.5],
        "seed": 900 + group,
        "inventory": [[0, "minecraft:iron_sword", 1], [1, "minecraft:ender_pearl", 16],
                      [2, "minecraft:bread", 8], [3, "minecraft:emerald", 32]],
    }));
    let chest = [bx + 14, -60, bz + 12];
    let mut act = |tick: u32, op: Value| {
        let mut op = op;
        op["tick"] = json!(tick + o);
        actions.push(op);
    };
    act(
        1,
        json!({"op": "command", "command": format!(
        "setblock {} {} {} minecraft:chest{{Items:[{{Slot:0b,id:\"minecraft:apple\",count:5}}]}}",
        chest[0], chest[1], chest[2])}),
    );
    // A boat with a known UUID (boats are no scenario entities).
    let boat = format!("uuid:{:x}", (u128::from(o) << 32) | 1);
    act(
        1,
        json!({"op": "command", "command": format!(
            "summon minecraft:oak_boat {} -60 {} {{UUID:[I;0,0,{o},1]}}", bx + 18, bz + 18)}),
    );
    act(
        3,
        json!({"op": "use", "entity": name, "pos": chest, "face": "up", "item": "minecraft:air"}),
    );
    act(
        15,
        json!({"op": "attack_entity", "entity": name, "target": format!("m{gx}{gz}0")}),
    );
    act(
        25,
        json!({"op": "use_item", "entity": name, "item": "minecraft:ender_pearl", "count": 1}),
    );
    match group % 3 {
        0 => {
            village(gx, gz, entities, actions);
            let mut op = json!({"op": "interact", "entity": name, "target": format!("v{gx}{gz}0")});
            op["tick"] = json!(40 + o);
            actions.push(op);
        }
        1 => hive(gx, gz, entities, actions),
        _ => {}
    }
    let mut act = |tick: u32, op: Value| {
        let mut op = op;
        op["tick"] = json!(tick + o);
        actions.push(op);
    };
    act(
        60,
        json!({"op": "command", "command": format!("tp {name} {} -60 {}", bx + 40, bz + 30)}),
    );
    act(
        70,
        json!({"op": "command", "command": format!("tp {name} {} -60 {}", bx + 18, bz + 18)}),
    );
    act(
        72,
        json!({"op": "interact", "entity": name, "target": boat}),
    );
    if group % 4 == 1 {
        act(
            120,
            json!({"op": "command", "command": format!("kill {name}")}),
        );
    }
    if group % 4 == 2 {
        act(
            150,
            json!({"op": "command", "command": format!("kick {name}")}),
        );
    }
}

/// A village of group `gx`, `gz`: beds, job sites and villagers.
fn village(gx: i32, gz: i32, entities: &mut Vec<Value>, actions: &mut Vec<Value>) {
    let (bx, bz) = (gx * SPACING + 112, gz * SPACING + 136);
    for i in 0..3 {
        let x = bx + i * 4;
        for (dz, part) in [(0, "foot"), (1, "head")] {
            actions.push(json!({"tick": 1, "op": "command", "command": format!(
                "setblock {x} -60 {} minecraft:red_bed[facing=south,part={part}]", bz + dz)}));
        }
        let site = ["composter", "lectern", "smithing_table"][usize::try_from(i).unwrap_or(0)];
        actions.push(json!({"tick": 1, "op": "command",
            "command": format!("setblock {x} -60 {} minecraft:{site}", bz + 4)}));
        entities.push(json!({
            "name": format!("v{gx}{gz}{i}"),
            "type": "minecraft:villager",
            "pos": [f64::from(x) + 0.5, -60.0, f64::from(bz + 2) + 0.5],
            "seed": 700 + 10 * (gx * GROUPS + gz) + i,
        }));
    }
}

/// A beehive with bees and flowers in group `gx`, `gz`.
fn hive(gx: i32, gz: i32, entities: &mut Vec<Value>, actions: &mut Vec<Value>) {
    let (bx, bz) = (gx * SPACING + 136, gz * SPACING + 136);
    actions.push(json!({"tick": 1, "op": "command", "command": format!(
        "setblock {bx} -60 {bz} minecraft:beehive[facing=south]")}));
    for i in 0..4 {
        actions.push(json!({"tick": 1, "op": "command", "command": format!(
            "setblock {} -60 {} minecraft:dandelion", bx + 3 + i, bz + 3)}));
    }
    for i in 0..3 {
        entities.push(json!({
            "name": format!("bee{gx}{gz}{i}"),
            "type": "minecraft:bee",
            "pos": [f64::from(bx + i) + 0.5, -59.0, f64::from(bz + 2) + 0.5],
            "seed": 800 + 10 * (gx * GROUPS + gz) + i,
        }));
    }
}

fn run(scenario: &Value, lanes: Run) -> Result<Outcome, String> {
    let scenario = Scenario::parse("lane_identity", &scenario.to_string())?;
    let scheduler = Box::new(GangThreads {
        helpers: lanes.helpers,
        shake: lanes.shake,
    });
    let mut world = ServerWorld::with_scheduler(&scenario.world, scheduler)?;
    // Rounds whenever anything can tick apart: the scenario is smaller than a round needs to
    // pay off.
    world.set_lane_min_units(1);
    let kinds = std::sync::Arc::new(crate::walk_events::EveryKind::default());
    let hooks: std::sync::Arc<dyn soulshale_game::hooks::GameHooks + Send> = kinds.clone();
    world.set_game_hooks(&hooks);
    world.settle_light();
    world.add_entities(&scenario.entities, 0)?;
    world.settle_light();
    // Entity seeds from a stream, so that every run creates the same entities.
    soulshale_game::mob::set_entity_seed_stream(Some(1));
    soulshale_base::order::set_shake(lanes.shake.then_some(7));
    let mut streams: Vec<(String, Vec<Vec<u8>>)> = Vec::new();
    let mut take_streams = |world: &ServerWorld| {
        for (name, bodies) in world.take_streams() {
            let bodies = bodies.into_iter().map(crate::stream_identity::normalise);
            match streams.iter_mut().find(|(n, _)| *n == name) {
                Some((_, all)) => all.extend(bodies),
                None => streams.push((name, bodies.collect())),
            }
        }
    };
    let ticked = tick(&mut world, &scenario, &mut take_streams);
    soulshale_base::order::set_shake(None);
    ticked?;
    let unflagged = kinds.unflagged();
    if !unflagged.is_empty() {
        return Err(format!(
            "{lanes:?}: rounds asked for event kinds without their walk flag: {}",
            unflagged.join(", ")
        ));
    }
    let mut obs = Vec::new();
    world.entities(
        BlockPos::new(-64, -64, -64),
        BlockPos::new(SIDE + 64, 0, SIDE + 64),
        &mut obs,
    );
    let rounds = world.lane_rounds();
    let escapes = rounds.escapes;
    Ok(Outcome {
        entities: obs.iter().map(|e| format!("{e:?}")).collect(),
        streams,
        rounds,
        escapes,
    })
}

/// Ticks `scenario` with its actions before their ticks; `streams` takes the packets after
/// every tick.
fn tick(
    world: &mut ServerWorld,
    scenario: &Scenario,
    streams: &mut impl FnMut(&ServerWorld),
) -> Result<(), String> {
    let mut actions: Vec<&crate::scenario::Op> = scenario.actions.iter().collect();
    actions.sort_by_key(|a| a.tick);
    let mut actions = actions.into_iter().peekable();
    for tick in 1..=scenario.ticks {
        let mut acted = false;
        while let Some(op) = actions.next_if(|a| a.tick <= tick) {
            crate::runner::apply_action(world, scenario, op, &mut Vec::new())?;
            acted = true;
        }
        if acted {
            world.settle_light();
        }
        world.step();
        streams(world);
    }
    Ok(())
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
