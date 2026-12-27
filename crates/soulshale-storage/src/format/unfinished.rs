//! The unfinished folder of an export: next to the target, which gets the worlds with a rename
//! once all of them are on the disk. So a server never finds half a world there, also after a
//! kill or a power failure in the middle of an export.

use std::io;
use std::path::{Path, PathBuf};

use soulshale_platform::fs;

use crate::files;

/// Name of the unfinished folder, with `-<target>` when it lies beside the target.
const UNFINISHED: &str = ".soulshale-unfinished-export";

/// An export that is being written; dropped before [`Unfinished::place`], all of it is removed.
pub(super) struct Unfinished {
    folder: PathBuf,
    target: PathBuf,
    /// The target folder was there before: the unfinished folder lies in it (it can be a disk of
    /// its own), and only the worlds are moved.
    inside: bool,
    lock_path: PathBuf,
    /// Held as long as the export runs, so that another one does not take the folder for a leftover.
    _lock: fs::File,
}

impl Unfinished {
    /// A new empty folder for the export to `target`; what a killed export left there is removed.
    pub(super) fn new(target: &Path) -> io::Result<Unfinished> {
        let inside = target.is_dir();
        let folder = if inside {
            target.join(UNFINISHED)
        } else {
            let name = target.file_name().ok_or(io::ErrorKind::InvalidInput)?;
            if target.symlink_metadata().is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} exists already and is no folder", target.display()),
                ));
            }
            let mut unfinished = std::ffi::OsString::from(UNFINISHED);
            unfinished.push("-");
            unfinished.push(name);
            target.with_file_name(unfinished)
        };
        if let Some(parent) = folder.parent() {
            fs::create_dir_all(parent)?;
        }
        let lock_path = files::with_suffix(&folder, ".lock");
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)?;
        // A file system without locks goes without.
        if let Err(fs::TryLockError::WouldBlock) = fs::try_lock(&lock) {
            return Err(io::Error::new(
                io::ErrorKind::ResourceBusy,
                format!("another export to {} is running", target.display()),
            ));
        }
        match fs::remove_dir_all(&folder) {
            Ok(()) => log::info!("Removed the unfinished export {}", folder.display()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        fs::create_dir(&folder)?;
        Ok(Unfinished {
            folder,
            target: target.to_path_buf(),
            inside,
            lock_path,
            _lock: lock,
        })
    }

    pub(super) fn folder(&self) -> &Path {
        &self.folder
    }

    /// Syncs the complete export and gives it its place. `levels` are its world folders, the
    /// main one first.
    pub(super) fn place(self, levels: &[PathBuf]) -> io::Result<()> {
        sync_tree(&self.folder)?;
        if self.inside {
            self.place_levels(levels)?;
        } else {
            fs::rename(&self.folder, &self.target)?;
        }
        if let Err(e) = files::sync_parent(&self.folder) {
            log::warn!("Cannot sync the folder of {}: {e}", self.folder.display());
        }
        Ok(())
    }

    /// Moves the worlds into the target, the main one last: a server finds no world before all
    /// of them are there.
    fn place_levels(&self, levels: &[PathBuf]) -> io::Result<()> {
        let mut placed = Vec::new();
        for level in levels.iter().rev() {
            // A folder inside another one moves with it.
            if levels.iter().any(|l| l != level && level.starts_with(l)) {
                continue;
            }
            let (from, to) = (self.folder.join(level), self.target.join(level));
            let moved = to
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| fs::rename(&from, &to));
            if let Err(e) = moved {
                for (from, to) in placed {
                    let _ = fs::rename(to, from);
                }
                return Err(e);
            }
            placed.push((from, to));
        }
        Ok(())
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        match fs::remove_dir_all(&self.folder) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                log::warn!("Cannot remove {}: {e}", self.folder.display());
            }
            _ => {}
        }
        let _ = fs::remove_file(&self.lock_path);
    }
}

fn sync_tree(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_tree(&entry.path())?;
        } else {
            fs::sync_file(&entry.path())?;
        }
    }
    fs::sync_dir(dir)
}
