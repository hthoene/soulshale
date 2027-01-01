//! The wait until the world around the bots is loaded: a window that starts before it measures how
//! much of the world a server has finished, and a server that loads faster looks slower.

use std::time::Duration;

use serde_json::Value;

use super::{Result, Session};

/// Longest wait of a ramp step for the chunks around its bots.
pub(super) const WHOLE_VIEW_MAX: Duration = Duration::from_secs(600);

/// Whether a step with this movement can wait for [`Session::whole_view`]: its bots come to rest
/// (`spread`) or stay in one area (`random`, `brawl`). All others keep flying into new terrain.
pub(super) fn comes_to_rest(movement: &str) -> bool {
    matches!(movement, "random" | super::arena::MOVEMENT) || movement.starts_with("spread")
}

/// Whether the bots of the load bot's `reports` (time and report, oldest first; those from before
/// `since` do not count) have all their chunks: every bot had its whole view once and, when the
/// bots fly, all have stopped and no probe missed a chunk of a view through a whole interval.
fn complete(reports: &[(f64, Value)], since: f64, walking: bool) -> bool {
    // Longer than the loadbot's probe interval (5 s): every bot probed in between.
    const SPAN: f64 = 6.0;
    let count = |r: &Value, key: &str| r[key].as_u64().unwrap_or(0);
    let Some((t1, last)) = reports.last() else {
        return false;
    };
    if walking {
        // Walking bots always enter a chunk that is just on its way.
        let whole: usize = reports
            .iter()
            .filter_map(|(_, r)| r["full_view_ms"].as_array())
            .map(Vec::len)
            .sum();
        return whole as u64 >= count(last, "joined");
    }
    let earlier = reports
        .iter()
        .rev()
        .find(|(t, _)| *t >= since && *t <= t1 - SPAN);
    earlier.is_some_and(|(_, first)| {
        count(last, "view_checked") > count(first, "view_checked")
            && count(last, "view_missing") == count(first, "view_missing")
            && count(last, "flight_ticks") == count(first, "flight_ticks")
    })
}

impl Session {
    /// Seconds from `since` until each of the `wanted` flying bots has stopped and has every
    /// chunk of its view, `None` when that takes longer than `max` or the bots are gone.
    pub(crate) fn whole_view(
        &mut self,
        wanted: u64,
        since: f64,
        max: Duration,
    ) -> Result<Option<f64>> {
        self.wait_view(wanted, since, max, false)
    }

    /// [`Self::whole_view`], also for bots that walk around in one area.
    pub(super) fn wait_view(
        &mut self,
        wanted: u64,
        since: f64,
        max: Duration,
        walking: bool,
    ) -> Result<Option<f64>> {
        while self.now() - since < max.as_secs_f64() {
            std::thread::sleep(Duration::from_secs(1));
            if self.bots_ended().is_some() {
                break;
            }
            let d = self.data.lock().map_err(|_| "poisoned")?;
            if d.bots_online().0 * 100 < wanted * 95 {
                break;
            }
            if complete(&d.bots, since, walking) {
                return Ok(d.bots.last().map(|(t, _)| (t - since).max(0.0)));
            }
        }
        Ok(None)
    }
}

#[test]
fn a_view_is_whole_only_after_the_flight() {
    use serde_json::json;
    let report = |t: f64, checked: u64, missing: u64, flight: u64| {
        let r = json!({"view_checked": checked, "view_missing": missing, "flight_ticks": flight});
        (t, r)
    };
    let mut reports = vec![report(1.0, 10, 0, 5), report(8.0, 20, 0, 9)];
    assert!(!complete(&reports, 0.0, false), "still flying");
    reports.push(report(15.0, 30, 4, 9));
    assert!(!complete(&reports, 0.0, false), "chunks are missing");
    reports.push(report(22.0, 40, 4, 9));
    assert!(complete(&reports, 0.0, false));
    assert!(!complete(&reports, 16.0, false), "no whole interval yet");
}

#[test]
fn walking_bots_need_their_whole_view_once() {
    use serde_json::json;
    let mut reports = vec![(1.0, json!({"joined": 2, "full_view_ms": [900.0]}))];
    assert!(!complete(&reports, 0.0, true));
    reports.push((2.0, json!({"joined": 2, "full_view_ms": [1900.0]})));
    assert!(complete(&reports, 1.5, true));
}
