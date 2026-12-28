//! Backups of a world's folders, made while the server runs: incremental ones (a manifest per
//! backup and content-addressed objects, so unchanged files are stored once) or zip archives.
//!
//! The server saves first, then a background thread lists the files at one moment ([`Files`]) and
//! reads them as they were then, while saves go on: a save copies a file aside before it changes
//! it ([`HeldFiles`]). Region files are packed from a copy, so a save never waits for the packing.
//! Without the server's journal small files are read as they are, and region files are copied while
//! no chunk is written into them ([`gate`](crate::region::gate)), so every chunk in a backup is
//! complete. Ticks never wait for a backup.
//!
//! Every backup is a complete snapshot: [`restore`] puts it back, [`export`] writes an
//! incremental one as a zip archive, and [`remote`] mirrors the backups to S3-compatible storage.

mod handing_over;
mod reading;
#[cfg(test)]
mod reading_tests;
pub mod remote;
mod restore;
mod store;
#[cfg(test)]
mod tests;

use soulshale_platform::fs::{self, File};
use soulshale_platform::time::{SystemTime, UNIX_EPOCH};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use crate::journal::{HeldFiles, Taken};
use soulshale_platform::disk_space::DiskSpace;

pub use handing_over::{begin_export, clear_unfinished, end_export, hand_over};
pub use reading::{OpenBackup, ReadError, Readers, StoredWorld, clear_unpacked};
pub use restore::{
    PENDING_RESTORE, RestoreStats, UNFINISHED_RESTORE, apply_pending, cancel_pending, export,
    folders, pending, restore, schedule,
};
pub use store::OBJECTS;
pub(crate) use store::hash_reader;

/// How backups are stored (`backup.format`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Format {
    /// A manifest per backup; the files are stored once by content in `objects/`.
    #[default]
    Incremental,
    /// A zip archive per backup with every file.
    Zip,
}

/// Where and how backups are written.
#[derive(Clone, Debug)]
pub struct BackupSettings {
    /// The folder of the backups.
    pub directory: PathBuf,
    /// Unnamed backups kept; older ones are deleted. 0 keeps all.
    pub keep: u32,
    /// Compression level 1..=9 (zip: deflate, incremental: zstd); 0 stores uncompressed.
    pub compression_level: u8,
    /// Incremental or zip.
    pub format: Format,
}

/// A folder of a backup: its name in the backup and where it lies relative to the server
/// folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    /// What the paths of its files in the backup start with: its path relative to the server
    /// folder (before Beta.38 only its last part), its name for a folder elsewhere.
    pub top: String,
    /// The folder relative to the server folder (`/`-separated).
    pub rel: String,
}

/// A backup in the backup folder.
#[derive(Clone, Debug)]
pub struct BackupEntry {
    /// The file (`<name>-<stamp>[-<label>].zip|.manifest`).
    pub path: PathBuf,
    /// `YYYY-MM-DD_HH-MM-SS` (UTC).
    pub stamp: String,
    /// The name given to it; named backups are never deleted by `keep`.
    pub label: Option<String>,
    /// Zip or incremental.
    pub format: Format,
    /// Bytes of the world it holds (incremental) or of the archive (zip).
    pub size: u64,
    /// Bytes this backup added to the folder: the archive, or the objects it stored first.
    pub added: u64,
    /// When the file was written.
    pub modified: Option<SystemTime>,
}

impl BackupEntry {
    /// The name of the file.
    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// When it was made, from its stamp: Unix seconds.
    pub fn made_at(&self) -> u64 {
        stamp_seconds(&self.stamp)
    }

    /// The stamp with the label, e.g. `2026-12-05_15-00-00 [before-update]`.
    pub fn display(&self) -> String {
        match &self.label {
            Some(label) => format!("{} [{label}]", self.stamp),
            None => self.stamp.clone(),
        }
    }
}

/// The longest label of a named backup.
pub const MAX_LABEL: usize = 48;

/// The label of the backup made of the worlds a restore replaces.
pub const BEFORE_RESTORE: &str = "before-restore";

/// Length of the time stamp `YYYY-MM-DD_HH-MM-SS` in a backup name.
const STAMP_LEN: usize = 19;

/// File name suffix of incremental backups.
const MANIFEST: &str = ".manifest";

/// Whether `label` may name a backup: 1 to [`MAX_LABEL`] ASCII letters, digits, `-` and `_`.
#[must_use]
pub fn valid_label(label: &str) -> bool {
    (1..=MAX_LABEL).contains(&label.len())
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The time stamp and label of the backup `file` of `name`
/// (`<name>-<stamp>[-<label>].zip|.manifest`); `None` for other files.
#[must_use]
pub fn archive_parts<'a>(file: &'a str, name: &str) -> Option<(&'a str, Option<&'a str>)> {
    let rest = file.strip_prefix(name)?.strip_prefix('-')?;
    let rest = rest
        .strip_suffix(".zip")
        .or_else(|| rest.strip_suffix(".ZIP"))
        .or_else(|| rest.strip_suffix(MANIFEST))?;
    let stamp = rest.get(..STAMP_LEN)?;
    let stamp_ok = stamp.bytes().enumerate().all(|(i, b)| match i {
        4 | 7 | 13 | 16 => b == b'-',
        10 => b == b'_',
        _ => b.is_ascii_digit(),
    });
    if !stamp_ok {
        return None;
    }
    match &rest[STAMP_LEN..] {
        "" => Some((stamp, None)),
        tail => tail
            .strip_prefix('-')
            .filter(|l| valid_label(l))
            .map(|l| (stamp, Some(l))),
    }
}

fn format_of(file: &str) -> Format {
    if has_ext(file, "manifest") {
        Format::Incremental
    } else {
        Format::Zip
    }
}

/// The backups of `name` in `dir`, newest first. Reads the head of every manifest.
pub fn list(dir: &Path, name: &str) -> Vec<BackupEntry> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut list: Vec<BackupEntry> = entries
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().into_string().ok()?;
            let (stamp, label) = archive_parts(&file, name)?;
            let meta = e.metadata().ok()?;
            let format = format_of(&file);
            let (size, added) = match format {
                Format::Zip => (meta.len(), meta.len()),
                Format::Incremental => store::read_head(&e.path())
                    .map(|h| (h.size, h.added_bytes))
                    .unwrap_or_default(),
            };
            Some(BackupEntry {
                path: e.path(),
                stamp: stamp.to_owned(),
                label: label.map(str::to_owned),
                format,
                size,
                added,
                modified: meta.modified().ok(),
            })
        })
        .collect();
    list.sort_by(|a, b| b.path.cmp(&a.path));
    list
}

/// The backup of `name` in `dir` whose file is called `file`, as [`list`] has it. Only a name the
/// folder has is found, so `file` never becomes a path. Reads no manifest.
pub fn find(dir: &Path, name: &str, file: &str) -> Option<PathBuf> {
    archive_parts(file, name)?;
    let mut entries = fs::read_dir(dir).ok()?.flatten();
    entries.find(|e| e.file_name() == file).map(|e| e.path())
}

/// The backup of `name` that `arg` names: `latest`, its stamp, its label (the newest with it)
/// or its file name.
pub fn resolve(dir: &Path, name: &str, arg: &str) -> Option<BackupEntry> {
    let list = list(dir, name);
    if arg.eq_ignore_ascii_case("latest") {
        return list.into_iter().next();
    }
    list.into_iter().find(|b| {
        b.stamp == arg
            || b.label.as_deref() == Some(arg)
            || b.path.file_name().is_some_and(|f| f == arg)
    })
}

/// Bytes of the backup folder: the archives, manifests and objects.
pub fn folder_size(dir: &Path) -> u64 {
    fn walk(dir: &Path) -> u64 {
        fs::read_dir(dir).map_or(0, |entries| {
            entries
                .flatten()
                .map(|e| match e.file_type() {
                    Ok(t) if t.is_dir() => walk(&e.path()),
                    _ => e.metadata().map_or(0, |m| m.len()),
                })
                .sum()
        })
    }
    walk(dir)
}

/// The roots of `sources`, each under its path relative to `base`: two folders with the same
/// last part (dimensions of two data packs) never mix. Two with the same path are an error.
fn roots(base: &Path, sources: &[PathBuf]) -> io::Result<Vec<(Root, PathBuf)>> {
    let mut roots: Vec<(Root, PathBuf)> = Vec::new();
    for source in sources.iter().filter(|s| s.is_dir()) {
        let Some(name) = source.file_name() else {
            continue;
        };
        let rel = source
            .strip_prefix(base)
            .ok()
            .map(|r| {
                r.components()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| name.to_string_lossy().into_owned());
        if let Some((_, other)) = roots.iter().find(|(r, _)| r.rel == rel) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "{} and {} would be the same folder in the backup",
                    other.display(),
                    source.display()
                ),
            ));
        }
        let top = rel.clone();
        roots.push((Root { top, rel }, source.clone()));
    }
    Ok(roots)
}

/// The first line of a zip backup's comment that lists its roots, one per line. Only a backup
/// with a root deeper than one folder has it: else the first folders of the archive are the
/// roots.
const ZIP_ROOTS: &str = "soulshale-roots";

/// The comment of a zip backup of `roots`, `None` if its folders tell them.
fn zip_comment<'a>(roots: impl Iterator<Item = &'a Root> + Clone) -> Option<String> {
    roots.clone().any(|r| r.top.contains('/')).then(|| {
        roots.fold(ZIP_ROOTS.to_owned(), |text, r| {
            format!("{text}\n{}\t{}", r.top, r.rel)
        })
    })
}

/// Start and end of the name of the folder in the backup folder for files that change before a
/// running backup read them.
const ASIDE: (&str, &str) = ("held.", ".tmp");

/// Disk space that a backup and those files leave to the server, in bytes. Less than a copy of a world leaves
/// ([`world_copy::KEEP_FREE`](crate::world_copy::KEEP_FREE)): small servers need backups too.
pub const KEEP_FREE: u64 = soulshale_platform::disk_space::KEEP_FREE;

/// The files of a backup, listed at one moment.
#[derive(Debug)]
pub struct Files {
    roots: Vec<(Root, PathBuf)>,
    listed: Vec<Listed>,
    /// When the listing began, Unix seconds.
    created: u64,
}

/// A file of a backup: where it is and its path in the backup.
#[derive(Debug)]
struct Listed {
    path: PathBuf,
    inner: String,
}

impl Listed {
    fn name(&self) -> &str {
        self.inner.rsplit('/').next().unwrap_or_default()
    }
}

impl Files {
    /// Lists the files in the folders `sources` (each under its path relative to the server folder
    /// `base`), without the folders inside them that `leave_out` names.
    pub fn list(
        base: &Path,
        sources: &[PathBuf],
        settings: &BackupSettings,
        leave_out: &dyn Fn(&Path) -> bool,
    ) -> io::Result<Files> {
        let created = unix_now();
        let backups = fs::canonicalize(&settings.directory).ok();
        let skip = |path: &Path| {
            let own = |b: &PathBuf| fs::canonicalize(path).is_ok_and(|p| p == *b);
            backups.as_ref().is_some_and(own) || leave_out(path)
        };
        let roots = roots(base, sources)?;
        let mut listed = Vec::new();
        for (root, source) in &roots {
            walk(source, &root.top, &skip, &mut listed)?;
        }
        Ok(Files {
            roots,
            listed,
            created,
        })
    }

    /// The listed files.
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        self.listed.iter().map(|file| &*file.path)
    }

    /// Where the files go that change before a backup with `settings` read them.
    pub fn aside(settings: &BackupSettings) -> PathBuf {
        let (start, end) = ASIDE;
        let id = soulshale_platform::process::id();
        settings.directory.join(format!("{start}{id}{end}"))
    }
}

fn unix_now() -> u64 {
    soulshale_platform::time::wall()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Writes a backup of the folders `sources` (each under its path relative to the server folder
/// `base`), of which nobody writes a file meanwhile ([`create_backup_of`]).
pub fn create_backup(
    name: &str,
    label: Option<&str>,
    base: &Path,
    sources: &[PathBuf],
    settings: &BackupSettings,
    readers: &Readers,
) -> io::Result<PathBuf> {
    let files = Files::list(base, sources, settings, &|_| false)?;
    create_backup_of(name, label, base, (&files, None), settings, readers)
}

/// Writes a backup of `files`, as they were when they were held if they are, into
/// `<directory>/<name>-<UTC date and time>[-<label>]` in the configured format, then deletes the
/// oldest unnamed backups of `name` beyond `keep` and the objects no backup needs any more; named
/// backups (with a label) and the one whose restore is scheduled in the server folder `base` are
/// never deleted, nor are those `readers` has open. A backup that fails leaves nothing behind.
/// Returns the backup's file.
pub fn create_backup_of(
    name: &str,
    label: Option<&str>,
    base: &Path,
    (files, held): (&Files, Option<HeldFiles>),
    settings: &BackupSettings,
    readers: &Readers,
) -> io::Result<PathBuf> {
    let written = write_backup(name, label, (files, held.as_ref()), settings, KEEP_FREE);
    // Saves have no more to do with this backup.
    drop(held);
    if written.is_err() {
        // What it stored so far would fill the disk that may have stopped it.
        delete_unused(settings);
    }
    let path = written?;
    prune(
        &settings.directory,
        name,
        settings.keep,
        pending(base).as_deref(),
        readers,
    )?;
    delete_unused(settings);
    Ok(path)
}

/// Deletes the objects that no backup needs.
fn delete_unused(settings: &BackupSettings) {
    if (settings.format == Format::Incremental || store::has_objects(&settings.directory))
        && let Err(e) = store::collect_garbage(&settings.directory)
    {
        log::warn!("Cannot delete unused backup data: {e}");
    }
}

/// Writes a backup without deleting old ones, as long as `keep_free` bytes of the disk stay free.
fn write_backup(
    name: &str,
    label: Option<&str>,
    (files, held): (&Files, Option<&HeldFiles>),
    settings: &BackupSettings,
    keep_free: u64,
) -> io::Result<PathBuf> {
    if label.is_some_and(|l| !valid_label(l)) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid backup name",
        ));
    }
    fs::create_dir_all(&settings.directory)?;
    let stamp = free_stamp(&settings.directory, name)?;
    let label = label.map(|l| format!("-{l}")).unwrap_or_default();
    let suffix = match settings.format {
        Format::Zip => ".zip",
        Format::Incremental => MANIFEST,
    };
    let file_name = format!("{name}-{stamp}{label}{suffix}");
    let path = settings.directory.join(&file_name);
    let tmp = settings.directory.join(format!("{file_name}.tmp"));
    let mut space = DiskSpace::new(keep_free);
    let result = match settings.format {
        Format::Zip => write_zip(&tmp, (files, held), settings, &mut space),
        Format::Incremental => {
            let previous = list(&settings.directory, name)
                .into_iter()
                .find(|b| b.format == Format::Incremental);
            store::create(
                &tmp,
                (files, held),
                settings,
                previous.as_ref().map(|b| b.path.as_path()),
                &mut space,
            )
        }
    };
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    fs::rename(&tmp, &path)?;
    Ok(path)
}

/// The stamp of a new backup of `name` in `dir`: now, but later than that of every other backup of
/// `name`. Two in the same second would replace each other, and the rotation goes by the stamps.
/// One from a clock that was more than a day ahead does not count.
fn free_stamp(dir: &Path, name: &str) -> io::Result<String> {
    let now = unix_now();
    let latest = now.saturating_add(86_400);
    let mut secs = now;
    for entry in fs::read_dir(dir)? {
        let file = entry?.file_name().to_string_lossy().into_owned();
        let taken = archive_parts(&file, name).map(|(stamp, _)| stamp_seconds(stamp));
        if let Some(taken) = taken.filter(|&t| t <= latest) {
            secs = secs.max(taken.saturating_add(1));
        }
    }
    let (y, mo, d, h, mi, s) = utc(secs);
    Ok(format!("{y:04}-{mo:02}-{d:02}_{h:02}-{mi:02}-{s:02}"))
}

fn write_zip(
    tmp: &Path,
    (files, held): (&Files, Option<&HeldFiles>),
    settings: &BackupSettings,
    space: &mut DiskSpace,
) -> io::Result<()> {
    let mut zip = ZipWriter::new(io::BufWriter::new(File::create(tmp)?));
    for file in &files.listed {
        add_file(&mut zip, (file, held), settings, space)?;
    }
    if let Some(comment) = zip_comment(files.roots.iter().map(|(r, _)| r)) {
        zip.set_comment(comment).map_err(io::Error::other)?;
    }
    let mut out = zip.finish().map_err(io::Error::other)?;
    out.flush()?;
    out.into_inner()
        .map_err(io::IntoInnerError::into_error)?
        .sync_all()
}

/// Adds every file below `dir` that belongs into a backup to `files`, sorted by name: not `session.lock`, temp files, deleted worlds or the folders
/// `skip` names.
fn walk(
    dir: &Path,
    prefix: &str,
    skip: &dyn Fn(&Path) -> bool,
    files: &mut Vec<Listed>,
) -> io::Result<()> {
    let entries = match fs::read_dir(dir) {
        // Removed since the folder around it was listed.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    let mut entries: Vec<_> = entries.collect::<Result<_, _>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let kind = entry.file_type()?;
        let inner = format!("{prefix}/{name}");
        if kind.is_dir() {
            if name == crate::deleted::DIR || skip(&path) {
                continue;
            }
            walk(&path, &inner, skip, files)?;
        } else if kind.is_file() && name != "session.lock" && !has_ext(&name, "tmp") {
            files.push(Listed { path, inner });
        }
    }
    Ok(())
}

/// Whether `name` is a region file, which changes in place.
fn is_region(name: &str) -> bool {
    ["mca", "swr", crate::swr::OLD_EXTENSION]
        .iter()
        .any(|ext| has_ext(name, ext))
}

/// Whether the file `name` has the extension `ext`, in any case.
fn has_ext(name: &str, ext: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

/// A file of a backup to be read as it was when the backup began.
struct Source<'a> {
    file: &'a Listed,
    /// Its place in the list of files a save may not change before; `None` without a journal.
    taken: Option<Taken<'a>>,
    /// When it was changed last.
    modified: Option<SystemTime>,
    len: u64,
}

/// The content of a file, for as long as this is kept.
struct Content<'a> {
    file: File,
    _copy: Option<TempCopy>,
    _aside: Option<Taken<'a>>,
}

/// A copy of a region file in the backup folder, removed when it is dropped.
struct TempCopy(PathBuf);

impl Drop for TempCopy {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn missing_is_none<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        other => other.map(Some),
    }
}

impl<'a> Source<'a> {
    /// `None` if the file is gone since it was listed.
    fn find(file: &'a Listed, held: Option<&'a HeldFiles>) -> io::Result<Option<Source<'a>>> {
        let taken = match held {
            None => None,
            Some(held) => match missing_is_none(held.take(&file.path))? {
                None => return Ok(None),
                taken => taken,
            },
        };
        let path = taken.as_ref().map_or(&*file.path, Taken::path);
        // Its size and time belong together while no chunk is written into it.
        let gate = is_region(file.name()).then(|| crate::region::gate(file.name()));
        let meta = missing_is_none(fs::metadata(path))?;
        drop(gate);
        Ok(meta.map(|meta| Source {
            file,
            modified: (taken.as_ref().and_then(Taken::modified)).or_else(|| meta.modified().ok()),
            len: meta.len(),
            taken,
        }))
    }

    /// Opens the file; `None` if it is gone. A region file changes in place: it is first copied
    /// aside on the disk, so saves wait for that copy only, and no file is in memory as a whole.
    fn open(
        self,
        settings: &BackupSettings,
        space: &mut DiskSpace,
    ) -> io::Result<Option<Content<'a>>> {
        let Source {
            file, taken, len, ..
        } = self;
        if let Some(aside) = taken.as_ref().filter(|taken| taken.is_copy()) {
            let opened = missing_is_none(File::open(aside.path()))?;
            return Ok(opened.map(|file| Content {
                file,
                _copy: None,
                _aside: taken,
            }));
        }
        let mut copy = None;
        if is_region(file.name()) {
            let id = soulshale_platform::process::id();
            let name = format!("{}.{id}.copy.tmp", file.name());
            let to = TempCopy(settings.directory.join(name));
            space.take(&settings.directory, len)?;
            let _gate = crate::region::gate(file.name());
            if missing_is_none(fs::copy(&file.path, &to.0))?.is_none() {
                return Ok(None);
            }
            copy = Some(to);
        }
        let opened = File::open(copy.as_ref().map_or(&*file.path, |copy| &*copy.0));
        // Other files are replaced as a whole: the open one stays as it is.
        drop(taken);
        Ok(missing_is_none(opened)?.map(|file| Content {
            file,
            _copy: copy,
            _aside: None,
        }))
    }
}

fn add_file<W: Write + io::Seek>(
    zip: &mut ZipWriter<W>,
    (file, held): (&Listed, Option<&HeldFiles>),
    settings: &BackupSettings,
    space: &mut DiskSpace,
) -> io::Result<()> {
    let Some(source) = Source::find(file, held)? else {
        return Ok(());
    };
    let modified = source.modified;
    let Some(mut content) = source.open(settings, space)? else {
        return Ok(());
    };
    let len = content.file.metadata()?.len();
    let options = zip_options(settings.compression_level, len, modified);
    zip.start_file(&*file.inner, options)
        .map_err(io::Error::other)?;
    let mut content = space.taken_by(&settings.directory, &mut content.file);
    io::copy(&mut content, zip).map(drop)
}

/// The options of a zip entry of `len` bytes.
fn zip_options(level: u8, len: u64, modified: Option<SystemTime>) -> SimpleFileOptions {
    let modified = modified
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let (y, mo, d, h, mi, s) = utc(modified);
    let time = DateTime::from_date_and_time(u16::try_from(y).unwrap_or(1980), mo, d, h, mi, s)
        .unwrap_or_default();
    SimpleFileOptions::default()
        .compression_method(if level == 0 {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        })
        .compression_level((level > 0).then(|| i64::from(level)))
        .last_modified_time(time)
        .large_file(len >= 0xFFFF_FFFF)
}

/// Deletes the oldest unnamed backups `<name>-<stamp>.zip|.manifest` in `dir` so that `keep`
/// remain (0: all remain) besides the file `scheduled`, which the next start restores. One that
/// is open stays until a later backup.
fn prune(
    dir: &Path,
    name: &str,
    keep: u32,
    scheduled: Option<&str>,
    readers: &Readers,
) -> io::Result<()> {
    if keep == 0 {
        return Ok(());
    }
    let mut backups: Vec<PathBuf> = list(dir, name)
        .into_iter()
        .filter(|b| b.label.is_none())
        .map(|b| b.path)
        .filter(|p| scheduled.is_none_or(|s| p.file_name().is_none_or(|f| f != s)))
        .collect();
    backups.sort();
    let excess = backups
        .len()
        .saturating_sub(usize::try_from(keep).unwrap_or(usize::MAX));
    for old in backups.into_iter().take(excess) {
        if readers.delete_unread(&old)? {
            log::info!("Deleted old backup {}", old.display());
        }
    }
    Ok(())
}

/// Unix time of the stamp of a backup.
fn stamp_seconds(stamp: &str) -> u64 {
    let mut numbers = stamp.split(['-', '_']).map(|n| n.parse().unwrap_or(0));
    let mut next = || numbers.next().unwrap_or(0);
    unix_seconds([next(), next(), next(), next(), next(), next()])
}

/// Unix time of a year, month, day, hour, minute and second (UTC), the inverse of [`utc`]; 0
/// before 1970.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "a stamp has four digits for the year and two for the others"
)]
fn unix_seconds([year, month, day, hour, minute, second]: [i64; 6]) -> u64 {
    // Howard Hinnant's `days_from_civil`.
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let yoe = year.rem_euclid(400);
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    u64::try_from(days * 86_400 + hour * 3600 + minute * 60 + second).unwrap_or(0)
}

/// Year, month, day, hour, minute, second (UTC) of Unix time `secs`.
#[allow(
    clippy::arithmetic_side_effects,
    reason = "the days of any u64 of seconds stay far below the limits of i64"
)]
fn utc(secs: u64) -> (i64, u8, u8, u8, u8, u8) {
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let rest = secs % 86_400;
    // Howard Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let small = |v: i64| u8::try_from(v).unwrap_or(0);
    let part = |v: u64| u8::try_from(v).unwrap_or(0);
    (
        year,
        small(month),
        small(day),
        part(rest / 3600),
        part(rest / 60 % 60),
        part(rest % 60),
    )
}
