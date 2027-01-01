//! `cargo xtask same <A> <B>`: proves that a change of the server changes nothing in the game.
//! Both revisions build a recorder (`soulshale_test::same`), run the same scenes and write a
//! hash per tick and part of the state; the two streams are compared while they run. At the
//! first difference both run again up to that tick and write its state in full, and the values
//! that differ are shown.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{BufRead as _, BufReader, Lines};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

mod recordings;

use recordings::{Key, Recordings};

use crate::{Result, ab, run_dirs};

const USAGE: &str = "usage: cargo xtask same <A> <B> [<scene>...] [--profile <name,...>] \
                     [--threads <n>] [--jobs <n>] [--runs <n>] [--scenarios] [--fresh]";
/// Differences shown per part of the state.
const SHOWN: usize = 3;
/// The names of the runs that differed in the last comparison of this checkout.
const DIFFERENT: &str = "target/same/different";
/// Characters of a value shown before and after its first difference.
const CONTEXT: (usize, usize) = (60, 140);

struct Options<'a> {
    sides: [&'a str; 2],
    names: Vec<&'a str>,
    profiles: Vec<&'a str>,
    threads: usize,
    jobs: Option<usize>,
    runs: usize,
    scenarios: bool,
    fresh: bool,
}

/// One pair of runs: a scenario file and the profile, if it is not the file's own.
#[derive(Clone)]
struct Job {
    name: String,
    file: PathBuf,
    profile: Option<String>,
    /// A runs again although its recording is there, and has to repeat it.
    control: bool,
}

/// What both sides share.
struct Pair {
    recorders: [PathBuf; 2],
    names: [String; 2],
    parts: Vec<String>,
    threads: usize,
    root: PathBuf,
    out: PathBuf,
    /// The recordings of A, when they may be used.
    recordings: Option<Recordings>,
}

pub fn run(root: &Path, args: &[&str]) -> Result<()> {
    let o = parse(args)?;
    let started = Instant::now();
    let stamp = ab::stamp()?;
    let out = run_dirs::fresh(&root.join("target/same"), &stamp)?;
    let [a, b] = o.sides;
    let (name_a, recorder_a) = ab::recorder(root, "A", a, &out)?;
    let (name_b, recorder_b) = ab::recorder(root, "B", b, &out)?;
    let formats = [&recorder_a, &recorder_b].map(|r| read(Command::new(r).arg("format")));
    let [format_a, format_b] = formats;
    let format = format_a?;
    if format != format_b? {
        return Err(format!(
            "same: the recorders of {name_a} and {name_b} observe different things: compare \
             revisions with the same `soulshale_test::same::FORMAT`"
        ));
    }
    let recordings = if reusable(root, &o, [&recorder_a, &recorder_b])? {
        Some(Recordings::of(root, &recorder_a, &format, o.threads)?)
    } else {
        None
    };
    let pair = Pair {
        recorders: [recorder_a, recorder_b],
        names: [name_a, name_b],
        parts: format
            .trim()
            .split('\t')
            .skip(1)
            .map(str::to_owned)
            .collect(),
        threads: o.threads,
        root: root.to_owned(),
        out,
        recordings,
    };
    let mut jobs = jobs(root, &o, &pair)?;
    let recorded = plan(root, &pair, &mut jobs);
    // A run whose side A is recorded takes one process instead of two.
    let cpus = std::thread::available_parallelism().map_or(4, usize::from);
    let share = if recorded == jobs.len() {
        cpus
    } else {
        cpus / 2
    };
    let at_once = o.jobs.unwrap_or(share).max(1);
    println!(
        "== A {} against B {}: {} runs, {} threads each, {at_once} at a time; {recorded} of A \
         are recorded",
        pair.names[0],
        pair.names[1],
        jobs.len(),
        o.threads,
    );
    let next = AtomicUsize::new(0);
    let different = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..at_once {
            s.spawn(|| {
                while let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let started = Instant::now();
                    let result = compare(&pair, job);
                    let seconds = started.elapsed().as_secs();
                    match result {
                        Ok(ticks) => println!("same     {}: {ticks} ticks, {seconds} s", job.name),
                        Err(e) => {
                            println!("DIFFERS  {}: {e}", job.name);
                            different
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .push(job.name.clone());
                        }
                    }
                }
            });
        }
    });
    let different = different
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner);
    let minutes = started.elapsed().as_secs_f64() / 60.0;
    if let Some(recordings) = &pair.recordings {
        recordings.sweep();
    }
    // The next comparison here starts with these.
    let _ = std::fs::write(root.join(DIFFERENT), different.join("\n"));
    if different.is_empty() {
        println!("== all {} runs are the same ({minutes:.1} min)", jobs.len());
        let _ = std::fs::remove_dir_all(&pair.out);
        return Ok(());
    }
    Err(format!(
        "{} of {} runs differ ({minutes:.1} min): {}\nThe states of the first different ticks \
         are in {}",
        different.len(),
        jobs.len(),
        different.join(", "),
        pair.out.display()
    ))
}

/// Whether recordings of A count: A is a revision, not a file or this checkout, and the
/// comparison does not ask whether runs repeat themselves (one recorder on both sides, `--runs`).
fn reusable(root: &Path, o: &Options<'_>, recorders: [&PathBuf; 2]) -> Result<bool> {
    let a = o.sides[0];
    if o.fresh || o.runs > 1 || a == "." || root.join(a).is_file() || Path::new(a).is_file() {
        return Ok(false);
    }
    let [a, b] = recorders.map(|r| std::fs::read(r).map_err(|e| format!("{}: {e}", r.display())));
    Ok(a? != b?)
}

/// Orders the runs: those that differed last time first, so that a difference shows early, then
/// the longest, so that none is left alone at the end. The shortest recorded one becomes the
/// control of the recordings. Returns how many are recorded.
fn plan(root: &Path, pair: &Pair, jobs: &mut [Job]) -> usize {
    let last = std::fs::read_to_string(root.join(DIFFERENT)).unwrap_or_default();
    let ticks = |job: &Job| {
        let json = std::fs::read(&job.file).ok()?;
        let json: serde_json::Value = serde_json::from_slice(&json).ok()?;
        json.get("ticks")?.as_u64()
    };
    jobs.sort_by_cached_key(|job| {
        let differed = last.lines().any(|name| name == job.name);
        std::cmp::Reverse((differed, ticks(job)))
    });
    let Some(recordings) = &pair.recordings else {
        return 0;
    };
    let recorded: Vec<usize> = (0..jobs.len())
        .filter(|&i| recordings.has(&jobs[i]))
        .collect();
    if let Some(&shortest) = recorded.last() {
        jobs[shortest].control = true;
    }
    recorded.len()
}

fn parse<'a>(args: &[&'a str]) -> Result<Options<'a>> {
    let mut o = Options {
        sides: ["", ""],
        names: Vec::new(),
        profiles: vec!["vanilla", "balanced"],
        threads: 4,
        jobs: None,
        runs: 1,
        scenarios: false,
        fresh: false,
    };
    let mut names = Vec::new();
    let mut it = args.iter().copied();
    while let Some(arg) = it.next() {
        let mut value = || {
            it.next()
                .ok_or_else(|| format!("same: {arg} needs a value"))
        };
        let number = |v: &str| {
            v.parse()
                .ok()
                .filter(|n| *n > 0_usize)
                .ok_or_else(|| format!("same: {arg} needs a number above 0"))
        };
        match arg {
            "--profile" => o.profiles = value()?.split(',').collect(),
            "--threads" => o.threads = number(value()?)?,
            "--jobs" => o.jobs = Some(number(value()?)?),
            "--runs" => o.runs = number(value()?)?,
            "--scenarios" => o.scenarios = true,
            "--fresh" => o.fresh = true,
            _ if arg.starts_with("--") => return Err(USAGE.to_owned()),
            _ => names.push(arg),
        }
    }
    let [a, b, rest @ ..] = &names[..] else {
        return Err(USAGE.to_owned());
    };
    o.sides = [*a, *b];
    o.names = rest.to_vec();
    Ok(o)
}

/// The runs: the scenes of B's recorder in every profile, or the scenarios of this checkout.
fn jobs(root: &Path, o: &Options<'_>, pair: &Pair) -> Result<Vec<Job>> {
    let mut jobs = Vec::new();
    if o.scenarios {
        let dir = root.join("crates/soulshale-test/scenarios");
        let entries = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        files.retain(|f| f.extension().is_some_and(|e| e == "json"));
        files.sort();
        for file in files {
            let name = file.file_stem().unwrap_or_default().to_string_lossy();
            if o.names.is_empty() || o.names.iter().any(|n| name.contains(n)) {
                jobs.push(Job {
                    name: name.into_owned(),
                    file: file.clone(),
                    profile: None,
                    control: false,
                });
            }
        }
    } else {
        // Both sides run the same files, whatever scenes they would write themselves.
        let written = read(
            Command::new(&pair.recorders[1])
                .arg("scenes")
                .arg(&pair.out),
        )?;
        let scenes: Vec<&str> = written.lines().collect();
        if let Some(unknown) = o.names.iter().find(|n| !scenes.contains(n)) {
            return Err(format!(
                "same: no scene `{unknown}`; there are {}",
                scenes.join(", ")
            ));
        }
        for scene in scenes {
            if !o.names.is_empty() && !o.names.contains(&scene) {
                continue;
            }
            for profile in &o.profiles {
                jobs.push(Job {
                    name: format!("{scene} ({profile})"),
                    file: pair.out.join(format!("{scene}.json")),
                    profile: Some((*profile).to_owned()),
                    control: false,
                });
            }
        }
    }
    if jobs.is_empty() {
        return Err("same: no scenario has such a name".to_owned());
    }
    let once = jobs.len();
    Ok(jobs.into_iter().cycle().take(once * o.runs).collect())
}

/// The output of a recorder's short command.
fn read(cmd: &mut Command) -> Result<String> {
    let out = cmd
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("{cmd:?}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{cmd:?} failed"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A running recorder.
struct Recorder {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
}

impl Recorder {
    fn start(pair: &Pair, side: usize, job: &Job, full: Option<&str>) -> Result<Self> {
        let recorder = &pair.recorders[side];
        let mut cmd = Command::new(recorder);
        cmd.arg("record").arg(&job.file);
        if let Some(profile) = &job.profile {
            cmd.args(["--profile", profile]);
        }
        if let Some(tick) = full {
            cmd.args(["--full", tick]);
        }
        cmd.args(["--threads", &pair.threads.to_string()])
            .env(
                "SOULSHALE_TEST_CRATE",
                pair.root.join("crates/soulshale-test"),
            )
            .env_remove("SOULSHALE_PROFILE")
            .stdout(Stdio::piped());
        if std::env::var_os("SOULSHALE_CACHE").is_none() {
            cmd.env("SOULSHALE_CACHE", pair.root.join("target/vanilla-cache"));
        }
        let mut child = cmd.spawn().map_err(|e| format!("{cmd:?}: {e}"))?;
        let stdout = child.stdout.take().ok_or("a recorder without output")?;
        Ok(Self {
            child,
            lines: BufReader::new(stdout).lines(),
        })
    }

    /// The next line; `None` at the end of a run that ended well.
    fn next(&mut self, side: &str) -> Result<Option<String>> {
        match self.lines.next() {
            Some(line) => line.map(Some).map_err(|e| e.to_string()),
            None => match self.child.wait() {
                Ok(status) if status.success() => Ok(None),
                Ok(status) => Err(format!("the recorder of {side} failed ({status})")),
                Err(e) => Err(e.to_string()),
            },
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The lines of side A: a running recorder, or its recording.
enum SideA {
    Runs(Recorder),
    Recorded(std::vec::IntoIter<String>),
}

impl SideA {
    fn next(&mut self, name: &str) -> Result<Option<String>> {
        match self {
            Self::Runs(recorder) => recorder.next(name),
            Self::Recorded(lines) => Ok(lines.next()),
        }
    }
}

/// Compares one run of both sides and returns the number of equal ticks, or what the first
/// difference is. Side A is its recording if there is one; a new complete run of A is recorded.
fn compare(pair: &Pair, job: &Job) -> Result<usize> {
    let Some(recordings) = &pair.recordings else {
        let a = SideA::Runs(Recorder::start(pair, 0, job, None)?);
        return compare_with(pair, job, a, None);
    };
    let key = recordings.key(job)?;
    let Some(recorded) = recordings.load(&key)? else {
        let a = SideA::Runs(Recorder::start(pair, 0, job, None)?);
        let mut lines = Vec::new();
        let ticks = compare_with(pair, job, a, Some(&mut lines))?;
        if let Err(e) = recordings.save(&key, &lines) {
            println!("not recorded: {e}");
        }
        return Ok(ticks);
    };
    if job.control {
        repeats(pair, job, recordings, &key, &recorded)?;
    }
    let result = compare_with(pair, job, SideA::Recorded(recorded.into_iter()), None);
    if result.is_err() {
        // Should it be the recording that is wrong, the next comparison makes a new one.
        recordings.forget(&key);
    }
    result
}

/// The control of the recordings: A runs again and gives the recorded lines.
fn repeats(
    pair: &Pair,
    job: &Job,
    recordings: &Recordings,
    key: &Key,
    recorded: &[String],
) -> Result<()> {
    let mut run = Recorder::start(pair, 0, job, None)?;
    let mut lines = Vec::new();
    while let Some(line) = run.next(&pair.names[0])? {
        lines.push(line);
    }
    if lines == recorded {
        return Ok(());
    }
    recordings.forget(key);
    Err(format!(
        "{} does not repeat its recording: compare again with --fresh",
        pair.names[0]
    ))
}

/// Compares `a` with a run of side B; `kept` gets the lines both gave.
fn compare_with(
    pair: &Pair,
    job: &Job,
    mut a: SideA,
    mut kept: Option<&mut Vec<String>>,
) -> Result<usize> {
    let mut b = Recorder::start(pair, 1, job, None)?;
    let mut ticks = 0;
    loop {
        match (a.next(&pair.names[0])?, b.next(&pair.names[1])?) {
            (Some(a), Some(b)) if a == b => {
                ticks += 1;
                if let Some(kept) = &mut kept {
                    kept.push(a);
                }
            }
            (None, None) if ticks > 0 => return Ok(ticks - 1),
            (None, None) => return Err("no tick was recorded".to_owned()),
            (Some(line_a), Some(line_b)) => {
                drop((a, b));
                return Err(explain(pair, job, [&line_a, &line_b])?);
            }
            _ => return Err(format!("one side ends after {ticks} ticks")),
        }
    }
}

/// What differs in the tick of the two hash lines.
fn explain(pair: &Pair, job: &Job, lines: [&str; 2]) -> Result<String> {
    let tick = lines[0].split(' ').next().unwrap_or("0");
    let parts: Vec<&str> = lines[0]
        .split(' ')
        .zip(lines[1].split(' '))
        .skip(1)
        .zip(&pair.parts)
        .filter(|((a, b), _)| a != b)
        .map(|(_, part)| part.as_str())
        .collect();
    let mut text = format!("first difference in tick {tick}, in: {}", parts.join(", "));
    let mut states = Vec::new();
    for (side, line) in lines.iter().enumerate() {
        let label = ["A", "B"][side];
        let mut run = Recorder::start(pair, side, job, Some(tick))?;
        let mut state = Vec::new();
        let mut again = false;
        while let Some(next) = run.next(&pair.names[side])? {
            if next.contains('\t') {
                state.push(next);
            } else {
                again = next == *line;
            }
        }
        if !again {
            let _ = write!(
                text,
                "\n  {label} does not repeat itself: its second run gave another tick {tick}"
            );
        }
        let safe = job.name.replace([' ', '(', ')'], "-");
        let file = pair.out.join(format!("{safe}{tick}.{label}.txt"));
        std::fs::write(&file, state.join("\n")).map_err(|e| format!("{}: {e}", file.display()))?;
        states.push(state);
    }
    let found = differences(&states[0], &states[1]);
    if found.is_empty() {
        text.push_str("\n  the states written in full are equal");
    }
    for line in found {
        text.push_str("\n  ");
        text.push_str(&line);
    }
    Ok(text)
}

/// The `key` and `value` of every line (`part`, `key`, `value`), a repeated key numbered.
fn keyed(lines: &[String]) -> Vec<(String, &str)> {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    lines
        .iter()
        .filter_map(|line| {
            let (key, value) = line.rsplit_once('\t')?;
            let n = seen.entry(key).or_default();
            *n += 1;
            let key = if *n > 1 {
                format!("{key} ({n})")
            } else {
                key.to_owned()
            };
            Some((key, value))
        })
        .collect()
}

/// The first differences of each part, with both values.
fn differences(a: &[String], b: &[String]) -> Vec<String> {
    let (a, b) = (keyed(a), keyed(b));
    let index = |side: &[(String, &str)]| -> HashMap<String, String> {
        side.iter()
            .map(|(k, v)| (k.clone(), (*v).to_owned()))
            .collect()
    };
    let (of_a, of_b) = (index(&a), index(&b));
    let only_b = b.iter().filter(|(key, _)| !of_a.contains_key(key));
    let mut shown: HashMap<&str, usize> = HashMap::new();
    let mut out = Vec::new();
    for (key, value) in a.iter().chain(only_b) {
        let (x, y) = (of_a.get(key), of_b.get(key));
        if x == y {
            continue;
        }
        let part = key.split('\t').next().unwrap_or("");
        let count = shown.entry(part).or_default();
        *count += 1;
        if *count > SHOWN {
            continue;
        }
        let name = key.replace('\t', ": ");
        out.push(match (x, y) {
            (Some(x), Some(y)) if part == "blocks" => block(&name, x, y),
            (Some(x), Some(y)) => {
                let (x, y) = around(x, y);
                format!("{name}\n      A {x}\n      B {y}")
            }
            _ => format!(
                "{name}\n      only in {}: {}",
                if x.is_some() { "A" } else { "B" },
                around(value, "").0
            ),
        });
    }
    let mut more: Vec<_> = shown.into_iter().filter(|(_, n)| *n > SHOWN).collect();
    more.sort_unstable();
    out.extend(
        more.into_iter()
            .map(|(part, n)| format!("{part}: {} more", n - SHOWN)),
    );
    out
}

/// Two values from a little before their first difference on.
fn around(a: &str, b: &str) -> (String, String) {
    let equal = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    let from = equal.saturating_sub(CONTEXT.0);
    let cut = |s: &str| {
        let mut out: String = s.chars().skip(from).take(CONTEXT.0 + CONTEXT.1).collect();
        if from > 0 {
            out.insert_str(0, "...");
        }
        if s.chars().count() > from + CONTEXT.0 + CONTEXT.1 {
            out.push_str("...");
        }
        out
    };
    (cut(a), cut(b))
}

/// The first block that differs in a section (`<dimension> section <x>,<y>,<z>`), whose blocks
/// are runs `<state>*<count>|` in y, z, x order.
fn block(name: &str, a: &str, b: &str) -> String {
    let expand = |runs: &str| -> Vec<String> {
        runs.split('|')
            .filter_map(|run| run.rsplit_once('*'))
            .flat_map(|(state, n)| std::iter::repeat_n(state.to_owned(), n.parse().unwrap_or(0)))
            .collect()
    };
    let (a, b) = (expand(a), expand(b));
    let differ: Vec<usize> = (0..a.len().max(b.len()))
        .filter(|&i| a.get(i) != b.get(i))
        .collect();
    let first = differ.first().copied().unwrap_or(0);
    let (dimension, section) = name.rsplit_once(" section ").unwrap_or((name, ""));
    let corner: Vec<i64> = section.split(',').filter_map(|n| n.parse().ok()).collect();
    let at = i64::try_from(first).unwrap_or(0);
    let offset = [at & 15, at >> 8, (at >> 4) & 15];
    let pos: Vec<String> = corner
        .iter()
        .zip(offset)
        .map(|(c, o)| (c * 16 + o).to_string())
        .collect();
    let of = |side: &[String]| side.get(first).cloned().unwrap_or_default();
    format!(
        "{dimension} {} ({} blocks of the section differ)\n      A {}\n      B {}",
        pos.join(" "),
        differ.len(),
        of(&a),
        of(&b)
    )
}

#[cfg(test)]
mod tests {
    use super::differences;

    fn lines(text: &[&str]) -> Vec<String> {
        text.iter().map(|l| (*l).to_owned()).collect()
    }

    #[test]
    fn names_the_block_the_entity_and_the_packet_that_differ() {
        let a = lines(&[
            "blocks\toverworld section 1,-4,2\tminecraft:stone*18|minecraft:air*4078|",
            "entities\toverworld minecraft:cow #7 Health\t10.0f",
            "packets\tto steve 0\tPunch",
        ]);
        let b = lines(&[
            "blocks\toverworld section 1,-4,2\tminecraft:stone*17|minecraft:air*4079|",
            "entities\toverworld minecraft:cow #7 Health\t9.0f",
        ]);
        assert_eq!(
            differences(&a, &b),
            [
                "blocks: overworld 17 -64 33 (1 blocks of the section differ)\n      \
                 A minecraft:stone\n      B minecraft:air",
                "entities: overworld minecraft:cow #7 Health\n      A 10.0f\n      B 9.0f",
                "packets: to steve 0\n      only in A: Punch",
            ]
        );
        assert_eq!(differences(&a, &a), Vec::<String>::new());
    }
}
