//! The folder of a new world: copied from the template into an unfinished folder next to it, which
//! gets the world's name with one rename once all of it is on the disk. So a folder with a world's
//! name is always whole, also after a kill or a power failure in the middle of a copy.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use soulshale_platform::disk_space::{DiskSpace, KEEP_FREE};
use soulshale_protocol::types::Uuid;

use super::{NO_SPACE, NOT_CREATED};

/// Start of the name of an unfinished folder: `.unfinished-<world folder>-<number>`.
const UNFINISHED: &str = ".unfinished-";
/// Held shared by every process that copies a template, and alone by one that removes what a kill
/// left: during `proxy upgrade` two processes use the folder of the worlds.
const LOCK: &str = ".unfinished.lock";

/// Makes a new world's folder from `template` (or empty); a folder that is already there is
/// kept. If it failed (the unfinished folder is removed), why, for the player: a copy leaves
/// [`KEEP_FREE`] bytes of the disk to the running servers.
pub(super) fn make(template: Option<&Path>, dir: &Path) -> Result<(), &'static str> {
    if dir.exists() {
        return Ok(());
    }
    let made = match template {
        Some(template) => copy_whole(template, dir),
        None => fs::create_dir_all(dir),
    };
    made.map_err(|e| {
        log::warn!("Cannot create the world folder {}: {e}", dir.display());
        if e.kind() == io::ErrorKind::StorageFull {
            NO_SPACE
        } else {
            NOT_CREATED
        }
    })
}

fn copy_whole(template: &Path, dir: &Path) -> io::Result<()> {
    // Asked for all of it first, then again while other programs fill the disk.
    DiskSpace::new(KEEP_FREE).take(dir, tree_size(template)?)?;
    let parent = dir.parent().unwrap_or(Path::new(""));
    fs::create_dir_all(parent)?;
    let lock = open_lock(parent)?;
    // Without locks on this file system nobody removes unfinished folders either.
    let _ = lock.lock_shared();
    let unfinished = new_unfinished(dir)?;
    let placed = copy_tree(template, &unfinished, &mut DiskSpace::new(KEEP_FREE))
        .and_then(|()| fs::rename(&unfinished, dir));
    if let Err(e) = placed {
        let _ = fs::remove_dir_all(&unfinished);
        // Another process made the same world meanwhile: that one stays.
        return if dir.is_dir() { Ok(()) } else { Err(e) };
    }
    if let Err(e) = sync_dir(parent) {
        log::warn!("Cannot sync {}: {e}", parent.display());
    }
    Ok(())
}

fn open_lock(folder: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(folder.join(LOCK))
}

/// A new empty folder for the unfinished copy that becomes `dir`.
fn new_unfinished(dir: &Path) -> io::Result<PathBuf> {
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    let mut number = 0_u64;
    loop {
        let folder = dir.with_file_name(format!("{UNFINISHED}{name}-{number}"));
        match fs::create_dir(&folder) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                number = number.saturating_add(1);
            }
            created => return created.map(|()| folder),
        }
    }
}

/// Whether [`new_unfinished`] gives a world's copy the name `name`.
fn is_unfinished(name: &str) -> bool {
    name.strip_prefix(UNFINISHED)
        .and_then(|rest| rest.split_once('-'))
        .is_some_and(|(world, number)| {
            Uuid::parse(world).is_some_and(|id| id.simple() == world)
                && number.parse::<u64>().is_ok()
        })
}

/// Removes the unfinished folders in `folder` that a kill left, unless another process is copying
/// (the next start removes them then).
pub(super) fn remove_unfinished(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let left: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|e| e.file_name().to_str().is_some_and(is_unfinished))
        .map(|e| e.path())
        .collect();
    if left.is_empty() {
        return;
    }
    let Ok(lock) = open_lock(folder) else {
        return;
    };
    if lock.try_lock().is_err() {
        return;
    }
    for dir in left {
        match fs::remove_dir_all(&dir) {
            Ok(()) => log::info!("Removed the unfinished world folder {}", dir.display()),
            // Got its place before the lock was free.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => log::warn!("Cannot remove {}: {e}", dir.display()),
        }
    }
}

/// Bytes of the files [`copy_tree`] copies from `dir`.
fn tree_size(dir: &Path) -> io::Result<u64> {
    let mut size = 0_u64;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        // Of the entry itself: a link stays a link.
        let meta = entry.metadata()?;
        size = size.saturating_add(if meta.is_dir() {
            tree_size(&entry.path())?
        } else {
            meta.len()
        });
    }
    Ok(size)
}

/// Copies the template folder into a new world's folder and onto the disk; symbolic links stay
/// links (a shared data cache, for example).
fn copy_tree(from: &Path, to: &Path, space: &mut DiskSpace) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_symlink() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(fs::read_link(entry.path())?, &target)?;
            #[cfg(not(unix))]
            fs::copy(entry.path(), &target)?;
        } else if kind.is_dir() {
            copy_tree(&entry.path(), &target, space)?;
        } else {
            space.take(&target, entry.metadata()?.len())?;
            fs::copy(entry.path(), &target)?;
            sync_file(&target)?;
        }
    }
    sync_dir(to)
}

fn sync_file(path: &Path) -> io::Result<()> {
    // Windows syncs only a file that is open for writing; a read-only one stays with the system.
    let file = match OpenOptions::new().write(true).open(path) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied && cfg!(windows) => return Ok(()),
        Err(_) => File::open(path)?,
        Ok(file) => file,
    };
    sync(&file)
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    if cfg!(unix) {
        sync(&File::open(dir)?)?;
    }
    Ok(())
}

/// Syncs `file`; a file system that has no sync goes without it.
fn sync(file: &File) -> io::Result<()> {
    match file.sync_all() {
        Err(e) if e.kind() == io::ErrorKind::Unsupported => Ok(()),
        other => other,
    }
}
