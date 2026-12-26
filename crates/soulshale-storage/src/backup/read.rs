//! Read-only inspection of local backups (manifests, zip archives, roots, file lists, and bounded
//! byte ranges) with strict path validation.

use std::io::{self, Read};
use std::path::Path;

use soulshale_platform::fs::{self, File};
use zip::result::ZipError;

use super::{BackupEntry, Format, Root, archive_parts, format_of, restore, store};

/// Maximum number of bytes returned by a single [`read_file_range`] call (16 MiB).
pub const MAX_READ_BYTES: usize = 16 << 20;

/// Maximum number of compressed bytes skipped sequentially when reading at a non-zero offset
/// from a zstd object or compressed zip entry (256 MiB). Uncompressed incremental objects seek
/// directly without this limit.
pub const MAX_DECOMPRESS_SKIP: u64 = 256 << 20;

/// Metadata for a single file inside a backup archive or manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupFile {
    /// `/`-separated path inside the backup (`<top>/<rel>`).
    pub path: String,
    /// Uncompressed size in bytes.
    pub size: u64,
    /// Modification time in Unix nanoseconds (`0` when unavailable, e.g. zip entries).
    pub modified_ns: u64,
}

fn invalid_input(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg.into())
}

/// Validates a caller-supplied `/`-separated relative path inside a backup.
fn validate_rel(path: &str) -> io::Result<()> {
    if path.is_empty() {
        return Err(invalid_input("backup path must not be empty"));
    }
    for part in path.split('/') {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.contains(['\\', ':', '\0'])
            || part.chars().any(char::is_control)
        {
            return Err(invalid_input(format!("unsafe backup path {path:?}")));
        }
    }
    Ok(())
}

/// Resolves a backup by exact file name within `dir` for `level_name`.
/// Rejects path separators, non-matching backup names, and symlinks with `InvalidInput`.
pub fn resolve_by_name(dir: &Path, level_name: &str, id: &str) -> io::Result<BackupEntry> {
    if id.is_empty() || id.contains(['/', '\\', '\0']) {
        return Err(invalid_input(format!("invalid backup id {id:?}")));
    }
    let Some((stamp, label)) = archive_parts(id, level_name) else {
        return Err(invalid_input(format!(
            "backup id {id:?} does not match level {level_name:?}"
        )));
    };
    let path = dir.join(id);
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("backup {id} not found"),
            ));
        }
        Err(e) => return Err(e),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(invalid_input(format!("backup {id} is not a regular file")));
    }
    let format = format_of(id);
    let (size, added) = match format {
        Format::Zip => (meta.len(), meta.len()),
        Format::Incremental => store::read_head(&path)
            .map(|h| (h.size, h.added_bytes))
            .unwrap_or_default(),
    };
    Ok(BackupEntry {
        path,
        stamp: stamp.to_owned(),
        label: label.map(str::to_owned),
        format,
        size,
        added,
        modified: meta.modified().ok(),
    })
}

/// Lists the declared roots of `backup`, validated and sorted by `top`.
/// Rejects duplicate `top` entries with conflicting `rel` paths.
pub fn list_roots(backup: &Path) -> io::Result<Vec<Root>> {
    let mut roots = restore::raw_roots(backup)?;
    for root in &roots {
        validate_rel(&root.top)?;
        validate_rel(&root.rel)?;
    }
    roots.sort_by(|a, b| a.top.cmp(&b.top).then_with(|| a.rel.cmp(&b.rel)));
    roots.dedup();
    if roots.windows(2).any(|w| w[0].top == w[1].top) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "backup declares conflicting roots with the same prefix",
        ));
    }
    Ok(roots)
}

fn prefix_matches(path: &str, prefix: &str) -> bool {
    prefix.is_empty()
        || path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Lists validated files in `backup` under optional path-segment `prefix`, sorted by path.
pub fn list_files(backup: &Path, prefix: &str) -> io::Result<Vec<BackupFile>> {
    let normalized = if prefix.is_empty() {
        ""
    } else {
        let trimmed = prefix.strip_suffix('/').unwrap_or(prefix);
        validate_rel(trimmed)?;
        trimmed
    };
    let targets = restore::targets(backup, Path::new(""))?;
    let mut out = match format_of(&backup.to_string_lossy()) {
        Format::Incremental => {
            let manifest = store::read(backup)?;
            let mut files = Vec::new();
            for entry in manifest.files {
                let _ = restore::target(&targets, &entry.path)?;
                if prefix_matches(&entry.path, normalized) {
                    files.push(BackupFile {
                        path: entry.path,
                        size: entry.size,
                        modified_ns: entry.modified,
                    });
                }
            }
            files
        }
        Format::Zip => {
            let mut zip = zip::ZipArchive::new(File::open(backup)?).map_err(io::Error::other)?;
            let mut files = Vec::new();
            for i in 0..zip.len() {
                let entry = zip.by_index(i).map_err(io::Error::other)?;
                if entry.is_dir() {
                    continue;
                }
                let name = entry.name().map_err(io::Error::other)?.into_owned();
                let _ = restore::target(&targets, &name)?;
                if prefix_matches(&name, normalized) {
                    files.push(BackupFile {
                        path: name,
                        size: entry.size(),
                        modified_ns: 0,
                    });
                }
            }
            files
        }
    };
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn read_range_from(
    mut reader: impl Read,
    total_size: u64,
    offset: u64,
    max_len: usize,
) -> io::Result<Vec<u8>> {
    if max_len == 0 || offset >= total_size {
        return Ok(Vec::new());
    }
    let limit = total_size
        .saturating_sub(offset)
        .min(u64::try_from(max_len).unwrap_or(u64::MAX));
    if offset > 0 {
        let skipped = io::copy(&mut reader.by_ref().take(offset), &mut io::sink())?;
        if skipped < offset {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "backup entry truncated before offset",
            ));
        }
    }
    let capacity = usize::try_from(limit).unwrap_or(max_len);
    let mut out = Vec::with_capacity(capacity.min(64 * 1024));
    reader.take(limit).read_to_end(&mut out)?;
    Ok(out)
}

/// Reads at most `max_len` bytes starting at `offset` from `path` inside `backup`.
pub fn read_file_range(
    backup: &Path,
    path: &str,
    offset: u64,
    max_len: usize,
) -> io::Result<Vec<u8>> {
    validate_rel(path)?;
    if max_len > MAX_READ_BYTES {
        return Err(invalid_input(format!(
            "requested {max_len} bytes exceeds limit {MAX_READ_BYTES}"
        )));
    }
    let targets = restore::targets(backup, Path::new(""))?;
    let _ = restore::target(&targets, path)
        .map_err(|e| invalid_input(format!("path {path:?} outside backup roots: {e}")))?;
    match format_of(&backup.to_string_lossy()) {
        Format::Incremental => {
            let manifest = store::read(backup)?;
            let entry = manifest
                .files
                .into_iter()
                .find(|f| f.path == path)
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, format!("missing {path}"))
                })?;
            if max_len == 0 || offset >= entry.size {
                return Ok(Vec::new());
            }
            let dir = backup.parent().unwrap_or_else(|| Path::new("."));
            let (reader, sought) = store::open_object_at(dir, &entry.hash, offset)?;
            if !sought && offset > MAX_DECOMPRESS_SKIP {
                return Err(invalid_input(format!(
                    "offset {offset} exceeds compressed skip limit {MAX_DECOMPRESS_SKIP}"
                )));
            }
            let effective_total = if sought {
                entry.size.saturating_sub(offset)
            } else {
                entry.size
            };
            let effective_offset = if sought { 0 } else { offset };
            read_range_from(reader, effective_total, effective_offset, max_len)
        }
        Format::Zip => {
            let mut zip = zip::ZipArchive::new(File::open(backup)?).map_err(io::Error::other)?;
            let entry = match zip.by_name(path) {
                Ok(entry) => entry,
                Err(ZipError::FileNotFound) => {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("missing {path}"),
                    ));
                }
                Err(e) => return Err(io::Error::other(e)),
            };
            if entry.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("{path} is a directory"),
                ));
            }
            if entry.compression() != zip::CompressionMethod::Stored && offset > MAX_DECOMPRESS_SKIP
            {
                return Err(invalid_input(format!(
                    "offset {offset} exceeds compressed skip limit {MAX_DECOMPRESS_SKIP}"
                )));
            }
            let size = entry.size();
            read_range_from(entry, size, offset, max_len)
        }
    }
}
