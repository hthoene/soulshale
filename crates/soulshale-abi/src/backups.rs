//! `soulshale.backups`: read-only access to the server's local backups (list backups, inspect
//! declared roots and files, and read bounded byte ranges).

use super::prelude::*;

decl! {
    types {}
    consts {
        /// Storage format of a backup ([`BackupInfo::format`]).
        pub mod backup_format: u32 {
            /// Incremental manifest plus content-addressed objects in `objects/`.
            INCREMENTAL = 0,
            /// Self-contained zip archive.
            ZIP = 1,
        }
        /// Limits enforced by `soulshale.backups`.
        pub mod backup_limits: u32 {
            /// Maximum bytes returned by a single [`Backups::read_file`] call (16 MiB).
            MAX_READ_BYTES = 16_777_216,
        }
    }
    structs {
        /// Metadata for a backup in the server's backup directory ([`Backups::list`]).
        pub struct BackupInfo {
            /// Size of this record in bytes.
            pub size: u32,
            /// One of [`backup_format`].
            pub format: u32,
            /// Logical size of the backed-up files (incremental) or archive size (zip).
            pub bytes: u64,
            /// Bytes this backup added to the folder (archive size or newly stored objects).
            pub added_bytes: u64,
            /// Modification time in Unix seconds (`0` when unavailable).
            pub modified_secs: u64,
            /// Exact backup file name (`<level>-<stamp>[-<label>].zip|.manifest`).
            pub id: Str,
            /// UTC timestamp (`YYYY-MM-DD_HH-MM-SS`).
            pub stamp: Str,
            /// Optional label (empty for unnamed backups).
            pub label: Str,
        }
        /// A declared root folder inside a backup ([`Backups::roots`]).
        pub struct BackupRoot {
            /// Size of this record in bytes.
            pub size: u32,
            /// Prefix of file paths inside the backup.
            pub top: Str,
            /// Folder relative to the server directory (`/`-separated).
            pub rel: Str,
        }
        /// Metadata for a single file inside a backup ([`Backups::files`]).
        pub struct BackupFile {
            /// Size of this record in bytes.
            pub size: u32,
            /// Uncompressed file size in bytes.
            pub bytes: u64,
            /// Modification time in Unix nanoseconds (`0` when unavailable, e.g. zip entries).
            pub modified_ns: u64,
            /// Validated `/`-separated path inside the backup.
            pub path: Str,
        }
    }
}

interface! {
    /// Read-only inspection of the server's local backups.
    ///
    /// Every function is `[global]` and may block on disk I/O (reading manifests, zip headers,
    /// or decompressing zstd objects): call from a plugin background thread, not a world tick
    /// callback. Works even when `backup.interval` is unset.
    pub interface Backups = "soulshale.backups" (1, 0), export soulshale_backups {
        /// Lists backups for the server's primary level, newest first (empty if the backup
        /// directory does not exist).
        fn list(plugin: PluginId) -> Each<BackupInfo> [global];
        /// Lists the declared roots of backup `id`, sorted by `top`. Fails with
        /// [`status::INVALID_ARGUMENT`] for invalid ids or [`status::NOT_FOUND`] when missing.
        fn roots(plugin: PluginId, id: Str) -> Each<BackupRoot> [global];
        /// Lists validated files in backup `id` matching optional path-segment `prefix` (empty
        /// lists all files), sorted by path. Fails with [`status::INVALID_ARGUMENT`] for invalid
        /// ids or unsafe prefixes, or [`status::NOT_FOUND`] when missing.
        fn files(plugin: PluginId, id: Str, prefix: Str) -> Each<BackupFile> [global];
        /// Reads at most `max_len` bytes (must not exceed [`backup_limits::MAX_READ_BYTES`];
        /// larger values fail with [`status::INVALID_ARGUMENT`]) starting at `offset` from `path`
        /// inside backup `id`. Uncompressed incremental objects seek directly; compressed zstd and
        /// zip entries reject offsets above 256 MiB with [`status::INVALID_ARGUMENT`]. Fails with
        /// [`status::INVALID_ARGUMENT`] for invalid ids, unsafe or out-of-root paths, or oversized
        /// `max_len`; [`status::NOT_FOUND`] when the backup or file does not exist.
        fn read_file(plugin: PluginId, id: Str, path: Str, offset: u64, max_len: u32) -> Bytes [global];
    }
}

unit!(Backups);
