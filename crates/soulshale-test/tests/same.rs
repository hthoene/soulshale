//! The recorder of `cargo xtask same` ([`soulshale_test::same`]) repeats itself and sees one
//! more random draw in the tick it happens.

use std::path::Path;
use std::process::Command;

const TICKS: usize = 60;

/// The lines of a run in a pen of animals, in a process of its own (the clocks and the seeds
/// belong to the process); `extra` is one more action.
fn lines(name: &str, threads: &str, extra: &str) -> Vec<String> {
    let scenario = format!(
        r#"{{"dimensions": true, "ticks": {TICKS}, "region": [[0, -61, 0], [15, -56, 15]],
            "entities": [
                {{"type": "minecraft:player", "name": "steve", "client": true, "pos": [8.5, -60.0, 8.5]}},
                {{"type": "minecraft:cow", "name": "cow", "seed": 1, "pos": [4.5, -60.0, 4.5]}},
                {{"type": "minecraft:chicken", "name": "hen", "seed": 2, "pos": [10.5, -60.0, 5.5]}}],
            "actions": [{extra}]}}"#
    );
    let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("same-{name}.json"));
    std::fs::write(&file, scenario).expect("the scenario is written");
    let out = Command::new(env!("CARGO_BIN_EXE_same"))
        .arg("record")
        .arg(&file)
        .args(["--profile", "balanced", "--threads", threads])
        .output()
        .expect("the recorder runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().map(str::to_owned).collect()
}

#[test]
fn a_run_repeats_itself_and_one_more_random_draw_shows() {
    let run = lines("serial", "1", "");
    assert_eq!(run.len(), TICKS + 1);
    assert_eq!(run, lines("threads", "4", ""));
    let extra = r#"{"tick": 30, "op": "command", "command": "random value 1..2"}"#;
    let drawn = lines("drawn", "1", extra);
    let first = run.iter().zip(&drawn).position(|(a, b)| a != b);
    assert_eq!(first, Some(30));
}
