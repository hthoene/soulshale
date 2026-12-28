//! A backup made only to be handed over as one zip archive, and what a killed server leaves of
//! backups.
//!
//! Such a backup has a label, so the rotation leaves it alone. [`begin_export`] therefore notes the
//! label in the backup folder before the backup is made, and [`end_export`] deletes what is noted:
//! after the export, however it ended, or at the next start. A backup somebody named is never noted.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use soulshale_platform::fs::{self, File};

use super::{
    BackupSettings, Format, KEEP_FREE, Readers, archive_parts, delete_unused, export, format_of,
    has_ext, list, pending, unix_now, valid_label,
};
use soulshale_platform::disk_space::DiskSpace;

/// In the backup folder: a line with the label and the name of each backup made for an export.
const NOTE: &str = "exports-running.txt";

/// How long nobody has written a temporary file that another process could be writing.
const ABANDONED: Duration = Duration::from_secs(600);

/// The label for a backup of `name` that [`end_export`] deletes again.
pub fn begin_export(name: &str, settings: &BackupSettings) -> io::Result<String> {
    let id = soulshale_platform::process::id();
    let label = format!("export-{}-{id}", unix_now());
    fs::create_dir_all(&settings.directory)?;
    let note = settings.directory.join(NOTE);
    let noted = read_note(&note)?;
    fs::write(&note, format!("{noted}{label} {name}\n"))?;
    Ok(label)
}

/// Makes `backup` the zip archive `out`: a zip backup moves there, an incremental one is exported
/// with the deflate `level` and stays. A failure leaves nothing at `out`.
pub fn hand_over(backup: &Path, out: &Path, level: u8) -> io::Result<()> {
    if format_of(&backup.to_string_lossy()) == Format::Incremental {
        return export(backup, out, level).map(drop);
    }
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::rename(backup, out).or_else(|_| copy_archive(backup, out))
}

/// Copies the archive `backup` to another disk.
pub(super) fn copy_archive(backup: &Path, out: &Path) -> io::Result<()> {
    let tmp = out.with_extension("zip.tmp");
    let copied = (|| {
        let from = File::open(backup)?;
        let mut to = File::create(&tmp)?;
        let mut space = DiskSpace::new(KEEP_FREE);
        io::copy(&mut space.taken_by(&tmp, from), &mut to)?;
        to.sync_all()?;
        drop(to);
        fs::rename(&tmp, out)
    })();
    if copied.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    copied
}

/// Deletes the backups made for exports. One that is open, or whose restore is scheduled in the
/// server folder `base`, stays noted for the next call.
pub fn end_export(base: &Path, settings: &BackupSettings, readers: &Readers) -> io::Result<()> {
    let dir = &settings.directory;
    let note = dir.join(NOTE);
    let noted = read_note(&note)?;
    if noted.is_empty() {
        return Ok(());
    }
    let scheduled = pending(base);
    let (mut left, mut deleted) = (String::new(), false);
    for line in noted.lines() {
        let Some((label, name)) = line.split_once(' ') else {
            continue;
        };
        if !label.starts_with("export-") || !valid_label(label) {
            continue;
        }
        for backup in list(dir, name) {
            if backup.label.as_deref() != Some(label) {
                continue;
            }
            if scheduled.as_ref() != Some(&backup.file_name())
                && readers.delete_unread(&backup.path)?
            {
                deleted = true;
            } else {
                left.push_str(line);
                left.push('\n');
            }
        }
    }
    if deleted {
        delete_unused(settings);
    }
    if left.is_empty() {
        fs::remove_file(&note)
    } else {
        fs::write(&note, left)
    }
}

fn read_note(note: &Path) -> io::Result<String> {
    match fs::read_to_string(note) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        text => text,
    }
}

/// Deletes what a killed server left in the backup folder: backups of exports and unfinished files
/// of backups of `name`, copies and exports. Before the first backup of a run.
pub fn clear_unfinished(base: &Path, name: &str, settings: &BackupSettings, readers: &Readers) {
    if let Err(e) = end_export(base, settings, readers) {
        log::warn!("Cannot delete the backup of an unfinished export: {e}");
    }
    let files = |dir: &Path| -> Vec<(PathBuf, String)> {
        let entries = fs::read_dir(dir).into_iter().flatten().flatten();
        let files = entries.map(|e| (e.path(), e.file_name().to_string_lossy().into_owned()));
        files.filter(|(_, file)| has_ext(file, "tmp")).collect()
    };
    let abandoned = |path: &Path| {
        let changed = fs::metadata(path).and_then(|meta| meta.modified());
        let age = changed.map(|at| soulshale_platform::time::wall().duration_since(at));
        matches!(age, Ok(Ok(age)) if age > ABANDONED)
    };
    let dir = &settings.directory;
    for (path, file) in files(dir) {
        let own = (file.strip_suffix(".tmp")).is_some_and(|f| archive_parts(f, name).is_some());
        if own || (file.ends_with(".copy.tmp") && abandoned(&path)) {
            let _ = fs::remove_file(path);
        }
    }
    for (path, file) in files(&dir.join("exports")) {
        if file.ends_with(".zip.tmp") && abandoned(&path) {
            let _ = fs::remove_file(path);
        }
    }
}
