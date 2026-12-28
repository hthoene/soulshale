//! The server's resource packs for Bedrock players (`bedrock.resource-packs`): checked and hashed
//! once at startup, then read from their files chunk by chunk while a player downloads them.
//!
//! The data stays on disk: a server with large packs needs no memory for them, and the system
//! caches the files while players download. A file that changes while the server runs no longer
//! has the size and hash the players were told, so its pack is left out until the next start
//! ([`Packs::intact`]).

use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use serde_json::Value;
use sha2::{Digest, Sha256};
use soulshale_net::ConnectionLimiter;
use soulshale_platform::fs::{self, File};
use soulshale_protocol::types::Uuid;

use crate::budget::Budget;

/// Pack data in one chunk.
pub const CHUNK_SIZE: u32 = 256 << 10;
/// Largest pack. A client may ask for all chunks of a pack at once: these are 512 requests, far
/// below the packets it may send in a second.
const MAX_PACK_SIZE: u64 = 128 << 20;
const MAX_MANIFEST_SIZE: u64 = 1 << 20;
/// Longest pack version (it is part of the name in every request).
const MAX_VERSION: usize = 64;
/// Packs offered at most.
pub const MAX_PACKS: usize = 128;
/// Pack data sent to all players together, at once and per second: downloads leave room on the
/// server's connection for those who play.
const UPLOAD: (usize, usize) = (1 << 20, 4 << 20);

/// One resource pack.
#[derive(Debug)]
pub struct Pack {
    pub uuid: u128,
    pub version: String,
    /// `<uuid>_<version>`: how requests name the pack.
    pub name: String,
    pub size: u64,
    /// SHA-256 of the file.
    pub hash: [u8; 32],
    pub ray_tracing: bool,
    path: PathBuf,
    file: File,
    modified: Option<SystemTime>,
    changed: AtomicBool,
}

impl Pack {
    fn open(path: &Path) -> Result<Self, String> {
        // Before opening: opening a pipe would wait for its writer.
        if !fs::metadata(path).map_err(|e| e.to_string())?.is_file() {
            return Err("it is not a file".into());
        }
        let file = File::open(path).map_err(|e| e.to_string())?;
        let meta = file.metadata().map_err(|e| e.to_string())?;
        if meta.len() > MAX_PACK_SIZE {
            return Err(format!(
                "it has {} MiB, at most {} MiB are possible",
                meta.len().div_ceil(1 << 20),
                MAX_PACK_SIZE >> 20
            ));
        }
        let manifest = Manifest::read(&file)?;
        let mut pack = Self {
            uuid: manifest.uuid.0,
            name: format!("{}_{}", manifest.uuid, manifest.version),
            version: manifest.version,
            size: meta.len(),
            hash: [0; 32],
            ray_tracing: manifest.ray_tracing,
            path: path.to_owned(),
            file,
            modified: meta.modified().ok(),
            changed: AtomicBool::new(false),
        };
        let mut hash = Sha256::new();
        for index in 0..pack.chunks() {
            hash.update(pack.read(index).map_err(|e| e.to_string())?);
        }
        pack.hash = hash.finalize().into();
        if pack.differs() {
            return Err("it changed while it was read".into());
        }
        Ok(pack)
    }

    /// The pack's UUID as text.
    pub fn id(&self) -> String {
        Uuid(self.uuid).to_string()
    }

    /// Whether a request with `name` means this pack: its UUID, with or without the version.
    pub fn is(&self, name: &str) -> bool {
        name.eq_ignore_ascii_case(&self.name) || name.eq_ignore_ascii_case(&self.id())
    }

    pub fn chunks(&self) -> u32 {
        u32::try_from(self.size.div_ceil(u64::from(CHUNK_SIZE))).unwrap_or(0)
    }

    /// Where chunk `index` starts and how many bytes it has.
    pub fn chunk(&self, index: u32) -> (u64, usize) {
        let start = u64::from(index).saturating_mul(u64::from(CHUNK_SIZE));
        let len = self.size.saturating_sub(start).min(u64::from(CHUNK_SIZE));
        (start, usize::try_from(len).unwrap_or(0))
    }

    /// Reads chunk `index` from the file.
    fn read(&self, index: u32) -> std::io::Result<Vec<u8>> {
        let (start, len) = self.chunk(index);
        let mut data = vec![0; len];
        fs::read_exact_at(&self.file, &mut data, start)?;
        Ok(data)
    }

    /// Chunk `index` for a player; `None` if the file is not what the player was told any more.
    pub fn chunk_data(&self, index: u32) -> Option<Vec<u8>> {
        let data = self.read(index);
        // After reading: a change during the read counts, too.
        (!self.changed()).then_some(data.ok()).flatten()
    }

    /// Whether the file is not what it was when it was opened.
    fn differs(&self) -> bool {
        self.file.metadata().map_or(true, |m| {
            m.len() != self.size || m.modified().ok() != self.modified
        })
    }

    /// Whether the file changed since startup (logged once).
    fn changed(&self) -> bool {
        let changed = self.differs();
        if changed && !self.changed.swap(true, Ordering::Relaxed) {
            log::warn!(
                "Bedrock resource pack {} changed while the server runs: players get it after the next restart",
                self.path.display()
            );
        }
        changed
    }
}

/// What the server needs of a pack's `manifest.json`.
#[derive(Debug)]
struct Manifest {
    uuid: Uuid,
    version: String,
    ray_tracing: bool,
}

impl Manifest {
    fn read(file: &File) -> Result<Self, String> {
        let mut zip = zip::ZipArchive::new(BufReader::new(file))
            .map_err(|e| format!("it is not a readable zip archive: {e}"))?;
        // The list of files of an encrypted pack is encrypted, its manifest is not.
        if let Ok(contents) = zip.by_name("contents.json") {
            let mut start = Vec::new();
            let read = contents.take(16).read_to_end(&mut start);
            let text = start.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&start);
            if read.is_err() || !text.trim_ascii_start().starts_with(b"{") {
                return Err("it is encrypted".into());
            }
        }
        let manifest = zip
            .by_name("manifest.json")
            .map_err(|e| format!("no manifest.json at the top of the archive: {e}"))?;
        let mut json = String::new();
        // Bounds what is unpacked, whatever size the archive claims.
        let len = manifest
            .take(MAX_MANIFEST_SIZE.saturating_add(1))
            .read_to_string(&mut json)
            .map_err(|e| format!("manifest.json: {e}"))?;
        if u64::try_from(len).is_ok_and(|len| len > MAX_MANIFEST_SIZE) {
            return Err("manifest.json is too large".into());
        }
        Self::parse(&json)
    }

    fn parse(json: &str) -> Result<Self, String> {
        let json = json.strip_prefix('\u{feff}').unwrap_or(json);
        let json: Value =
            serde_json::from_str(json).map_err(|e| format!("manifest.json is not valid: {e}"))?;
        let list = |key| {
            json.get(key)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        };
        if !list("modules").any(|m| m.get("type").and_then(Value::as_str) == Some("resources")) {
            return Err("manifest.json has no module of the type \"resources\"".into());
        }
        let header = |key| json.get("header").and_then(|h| h.get(key));
        Ok(Self {
            uuid: header("uuid")
                .and_then(Value::as_str)
                .and_then(Uuid::parse)
                .filter(|id| id.0 != 0)
                .ok_or("manifest.json has no valid header.uuid")?,
            version: header("version")
                .and_then(version)
                .ok_or("manifest.json has no valid header.version")?,
            ray_tracing: list("capabilities").any(|c| c.as_str() == Some("raytraced")),
        })
    }
}

/// A pack version: `[1, 2, 3]` or, since manifest format 3, semantic versioning (`"1.2.3-beta"`).
fn version(v: &Value) -> Option<String> {
    let (numbers, suffix) = match v {
        Value::Array(a) => (
            a.iter()
                .map(|n| u32::try_from(n.as_u64()?).ok())
                .collect::<Option<Vec<_>>>()?,
            "",
        ),
        Value::String(s) if s.len() <= MAX_VERSION => {
            let (core, suffix) = s.split_at(s.find(['-', '+']).unwrap_or(s.len()));
            let numbers = core.split('.').map(|n| n.parse().ok());
            (numbers.collect::<Option<Vec<u32>>>()?, suffix)
        }
        _ => return None,
    };
    let [major, minor, patch] = numbers[..] else {
        return None;
    };
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+');
    suffix
        .chars()
        .all(plain)
        .then(|| format!("{major}.{minor}.{patch}{suffix}"))
}

/// The packs of the server and what their downloads share.
#[derive(Debug)]
pub struct Packs {
    list: Vec<Arc<Pack>>,
    /// Players who are asked about, download or load the packs. That takes longer than a login,
    /// so they do not take the places of the logins.
    pub places: Arc<ConnectionLimiter>,
    upload: Mutex<Budget>,
}

impl Packs {
    /// Reads the packs of the folder `dir` (empty: none). A pack that cannot be used is left out
    /// with a warning.
    pub fn load(dir: &str, places: Arc<ConnectionLimiter>) -> Self {
        let mut list = Vec::<Arc<Pack>>::new();
        for path in archives(dir) {
            if list.len() >= MAX_PACKS {
                log::warn!("Only the first {MAX_PACKS} Bedrock resource packs in {dir} are used");
                break;
            }
            let pack = Pack::open(&path).and_then(|pack| {
                match list.iter().find(|p| p.uuid == pack.uuid) {
                    Some(p) => Err(format!("it has the same UUID as {}", p.path.display())),
                    None => Ok(pack),
                }
            });
            match pack {
                Ok(pack) => {
                    log::info!(
                        "Bedrock resource pack {}: version {}, {} KiB",
                        path.display(),
                        pack.version,
                        pack.size.div_ceil(1 << 10)
                    );
                    list.push(Arc::new(pack));
                }
                Err(e) => log::warn!("Bedrock resource pack {} left out: {e}", path.display()),
            }
        }
        Self {
            list,
            places,
            upload: Mutex::new(Budget::new(UPLOAD, soulshale_platform::time::now())),
        }
    }

    /// The packs for a player who joins, without those whose file changed since startup.
    pub fn intact(&self) -> Vec<Arc<Pack>> {
        self.list.iter().filter(|p| !p.changed()).cloned().collect()
    }

    /// Whether `bytes` may be sent now, as far as all players together are concerned.
    pub fn take_upload(&self, bytes: usize, now: soulshale_platform::time::Instant) -> bool {
        self.upload.lock().is_ok_and(|mut upload| {
            upload.refill(now);
            upload.take(bytes)
        })
    }
}

/// The `.mcpack` and `.zip` files in `dir`, by name.
fn archives(dir: &str) -> Vec<PathBuf> {
    let dir = dir.trim();
    if dir.is_empty() {
        return Vec::new();
    }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            log::warn!("Cannot read the folder {dir} of the Bedrock resource packs: {e}");
            return Vec::new();
        }
    };
    let mut paths: Vec<_> = entries
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("mcpack") || e.eq_ignore_ascii_case("zip"))
        })
        .collect();
    if paths.is_empty() {
        log::warn!("No Bedrock resource packs (.mcpack or .zip) in the folder {dir}");
    }
    paths.sort();
    paths
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    pub(crate) const IDS: [&str; 2] = [
        "11111111-2222-3333-4444-555555555555",
        "aaaaaaaa-2222-3333-4444-555555555555",
    ];

    /// A folder that is removed when the test ends.
    pub(crate) struct Dir(pub PathBuf);

    impl Dir {
        pub(crate) fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("soulshale-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        pub(crate) fn load(&self) -> Packs {
            Packs::load(self.0.to_str().unwrap(), crate::places(4, 2))
        }

        /// Writes a pack with `padding` bytes that do not compress away.
        pub(crate) fn pack(&self, file: &str, id: &str, padding: usize) {
            let manifest = manifest(id, "[1, 2, 3]", "resources");
            let zip = archive(&[
                ("manifest.json", manifest.as_bytes()),
                ("textures/x", &vec![7; padding]),
            ]);
            std::fs::write(self.0.join(file), zip).unwrap();
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn manifest(id: &str, version: &str, kind: &str) -> String {
        format!(
            r#"{{"header":{{"uuid":"{id}","version":{version}}},"modules":[{{"type":"{kind}"}}]}}"#
        )
    }

    fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, data) in files {
            zip.start_file(*name, stored).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn manifests_are_read_and_checked() {
        let parsed = |version: &str| {
            Manifest::parse(&manifest(&IDS[1].to_uppercase(), version, "resources"))
                .map(|m| (m.uuid.to_string(), m.version))
        };
        for (version, read) in [
            ("[1, 2, 3]", "1.2.3"),
            (r#""2.0.4""#, "2.0.4"),
            (r#""1.0.0-beta.2""#, "1.0.0-beta.2"),
        ] {
            assert_eq!(parsed(version), Ok((IDS[1].into(), read.into())));
        }
        for version in ["[1, 2]", "[1, 2, -3]", r#""1.2""#, r#""1.2.3-ä""#, "{}"] {
            assert!(parsed(version).is_err(), "{version}");
        }
        let read = |id, kind| Manifest::parse(&manifest(id, "[1, 0, 0]", kind));
        assert!(read(IDS[0], "data").is_err());
        assert!(read("no-uuid", "resources").is_err());
        assert!(read("00000000-0000-0000-0000-000000000000", "resources").is_err());
        assert!(Manifest::parse("[]").is_err());
    }

    #[test]
    fn unusable_packs_are_left_out() {
        let dir = Dir::new("bedrock-packs-unusable");
        let write = |file: &str, data: &[u8]| std::fs::write(dir.0.join(file), data).unwrap();
        let good = manifest(IDS[0], "[1, 0, 0]", "resources");
        dir.pack("2.mcpack", IDS[0], 10);
        dir.pack("3-same-uuid.zip", IDS[0], 20);
        dir.pack("4.ZIP", IDS[1], 10);
        dir.pack("5.txt", IDS[1], 10);
        std::fs::create_dir(dir.0.join("6.zip")).unwrap();
        write("0-damaged.zip", b"PK no archive");
        write("0-empty.zip", b"");
        write(
            "0-nested.zip",
            &archive(&[("a/manifest.json", good.as_bytes())]),
        );
        let large = good.clone() + &" ".repeat(usize::try_from(MAX_MANIFEST_SIZE).unwrap());
        write(
            "0-large.zip",
            &archive(&[("manifest.json", large.as_bytes())]),
        );
        let encrypted: [(&str, &[u8]); 2] = [
            ("manifest.json", good.as_bytes()),
            ("contents.json", b"\0\0\0\0\xfc\xb9\xcf\x9b"),
        ];
        write("0-encrypted.zip", &archive(&encrypted));
        let file = File::create(dir.0.join("0-huge.zip")).unwrap();
        file.set_len(MAX_PACK_SIZE + 1).unwrap();

        let names: Vec<_> = dir.load().intact().iter().map(|p| p.name.clone()).collect();
        assert_eq!(names, IDS.map(|id| format!("{id}_1.2.3")));
        assert!(Packs::load("", crate::places(1, 1)).intact().is_empty());
    }

    #[test]
    fn a_pack_whose_file_changed_is_not_sent() {
        let dir = Dir::new("bedrock-packs-changed");
        dir.pack("a.zip", IDS[0], 10);
        let packs = dir.load();
        let pack = packs.intact().pop().unwrap();
        let data = std::fs::read(dir.0.join("a.zip")).unwrap();
        assert_eq!(pack.chunk_data(0).as_ref(), Some(&data));
        assert_eq!(pack.hash, <[u8; 32]>::from(Sha256::digest(&data)));
        std::fs::write(dir.0.join("a.zip"), b"other").unwrap();
        assert_eq!(pack.chunk_data(0), None);
        assert!(packs.intact().is_empty());
    }
}
