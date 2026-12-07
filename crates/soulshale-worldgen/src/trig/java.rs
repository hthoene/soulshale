//! Java's own `Math.sin`/`Math.cos` for the rare world generation decisions that hinge on their
//! last ulp (#300, see [`super::UlpSensitiveSinCos`]).
//!
//! The JVM computes them with a platform intrinsic that is not correctly rounded, so no own
//! implementation matches it everywhere. [`JavaTrig`] asks a small helper JVM
//! (`trig/SoulshaleTrig.java`) instead. The helper starts on the first question, answers
//! over its stdin/stdout and stops again after a minute without questions; answers are cached.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rustc_hash::FxHashMap;

/// Java's `(Math.sin(x), Math.cos(x))` for an angle, where available.
pub trait TrigOracle: Send + Sync + std::fmt::Debug {
    /// `(Math.sin(x), Math.cos(x))` as Java computes them, or `None` when it cannot answer.
    fn sin_cos(&self, x: f64) -> Option<(f64, f64)>;
}

/// `SoulshaleTrig.java` compiled (`javac --release 8 -g:none`).
const HELPER_CLASS: &[u8] = include_bytes!("SoulshaleTrig.class");

/// How long the helper JVM stays without questions before it stops.
const IDLE: Duration = Duration::from_secs(60);

/// Most answers kept; the cache starts over when full.
const CACHE: usize = 4096;

/// [`TrigOracle`] backed by a helper JVM on the `java` binary given.
#[derive(Debug)]
pub struct JavaTrig {
    java: PathBuf,
    state: Arc<Mutex<State>>,
}

#[derive(Debug, Default)]
struct State {
    helper: Option<Helper>,
    cache: FxHashMap<u64, (f64, f64)>,
    last_use: Option<Instant>,
    /// Set once the helper failed: no further attempts.
    failed: bool,
}

#[derive(Debug)]
struct Helper {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    /// The class directory, removed after the first answer (the JVM has loaded the class).
    class_dir: Option<PathBuf>,
}

impl Drop for Helper {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(dir) = self.class_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

impl JavaTrig {
    /// An oracle on `java` (the `java` binary of a Java 8+ runtime). `None` off `x86_64`: the JVM's
    /// `Math.sin`/`Math.cos` differ between platforms (on `aarch64` in several percent of the
    /// angles), and Vanilla on `x86_64` is the reference.
    pub fn new(java: &Path) -> Option<Self> {
        if !cfg!(target_arch = "x86_64") {
            return None;
        }
        Some(Self {
            java: java.to_owned(),
            state: Arc::default(),
        })
    }

    /// The `java` binary of `$SOULSHALE_JAVA_HOME`, `$JAVA_HOME` or the `PATH`, if any.
    pub fn find_java() -> Option<PathBuf> {
        let exe = format!("java{}", std::env::consts::EXE_SUFFIX);
        ["SOULSHALE_JAVA_HOME", "JAVA_HOME"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(|home| PathBuf::from(home).join("bin").join(&exe))
            .chain(
                std::env::var_os("PATH")
                    .iter()
                    .flat_map(std::env::split_paths)
                    .map(|dir| dir.join(&exe))
                    .collect::<Vec<_>>(),
            )
            .find(|java| java.is_file())
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts the helper and the watcher that stops it when idle.
    fn start(&self) -> std::io::Result<Helper> {
        let class_dir = private_dir()?;
        std::fs::write(class_dir.join("SoulshaleTrig.class"), HELPER_CLASS)?;
        let spawned = Command::new(&self.java)
            .args([
                "-Xint",
                "-XX:+UseSerialGC",
                "-Xmx4m",
                "-Xss256k",
                "-XX:-UsePerfData",
                "-cp",
            ])
            .arg(&class_dir)
            .arg("SoulshaleTrig")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&class_dir);
                return Err(e);
            }
        };
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(std::io::Error::other("helper without pipes"));
        };
        let state = Arc::downgrade(&self.state);
        std::thread::Builder::new()
            .name("java-trig-idle".to_owned())
            .spawn(move || stop_when_idle(&state))?;
        Ok(Helper {
            child,
            stdin,
            stdout,
            class_dir: Some(class_dir),
        })
    }

    fn ask(&self, state: &mut State, x: f64) -> std::io::Result<(f64, f64)> {
        if state.helper.is_none() {
            state.helper = Some(self.start()?);
        }
        let Some(helper) = state.helper.as_mut() else {
            return Err(std::io::Error::other("no helper"));
        };
        helper.stdin.write_all(&x.to_be_bytes())?;
        helper.stdin.flush()?;
        let mut answer = [0; 16];
        helper.stdout.read_exact(&mut answer)?;
        if let Some(dir) = helper.class_dir.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
        let (sin, cos) = answer.split_at(8);
        let bits = |b: &[u8]| f64::from_be_bytes(b.try_into().unwrap_or_default());
        Ok((bits(sin), bits(cos)))
    }
}

impl TrigOracle for JavaTrig {
    fn sin_cos(&self, x: f64) -> Option<(f64, f64)> {
        let mut state = self.lock();
        if let Some(&answer) = state.cache.get(&x.to_bits()) {
            return Some(answer);
        }
        if state.failed {
            return None;
        }
        state.last_use = Some(Instant::now());
        match self.ask(&mut state, x) {
            Ok(answer) => {
                if state.cache.len() >= CACHE {
                    state.cache.clear();
                }
                state.cache.insert(x.to_bits(), answer);
                Some(answer)
            }
            Err(e) => {
                state.helper = None;
                state.failed = true;
                log::warn!(
                    "Java's Math.sin/cos are not available for world generation ({} failed: \
                     {e}); a few iceberg blocks may differ from Vanilla",
                    self.java.display()
                );
                None
            }
        }
    }
}

/// Stops the helper once it had no question for [`IDLE`]; ends with it.
fn stop_when_idle(state: &std::sync::Weak<Mutex<State>>) {
    loop {
        std::thread::sleep(IDLE / 4);
        let Some(state) = state.upgrade() else {
            return;
        };
        let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.helper.is_none() {
            return;
        }
        if state.last_use.is_none_or(|t| t.elapsed() >= IDLE) {
            state.helper = None;
            return;
        }
    }
}

/// A new directory only this process uses, for the helper's class file.
fn private_dir() -> std::io::Result<PathBuf> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let dir =
        std::env::temp_dir().join(format!("soulshale-trig-{}-{nanos:09}", std::process::id()));
    // `create_dir` fails when the path exists: nobody else's class is ever loaded.
    std::fs::create_dir(&dir)?;
    Ok(dir)
}
