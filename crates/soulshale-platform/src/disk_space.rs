//! Disk space that backups, copies of worlds and other large writes leave to the saves of the
//! running server.

use std::io::{self, Read};
use std::path::Path;

use crate::fs;

/// Disk space that large writes leave free, in bytes, where they have no higher limit of their own.
pub const KEEP_FREE: u64 = 256 << 20;

/// How much may be written before the free space is asked for again, in bytes: the server and
/// other programs fill the disk meanwhile.
const STEP: u64 = 8 << 20;

/// Counts what is written and ends it before the disk has less than `keep_free` bytes left.
#[derive(Debug)]
pub struct DiskSpace {
    keep_free: u64,
    /// Bytes that may be written before the next look.
    allowed: u64,
}

impl DiskSpace {
    /// A count that leaves `keep_free` bytes of the disk free.
    #[must_use]
    pub fn new(keep_free: u64) -> DiskSpace {
        DiskSpace {
            keep_free,
            allowed: 0,
        }
    }

    /// Before `bytes` are written to the disk of `path`.
    ///
    /// # Errors
    /// [`io::ErrorKind::StorageFull`] when less than the limit would be left.
    pub fn take(&mut self, path: &Path, bytes: u64) -> io::Result<()> {
        if bytes > self.allowed {
            let free = free(path);
            let room = free.saturating_sub(self.keep_free);
            if bytes > room {
                return Err(too_little(free));
            }
            self.allowed = room.min(STEP.max(bytes));
        }
        self.allowed = self.allowed.saturating_sub(bytes);
        #[cfg(any(test, feature = "fault-injection"))]
        simulated::wrote(bytes);
        Ok(())
    }

    /// `content`, of which every byte read is about to be written to the disk of `path`.
    pub fn taken_by<'a>(&'a mut self, path: &'a Path, content: impl Read + 'a) -> impl Read {
        Counted {
            content,
            path,
            space: self,
        }
    }
}

struct Counted<'a, R> {
    content: R,
    path: &'a Path,
    space: &'a mut DiskSpace,
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.content.read(buf)?;
        self.space.take(self.path, n as u64)?;
        Ok(n)
    }
}

/// The error of what stops with `free` bytes of the disk free.
#[must_use]
pub fn too_little(free: u64) -> io::Error {
    io::Error::new(
        io::ErrorKind::StorageFull,
        format!("too little disk space: only {} MiB are free", free >> 20),
    )
}

/// Bytes free on the disk of `path`; no limit where the target does not tell.
fn free(path: &Path) -> u64 {
    #[cfg(any(test, feature = "fault-injection"))]
    if let Some(free) = simulated::FREE.get() {
        return free;
    }
    fs::free_space(path).unwrap_or(u64::MAX)
}

/// A disk of a chosen size, for tests (feature `fault-injection`, never in a release build).
#[cfg(any(test, feature = "fault-injection"))]
pub mod simulated {
    use std::cell::Cell;

    thread_local! {
        /// The free space this thread finds instead of the real one; what it writes takes it.
        pub static FREE: Cell<Option<u64>> = const { Cell::new(None) };
    }

    pub(super) fn wrote(bytes: u64) {
        FREE.set(FREE.get().map(|free| free.saturating_sub(bytes)));
    }
}

#[cfg(test)]
mod tests {
    use super::simulated::FREE;
    use super::*;

    /// The limit holds to the byte, also when something else fills the disk between two looks.
    #[test]
    fn the_limit_stays_free() {
        let path = Path::new("");
        let mut space = DiskSpace::new(100);
        FREE.set(Some(100 + STEP));
        space.take(path, 1).unwrap();
        assert!(space.take(path, STEP).is_err());
        space.take(path, STEP - 1).unwrap();
        assert_eq!(FREE.get(), Some(100));
        assert!(space.take(path, 1).is_err());

        FREE.set(Some(100 + 3 * STEP));
        space.take(path, 1).unwrap();
        FREE.set(Some(50));
        assert!(
            (0..STEP)
                .step_by(1 << 20)
                .any(|_| space.take(path, 1 << 20).is_err())
        );
        FREE.set(None);
    }

    /// Every system tells the free space, for a folder and for a path that is not there yet.
    #[cfg(any(unix, windows))]
    #[test]
    fn the_free_space_is_plausible() {
        let dir = std::env::temp_dir();
        for path in [dir.join("soulshale-not-there/a"), dir] {
            let free = fs::free_space(&path).unwrap();
            assert!((1 << 10..1 << 60).contains(&free), "{free} bytes free");
        }
    }
}
