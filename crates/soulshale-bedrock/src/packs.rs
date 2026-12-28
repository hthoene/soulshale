//! Resource archives are validated and snapshotted once at frontend startup.

use std::io::{Cursor, Read};

use serde_json::Value;
use sha2::{Digest, Sha256};
use soulshale_platform::fs;

/// Maximum payload of one resource pack transfer chunk.
pub const CHUNK_SIZE: usize = 128 * 1024;
const MAX_PACK_SIZE: u64 = 256 * 1024 * 1024;
const MAX_TOTAL_PACK_BYTES: u64 = 512 * 1024 * 1024;
const MAX_MANIFEST_SIZE: u64 = 1024 * 1024;
const MAX_PACKS: usize = 128;

#[derive(Debug)]
pub struct Pack {
    pub uuid: u128,
    pub id: String,
    pub version: String,
    pub bytes: Vec<u8>,
    pub hash: [u8; 32],
    pub ray_tracing: bool,
}

impl Pack {
    pub fn chunks(&self) -> u32 {
        u32::try_from(self.bytes.len().div_ceil(CHUNK_SIZE)).unwrap_or(u32::MAX)
    }

    pub fn chunk(&self, index: u32) -> Option<(u64, &[u8])> {
        let idx = usize::try_from(index).ok()?;
        let start = idx.checked_mul(CHUNK_SIZE)?;
        if start >= self.bytes.len() {
            return None;
        }
        let end = start.saturating_add(CHUNK_SIZE).min(self.bytes.len());
        Some((u64::try_from(start).ok()?, self.bytes.get(start..end)?))
    }
}

#[derive(Debug, Default)]
pub struct Packs {
    packs: Vec<Pack>,
}

fn uuid(s: &str) -> Option<u128> {
    if s.len() != 36
        || ![8, 13, 18, 23]
            .iter()
            .all(|&i| s.as_bytes().get(i) == Some(&b'-'))
    {
        return None;
    }
    let hex = s.replace('-', "");
    if hex.len() != 32 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u128::from_str_radix(&hex, 16).ok().filter(|v| *v != 0)
}

fn manifest(bytes: &[u8]) -> Option<(u128, String, String, bool)> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
    let mut file = zip.by_name("manifest.json").ok()?;
    if file.size() > MAX_MANIFEST_SIZE {
        return None;
    }
    let mut json = Vec::new();
    file.by_ref()
        .take(MAX_MANIFEST_SIZE + 1)
        .read_to_end(&mut json)
        .ok()?;
    if u64::try_from(json.len()).ok()? > MAX_MANIFEST_SIZE {
        return None;
    }
    let value: Value = serde_json::from_slice(&json).ok()?;
    let modules = value.get("modules")?.as_array()?;
    if !modules
        .iter()
        .any(|m| m.get("type").and_then(Value::as_str) == Some("resources"))
    {
        return None;
    }
    let header = value.get("header")?;
    let id = header.get("uuid")?.as_str()?.to_ascii_lowercase();
    let uuid = uuid(&id)?;
    let v = header.get("version")?;
    let version = if let Some(s) = v.as_str() {
        let parts: Vec<_> = s.split('.').collect();
        if parts.len() != 3 || !parts.iter().all(|p| p.parse::<u32>().is_ok()) {
            return None;
        }
        s.to_owned()
    } else {
        let a = v.as_array()?;
        if a.len() != 3 {
            return None;
        }
        let parts: Option<Vec<_>> = a
            .iter()
            .map(|v| u32::try_from(v.as_u64()?).ok().map(|n| n.to_string()))
            .collect();
        parts?.join(".")
    };
    let ray = value
        .get("capabilities")
        .and_then(Value::as_array)
        .is_some_and(|a| a.iter().any(|v| v.as_str() == Some("raytraced")));
    Some((uuid, id, version, ray))
}

impl Packs {
    pub fn load(dir: &str) -> Self {
        Self::load_with_limit(dir, MAX_TOTAL_PACK_BYTES)
    }

    fn load_with_limit(dir: &str, max_total_bytes: u64) -> Self {
        if dir.trim().is_empty() {
            return Self::default();
        }
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) => {
                log::warn!("Cannot read Bedrock resource packs directory {dir}: {e}");
                return Self::default();
            }
        };
        let mut paths: Vec<_> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                p.extension().and_then(|s| s.to_str()).is_some_and(|s| {
                    s.eq_ignore_ascii_case("mcpack") || s.eq_ignore_ascii_case("zip")
                })
            })
            .collect();
        paths.sort();
        let mut packs = Vec::<Pack>::new();
        let mut total_bytes: u64 = 0;
        for path in paths.into_iter().take(MAX_PACKS) {
            let loaded = (|| {
                let file = fs::File::open(&path).ok()?;
                let meta = file.metadata().ok()?;
                if !meta.is_file() || meta.len() > MAX_PACK_SIZE {
                    return None;
                }
                if total_bytes
                    .checked_add(meta.len())
                    .is_none_or(|t| t > max_total_bytes)
                {
                    return None;
                }
                let mut bytes = Vec::new();
                file.take(MAX_PACK_SIZE + 1).read_to_end(&mut bytes).ok()?;
                if bytes.is_empty() || u64::try_from(bytes.len()).ok()? > MAX_PACK_SIZE {
                    return None;
                }
                let size = u64::try_from(bytes.len()).ok()?;
                if total_bytes
                    .checked_add(size)
                    .is_none_or(|t| t > max_total_bytes)
                {
                    return None;
                }
                let (uuid, id, version, ray_tracing) = manifest(&bytes)?;
                if packs.iter().any(|p| p.uuid == uuid) {
                    return None;
                }
                let hash = Sha256::digest(&bytes).into();
                Some(Pack {
                    uuid,
                    id,
                    version,
                    bytes,
                    hash,
                    ray_tracing,
                })
            })();
            if let Some(pack) = loaded {
                total_bytes =
                    total_bytes.saturating_add(u64::try_from(pack.bytes.len()).unwrap_or(0));
                log::info!(
                    "Loaded Bedrock resource pack {} ({})",
                    pack.id,
                    pack.version
                );
                packs.push(pack);
            } else {
                log::warn!(
                    "Ignoring invalid, duplicate, or oversized Bedrock resource pack {}",
                    path.display()
                );
            }
        }
        Self { packs }
    }

    #[cfg(test)]
    pub(crate) fn from_packs(packs: Vec<Pack>) -> Self {
        Self { packs }
    }

    pub fn all(&self) -> &[Pack] {
        &self.packs
    }

    pub fn find(&self, id: &str) -> Option<&Pack> {
        self.packs.iter().find(|p| {
            id.eq_ignore_ascii_case(&p.id)
                || id.eq_ignore_ascii_case(&format!("{}_{}", p.id, p.version))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_DIR: AtomicU64 = AtomicU64::new(1);

    fn make_pack(manifest_json: &str) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("manifest.json", opts).unwrap();
            zip.write_all(manifest_json.as_bytes()).unwrap();
            zip.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn manifest_accepts_array_and_string_versions() {
        let array_pack = make_pack(
            r#"{
                "format_version": 2,
                "header": {"uuid": "11111111-2222-3333-4444-555555555555", "version": [1, 2, 3]},
                "modules": [{"type": "resources"}],
                "capabilities": ["raytraced"]
            }"#,
        );
        let (u, id, ver, ray) = manifest(&array_pack).unwrap();
        assert_eq!(u, 0x1111_1111_2222_3333_4444_5555_5555_5555);
        assert_eq!(id, "11111111-2222-3333-4444-555555555555");
        assert_eq!(ver, "1.2.3");
        assert!(ray);

        let string_pack = make_pack(
            r#"{
                "format_version": 2,
                "header": {"uuid": "AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE", "version": "2.0.4"},
                "modules": [{"type": "resources"}]
            }"#,
        );
        let (_, id2, ver2, ray2) = manifest(&string_pack).unwrap();
        assert_eq!(id2, "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee");
        assert_eq!(ver2, "2.0.4");
        assert!(!ray2);
    }

    #[test]
    fn manifest_rejects_invalid_non_resource_and_oversized() {
        assert!(manifest(b"not a zip").is_none());
        let behavior = make_pack(
            r#"{
                "format_version": 2,
                "header": {"uuid": "11111111-2222-3333-4444-555555555555", "version": [1, 0, 0]},
                "modules": [{"type": "data"}]
            }"#,
        );
        assert!(manifest(&behavior).is_none());
        let bad_uuid = make_pack(
            r#"{
                "format_version": 2,
                "header": {"uuid": "not-a-uuid", "version": [1, 0, 0]},
                "modules": [{"type": "resources"}]
            }"#,
        );
        assert!(manifest(&bad_uuid).is_none());

        let zero_uuid = make_pack(
            r#"{
                "format_version": 2,
                "header": {"uuid": "00000000-0000-0000-0000-000000000000", "version": [1, 0, 0]},
                "modules": [{"type": "resources"}]
            }"#,
        );
        assert!(manifest(&zero_uuid).is_none());

        let huge_manifest = format!(
            r#"{{"format_version":2,"header":{{"uuid":"11111111-2222-3333-4444-555555555555","version":[1,0,0],"pad":"{}"}},"modules":[{{"type":"resources"}}]}}"#,
            "a".repeat(usize::try_from(MAX_MANIFEST_SIZE).unwrap())
        );
        assert!(manifest(&make_pack(&huge_manifest)).is_none());
    }

    #[test]
    fn chunk_slicing_handles_partial_last_chunk_and_bounds() {
        let mut bytes = vec![0x11; CHUNK_SIZE];
        bytes.extend([0x22; 17]);
        let pack = Pack {
            uuid: 1,
            id: "11111111-2222-3333-4444-555555555555".into(),
            version: "1.2.3".into(),
            bytes,
            hash: [0u8; 32],
            ray_tracing: false,
        };
        assert_eq!(pack.chunks(), 2);
        let (off0, c0) = pack.chunk(0).unwrap();
        assert_eq!(off0, 0);
        assert_eq!(c0.len(), CHUNK_SIZE);
        let (off1, c1) = pack.chunk(1).unwrap();
        assert_eq!(off1, u64::try_from(CHUNK_SIZE).unwrap());
        assert_eq!(c1.len(), 17);
        assert!(c1.iter().all(|&b| b == 0x22));
        assert!(pack.chunk(2).is_none());
        assert!(pack.chunk(u32::MAX).is_none());
    }

    #[test]
    fn load_skips_corrupt_duplicate_and_over_aggregate_limit() {
        let dir = std::env::temp_dir().join(format!(
            "soulshale-packs-test-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let valid1 = make_pack(
            r#"{
                "format_version": 2,
                "header": {"uuid": "11111111-2222-3333-4444-555555555555", "version": [1, 0, 0]},
                "modules": [{"type": "resources"}]
            }"#,
        );
        let valid2 = make_pack(
            r#"{
                "format_version": 2,
                "header": {"uuid": "22222222-2222-3333-4444-555555555555", "version": [1, 0, 0]},
                "modules": [{"type": "resources"}]
            }"#,
        );
        std::fs::write(dir.join("01-broken.mcpack"), b"corrupt").unwrap();
        std::fs::write(dir.join("02-first.mcpack"), &valid1).unwrap();
        std::fs::write(dir.join("03-dup.zip"), &valid1).unwrap();
        std::fs::write(dir.join("04-second.zip"), &valid2).unwrap();
        std::fs::write(dir.join("05-ignored.txt"), &valid2).unwrap();

        let dir_str = dir.to_str().unwrap();
        let loaded = Packs::load(dir_str);
        assert_eq!(loaded.all().len(), 2);
        assert!(
            loaded
                .find("11111111-2222-3333-4444-555555555555_1.0.0")
                .is_some()
        );
        assert!(
            loaded
                .find("22222222-2222-3333-4444-555555555555")
                .is_some()
        );

        // Aggregate size cap allows first pack but skips second.
        let capped = Packs::load_with_limit(dir_str, u64::try_from(valid1.len()).unwrap());
        assert_eq!(capped.all().len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
