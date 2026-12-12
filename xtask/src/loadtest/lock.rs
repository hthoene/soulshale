//! The benchmark machine's lock (`soulshale-bench lock`), held by every run that restarts the
//! benchmark instances.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

use crate::Result;

/// The test server's benchmark lock: `xtask loadtest` and `xtask bench` restart the benchmark
/// instances (30900, 30901), so only one run may use them at a time. Held while this lives.
pub(crate) struct Lock(Option<Child>);

/// Names the host whose benchmark lock a calling `xtask ab` already holds for this run: the
/// run measures there without taking it again (it would wait for itself).
pub(crate) const LOCK_HELD: &str = "SOULSHALE_BENCH_LOCK_HELD";

impl Lock {
    /// Waits for the lock; `owner` is shown to runs that wait for it.
    pub(crate) fn take(host: &str, owner: &str) -> Result<Self> {
        Self::take_with(host, "soulshale-bench lock", owner)
    }

    /// Waits for a lock of the same protocol taken by the remote command `lock` (for example
    /// `soulshale-lock` on soulshale-test2).
    pub(crate) fn take_with(host: &str, lock: &str, owner: &str) -> Result<Self> {
        if std::env::var(LOCK_HELD).is_ok_and(|h| h == host) {
            return Ok(Self(None));
        }
        let mut child = Command::new("ssh")
            .args([host, &format!("{lock} '{}'", owner.replace('\'', ""))])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("ssh: {e}"))?;
        let out = child.stdout.take().ok_or("no ssh output")?;
        for line in BufReader::new(out).lines().map_while(std::io::Result::ok) {
            if let Some(holder) = line.strip_prefix("busy") {
                println!("waiting for the lock on {host} (held by{holder})");
            } else if line == "locked" {
                return Ok(Self(Some(child)));
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        Err(format!("cannot take the lock on {host}"))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let Some(child) = &mut self.0 else { return };
        drop(child.stdin.take());
        let _ = child.kill();
        let _ = child.wait();
    }
}
