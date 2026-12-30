//! The server console: the command line (a line editor with a `> ` prompt when a person sits at
//! the terminal, else plain stdin lines), the EULA question on the first start, colours on
//! Windows consoles, and keeping a Windows console window open after a failed start.

use std::io::{BufRead as _, IsTerminal as _, Write as _};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError, mpsc};
use std::time::Duration;

use soulshale_server::ServerHandle;

use crate::console;

/// Whether the console thread waits in the line editor.
static EDITING: AtomicBool = AtomicBool::new(false);
/// The terminal settings before the line editor, restored on exit.
static SAVED: Mutex<Option<Mode>> = Mutex::new(None);

/// How long Tab waits for the server's suggestions: a server stuck in a long tick gives none
/// rather than freezing the input line.
const SUGGEST_TIMEOUT: Duration = Duration::from_millis(250);

/// The line editor of the console, with Tab completion.
type Editor = rustyline::Editor<Completion, rustyline::history::DefaultHistory>;

/// Plain console input (no line editor) read from the start of the process on, like Vanilla's
/// console thread, which starts before the levels load: lines given at once wait for the server
/// and run in its first tick instead of racing it.
pub struct EarlyConsole(Option<mpsc::Receiver<String>>);

/// Starts reading plain console input (Docker, Pterodactyl, systemd, pipes) before the server
/// starts; with a person at the terminal [`spawn_console`] starts the line editor later.
pub fn read_early() -> EarlyConsole {
    if interactive() {
        return EarlyConsole(None);
    }
    let (tx, rx) = mpsc::channel();
    let spawned =
        soulshale_platform::thread::named("Server console handler".to_owned()).spawn(move || {
            for line in soulshale_platform::console::lines(std::io::stdin().lock()) {
                if tx.send(line).is_err() {
                    return;
                }
            }
        });
    match spawned {
        Ok(_) => EarlyConsole(Some(rx)),
        Err(e) => {
            log::warn!("Cannot start the console reader: {e}");
            EarlyConsole(None)
        }
    }
}

/// The line of plain console input that stops the server like Ctrl-C (its character, which a pipe
/// passes on like any other). The jar launcher sends it: `stop` may be a plugin's command or
/// blocked.
const INTERRUPT: &str = "\u{3}";

/// A line of plain console input.
fn take(handle: &ServerHandle, line: String) {
    if line == INTERRUPT {
        handle.stop();
    } else {
        handle.console(line);
    }
}

/// Reads console commands. With a person at the terminal: a line editor with a `> ` prompt,
/// history, and log lines printed above the input line. Otherwise (Docker, Pterodactyl, systemd,
/// pipes) plain stdin lines, read since [`read_early`]: the lines read so far go to the server
/// now, for its first tick; that thread ends with stdin, the server keeps running.
pub fn spawn_console(handle: ServerHandle, early: EarlyConsole) {
    if let EarlyConsole(Some(lines)) = early {
        while let Ok(line) = lines.try_recv() {
            take(&handle, line);
        }
        let spawned = soulshale_platform::thread::named("Server console forwarder".to_owned())
            .spawn(move || {
                for line in lines {
                    take(&handle, line);
                }
            });
        if let Err(e) = spawned {
            log::warn!("Cannot start the console reader: {e}");
        }
        return;
    }
    let (ready, editor) = mpsc::channel();
    let interactive = interactive();
    let spawned =
        soulshale_platform::thread::named("Server console handler".to_owned()).spawn(move || {
            if interactive {
                // The editor is not `Send`: it lives on this thread, its printer goes back.
                let saved = Mode::save();
                let editor = editor_config().and_then(Editor::with_config);
                match editor.and_then(|mut rl| Ok((rl.create_external_printer()?, rl))) {
                    Ok((printer, mut rl)) => {
                        rl.set_helper(Some(Completion(handle.clone())));
                        *SAVED.lock().unwrap_or_else(PoisonError::into_inner) = saved;
                        console::set_printer(Box::new(printer));
                        let _ = ready.send(None);
                        let stop = || handle.stop();
                        return edit(rl, |line| handle.console(line), stop);
                    }
                    Err(e) => {
                        let _ = ready.send(Some(e));
                    }
                }
            } else {
                let _ = ready.send(None);
            }
            for line in soulshale_platform::console::lines(std::io::stdin().lock()) {
                handle.console(line);
            }
        });
    match spawned {
        Ok(_) => {
            if let Ok(Some(e)) = editor.recv() {
                log::warn!("Cannot start the console line editor, reading plain lines: {e}");
            }
        }
        Err(e) => log::warn!("Cannot start the console reader: {e}"),
    }
}

/// The settings of the line editor. Without bracketed paste a pasted text counts as typed: each
/// of its lines runs, what follows the last line break stays in the input line. With it the
/// whole text would become one line that waits for Enter.
fn editor_config() -> rustyline::Result<rustyline::Config> {
    Ok(rustyline::Config::builder()
        .auto_add_history(true)
        .max_history_size(1000)?
        .completion_type(rustyline::CompletionType::List)
        .bracketed_paste(false)
        .build())
}

/// The line editor loop: each line goes to `run`. Ctrl+C and Ctrl+D call `stop`, like the
/// command; the prompt stays until the process ends.
fn edit<H: rustyline::Helper>(
    mut rl: rustyline::Editor<H, rustyline::history::DefaultHistory>,
    run: impl Fn(String),
    stop: impl Fn(),
) {
    use rustyline::error::ReadlineError;
    EDITING.store(true, Ordering::SeqCst);
    // The editor gives up at the first bad byte: what follows up to Enter is the rest of a
    // garbled command, which must not run.
    let mut garbled = false;
    loop {
        match rl.readline("> ") {
            Ok(_) if garbled => garbled = false,
            Ok(line) => run(line),
            Err(ReadlineError::Io(e)) if e.kind() == std::io::ErrorKind::InvalidData => {
                if !garbled {
                    log::warn!("Console input is not valid UTF-8, ignored up to the next Enter");
                }
                garbled = true;
            }
            Err(ReadlineError::Interrupted | ReadlineError::Eof) => stop(),
            Err(e) => {
                EDITING.store(false, Ordering::SeqCst);
                log::warn!("The console stopped reading: {e}");
                return;
            }
        }
    }
}

/// Tab completion from the server's command tree, the suggestions players get (Paper's console:
/// Tab completes what all candidates share, a second Tab lists them). Asked in the server's next
/// pre-phase, at most [`SUGGEST_TIMEOUT`] long.
struct Completion(ServerHandle);

impl rustyline::completion::Completer for Completion {
    type Candidate = String;

    fn complete(
        &self,
        line: &str,
        pos: usize,
        _: &rustyline::Context<'_>,
    ) -> rustyline::Result<(usize, Vec<String>)> {
        Ok(complete(line, pos, |command| {
            let (tx, rx) = mpsc::sync_channel(1);
            self.0.run_global(move |server| {
                let _ = tx.send(soulshale_server::console_suggestions(
                    &server.global().parts(),
                    &**server.frame(),
                    &command,
                ));
            });
            rx.recv_timeout(SUGGEST_TIMEOUT).ok()
        }))
    }
}

impl rustyline::hint::Hinter for Completion {
    type Hint = String;
}

impl rustyline::highlight::Highlighter for Completion {}

impl rustyline::validate::Validator for Completion {}

impl rustyline::Helper for Completion {}

/// The editor's completion of `line` up to the cursor `pos`: the command (behind an optional
/// `/`) goes to `ask`, its answer (start of the replaced range in the command, texts) is mapped
/// back to the line. No answer completes nothing.
fn complete(
    line: &str,
    pos: usize,
    ask: impl FnOnce(String) -> Option<(usize, Vec<String>)>,
) -> (usize, Vec<String>) {
    let input = line.get(..pos).unwrap_or(line);
    let command = input.strip_prefix('/').unwrap_or(input);
    let slash = input.len() - command.len();
    match ask(command.to_owned()) {
        Some((start, texts)) => (slash + start.min(command.len()), texts),
        None => (pos, Vec::new()),
    }
}

/// Before the process ends: prints what the line editor still holds, restores the terminal and
/// removes the prompt. A terminal nobody reads only gets its settings back.
pub fn finish() {
    console::after_the_lines(|| {
        if let Some(printer) = console::take_printer() {
            leave_editor(printer);
        }
    });
    if !console::flush(console::AT_THE_END) {
        restore_mode();
    }
}

fn leave_editor(mut printer: console::Printer) {
    let vt = cfg!(not(windows)) || std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    if EDITING.load(Ordering::SeqCst) {
        // The editor takes one line at a time: once the second empty print is taken, the last
        // log line is on screen. Each print ends with a line feed; the cursor-up undoes it.
        let up = if vt { "\x1b[A" } else { "" };
        let _ = printer.print(up.to_owned());
        let _ = printer.print(up.to_owned());
    }
    restore_mode();
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(if vt { b"\r\x1b[2K" } else { b"\r\n" });
    let _ = out.flush();
}

/// Gives the terminal the settings it had before the line editor.
fn restore_mode() {
    if let Some(mode) = SAVED.lock().unwrap_or_else(PoisonError::into_inner).take() {
        mode.restore();
    }
}

/// Asks at the console whether the user accepts the Minecraft EULA. Only when a person sits at
/// the terminal: never in a container (Docker, Pterodactyl give a TTY nobody may watch), with
/// piped stdin or under systemd, so those never wait.
pub fn accept_eula(dir: &Path) -> bool {
    if !interactive() {
        return false;
    }
    // The question comes after the lines that explain it.
    console::flush(console::AT_THE_END);
    print!(
        "Do you accept the Minecraft EULA (https://aka.ms/MinecraftEULA)? Type 'yes' to accept: "
    );
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    if std::io::stdin().lock().read_line(&mut answer).is_err()
        || !answer.trim().eq_ignore_ascii_case("yes")
    {
        return false;
    }
    match soulshale_server::eula::accept(dir) {
        Ok(()) => {
            log::info!(
                "EULA accepted, saved in {}",
                soulshale_server::eula::file(dir).display()
            );
            true
        }
        Err(e) => {
            log::error!(
                "Cannot write {}: {e}",
                soulshale_server::eula::file(dir).display()
            );
            false
        }
    }
}

/// Whether a person can answer at the console.
fn interactive() -> bool {
    let container = std::env::var_os("P_SERVER_UUID").is_some()
        || Path::new("/.dockerenv").exists()
        || Path::new("/run/.containerenv").exists();
    !container && std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

/// The terminal settings of stdin (Unix).
#[cfg(unix)]
struct Mode(nix::sys::termios::Termios);

#[cfg(unix)]
impl Mode {
    fn save() -> Option<Mode> {
        nix::sys::termios::tcgetattr(std::io::stdin())
            .ok()
            .map(Mode)
    }

    fn restore(&self) {
        let _ = nix::sys::termios::tcsetattr(
            std::io::stdin(),
            nix::sys::termios::SetArg::TCSANOW,
            &self.0,
        );
    }
}

/// The console modes of stdin and stdout (Windows).
#[cfg(windows)]
struct Mode(u32, u32);

#[cfg(windows)]
impl Mode {
    fn save() -> Option<Mode> {
        Some(Mode(
            kernel32::mode(kernel32::STD_INPUT_HANDLE)?,
            kernel32::mode(kernel32::STD_OUTPUT_HANDLE)?,
        ))
    }

    fn restore(&self) {
        kernel32::set_mode(kernel32::STD_INPUT_HANDLE, self.0);
        kernel32::set_mode(kernel32::STD_OUTPUT_HANDLE, self.1);
    }
}

/// Switches the console to ANSI escape codes (Windows' VT mode). Whether stderr shows them.
#[cfg(windows)]
pub fn enable_vt() -> bool {
    const VT: u32 = 0x0004; // ENABLE_VIRTUAL_TERMINAL_PROCESSING
    if let Some(mode) = kernel32::mode(kernel32::STD_OUTPUT_HANDLE) {
        kernel32::set_mode(kernel32::STD_OUTPUT_HANDLE, mode | VT);
    }
    kernel32::mode(kernel32::STD_ERROR_HANDLE)
        .is_some_and(|mode| kernel32::set_mode(kernel32::STD_ERROR_HANDLE, mode | VT))
}

/// Terminals outside Windows understand ANSI escape codes.
#[cfg(not(windows))]
pub fn enable_vt() -> bool {
    true
}

/// The few console functions of kernel32 the console needs.
#[cfg(windows)]
mod kernel32 {
    use std::ffi::c_void;

    /// `(DWORD)-10`, `-11`, `-12`.
    pub const STD_INPUT_HANDLE: u32 = 0xFFFF_FFF6;
    pub const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5;
    pub const STD_ERROR_HANDLE: u32 = 0xFFFF_FFF4;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> *mut c_void;
        fn GetConsoleMode(console: *mut c_void, mode: *mut u32) -> i32;
        fn SetConsoleMode(console: *mut c_void, mode: u32) -> i32;
        pub fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
    }

    /// The console mode of a standard handle; `None` if it is no console.
    pub fn mode(which: u32) -> Option<u32> {
        let mut mode = 0;
        // SAFETY: `GetStdHandle` takes any value; `GetConsoleMode` writes one u32 to `mode` and
        // fails on a handle that is no console.
        (unsafe { GetConsoleMode(GetStdHandle(which), &mut mode) } != 0).then_some(mode)
    }

    /// Sets the console mode of a standard handle; whether it worked.
    pub fn set_mode(which: u32, mode: u32) -> bool {
        // SAFETY: `SetConsoleMode` fails on a handle that is no console.
        unsafe { SetConsoleMode(GetStdHandle(which), mode) != 0 }
    }
}

/// After a failed start: when the console window belongs to this process alone (started with a
/// double click), or to it and the Java process of the server jar (`SOULSHALE_JAR`), waits for
/// Enter so the window does not close before the message is read.
#[cfg(windows)]
pub fn hold_window() {
    use kernel32::GetConsoleProcessList;
    let own = if std::env::var_os("SOULSHALE_JAR").is_some() {
        2
    } else {
        1
    };
    let mut ids = [0u32; 3];
    // SAFETY: `ids` has room for the 3 entries the call may write.
    let count = unsafe { GetConsoleProcessList(ids.as_mut_ptr(), 3) };
    if count == own && std::io::stdin().is_terminal() {
        print!("Press Enter to close this window");
        let _ = std::io::stdout().flush();
        let _ = std::io::stdin().lock().read_line(&mut String::new());
    }
}

/// Only Windows closes a console window with its process.
#[cfg(not(windows))]
pub fn hold_window() {}

#[cfg(test)]
mod tests {
    use super::complete;

    fn answer(start: usize, texts: &[&str]) -> (usize, Vec<String>) {
        (start, texts.iter().map(|t| (*t).to_owned()).collect())
    }

    #[test]
    fn maps_the_range_behind_the_slash() {
        let mut asked = String::new();
        let got = complete("/gamemode cr", 12, |c| {
            asked = c;
            Some(answer(9, &["creative"]))
        });
        assert_eq!(asked, "gamemode cr");
        assert_eq!(got, (10, vec!["creative".to_owned()]));
        let got = complete("gamemode cr", 11, |_| Some(answer(9, &["creative"])));
        assert_eq!(got, (9, vec!["creative".to_owned()]));
    }

    #[test]
    fn asks_only_up_to_the_cursor() {
        let mut asked = String::new();
        let got = complete("tp Steve 1 2 3", 5, |c| {
            asked = c;
            Some(answer(3, &["Steve", "Stella"]))
        });
        assert_eq!(asked, "tp St");
        assert_eq!(got, (3, vec!["Steve".to_owned(), "Stella".to_owned()]));
    }

    #[test]
    fn lists_every_command_on_an_empty_line() {
        let got = complete("", 0, |c| {
            assert_eq!(c, "");
            Some(answer(0, &["advancement", "stop"]))
        });
        assert_eq!(got.0, 0);
        assert_eq!(got.1.len(), 2);
    }

    #[test]
    fn no_answer_in_time_completes_nothing() {
        assert_eq!(complete("/sto", 4, |_| None), (4, Vec::new()));
    }

    /// The line editor on a pseudo-terminal, in a process of its own: it reads the process's
    /// stdin.
    #[cfg(unix)]
    mod pasted {
        use std::fs::File;
        use std::io::{Read as _, Write as _};
        use std::process::{Command, Stdio};
        use std::sync::mpsc;
        use std::time::Duration;

        const CHILD: &str = "SOULSHALE_TEST_PASTED";

        /// The child: names each line it would run, ends at Ctrl+D.
        fn edit_lines() -> ! {
            let config = crate::terminal::editor_config().unwrap();
            let rl = rustyline::Editor::<(), _>::with_config(config).unwrap();
            let run = |line| eprintln!("ran {line:?}");
            crate::terminal::edit(rl, run, || std::process::exit(0));
            std::process::exit(1);
        }

        #[test]
        fn every_line_of_one_read_runs_once_in_order() {
            if std::env::var_os(CHILD).is_some() {
                edit_lines();
            }
            let pty = nix::pty::openpty(None, None).unwrap();
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "--nocapture"])
                .arg("terminal::tests::pasted::every_line_of_one_read_runs_once_in_order")
                .env(CHILD, "1")
                .env("TERM", "xterm")
                .stdin(Stdio::from(pty.slave.try_clone().unwrap()))
                .stdout(Stdio::from(pty.slave))
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut keys = File::from(pty.master);
            let mut screen = keys.try_clone().unwrap();
            let (prompt, prompted) = mpsc::channel();
            soulshale_platform::thread::named("pty".to_owned())
                .spawn(move || {
                    let (mut seen, mut buf) = (Vec::new(), [0; 1024]);
                    while let Ok(n @ 1..) = screen.read(&mut buf) {
                        seen.extend_from_slice(&buf[..n]);
                        if seen.windows(2).any(|w| w == b"> ") {
                            let _ = prompt.send(());
                        }
                    }
                })
                .unwrap();
            let mut stderr = child.stderr.take().unwrap();
            let (all, ended) = mpsc::channel();
            soulshale_platform::thread::named("pty".to_owned())
                .spawn(move || {
                    let mut text = String::new();
                    let _ = stderr.read_to_string(&mut text);
                    let _ = all.send(text);
                })
                .unwrap();

            let wait = Duration::from_secs(30);
            let shown = prompted.recv_timeout(wait);
            // The rest stays in the input line until its Enter; Ctrl+D on an empty line ends.
            keys.write_all(b"one\rtwo\nthree\r\nfour\rfive\rre")
                .unwrap();
            std::thread::sleep(Duration::from_millis(200));
            keys.write_all(b"st\r\x04").unwrap();
            let text = ended.recv_timeout(wait);
            let _ = child.kill();
            let _ = child.wait();
            shown.unwrap();
            let text = text.unwrap();
            let ran: Vec<&str> = text
                .lines()
                .filter_map(|l| l.strip_prefix("ran "))
                .filter(|l| *l != "\"\"")
                .collect();
            let want = ["one", "two", "three", "four", "five", "rest"].map(|l| format!("{l:?}"));
            assert_eq!(ran, want);
        }
    }
}
