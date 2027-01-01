//! Whether the server still answers its console under the load of a step.

use serde_json::{Value, json};

use super::{COMMAND_MAX_S, COMMAND_TIMEOUT_S, Target, bench_json, round};

/// How long the server took to answer a console command (`tick query`) under the step's load:
/// `{seconds}`, or `{error}` when it did not answer within [`COMMAND_TIMEOUT_S`]. Soulshale's
/// through its console (the answer's log line), the references' through RCON; the proxies and
/// Pumpkin are not asked.
pub(super) fn command_latency(host: &str, target: Target) -> Value {
    let regex = match target {
        Target::Paper | Target::Vanilla | Target::Folia => "-",
        // The translation key, or its English text when the server has the language data.
        Target::Soulshale => "commands.tick.status|commands.tick.query|Target tick rate: ",
        Target::Velocity | Target::SoulshaleProxy => return Value::Null,
    };
    let timeout = COMMAND_TIMEOUT_S.to_string();
    match bench_json(
        host,
        &["timed", target.name(), &timeout, regex, "tick", "query"],
    ) {
        Ok(v) => json!({ "seconds": round(v["seconds"].as_f64()) }),
        Err(e) => json!({ "error": e }),
    }
}

/// The steps of `run` whose console command took longer than [`COMMAND_MAX_S`] or got no
/// answer: admin commands have to stay usable under any load.
pub(super) fn slow_commands(run: &Value) -> Vec<String> {
    let server = run["server"].as_str().unwrap_or_default();
    let empty = Vec::new();
    run["steps"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .filter_map(|step| {
            let command = &step["command"];
            let problem = match command["seconds"].as_f64() {
                Some(s) if s <= COMMAND_MAX_S => return None,
                Some(s) => format!("took {s} s (at most {COMMAND_MAX_S} s)"),
                None => format!(
                    "got no answer: {}",
                    command["error"].as_str().unwrap_or("not measured")
                ),
            };
            Some(format!(
                "{server} at {} players: the console command `tick query` {problem}",
                step["target"]
            ))
        })
        .collect()
}
