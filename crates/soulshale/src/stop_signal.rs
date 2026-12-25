//! Stop signals (SIGINT, SIGTERM, SIGHUP) while this process replaces itself with another
//! program (sleep, wake, a restart that keeps the players). Whatever a signal set in the old
//! program is gone after `exec`, so from the last look on nothing may only take note of one:
//! [`hold`] makes a signal end the process at once and, on the thread that calls `exec`, blocks
//! it. A blocked signal stays pending in the new program, which lets it through with
//! [`take_over`].

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use nix::sys::signal::{SaFlags, SigAction, SigHandler, SigSet, Signal, sigaction};

/// The signals `ctrlc` handles.
const SIGNALS: [Signal; 3] = [Signal::SIGINT, Signal::SIGTERM, Signal::SIGHUP];

/// A signal arrived: set by the handler itself, before `ctrlc`'s thread hears of it.
static ARRIVED: AtomicBool = AtomicBool::new(false);
/// Nothing is left to save: a signal ends the process with exit code 0.
static LEAVING: AtomicBool = AtomicBool::new(false);
/// `ctrlc`'s handler, which wakes its thread.
static NEXT: OnceLock<extern "C" fn(libc::c_int)> = OnceLock::new();

extern "C" fn arrived(signal: libc::c_int) {
    // Before the look at `LEAVING`, as `hold` does it the other way round: one of them sees it.
    ARRIVED.store(true, Ordering::SeqCst);
    if LEAVING.load(Ordering::SeqCst) {
        // SAFETY: `_exit` may be called in a signal handler and touches no memory.
        unsafe { libc::_exit(0) };
    }
    if let Some(next) = NEXT.get() {
        next(signal);
    }
}

/// Lets [`arrived`] handle the signals.
fn install() -> nix::Result<()> {
    let action = SigAction::new(
        SigHandler::Handler(arrived),
        SaFlags::SA_RESTART,
        SigSet::empty(),
    );
    for signal in SIGNALS {
        // SAFETY: `arrived` only does what a signal handler may: atomics, `_exit` and `ctrlc`'s
        // handler.
        let previous = unsafe { sigaction(signal, &action) }?;
        if let SigHandler::Handler(handler) = previous.handler()
            && handler as usize != arrived as extern "C" fn(libc::c_int) as usize
        {
            let _ = NEXT.set(handler);
        }
    }
    Ok(())
}

/// From now on a stop signal ends the process at once with exit code 0: it has nothing to save.
pub fn leave_at_once() -> nix::Result<()> {
    LEAVING.store(true, Ordering::SeqCst);
    install()
}

/// First thing in `main`: when the previous program of this process held the signals back,
/// lets them through again; one that waits ends the process here.
pub fn take_over() {
    let held = SigSet::thread_get_mask().is_ok_and(|mask| mask.contains(Signal::SIGTERM));
    if held {
        let _ = leave_at_once();
        let _ = set().thread_unblock();
    }
}

/// Takes note of the signals from now on and passes them to the handler `ctrlc` installed just
/// before. The server has not started yet, so one in between may end the process.
pub fn watch() -> nix::Result<()> {
    let installed = leave_at_once();
    LEAVING.store(false, Ordering::SeqCst);
    installed
}

/// The last look before `exec`: `false` if a stop signal arrived, then the process has to stop.
/// Else one ends the process from now on. `pass_on`: the new program calls [`take_over`], so
/// one during `exec` waits for it; another program would never get it.
pub fn hold(pass_on: bool) -> bool {
    if pass_on {
        let _ = set().thread_block();
    }
    LEAVING.store(true, Ordering::SeqCst);
    if ARRIVED.load(Ordering::SeqCst) {
        release();
        return false;
    }
    true
}

/// `exec` failed: signals are handled as before [`hold`].
pub fn release() {
    LEAVING.store(false, Ordering::SeqCst);
    let _ = set().thread_unblock();
}

fn set() -> SigSet {
    SIGNALS.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader};
    use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use super::*;

    const ROLE: &str = "SOULSHALE_TEST_REPLACES_ITSELF";

    fn this_test() -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "--nocapture"])
            .arg("stop_signal::tests::a_signal_while_the_program_is_replaced_ends_the_process")
            .env(ROLE, "1");
        command
    }

    /// The child: replaces itself with itself until a signal ends it.
    fn replace_itself() -> ! {
        take_over();
        ctrlc::set_handler(|| {}).unwrap();
        watch().unwrap();
        println!("\nready");
        if hold(true) {
            panic!("{}", this_test().exec());
        }
        std::process::exit(0);
    }

    #[test]
    fn a_signal_while_the_program_is_replaced_ends_the_process() {
        if std::env::var_os(ROLE).is_some() {
            replace_itself();
        }
        for attempt in 0..200u64 {
            let mut child = this_test().stdout(Stdio::piped()).spawn().unwrap();
            let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
            assert!(lines.any(|line| line.unwrap() == "ready"));
            let drain = std::thread::spawn(move || lines.count());
            // Spread over the few milliseconds of a round.
            std::thread::sleep(Duration::from_micros(attempt * 53 % 5000));
            let pid = nix::unistd::Pid::from_raw(child.id().cast_signed());
            nix::sys::signal::kill(pid, Signal::SIGTERM).unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            let status = loop {
                if let Some(status) = child.try_wait().unwrap() {
                    break status;
                }
                if Instant::now() > deadline {
                    child.kill().unwrap();
                    child.wait().unwrap();
                    panic!("attempt {attempt}: the signal was lost");
                }
                std::thread::sleep(Duration::from_millis(1));
            };
            assert_eq!(
                (status.code(), status.signal()),
                (Some(0), None),
                "attempt {attempt}"
            );
            drain.join().unwrap();
        }
    }
}
