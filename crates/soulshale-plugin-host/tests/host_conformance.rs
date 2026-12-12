//! Runs the host conformance plugin (`soulshale-abi/conformance`, built with the system's C
//! compiler) against this plugin host without a game server: every function of every
//! interface in every mode, the rules of statuses, `last_error`, buffers, contexts, threads and
//! user data. The functions the host leaves to the game server are declared in
//! `tests/host-conformance-declared.txt`; the verdict must be `pass`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "a test: a failed step fails it"
)]

use std::path::{Path, PathBuf};
use std::process::Command;

use soulshale_plugin_host::{NoWorlds, PluginHost, Settings, loader};

fn abi() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../soulshale-abi")
}

/// Set in the run of this test in a child process, which loads the plugin: the plugin reads
/// its report path and the declaration from the environment.
const CHILD: &str = "SOULSHALE_CONFORMANCE_HOST_DIR";

#[test]
fn the_host_passes_the_conformance_plugin() {
    if let Some(dir) = std::env::var_os(CHILD) {
        run_host(Path::new(&dir));
        return;
    }
    let dir =
        std::env::temp_dir().join(format!("soulshale-host-conformance-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let package = dir.join("plugins/host-conformance");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::copy(
        abi().join("conformance/plugin.toml"),
        package.join("plugin.toml"),
    )
    .unwrap();
    let library = package.join(loader::library_file("soulshale_host_conformance"));
    let built = Command::new("cc")
        .args([
            "-std=c11", "-Wall", "-Wextra", "-Werror", "-O1", "-shared", "-fPIC", "-pthread", "-I",
        ])
        .arg(abi().join("include"))
        .arg(format!("-DSOUL_TARGET=\"{}\"", loader::TARGET))
        .arg("-o")
        .arg(&library)
        .arg(abi().join("conformance/conformance.c"))
        .status();
    match built {
        Ok(status) => assert!(status.success(), "the conformance plugin does not build"),
        Err(e) => {
            // The plugin is C; a machine without a C compiler cannot run it.
            eprintln!("no C compiler ({e}): the host conformance test is skipped");
            return;
        }
    }
    let report = dir.join("conformance-report.txt");
    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "the_host_passes_the_conformance_plugin",
            "--nocapture",
        ])
        .env(CHILD, &dir)
        .env("SOULSHALE_CONFORMANCE_OUT", &report)
        .env(
            "SOULSHALE_CONFORMANCE_DECLARED",
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/host-conformance-declared.txt"),
        )
        .status()
        .unwrap();
    assert!(child.success(), "the host run of the plugin fails");
    let text = std::fs::read_to_string(&report).expect("the plugin wrote its report");
    let failures: Vec<&str> = text.lines().filter(|l| l.starts_with("FAIL ")).collect();
    assert!(
        text.lines().last() == Some("verdict: pass"),
        "the host fails the conformance plugin ({} findings, report {}):\n{}",
        failures.len(),
        report.display(),
        failures.join("\n")
    );
}

/// Loads the plugin from `dir/plugins`, enables it, runs its tasks and disables it.
fn run_host(dir: &Path) {
    let host = PluginHost::load(
        &dir.join("plugins"),
        Settings {
            enabled: true,
            skip_crashed: false,
            data_version: 1,
            ..Settings::default()
        },
    );
    // Its calls of `hosting.add_child` add a hosted plugin beside it.
    assert!(
        host.plugins().iter().any(|p| p == "host-conformance"),
        "the plugin loads"
    );
    host.enable_all(&mut NoWorlds);
    for tick in 1..=3 {
        host.run_global_tasks(tick, &mut NoWorlds);
    }
    host.disable_all();
}
