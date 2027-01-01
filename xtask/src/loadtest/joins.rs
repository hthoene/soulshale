//! What a join costs: the server's CPU time and the bytes sent per player from the first connect
//! until every bot of the step has its whole view. And the bots that are Bedrock players.

use serde_json::{Value, json};

use super::{Collected, Options, Result, Sample, Target, round};

/// The rules a run with Bedrock players needs: the bots join on the game port's number without
/// an account.
pub(super) fn bedrock_rules(o: &mut Options) -> Result<()> {
    if o.bedrock.is_none() {
        return Ok(());
    }
    if o.targets != [Target::Soulshale] {
        return Err("--bedrock needs --server soulshale".into());
    }
    let port = Target::Soulshale.port().to_string();
    let rules = [
        ("bedrock.enabled", "true"),
        ("bedrock.online-mode", "false"),
        ("bedrock.port", port.as_str()),
        ("bedrock.max-connections-per-ip", "1000"),
    ];
    // Before the rules of the command line, which win.
    let rules = rules.map(|(key, rule)| (key.to_owned(), rule.to_owned()));
    o.rules.splice(0..0, rules);
    Ok(())
}

/// The load bot's arguments for them.
pub(super) fn bedrock_args(o: &Options) -> impl Iterator<Item = &str> {
    let players = o.bedrock.as_deref();
    players.into_iter().flat_map(|p| ["--bedrock", p])
}

/// The cost of the joins between `from` and `to`: `cpu_ms` and `kb` per player that joined,
/// and the highest RSS so far.
pub(super) fn cost(d: &Collected, from: f64, to: f64) -> Value {
    let stats = |t: f64| {
        d.server.iter().rev().find_map(|s| match s {
            Sample::Stats(at, v) if *at <= t => Some(v[1]),
            _ => None,
        })
    };
    let count = |t: f64, key: &str| {
        let report = d.bots.iter().rev().find(|(at, _)| *at <= t);
        report.map_or(0, |(_, r)| r[key].as_u64().unwrap_or(0))
    };
    let grown = |key: &str| count(to, key).saturating_sub(count(from, key)) as f64;
    let joined = grown("joined");
    let per_join = |v: f64| round((joined > 0.0).then(|| v / joined));
    let cpu = stats(to).zip(stats(from));
    let cpu = cpu.map(|(b, a)| b.saturating_sub(a) as f64 * 1e3 / d.clock_ticks.max(1) as f64);
    let rss = d.server.iter().filter_map(|s| match s {
        Sample::Stats(at, v) if *at <= to => Some(v[0]),
        _ => None,
    });
    json!({
        "joined": joined,
        "cpu_ms": cpu.map_or(Value::Null, per_join),
        "kb": per_join(grown("bytes_in") / 1e3),
        "peak_rss_mib": round(rss.max().map(|kib| kib as f64 / 1024.0)),
    })
}

#[test]
fn a_join_costs_what_happened_until_the_view_was_there() {
    let sample = |t: f64, rss: u64, cpu: u64| Sample::Stats(t, [rss, cpu, 0, 0, 0, 0, 0]);
    let bots = |t: f64, joined: u64, bytes: u64| (t, json!({"joined": joined, "bytes_in": bytes}));
    let d = Collected {
        clock_ticks: 100,
        server: vec![
            sample(1.0, 1024, 50),
            sample(5.0, 4096, 90),
            sample(9.0, 8192, 500),
        ],
        bots: vec![bots(1.0, 0, 0), bots(5.0, 4, 8000), bots(9.0, 4, 90_000)],
    };
    let cost = cost(&d, 1.5, 6.0);
    assert_eq!(cost["cpu_ms"], 100.0);
    assert_eq!(cost["kb"], 2.0);
    assert_eq!(cost["peak_rss_mib"], 4.0);
}
