//! Read-only backup inspection for plugins (`soulshale.backups`, [`BackupPorts`]).

use std::io;
use std::path::PathBuf;

use soulshale_abi::backups::backup_format;
use soulshale_platform::time::UNIX_EPOCH;
use soulshale_plugin_bridge::{BackupFileInfo, BackupItem, BackupPorts, BackupRootInfo};
use soulshale_plugin_host::api::{Error, Result};
use soulshale_storage::backup::{self, Format};

use crate::frame::Frame;

fn map_io_err(e: &io::Error) -> Error {
    match e.kind() {
        io::ErrorKind::NotFound => Error::not_found(e.to_string()),
        io::ErrorKind::InvalidInput => Error::invalid(e.to_string()),
        _ => Error::new(soulshale_abi::status::ERROR, e.to_string()),
    }
}

impl Frame {
    fn backup_location(&self) -> Option<(PathBuf, String)> {
        self.operator.backups.location()
    }
}

impl BackupPorts for Frame {
    fn list(&self) -> Result<Vec<BackupItem>> {
        let Some((dir, level)) = self.backup_location() else {
            return Ok(Vec::new());
        };
        let _guard = self.operator.backups.read_guard();
        let items = backup::list(&dir, &level)
            .into_iter()
            .filter_map(|entry| {
                let id = entry.path.file_name()?.to_string_lossy().into_owned();
                let modified_secs = entry
                    .modified
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs());
                Some(BackupItem {
                    id,
                    stamp: entry.stamp,
                    label: entry.label.unwrap_or_default(),
                    format: match entry.format {
                        Format::Incremental => backup_format::INCREMENTAL,
                        Format::Zip => backup_format::ZIP,
                    },
                    bytes: entry.size,
                    added_bytes: entry.added,
                    modified_secs,
                })
            })
            .collect();
        Ok(items)
    }

    fn roots(&self, id: &str) -> Result<Vec<BackupRootInfo>> {
        let (dir, level) = self
            .backup_location()
            .ok_or_else(|| Error::not_found("backup location is not initialized"))?;
        let _guard = self.operator.backups.read_guard();
        let entry = backup::resolve_by_name(&dir, &level, id).map_err(|e| map_io_err(&e))?;
        let roots = backup::list_roots(&entry.path).map_err(|e| map_io_err(&e))?;
        Ok(roots
            .into_iter()
            .map(|r| BackupRootInfo {
                top: r.top,
                rel: r.rel,
            })
            .collect())
    }

    fn files(&self, id: &str, prefix: &str) -> Result<Vec<BackupFileInfo>> {
        let (dir, level) = self
            .backup_location()
            .ok_or_else(|| Error::not_found("backup location is not initialized"))?;
        let _guard = self.operator.backups.read_guard();
        let entry = backup::resolve_by_name(&dir, &level, id).map_err(|e| map_io_err(&e))?;
        let files = backup::list_files(&entry.path, prefix).map_err(|e| map_io_err(&e))?;
        Ok(files
            .into_iter()
            .map(|f| BackupFileInfo {
                path: f.path,
                bytes: f.size,
                modified_ns: f.modified_ns,
            })
            .collect())
    }

    fn read_file(&self, id: &str, path: &str, offset: u64, max_len: usize) -> Result<Vec<u8>> {
        let (dir, level) = self
            .backup_location()
            .ok_or_else(|| Error::not_found("backup location is not initialized"))?;
        let _guard = self.operator.backups.read_guard();
        let entry = backup::resolve_by_name(&dir, &level, id).map_err(|e| map_io_err(&e))?;
        backup::read_file_range(&entry.path, path, offset, max_len).map_err(|e| map_io_err(&e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operator::Backups;
    use soulshale_platform::fs;
    use soulshale_storage::backup::BackupSettings;

    #[test]
    fn backup_io_lock_excludes_cleanup_during_read() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;

        let base = soulshale_platform::env::temp_dir().join(format!(
            "soulshale-backups-lock-{}",
            soulshale_platform::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let world = base.join("world");
        let backup_dir = base.join("backups");
        fs::create_dir_all(&world).expect("world");
        fs::write(world.join("level.dat"), b"version-one").expect("v1");
        let settings = BackupSettings {
            directory: backup_dir.clone(),
            keep: 1,
            compression_level: 3,
            format: Format::Incremental,
        };
        let written_first = backup::write_backup(
            "world",
            None,
            &base,
            std::slice::from_ref(&world),
            &settings,
        )
        .expect("first");
        let first = backup_dir.join("world-2026-01-01_00-00-00.manifest");
        fs::rename(&written_first, &first).expect("age first backup");
        let backups = Arc::new(Backups::default());
        let read_guard = backups.read_guard();
        let finished = Arc::new(AtomicBool::new(false));
        let backups_bg = Arc::clone(&backups);
        let finished_bg = Arc::clone(&finished);
        let base_bg = base.clone();
        let settings_bg = settings.clone();
        let world_bg = world.clone();
        let handle = soulshale_platform::thread::named("backup-lock-test".to_owned())
            .spawn(move || {
                std::thread::sleep(Duration::from_millis(50));
                fs::write(world_bg.join("level.dat"), b"version-two").expect("v2");
                let _ = backup::write_backup(
                    "world",
                    None,
                    &base_bg,
                    std::slice::from_ref(&world_bg),
                    &settings_bg,
                )
                .expect("second");
                let _write_guard = backups_bg.write_guard();
                backup::cleanup_backups(&base_bg, "world", &settings_bg).expect("cleanup");
                finished_bg.store(true, Ordering::Release);
            })
            .expect("spawn cleanup thread");
        std::thread::sleep(Duration::from_millis(120));
        assert!(
            !finished.load(Ordering::Acquire),
            "cleanup must wait while read_guard is held"
        );
        // Reader still sees the first backup intact before releasing its guard.
        let bytes = backup::read_file_range(&first, "world/level.dat", 0, 32)
            .expect("first backup stays intact");
        assert_eq!(bytes, b"version-one");
        drop(read_guard);
        handle.join().expect("cleanup thread");
        assert!(finished.load(Ordering::Acquire));
        assert!(!first.exists(), "older unnamed backup pruned after read");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn backup_ports_serve_and_validate_without_interval() {
        use soulshale_abi::backups::backup_limits;
        use soulshale_plugin_host::api::{BackupsGlobal, Caller};

        let dir = soulshale_platform::env::temp_dir().join(format!(
            "soulshale-backups-api-{}",
            soulshale_platform::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        fs::write(dir.join("eula.txt"), "eula=true\n").expect("eula");
        fs::write(
            dir.join("server.properties"),
            "view-distance=2\nsimulation-distance=2\npause-when-empty-seconds=0\nmax-tick-time=360000\n",
        )
        .expect("server.properties");
        fs::write(
            dir.join(soulshale_config::SOULSHALE_FILE),
            "profile = \"vanilla\"\n",
        )
        .expect("soulshale.toml");

        let mut builder = crate::server::ServerBuilder::new(&dir);
        builder
            .vanilla_pack(crate::VanillaPack::None)
            .network(false);
        let server = builder.start().expect("server starts without interval");
        let services = server.services();
        let caller = Caller::server();
        let frame: &dyn BackupPorts = &**server.frame();
        assert_eq!(frame.list().expect("empty list"), Vec::<BackupItem>::new());

        let (backup_dir, level) = server
            .frame()
            .operator
            .backups
            .location()
            .expect("location initialized without backup.interval");
        let world = dir.join(&level);
        fs::create_dir_all(world.join("region")).expect("region");
        fs::write(world.join("level.dat"), b"hello-backup-world").expect("level.dat");
        let settings = BackupSettings {
            directory: backup_dir,
            keep: 0,
            compression_level: 3,
            format: Format::Incremental,
        };
        let created = backup::create_backup_with_cleanup_lock(
            &level,
            Some("api-test"),
            &dir,
            &[world],
            &settings,
            || server.frame().operator.backups.write_guard(),
        )
        .expect("create backup");
        let id = created
            .file_name()
            .expect("file name")
            .to_string_lossy()
            .into_owned();

        let listed_ports = frame.list().expect("frame list");
        assert_eq!(listed_ports.len(), 1);
        assert_eq!(listed_ports[0].id, id);
        let mut listed = Vec::new();
        BackupsGlobal::list(&services, &caller, &mut |b| listed.push(b.id.len))
            .expect("Services::list");
        assert_eq!(listed, vec![id.len()]);

        let roots_ports = frame.roots(&id).expect("frame roots");
        assert_eq!(roots_ports.len(), 1);
        assert_eq!(roots_ports[0].top, level);
        let mut roots = Vec::new();
        BackupsGlobal::roots(&services, &caller, &id, &mut |r| roots.push(r.top.len))
            .expect("Services::roots");
        assert_eq!(roots, vec![level.len()]);

        let target_path = format!("{level}/level.dat");
        let files_ports = frame.files(&id, &level).expect("frame files");
        assert!(files_ports.iter().any(|f| f.path == target_path));
        let mut file_lens = Vec::new();
        BackupsGlobal::files(&services, &caller, &id, &level, &mut |f| {
            file_lens.push(f.path.len);
        })
        .expect("Services::files");
        assert_eq!(file_lens.len(), files_ports.len());
        assert!(file_lens.contains(&target_path.len()));
        assert_eq!(
            frame.files(&id, "../bad").expect_err("unsafe prefix").code,
            soulshale_abi::status::INVALID_ARGUMENT
        );

        let bytes = BackupsGlobal::read_file(&services, &caller, &id, &target_path, 6, 6)
            .expect("Services::read_file");
        assert_eq!(bytes, b"backup");
        assert_eq!(
            BackupsGlobal::read_file(
                &services,
                &caller,
                &id,
                &target_path,
                0,
                backup_limits::MAX_READ_BYTES + 1,
            )
            .expect_err("Services oversized")
            .code,
            soulshale_abi::status::INVALID_ARGUMENT
        );
        assert_eq!(
            BackupsGlobal::read_file(&services, &caller, &id, "../bad", 0, 8)
                .expect_err("traversal")
                .code,
            soulshale_abi::status::INVALID_ARGUMENT
        );
        assert_eq!(
            BackupsGlobal::read_file(
                &services,
                &caller,
                &id,
                &format!("{level}/absent.dat"),
                0,
                8
            )
            .expect_err("missing file")
            .code,
            soulshale_abi::status::NOT_FOUND
        );
        assert_eq!(
            frame
                .roots(&format!("{level}-2026-01-01_00-00-00.zip"))
                .expect_err("missing backup")
                .code,
            soulshale_abi::status::NOT_FOUND
        );

        server.shutdown();
        let _ = fs::remove_dir_all(&dir);
    }
}
