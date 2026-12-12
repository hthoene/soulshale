//! The process's limit of open files: every connection, region file, log and library takes one.
//! Shells and systemd start programs with a soft limit of 1024 while the hard limit is far
//! higher; past the soft limit a server can neither accept a connection (clients wait in the
//! kernel's backlog) nor open a file. The Java runtime raises the soft limit to the hard one
//! when it starts (`-XX:+MaxFDLimit`), so Java servers never meet it; [`raise`] does the same.

/// The highest soft limit macOS accepts (`OPEN_MAX`) where the hard limit is unlimited.
#[cfg(target_os = "macos")]
const MACOS_OPEN_MAX: u64 = 10_240;

/// Raises the soft limit of open files to the hard limit; returns the limit in force
/// afterwards, if the system has one.
#[cfg(unix)]
pub fn raise() -> Option<u64> {
    use nix::sys::resource::{Resource, getrlimit, setrlimit};
    let (soft, hard) = getrlimit(Resource::RLIMIT_NOFILE).ok()?;
    if soft >= hard {
        return Some(soft);
    }
    #[cfg(target_os = "macos")]
    let raised = hard.min(MACOS_OPEN_MAX).max(soft);
    #[cfg(not(target_os = "macos"))]
    let raised = hard;
    match setrlimit(Resource::RLIMIT_NOFILE, raised, hard) {
        Ok(()) => {
            log::debug!("Raised the limit of open files from {soft} to {raised}");
            Some(raised)
        }
        Err(e) => {
            log::debug!("Cannot raise the limit of open files from {soft}: {e}");
            Some(soft)
        }
    }
}

/// Windows has no such per-process limit for sockets.
#[cfg(not(unix))]
pub fn raise() -> Option<u64> {
    None
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use nix::sys::resource::{Resource, getrlimit};

    #[test]
    fn the_soft_limit_reaches_the_hard_limit() {
        let raised = super::raise();
        let (soft, hard) = getrlimit(Resource::RLIMIT_NOFILE).expect("getrlimit");
        assert_eq!(soft, hard);
        assert_eq!(raised, Some(soft));
    }
}
