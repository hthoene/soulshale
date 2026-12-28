//! Copying the files of one running world into another folder.
//!
//! The caller keeps the source as it is until [`data`] and [`list_records`] return, and holds the
//! listed chunk records for [`records`]
//! ([`Journal::hold_files`](crate::journal::Journal::hold_files)).
//! The copy goes into a folder no world is loaded from ([`crate::deleted::staging`]) and gets its
//! place with one rename once all of it is on the disk ([`finish`]): a stop at any point leaves the
//! whole copy or none.

use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use soulshale_platform::fs::{self, File};
use soulshale_platform::time::{Duration, Instant, now};

use crate::files;
use crate::journal::{HeldFiles, Taken};
use soulshale_platform::disk_space::DiskSpace;

/// The folders of a dimension's chunk records, with that of the values too large for them.
const RECORDS: [&str; 4] = ["region", "entities", "poi", "set-aside"];

/// What a copy with a limit writes at once, in bytes.
const PIECE: u64 = 1 << 20;

/// How long a copy pauses at most before it looks whether it has to stop or a save waits for it.
const PAUSE: Duration = Duration::from_millis(100);

/// The folder in an unfinished copy for the files that change before they are copied.
pub const ASIDE: &str = "held.tmp";

/// The world's UUID, which a copy must not share.
const UUID_FILE: &str = "data/paper/metadata.dat";

fn check(stop: &AtomicBool) -> io::Result<()> {
    if stop.load(Ordering::Relaxed) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "the server stops",
        ));
    }
    Ok(())
}

fn missing_is_none<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        other => other.map(Some),
    }
}

/// How far a copy is.
#[derive(Debug, Default)]
pub struct Progress {
    done: AtomicU64,
    total: AtomicU64,
}

impl Progress {
    /// The bytes copied so far and those there are, 0 until the files are listed.
    pub fn get(&self) -> (u64, u64) {
        let done = self.done.load(Ordering::Acquire);
        (done, self.total.load(Ordering::Acquire))
    }
}

/// Disk space that a copy of a running world leaves to the server, in bytes.
pub const KEEP_FREE: u64 = 1 << 30;

/// How fast a copy may be.
#[derive(Debug)]
pub struct Pace {
    /// Bytes per second; 0: as fast as the disk allows.
    limit: u64,
    space: DiskSpace,
    /// Whether the file system may still turn out to share blocks between files.
    clones: bool,
    /// When the next piece may be written.
    due: Instant,
}

impl Pace {
    /// At most `limit` bytes per second on average, 0 for no limit, as long as `keep_free` bytes of
    /// the disk stay free.
    pub fn new(limit: u64, keep_free: u64) -> Pace {
        Pace {
            limit,
            space: DiskSpace::new(keep_free),
            clones: true,
            due: now(),
        }
    }

    /// `bytes` were written. Time in which nothing was is not made up for.
    #[allow(
        clippy::cast_precision_loss,
        reason = "a pause needs no exact number of bytes"
    )]
    fn wrote(&mut self, bytes: u64) {
        if self.limit > 0 {
            let pause = Duration::from_secs_f64(bytes as f64 / self.limit as f64);
            let from = self.due.max(now());
            self.due = from.checked_add(pause).unwrap_or(from);
        }
    }

    /// Waits until the next piece is due, or `hurry`.
    fn wait(&self, stop: &AtomicBool, hurry: impl Fn() -> bool) -> io::Result<()> {
        loop {
            check(stop)?;
            let left = self.due.saturating_duration_since(now());
            if left.is_zero() || hurry() {
                return Ok(());
            }
            soulshale_platform::thread::sleep(left.min(PAUSE));
        }
    }

    /// Copies `file` to the new file `to` piece by piece; `wrote` gets the bytes of each. Where the
    /// file system shares blocks there is nothing to wait for.
    fn copy(
        &mut self,
        file: &Taken<'_>,
        to: &Path,
        stop: &AtomicBool,
        mut wrote: impl FnMut(u64),
    ) -> io::Result<()> {
        let Some(from) = missing_is_none(File::open(file.path()))? else {
            return Ok(());
        };
        let mut out = File::create(to)?;
        if self.clones {
            if fs::clone_file(&from, &out).is_ok() {
                return Ok(());
            }
            self.clones = false;
        }
        let mut piece = Vec::new();
        loop {
            piece.clear();
            (&from).take(PIECE).read_to_end(&mut piece)?;
            if piece.is_empty() {
                return Ok(());
            }
            self.wait(stop, || file.is_wanted())?;
            self.space.take(to, piece.len() as u64)?;
            out.write_all(&piece)?;
            self.wrote(piece.len() as u64);
            wrote(piece.len() as u64);
        }
    }
}

/// Copies the files below `from`, without links and temporary files.
fn copy_tree(from: &Path, to: &Path, space: &mut DiskSpace, stop: &AtomicBool) -> io::Result<()> {
    let at = |path: &Path| {
        let path = path.to_path_buf();
        move |e: io::Error| io::Error::new(e.kind(), format!("{}: {e}", path.display()))
    };
    let Some(entries) = missing_is_none(fs::read_dir(from)).map_err(at(from))? else {
        return Ok(());
    };
    fs::create_dir_all(to).map_err(at(to))?;
    for entry in entries {
        check(stop)?;
        let entry = entry?;
        let (path, name) = (entry.path(), entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&path, &to.join(&name), space, stop)?;
        } else if kind.is_file() && path.extension().is_none_or(|ext| ext != "tmp") {
            let Some(meta) = missing_is_none(entry.metadata()).map_err(at(&path))? else {
                continue;
            };
            space.take(to, meta.len()).map_err(at(&path))?;
            fs::copy(&path, to.join(&name)).map_err(at(&path))?;
        }
    }
    Ok(())
}

/// Copies the saved data (`data/`) of the dimension folder `from` to `to`, all but its UUID.
pub fn data(from: &Path, to: &Path, stop: &AtomicBool) -> io::Result<()> {
    let mut space = DiskSpace::new(KEEP_FREE);
    copy_tree(&from.join("data"), &to.join("data"), &mut space, stop)?;
    missing_is_none(fs::remove_file(to.join(UUID_FILE))).map(drop)
}

/// The files with the chunks, entities and POI of the dimension folder `dir`, each with its size.
pub fn list_records(dir: &Path) -> io::Result<Vec<(PathBuf, u64)>> {
    let mut files = Vec::new();
    for folder in RECORDS {
        let Some(entries) = missing_is_none(fs::read_dir(dir.join(folder)))? else {
            continue;
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_file()
                && path.extension().is_none_or(|ext| ext != "tmp")
                && let Some(meta) = missing_is_none(entry.metadata())?
            {
                files.push((path, meta.len()));
            }
        }
    }
    Ok(files)
}

/// Copies the `files` of [`list_records`] from the dimension folder `from` to `to` as they were
/// when they were `held`, and tells `progress`.
pub fn records(
    files: &[(PathBuf, u64)],
    held: &HeldFiles,
    (from, to): (&Path, &Path),
    mut pace: Pace,
    progress: &Progress,
    stop: &AtomicBool,
) -> io::Result<()> {
    let total = files.iter().map(|(_, len)| len).sum();
    progress.total.store(total, Ordering::Release);
    let mut before = 0_u64;
    for (path, len) in files {
        // Nobody waits for a file during this pause.
        pace.wait(stop, || false)?;
        let mut done = before;
        before = before.saturating_add(*len);
        let target = to.join(path.strip_prefix(from).map_err(io::Error::other)?);
        if let Some(folder) = target.parent() {
            fs::create_dir_all(folder)?;
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let Some(file) = missing_is_none(held.take(path))? else {
            progress.done.store(before, Ordering::Release);
            continue;
        };
        let at = |e: io::Error| io::Error::new(e.kind(), format!("{}: {e}", path.display()));
        if pace.limit == 0 {
            if !file.is_copy() {
                pace.space.take(&target, *len).map_err(at)?;
            }
            let _gate = (!file.is_copy()).then(|| crate::region::gate(&name));
            missing_is_none(file.copy_to(&target)).map_err(at)?;
        } else {
            if file.is_copy() {
                missing_is_none(file.copy_to(&target)).map_err(at)?;
                pace.wrote(*len);
            } else {
                let copied = pace.copy(&file, &target, stop, |bytes| {
                    done = done.saturating_add(bytes).min(before);
                    progress.done.store(done, Ordering::Release);
                });
                // A save that waits for it goes on before the sync.
                drop(file);
                copied.map_err(at)?;
            }
            // Else all of it would be written at once in the end.
            missing_is_none(sync_file(&target)).map_err(at)?;
        }
        progress.done.store(before, Ordering::Release);
    }
    Ok(())
}

/// The bytes of the chunk records in the dimension folder `dir`.
pub fn records_size(dir: &Path) -> u64 {
    RECORDS
        .iter()
        .filter_map(|folder| fs::read_dir(dir.join(folder)).ok())
        .flatten()
        .filter_map(|entry| entry.ok()?.metadata().ok())
        .map(|meta| meta.len())
        .sum()
}

fn sync_file(path: &Path) -> io::Result<()> {
    // Windows syncs only a file that is open for writing.
    let file = fs::OpenOptions::new().write(true).open(path);
    files::sync(&file.or_else(|_| File::open(path))?)
}

/// Syncs every file and folder below `dir` and `dir` itself.
fn sync_tree(dir: &Path, stop: &AtomicBool) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        check(stop)?;
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_tree(&entry.path(), stop)?;
        } else {
            sync_file(&entry.path())?;
        }
    }
    files::sync_directory(dir)
}

/// Puts the complete copy `staged` on the disk, then in its place `target`, where nothing may be
/// but an empty folder.
pub fn finish(staged: &Path, target: &Path, stop: &AtomicBool) -> io::Result<()> {
    sync_tree(staged, stop)?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    // Fails for a folder with files in it.
    missing_is_none(fs::remove_dir(target))?;
    fs::rename(staged, target)?;
    for path in [target, staged] {
        if let Err(e) = files::sync_parent(path) {
            log::warn!("Cannot sync the folder of {}: {e}", path.display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_gets_its_place_whole_or_not_at_all() {
        let dir = std::env::temp_dir().join(format!("soulshale-copy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let from = dir.join("dimensions/minecraft/a");
        for file in ["region/r.0.0.swr", "data/minecraft/raids.dat", UUID_FILE] {
            fs::create_dir_all(from.join(file).parent().unwrap()).unwrap();
            fs::write(from.join(file), file).unwrap();
        }
        fs::write(from.join("region/r.1.0.swr.tmp"), "half").unwrap();
        let (go, stop) = (AtomicBool::new(false), AtomicBool::new(true));
        let staged = crate::deleted::staging(&dir).unwrap();
        assert!(staged.starts_with(dir.join(crate::deleted::DIR)));
        let journal = crate::journal::Journal::new(&dir, &dir);
        let files = list_records(&from).unwrap();
        let paths = files.iter().map(|(path, _)| &**path);
        let held = journal
            .hold_files(staged.join(ASIDE), KEEP_FREE, paths)
            .unwrap();
        let copy = |stop| {
            let progress = Progress::default();
            let pace = Pace::new(0, 0);
            records(&files, &held, (&from, &staged), pace, &progress, stop).map(|()| progress.get())
        };
        assert!(copy(&stop).is_err());
        assert_eq!(copy(&go).unwrap(), (16, 16));
        drop(held);
        data(&from, &staged, &go).unwrap();
        let target = dir.join("dimensions/minecraft/b");
        assert!(finish(&staged, &target, &stop).is_err() && !target.exists());
        // Another world came there meanwhile: it stays.
        fs::create_dir_all(target.join("region")).unwrap();
        assert!(finish(&staged, &target, &go).is_err() && staged.is_dir());
        fs::remove_dir(target.join("region")).unwrap();
        finish(&staged, &target, &go).unwrap();
        assert!(!staged.exists() && !target.join(UUID_FILE).exists());
        assert!(!target.join("region/r.1.0.swr.tmp").exists());
        for file in ["region/r.0.0.swr", "data/minecraft/raids.dat"] {
            assert_eq!(fs::read_to_string(target.join(file)).unwrap(), file);
        }
        assert_eq!(records_size(&target), 16);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A copy ends before less than its limit is free, though something else fills the disk since it
    /// began.
    #[test]
    fn a_copy_stops_before_the_disk_is_full() {
        use soulshale_platform::disk_space::simulated::FREE;
        let dir = std::env::temp_dir().join(format!("soulshale-copy-full-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let from = dir.join("world");
        for folder in ["region", "data"] {
            fs::create_dir_all(from.join(folder)).unwrap();
        }
        for file in ["region/r.0.0.swr", "region/r.1.0.swr", "data/maps.dat"] {
            fs::write(from.join(file), vec![7; 12 << 20]).unwrap();
        }
        let journal = crate::journal::Journal::new(&dir, &dir);
        let files = list_records(&from).unwrap();
        let go = AtomicBool::new(false);
        for (n, limit) in [0, u64::MAX].into_iter().enumerate() {
            let to = dir.join(n.to_string());
            let copy = |free| {
                let paths = files.iter().map(|(path, _)| &**path);
                let held = journal
                    .hold_files(dir.join(ASIDE), KEEP_FREE, paths)
                    .unwrap();
                let mut pace = Pace::new(limit, KEEP_FREE);
                pace.clones = false;
                FREE.set(free);
                let copied = records(&files, &held, (&from, &to), pace, &Progress::default(), &go);
                assert!(FREE.replace(None).is_none_or(|free| free >= KEEP_FREE));
                copied
            };
            let error = copy(Some(KEEP_FREE + (20 << 20))).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::StorageFull, "{error}");
            copy(None).unwrap();
        }
        FREE.set(Some(KEEP_FREE));
        let error = data(&from, &dir.join("data-only"), &go).unwrap_err();
        FREE.set(None);
        assert_eq!(error.kind(), io::ErrorKind::StorageFull, "{error}");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A copy with a limit takes its time, tells how far it is, lets a save go on that waits for
    /// the file it reads, and ends at once when it has to stop.
    #[test]
    fn a_copy_with_a_limit_takes_its_time() {
        let dir = std::env::temp_dir().join(format!("soulshale-pace-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let from = dir.join("world");
        fs::create_dir_all(from.join("region")).unwrap();
        let region = |n: u8| from.join(format!("region/r.{n}.0.swr"));
        let content = |n: u8| vec![n; 3 << 20];
        for n in [1, 2] {
            fs::write(region(n), content(n)).unwrap();
        }
        let journal = crate::journal::Journal::new(&dir, &dir);
        let files = list_records(&from).unwrap();
        let stop = AtomicBool::new(false);
        // Copies while `meanwhile` runs: how long that took, how it ended and how far it came.
        let copy = |to: &Path, limit: u64, meanwhile: &dyn Fn(&Progress)| {
            let paths = files.iter().map(|(path, _)| &**path);
            let held = journal
                .hold_files(dir.join(ASIDE), KEEP_FREE, paths)
                .unwrap();
            let progress = Progress::default();
            let mut pace = Pace::new(limit, 0);
            pace.clones = false;
            let started = now();
            let copied = std::thread::scope(|threads| {
                let copy = || records(&files, &held, (&from, to), pace, &progress, &stop);
                let copy = threads.spawn(copy);
                meanwhile(&progress);
                copy.join().unwrap()
            });
            (started.elapsed(), copied, progress.get())
        };
        let begun = |progress: &Progress| {
            while progress.get().0 == 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let whole = |to: &Path| {
            let same = |n| fs::read(to.join(format!("region/r.{n}.0.swr"))).unwrap() == content(n);
            same(1) && same(2)
        };
        let total = 6 << 20;
        let to = dir.join("slow");
        let (took, copied, progress) = copy(&to, 8 << 20, &|progress| {
            let mut last = 0;
            while last < total {
                let (done, all) = progress.get();
                assert!(done >= last && done <= all && (all == 0 || all == total));
                last = done;
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        copied.unwrap();
        // The last piece needs no pause.
        assert!(took >= Duration::from_millis(600), "{took:?}");
        assert!(whole(&to) && progress == (total, total));

        // The file that is read just now would take two seconds more.
        let to = dir.join("saved");
        let (_, copied, _) = copy(&to, 1 << 20, &|progress| {
            begun(progress);
            let started = now();
            for n in [1, 2] {
                journal.copies().before_change(&region(n));
                fs::write(region(n), "new").unwrap();
            }
            let waited = started.elapsed();
            assert!(waited < Duration::from_millis(1500), "{waited:?}");
        });
        copied.unwrap();
        assert!(whole(&to));

        for n in [1, 2] {
            fs::write(region(n), content(n)).unwrap();
        }
        let (_, copied, (done, _)) = copy(&dir.join("stopped"), 1 << 20, &|progress| {
            begun(progress);
            stop.store(true, Ordering::Relaxed);
        });
        assert_eq!(copied.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert!(done <= 2 << 20, "{done}");
        fs::remove_dir_all(&dir).unwrap();
    }
}
