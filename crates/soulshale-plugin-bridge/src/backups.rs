//! `soulshale.backups` for plugins: read-only inspection of local backups ([`BackupPorts`],
//! implemented by the server).

use soulshale_abi::Str;
use soulshale_abi::backups::{BackupFile, BackupInfo, BackupRoot, backup_limits};
use soulshale_plugin_host::api::{BackupsGlobal, Caller, Error, Result};

use super::Services;

/// Owned metadata for a single local backup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupItem {
    /// Exact backup file name.
    pub id: String,
    /// UTC timestamp (`YYYY-MM-DD_HH-MM-SS`).
    pub stamp: String,
    /// Optional label.
    pub label: String,
    /// One of `soulshale_abi::backups::backup_format`.
    pub format: u32,
    /// Logical size (incremental) or archive size (zip).
    pub bytes: u64,
    /// Bytes added by this backup.
    pub added_bytes: u64,
    /// Modification time in Unix seconds (`0` when unavailable).
    pub modified_secs: u64,
}

/// Owned metadata for a declared backup root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupRootInfo {
    /// Prefix of file paths inside the backup.
    pub top: String,
    /// Folder relative to the server directory (`/`-separated).
    pub rel: String,
}

/// Owned metadata for a file inside a backup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupFileInfo {
    /// Validated `/`-separated path inside the backup.
    pub path: String,
    /// Uncompressed file size in bytes.
    pub bytes: u64,
    /// Modification time in Unix nanoseconds (`0` when unavailable).
    pub modified_ns: u64,
}

/// Read-only access to the server's local backups, implemented by the server.
pub trait BackupPorts: Send + Sync {
    /// Lists backups for the server's primary level, newest first.
    fn list(&self) -> Result<Vec<BackupItem>>;
    /// Lists declared roots of backup `id`.
    fn roots(&self, id: &str) -> Result<Vec<BackupRootInfo>>;
    /// Lists validated files of backup `id` matching optional path-segment `prefix`.
    fn files(&self, id: &str, prefix: &str) -> Result<Vec<BackupFileInfo>>;
    /// Reads at most `max_len` bytes starting at `offset` from `path` in backup `id`.
    fn read_file(&self, id: &str, path: &str, offset: u64, max_len: usize) -> Result<Vec<u8>>;
}

impl BackupsGlobal for Services {
    fn list(&self, _caller: &Caller<'_>, out: &mut dyn FnMut(&BackupInfo)) -> Result<()> {
        for item in self.live()?.backups().list()? {
            out(&BackupInfo {
                size: soulshale_abi::size_of::<BackupInfo>(),
                format: item.format,
                bytes: item.bytes,
                added_bytes: item.added_bytes,
                modified_secs: item.modified_secs,
                id: Str::new(&item.id),
                stamp: Str::new(&item.stamp),
                label: Str::new(&item.label),
            });
        }
        Ok(())
    }

    fn roots(
        &self,
        _caller: &Caller<'_>,
        id: &str,
        out: &mut dyn FnMut(&BackupRoot),
    ) -> Result<()> {
        for root in self.live()?.backups().roots(id)? {
            out(&BackupRoot {
                size: soulshale_abi::size_of::<BackupRoot>(),
                top: Str::new(&root.top),
                rel: Str::new(&root.rel),
            });
        }
        Ok(())
    }

    fn files(
        &self,
        _caller: &Caller<'_>,
        id: &str,
        prefix: &str,
        out: &mut dyn FnMut(&BackupFile),
    ) -> Result<()> {
        for file in self.live()?.backups().files(id, prefix)? {
            out(&BackupFile {
                size: soulshale_abi::size_of::<BackupFile>(),
                bytes: file.bytes,
                modified_ns: file.modified_ns,
                path: Str::new(&file.path),
            });
        }
        Ok(())
    }

    fn read_file(
        &self,
        _caller: &Caller<'_>,
        id: &str,
        path: &str,
        offset: u64,
        max_len: u32,
    ) -> Result<Vec<u8>> {
        if max_len > backup_limits::MAX_READ_BYTES {
            return Err(Error::invalid(format!(
                "requested {max_len} bytes exceeds limit {}",
                backup_limits::MAX_READ_BYTES
            )));
        }
        let max_len = usize::try_from(max_len).map_err(|_| Error::invalid("max_len too large"))?;
        self.live()?.backups().read_file(id, path, offset, max_len)
    }
}
