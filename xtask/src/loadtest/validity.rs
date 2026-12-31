//! Whether a ramp step measured the server at the work it was meant to do.

use serde_json::Value;

/// Load bots busier than this share (in percent) of each of their CPUs cannot drive more
/// players: what a step then measures is the load generator.
pub(crate) const BOTS_SATURATED_PERCENT: f64 = 90.0;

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
        return Some(format!("only {players} of {target} bots online"));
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
