//! `cargo xtask affected <rev>`: the workspace packages a change since `<rev>` can affect.
//!
//! A changed file inside a package affects that package and every workspace package that
//! depends on it (normal, dev or build dependency, transitively). A changed file outside every
//! package affects the whole workspace, unless it is one of [`NO_BUILD_INPUT`], which no build
//! reads. The quick check lints only the affected packages (`cargo xtask lints --since <rev>`);
//! ci.yml lints the whole workspace.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use serde_json::Value;

use crate::Result;

/// Paths outside the packages that no build script, `include_str!` or `include_bytes!` reads
/// (a directory ends in `/`). Anything else outside the packages affects every package.
const NO_BUILD_INPUT: [&str; 21] = [
    ".config/",
    ".dockerignore",
    ".gitattributes",
    ".github/",
    ".gitignore",
    "benchmarks/",
    "CHANGELOG.md",
    "CODE_OF_CONDUCT.md",
    "CONTRIBUTING.md",
    "deny.toml",
    "deploy/",
    "Dockerfile",
    "docs/",
    "fuzz/",
    "provenance.toml",
    "README.md",
    "rustfmt.toml",
    "SECURITY.md",
    "scripts/",
    "size-baseline.toml",
    "unsafe-baseline.toml",
];
/// Inside [`NO_BUILD_INPUT`], but read by a build.
const BUILD_INPUT: [&str; 1] = ["scripts/release/"];
/// Files of a package that change how every package is linted.
const LINT_RULES: [&str; 2] = ["xtask/src/lints.rs", "xtask/src/affected.rs"];

pub fn run(root: &Path, args: &[&str]) -> Result<()> {
    let [since] = args else {
        return Err("usage: cargo xtask affected <rev>".to_owned());
    };
    match packages(root, since)? {
        None => println!("(the whole workspace)"),
        Some(p) => p.iter().for_each(|p| println!("{p}")),
    }
    Ok(())
}

/// The packages a change since `since` (committed, uncommitted or untracked) can affect, sorted;
/// `None` for the whole workspace.
pub fn packages(root: &Path, since: &str) -> Result<Option<Vec<String>>> {
    let mut files = git(root, &["diff", "--name-only", "--no-renames", "-z", since])?;
    files.extend(git(
        root,
        &["ls-files", "-z", "--others", "--exclude-standard"],
    )?);
    let meta = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned()))
        .current_dir(root)
        .args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--offline",
        ])
        .output()
        .map_err(|e| format!("cargo metadata: {e}"))?;
    if !meta.status.success() {
        return Err(format!("cargo metadata: {}", meta.status));
    }
    let meta: Value =
        serde_json::from_slice(&meta.stdout).map_err(|e| format!("cargo metadata: {e}"))?;
    let prefix = format!(
        "{}/",
        meta["workspace_root"]
            .as_str()
            .ok_or("cargo metadata: no workspace_root")?
    );
    // Package directory (relative, ending in `/`) -> name; and name -> its path dependencies.
    let mut dirs = BTreeMap::new();
    let mut deps: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for p in meta["packages"].as_array().into_iter().flatten() {
        let (Some(name), Some(manifest)) = (p["name"].as_str(), p["manifest_path"].as_str()) else {
            continue;
        };
        let dir = manifest
            .strip_prefix(&prefix)
            .and_then(|m| m.strip_suffix("Cargo.toml"))
            .ok_or_else(|| format!("package {name} outside the workspace: {manifest}"))?;
        dirs.insert(dir.to_owned(), name.to_owned());
        let paths = p["dependencies"].as_array().into_iter().flatten();
        let paths = paths.filter_map(|d| d["path"].as_str());
        deps.insert(
            name.to_owned(),
            paths
                .filter_map(|d| d.strip_prefix(&prefix))
                .map(|d| format!("{d}/"))
                .collect(),
        );
    }
    let mut changed = BTreeSet::new();
    for file in &files {
        if LINT_RULES.contains(&file.as_str()) {
            return Ok(None);
        }
        // The innermost package holding the file (packages nest: test plugins).
        let owner = dirs
            .iter()
            .filter(|(dir, _)| file.starts_with(dir.as_str()))
            .max_by_key(|(dir, _)| dir.len());
        match owner {
            Some((_, name)) => {
                changed.insert(name.clone());
            }
            None if outside_builds(file) => {}
            None => return Ok(None),
        }
    }
    // Reverse dependencies, until nothing new is reached.
    let mut affected = changed;
    loop {
        let more: Vec<String> = deps
            .iter()
            .filter(|(name, _)| !affected.contains(*name))
            .filter(|(_, on)| {
                on.iter()
                    .any(|d| dirs.get(d).is_some_and(|n| affected.contains(n)))
            })
            .map(|(name, _)| name.clone())
            .collect();
        if more.is_empty() {
            break;
        }
        affected.extend(more);
    }
    Ok(Some(affected.into_iter().collect()))
}

/// Whether no build reads `file` ([`NO_BUILD_INPUT`]).
fn outside_builds(file: &str) -> bool {
    let listed = |p: &&str| {
        if p.ends_with('/') {
            file.starts_with(*p)
        } else {
            file == *p
        }
    };
    NO_BUILD_INPUT.iter().any(listed) && !BUILD_INPUT.iter().any(listed)
}

/// The NUL-separated paths `git` prints.
fn git(root: &Path, args: &[&str]) -> Result<Vec<String>> {
    let out = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out
        .stdout
        .split(|b| *b == 0)
        .filter(|f| !f.is_empty())
        .map(|f| String::from_utf8_lossy(f).into_owned())
        .collect())
}
