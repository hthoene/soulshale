//! Whether a ramp step measured the server at the work it was meant to do.

use serde_json::Value;

/// Load bots busier than this share (in percent) of each of their CPUs cannot drive more
/// players: what a step then measures is the load generator.
pub(crate) const BOTS_SATURATED_PERCENT: f64 = 90.0;

/// A tick this long (ms) while players time out: the server was the one that did not keep up.
const STALLED_TICK_MS: f64 = 1000.0;

/// Why the server itself, not the load bots, kept a ramp step from its players, `None` when that
/// is not proven: it stopped, or it timed out most of the missing players while it had ticks of
/// over a second and the bots had CPU to spare. Such a step is the server's limit, a result.
/// Works on raw and on compact steps.
pub(crate) fn server_limit(step: &Value, bot_cpus: Option<f64>) -> Option<String> {
    let target = step["target"].as_u64()?;
    let players = step["players"].as_u64().unwrap_or(0);
    if players.saturating_mul(100) >= target.saturating_mul(95) {
        return None;
    }
    if step["server_stopped"] == true {
        return Some("the server stopped".to_owned());
    }
    let most = |values: [&Value; 3]| values.iter().filter_map(|v| v.as_f64()).reduce(f64::max);
    let used = most([
        &step["ramp_bots_cpu_percent"],
        &step["bots_cpu_percent"],
        &step["bots"]["cpu_percent"],
    ]);
    let busy = bot_cpus
        .filter(|c| *c > 0.0)
        .zip(used)
        .is_some_and(|(cpus, used)| used >= BOTS_SATURATED_PERCENT * cpus);
    if busy || step["bots_saturated"].is_string() || step["bots_ended"].is_string() {
        return None;
    }
    let timed_out = step["errors"]["kicked: disconnect.timeout"]
        .as_u64()
        .unwrap_or(0);
    let tick = most([&step["mspt"]["max"], &step["ramp_mspt_max"], &Value::Null])?;
    (tick >= STALLED_TICK_MS && timed_out.saturating_mul(2) >= target - players).then(|| {
        format!("the server timed out {timed_out} players, its longest tick took {tick:.0} ms")
    })
}

/// Why a ramp step is no comparable measurement of the server, `None` when it is one: the world
/// around the bots was not loaded in time ([`super::whole_view`]), fewer than 95 % of its bots were online, or the bots used (almost) all of their
/// `bot_cpus` CPUs while it was measured (they then read, answer and move late, which shows as
/// server MSPT). Such a step is never compared nor counted as the server's capacity. Works on
/// raw steps of [`super::ramp`] and on the compact steps of the published results (`invalid` kept).
pub(crate) fn step_invalid(step: &Value, bot_cpus: Option<f64>) -> Option<String> {
    if let Some(why) = step["invalid"].as_str() {
        return Some(why.to_owned());
    }
    let target = step["target"].as_u64()?;
    let players = step["players"].as_u64().unwrap_or(0);
    if players.saturating_mul(100) < target.saturating_mul(95) {
        let why = server_limit(step, bot_cpus).map_or(String::new(), |why| format!(": {why}"));
        return Some(format!("only {players} of {target} bots online{why}"));
    }
    if step["whole_view"] == false {
        let missing = step["view_missing_percent"]
            .as_f64()
            .or_else(|| step["bots"]["view_missing_percent"].as_f64())
            .map(|v| format!(", {v} % of the chunks in view were missing"));
        return Some(format!(
            "the bots did not get all their chunks in time{}",
            missing.unwrap_or_default()
        ));
    }
    if let Some(why) = step["bots_saturated"].as_str() {
        return Some(why.to_owned());
    }
    let cpus = bot_cpus.filter(|c| *c > 0.0)?;
    let used = step["bots_cpu_percent"]
        .as_f64()
        .or_else(|| step["bots"]["cpu_percent"].as_f64())?;
    (used >= BOTS_SATURATED_PERCENT * cpus)
        .then(|| format!("the load bots used {used:.0} % of their {cpus} CPUs"))
}

/// The most players of a valid step ([`step_invalid`]) whose MSPT p95 stayed under `ms`.
pub(crate) fn max_players_under(steps: &[Value], ms: f64, bot_cpus: Option<f64>) -> u64 {
    steps
        .iter()
        .filter(|s| step_invalid(s, bot_cpus).is_none())
        .filter(|s| s["mspt"]["p95"].as_f64().is_some_and(|p| p < ms))
        .filter_map(|s| s["players"].as_u64())
        .max()
        .unwrap_or(0)
}

#[test]
fn a_server_that_times_its_players_out_reached_its_limit() {
    use serde_json::json;

    let step = json!({"target": 100, "players": 18, "mspt": {"max": 10897.6},
        "ramp_bots_cpu_percent": 4.3, "errors": {"kicked: disconnect.timeout": 81}});
    assert!(server_limit(&step, Some(2.0)).is_some());
    let with = |key: &str, value: Value| {
        let mut other = step.clone();
        other[key] = value;
        server_limit(&other, Some(2.0))
    };
    // Lost bots without a stalled server, or with busy bots, may be the load generator's fault.
    assert_eq!(with("mspt", json!({"max": 60.0})), None);
    assert_eq!(with("ramp_bots_cpu_percent", json!(190.0)), None);
    assert_eq!(with("errors", json!({"connection closed": 82})), None);
    assert_eq!(with("players", json!(97)), None);
    assert!(with("server_stopped", json!(true)).is_some());
}
