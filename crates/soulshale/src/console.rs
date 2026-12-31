//! The console's output, written by a thread of its own: a terminal or panel that does not read
//! (a slow panel, selected text in a Windows console window) holds up that thread only, never
//! one that logs.
//!
//! Lines wait in a queue of at most [`LIMIT`] bytes. A full queue leaves lines out until half of
//! it is free again; the console then gets their number in their place. `logs/latest.log` has a
//! queue of its own ([`crate::logfile`]) and keeps them. Before the process ends, [`flush`] waits
//! for the last lines, but not for a console that nobody reads.
//!
//! Until [`start`] (and in the commands that never call it) every line is written at once.

use std::collections::VecDeque;
use std::io::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// The name of the writer's thread.
pub const WRITER_THREAD: &str = "Console writer";
/// The waiting lines take at most this much memory.
const LIMIT: usize = 8 << 20;
/// Queue places kept when nothing waits.
const KEPT: usize = 256;

/// Where lines go while the console line editor runs: it prints them above the input line.
pub type Printer = Box<dyn rustyline::ExternalPrinter + Send>;

/// The line editor's printer. Once the writer runs, only its thread uses it.
static PRINTER: Mutex<Option<Printer>> = Mutex::new(None);

/// The writer, once started.
static CONSOLE: OnceLock<Queue> = OnceLock::new();

/// How long [`flush`] waits.
#[derive(Clone, Copy)]
pub struct Patience {
    /// For one line the console does not take: nobody reads it then.
    pub stuck: Duration,
    /// In all.
    pub total: Duration,
}

/// Before the process ends.
pub const AT_THE_END: Patience = Patience {
    stuck: Duration::from_secs(2),
    total: Duration::from_secs(5),
};
/// After a panic, which may be on a thread that ticks.
pub const AFTER_A_PANIC: Patience = Patience {
    stuck: Duration::from_millis(50),
    total: Duration::from_millis(250),
};
/// In the handler of a fatal fault.
const AT_A_FAULT: Duration = Duration::from_millis(250);

type Job = Box<dyn FnOnce() + Send>;

enum Entry {
    Line(String),
    /// So many lines were left out here.
    LeftOut(u64),
    /// Runs between the lines before and after it.
    Job(Job),
}

#[derive(Default)]
struct State {
    entries: VecDeque<Entry>,
    /// What the entries take.
    bytes: usize,
    /// Lines left out since the last entry.
    left_out: u64,
    /// Entries queued and finished so far.
    queued: u64,
    finished: u64,
    /// Since when the writer is at its current entry.
    busy: Option<Instant>,
    /// The writer waits for an entry.
    idle: bool,
}

impl State {
    fn push(&mut self, entry: Entry) {
        self.bytes += size(&entry);
        self.queued += 1;
        self.entries.push_back(entry);
    }

    fn push_left_out(&mut self) {
        if self.left_out > 0 {
            let count = std::mem::take(&mut self.left_out);
            self.push(Entry::LeftOut(count));
        }
    }
}

fn size(entry: &Entry) -> usize {
    size_of::<Entry>()
        + match entry {
            Entry::Line(line) => line.capacity(),
            Entry::LeftOut(_) | Entry::Job(_) => 0,
        }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    /// An entry came.
    filled: Condvar,
    /// The writer finished an entry.
    written: Condvar,
    /// Entries not finished yet, for the handler of a fatal fault, which must not lock.
    open: AtomicUsize,
}

/// The sending side of the writer.
struct Queue {
    shared: Arc<Shared>,
    limit: usize,
}

impl Queue {
    /// Starts the writer: `write` puts a line on the console, `left_out` names a number of
    /// lines left out.
    fn start(
        limit: usize,
        mut write: impl FnMut(String) + Send + 'static,
        left_out: impl Fn(u64) -> String + Send + 'static,
    ) -> std::io::Result<Queue> {
        let shared = Arc::new(Shared::default());
        let queue = Queue {
            shared: Arc::clone(&shared),
            limit,
        };
        soulshale_platform::thread::named(WRITER_THREAD.to_owned()).spawn(move || {
            loop {
                match shared.next() {
                    Entry::Line(line) => write(line),
                    Entry::LeftOut(count) => write(left_out(count)),
                    Entry::Job(job) => job(),
                }
                shared.finished();
            }
        })?;
        Ok(queue)
    }

    /// Queues a line; a full queue leaves it out.
    fn line(&self, line: String) {
        let mut state = self.shared.lock();
        let entry = Entry::Line(line);
        // Once lines are left out, half the queue has to be free: one gap instead of many.
        let limit = if state.left_out > 0 {
            self.limit / 2
        } else {
            self.limit
        };
        if state.bytes + size(&entry) > limit {
            state.left_out += 1;
            return;
        }
        self.push(state, entry);
    }

    /// Queues `job`, also in a full queue.
    fn job(&self, job: Job) {
        self.push(self.shared.lock(), Entry::Job(job));
    }

    fn push(&self, mut state: std::sync::MutexGuard<'_, State>, entry: Entry) {
        let before = state.entries.len();
        state.push_left_out();
        state.push(entry);
        let added = state.entries.len() - before;
        self.shared.open.fetch_add(added, Ordering::Relaxed);
        let idle = std::mem::take(&mut state.idle);
        drop(state);
        if idle {
            self.shared.filled.notify_one();
        }
    }

    /// Waits until everything queued so far is on the console; `false` when it does not take it.
    fn flush(&self, patience: Patience) -> bool {
        let mut state = self.shared.lock();
        // The number of the lines left out last comes as an entry of its own.
        let target = state.queued + u64::from(state.left_out > 0);
        let end = Instant::now() + patience.total;
        while state.finished < target {
            let now = Instant::now();
            // Between two entries: looks again whether the next one is stuck.
            let stuck = state.busy.unwrap_or(now) + patience.stuck;
            let wait = end.min(stuck).saturating_duration_since(now);
            if wait.is_zero() {
                return false;
            }
            state = self
                .shared
                .written
                .wait_timeout(state, wait)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The writer's next entry, once there is one.
    fn next(&self) -> Entry {
        let mut state = self.lock();
        loop {
            if state.entries.is_empty() && state.left_out > 0 {
                state.push_left_out();
                self.open.fetch_add(1, Ordering::Relaxed);
            }
            if let Some(entry) = state.entries.pop_front() {
                state.bytes -= size(&entry);
                state.busy = Some(Instant::now());
                if state.entries.is_empty() && state.entries.capacity() > KEPT {
                    state.entries.shrink_to(KEPT);
                }
                return entry;
            }
            state.idle = true;
            state = self
                .filled
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    fn finished(&self) {
        let mut state = self.lock();
        state.finished += 1;
        state.busy = None;
        drop(state);
        self.open.fetch_sub(1, Ordering::Relaxed);
        self.written.notify_all();
    }
}

/// Starts the writer; `left_out` makes the line that names a number of lines left out.
pub fn start(left_out: impl Fn(u64) -> String + Send + 'static) -> std::io::Result<()> {
    if CONSOLE.get().is_none() {
        let _ = CONSOLE.set(Queue::start(LIMIT, print, left_out)?);
        soulshale_platform::fault::before_report(wait_at_a_fault);
    }
    Ok(())
}

/// Puts `line` (with its line end) on the console, after the lines before it.
pub fn line(line: String) {
    match CONSOLE.get() {
        Some(queue) => queue.line(line),
        None => print(line),
    }
}

/// Runs `job` once the lines so far are on the console, before later ones.
pub fn after_the_lines(job: impl FnOnce() + Send + 'static) {
    match CONSOLE.get() {
        Some(queue) => queue.job(Box::new(job)),
        None => job(),
    }
}

/// Waits until everything so far is on the console; `false` when nobody reads it.
pub fn flush(patience: Patience) -> bool {
    CONSOLE.get().is_none_or(|queue| queue.flush(patience))
}

/// Sends lines through the console line editor from now on.
pub fn set_printer(printer: Printer) {
    after_the_lines(|| {
        *PRINTER.lock().unwrap_or_else(PoisonError::into_inner) = Some(printer);
    });
}

/// Lines go straight to stderr again; returns the line editor's printer. For
/// [`after_the_lines`].
pub fn take_printer() -> Option<Printer> {
    PRINTER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
}

fn print(line: String) {
    let mut printer = PRINTER.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(printer) = printer.as_mut() {
        let _ = printer.print(line);
    } else {
        let _ = std::io::stderr().lock().write_all(line.as_bytes());
    }
}

/// Lets the writer finish before the report of a fatal fault: neither allocates nor locks.
fn wait_at_a_fault() {
    let Some(queue) = CONSOLE.get() else { return };
    let start = Instant::now();
    while queue.shared.open.load(Ordering::Relaxed) > 0 && start.elapsed() < AT_A_FAULT {
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    const SHORT: Patience = Patience {
        stuck: Duration::from_millis(20),
        total: Duration::from_secs(60),
    };

    #[test]
    fn a_full_queue_names_the_lines_it_left_out_in_their_place() {
        let (gate, opened) = mpsc::channel::<()>();
        let (tx, rx) = mpsc::channel();
        let write = move |line: String| {
            // Closed: the console reads.
            let _ = opened.recv();
            let _ = tx.send(line);
        };
        let queue = Queue::start(100_000, write, |count| format!("left out {count}")).unwrap();
        for i in 0..10_000 {
            queue.line(format!("line {i}"));
        }
        assert!(!queue.flush(SHORT));
        assert!(queue.shared.lock().bytes <= 100_000);
        drop(gate);
        assert!(queue.flush(AT_THE_END));
        queue.line("the last one".to_owned());
        assert!(queue.flush(AT_THE_END));

        let got: Vec<String> = rx.try_iter().collect();
        let written = got.len() - 2;
        for (i, line) in got.iter().take(written).enumerate() {
            assert_eq!(*line, format!("line {i}"));
        }
        assert_eq!(got[written], format!("left out {}", 10_000 - written));
        assert_eq!(got[written + 1], "the last one");
        assert_eq!(queue.shared.open.load(Ordering::Relaxed), 0);
    }

    /// The process end to end: the logger, its two writers and the last flush.
    #[cfg(unix)]
    mod process {
        use std::io::Read as _;
        use std::path::Path;
        use std::process::{Child, Command, Stdio};

        use super::*;

        const DIR: &str = "SOULSHALE_TEST_CONSOLE_DIR";
        /// Of about 1 KB each: more than a pipe and the queue hold together.
        const LINES: usize = 20_000;
        /// More than a pipe holds, but all fit the queue: a reader the machine puts aside may fall
        /// behind, and a full queue leaves lines out.
        const LINES_READ: usize = 5_000;

        /// The child: logs `lines` lines, then ends like the server.
        fn log_and_end(dir: &Path, lines: usize) -> ! {
            crate::logger::init();
            crate::logger::start_console();
            crate::logger::start_file(dir, 0);
            let text = "x".repeat(1000);
            for i in 0..lines {
                log::info!("{i} {text}");
            }
            log::logger().flush();
            std::process::exit(0);
        }

        fn child(test: &str) -> (Child, std::path::PathBuf) {
            let dir = std::env::temp_dir().join(format!("soulshale-{test}-{}", std::process::id()));
            let child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "--nocapture"])
                .arg(format!("console::tests::process::{test}"))
                .env(DIR, &dir)
                .env("SOULSHALE_COLOR", "never")
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            (child, dir)
        }

        fn numbers(text: &str) -> Vec<usize> {
            let number = |line: &str| -> Option<usize> {
                let rest = line.split_once("/INFO]: ")?.1;
                rest.split_once(' ')?.0.parse().ok()
            };
            text.lines().filter_map(number).collect()
        }

        #[test]
        fn a_console_nobody_reads_stops_neither_the_log_nor_the_end() {
            if let Some(dir) = std::env::var_os(DIR) {
                log_and_end(Path::new(&dir), LINES);
            }
            let (mut child, dir) =
                child("a_console_nobody_reads_stops_neither_the_log_nor_the_end");
            let start = Instant::now();
            let status = loop {
                if let Some(status) = child.try_wait().unwrap() {
                    break status;
                }
                if start.elapsed() > Duration::from_secs(40) {
                    child.kill().unwrap();
                    child.wait().unwrap();
                    panic!("the process waits for its console");
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            assert!(status.success());
            let file = std::fs::read_to_string(dir.join("logs/latest.log")).unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            assert!(numbers(&file).into_iter().eq(0..LINES));
        }

        #[test]
        fn a_console_that_is_read_gets_every_line_before_the_end() {
            if let Some(dir) = std::env::var_os(DIR) {
                log_and_end(Path::new(&dir), LINES_READ);
            }
            let (mut child, dir) = child("a_console_that_is_read_gets_every_line_before_the_end");
            let mut text = String::new();
            let mut stderr = child.stderr.take().unwrap();
            stderr.read_to_string(&mut text).unwrap();
            assert!(child.wait().unwrap().success());
            let _ = std::fs::remove_dir_all(&dir);
            assert!(numbers(&text).into_iter().eq(0..LINES_READ));
        }
    }
}
