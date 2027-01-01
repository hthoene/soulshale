//! The results of replayed sessions: their text, their `sessions.jsonl` lines and the table of
//! the summary.

use std::fmt::Write as _;

use soulshale_test::session::NotComparable;

use super::{Outcome, Segment, verdict};

/// The result text of the session segment `segment` (`marks`: the session's marks).
pub(super) fn session_text(outcome: &Outcome, segment: &Segment, marks: Option<&String>) -> String {
    // Ticks from the session's start.
    let offset = segment.start.tick;
    let mut result = match &outcome {
        Outcome::Same => "replays equal".to_owned(),
        Outcome::VanillaError(e) => {
            format!("Vanilla rejects it: {}", e.lines().next().unwrap_or(""))
        }
        Outcome::RecorderError(e) => {
            format!(
                "not compared, the Vanilla recorder failed: {}",
                e.lines().next().unwrap_or("")
            )
        }
        Outcome::Diverges(t, sig, _) => {
            format!("diverges at tick {}: {sig}", offset + u64::from(*t))
        }
        Outcome::SoulshaleError(e) => {
            format!("Soulshale fails: {}", e.lines().next().unwrap_or(""))
        }
        Outcome::Strays(e) => format!("not compared, the replay strays: {e}"),
        Outcome::MissingMob(e) => format!("not comparable: {e}"),
        Outcome::BuildFails(e) => format!("not compared, the build does not work in Vanilla: {e}"),
    };
    if segment.resyncs > 0 {
        result = format!(
            "after resync {} at tick {offset}: {result}",
            segment.resyncs
        );
    }
    if let Some(marks) = marks {
        result = format!("{result} ({marks})");
    }
    if !segment.bedrock.is_empty() {
        result = format!(
            "{result} (Bedrock players not compared: {})",
            segment.bedrock.join(", ")
        );
    }
    if let Some(nc) = &segment.not_comparable {
        // Ticks from the session's start count from 1.
        result = format!(
            "{result} (not compared from tick {} for {} ticks, changed outside the recording: {})",
            nc.tick + 1,
            nc.ticks,
            nc.what
        );
    }
    result
}

/// The `sessions.jsonl` line of a segment that starts at an untracked change.
pub(super) fn not_comparable_line(name: &str, segment: &Segment, text: &str) -> String {
    serde_json::json!({
        "session": segment.dir.display().to_string(),
        "scenario": name,
        "segment": segment.index,
        "start": segment.start.tick,
        "end": segment.end,
        "resyncs": 0,
        "result": "not-comparable",
        "divergence_tick": null,
        "signature": null,
        "text": text,
        "bedrock_players": segment.bedrock,
        "not_comparable": segment.not_comparable.as_ref().map(NotComparable::json),
    })
    .to_string()
}

/// The lines of a divergence's diff in its `sessions.jsonl` line.
const SESSION_DIFF_LINES: usize = 8;

/// The `sessions.jsonl` line (without the newline) of the session segment `segment`.
pub(super) fn session_line(
    name: &str,
    segment: &Segment,
    outcome: &Outcome,
    result: &str,
) -> String {
    let offset = segment.start.tick;
    let (kind, tick, signature, diff) = match &outcome {
        Outcome::Same => ("equal", None, None, &[][..]),
        // A replay that strays did not run as the session did: readers count it as failed.
        Outcome::VanillaError(_) | Outcome::Strays(_) | Outcome::BuildFails(_) => {
            ("vanilla-error", None, None, &[][..])
        }
        Outcome::MissingMob(_) => ("missing-mob", None, None, &[][..]),
        Outcome::RecorderError(_) => ("recorder-error", None, None, &[][..]),
        Outcome::Diverges(t, _, diff) => (
            "diverges",
            Some(offset + u64::from(*t)),
            verdict::finding_key(name, outcome),
            &diff[..diff.len().min(SESSION_DIFF_LINES)],
        ),
        Outcome::SoulshaleError(_) => ("soulshale-error", None, outcome.signature(), &[][..]),
    };
    serde_json::json!({
        "session": segment.dir.display().to_string(),
        "scenario": name,
        "segment": segment.index,
        "start": segment.start.tick,
        "end": segment.end,
        "resyncs": segment.resyncs,
        "result": kind,
        "divergence_tick": tick,
        "signature": signature,
        "text": result,
        "diff": diff,
        "bedrock_players": segment.bedrock,
        "not_comparable": segment.not_comparable.as_ref().map(NotComparable::json),
    })
    .to_string()
}

/// The table of the replayed sessions (if any) in the summary.
pub(super) fn session_table(summary: &mut String, sessions: &[(String, String)]) {
    if !sessions.is_empty() {
        summary.push_str("| session | result |\n|---|---|\n");
        for (name, result) in sessions {
            let result = result.replace('|', "\\|");
            let _ = writeln!(summary, "| {name} | {result} |");
        }
        summary.push('\n');
    }
}
