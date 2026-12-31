//! Seconds in which the host of a virtual machine took CPU time away from it (steal).
//!
//! The share over a whole run ([`super::load_window`]) hides short losses: a few seconds a minute
//! stay under its limit and still decide the longest tick. This looks at every second of a
//! measurement window instead. The window counts all the same, a repeated one would meet the
//! next loss; it is marked, with the tick times outside those seconds next to its own.

use serde_json::{Value, json};

use super::{Collected, MAX_STEAL_PERCENT, Sample, pct, round};

/// What the host took in the window `from..=to`: the seconds that lost more than
/// [`MAX_STEAL_PERCENT`] of all CPU time, the largest share of one second and, for a server with
/// a tick log, p99 and maximum of the ticks that ran outside them. `None` without such a second.
pub(super) fn in_window(d: &Collected, from: f64, to: f64) -> Option<Value> {
    let samples: Vec<(f64, [u64; 2])> = d
        .server
        .iter()
        .filter_map(|s| match s {
            Sample::Steal(t, v) => Some((*t, *v)),
            _ => None,
        })
        .collect();
    let mut lost: Vec<(f64, f64)> = Vec::new();
    let mut worst = 0.0_f64;
    for pair in samples.windows(2) {
        let (start, a) = pair[0];
        let (end, b) = pair[1];
        let whole = b[1].saturating_sub(a[1]);
        if end <= from || start >= to || whole == 0 {
            continue;
        }
        let share = b[0].saturating_sub(a[0]) as f64 / whole as f64 * 100.0;
        if share > MAX_STEAL_PERCENT {
            lost.push((start.max(from), end.min(to)));
            worst = worst.max(share);
        }
    }
    if lost.is_empty() {
        return None;
    }
    let mut ticks: Vec<f64> = d
        .server
        .iter()
        .filter_map(|s| match s {
            Sample::Tick(t, ns) if (from..=to).contains(t) => Some((*t, *ns as f64 / 1e6)),
            _ => None,
        })
        // A tick is reported at its end.
        .filter(|(t, ms)| {
            !lost
                .iter()
                .any(|(start, end)| t - ms / 1e3 < *end && t > start)
        })
        .map(|(_, ms)| ms)
        .collect();
    ticks.sort_by(f64::total_cmp);
    Some(json!({
        "seconds": round(Some(lost.iter().map(|(start, end)| end - start).sum())),
        "worst_percent": round(Some(worst)),
        "p99_outside": round(pct(&ticks, 99.0)),
        "max_outside": round(ticks.last().copied()),
    }))
}

/// The mark of a window whose tick times `mspt` met such seconds, for reports.
pub(crate) fn note(mspt: &Value) -> Option<String> {
    let loss = mspt.get("cpu_loss").filter(|l| l.is_object())?;
    let outside = loss["max_outside"].as_f64().map_or(String::new(), |max| {
        format!(
            "; outside them p99 {} and max {max} ms",
            super::show(&loss["p99_outside"])
        )
    });
    Some(format!(
        "the host took up to {} % of the CPU time away for {} s of the window, p99 and max may be \
         too high{outside}",
        super::show(&loss["worst_percent"]),
        super::show(&loss["seconds"]),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loadtest::{Target, mspt};

    #[test]
    fn a_window_that_lost_cpu_is_marked_and_names_its_ticks_outside() {
        let mut d = Collected::default();
        let mut stolen = 0;
        for second in 0..=10_u32 {
            // 20 % of the second that ends at 5 s, 1 % of the others.
            stolen += if second == 5 { 80 } else { 4 };
            let t = f64::from(second);
            d.server
                .push(Sample::Steal(t, [stolen, u64::from(second) * 400]));
            let ms = if second == 5 { 150 } else { 20 };
            d.server.push(Sample::Tick(t - 0.1, ms * 1_000_000));
        }
        let marked = mspt::mspt(&d, Target::Soulshale, 1.0, 9.0);
        assert_eq!(marked["max"], 150.0);
        assert_eq!(marked["cpu_loss"]["seconds"], 1.0);
        assert_eq!(marked["cpu_loss"]["worst_percent"], 20.0);
        assert_eq!(marked["cpu_loss"]["max_outside"], 20.0);
        assert!(note(&marked).is_some());
        let quiet = mspt::mspt(&d, Target::Soulshale, 5.0, 9.0);
        assert!(quiet.get("cpu_loss").is_none() && note(&quiet).is_none());
    }
}
