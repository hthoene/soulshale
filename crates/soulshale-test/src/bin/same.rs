//! The recorder of `cargo xtask same` ([`soulshale_test::same`]), built from each of the two
//! revisions.
//!
//! ```text
//! same format                            the version and parts of its lines
//! same scenes <dir>                      writes the scenes as scenarios, prints their names
//! same record <scenario.json> [--profile <name>] [--threads <n>] [--full <tick>]
//! ```

#![forbid(unsafe_code)]

use std::io::Write as _;
use std::path::Path;

use serde_json::Value;
use soulshale_test::same::{self, Options, scenes};
use soulshale_test::scenario::Scenario;

#[cfg(unix)]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match args[..] {
        ["format"] => {
            println!("{}\t{}", same::FORMAT, same::PARTS.join("\t"));
            Ok(())
        }
        ["scenes", dir] => write_scenes(Path::new(dir)),
        ["record", file, ref rest @ ..] => record(Path::new(file), rest),
        _ => Err("usage: same format | scenes <dir> | record <scenario.json> ...".to_owned()),
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("same: {e}");
            std::process::ExitCode::from(2)
        }
    }
}

fn write_scenes(dir: &Path) -> Result<(), String> {
    for scene in scenes::all() {
        let file = dir.join(format!("{}.json", scene.name));
        std::fs::write(&file, scene.to_json()).map_err(|e| format!("{}: {e}", file.display()))?;
        println!("{}", scene.name);
    }
    Ok(())
}

fn record(file: &Path, rest: &[&str]) -> Result<(), String> {
    let mut options = Options {
        threads: 1,
        full: None,
    };
    let mut profile = None;
    for pair in rest.chunks(2) {
        let [name, value] = pair else {
            return Err(format!("{} needs a value", pair.join(" ")));
        };
        let number = || {
            value
                .parse::<u32>()
                .map_err(|_| format!("{name} needs a number, not `{value}`"))
        };
        match *name {
            "--profile" => profile = Some((*value).to_owned()),
            "--threads" => options.threads = number()?.max(1) as usize,
            "--full" => options.full = Some(number()?),
            other => return Err(format!("unknown option {other}")),
        }
    }
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut json: Value =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    if let (Some(profile), Some(json)) = (profile, json.as_object_mut()) {
        json.insert("profile".to_owned(), Value::String(profile));
    }
    let name = file
        .file_stem()
        .and_then(|n| n.to_str())
        .ok_or("the scenario has no name")?;
    let scenario = Scenario::parse(name, &json.to_string())?;
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    same::record(&scenario, options, &mut |line| {
        // The reader closes the pipe at the first difference.
        writeln!(out, "{line}").is_ok()
    })?;
    let _ = out.flush();
    Ok(())
}
