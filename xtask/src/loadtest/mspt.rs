//! The tick-time metrics of one load-test step, per server kind.

use serde_json::{Value, json};

use super::{Collected, Sample, Target, mean, pct, round};

/// The MSPT summary of `target` over the hold window `from..=to`.
pub(super) fn mspt(d: &Collected, target: Target, from: f64, to: f64) -> Value {
    let inside = |t: f64| t >= from && t <= to;
    match target {
        Target::Soulshale => {
            let mut ticks: Vec<f64> = d
                .server
                .iter()
                .filter_map(|s| match s {
                    Sample::Tick(t, ns) if inside(*t) => Some(*ns as f64 / 1e6),
                    _ => None,
                })
                .collect();
            ticks.sort_by(f64::total_cmp);
            json!({
                "source": "tick log",
                "ticks": ticks.len(),
                "mean": round(mean(&ticks)),
                "p50": round(pct(&ticks, 50.0)),
                "p95": round(pct(&ticks, 95.0)),
                "p99": round(pct(&ticks, 99.0)),
                "max": round(ticks.last().copied()),
            })
        }
        Target::Paper | Target::Vanilla => {
            let windows: Vec<[f64; 4]> = d
                .server
                .iter()
                .filter_map(|s| match s {
                    Sample::Query(t, v) if inside(*t) => Some(*v),
                    _ => None,
                })
                .collect();
            let col = |i: usize| -> Vec<f64> {
                windows
                    .iter()
                    .map(|w| w[i])
                    .filter(|v| v.is_finite())
                    .collect()
            };
            json!({
                "source": "/tick query, mean of 100-tick windows",
                "windows": windows.len(),
                "mean": round(mean(&col(3))),
                "p50": round(mean(&col(0))),
                "p95": round(mean(&col(1))),
                "p99": round(mean(&col(2))),
                "max": round(col(2).into_iter().reduce(f64::max)),
            })
        }
        Target::Folia => {
            let windows: Vec<[f64; 5]> = d
                .server
                .iter()
                .filter_map(|s| match s {
                    Sample::Regions(t, v) if inside(*t) => Some(*v),
                    _ => None,
                })
                .collect();
            let col = |i: usize| -> Vec<f64> {
                let mut v: Vec<f64> = windows
                    .iter()
                    .map(|w| w[i])
                    .filter(|v| v.is_finite())
                    .collect();
                v.sort_by(f64::total_cmp);
                v
            };
            let worst = col(2);
            json!({
                "source": "/tps every 5 s: MSPT of the busiest region",
                "windows": windows.len(),
                "mean": round(mean(&worst)),
                "p50": round(pct(&worst, 50.0)),
                "p95": round(pct(&worst, 95.0)),
                "p99": round(pct(&worst, 99.0)),
                "max": round(worst.last().copied()),
                "lowest_region_tps": round(mean(&col(0))),
                "median_region_tps": round(mean(&col(1))),
                "utilisation_percent": round(mean(&col(3))),
                "regions": round(mean(&col(4))),
            })
        }
        // Proxies do not tick.
        _ => json!({ "source": "none" }),
    }
}
