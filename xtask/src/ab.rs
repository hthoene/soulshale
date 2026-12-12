//! `cargo xtask ab`: a before/after (A/B) comparison of two server builds on the A/B machine
//! soulshale-bench2 (#1105). Both builds run the same `loadtest` or `bench` command in turns
//! (A B, B A, ...) under one hold of the machine's benchmark lock, so nobody else measures in
//! between, and the summary compares them run by run with the machine's CPU model, kernel,
//! governor and steal time. Results of different CPU models are not comparable (the provider may
//! move the VM to another EPYC model): the summary names the model and fails when it changed
//! during the pair.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::Result;
use crate::loadtest::{self, Lock, command_output, git};

/// The default number of rounds: A B, then B A.
const ROUNDS: usize = 2;
/// The hardware profile of a pair unless its command sets one: the A/B machine has four cores,
/// so the server gets three and the load bots the fourth (`soulshale-bench limit`).
const LIMITS: &str = "3c6g";

/// One side of the pair: what the user named and the server binary measured for it.
struct Side {
    label: &'static str,
    name: String,
    binary: PathBuf,
}

/// One finished run: the side and its result.
struct Run {
    side: usize,
    result: Value,
}

pub fn run(root: &Path, args: &[&str]) -> Result<()> {
    let split = args.iter().position(|a| *a == "--").ok_or(crate::USAGE)?;
    let (own, inner) = (&args[..split], &args[split + 1..]);
    let mut sides = Vec::new();
    let mut rounds = ROUNDS;
    let mut host = crate::devenv::AB_HOST.to_owned();
    let mut it = own.iter();
    while let Some(arg) = it.next() {
        match *arg {
            "--rounds" => {
                rounds = it
                    .next()
                    .and_then(|n| n.parse().ok())
                    .filter(|n| *n >= 1)
                    .ok_or("--rounds needs a number (1 or more)")?;
            }
            "--host" => (*it.next().ok_or("--host needs a value")?).clone_into(&mut host),
            other => sides.push(other),
        }
    }
    let [a, b] = sides[..] else {
        return Err(crate::USAGE.to_owned());
    };
    let kind = check_inner(inner)?;
    let out_dir = root.join("target/ab").join(command_output(
        Command::new("date").args(["-u", "+%Y%m%dT%H%M%SZ"]),
    )?);
    let sides = [side(root, "A", a)?, side(root, "B", b)?];

    let _lock = Lock::take(
        &host,
        &format!("xtask ab {a} vs {b} from {}", root.display()),
    )?;
    let hw = loadtest::hardware(&host)?;
    println!("{}", machine_line(&host, &hw));
    let mut runs = Vec::new();
    for round in 0..rounds {
        let order = if round % 2 == 0 { [0, 1] } else { [1, 0] };
        for i in order {
            let s = &sides[i];
            println!(
                "== round {}/{rounds}: {} ({}) on {host}",
                round + 1,
                s.label,
                s.name
            );
            let result = measure(root, &host, kind, inner, &s.binary)?;
            runs.push(Run { side: i, result });
        }
    }
    let after = loadtest::hardware(&host)?;
    let md = summary(&host, &hw, &sides, kind, &runs);
    crate::write(&out_dir.join("summary.md"), &md)?;
    println!("{md}\nwrote {}", out_dir.join("summary.md").display());
    if after["cpu_model"] == hw["cpu_model"] {
        Ok(())
    } else {
        Err(format!(
            "the CPU model changed during the pair ({} -> {}): the runs are not comparable",
            hw["cpu_model"], after["cpu_model"]
        ))
    }
}

/// Checks the command both sides run; `ab` itself sets which binary runs.
fn check_inner(inner: &[&str]) -> Result<&'static str> {
    let kind = match inner.first() {
        Some(&"loadtest") => "loadtest",
        Some(&"bench") => "bench",
        _ => return Err("ab runs `loadtest <args>` or `bench <scenario>... <args>`".into()),
    };
    if let Some(arg) = inner.iter().find(|a| {
        [
            "--binary",
            "--no-deploy",
            "--publish",
            "--repeat",
            "weak",
            "all",
        ]
        .contains(a)
            || (kind == "bench" && ["pregen", "proxy"].contains(a))
    }) {
        return Err(format!(
            "ab: {arg} is not possible in an A/B pair (ab deploys the two server binaries itself; \
             pregen and proxy measure other binaries, all takes hours)"
        ));
    }
    Ok(kind)
}

/// A side as a server binary: an existing file as it is, else a git revision built with the
/// release-fast profile in the worktree target/ab/tree (cached per commit in target/ab/bin).
fn side(root: &Path, label: &'static str, name: &str) -> Result<Side> {
    let file = PathBuf::from(name);
    if file.is_file() {
        return Ok(Side {
            label,
            name: name.to_owned(),
            binary: file,
        });
    }
    let commit = git(
        root,
        &[
            "rev-parse",
            "--short=12",
            "--verify",
            &format!("{name}^{{commit}}"),
        ],
    )
    .map_err(|_| format!("{name}: neither a file nor a git revision"))?;
    let binary = root.join("target/ab/bin").join(&commit).join("soulshale");
    if !binary.is_file() {
        build(root, &commit, &binary)?;
    }
    Ok(Side {
        label,
        name: format!("{name} = {commit}"),
        binary,
    })
}

/// Builds `commit` in the reused worktree target/ab/tree (its own target directory there, so
/// unchanged files keep their build) and copies the binary to `dest`.
fn build(root: &Path, commit: &str, dest: &Path) -> Result<()> {
    let tree = root.join("target/ab/tree");
    let tree_arg = tree.to_string_lossy();
    if tree.join(".git").exists() {
        git(&tree, &["checkout", "--quiet", "--detach", commit])?;
    } else {
        git(
            root,
            &["worktree", "add", "--quiet", "--detach", &tree_arg, commit],
        )?;
    }
    println!("== building {commit} (release-fast) in {tree_arg}");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    crate::devenv::run(
        Command::new(cargo)
            .current_dir(&tree)
            .env_remove("CARGO_TARGET_DIR")
            .args([
                "build",
                "--locked",
                "--profile",
                "release-fast",
                "-p",
                "soulshale",
            ]),
    )?;
    let dir = dest.parent().ok_or("no binary directory")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let built = tree.join("target/release-fast/soulshale");
    std::fs::copy(&built, dest).map_err(|e| format!("{}: {e}", built.display()))?;
    Ok(())
}

/// Runs the inner command once with `binary` as the Soulshale server, under the lock `ab`
/// holds, and returns its result (`soulshale.json` of a load test, `results.json` of a suite).
fn measure(root: &Path, host: &str, kind: &str, inner: &[&str], binary: &Path) -> Result<Value> {
    let results = crate::target_dir(root).join(kind);
    let before = newest(&results);
    let exe = std::env::current_exe().map_err(|e| format!("xtask: {e}"))?;
    let mut cmd = Command::new(exe);
    cmd.current_dir(root)
        .env("SOULSHALE_BENCH_HOST", host)
        .env(loadtest::LOCK_HELD, host)
        .args(inner);
    if !inner.contains(&"--limits") {
        cmd.args(["--limits", LIMITS]);
    }
    // Only the servers the binary runs, unless the command names others: the references would
    // measure the same thing on both sides.
    match kind {
        "loadtest" if !inner.contains(&"--server") => cmd.args(["--server", "soulshale"]),
        "bench" if !inner.contains(&"--servers") => {
            cmd.args(["--servers", "soulshale,soulshale-paper"])
        }
        _ => &mut cmd,
    };
    if kind == "loadtest" {
        // The regression gate compares with the machine's history, the pair compares A with B.
        cmd.arg("--binary").arg(binary).arg("--no-gate");
    } else {
        let file = std::fs::File::open(binary).map_err(|e| format!("{}: {e}", binary.display()))?;
        crate::devenv::run(
            Command::new("ssh")
                .args([host, "soulshale-deploy", "30901"])
                .stdin(Stdio::from(file)),
        )?;
        loadtest::bench_cmd(host, &["stop", "soulshale"])?;
        cmd.arg("--no-deploy");
    }
    // A failed run (a crash, a timeout) is part of the comparison: its result is kept.
    if let Err(e) = crate::devenv::run(&mut cmd) {
        println!("   run failed: {e}");
    }
    let dir = newest(&results).filter(|d| Some(d) != before.as_ref());
    let file = dir.map(|d| {
        d.join(if kind == "loadtest" {
            "soulshale.json"
        } else {
            "results.json"
        })
    });
    Ok(file
        .and_then(|f| crate::read(&f).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null))
}

/// The newest result directory (they are named by UTC time).
fn newest(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .max()
}

fn machine_line(host: &str, hw: &Value) -> String {
    format!(
        "machine: {host}: {}; kernel {}; governor {}; {} ({} CPUs, {} MiB)",
        hw["cpu_model"].as_str().unwrap_or("?"),
        hw["kernel"].as_str().unwrap_or("?"),
        hw["governor"].as_str().unwrap_or("not recorded"),
        hw["virtualisation"].as_str().unwrap_or("?"),
        hw["cpus"],
        hw["mem_mib"],
    )
}

/// The compared numbers of one run: name, value.
fn metrics(kind: &str, result: &Value) -> Vec<(String, Option<f64>)> {
    let mut out = Vec::new();
    if kind == "loadtest" {
        for s in result["steps"].as_array().into_iter().flatten() {
            let n = &s["target"];
            out.push((format!("{n} players: MSPT p50"), s["mspt"]["p50"].as_f64()));
            out.push((format!("{n} players: MSPT p95"), s["mspt"]["p95"].as_f64()));
            let chunks = s["bots"]["chunks_per_s"].as_f64();
            out.push((format!("{n} players: chunks/s"), chunks));
        }
        out.push(("steal %".into(), result["load"]["steal_percent"].as_f64()));
    } else {
        for (scenario, entry) in result["scenarios"].as_object().into_iter().flatten() {
            let unit = entry["headline"]["unit"].as_str().unwrap_or_default();
            for (server, r) in entry["results"].as_object().into_iter().flatten() {
                let name = format!("{scenario} {server} ({unit})");
                out.push((name, r["headline"].as_f64()));
                let steal = r["load"]["steal_percent"].as_f64();
                out.push((format!("{scenario} {server}: steal %"), steal));
            }
        }
    }
    out
}

fn median(v: &[f64]) -> Option<f64> {
    let mut v = v.to_vec();
    v.sort_by(f64::total_cmp);
    let n = v.len();
    match n {
        0 => None,
        _ if n % 2 == 1 => Some(v[n / 2]),
        _ => Some((v[n / 2 - 1] + v[n / 2]) / 2.0),
    }
}

/// Range of `v` in percent of its median.
fn spread(v: &[f64]) -> Option<f64> {
    let m = median(v).filter(|m| *m != 0.0)?;
    let (lo, hi) = v
        .iter()
        .fold((f64::MAX, f64::MIN), |(l, h), x| (l.min(*x), h.max(*x)));
    Some((hi - lo) / m * 100.0)
}

fn summary(host: &str, hw: &Value, sides: &[Side; 2], kind: &str, runs: &[Run]) -> String {
    let show = |v: Option<f64>| v.map_or("n/a".to_owned(), |v| format!("{v:.2}"));
    let pct = |v: Option<f64>| v.map_or("n/a".to_owned(), |v| format!("{v:+.1} %"));
    let mut names: Vec<String> = Vec::new();
    for r in runs {
        for (name, _) in metrics(kind, &r.result) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    let mut md = format!(
        "# A/B: {kind}\n\n- {}\n- A: {}\n- B: {}\n- order: {}\n- results only compare with runs \
         on the same CPU model\n\n| metric | A runs | B runs | A median | B median | B vs A | \
         spread A | spread B |\n|---|---|---|---|---|---|---|---|\n",
        machine_line(host, hw),
        sides[0].name,
        sides[1].name,
        runs.iter()
            .map(|r| sides[r.side].label)
            .collect::<Vec<_>>()
            .join(" "),
    );
    for name in &names {
        let values = |side: usize| -> Vec<f64> {
            runs.iter()
                .filter(|r| r.side == side)
                .filter_map(|r| {
                    metrics(kind, &r.result)
                        .into_iter()
                        .find(|(n, _)| n == name)?
                        .1
                })
                .collect()
        };
        let (va, vb) = (values(0), values(1));
        let list = |v: &[f64]| {
            v.iter()
                .map(|x| format!("{x:.2}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let (ma, mb) = (median(&va), median(&vb));
        let change = ma
            .zip(mb)
            .filter(|(a, _)| *a != 0.0)
            .map(|(a, b)| (b - a) / a * 100.0);
        let _ = writeln!(
            md,
            "| {name} | {} | {} | {} | {} | {} | {} | {} |",
            list(&va),
            list(&vb),
            show(ma),
            show(mb),
            pct(change),
            spread(&va).map_or("-".to_owned(), |v| format!("{v:.1} %")),
            spread(&vb).map_or("-".to_owned(), |v| format!("{v:.1} %")),
        );
    }
    md
}
