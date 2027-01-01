//! Checks of Vanilla's side of a scenario before it is compared: a replay whose players
//! stray from the session, a build that does not do what it expects.

use serde_json::Value;
use soulshale_test::follow::Mismatch;
use soulshale_test::trace::Trace;

use super::{Args, Outcome};

/// Makes the run's `found` folder and starts its `function.txt` afresh.
pub(super) fn prepare(out: &std::path::Path, found: &std::path::Path) {
    let _ = std::fs::create_dir_all(found);
    let _ = std::fs::remove_file(out.join("function.txt"));
}

/// The scenario's expectations on Vanilla's trace, written to `<out>/function.txt`: what
/// failed, if anything.
pub(super) fn works(args: &Args, name: &str, text: &str, expected: &Trace) -> Option<String> {
    let scenario: Value = serde_json::from_str(text).ok()?;
    let report = soulshale_test::expect::check(&scenario, expected)?;
    let line = if report.works() {
        format!("{name}: works in Vanilla; {}\n", report.facts.join(", "))
    } else {
        format!(
            "{name}: does not work in Vanilla: {}\n",
            report.failures.join("; ")
        )
    };
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(args.out.join("function.txt"));
    if let Ok(mut f) = file {
        let _ = std::io::Write::write_all(&mut f, line.as_bytes());
    }
    (!report.works()).then(|| report.failures.join("; "))
}

/// Where Vanilla's trace `expected` of the scenario `text` stops being the recorded session.
pub(super) fn stray(text: &str, expected: &Trace) -> Option<Mismatch> {
    let scenario: Value = serde_json::from_str(text).ok()?;
    let moves = soulshale_test::follow::stray(&scenario, expected).map(|s| Mismatch {
        tick: s.tick,
        text: s.to_string(),
        missing_mob: false,
    });
    moves
        .into_iter()
        .chain(soulshale_test::follow::encounter_mismatch(
            &scenario, expected,
        ))
        .min_by_key(|s| s.tick)
}

/// `outcome` for a replay whose player strays: a divergence or a Soulshale failure before the
/// stray stays, anything after it compares a session that did not happen. Where only the mob
/// that killed the player is missing, every divergence stays: a death that only one side has
/// must show.
pub(super) fn with_stray(outcome: Outcome, stray: Option<Mismatch>) -> Outcome {
    let Some(stray) = stray else {
        return outcome;
    };
    let stays = match &outcome {
        Outcome::Diverges(t, ..) => stray.missing_mob || *t < stray.tick,
        Outcome::SoulshaleError(_) => true,
        _ => false,
    };
    if stays {
        outcome
    } else if stray.missing_mob {
        Outcome::MissingMob(stray.text)
    } else {
        Outcome::Strays(stray.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_mob_hides_no_divergence() {
        let stray = |missing_mob| {
            Some(Mismatch {
                tick: 9,
                text: String::new(),
                missing_mob,
            })
        };
        let diverges = |tick| Outcome::Diverges(tick, String::new(), Vec::new());
        let result = |outcome, missing_mob| with_stray(outcome, stray(missing_mob));
        assert!(matches!(
            result(Outcome::Same, true),
            Outcome::MissingMob(_)
        ));
        assert!(matches!(result(diverges(9), true), Outcome::Diverges(..)));
        assert!(matches!(result(diverges(20), true), Outcome::Diverges(..)));
        assert!(matches!(result(diverges(20), false), Outcome::Strays(_)));
        assert!(matches!(result(Outcome::Same, false), Outcome::Strays(_)));
    }
}
