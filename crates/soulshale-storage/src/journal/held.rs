//! Files that a backup or a copy of a world still has to read. Whoever is about to change one of
//! them first copies it aside, so a save waits at most for the files it changes itself, never for
//! the whole copy.
//!
//! The list is made at one moment, while nothing is written. A file that is not on it is new since
//! then, or was read already: it changes freely. If a file cannot be copied aside (a full disk),
//! the copy fails and the save goes on.
use super::{Arc, FxHashMap, Mutex, Path, PathBuf, fs, io, lock};
use crate::world_copy::KEEP_FREE;
use soulshale_platform::time::SystemTime;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, MutexGuard, PoisonError, RwLock};

/// The lists of the running copies. The [`Journal`](super::Journal) owns them.
pub(crate) struct Copies {
    /// Whether there is one: all a save asks while nothing is copied.
    any: AtomicBool,
    running: Mutex<Vec<Arc<Held>>>,
    /// Held for reading by [`Copies::change`]: no list is made between its question and the change.
    changing: RwLock<()>,
    /// Disk space that files copied aside leave free, in bytes ([`KEEP_FREE`]).
    pub(super) keep_free: AtomicU64,
}

impl Default for Copies {
    fn default() -> Self {
        Copies {
            any: AtomicBool::default(),
            running: Mutex::default(),
            changing: RwLock::default(),
            keep_free: AtomicU64::new(KEEP_FREE),
        }
    }
}

thread_local! {
    /// Those a file writer's thread asks before it replaces a small file.
    static WRITER: RefCell<Option<Arc<Copies>>> = const { RefCell::new(None) };
}

/// Lets this thread, a file writer's, ask `copies` in [`before_change`].
pub(crate) fn attach(copies: Arc<Copies>) {
    WRITER.set(Some(copies));
}

/// [`Copies::before_change`] on the thread of a file writer; nothing on any other.
pub(crate) fn before_change(path: &Path) {
    WRITER.with_borrow(|copies| {
        if let Some(copies) = copies {
            copies.before_change(path);
        }
    });
}

impl std::fmt::Debug for Copies {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Copies")
            .field("any", &self.any)
            .finish_non_exhaustive()
    }
}

impl Copies {
    /// Whether something is being copied.
    pub(super) fn any(&self) -> bool {
        self.any.load(Ordering::Acquire)
    }

    /// Returns once no running copy needs the file `path` as it is.
    pub(crate) fn before_change(&self, path: &Path) {
        if !self.any() {
            return;
        }
        let running = lock(&self.running).clone();
        // Without its folder the file is new.
        let Ok(path) = resolved(path) else {
            return;
        };
        for held in running {
            held.before_change(&path);
        }
    }

    /// Runs `f`, which changes the files `paths`, once no running copy needs them as they are. For
    /// threads that go on while the file writer stands still.
    pub(crate) fn change<T>(&self, paths: &[&Path], f: impl FnOnce() -> T) -> T {
        let _changing = self.changing.read().unwrap_or_else(PoisonError::into_inner);
        for path in paths {
            self.before_change(path);
        }
        f()
    }

    /// Holds the files `paths` as they are now, while the caller keeps everybody from changing
    /// them. What a save changes goes into the new folder `aside`.
    pub(super) fn hold<'a>(
        self: &Arc<Self>,
        aside: PathBuf,
        paths: impl IntoIterator<Item = &'a Path>,
    ) -> io::Result<HeldFiles> {
        let _still = (self.changing.write()).unwrap_or_else(PoisonError::into_inner);
        let mut folder: Option<(&Path, PathBuf)> = None;
        let mut files = FxHashMap::default();
        for path in paths {
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
                continue;
            };
            if folder.as_ref().is_none_or(|(of, _)| *of != parent) {
                folder = match fs::canonicalize(parent) {
                    // Removed since it was listed, with its files.
                    Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                    real => Some((parent, real?)),
                };
            }
            if let Some((_, real)) = &folder {
                files.insert(real.join(name), Place::Original);
            }
        }
        let held = Arc::new(Held {
            aside,
            keep_free: self.keep_free.load(Ordering::Relaxed),
            next: AtomicU64::new(0),
            wanted: AtomicUsize::new(0),
            state: Mutex::new(State {
                files,
                saving: 0,
                failed: None,
            }),
            changed: Condvar::new(),
        });
        let mut running = lock(&self.running);
        running.push(held.clone());
        self.any.store(true, Ordering::Release);
        drop(running);
        Ok(HeldFiles {
            copies: self.clone(),
            held,
        })
    }
}

/// `path` with the real path of its folder: two ways to the same file are one.
fn resolved(path: &Path) -> io::Result<PathBuf> {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => Ok(fs::canonicalize(parent)?.join(name)),
        _ => Err(io::ErrorKind::NotFound.into()),
    }
}

/// Where a file that was not read yet is.
enum Place {
    Original,
    /// The copy reads it in its place, or a save copies it aside: both take one file's time.
    Busy,
    Aside(Kept),
}

/// A file copied aside.
struct Kept {
    path: PathBuf,
    /// When the original was changed last.
    modified: Option<SystemTime>,
}

struct State {
    /// The files that were not read yet, by their real path.
    files: FxHashMap<PathBuf, Place>,
    /// The saves that copy a file aside now.
    saving: usize,
    failed: Option<String>,
}

struct Held {
    aside: PathBuf,
    keep_free: u64,
    next: AtomicU64,
    /// The saves that wait for a file which is [`Place::Busy`].
    wanted: AtomicUsize,
    state: Mutex<State>,
    /// Signalled when a file is not [`Place::Busy`] any more.
    changed: Condvar,
}

impl Held {
    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn before_change(&self, path: &Path) {
        let mut state = lock(&self.state);
        loop {
            match state.files.get_mut(path) {
                None | Some(Place::Aside(_)) => return,
                Some(Place::Busy) => {
                    self.wanted.fetch_add(1, Ordering::Relaxed);
                    state = self.wait(state);
                    self.wanted.fetch_sub(1, Ordering::Relaxed);
                }
                Some(place @ Place::Original) => {
                    *place = Place::Busy;
                    break;
                }
            }
        }
        state.saving = state.saving.saturating_add(1);
        drop(state);
        let kept = self.keep(path);
        let mut state = lock(&self.state);
        state.saving = state.saving.saturating_sub(1);
        state.files.remove(path);
        let mut unused = Vec::new();
        match kept {
            Ok(Some(kept)) if state.failed.is_none() => {
                state.files.insert(path.to_owned(), Place::Aside(kept));
            }
            Ok(kept) => unused.extend(kept),
            Err(e) => {
                let why = format!(
                    "a save changed {} before it was read, and it could not be kept: {e}",
                    path.display()
                );
                state.failed.get_or_insert(why);
                // The space goes back before the save writes. What is read now stays whole.
                state.files.retain(|_, place| match place {
                    Place::Busy => true,
                    Place::Original => false,
                    Place::Aside(kept) => {
                        unused.push(Kept {
                            path: std::mem::take(&mut kept.path),
                            modified: None,
                        });
                        false
                    }
                });
            }
        }
        drop(state);
        for kept in unused {
            remove(&kept.path);
        }
        self.changed.notify_all();
    }

    /// Copies `path` aside; `None` if it is gone.
    fn keep(&self, path: &Path) -> io::Result<Option<Kept>> {
        let meta = match fs::metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            meta => meta?,
        };
        fs::create_dir_all(&self.aside)?;
        let free = fs::free_space(&self.aside).unwrap_or(u64::MAX);
        if free < meta.len().saturating_add(self.keep_free) {
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                format!("only {} MiB are free", free >> 20),
            ));
        }
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        let to = self.aside.join(format!("{n}.tmp"));
        if let Err(e) = fs::copy(path, &to) {
            remove(&to);
            return Err(e);
        }
        Ok(Some(Kept {
            path: to,
            modified: meta.modified().ok(),
        }))
    }
}

fn remove(path: &Path) {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            log::warn!("Cannot remove {}: {e}", path.display());
        }
        _ => {}
    }
}

/// The files of a running backup or copy as they were when it started
/// ([`Journal::hold_files`](super::Journal::hold_files)). Dropping it lets everything go.
#[must_use]
pub struct HeldFiles {
    copies: Arc<Copies>,
    held: Arc<Held>,
}

impl std::fmt::Debug for HeldFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeldFiles")
            .field("aside", &self.held.aside)
            .finish_non_exhaustive()
    }
}

impl HeldFiles {
    /// The file `path` of the list, to be read once: nobody changes it until the result is
    /// dropped. Fails once a file could not be kept.
    pub fn take(&self, path: &Path) -> io::Result<Taken<'_>> {
        let key = resolved(path)?;
        let held = &*self.held;
        let mut state = lock(&held.state);
        loop {
            if let Some(why) = &state.failed {
                return Err(io::Error::other(why.clone()));
            }
            match state.files.get_mut(&key) {
                Some(Place::Busy) => state = held.wait(state),
                Some(place @ Place::Original) => {
                    *place = Place::Busy;
                    return Ok(Taken {
                        held,
                        path: path.to_owned(),
                        modified: None,
                        original: Some(key),
                    });
                }
                Some(Place::Aside(_)) => break,
                // It went before it was read.
                None => return Err(io::ErrorKind::NotFound.into()),
            }
        }
        let Some(Place::Aside(kept)) = state.files.remove(&key) else {
            return Err(io::ErrorKind::NotFound.into());
        };
        Ok(Taken {
            held,
            path: kept.path,
            modified: kept.modified,
            original: None,
        })
    }
}

impl Drop for HeldFiles {
    fn drop(&mut self) {
        let mut running = lock(&self.copies.running);
        running.retain(|held| !Arc::ptr_eq(held, &self.held));
        self.copies
            .any
            .store(!running.is_empty(), Ordering::Release);
        drop(running);
        let mut state = lock(&self.held.state);
        while state.saving > 0 {
            state = self.held.wait(state);
        }
        state.files.clear();
        drop(state);
        self.held.changed.notify_all();
        match fs::remove_dir_all(&self.held.aside) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                log::warn!("Cannot remove {}: {e}", self.held.aside.display());
            }
            _ => {}
        }
    }
}

/// A file taken from [`HeldFiles`] to be read.
#[must_use]
pub struct Taken<'a> {
    held: &'a Held,
    path: PathBuf,
    modified: Option<SystemTime>,
    /// Its real path while it is read in its own place; `None`: a copy that belongs to this.
    original: Option<PathBuf>,
}

impl std::fmt::Debug for Taken<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Taken")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl Taken<'_> {
    /// Where its content is now.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether this is a copy that nobody else knows.
    pub fn is_copy(&self) -> bool {
        self.original.is_none()
    }

    /// Whether a save waits, maybe for this file.
    pub fn is_wanted(&self) -> bool {
        self.held.wanted.load(Ordering::Relaxed) > 0
    }

    /// When the file was changed last; `None` if its own metadata tells.
    pub fn modified(&self) -> Option<SystemTime> {
        self.modified
    }

    /// Puts its content into the new file `to`.
    pub fn copy_to(self, to: &Path) -> io::Result<()> {
        if self.is_copy() && fs::rename(&self.path, to).is_ok() {
            return Ok(());
        }
        fs::copy(&self.path, to).map(drop)
    }
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        match &self.original {
            Some(key) => {
                lock(&self.held.state).files.remove(key);
                self.held.changed.notify_all();
            }
            None => remove(&self.path),
        }
    }
}
