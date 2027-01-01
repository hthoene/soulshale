//! Recordings of side A, kept for the next comparison with the same base revision.
//!
//! A recording is the output of one complete run. Its name is the hash of everything the run
//! depends on ([`Key`]): the recorder itself (so the revision, its data and its build), the
//! scenario, the profile, the threads, the data packs and snapshots scenarios read, and the
//! settings in the environment. The file repeats these and ends with a hash of its content, so
//! a damaged or foreign one is an error, never a result.

use std::fmt::Write as _;
use std::io::{ErrorKind, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sha2::{Digest as _, Sha256};

use super::Job;
use crate::Result;

/// The version of these files and of how `same` runs a recorder.
const VERSION: u32 = 1;
/// What the recordings may take, in MiB; `SOULSHALE_RECORDINGS_MB` sets another limit.
const LIMIT_MB: u64 = 1024;
/// A part file this old is left over from a run that was stopped.
const LEFT_OVER: Duration = Duration::from_secs(3600);
/// Variables that only say where the checkout and the pinned Vanilla data are.
const PLACES: [&str; 2] = ["SOULSHALE_TEST_CRATE", "SOULSHALE_CACHE"];

/// The recordings of one recorder with one number of threads.
pub(super) struct Recordings {
    dir: PathBuf,
    /// The part of the keys all runs share.
    shared: String,
}

/// What a recording depends on, one `name value` per line.
pub(super) struct Key(String);

impl Recordings {
    pub(super) fn of(root: &Path, recorder: &Path, format: &str, threads: usize) -> Result<Self> {
        let crate_dir = root.join("crates/soulshale-test");
        let mut inputs = Sha256::new();
        for dir in ["datapacks", "scenarios/snapshots"] {
            add_files(&mut inputs, &crate_dir.join(dir), dir)?;
        }
        let mut settings: Vec<_> = std::env::vars_os()
            .filter(|(name, _)| {
                let name = name.to_string_lossy();
                name.starts_with("SOULSHALE_") && !PLACES.contains(&&*name)
            })
            .collect();
        settings.sort();
        let shared = format!(
            "version {VERSION}\nformat {}\nrecorder {}\nthreads {threads}\ninputs {}\nsettings {}\n",
            format.trim(),
            hash(&read(recorder)?),
            hex(&inputs.finalize()),
            hash(format!("{settings:?}").as_bytes()),
        );
        Ok(Self {
            dir: soulshale_datagen::cache::cache_root(root).join("same-recordings"),
            shared,
        })
    }

    pub(super) fn key(&self, job: &Job) -> Result<Key> {
        let name = job.file.file_name().unwrap_or_default().to_string_lossy();
        Ok(Key(format!(
            "{}scenario {name} {}\nprofile {}\n",
            self.shared,
            hash(&read(&job.file)?),
            job.profile.as_deref().unwrap_or("its own"),
        )))
    }

    fn file(&self, key: &Key) -> PathBuf {
        self.dir.join(format!("{}.gz", hash(key.0.as_bytes())))
    }

    pub(super) fn has(&self, job: &Job) -> bool {
        self.key(job).is_ok_and(|key| self.file(&key).is_file())
    }

    /// The lines of the run `key`, `None` if it was not recorded yet.
    pub(super) fn load(&self, key: &Key) -> Result<Option<Vec<String>>> {
        let path = self.file(key);
        let file = match std::fs::File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        // The ones used last stay.
        let _ = file.set_modified(SystemTime::now());
        let mut text = String::new();
        flate2::read::GzDecoder::new(file)
            .read_to_string(&mut text)
            .map_err(|e| e.to_string())
            .and_then(|_| unpack(key, &text))
            .map(Some)
            .map_err(|e| {
                format!(
                    "the recording {} is not usable, delete it: {e}",
                    path.display()
                )
            })
    }

    /// Keeps the lines of a complete run, whole or not at all.
    pub(super) fn save(&self, key: &Key, lines: &[String]) -> Result<()> {
        let path = self.file(key);
        let part = path.with_extension(format!("part-{}", std::process::id()));
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(&self.dir)?;
            let file = std::fs::File::create(&part)?;
            let mut out = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            out.write_all(pack(key, lines).as_bytes())?;
            out.finish()?;
            std::fs::rename(&part, &path)
        };
        write().map_err(|e| {
            let _ = std::fs::remove_file(&part);
            format!("{}: {e}", path.display())
        })
    }

    /// Removes a recording its own recorder contradicts.
    pub(super) fn forget(&self, key: &Key) {
        let _ = std::fs::remove_file(self.file(key));
    }

    /// Removes what was used longest ago above the limit.
    pub(super) fn sweep(&self) {
        let limit = std::env::var("SOULSHALE_RECORDINGS_MB")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(LIMIT_MB);
        sweep(&self.dir, limit << 20);
    }
}

fn sweep(dir: &Path, limit: u64) {
    let mut files: Vec<(SystemTime, u64, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            Some((meta.modified().ok()?, meta.len(), e.path()))
        })
        .collect();
    files.sort_unstable_by(|a, b| b.cmp(a));
    let mut total = 0;
    for (used, size, path) in files {
        total += size;
        let part = path.extension().is_none_or(|e| e != "gz");
        let old = used.elapsed().is_ok_and(|age| age > LEFT_OVER);
        if (part && old) || (!part && total > limit) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The key, an empty line, the lines, and the number of lines with the hash of all before.
fn pack(key: &Key, lines: &[String]) -> String {
    let mut text = format!("{}\n", key.0);
    for line in lines {
        text.push_str(line);
        text.push('\n');
    }
    let end = hash(text.as_bytes());
    let _ = writeln!(text, "end {} {end}", lines.len());
    text
}

fn unpack(key: &Key, text: &str) -> Result<Vec<String>> {
    let (content, end) = text
        .strip_suffix('\n')
        .and_then(|t| t.rsplit_once('\n'))
        .ok_or("it is cut off")?;
    let content = &text[..=content.len()];
    let lines = content
        .strip_prefix(&key.0)
        .and_then(|rest| rest.strip_prefix('\n'))
        .ok_or("it belongs to another run")?;
    let lines: Vec<String> = lines.lines().map(str::to_owned).collect();
    if end != format!("end {} {}", lines.len(), hash(content.as_bytes())) {
        return Err("its content does not match its hash".to_owned());
    }
    Ok(lines)
}

/// Adds the names and contents of all files below `dir`, in the order of their names.
fn add_files(hasher: &mut Sha256, dir: &Path, name: &str) -> Result<()> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        let name = format!("{name}/{file}");
        if path.is_dir() {
            add_files(hasher, &path, &name)?;
        } else {
            hasher.update(format!("{name} {}\n", hash(&read(&path)?)));
        }
    }
    Ok(())
}

fn read(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn hash(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_recording_of_the_same_run_is_used() {
        let dir = std::env::temp_dir().join(format!("same-recordings-{}", std::process::id()));
        let kept = Recordings {
            dir: dir.clone(),
            shared: String::new(),
        };
        let (key, other) = (Key("run 1\n".to_owned()), Key("run 2\n".to_owned()));
        let lines = ["0 a b", "1 c d"].map(str::to_owned);
        assert_eq!(kept.load(&key), Ok(None));
        kept.save(&key, &lines).expect("it is saved");
        assert_eq!(kept.load(&key), Ok(Some(lines.to_vec())));

        // Another run's recording under this name, a changed line, a missing line, a cut file.
        std::fs::copy(kept.file(&key), kept.file(&other)).expect("copied");
        assert!(kept.load(&other).is_err_and(|e| e.contains("another run")));
        let text = pack(&key, &lines);
        for broken in [text.replace("1 c", "1 e"), text.replace("1 c d\n", "")] {
            assert!(unpack(&key, &broken).is_err_and(|e| e.contains("hash")));
        }
        assert!(unpack(&key, &text[..text.len() - 1]).is_err());
        let whole = std::fs::read(kept.file(&key)).expect("read");
        std::fs::write(kept.file(&key), &whole[..whole.len() - 9]).expect("written");
        assert!(kept.load(&key).is_err_and(|e| e.contains("not usable")));

        sweep(&dir, 0);
        assert_eq!(std::fs::read_dir(&dir).expect("listed").count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
