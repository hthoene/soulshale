//! `logs/latest.log` like Vanilla: the console's lines without colours, written by a thread of
//! its own. At the start the previous file becomes `logs/<yyyy-MM-dd>-<n>.log.gz` (the day it
//! was last written, UTC like the log times).

use std::fs::{self, File};
use std::io::{self, BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::Compression;
use flate2::write::GzEncoder;

/// What the writer thread gets.
pub enum Message {
    Line(String),
    /// Write what came before, then answer.
    Flush(Sender<()>),
}

/// Starts the writer thread for `<dir>/logs/latest.log`; lines sent before the file is ready
/// wait in the channel.
pub fn start(dir: &Path) -> io::Result<Sender<Message>> {
    let logs = dir.join("logs");
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("Log writer".to_owned())
        .spawn(move || {
            if let Err(e) = write(&logs, &rx) {
                eprintln!("Cannot write {}: {e}", logs.join("latest.log").display());
            }
        })?;
    Ok(tx)
}

fn write(logs: &Path, rx: &Receiver<Message>) -> io::Result<()> {
    fs::create_dir_all(logs)?;
    let latest = logs.join("latest.log");
    if let Err(e) = rotate(logs, &latest) {
        eprintln!("Cannot archive {}: {e}", latest.display());
    }
    let mut out = BufWriter::with_capacity(64 * 1024, File::create(&latest)?);
    let mut answers = Vec::new();
    while let Ok(first) = rx.recv() {
        let mut next = Some(first);
        while let Some(message) = next {
            match message {
                Message::Line(line) => out.write_all(line.as_bytes())?,
                Message::Flush(answer) => answers.push(answer),
            }
            next = rx.try_recv().ok();
        }
        // Nothing waiting: the file is complete up to here, for whoever reads it.
        out.flush()?;
        for answer in answers.drain(..) {
            let _ = answer.send(());
        }
    }
    out.flush()
}

/// Compresses a non-empty `latest` into the next free `<date>-<n>.log.gz` and removes it.
fn rotate(logs: &Path, latest: &Path) -> io::Result<()> {
    let modified = match fs::metadata(latest) {
        Ok(meta) if meta.len() > 0 => meta.modified().unwrap_or_else(|_| SystemTime::now()),
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let target = archive_path(logs, &date(modified));
    let mut encoder = GzEncoder::new(
        BufWriter::new(File::create_new(&target)?),
        Compression::default(),
    );
    io::copy(&mut File::open(latest)?, &mut encoder)?;
    encoder.finish()?.flush()?;
    fs::remove_file(latest)
}

/// The first `<date>-<n>.log.gz` in `logs` that does not exist, `n` from 1.
fn archive_path(logs: &Path, date: &str) -> PathBuf {
    (1..=u32::MAX)
        .map(|n| logs.join(format!("{date}-{n}.log.gz")))
        .find(|path| !path.exists())
        .unwrap_or_else(|| logs.join(format!("{date}.log.gz")))
}

/// `yyyy-MM-dd` of `time` in UTC.
fn date(time: SystemTime) -> String {
    let secs = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (y, m, d) = civil(secs / 86_400);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Year, month and day of `days` since 1970-01-01 (proleptic Gregorian calendar).
fn civil(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + u64::from(m <= 2);
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(11_016), (2000, 2, 29));
        assert_eq!(civil(20_791), (2026, 12, 4));
    }

    #[test]
    fn rotates_into_numbered_archives() {
        let dir = std::env::temp_dir().join(format!("soulshale-logfile-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for line in ["first\n", "second\n"] {
            let tx = start(&dir).unwrap();
            tx.send(Message::Line(line.to_owned())).unwrap();
            let (answer, done) = mpsc::channel();
            tx.send(Message::Flush(answer)).unwrap();
            done.recv().unwrap();
        }
        let logs = dir.join("logs");
        assert_eq!(
            fs::read_to_string(logs.join("latest.log")).unwrap(),
            "second\n"
        );
        let first = logs.join(format!("{}-1.log.gz", date(SystemTime::now())));
        let mut text = String::new();
        let mut gz = flate2::read::GzDecoder::new(File::open(first).unwrap());
        io::Read::read_to_string(&mut gz, &mut text).unwrap();
        assert_eq!(text, "first\n");
        let _ = fs::remove_dir_all(&dir);
    }
}
