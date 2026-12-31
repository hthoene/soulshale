//! The benchmark server's hardware and the CPUs its load bots run on.

use super::bench_json;
use crate::Result;
use serde_json::{Value, json};

/// The benchmark server's hardware (`soulshale-bench hw`), the CPUs the bots run on, and the
/// `baseline`: what must stay the same for results to be compared.
pub(crate) fn hardware(host: &str) -> Result<Value> {
    let mut hw = bench_json(host, &["hw"])?;
    let gib = |v: &Value| (v.as_f64().unwrap_or(0.0) / 1024.0).round();
    hw["baseline"] = json!(format!(
        "{}, {} CPUs and {} GiB RAM (host: {} CPUs, {} GiB)",
        hw["cpu_model"].as_str().unwrap_or("?"),
        hw["cpus"],
        gib(&hw["mem_mib"]),
        hw["host_cpus"],
        gib(&hw["host_mem_mib"]),
    ));
    // Before the first `limit` of a run these are the CPUs an earlier run left to its bots.
    let left = hw["bot_cpu_list"].take();
    set_bot_cpus(&mut hw, &left);
    Ok(hw)
}

/// The number of CPUs in a comma-separated list.
pub(crate) fn count_cpus(list: &str) -> usize {
    list.split(',').filter(|c| !c.is_empty()).count()
}

/// Records in `hw` the CPUs `list` (`bot_cpu_list` of `soulshale-bench limit`) that the server's
/// profile leaves to the load bots; an older helper does not report them.
pub(crate) fn set_bot_cpus(hw: &mut Value, list: &Value) {
    let Some(list) = list.as_str() else {
        return;
    };
    hw["bot_cpu_list"] = json!(list);
    hw["bots"] = json!({
        "cpu_model": hw["cpu_model"],
        "cpus": count_cpus(list),
        "cpu_list": list,
        "same_machine": true,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bots_cpus_are_those_the_limit_of_this_run_leaves() {
        // As the last run with four CPUs left it on a machine with four.
        let mut hw = json!({"cpu_model": "x", "bot_cpu_list": "0,1,2,3", "bots": {"cpus": 4}});
        set_bot_cpus(&mut hw, &json!("3"));
        assert_eq!(hw["bot_cpu_list"], "3");
        assert_eq!(hw["bots"]["cpus"], 1);
        set_bot_cpus(&mut hw, &Value::Null);
        assert_eq!(hw["bots"]["cpu_list"], "3");
        set_bot_cpus(&mut hw, &json!(""));
        assert_eq!(hw["bots"]["cpus"], 0);
    }
}
