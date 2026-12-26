//! Copying the files of one running world into another folder.
//!
//! The caller keeps the source as it is until [`data`] and [`list_records`] return, and holds the
//! listed chunk records for [`records`]
//! ([`Journal::hold_files`](crate::journal::Journal::hold_files)).
//! The copy goes into a folder no world is loaded from ([`crate::deleted::staging`]) and gets its
//! place with one rename once all of it is on the disk ([`finish`]): a stop at any point leaves the
//! whole copy or none.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use soulshale_platform::fs::{self, File};

use crate::files;
use crate::journal::HeldFiles;

/// The folders of a dimension's chunk records.
const RECORDS: [&str; 3] = ["region", "entities", "poi"];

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

/// Copies the files below `from`, without links and temporary files.
fn copy_tree(from: &Path, to: &Path, stop: &AtomicBool) -> io::Result<()> {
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
            copy_tree(&path, &to.join(&name), stop)?;
        } else if kind.is_file() && path.extension().is_none_or(|ext| ext != "tmp") {
            fs::copy(&path, to.join(&name)).map_err(at(&path))?;
        }
    }
    Ok(())
}

/// Copies the saved data (`data/`) of the dimension folder `from` to `to`, all but its UUID.
pub fn data(from: &Path, to: &Path, stop: &AtomicBool) -> io::Result<()> {
    copy_tree(&from.join("data"), &to.join("data"), stop)?;
    missing_is_none(fs::remove_file(to.join(UUID_FILE))).map(drop)
}

/// The files with the chunks, entities and POI of the dimension folder `dir`.
pub fn list_records(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for folder in RECORDS {
        let Some(entries) = missing_is_none(fs::read_dir(dir.join(folder)))? else {
            continue;
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_file() && path.extension().is_none_or(|ext| ext != "tmp") {
                files.push(path);
            }
        }
    }
    Ok(files)
}

/// Copies the `files` of [`list_records`] from the dimension folder `from` to `to` as they were
/// when they were `held`.
pub fn records(
    files: &[PathBuf],
    held: &HeldFiles,
    from: &Path,
    to: &Path,
    stop: &AtomicBool,
) -> io::Result<()> {
    for path in files {
        check(stop)?;
        let target = to.join(path.strip_prefix(from).map_err(io::Error::other)?);
        if let Some(folder) = target.parent() {
            fs::create_dir_all(folder)?;
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let Some(file) = missing_is_none(held.take(path))? else {
            continue;
        };
        let _gate = (!file.is_copy()).then(|| crate::region::gate(&name));
        let at = |e: io::Error| io::Error::new(e.kind(), format!("{}: {e}", path.display()));
        missing_is_none(file.copy_to(&target)).map_err(at)?;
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

/// Syncs every file and folder below `dir` and `dir` itself.
fn sync_tree(dir: &Path, stop: &AtomicBool) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        check(stop)?;
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_tree(&entry.path(), stop)?;
        } else {
            // Windows syncs only a file that is open for writing.
            let file = fs::OpenOptions::new().write(true).open(entry.path());
            files::sync(&file.or_else(|_| File::open(entry.path()))?)?;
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
        let paths = files.iter().map(PathBuf::as_path);
        let held = journal.hold_files(staged.join(ASIDE), paths).unwrap();
        assert!(records(&files, &held, &from, &staged, &stop).is_err());
        records(&files, &held, &from, &staged, &go).unwrap();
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
}
